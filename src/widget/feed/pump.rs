//! The per-frame request and answer engine of a feed-backed chart: what [`Chart::pump`] asks the
//! feed for, how the answers are applied and how failed requests are retried.

use super::{
    FOOTPRINT_BARS, FOOTPRINT_ROWS, FeedLink, InitialTrades, LatestPage, MIN_SCROLL_BACK_PAGE,
    Request, SCROLL_BACK_MARGIN, TRADE_CAPACITY, lock, resolve, retry_delay,
};
use crate::data::inbox::Answer;
use crate::data::merge::{Origin, same_values};
use crate::data::trades::Trades;
use crate::data::{
    DepthHistory, DepthPage, DepthRequest, FeedCapabilities, FeedError, FeedState, HistoryPage,
    HistoryRequest, Subscription, TradePage, TradeRequest,
};
use crate::model::{BarClock, ChartType, Instrument, Tick, Timeframe};
use crate::widget::{Chart, SeriesId};
use std::sync::Arc;

impl Chart {
    /// Whether a visible drawing reads executions on this chart type and interval.
    #[cfg(feature = "drawings")]
    fn profile_drawings(&self, chart_executions: bool) -> bool {
        (chart_executions || self.drawing_timeframe().is_some())
            && self
                .drawings
                .drawings
                .iter()
                .any(|drawing| drawing.reads_executions())
    }

    #[cfg(not(feature = "drawings"))]
    fn profile_drawings(&self, _chart_executions: bool) -> bool {
        false
    }

    /// Refreshes the instrument grid, issues what the feed must be asked and applies its answers.
    /// Called first in [`show`](Self::show).
    pub(crate) fn pump(&mut self, ctx: &egui::Context) {
        self.follow_market_replay();
        // A restored scale still takes its default grid from the current instrument.
        let instrument = self
            .feed_link
            .as_ref()
            .and_then(|link| link.instrument.as_ref())
            .or(self.legend_instrument.as_ref());
        self.state
            .price_scale_mut()
            .set_instrument_ticks(instrument);
        // Footprint chart types and drawings that read executions read trades on every interval;
        // time-based drawings read them on every chart type.
        let chart_executions = self.chart_reads_executions();
        let profile_drawings = self.feed_link.is_some() && self.profile_drawings(chart_executions);
        let executions = chart_executions || profile_drawings;
        // Replay keeps the bars after its cutoff aside; paged trades are matched to all of them.
        let history = (self.replay.as_ref())
            .and_then(|replay| replay.bars.get(&SeriesId::MAIN))
            .map_or(self.state.data().bars.as_slice(), Vec::as_slice);
        if let Some(link) = self.feed_link.as_mut().filter(|link| {
            executions != link.footprint.is_some()
                && link
                    .footprint
                    .as_ref()
                    .is_none_or(|flow| flow.live.replay_before().is_none())
        }) {
            link.footprint = if executions {
                link.footprint(None, history)
                    .map(crate::data::FootprintState::new)
            } else {
                None
            };
        }
        // Candle replay can stop inside a bar while the feed holds later trades, so profile
        // drawings sum only executions before its cutoff wherever they read trades. A market
        // replay's feed delivers none past its cursor, so they read the footprint it extends.
        let cutoff = (self.replay.as_ref())
            .map(|replay| replay.time)
            .filter(|_| profile_drawings);
        if let Some(link) = self
            .feed_link
            .as_mut()
            .filter(|link| link.replay_footprint.as_ref().map(|(time, _)| *time) != cutoff)
        {
            link.replay_footprint = cutoff.map(|time| (time, link.footprint(Some(time), history)));
        }
        if self.feed_link.as_ref().is_some_and(|link| link.paused) {
            return;
        }
        self.pump_study_data(
            ctx,
            self.feed_link.as_ref().map(|link| Arc::clone(&link.feed)),
        );
        let clock = self.bar_clock();
        let Some(link) = self.feed_link.as_mut() else {
            return;
        };
        if link.clock != clock {
            link.reload_pending = true;
        }
        let link = if link.reload_pending || link.resumed {
            let mut link = self.feed_link.take().unwrap();
            self.reload(&mut link, clock);
            self.feed_link.insert(link)
        } else {
            link
        };
        // The chart's own viewport, also after it moved to another: off the UI thread
        // `request_repaint` wakes the root one.
        if lock(&link.wake).replace(ctx.viewport_id()).is_none() {
            let (ctx, wake) = (ctx.clone(), Arc::clone(&link.wake));
            link.inbox.set_waker(move || {
                let viewport = *lock(&wake);
                if let Some(viewport) = viewport {
                    ctx.request_repaint_of(viewport);
                }
            });
        }

        let mut inputs: Vec<crate::data::OrderFlowInput> = Vec::new();
        for study in self.studies.indicators() {
            for input in study.order_flow_inputs() {
                if !inputs.iter().any(|old| input.same_source(old)) {
                    inputs.push(input.clone());
                }
            }
        }
        if executions && link.clock.timeframe().is_some_and(|tf| tf.is_trade_based()) {
            let (input, _) = link
                .footprint_input
                .get_or_insert_with(|| (crate::data::OrderFlowInput::footprint(), u64::MAX));
            inputs.push(input.clone());
        } else {
            link.footprint_input = None;
        }
        if inputs.len() != link.study_inputs.len()
            || inputs
                .iter()
                .zip(&link.study_inputs)
                .any(|(a, (b, _))| !a.same_source(b))
        {
            let previous = std::mem::take(&mut link.study_inputs);
            link.study_inputs = inputs
                .iter()
                .map(|input| {
                    let seen = previous
                        .iter()
                        .find(|(old, _)| input.same_source(old))
                        .map(|(_, seen)| *seen);
                    if let Some(seen) = seen {
                        (input.clone(), seen)
                    } else {
                        // A source restored by undo missed what the sink allocated while away.
                        input.forget_trade_bar();
                        link.rebuild_study_input(input, &self.state.data().bars);
                        (input.clone(), u64::MAX)
                    }
                })
                .collect();
            if let Some(id) = link.subscription {
                link.inbox.study_inputs(id, inputs);
            }
        }
        let now = ctx.input(|input| input.time);
        self.scroll_footprints();
        let mut link = self.feed_link.take().unwrap();
        let drained = link.inbox.drain();
        // Answers apply before updates: a page drained with a seek joins the trades it discards.
        let reset = drained
            .updates
            .iter()
            .any(|(id, updates)| link.subscription == Some(*id) && updates.reset);
        // A reset in this drain invalidates earlier footprint answers before admission.
        if reset {
            link.reset_footprint_requests();
        }
        let mut paged_rates = false;
        let mut answers = std::collections::VecDeque::from(drained.answers);
        while let Some((key, answer)) = answers.pop_front() {
            let Some(at) = link
                .pending
                .iter()
                .position(|(pending, _, _)| *pending == key)
            else {
                continue;
            };
            let (_, request, failures) = link.pending.swap_remove(at);
            let resolved = matches!(request, Request::Resolve);
            match request.clone() {
                Request::Capabilities => match result::<FeedCapabilities>(answer) {
                    Ok(capabilities) => link.capabilities = Some(capabilities),
                    // The default restricts nothing, as a feed that reports none does.
                    Err(error) if !error.is_recoverable() => {
                        link.capabilities = Some(FeedCapabilities::default());
                    }
                    Err(error) => self.request_failed(&mut link, request, failures, error, now),
                },
                Request::Resolve => match result::<Instrument>(answer) {
                    Ok(instrument) => self.subscribe(&mut link, instrument),
                    Err(error) => {
                        let final_failure = !error.is_recoverable();
                        // Converted history needs the instrument's labels: show none without it.
                        if self.conversion.is_some() && final_failure {
                            self.rule_out(&mut link);
                        }
                        // Without an instrument nothing rules the interval out.
                        let unknown = final_failure
                            && self.conversion.is_none()
                            && link.latest_page == LatestPage::Waiting;
                        self.request_failed(&mut link, request, failures, error, now);
                        if unknown {
                            self.request_latest(&mut link);
                        }
                    }
                },
                Request::History {
                    request: asked,
                    scroll_back,
                    before_reset,
                } => match result::<HistoryPage>(answer) {
                    Ok(mut page) => {
                        if before_reset {
                            page.unpriced_footprints.clear();
                        }
                        paged_rates |= !page.bars.is_empty();
                        self.apply_page(&mut link, &asked, page, scroll_back);
                    }
                    Err(error) => self.request_failed(&mut link, request, failures, error, now),
                },
                Request::Depth(request) => match result::<DepthPage>(answer) {
                    Ok(mut page) => {
                        page.columns
                            .retain(|c| request.before.is_none_or(|before| c.time < before));
                        page.columns.sort_by_key(|c| c.time);
                        if page.columns.len() > request.count {
                            page.columns.drain(..page.columns.len() - request.count);
                        }
                        let empty = page.columns.is_empty();
                        let continuation = page.continue_before.filter(|_| empty);
                        if let Some(error) = non_progressing(request.before, continuation) {
                            link.depth_complete = true;
                            self.feed.last_error = Some(error);
                        } else {
                            link.depth_cursor = continuation;
                            link.depth_complete |=
                                page.end_of_history || (empty && page.continue_before.is_none());
                            if let Some(history) = &mut link.depth_history {
                                if let Err(error) = history.merge_page(page.columns) {
                                    link.depth_complete = true;
                                    self.feed.last_error = Some(error);
                                }
                                // A page that reached no column before the boundary cannot move it.
                                link.depth_complete |= continuation.is_none()
                                    && request.before.is_some_and(|before| {
                                        history.columns().next().is_none_or(|c| c.time >= before)
                                    });
                            }
                        }
                    }
                    Err(error) => self.request_failed(
                        &mut link,
                        Request::Depth(request),
                        failures,
                        error,
                        now,
                    ),
                },
                Request::Footprints(asked) => match result::<crate::data::FootprintPage>(answer) {
                    Ok(page) => self.apply_footprints(&mut link, &asked, page),
                    Err(FeedError::NotSupported) => link.footprints_stopped = true,
                    Err(error) => self.request_failed(&mut link, request, failures, error, now),
                },
                Request::Trades(asked) => match result::<TradePage>(answer) {
                    Ok(page) => {
                        paged_rates = true;
                        self.apply_trades(&mut link, &asked, page, reset);
                    }
                    Err(error) if error.is_recoverable() => {
                        self.request_failed(&mut link, request, failures, error, now);
                    }
                    Err(error) => {
                        log::debug!("no trade history for {}: {error}", self.symbol);
                        link.trades_complete = true;
                    }
                },
            }
            // A feed that answers at once has already answered the history the resolve asked
            // for: it applies in this frame, as it did when history was asked before resolve.
            if resolved {
                answers.extend(link.inbox.take_answers());
            }
        }
        if paged_rates && !reset {
            for (input, _) in &link.study_inputs {
                link.rebuild_paged_trade_rate(input, &self.state.data().bars);
            }
        }

        let mut resnapshot = false;
        let mut reload = false;
        for (id, updates) in drained.updates {
            if link.subscription != Some(id) {
                continue;
            }
            // Reload replaces this subscription's history and everything it pushed in this drain.
            if updates.reload {
                reload = true;
                continue;
            }
            // A seek empties the bars and rebuilds them through its position: the view follows
            // the bars it showed before the reset to the rebuilt ones, as playback would.
            let before = updates.reset.then(|| self.edge());
            if updates.reset {
                link.time = None;
                self.bar_close_time = None;
                self.server_time_offset = None;
                self.replace_main_data(Vec::new());
                link.resumed_from = None;
                link.pushed_from = None;
                link.non_trade_bars = false;
                self.quote = None;
                self.session_quote = None;
                link.trades = Trades::new(TRADE_CAPACITY);
                link.footprints_complete = false;
                link.footprints_stopped = false;
                link.footprint_unavailable.clear();
                link.declared_unpriced.clear();
                link.footprint_unpriced.clear();
                link.reset_footprint_requests();
                if link.footprint.is_some() {
                    link.footprint = link
                        .footprint(None, &[])
                        .map(crate::data::FootprintState::new);
                }
                link.order_book = None;
                link.order_queue = None;
                link.depth_history.iter_mut().for_each(DepthHistory::clear);
                link.rebuild_bubbles(&[]);
            }
            if !updates.bars.is_empty() {
                let mut incoming: Vec<_> = updates.bars.into_values().collect();
                // A feed may push its bars again on resubscribing: until the chart holds a bar
                // from the first slot it lacks on, the kept bars stand for the older ones.
                if let Some(from) = link.resumed_from
                    && self
                        .bars(SeriesId::MAIN)
                        .last()
                        .is_none_or(|last| link.clock.bar_open(last.time) < from)
                {
                    incoming.retain(|(bar, origin)| {
                        *origin != Origin::Live || link.clock.bar_open(bar.time) >= from
                    });
                }
                // Only a trade-based interval's cut reads the start, and there a bar's slot is
                // its own time. A feed may push a bar the chart holds again, on subscribing: only
                // a bar that changes what the chart holds is news the history lacks.
                if link.clock.timeframe().is_some_and(|tf| tf.is_trade_based()) {
                    let held = self.bars(SeriesId::MAIN);
                    let news = (incoming.iter())
                        .filter(|(_, origin)| *origin == Origin::Live)
                        .map(|(bar, _)| bar)
                        .filter(|bar| {
                            !(held.binary_search_by_key(&bar.time, |held| held.time))
                                .is_ok_and(|at| same_values(&held[at], bar))
                        })
                        .map(|bar| bar.time)
                        .min();
                    link.pushed_from = news.into_iter().chain(link.pushed_from).min();
                }
                let merged = self.apply_by(&link.clock, incoming);
                self.feed.late_ticks += merged.late_ticks;
                if merged.first_changed.is_some() {
                    self.data_updated(SeriesId::MAIN);
                }
            }
            if let Some(before) = before {
                self.follow_live_edge(before, &link.clock);
            }
            if let Some(quote) = updates.quote
                && self.quote.as_ref().is_none_or(|old| quote.ts >= old.ts)
            {
                self.set_quote(Some(quote));
            }
            let feed = &mut self.feed;
            feed.status = updates.status.or(feed.status);
            feed.symbol_catalog_revision = feed
                .symbol_catalog_revision
                .wrapping_add(u64::from(updates.symbols_changed));
            feed.last_error = updates.error.or(feed.last_error.take());
            feed.late_ticks += updates.late_ticks;
            feed.repeated_ticks += updates.repeated_ticks;
            feed.rejected_bars += updates.rejected;
            feed.rejected_depth += updates.rejected_depth;
            if !link.trades.from_start
                && let Some(first) = updates.trades.iter().next()
                && let Some(flow) = &mut link.footprint
                && flow.view().first_time().is_none()
                && flow.live.prepared_before().is_none()
            {
                flow.live.stream_received_from(first.ts);
            }
            let tick_size = link.footprint_tick_size();
            let bubbles = &mut link.bubbles;
            let footprint = &mut link.footprint;
            let inputs = &link.study_inputs;
            let clock = &link.clock;
            let lost_before = link.trades.lost_until();
            // Once the stream starts, raw eviction must not widen its already known join.
            let retained_gap = link
                .trades
                .retained_until()
                .filter(|until| !link.trades.live().any(|trade| trade.ts >= *until));
            if let Some(lost) = updates.trades.lost_until() {
                for (input, _) in inputs {
                    input.refresh_footprint_coverage(&updates.trades, Some(lost), None);
                }
            }
            let mut evicted = false;
            let mut unplaced = false;
            let mut unpriced = false;
            let fold = &mut |trade: &Tick, added| {
                bubbles.iter_mut().for_each(|b| b.fold(trade, added));
                evicted |= !added;
                if added {
                    let withheld = FeedLink::note_unpriced_trade(
                        &mut link.footprint_unpriced,
                        &link.footprint_unavailable,
                        clock,
                        tick_size,
                        trade,
                    );
                    unpriced |= withheld;
                    if let Some(flow) = footprint
                        && !withheld
                        && clock.timeframe().is_none_or(|tf| !tf.is_trade_based())
                        && flow
                            .live
                            .prepared_before()
                            .is_none_or(|before| trade.ts >= before)
                    {
                        unplaced |= flow.live.push(trade).is_err();
                    }
                    if clock.timeframe().is_none_or(|tf| !tf.is_trade_based()) {
                        for (input, _) in inputs {
                            if !withheld || !input.is_footprint() {
                                input.push_trade(clock, trade);
                            }
                        }
                    }
                }
            };
            link.trades.append(updates.trades, fold);
            // Retain completed aggregates independently before dropping a mutable raw fragment.
            if let Some(lost) = link.trades.lost_until()
                && (evicted || Some(lost) != lost_before)
            {
                if let Some(flow) = &mut link.footprint {
                    flow.freeze_completed(lost, FOOTPRINT_BARS, FOOTPRINT_ROWS);
                    flow.live.drop_through(lost, link.trades.iter());
                }
                for (input, _) in inputs {
                    input.freeze_footprint(lost);
                }
            }
            // Trades before the oldest held one may never have arrived, and a streamed trade
            // stamped before held ones joins its bar in time order.
            if let Some(flow) = &mut link.footprint
                && flow.live.replay_before().is_some()
            {
                if unplaced {
                    flow.live.rebuild_prepared(&link.trades);
                } else {
                    flow.live.refresh_prepared_gap(&link.trades);
                }
            } else if unplaced {
                link.footprint = link
                    .footprint(None, &self.state.data().bars)
                    .map(crate::data::FootprintState::new);
            } else if let Some(first) = link.unconfirmed_start() {
                let streamed = link.streamed_first();
                if let Some(flow) = &mut link.footprint {
                    if streamed {
                        flow.live.stream_received_from(first);
                    } else {
                        flow.live.received_from(first);
                    }
                }
            }
            if link
                .footprint
                .as_ref()
                .is_some_and(|flow| flow.live.prepared_before().is_some())
            {
                for (input, _) in &link.study_inputs {
                    if unplaced && input.is_footprint() {
                        input.replace_trades(
                            &link.clock,
                            &link.trades,
                            &self.state.data().bars,
                            link.footprint.as_ref(),
                        );
                    } else {
                        input.refresh_footprint_coverage(&link.trades, None, retained_gap);
                    }
                }
            }
            if unpriced || unplaced {
                link.discard_unpriced_footprints();
            }
            link.time = link.time.max(updates.time);
            if let Some(now) = link.time {
                for (input, _) in &link.study_inputs {
                    input.advance_time(&link.clock, now);
                }
            }
            link.order_book = updates.depth.or(link.order_book.take());
            if updates.orders_changed {
                link.order_queue = updates.orders;
            }
            if let Some(history) = updates.replay_depth {
                link.depth_history = Some(history);
            }
            if let Some(history) = &mut link.depth_history {
                updates
                    .depth_columns
                    .into_iter()
                    .for_each(|c| history.push(c));
            }
            resnapshot |= updates.resnapshot;
        }
        if reload {
            let clock = link.clock.clone();
            self.reload(&mut link, clock);
        }
        if resnapshot && let Some(id) = link.subscription {
            link.feed.request_depth_snapshot(id);
        }

        let mut at = 0;
        while at < link.retries.len() {
            if link.retries[at].0 > now {
                at += 1;
                continue;
            }
            let (_, request, failures) = link.retries.swap_remove(at);
            let feed = Arc::clone(&link.feed);
            match request.clone() {
                Request::Capabilities => {
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    feed.capabilities(reply);
                }
                Request::Resolve => {
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    resolve(&*feed, &self.symbol, self.conversion.as_deref(), reply);
                }
                Request::History {
                    request: history, ..
                } => {
                    self.feed.loading_history = true;
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    feed.history(history, reply);
                }
                Request::Depth(depth) => {
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    feed.depth_history(depth, reply);
                }
                Request::Footprints(footprints) => {
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    feed.footprints(footprints, reply);
                }
                Request::Trades(trades) => {
                    let reply = link.reply(request);
                    link.pending.last_mut().unwrap().2 = failures;
                    feed.trades(trades, reply);
                }
            }
        }
        if let Some(deadline) = link.retries.iter().map(|r| r.0).min_by(f64::total_cmp) {
            ctx.request_repaint_after(
                std::time::Duration::try_from_secs_f64((deadline - now).max(0.0))
                    .unwrap_or(std::time::Duration::MAX),
            );
        }
        for (input, seen) in &mut link.study_inputs {
            let revision = input.revision();
            if revision != *seen {
                for (at, study) in self.studies.indicators().iter().enumerate() {
                    if study
                        .order_flow_inputs()
                        .iter()
                        .any(|other| input.same_source(other))
                    {
                        self.readout_revision = crate::model::next_revision();
                        let from = input.changed_since(*seen).map_or(0, |time| {
                            self.state
                                .data()
                                .bars
                                .partition_point(|bar| link.clock.bar_open(bar.time) < time)
                        });
                        // Dropping the input's oldest bars leaves the other bars' values in place.
                        if input.only_dropped_since(*seen) && self.pending_from[at] != Some(0) {
                            self.stale[at] = true;
                        } else {
                            self.pending_from[at] =
                                Some(self.pending_from[at].map_or(from, |old| old.min(from)));
                        }
                    }
                }
                *seen = revision;
            }
        }
        if let (Some((input, seen)), Some(flow)) = (&mut link.footprint_input, &mut link.footprint)
        {
            *seen = input.copy_footprint(&mut flow.live, *seen);
            if let Some(lost) = link.trades.lost_until() {
                flow.live.drop_through(lost, link.trades.iter());
            }
        }
        self.scroll_back(&mut link);
        self.scroll_trades(&mut link, executions);
        self.scroll_depth(&mut link);
        self.feed.trade_history_complete = link.trades_complete;
        self.feed.depth_history_complete = link.depth_complete || link.depth_history.is_none();
        self.feed_link = Some(link);
    }

    /// Reloads bars and the subscription, retaining executions for a new interval on the same
    /// feed key, and the bars, executions and depth history when only a pause ended.
    fn reload(&mut self, link: &mut FeedLink, clock: BarClock) {
        // A resume alone keeps what the chart holds. A trade-based bar cannot be rebuilt from a
        // time, so that interval reloads as before.
        let resumed = std::mem::take(&mut link.resumed)
            && !link.reload_pending
            && !clock.timeframe().is_some_and(|tf| tf.is_trade_based());
        link.reload_pending = false;
        let mut retain_footprint = resumed
            && link.clock == clock
            && link.extended_hours == self.extended_hours
            && link.overnight_hours == self.overnight_hours
            && link.conversion == self.conversion
            && link
                .footprint
                .as_ref()
                .is_some_and(|flow| flow.live.replay_before().is_some());
        let mut retain_trades = (resumed || link.clock != clock)
            && link.extended_hours == self.extended_hours
            && link.overnight_hours == self.overnight_hours
            && link.conversion == self.conversion
            && link.clock.sessions().with_timeframe(Timeframe::Min1)
                == clock.sessions().with_timeframe(Timeframe::Min1)
            && link.instrument.is_some();
        if let Some(id) = link.subscription.take() {
            if let Some((symbol, reset, pending)) = link.inbox.unsubscribe_with_trades(id) {
                retain_trades &= symbol == self.symbol;
                if retain_trades {
                    if reset {
                        retain_footprint = false;
                        link.trades = Trades::new(TRADE_CAPACITY);
                    }
                    link.trades.append(pending, &mut |_, _| ());
                }
            } else {
                retain_trades = false;
            }
            link.feed.unsubscribe(id);
        }
        let resume = resumed && retain_trades;
        retain_footprint &= resume;
        // The feed-wide answer does not depend on the symbol or interval.
        let feed_wide = |request: &Request| matches!(request, Request::Capabilities);
        link.pending.retain(|(_, request, _)| feed_wide(request));
        link.retries.retain(|(_, request, _)| feed_wide(request));
        if link.initial_trades == InitialTrades::Requested {
            link.initial_trades = InitialTrades::Waiting;
        }
        let timeframe = self.timeframe.unwrap_or_default();
        // A changed symbol or conversion drops the instrument of the earlier request: this one
        // describes the chart's symbol, whatever its own `symbol` holds.
        link.latest_page = match &link.instrument {
            None => LatestPage::Waiting,
            Some(known) if supports(known, timeframe) => LatestPage::Requested,
            Some(_) => LatestPage::RuledOut,
        };
        self.legend_instrument = link.instrument.take();
        self.state.price_scale_mut().set_instrument_precision(None);
        self.state.price_scale_mut().set_instrument_ticks(None);
        if retain_trades {
            link.trades.reanchor();
        } else {
            link.trades = Trades::new(TRADE_CAPACITY);
        }
        link.extended_hours = self.extended_hours;
        link.overnight_hours = self.overnight_hours;
        link.conversion = self.conversion.clone();
        for study in self.studies.indicators() {
            for input in study.order_flow_inputs() {
                if !retain_footprint || !input.is_footprint() {
                    input.clear();
                }
            }
        }
        link.study_inputs
            .retain(|(input, _)| retain_footprint && input.is_footprint());
        link.footprint_input = None;
        link.time = None;
        link.pushed_from = None;
        link.order_book = None;
        link.order_queue = None;
        if !resume {
            link.depth_history.iter_mut().for_each(DepthHistory::clear);
        }
        link.depth_complete = false;
        link.footprints_stopped = false;
        link.footprint_unavailable.clear();
        link.footprint_unpriced.clear();
        if !resume {
            link.declared_unpriced.clear();
            link.footprints_complete = false;
            link.footprint = link
                .footprint(None, &[])
                .map(crate::data::FootprintState::new);
        }
        (link.bar_cursor, link.trade_cursor, link.depth_cursor) = (None, None, None);
        link.trades_complete = false;
        link.trades.from_start &= retain_trades;
        self.set_quote(None);
        link.paging_stopped = false;
        link.clock = clock;
        link.rebuild_bubbles(&[]);
        if resume {
            // The last bar may have missed trades while paused: the page or the stream rebuilds it.
            let last = self.pop_bars(SeriesId::MAIN, 1);
            link.resumed_from = last.first().map(|bar| link.clock.bar_open(bar.time));
            let held = self.bars(SeriesId::MAIN);
            link.declared_unpriced.retain(|open| {
                held.binary_search_by_key(open, |bar| link.clock.bar_open(bar.time))
                    .is_ok()
            });
            link.footprint_unpriced.extend(&link.declared_unpriced);
            // Kept bars from the stream are history now: the latest page counts their trades too.
            self.from_ticks.clear();
        } else {
            // Timestamp anchors survive the empty interval between history requests.
            self.replace_main_data(Vec::new());
            link.non_trade_bars = false;
            link.resumed_from = None;
        }
        self.feed = FeedState::default();
        if link.capabilities.is_none() && link.pending.is_empty() && link.retries.is_empty() {
            let reply = link.reply(Request::Capabilities);
            link.feed.capabilities(reply);
        }
        if self.symbol.is_empty() {
            return;
        }
        let reply = link.reply(Request::Resolve);
        resolve(&*link.feed, &self.symbol, self.conversion.as_deref(), reply);
        match link.latest_page {
            // The answer may rule the interval out: its history waits for it.
            LatestPage::Waiting => self.feed.loading_history = true,
            LatestPage::Requested => self.request_latest(link),
            LatestPage::RuledOut => self.rule_out(link),
        }
    }

    /// Asks for the latest page of history.
    fn request_latest(&mut self, link: &mut FeedLink) {
        self.feed.loading_history = true;
        let request = HistoryRequest {
            symbol: self.symbol.clone(),
            timeframe: self.timeframe.unwrap_or_default(),
            clock: link.clock.clone(),
            before: None,
            since: None,
            count: link.initial_bars,
            extended_hours: self.extended_hours,
            overnight_hours: self.overnight_hours,
            adjusted: link.adjusted,
            conversion: self.conversion.clone(),
        };
        let reply = link.reply(Request::History {
            request: request.clone(),
            scroll_back: false,
            before_reset: false,
        });
        link.feed.history(request, reply);
    }

    /// Shows no bars for an interval the instrument rules out, and drops any history requested
    /// for it under the previous answer.
    fn rule_out(&mut self, link: &mut FeedLink) {
        let history = |request: &Request| matches!(request, Request::History { .. });
        link.pending.retain(|(_, request, _)| !history(request));
        link.retries.retain(|(_, request, _)| !history(request));
        self.replace_main_data(Vec::new());
        link.resumed_from = None;
        self.feed.loading_history = false;
        self.feed.last_error = Some(FeedError::NotSupported);
    }

    /// Subscribes to live updates once the symbol resolved, asks for the latest page unless
    /// `reload` already did, and starts eager trade history. An interval the instrument rules out
    /// gets none of them.
    fn subscribe(&mut self, link: &mut FeedLink, instrument: Instrument) {
        self.state
            .price_scale_mut()
            .set_instrument_precision(crate::scales::instrument_price_precision(&instrument));
        self.state
            .price_scale_mut()
            .set_instrument_ticks(Some(&instrument));
        let timeframe = self.timeframe.unwrap_or_default();
        let allowed = supports(&instrument, timeframe);
        link.instrument = Some(instrument);
        self.readout_revision = crate::model::next_revision();
        if link.footprint.as_ref().is_some_and(|flow| {
            flow.live.replay_before().is_some()
                && Some(flow.live.tick_size()) != link.instrument.as_ref().and_then(|i| i.tick_size)
        }) {
            link.footprint_unpriced.clone_from(&link.declared_unpriced);
            link.footprint = link
                .footprint(None, &self.state.data().bars)
                .map(crate::data::FootprintState::new);
            link.footprints_complete = false;
            link.footprints_stopped = false;
            link.footprint_unavailable.clear();
        }
        link.rebuild_bubbles(&self.state.data().bars);
        if !allowed {
            self.rule_out(link);
            return;
        }
        if link.latest_page != LatestPage::Requested {
            self.request_latest(link);
        }
        let tick_size = link.instrument.as_ref().and_then(|i| i.tick_size);
        for (input, _) in &link.study_inputs {
            input.set_tick_size(tick_size);
        }
        let sink = link.inbox.subscribe(
            self.symbol.clone(),
            link.clock.clone(),
            TRADE_CAPACITY,
            tick_size,
        );
        // A feed may replay retained executions on resubscribing: the kept bars count them.
        if let Some(from) = link.resumed_from {
            link.inbox.drop_trades_before(sink.id, from);
        }
        let config = link.depth_history.as_ref().map(|h| h.config().clone());
        link.inbox.sample_depth(sink.id, config);
        link.inbox.study_inputs(
            sink.id,
            link.study_inputs
                .iter()
                .map(|(input, _)| input.clone())
                .collect(),
        );
        link.subscription = Some(sink.id);
        let subscription = Subscription {
            id: sink.id,
            symbol: self.symbol.clone(),
            timeframe,
            clock: link.clock.clone(),
            extended_hours: self.extended_hours,
            overnight_hours: self.overnight_hours,
            adjusted: link.adjusted,
            conversion: self.conversion.clone(),
            sink,
        };
        link.feed.subscribe(subscription);
        if !self.trade_history_on_demand
            || timeframe.is_trade_based()
            || self.market_replay.is_some()
        {
            self.request_latest_trades(link);
        }
    }

    fn request_latest_trades(&self, link: &mut FeedLink) {
        link.initial_trades = InitialTrades::Requested;
        let request = TradeRequest {
            symbol: self.symbol.clone(),
            before: None,
            since: None,
            count: TRADE_CAPACITY,
            conversion: self.conversion.clone(),
        };
        let reply = link.reply(Request::Trades(request.clone()));
        link.feed.trades(request, reply);
    }

    /// Match exact opens on the accepted page. As in the merge, a streamed candle
    /// wins over conflicting history, but a candle built from ticks can join the page.
    fn unpriced_opens(
        &self,
        asked: &HistoryRequest,
        page: &mut HistoryPage,
    ) -> Vec<chrono::DateTime<chrono::Utc>> {
        if page.unpriced_footprints.is_empty() || asked.timeframe.is_trade_based() {
            return Vec::new();
        }
        let held = self.bars(SeriesId::MAIN);
        let mut unpriced = Vec::new();
        page.unpriced_footprints.sort_unstable();
        for bar in &page.bars {
            let open = asked.clock.bar_open(bar.time);
            if asked.since.is_some_and(|since| open < since)
                || page.unpriced_footprints.binary_search(&open).is_err()
                || !crate::data::merge::valid(bar)
                || bar.is_whitespace()
            {
                continue;
            }
            if let Ok(i) = held.binary_search_by_key(&open, |b| asked.clock.bar_open(b.time))
                && !self.from_ticks.contains_key(&held[i].time)
                && !same_values(&held[i], bar)
            {
                continue;
            }
            unpriced.push(open);
        }
        unpriced
    }

    /// Merges a page of history and ends scroll-back when the feed has nothing older. An empty
    /// page that names where older bars continue moves the boundary there instead.
    fn apply_page(
        &mut self,
        link: &mut FeedLink,
        asked: &HistoryRequest,
        mut page: HistoryPage,
        scroll_back: bool,
    ) {
        // The oldest bars were evicted since the page was asked for: merged, it would leave
        // the evicted bars as a gap. `scroll_back` asks again before the oldest bar held.
        if scroll_back && asked.before != self.scroll_back_before(link) {
            self.feed.loading_history = false;
            return;
        }
        let received = page.bars.len();
        page.bars.retain(|bar| {
            asked
                .before
                .is_none_or(|before| link.clock.bar_open(bar.time) < before)
        });
        if scroll_back && page.bars.len() < received {
            log::warn!(
                "the feed of {} sent bars at or after the requested before; those bars were dropped",
                self.symbol
            );
        }
        // Kept bars that end before the latest page would leave a hole scroll-back never fills.
        if !scroll_back
            && let Some(from) = link.resumed_from
            && page
                .bars
                .iter()
                .map(|bar| link.clock.bar_open(bar.time))
                .min()
                .is_some_and(|oldest| oldest > from)
        {
            let kept = self
                .bars(SeriesId::MAIN)
                .partition_point(|bar| link.clock.bar_open(bar.time) < from);
            self.remove_oldest_bars(SeriesId::MAIN, kept);
        }
        let oldest = self.bars(SeriesId::MAIN).first().map(|bar| bar.time);
        let empty = page.bars.is_empty();
        link.non_trade_bars |= !empty;
        let continuation = page.continue_before.filter(|_| empty);
        if let Some(error) = non_progressing(asked.before, continuation) {
            link.paging_stopped = true;
            self.feed.last_error = Some(error);
        }
        link.bar_cursor = continuation
            .filter(|_| !link.paging_stopped)
            .map(|at| (at, oldest));
        self.feed.history_complete |= (page.end_of_history
            || (empty && page.continue_before.is_none()))
            && !self.bar_limit_reached();
        // From the start on, a held bar the page holds with the same values is history, so the
        // stream starts at the oldest held bar the page lacks or holds with other values.
        link.pushed_from = link.pushed_from.and_then(|from| {
            let held = self.bars(SeriesId::MAIN);
            held[held.partition_point(|bar| bar.time < from)..]
                .iter()
                .find(|bar| {
                    !(page.bars.iter().rev())
                        .find(|paged| paged.time == bar.time)
                        .is_some_and(|paged| same_values(paged, bar))
                })
                .map(|bar| bar.time)
        });
        let unpriced = self.unpriced_opens(asked, &mut page);
        let incoming = page.bars.into_iter().map(|bar| (bar, Origin::History));
        self.apply_by(&link.clock, incoming.collect());
        if !unpriced.is_empty() {
            let held = self.bars(SeriesId::MAIN);
            for open in unpriced {
                if let Ok(i) = held.binary_search_by_key(&open, |bar| link.clock.bar_open(bar.time))
                    && !held[i].is_whitespace()
                    && !self.from_ticks.contains_key(&held[i].time)
                {
                    link.declared_unpriced.insert(open);
                    link.footprint_unpriced.insert(open);
                }
            }
            link.discard_unpriced_footprints();
        }
        // Paged executions on a trade-based interval fill the bars they rebuild.
        if link.footprint.is_some() && link.clock.timeframe().is_some_and(|tf| tf.is_trade_based())
        {
            link.footprint = link
                .footprint(None, &self.state.data().bars)
                .map(crate::data::FootprintState::new);
        }
        let older = self.bars(SeriesId::MAIN).first().map(|bar| bar.time) < oldest;
        // A nonempty page with no valid bar older than the oldest held would be requested
        // again on every frame.
        let stale = scroll_back && !empty && !older && !self.bar_limit_reached();
        if stale {
            log::warn!(
                "the feed of {} sent no valid bar older than the oldest one held; scroll-back ended",
                self.symbol
            );
        }
        self.feed.loading_history = false;
        self.feed.history_complete |= stale;
        self.data_loaded(SeriesId::MAIN);
    }

    /// Retries transient failures, retaining the exact page boundary and independent attempts.
    fn request_failed(
        &mut self,
        link: &mut FeedLink,
        request: Request,
        failures: u32,
        error: FeedError,
        now: f64,
    ) {
        log::warn!("feed request for {} failed: {error}", self.symbol);
        if matches!(request, Request::History { .. }) {
            self.feed.loading_history = false;
        }
        if error.is_recoverable() {
            let delay = retry_delay(failures, &error);
            link.retries.push((
                now + delay.as_secs_f64(),
                request,
                failures.saturating_add(1),
            ));
        } else if matches!(request, Request::Footprints(_)) {
            link.footprints_stopped = true;
        } else if matches!(request, Request::Depth(_)) {
            link.depth_complete = true;
            if error == FeedError::NotSupported {
                return;
            }
        } else {
            link.paging_stopped = true;
        }
        self.feed.last_error = Some(error);
    }

    /// Puts a page of older trades in front of the held ones. A page that ends history, names a
    /// continuation, or adds nothing before a boundary it was asked for cannot move it, so the
    /// same request is never repeated. A page that ends history also confirms that the held trades
    /// start where trade history starts. A `reset` in the same drain discards the held trades, so
    /// the page then leaves the order-flow inputs as the reset cleared them.
    fn apply_trades(
        &mut self,
        link: &mut FeedLink,
        asked: &TradeRequest,
        page: TradePage,
        reset: bool,
    ) {
        let empty = page.trades.is_empty();
        let continuation = page.continue_before.filter(|_| empty);
        if let Some(error) = non_progressing(asked.before, continuation) {
            link.trades_complete = true;
            self.feed.last_error = Some(error);
            return;
        }
        let end = page.end_of_history || (empty && page.continue_before.is_none());
        // The oldest held trade's bar is complete once nothing is left before it.
        let reached_start = end && !link.trades.from_start;
        let confirmed = reached_start
            && link.trades.unconfirmed_page_start().is_some()
            && !link.clock.timeframe().is_some_and(|tf| tf.is_trade_based());
        link.trades.from_start |= end;
        let unproven = (link.trades.left_out_at(), link.trades.retained_until());
        let bubbles = &mut link.bubbles;
        let prepared_before = link
            .footprint
            .as_ref()
            .and_then(|flow| flow.live.prepared_before());
        let coverage = prepared_before.and_then(|prepared| {
            let from = if end {
                Some(chrono::DateTime::<chrono::Utc>::MIN_UTC)
            } else {
                page.trades.iter().map(|t| t.ts).min()
            }?;
            let valid_range = page.trades.iter().all(|t| {
                asked.before.is_none_or(|before| t.ts < before)
                    && asked.since.is_none_or(|since| t.ts >= since)
            });
            let until = |boundary: Option<chrono::DateTime<chrono::Utc>>| {
                boundary.map(|at| {
                    if end
                        || asked.before.is_none()
                        || page.trades.iter().any(|trade| trade.ts == at)
                    {
                        at.checked_add_signed(chrono::TimeDelta::nanoseconds(1))
                            .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC)
                    } else {
                        at
                    }
                })
            };
            valid_range.then_some((
                // Raw replies rebuild only the suffix after the prepared cutoff. They cannot
                // certify internal prepared gaps whose executions are not accumulated here.
                from.max(prepared).max(asked.since.unwrap_or(from)),
                asked
                    .before
                    .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC),
                until(link.trades.iter().next().map(|t| t.ts)),
                // A live trade stamped inside the retained tape marks no boundary.
                until(
                    (link.trades.live())
                        .find(|t| unproven.1.is_none_or(|tape| t.ts >= tape))
                        .map(|t| t.ts),
                ),
            ))
        });
        let mut tail_changed = false;
        let mut changed = false;
        let tick_size = link.instrument.as_ref().and_then(|i| i.tick_size);
        let fold = &mut |trade: &Tick, added| {
            changed |= added;
            if added {
                FeedLink::note_unpriced_trade(
                    &mut link.footprint_unpriced,
                    &link.footprint_unavailable,
                    &link.clock,
                    tick_size,
                    trade,
                );
            }
            tail_changed |= prepared_before.is_some_and(|before| trade.ts >= before);
            bubbles.iter_mut().for_each(|b| b.fold(trade, added));
        };
        let rejected = link.trades.prepend(page.trades, fold);
        self.feed.rejected_bars += rejected;
        // A page that only leaves executions out, or fills the time after the retained ones with
        // none, adds none, yet the held ones then prove less or more.
        let cut = (link.trades.left_out_at(), link.trades.retained_until()) != unproven;
        if let Some(flow) = link
            .footprint
            .as_mut()
            .filter(|flow| flow.live.replay_before().is_some())
        {
            if rejected == 0
                && let Some((from, end, oldest, live)) = coverage
            {
                // Frozen gaps need prepared rows or reload: the tape can only certify its suffix.
                let from = from.max(flow.live.replay_before().unwrap_or(from));
                // Prepend admits older trades and the latest reconnect; it discards other overlaps.
                flow.live
                    .cover_missing(from, end.min(oldest.unwrap_or(end)));
                if let Some(retained) = unproven.1 {
                    flow.live
                        .cover_missing(from.max(retained), end.min(live.unwrap_or(end)));
                }
            }
            if tail_changed || (changed && flow.live.prepared_before().is_none()) {
                flow.live.rebuild_prepared(&link.trades);
            } else {
                flow.live.refresh_prepared_gap(&link.trades);
            }
        } else if (changed || reached_start || cut) && link.footprint.is_some() {
            link.footprint = link
                .footprint(None, &self.state.data().bars)
                .map(crate::data::FootprintState::new);
        }
        for (input, _) in link.study_inputs.iter().filter(|_| !reset) {
            // A prepared footprint input keeps the executions it received: only a page that
            // changes executions from the cutoff on rebuilds it, as it does the chart's footprint.
            let prepared = prepared_before.is_some() && input.is_footprint();
            let rebuild = if prepared {
                tail_changed
            } else {
                // Spread and book sources ignore a rebuild.
                changed || (confirmed && !input.is_footprint())
            };
            if rebuild {
                input.replace_trades(
                    &link.clock,
                    &link.trades,
                    &self.state.data().bars,
                    link.footprint.as_ref(),
                );
            } else if prepared {
                if rejected == 0
                    && let Some((from, end, oldest, live)) = coverage
                {
                    // The store's losses can include executions the input never received, so the
                    // page proves its coverage only after the newest of them.
                    let from = link.trades.lost_until().map_or(from, |lost| {
                        from.max(
                            lost.checked_add_signed(chrono::TimeDelta::nanoseconds(1))
                                .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC),
                        )
                    });
                    input.cover_footprint(from, end.min(oldest.unwrap_or(end)));
                    if let Some(retained) = unproven.1 {
                        input.cover_footprint(from.max(retained), end.min(live.unwrap_or(end)));
                    }
                }
                input.refresh_footprint_coverage(&link.trades, None, None);
            }
        }
        link.discard_unpriced_footprints();
        if !reset
            && rejected == 0
            && let Err(error) = self.fill_unavailable_footprints(link)
        {
            self.feed.last_error = Some(error);
        }
        link.trade_cursor = continuation;
        link.trades_complete |=
            // The latest page can repeat a retained tape without reaching its oldest execution.
            end || (continuation.is_none() && !changed && asked.before.is_some());
    }

    /// The start of the range to ask for below `before`: the time `scroll_to_time` is heading
    /// for, while it lies before `before`. A kept left edge asks by count alone: the bar of the
    /// new interval that holds its time can open before it, and an empty range would end the
    /// history.
    fn range_start(
        &self,
        before: chrono::DateTime<chrono::Utc>,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        self.pending_scroll_time
            .filter(|time| *time < before && self.pending_left_edge.is_none())
    }

    /// A prepared footprint (also a study's) can draw without individual executions. Let its
    /// first page answer before falling back to raw trades. A drawing or chart type with no
    /// prepared-page reader needs the tape unless the chart already holds prepared rows.
    fn needs_initial_trades(&self, link: &FeedLink, executions: bool) -> bool {
        if !self.trade_history_on_demand
            || link.initial_trades == InitialTrades::Wanted
            || self.chart_type == ChartType::Range
            || link.bubbles.is_some()
        {
            return true;
        }
        // A session profile without a valid instrument grid cannot request prepared history.
        let mut wants_prepared = self.chart_requests_footprints()
            && (self.chart_type == ChartType::VolumeFootprint
                || link.footprint_tick_size().is_some());
        for (input, _) in &link.study_inputs {
            if input.is_footprint() {
                wants_prepared = true;
            } else if input
                .services()
                .contains(&crate::model::FeedService::LiveTrades)
            {
                return true;
            }
        }
        (executions || wants_prepared)
            && (!link.footprint_unavailable.is_empty()
                || ((!wants_prepared || link.footprints_stopped || link.footprints_complete)
                    && link
                        .footprint
                        .as_ref()
                        .is_none_or(|flow| flow.live.prepared_before().is_none())))
    }

    /// Pages older trades for the visible tape or a refused span needed by a footprint consumer.
    fn scroll_trades(&mut self, link: &mut FeedLink, executions: bool) {
        if link.initial_trades != InitialTrades::Requested {
            if link.subscription.is_some() && self.needs_initial_trades(link, executions) {
                self.request_latest_trades(link);
            }
            return;
        }
        // A page never evicts newer trades, so a full store takes no older ones.
        link.trades_complete |= link.trades.room() == 0;
        let consumed = link.bubbles.is_some()
            || (executions && link.footprint.is_some())
            || !link.study_inputs.is_empty();
        let asking = |r: &Request| matches!(r, Request::Trades(_));
        if !consumed
            || link.trades_complete
            || link.subscription.is_none()
            || link.pending.iter().any(|(_, r, _)| asking(r))
            || link.retries.iter().any(|(_, r, _)| asking(r))
        {
            return;
        }
        let Some(before) = [link.trades.oldest(), link.trade_cursor]
            .into_iter()
            .flatten()
            .min()
        else {
            return;
        };
        let visible = self.older_bars_drawn
            && self
                .state
                .shown()
                .get(self.state.visible_range().0)
                .is_some_and(|bar| bar.time <= before);
        if !visible && !self.needs_older_footprint_trades(link, before) {
            return;
        }
        let request = TradeRequest {
            symbol: self.symbol.clone(),
            before: Some(before),
            since: self.range_start(before),
            count: link.trades.room().min(TRADE_CAPACITY),
            conversion: self.conversion.clone(),
        };
        let reply = link.reply(Request::Trades(request.clone()));
        link.feed.trades(request, reply);
    }

    /// Depth pages have their own boundary and completion state, independent of bar history.
    fn scroll_depth(&mut self, link: &mut FeedLink) {
        if link.depth_complete
            || link.subscription.is_none()
            || link
                .pending
                .iter()
                .any(|(_, r, _)| matches!(r, Request::Depth(_)))
            || link
                .retries
                .iter()
                .any(|(_, r, _)| matches!(r, Request::Depth(_)))
        {
            return;
        }
        let Some(history) = &link.depth_history else {
            return;
        };
        let Some(tick) = link
            .instrument
            .as_ref()
            .and_then(|i| i.tick_size)
            .filter(|t| t.is_finite() && *t > 0.0)
        else {
            return;
        };
        let before = history
            .columns()
            .next()
            .map(|c| c.time)
            .into_iter()
            .chain(link.depth_cursor)
            .min();
        // Pages entirely before the retention would be pruned immediately.
        let since = history.retention_start();
        if before
            .zip(since)
            .is_some_and(|(before, since)| before <= since)
        {
            return;
        }
        if let Some(before) = before
            && (!self.older_bars_drawn
                || self
                    .state
                    .shown()
                    .get(self.state.visible_range().0)
                    .is_none_or(|bar| bar.time > before))
        {
            return;
        }
        let mut request = DepthRequest::new(
            self.symbol.clone(),
            history.config().page_columns(),
            history.config().clone(),
            tick,
        );
        request.before = before;
        request.since = before
            .and_then(|before| self.range_start(before))
            .max(since);
        request.conversion = self.conversion.clone();
        let reply = link.reply(Request::Depth(request.clone()));
        link.feed.depth_history(request, reply);
    }

    /// Whether the main series holds as many bars as its limit keeps after an eviction. Paging
    /// stops there, since older bars that took the series past the limit would be evicted first.
    fn bar_limit_reached(&self) -> bool {
        self.bar_limit(SeriesId::MAIN).is_some_and(|limit| {
            self.bars(SeriesId::MAIN).len() >= crate::widget::series::kept_bars(limit)
        })
    }

    /// Where the page before the oldest bar starts: that bar's slot, or the continuation an
    /// empty page named while that bar was the oldest. An eviction lapses the continuation.
    fn scroll_back_before(&self, link: &FeedLink) -> Option<chrono::DateTime<chrono::Utc>> {
        let first = self.bars(SeriesId::MAIN).first().map(|bar| bar.time);
        // Stored bars keep the feed's stamp, any instant inside the slot.
        let oldest = first.map(|time| link.clock.bar_open(time));
        let cursor = (link.bar_cursor)
            .filter(|(_, held)| *held == first)
            .map(|(at, _)| at);
        [oldest, cursor].into_iter().flatten().min()
    }

    /// Asks for the page before the oldest bar once the view nears it.
    fn scroll_back(&mut self, link: &mut FeedLink) {
        let feed = &self.feed;
        if feed.loading_history
            || feed.history_complete
            || link
                .retries
                .iter()
                .any(|(_, request, _)| matches!(request, Request::History { .. }))
            || link.paging_stopped
            || !self.older_bars_drawn
            || self.bar_limit_reached()
        {
            return;
        }
        let Some(before) = self.scroll_back_before(link) else {
            return;
        };
        if self.symbol.is_empty() || self.state.visible_range().0 >= SCROLL_BACK_MARGIN {
            return;
        }
        let request = HistoryRequest {
            symbol: self.symbol.clone(),
            timeframe: self.timeframe.unwrap_or_default(),
            clock: link.clock.clone(),
            before: Some(before),
            since: self.range_start(before),
            count: link.initial_bars.max(MIN_SCROLL_BACK_PAGE),
            extended_hours: self.extended_hours,
            overnight_hours: self.overnight_hours,
            adjusted: link.adjusted,
            conversion: self.conversion.clone(),
        };
        self.feed.loading_history = true;
        let reply = link.reply(Request::History {
            request: request.clone(),
            scroll_back: true,
            before_reset: false,
        });
        link.feed.history(request, reply);
    }
}

/// The error for a continuation `at` that does not lie before the `before` it was asked for,
/// which would repeat the request.
pub(super) fn non_progressing(
    before: Option<chrono::DateTime<chrono::Utc>>,
    at: Option<chrono::DateTime<chrono::Utc>>,
) -> Option<FeedError> {
    let (before, at) = (before?, at?);
    (at >= before).then(|| {
        FeedError::InvalidData(format!(
            "continuation {at} does not lie before the requested {before}"
        ))
    })
}

/// Whether `instrument` allows asking for bars of `timeframe`.
fn supports(instrument: &Instrument, timeframe: Timeframe) -> bool {
    instrument
        .supported_timeframes
        .as_ref()
        .is_none_or(|supported| supported.contains(&timeframe))
}

/// The result an answer carries; the key it came under names its type.
fn result<T: 'static>(answer: Answer) -> Result<T, FeedError> {
    match answer.downcast::<Result<T, FeedError>>() {
        Ok(result) => *result,
        Err(_) => Err(FeedError::Other("answer of another request".into())),
    }
}
