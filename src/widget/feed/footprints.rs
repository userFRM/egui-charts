//! Prepared pages use the normal request lifecycle and retain their rows outside the tape.

use super::pump::non_progressing;
use super::{
    FOOTPRINT_BARS, FOOTPRINT_ROWS, FeedLink, MIN_SCROLL_BACK_PAGE, Request, SCROLL_BACK_MARGIN,
};
use crate::data::{
    FeedError, Footprint, FootprintPage, FootprintRequest, FootprintState, StudyDataRequest,
    UnpricedReason,
};
use crate::model::ChartType;
use crate::widget::Chart;
use chrono::{DateTime, TimeDelta, Utc};

impl Chart {
    /// Sizes the first prepared footprint page from the visible bars plus up to one viewport
    /// of prefetch, widened for visible profile sessions, footprint studies and profile anchors.
    /// By default it uses the initial candle count. Set before showing the chart; it survives
    /// feed replacement and does not cancel outstanding pages, shorten candle history or change trade demand.
    pub fn set_footprint_history_by_view(&mut self, enabled: bool) {
        self.footprint_history_by_view = enabled;
    }

    fn footprint_by_view(&self) -> bool {
        self.footprint_history_by_view && self.replay.is_none() && self.market_replay.is_none()
    }

    pub(super) fn chart_reads_executions(&self) -> bool {
        self.chart_type == ChartType::VolumeFootprint
            || (cfg!(feature = "studies") && self.chart_type == ChartType::SessionVolumeProfile)
            || (!self.chart_type.is_time_independent()
                && (self.chart_type_params.bar_volume_labels
                    || self.chart_type_params.bar_delta_labels))
    }

    pub(super) fn chart_requests_footprints(&self) -> bool {
        self.chart_reads_executions()
            && (self.replay.is_none() || self.chart_type == ChartType::VolumeFootprint)
    }

    pub(in crate::widget) fn can_scroll_prepared_footprints(&self) -> bool {
        self.footprint_by_view()
            && self.feed_link.as_ref().is_some_and(|link| {
                !link.paused
                    && !link.reload_pending
                    && !link.resumed
                    && link
                        .footprint
                        .as_ref()
                        .is_some_and(|flow| flow.live.prepared_before().is_some())
                    // Pane input can change the calendar after the pump checked this binding.
                    && link.clock == self.bar_clock()
            })
    }

    /// Inclusive bar opens needed by the chart and its footprint consumers.
    fn footprint_demand(&self, studies: bool) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let shown = self.state.shown();
        let (first, end) = self.state.visible_range();
        #[cfg(feature = "studies")]
        let (first, end) = if self.chart_type == ChartType::SessionVolumeProfile
            && self.replay.is_none()
            && let Some(sessions) = self.execution_profile_ranges(first..end)
            && let Some(start) = sessions.ranges().first()
            && let Some(until) = sessions.ranges().iter().map(|r| r.end).max()
        {
            // The profile sums whole sessions touching the view, including offscreen bars.
            (
                first.min(shown.partition_point(|bar| bar.time < start.start)),
                end.max(shown.partition_point(|bar| bar.time < until)),
            )
        } else {
            (first, end)
        };
        let viewport = self.chart_requests_footprints() || studies;
        let mut from = shown.get(first).filter(|_| viewport).map(|bar| bar.time);
        let mut through = end
            .checked_sub(1)
            .and_then(|i| shown.get(i))
            .filter(|_| viewport)
            .map(|b| b.time);
        if studies {
            let main = StudyDataRequest {
                symbol: String::new(),
                timeframe: None,
                metric: None,
            };
            let bars = &self.state.data().bars;
            for study in self.studies.indicators() {
                if study.order_flow_inputs().iter().any(|i| i.is_footprint()) {
                    let start = study
                        .data_start(&main)
                        .or_else(|| bars.first().map(|b| b.time));
                    from = from.into_iter().chain(start).min();
                }
            }
            through = bars.last().map(|b| b.time).or(through);
        }
        #[cfg(feature = "drawings")]
        if self.footprint_by_view()
            && !self.drawings.is_hidden()
            && !self.drawings.drawings.is_empty()
        {
            let interval = self.timeframe.unwrap_or_default().as_str();
            for span in self
                .drawings
                .unfiltered_drawings()
                .filter(|drawing| drawing.is_visible_on_timeframe(&interval))
                .filter_map(|drawing| drawing.execution_span(shown))
            {
                from = from.into_iter().chain(span.first().map(|b| b.time)).min();
                through = through.into_iter().chain(span.last().map(|b| b.time)).max();
            }
        }
        from.into_iter()
            .chain(self.pending_scroll_time)
            .min()
            .zip(through)
    }

    /// A refused span needs older trades only while it overlaps active footprint demand
    /// and the tape has not passed its oldest needed bar.
    pub(super) fn needs_older_footprint_trades(
        &self,
        link: &FeedLink,
        before: DateTime<Utc>,
    ) -> bool {
        let gaps = &link.footprint_unavailable;
        let Some(&(first, _)) = gaps.first() else {
            return false;
        };
        let oldest = link.clock.instant_open(before);
        if oldest < first {
            return false;
        }
        let studies = link
            .study_inputs
            .iter()
            .any(|(input, _)| input.is_footprint());
        let Some((from, through)) = self.footprint_demand(studies) else {
            return false;
        };
        let from = link.clock.bar_open(from);
        let end = oldest.min(through);
        let i = gaps.partition_point(|&(_, until)| until <= from);
        from <= end && gaps.get(i).is_some_and(|&(start, _)| start <= end)
    }

    fn initial_footprint_count(&self, studies: bool, limit: usize) -> usize {
        // No time bounds yet: the source, not the last visible candle, owns the live join.
        // A restored view can be far behind it. Page that view by time once the join is known.
        let (first, end) = self.state.visible_range();
        let width = if first < end {
            end - first
        } else {
            self.desired_visible_bars
                .unwrap_or_else(|| self.get_visible_bars())
                .max(1)
        };
        let wanted = self
            .footprint_demand(studies)
            .map_or(width, |(from, through)| {
                let bars = &self.state.data().bars;
                let first = bars.partition_point(|bar| bar.time < from);
                bars.partition_point(|bar| bar.time <= through)
                    .saturating_sub(first)
                    .max(width)
            });
        wanted
            .saturating_add(width.min(SCROLL_BACK_MARGIN))
            .min(limit)
    }

    pub(in crate::widget) fn scroll_footprints(&mut self) {
        let Some(link) = self.feed_link.as_ref() else {
            return;
        };
        let studies = link
            .study_inputs
            .iter()
            .any(|(input, _)| input.is_footprint());
        let cutoff = link
            .footprint
            .as_ref()
            .and_then(|flow| flow.live.prepared_before());
        // A profile can keep reading the prepared rows after switching back to candles.
        // Don't start a new prepared page for an otherwise raw-only drawing.
        let reader = self.chart_requests_footprints()
            || studies
            || (self.footprint_by_view() && cutoff.is_some());
        if !reader
            || link.clock.timeframe().is_none_or(|tf| tf.is_trade_based())
            || link.footprints_stopped
            || link.subscription.is_none()
            || link
                .pending
                .iter()
                .any(|(_, r, _)| matches!(r, Request::Footprints(_)))
            || link
                .retries
                .iter()
                .any(|(_, r, _)| matches!(r, Request::Footprints(_)))
        {
            return;
        }
        let Some(tick_size) = link.footprint_tick_size() else {
            return;
        };
        // An unavailable first answer gives paging a cursor, not a prepared/live join.
        let cutoff = cutoff.or_else(|| link.footprint_unavailable.last().map(|&(_, end)| end));
        let (before, since) = if let Some(cutoff) = cutoff {
            let Some((from, through)) = self.footprint_demand(studies) else {
                return;
            };
            // The bar the cutoff joins holds the live executions.
            let boundary = link.clock.instant_open(cutoff);
            let before =
                (link.clock.next_open(through)).map_or(boundary, |next| next.min(boundary));
            let Some((from, before)) = link.footprint_gap(link.clock.bar_open(from), before) else {
                return;
            };
            if !studies
                && !self.older_bars_drawn
                && link
                    .footprint
                    .as_ref()
                    .and_then(|flow| flow.view().covered_from())
                    .is_some_and(|held| before <= held)
            {
                return;
            }
            (Some(before), Some(from))
        } else {
            if link.footprints_complete {
                return;
            }
            (None, None)
        };
        let request = FootprintRequest {
            symbol: self.symbol.clone(),
            timeframe: link.clock.timeframe().unwrap(),
            clock: link.clock.clone(),
            tick_size,
            ticks_per_row: 1,
            before,
            since,
            count: if before.is_some() {
                link.initial_bars.max(MIN_SCROLL_BACK_PAGE)
            } else if self.footprint_by_view() {
                self.initial_footprint_count(studies, link.initial_bars)
            } else {
                link.initial_bars
            },
            extended_hours: self.extended_hours,
            overnight_hours: self.overnight_hours,
            adjusted: link.adjusted,
            conversion: self.conversion.clone(),
        };
        let link = self.feed_link.as_mut().unwrap();
        let reply = link.reply(Request::Footprints(request.clone()));
        link.feed.footprints(request, reply);
    }

    pub(super) fn apply_footprints(
        &mut self,
        link: &mut FeedLink,
        request: &FootprintRequest,
        page: FootprintPage,
    ) {
        let result = self.merge_footprints(link, request, page);
        if let Err(error) = result {
            link.footprints_stopped = true;
            self.feed.last_error = Some(error);
        }
    }

    fn merge_footprints(
        &mut self,
        link: &mut FeedLink,
        request: &FootprintRequest,
        page: FootprintPage,
    ) -> Result<(), FeedError> {
        let invalid = |message: &str| FeedError::InvalidData(message.to_owned());
        let available = page.is_available();
        let partial = page.partial_slots().is_some();
        let supplied = available || partial;
        let empty = page.bars.is_empty();
        if !supplied && (!empty || page.continue_before.is_none() || page.end_of_history) {
            return Err(invalid(
                "unavailable footprint history must name a span and carry no bars or end-of-history claim",
            ));
        }
        if page.bars.len() > request.count {
            return Err(invalid("footprint page exceeds the requested bar count"));
        }
        if let Some(slots) = page.partial_slots()
            && (empty
                || slots.is_empty()
                || slots.len() > page.bars.len()
                || link.clock.bar_open(page.complete_before) != page.complete_before)
        {
            return Err(invalid(
                "partial footprint history requires supplied slots and an aligned cutoff",
            ));
        }
        // Marked slots must be sealed; an unmarked boundary bar can still seed live trades.
        let partial_end = (partial && request.before.is_none()).then(|| {
            request
                .clock
                .instant_open(page.complete_before)
                .min(page.complete_before)
        });
        // The bar of the last execution the page can hold: on a daily or longer clock with a
        // session a bar opening after the cutoff can hold executions before it.
        let last = (page
            .complete_before
            .checked_sub_signed(TimeDelta::nanoseconds(1)))
        .map(|last| request.clock.instant_open(last));
        if page.bars.iter().any(|bar| {
            request.before.is_some_and(|before| bar.time >= before)
                || request.since.is_some_and(|since| bar.time < since)
                || last.is_none_or(|last| bar.time > last)
        }) || partial_end.is_some_and(|end| {
            page.partial_slots()
                .is_some_and(|slots| slots.iter().any(|&slot| slot >= end))
        }) {
            return Err(invalid(
                "footprint page lies outside its requested range or execution cutoff",
            ));
        }
        let continuation = page.continue_before.filter(|_| empty);
        if let Some(error) = non_progressing(request.before, continuation) {
            return Err(error);
        }
        let from = page
            .bars
            .iter()
            .map(|bar| bar.time)
            .min()
            .or(continuation)
            .or(request.since.filter(|_| empty));
        let Some(from) = from else {
            // A legacy empty terminal answer has no explicit coverage interval.
            link.footprints_complete = true;
            return Ok(());
        };
        let before = page.complete_before;
        // Bars were checked against the cutoff above: a trading date's bar can open after it.
        if (empty && from >= before)
            || request.since.is_some_and(|since| from < since)
            || request.before.is_some_and(|end| before != end)
            || link.clock.bar_open(from) != from
        {
            return Err(invalid(
                "footprint coverage must answer a nonempty suffix of the requested range",
            ));
        }
        let prepared = link
            .footprint
            .as_ref()
            .and_then(|flow| flow.live.prepared_before());
        if prepared.is_some_and(|cutoff| {
            link.clock.bar_open(before) != before || before > link.clock.instant_open(cutoff)
        }) {
            return Err(invalid(
                "internal footprint fills must be aligned and precede the live boundary",
            ));
        }
        if !supplied && prepared.is_none() {
            link.suppress_footprint_span(from, before);
            link.discard_unpriced_footprints();
            return Ok(());
        }
        let retain = link
            .footprint
            .as_ref()
            .is_some_and(|flow| flow.owned().is_none() || flow.live.replay_before().is_some())
            || link
                .study_inputs
                .iter()
                .any(|(input, _)| input.is_footprint());
        let mut incoming = FootprintState::from_page(request, page.bars, retain)?;
        if let Some(slots) = page.partial_slots {
            incoming.mark_partial(slots)?;
        }
        if prepared.is_some() {
            let held = link.footprint.as_mut().unwrap();
            if supplied {
                held.insert_prepared(incoming, from, before)?;
            }
            held.record_prepared_span(from, before, supplied);
        } else {
            incoming.prepare_history(before, &link.trades, link.trades.from_start);
            incoming.record_prepared_span(from, before, supplied);
            if let Some(previous) = &link.footprint {
                incoming.retain_frozen(previous);
            }
            incoming.live.rebuild_prepared(&link.trades);
            link.footprint = Some(incoming);
        }
        // Requests name bars, and the initial page's cutoff lies in the bar the trades continue.
        let end = prepared.map_or_else(|| link.clock.instant_open(before), |_| before);
        if !supplied && from < end {
            link.suppress_footprint_span(from, end);
        }
        self.publish_footprint_span(link, from, before, supplied)?;
        link.discard_unpriced_footprints();
        if !supplied {
            self.fill_unavailable_footprints(link)?;
        }
        link.footprints_complete |=
            page.end_of_history || (available && empty && continuation.is_none());
        Ok(())
    }

    fn publish_footprint_span(
        &self,
        link: &FeedLink,
        from: DateTime<Utc>,
        before: DateTime<Utc>,
        supplied: bool,
    ) -> Result<(), FeedError> {
        let held = link.footprint.as_ref().unwrap();
        for (input, _) in &link.study_inputs {
            if input.is_footprint() {
                input.apply_prepared_span(
                    &link.clock,
                    &link.trades,
                    &self.state.data().bars,
                    held,
                    from..before,
                    supplied,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn fill_unavailable_footprints(&self, link: &mut FeedLink) -> Result<(), FeedError> {
        if link.footprint_unavailable.is_empty() || link.trades.len() == 0 {
            return Ok(());
        }
        let Some(cutoff) = link
            .footprint
            .as_ref()
            .and_then(|f| f.live.prepared_before())
        else {
            return Ok(());
        };
        let boundary = link.clock.instant_open(cutoff);
        for i in 0..link.footprint_unavailable.len() {
            let (start, end) = link.footprint_unavailable[i];
            let mut end = end.min(boundary);
            while let Some((from, before)) =
                link.footprint.as_ref().unwrap().history_gap(start, end)
            {
                end = from;
                if from >= before {
                    break;
                }
                let mut raw = link.trades_in_footprint_gap(from, before)?;
                let mut until = before;
                while let Some((span, page)) =
                    FootprintState::take_complete_span(&mut raw, from, until)
                {
                    until = span.start;
                    let held = link.footprint.as_mut().unwrap();
                    held.insert_prepared(page, span.start, span.end)?;
                    held.record_prepared_span(span.start, span.end, true);
                    self.publish_footprint_span(link, span.start, span.end, true)?;
                }
            }
        }
        Ok(())
    }
}

impl FeedLink {
    /// History can still supply candles after a seek, but its declarations and
    /// any prepared answers belong to the previous tape.
    pub(super) fn reset_footprint_requests(&mut self) {
        let keep = |request: &mut Request| {
            if let Request::History { before_reset, .. } = request {
                *before_reset = true;
            }
            !matches!(request, Request::Footprints(_))
        };
        self.pending.retain_mut(|(_, request, _)| keep(request));
        self.retries.retain_mut(|(_, request, _)| keep(request));
    }

    /// Record the whole refused bar, not just the unplaceable trade: a partial price ladder
    /// would still certify the wrong distribution. Other consumers keep the original tape.
    pub(super) fn note_unpriced_trade(
        slots: &mut crate::data::UnpricedFootprints,
        refused: &[(DateTime<Utc>, DateTime<Utc>)],
        clock: &crate::model::BarClock,
        tick_size: Option<f64>,
        trade: &crate::model::Tick,
    ) -> bool {
        if refused.is_empty() && slots.is_empty() {
            return false;
        }
        let open = clock.instant_open(trade.ts);
        if slots.contains_key(&open) {
            return true;
        }
        let i = refused.partition_point(|&(_, end)| end <= open);
        refused.get(i).is_some_and(|&(start, _)| start <= open)
            && tick_size.is_some_and(|tick| !Footprint::price_on_tick(tick, trade.price))
            && slots.insert(open, UnpricedReason::OffGrid).is_none()
    }

    pub(super) fn discard_unpriced_footprints(&mut self) {
        if self.footprint_unpriced.is_empty() {
            return;
        }
        if let Some(flow) = &mut self.footprint {
            flow.discard_unpriced(&self.footprint_unpriced);
        }
        for (input, _) in &self.study_inputs {
            if input.is_footprint() {
                input.discard_unpriced_footprints(&self.footprint_unpriced);
            }
        }
        self.replay_footprint = None;
    }

    pub(super) fn footprint_tick_size(&self) -> Option<f64> {
        self.instrument
            .as_ref()?
            .tick_size
            .filter(|tick| tick.is_finite() && *tick > 0.0)
    }

    /// Aggregate only the refused window, in exchange order, under the usual raw-row budget.
    fn trades_in_footprint_gap(
        &self,
        from: DateTime<Utc>,
        before: DateTime<Utc>,
    ) -> Result<Footprint, FeedError> {
        let start = self.clock.bar_start(from);
        let end = self.clock.bar_start(before);
        let tick = self.footprint.as_ref().unwrap().live.tick_size();
        let mut raw = Footprint::new(self.clock.clone(), tick, 1)?;
        raw.set_budget(FOOTPRINT_BARS, FOOTPRINT_ROWS);
        let trades = self
            .trades
            .iter()
            .filter(|t| start <= t.ts && t.ts < end)
            .collect();
        for trade in self.priced_trades_in_time_order(trades) {
            raw.push(trade)?;
        }
        for (&open, _) in self.footprint_unpriced.range(from..before) {
            raw.discard_unpriced_bar(open);
        }
        if let Some(cut) = self
            .trades
            .lost_until()
            .or_else(|| self.unconfirmed_start())
        {
            raw.received_from(cut);
        }
        raw.refresh_trade_coverage(
            start,
            &self.trades,
            Some(start),
            self.trades.retained_until(),
        );
        if let (Some(first), Some(last)) = (
            self.trades.first_retained_until(),
            self.trades.retained_until(),
        ) {
            raw.add_missing(first, last);
        }
        Ok(raw)
    }

    /// Skip only context-local unavailable intervals, without walking retained bars.
    fn footprint_gap(
        &self,
        from: DateTime<Utc>,
        mut before: DateTime<Utc>,
    ) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let flow = self
            .footprint
            .as_ref()
            .filter(|flow| flow.live.prepared_before().is_some());
        while from < before {
            let (start, end) = match flow {
                Some(flow) => flow.history_gap(from, before)?,
                None => (from, before),
            };
            if self.footprints_complete
                && flow
                    .and_then(|flow| flow.view().covered_from())
                    .is_some_and(|held| end <= held)
            {
                return None;
            }
            match self
                .footprint_unavailable
                .iter()
                .rev()
                .find(|(left, right)| *left < end && *right > start)
            {
                Some(&(_, right)) if right < end => return Some((right.max(start), end)),
                Some(&(left, _)) => before = left,
                None => return Some((start, end)),
            }
        }
        None
    }

    fn suppress_footprint_span(&mut self, mut from: DateTime<Utc>, mut before: DateTime<Utc>) {
        let tick = self.footprint_tick_size();
        for trade in self.trades.iter() {
            Self::note_unpriced_trade(
                &mut self.footprint_unpriced,
                &[(from, before)],
                &self.clock,
                tick,
                trade,
            );
        }
        let first = self
            .footprint_unavailable
            .partition_point(|(_, end)| *end < from);
        let mut last = first;
        while let Some(&(start, end)) = self.footprint_unavailable.get(last) {
            if start > before {
                break;
            }
            from = from.min(start);
            before = before.max(end);
            last += 1;
        }
        self.footprint_unavailable
            .splice(first..last, [(from, before)]);
    }
}
