//! Synthetic executions delivered through the same feed contract as host market data.

use chrono::{DateTime, Datelike, Months, NaiveDate, TimeDelta, Utc, Weekday};
use egui_charts::data::{
    CalendarEvent, CalendarQuery, Datafeed, DepthColumn, DepthHistory, DepthPage, DepthRequest,
    FeedError, FeedStatus, Footprint, FootprintPage, FootprintRequest, HistoryPage, HistoryRequest,
    HotlistEntry, HotlistQuery, MetricPage, MetricPoint, MetricRequest, MetricSeries,
    MetricSubscription, NewsQuery, NewsStory, OptionChain, OptionChainQuery, OptionChainSink,
    OptionExposure, OptionExposureHandle, OptionExposureKind, OptionExposureQuery,
    OptionExposureSink, OptionKind, OptionQuote, OptionsVolume, OptionsVolumeQuery,
    OptionsVolumeSink, OrderFilter, Reply, ScreenerQuery, ScreenerRow, Subscription,
    SubscriptionId, SymbolDetails, TradePage, TradeRequest, aggregate_trades, resample,
};
use egui_charts::model::{
    Bar, BarClock, DataStatus, ExtendedHoursQuote, ExtendedSession, FeedService, Instrument,
    Level1Quote, OrderSide, Quote, SymbolType, Tick, Timeframe,
};
use egui_charts::model::{Direction, Signal, SignalId, SignalShape};
use egui_charts::services::{Events, SignalEvent, Signals};
use egui_charts::studies::{IndicatorFactory, OptionsVolumeProfile};
use egui_charts::widget::{Chart, SeriesId};
use std::collections::{BTreeMap, VecDeque};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, MutexGuard};

use super::market::Market;
use super::orders::Orders;
use super::replay::book_snapshot;
use crate::sampledata::{
    CONTINUOUS_FUTURES, DemoSymbol, ROLL_TICKS, SAMPLE_LOGO, SETTLEMENT_TIME, dividend_date,
    dividend_factor, latest_open_end, roll_date, session_bars, session_calendar_history,
    us_equity_session, us_equity_zone,
};
use egui_charts::ui::timeframe_toolbar::SessionType;

const RETAINED_TRADES: usize = 100_000;

/// Ids of the executions re-created for archived minutes, above every streamed id: the minute's
/// index since the epoch from bit 16 on and the execution's place in the minute below it.
const SYNTHETIC_IDS: u64 = 1 << 63;

/// A 64-bit mix (the splitmix64 finalizer) for values that depend only on their key, so that every
/// fork of a feed and every page re-creates the same history.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Resting size at `level`, a price in ticks `distance` ticks behind the touch, in the book a depth
/// page shows during `minute` (minutes since the epoch): the base, wall share and noise of the live
/// book, with walls that stay at their price for five minutes.
fn resting_at(seed: u64, level: i64, distance: i64, minute: i64) -> f64 {
    let key = seed ^ (level as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let base = 20.0 + 4.0 * distance.min(20) as f64;
    let wall = if mix(key ^ minute.div_euclid(5) as u64).is_multiple_of(15) {
        4.0
    } else {
        1.0
    };
    let noise = (mix(key ^ (minute as u64).rotate_left(32)) % 500) as f64 / 1000.0;
    (wall * base * (0.75 + noise)).round()
}

/// Bound initialization work in each scheduled frame, including retained-tick delivery.
const LOAD_BATCH: usize = 512;

/// Orders added or cancelled in the book after each trade.
const CHURN_PER_TRADE: usize = 6;

/// The instrument whose feed sends individual orders instead of aggregate depth.
pub(super) const ORDER_LEVEL_SYMBOL: &str = "INDEXFZ2026";

/// The only demo symbol whose feed answers analyst price targets.
pub(super) const TARGETS_SYMBOL: &str = "SAMPLE";

/// The only demo symbol whose feed prepares footprint rows, for one-minute bars. Its charts
/// load the trade tape only when a reader such as time and sales asks for it.
pub(super) const PREPARED_FOOTPRINT_SYMBOL: &str = "INDEXFH2027";

/// Driven by the UI timer on both native and web; there is no background worker.
pub(super) struct LiveFeed(
    Mutex<Simulation>,
    Arc<egui_charts::services::OrderFlowDetectors>,
    Option<Arc<Mutex<super::feeds::DemoMarket>>>,
);

/// The inputs of the last comparison history a feed loaded; an unchanged key skips the reload.
#[derive(PartialEq, Eq)]
pub(super) struct ComparisonSnapshot {
    timeframe: Timeframe,
    clock: BarClock,
    extended_hours: bool,
    continuous: bool,
    adjusted: bool,
    /// The latest execution id.
    trade: u64,
    /// The open of the latest bar, or the time of the latest execution on trade-based intervals.
    open: DateTime<Utc>,
    /// The series held no bars, as after a restore or a replay window before the first bar.
    empty: bool,
}

struct Simulation {
    symbol: String,
    tick_size: f64,
    cents: bool,
    price_ticks: i64,
    random: u64,
    id: u64,
    /// The id of the first execution not yet handed to the time and sales panel.
    tape: u64,
    trades: VecDeque<Tick>,
    /// Native UTC minutes, including the executions still retained above.
    history: Vec<Bar>,
    /// Daily OHLCV before the retained minute window, without raw executions.
    daily_history: Vec<Bar>,
    volume_by_day: BTreeMap<chrono::NaiveDate, f64>,
    next_trade: DateTime<Utc>,
    retain_from: DateTime<Utc>,
    now: DateTime<Utc>,
    /// Generate retained executions through this initial clock before running live.
    initializing: Option<DateTime<Utc>>,
    /// The next retained execution to deliver to a new subscription.
    bootstrap: Option<usize>,
    history_requests: VecDeque<(HistoryRequest, Reply<HistoryPage>)>,
    /// Trade pages asked for while retained executions are still being generated.
    trade_requests: VecDeque<(TradeRequest, Reply<TradePage>)>,
    /// Depth pages asked for while retained executions are still being generated.
    depth_requests: VecDeque<(DepthRequest, Reply<DepthPage>)>,
    /// Footprint pages asked for while retained executions are still being generated.
    footprint_requests: VecDeque<(FootprintRequest, Reply<FootprintPage>)>,
    paused: bool,
    continuous: bool,
    adjusted: bool,
    /// What this feed last loaded into its comparison series.
    comparison_snapshot: Option<ComparisonSnapshot>,
    /// The ex-date and price factor stay fixed for the life of the feed.
    dividend: Option<(DateTime<Utc>, f64)>,
    /// The trading hours of the symbol; `None` trades around the clock.
    hours: Option<&'static egui_charts::model::ExchangeSessionProvider>,
    /// The continuous contract's roll, fixed for the life of the feed.
    roll: Option<DateTime<Utc>>,
    /// The chart's futures data choices.
    back_adjust: bool,
    settlement_as_close: bool,
    subscription: Option<Subscription>,
    /// Each subscription has its own book; one idle stream per symbol preserves reload history.
    streams: Vec<LiveFeed>,
    signals: Vec<Events<SignalEvent>>,
    options: Vec<(OptionsVolumeQuery, OptionsVolumeSink)>,
    /// Live option chain subscriptions, refreshed with the options volume.
    chains: Vec<(OptionChainQuery, OptionChainSink)>,
    /// Live gamma exposure subscriptions, refreshed with the chains.
    exposures: Vec<(OptionExposureQuery, OptionExposureSink)>,
    metrics: Vec<MetricSubscription>,
    /// The order book of the subscription, around the last price it was shown.
    market: Option<Market>,
    capture: super::replay::Capture,
    /// The individual orders behind `market`, on [`ORDER_LEVEL_SYMBOL`] only.
    orders: Option<Orders>,
}

impl LiveFeed {
    pub(super) fn new(symbol: &str, now: DateTime<Utc>) -> Self {
        let mut feed = Self::generate(symbol, now);
        let market = super::feeds::DemoMarket::new(now, feed.fork());
        feed.2 = Some(Arc::new(Mutex::new(market)));
        feed
    }

    /// Builds an execution source without recursively owning another market.
    pub(super) fn generate(symbol: &str, now: DateTime<Utc>) -> Self {
        let spec = DemoSymbol::find(symbol);
        let tick_size = if spec.start_price < 10.0 {
            0.0001
        } else {
            0.01
        };
        let start = BarClock::new(Timeframe::Hour1).bar_open(now - TimeDelta::hours(2));
        let mut sim = Simulation {
            symbol: symbol.into(),
            tick_size,
            cents: false,
            price_ticks: (spec.start_price / tick_size).round() as i64,
            random: 0x5eed_u64.wrapping_mul(spec.seed),
            id: 0,
            tape: 0,
            trades: VecDeque::new(),
            history: Vec::new(),
            daily_history: crate::sampledata::daily_history(symbol, start - TimeDelta::days(7)),
            volume_by_day: BTreeMap::new(),
            next_trade: start,
            retain_from: start,
            now,
            initializing: Some(now),
            bootstrap: None,
            history_requests: VecDeque::new(),
            trade_requests: VecDeque::new(),
            depth_requests: VecDeque::new(),
            footprint_requests: VecDeque::new(),
            paused: false,
            continuous: true,
            adjusted: false,
            comparison_snapshot: None,
            dividend: DemoSymbol::has_hours(symbol)
                .then(|| (dividend_date(symbol, now), dividend_factor(symbol))),
            hours: DemoSymbol::hours(symbol),
            roll: (spec.symbol == CONTINUOUS_FUTURES).then(|| roll_date(now)),
            back_adjust: false,
            settlement_as_close: true,
            subscription: None,
            streams: Vec::new(),
            signals: Vec::new(),
            options: Vec::new(),
            chains: Vec::new(),
            exposures: Vec::new(),
            metrics: Vec::new(),
            market: None,
            capture: super::replay::Capture::new(),
            orders: None,
        };
        // Older minutes need OHLCV only; generate executions just for the retained window.
        for minute in 0..7 * 24 * 60 {
            let time = start - TimeDelta::days(7) + TimeDelta::minutes(minute);
            let open = sim.price_ticks;
            sim.price_ticks = (open + (sim.random() % 101) as i64 - 50).max(1);
            let high = open.max(sim.price_ticks) + 25 + (sim.random() % 26) as i64;
            let low = (open.min(sim.price_ticks) - 25 - (sim.random() % 26) as i64).max(1);
            let volume = ((4_000 + sim.random() % 8_001) as f64
                * arrival_intensity(time.timestamp()))
            .round();
            sim.history.push(Bar::new(
                time,
                open as f64 * tick_size,
                high as f64 * tick_size,
                low as f64 * tick_size,
                sim.price_ticks as f64 * tick_size,
                volume,
            ));
            *sim.volume_by_day.entry(time.date_naive()).or_default() += volume;
        }
        Self(Mutex::new(sim), Arc::default(), None)
    }

    pub(super) fn detectors(&self) -> Arc<egui_charts::services::OrderFlowDetectors> {
        self.1.clone()
    }

    fn state(&self) -> MutexGuard<'_, Simulation> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn fork(&self) -> Self {
        let detectors = Arc::new(egui_charts::services::OrderFlowDetectors::new());
        detectors.set_settings(self.1.settings());
        let sim = self.state();
        Self(
            Mutex::new(Simulation {
                symbol: sim.symbol.clone(),
                tick_size: sim.tick_size,
                cents: sim.cents,
                price_ticks: sim.price_ticks,
                random: sim.random,
                id: sim.id,
                tape: sim.tape,
                trades: sim.trades.clone(),
                history: sim.history.clone(),
                daily_history: sim.daily_history.clone(),
                volume_by_day: sim.volume_by_day.clone(),
                next_trade: sim.next_trade,
                retain_from: sim.retain_from,
                now: sim.now,
                initializing: sim.initializing,
                bootstrap: None,
                history_requests: VecDeque::new(),
                trade_requests: VecDeque::new(),
                depth_requests: VecDeque::new(),
                footprint_requests: VecDeque::new(),
                paused: sim.paused,
                continuous: sim.continuous,
                adjusted: sim.adjusted,
                comparison_snapshot: None,
                dividend: sim.dividend,
                hours: sim.hours,
                roll: sim.roll,
                back_adjust: sim.back_adjust,
                settlement_as_close: sim.settlement_as_close,
                subscription: None,
                streams: Vec::new(),
                signals: Vec::new(),
                options: Vec::new(),
                chains: Vec::new(),
                exposures: Vec::new(),
                metrics: Vec::new(),
                market: None,
                capture: super::replay::Capture::new(),
                orders: None,
            }),
            detectors,
            self.2.clone(),
        )
    }

    /// A copy of the chart's execution stream and generation settings that advances only when
    /// its owner advances it. Other symbols loading in the shared market cannot hold its clock.
    pub(super) fn detached(&self, chart: &Chart) -> Self {
        let clock = chart.bar_clock();
        let sim = self.state();
        let mut feed = if let Some(stream) = sim.streams.iter().find(|feed| {
            feed.state().subscription.as_ref().is_some_and(|sub| {
                sub.symbol == chart.symbol()
                    && sub.clock == clock
                    && sub.extended_hours == chart.extended_hours()
                    && sub.adjusted == chart.dividend_adjusted()
                    && sub.conversion.as_deref() == chart.conversion()
                    && sub.sink.is_active()
            })
        }) {
            let feed = stream.fork();
            if let Some(detectors) = &stream.state().capture.detectors {
                // Sweeps must keep the saved stream's settings without a chart subscription.
                feed.1.set_settings(detectors.settings());
                feed.state().capture.detectors = Some(feed.1.clone());
            }
            feed
        } else {
            drop(sim);
            self.fork()
        };
        feed.2 = None;
        feed
    }

    /// A copy of `symbol`'s execution stream in `session` and on the price basis of `conversion`
    /// (`None`, "adjusted", "cents" or "cents-adjusted"), that advances only when its owner
    /// advances it, as [`Self::detached`] gives for a chart showing that view.
    pub(super) fn detached_for(
        &self,
        symbol: &str,
        session: SessionType,
        conversion: Option<&str>,
    ) -> Self {
        // The fork keeps the shared market, so another symbol gets the history its charts get.
        let mut feed = self.fork();
        feed.set_symbol(symbol);
        feed.set_view(
            session,
            matches!(conversion, Some("adjusted" | "cents-adjusted")),
        );
        feed.set_price_unit(conversion.is_some_and(|conversion| conversion.starts_with("cents")));
        feed.2 = None;
        feed
    }

    pub(super) fn view(&self, extended_hours: bool) -> (SessionType, bool) {
        let sim = self.state();
        (sim.session(extended_hours), sim.adjusted)
    }

    pub(super) fn set_symbol(&self, symbol: &str) {
        let mut sim = self.state();
        if sim.symbol != symbol {
            let paused = sim.paused;
            let continuous = sim.continuous;
            let adjusted = sim.adjusted;
            let back_adjust = sim.back_adjust;
            let settlement_as_close = sim.settlement_as_close;
            let cents = sim.cents;
            let options = std::mem::take(&mut sim.options);
            let chains = std::mem::take(&mut sim.chains);
            let exposures = std::mem::take(&mut sim.exposures);
            let source = sim
                .streams
                .iter()
                .find(|feed| feed.state().symbol == symbol)
                .map(LiveFeed::fork)
                .unwrap_or_else(|| {
                    self.2.as_ref().map_or_else(
                        || Self::generate(symbol, sim.now),
                        |market| {
                            market
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .feed(symbol, sim.now)
                        },
                    )
                });
            let streams = std::mem::take(&mut sim.streams);
            *sim = source
                .0
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            sim.paused = paused;
            sim.continuous = continuous;
            sim.adjusted = adjusted;
            sim.back_adjust = back_adjust;
            sim.settlement_as_close = settlement_as_close;
            sim.set_price_unit(cents);
            sim.options = options;
            sim.chains = chains;
            sim.exposures = exposures;
            sim.streams = streams;
            for (query, sink) in &sim.options {
                sink.push(sim.options_volume(query));
            }
            sim.push_option_chains();
        }
    }

    pub(super) fn set_view(&self, session: SessionType, adjusted: bool) {
        let mut sim = self.state();
        sim.continuous = session == SessionType::Full24x7;
        sim.adjusted = adjusted;
        for feed in &sim.streams {
            if feed.state().subscription.is_none() {
                feed.set_view(session, adjusted);
            }
        }
    }

    /// Shows futures history back adjusted at the roll or not, and with settlements as the
    /// close of daily and longer bars or not. Returns whether either choice changed.
    pub(super) fn set_futures(&self, back_adjust: bool, settlement_as_close: bool) -> bool {
        let mut sim = self.state();
        let changed =
            sim.back_adjust != back_adjust || sim.settlement_as_close != settlement_as_close;
        sim.back_adjust = back_adjust;
        sim.settlement_as_close = settlement_as_close;
        for feed in &sim.streams {
            feed.set_futures(back_adjust, settlement_as_close);
        }
        changed
    }

    /// Changes the synthetic source's price unit; sizes, times and integer tick positions stay put.
    pub(super) fn set_price_unit(&self, cents: bool) {
        let mut sim = self.state();
        sim.set_price_unit(cents);
        for feed in &sim.streams {
            if feed.state().subscription.is_none() {
                feed.set_price_unit(cents);
            }
        }
    }

    /// Each comparison owns a feed. Rebuild its history only when the source or view changes,
    /// or when restoring the chart cleared previously loaded bars.
    pub(super) fn refresh_comparison(&self, chart: &mut Chart, id: SeriesId) {
        // Seed an empty series from cached minutes before retained ticks finish loading.
        if self.loading() && !chart.bars(id).is_empty() {
            return;
        }
        let timeframe = chart.timeframe().unwrap_or(Timeframe::Hour1);
        let clock = chart.bar_clock();
        let extended_hours = chart.extended_hours();
        let mut key = self.comparison_snapshot(chart, id);
        let sim = self.state();
        if sim.comparison_snapshot.as_ref() == Some(&key) {
            return;
        }
        drop(sim);
        let bars = self.snapshot(timeframe, clock, extended_hours);
        chart.set_data(id, bars);
        key.empty = chart.bars(id).is_empty();
        self.state().comparison_snapshot = Some(key);
    }

    /// The source and view inputs shared by ordinary comparisons and arithmetic spreads.
    pub(super) fn comparison_snapshot(&self, chart: &Chart, id: SeriesId) -> ComparisonSnapshot {
        let timeframe = chart.timeframe().unwrap_or(Timeframe::Hour1);
        let clock = chart.bar_clock();
        let extended_hours = chart.extended_hours();
        let sim = self.state();
        ComparisonSnapshot {
            timeframe,
            clock: clock.clone(),
            extended_hours,
            continuous: sim.continuous,
            adjusted: sim.adjusted,
            trade: sim.id,
            open: if timeframe.is_trade_based() {
                sim.trades.back().map_or(sim.now, |trade| trade.ts)
            } else {
                sim.instant_bar_open(&clock, timeframe, sim.now)
            },
            empty: chart.bars(id).is_empty(),
        }
    }

    pub(super) fn snapshot(
        &self,
        timeframe: Timeframe,
        clock: BarClock,
        extended_hours: bool,
    ) -> Vec<Bar> {
        self.snapshot_before(timeframe, clock, extended_hours, None)
    }

    /// History at an exclusive replay cutoff, or the full live source when it is absent.
    pub(super) fn snapshot_before(
        &self,
        timeframe: Timeframe,
        clock: BarClock,
        extended_hours: bool,
        before: Option<DateTime<Utc>>,
    ) -> Vec<Bar> {
        let sim = self.state();
        let now = before.map_or(sim.now, |time| time.min(sim.now));
        let minutes = timeframe.duration_ms() >= 60_000 && timeframe.duration_ms() % 60_000 == 0;
        // The generated ex-date and exchange windows align to UTC minutes. Historical
        // sub-minute exchange offsets retain the execution path for exact boundaries.
        let aligned = sim
            .dividend
            .is_none_or(|(time, _)| time.timestamp().rem_euclid(60) == 0);
        let mut bars = if minutes && aligned {
            let mut bars = sim.shown_history(&sim.history, extended_hours);
            if let Some(time) = before {
                bars.retain(|bar| bar.time + TimeDelta::minutes(1) <= time);
            }
            sim.resampled_history(
                &bars,
                timeframe,
                clock.clone(),
                extended_hours,
                sim.adjusted,
                before,
            )
        } else {
            let trades: Vec<_> = sim
                .trades
                .iter()
                .take_while(|trade| before.is_none_or(|time| trade.ts < time))
                .filter_map(|trade| sim.shown_trade(trade, extended_hours))
                .collect();
            if minutes {
                let mut bars =
                    sim.shown_history(&sim.history[..sim.archived_end()], extended_hours);
                if let Some(time) = before {
                    bars.retain(|bar| bar.time + TimeDelta::minutes(1) <= time);
                }
                bars.extend(
                    aggregate_trades(&trades, Timeframe::Min1).expect("generated executions"),
                );
                sim.resampled_history(
                    &bars,
                    timeframe,
                    clock.clone(),
                    extended_hours,
                    sim.adjusted,
                    before,
                )
            } else {
                egui_charts::data::aggregate_trades_with_tick_size(
                    &trades,
                    clock.clone(),
                    Some(sim.tick_size),
                )
                .expect("generated executions")
            }
        };
        let open = sim.instant_bar_open(&clock, timeframe, now);
        if sim.initializing.is_none()
            && timeframe.duration_ms() > 0
            && sim
                .shown_trade(
                    &Tick::new(now, sim.price_ticks as f64 * sim.tick_size, 0.0, None),
                    extended_hours,
                )
                .is_some()
            && let Some(last) = bars.last()
            && last.time < open
        {
            bars.push(Bar::new(
                open, last.close, last.close, last.close, last.close, 0.0,
            ));
        }
        bars
    }

    pub(super) fn read_recording(&self, events: &mut Vec<egui_charts::data::ReplayEvent>) {
        let sim = self.state();
        if let Some(feed) = sim.streams.iter().find(|feed| {
            let source = feed.state();
            source.symbol == sim.symbol
                && source.cents == sim.cents
                && source.adjusted == sim.adjusted
                && source.back_adjust == sim.back_adjust
        }) {
            feed.read_recording(events);
        } else {
            sim.capture.read_into(events);
        }
    }

    pub(super) fn instrument(&self) -> Instrument {
        let sim = self.state();
        let spec = DemoSymbol::find(&sim.symbol);
        let mut instrument = Instrument::new(&sim.symbol)
            .with_description(format!("{} (synthetic)", spec.company_name))
            .with_exchange(spec.exchange)
            .with_currency("USD")
            .with_price_decimals(if sim.tick_size < 0.01 { 4 } else { 2 })
            .with_tick_size(sim.tick_size)
            .with_services([
                FeedService::Depth,
                FeedService::DepthHistory,
                FeedService::Trades,
            ])
            .with_native_timeframes([Timeframe::Min1, Timeframe::Day1]);
        if sim.cents {
            instrument.currency = None;
            instrument.unit = Some("US cents".into());
        }
        if spec.exchange == "Futures" {
            instrument = instrument.with_symbol_type(SymbolType::Futures);
        }
        if spec.exchange == "Forex" {
            instrument = instrument.with_pip_size(0.0001);
        }
        if matches!(spec.exchange, "Forex" | "Crypto") {
            // A synthetic pair quotes its own ticker against the US dollar.
            instrument = instrument.with_base_currency(spec.symbol);
        }
        if !sim.continuous
            && let Some(session) = DemoSymbol::session(&sim.symbol)
        {
            instrument = instrument
                .with_time_zone(us_equity_zone())
                .with_session(session);
        }
        if sim.symbol == "SAMPLE" {
            instrument = instrument.with_logo(SAMPLE_LOGO);
        }
        // Index quotes are commonly licensed delayed; the legend marks them.
        if sim.symbol == "INDEXA" {
            instrument = instrument.with_data_status(DataStatus::Delayed);
        }
        instrument
    }

    /// The executions the subscription received since the last call, at most the latest 10,000,
    /// for the time and sales panel. A new symbol starts with its retained executions.
    pub(super) fn drain_tape(&self) -> Vec<Tick> {
        let mut sim = self.state();
        let Some(extended_hours) = sim.extended_hours() else {
            return Vec::new();
        };
        let start = sim
            .trades
            .partition_point(|trade| trade.id < Some(sim.tape))
            .max(sim.trades.len().saturating_sub(10_000));
        let tape = sim
            .trades
            .range(start..)
            .filter_map(|trade| sim.shown_trade(trade, extended_hours))
            .collect();
        sim.tape = sim.id;
        tape
    }

    /// Lists the retained trades again on the next [`Self::drain_tape`], after a replay replaced
    /// them in Time and Sales.
    pub(super) fn rewind_tape(&self) {
        self.state().tape = 0;
    }

    /// The last displayed trade and previous session close, on the chart's session and price basis.
    pub(super) fn day_change(&self) -> Option<(f64, f64)> {
        let sim = self.state();
        let extended = sim.extended_hours().unwrap_or(false);
        let latest =
            sim.trades.back().map_or(sim.now, |trade| trade.ts) + TimeDelta::nanoseconds(1);
        let (time, last) = sim.newest_shown(latest, extended)?;
        let midnight = time.date_naive().and_hms_opt(0, 0, 0)?.and_utc();
        let (_, prev_close) = sim.newest_shown(midnight, extended)?;
        Some((last, prev_close))
    }

    /// The last regular-hours price with its time and the regular close of the day before, and a
    /// later trade in an extended window: pre-market before the open, post-market after the close.
    /// `None` for symbols without trading hours.
    pub(super) fn regular_quote(
        &self,
    ) -> Option<(DateTime<Utc>, f64, f64, Option<ExtendedHoursQuote>)> {
        let sim = self.state();
        if !DemoSymbol::has_hours(&sim.symbol) {
            return None;
        }
        let latest =
            sim.trades.back().map_or(sim.now, |trade| trade.ts) + TimeDelta::nanoseconds(1);
        let newest = |before, extended| {
            sim.newest(
                before,
                if extended {
                    SessionType::ETH
                } else {
                    SessionType::RTH
                },
            )
        };
        let (time, last) = newest(latest, false)?;
        let midnight = time.date_naive().and_hms_opt(0, 0, 0)?.and_utc();
        let (_, prev_close) = newest(midnight, false)?;
        let extended = newest(latest, true)
            .filter(|&(t, _)| t > time)
            .map(|(time, last)| {
                let session = if time.with_timezone(&us_equity_zone()).time()
                    < us_equity_session().windows[0].open
                {
                    ExtendedSession::PreMarket
                } else {
                    ExtendedSession::PostMarket
                };
                ExtendedHoursQuote::new(session, last, time)
            });
        Some((time, last, prev_close, extended))
    }

    /// The quote of the chart's symbol: the last displayed trade and the previous session close,
    /// or for a symbol with trading hours its regular-hours price and the extended-hours trade
    /// after it, with the session volume and the book's best bid and ask.
    pub(super) fn quote(&self, now: DateTime<Utc>) -> Option<Quote> {
        let mut quote = {
            let sim = self.state();
            Quote::new(
                sim.price_ticks as f64 * sim.tick_size,
                catalog(&sim.symbol)?.start_price * if sim.cents { 100.0 } else { 1.0 },
                now,
            )
        };
        if let Some((last, prev_close)) = self.day_change() {
            (quote.last, quote.prev_close) = (last, prev_close);
        }
        if let Some((time, last, prev_close, extended)) = self.regular_quote() {
            (quote.time, quote.last, quote.prev_close) = (time, last, prev_close);
            quote.extended = extended;
        }
        quote.volume = Some(self.daily_volume().0);
        if let Some(book) = self.state().quote(now) {
            quote = quote.with_bid_ask(book.bid, book.ask);
        }
        Some(quote)
    }

    /// The same retained execution timeline used when a catalog symbol opens in a chart.
    pub(super) fn market_quote(&self, symbol: &str, now: DateTime<Utc>) -> Option<Quote> {
        let active = self.state().symbol.eq_ignore_ascii_case(symbol);
        if active {
            return self.quote(now);
        }
        self.2
            .as_ref()?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .quote(symbol, now)
    }

    /// The volume traded since midnight UTC and the average volume of the earlier whole days.
    /// The synthetic history spans a week, which stands in for the 30 days of the average.
    pub(super) fn daily_volume(&self) -> (f64, f64) {
        let sim = self.state();
        let date = sim.now.date_naive();
        let today = sim.volume_by_day.get(&date).copied().unwrap_or(0.0);
        let first = if sim.archived_end() == 0 {
            sim.trades.front().map(|trade| trade.ts)
        } else {
            sim.history.first().map(|bar| bar.time)
        };
        // Leave out an incomplete first day.
        let skip_partial =
            usize::from(first.is_some_and(|first| first.time() != chrono::NaiveTime::MIN));
        let (sum, count) = sim
            .volume_by_day
            .iter()
            .filter(|(day, _)| **day != date)
            .skip(skip_partial)
            .fold((0.0, 0_usize), |(sum, count), (_, volume)| {
                (sum + volume, count + 1)
            });
        let average = sum / count.max(1) as f64;
        (today, average)
    }

    pub(super) fn paused(&self) -> bool {
        self.state().paused
    }

    pub(super) fn set_paused(&self, paused: bool) {
        self.state().paused = paused;
    }

    /// The simulation clock, which stands still while the feed is paused.
    pub(super) fn now(&self) -> DateTime<Utc> {
        self.state().now
    }

    /// Retained history is still being generated or delivered to an active chart.
    pub(super) fn loading(&self) -> bool {
        let sim = self.state();
        sim.initializing.is_some()
            || sim.bootstrap.is_some()
            || !sim.history_requests.is_empty()
            || !sim.trade_requests.is_empty()
            || !sim.depth_requests.is_empty()
            || !sim.footprint_requests.is_empty()
            || sim.streams.iter().any(LiveFeed::loading)
            || self
                .2
                .as_ref()
                .is_some_and(|market| market.lock().unwrap_or_else(|e| e.into_inner()).loading())
    }

    /// Advance only when called by the scheduled frame. Pausing freezes simulation time.
    pub(super) fn advance(&self, now: DateTime<Utc>) -> std::time::Duration {
        let mut sim = self.state();
        let mut to_stream = self.2.as_ref().map_or(std::time::Duration::MAX, |market| {
            market
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .advance(if sim.paused { sim.now } else { now })
        });
        sim.streams.retain(|feed| {
            feed.state()
                .subscription
                .as_ref()
                .is_none_or(|sub| sub.sink.is_active())
        });
        for feed in &sim.streams {
            feed.set_paused(sim.paused);
            to_stream = to_stream.min(feed.advance(now));
        }
        let mut loading = false;
        if let Some(until) = sim.initializing {
            for _ in 0..LOAD_BATCH {
                if sim.next_trade > until {
                    sim.initializing = None;
                    break;
                }
                sim.trade();
            }
            loading = true;
        }
        if sim.initializing.is_none() {
            while let Some((request, reply)) = sim.trade_requests.pop_front() {
                reply.send(Ok(sim.trade_page(&request)));
            }
            while let Some((request, reply)) = sim.depth_requests.pop_front() {
                reply.send(sim.depth_page(&request));
            }
            while let Some((request, reply)) = sim.footprint_requests.pop_front() {
                reply.send(sim.footprint_page(&request));
            }
        }
        if sim.initializing.is_none()
            && let Some(start) = sim.bootstrap
        {
            let sub = sim.subscription.take().expect("initializing subscription");
            let adjusted = matches!(
                sub.conversion.as_deref(),
                Some("adjusted" | "cents-adjusted")
            );
            let retained_from = sim
                .trades
                .front()
                .map(|trade| sim.instant_bar_open(&sub.clock, sub.timeframe, trade.ts));
            if start == 0 {
                if let Some(last) = sim.shown_ticks(sim.now, sub.extended_hours) {
                    let market = Market::new(&sim.symbol, sim.tick_size, last, sim.random);
                    sim.orders =
                        order_level(&sim.symbol, &market, sim.now, sim.tick_size, sim.random);
                    push_snapshot(&sub, &market, sim.orders.as_ref(), sim.now);
                    sub.sink.push_quote(market.quote(sim.now));
                    sim.market = Some(market);
                }
                let since = sim.history.first().map_or(sim.now, |bar| {
                    sub.clock.bar_open(bar.time - TimeDelta::days(1))
                });
                for bar in sim.history_bars(
                    sub.timeframe,
                    sub.clock.clone(),
                    sub.extended_hours,
                    adjusted,
                    false,
                ) {
                    // Rebuild overlapping archive prefixes after delivering their executions.
                    // `bar.time` is already a bar open on `sub.clock`, as is `from`.
                    if bar.time >= since
                        && retained_from.is_none_or(|from| sub.clock.bar_open(bar.time) < from)
                    {
                        sub.sink.push_bar(bar);
                    }
                }
            }
            let end = (start + LOAD_BATCH).min(sim.trades.len());
            let trades: Vec<_> = sim
                .trades
                .range(start..end)
                .filter_map(|trade| sim.shown_trade(trade, sub.extended_hours))
                .collect();
            if let Some(detectors) = &sim.capture.detectors {
                detectors.push_history(&sim.symbol, &trades);
            }
            let last = trades.last().map(|trade| trade.ts);
            for trade in trades {
                sub.sink.push_tick(trade);
            }
            sim.bootstrap = Some(end);
            if sim.initializing.is_none() && end == sim.trades.len() {
                sim.bootstrap = None;
                // Complete the boundary and bars outside a small latest page after their executions arrive.
                if let Some(from) = retained_from {
                    for bar in sim.history_bars(
                        sub.timeframe,
                        sub.clock.clone(),
                        sub.extended_hours,
                        adjusted,
                        true,
                    ) {
                        if sub.clock.bar_open(bar.time) >= from {
                            sub.sink.push_bar(bar);
                        }
                    }
                }
                sub.sink.advance_time(sim.now);
                if let Some(market) = &sim.market {
                    let symbol = sim.symbol.clone();
                    let time = sim.now;
                    let event = book_snapshot(market, sim.orders.as_ref(), time);
                    let quote = market.quote(time);
                    sim.capture.push(&symbol, time, event);
                    sim.capture
                        .push(&symbol, time, egui_charts::data::MarketEvent::Quote(quote));
                }
                sub.sink.set_status(FeedStatus::Live);
            } else if sub.timeframe.duration_ms() > 0
                && let Some(last) = last
                && sim
                    .newest(
                        sim.now + TimeDelta::nanoseconds(1),
                        sim.session(sub.extended_hours),
                    )
                    .is_some_and(|(newest, _)| {
                        sim.instant_bar_open(&sub.clock, sub.timeframe, last)
                            == sim.instant_bar_open(&sub.clock, sub.timeframe, newest)
                    })
                && let Some(bar) = sim
                    .history_bars(
                        sub.timeframe,
                        sub.clock.clone(),
                        sub.extended_hours,
                        adjusted,
                        true,
                    )
                    .pop()
            {
                // Old executions in the newest slot already belong to its complete history bar.
                sub.sink.push_bar(bar);
            }
            sim.subscription = Some(sub);
            loading = true;
        }
        if sim.initializing.is_none()
            && sim.bootstrap.is_none()
            && let Some((request, reply)) = sim.history_requests.pop_front()
        {
            reply.send(Ok(sim.history_page(&request)));
            return std::time::Duration::ZERO;
        }
        if loading || to_stream.is_zero() {
            return std::time::Duration::ZERO;
        }
        if sim.paused {
            return std::time::Duration::from_secs(1);
        }
        let empty = sim.subscription.as_ref().and_then(|sub| {
            if sub.timeframe.duration_ms() <= 0
                || sim.shown_ticks(sim.now, sub.extended_hours).is_none()
            {
                return None;
            }
            let open = sim.instant_bar_open(&sub.clock, sub.timeframe, sim.now);
            sim.newest(
                sim.now + TimeDelta::nanoseconds(1),
                sim.session(sub.extended_hours),
            )
            .is_some_and(|(time, _)| sim.instant_bar_open(&sub.clock, sub.timeframe, time) < open)
            .then_some(open)
        });
        let trade_id = sim.id;
        let metric_changed = sim.now.timestamp().div_euclid(300) != now.timestamp().div_euclid(300);
        if metric_changed {
            sim.metrics.retain(|sub| sub.sink.is_active());
            for sub in &sim.metrics {
                sub.sink.set_server_time(now);
                sub.sink.push_metric(open_interest(now));
            }
        }
        let second_changed = sim.now.timestamp() != now.timestamp();
        sim.now = now;
        if let Some(sub) = &sim.subscription {
            sub.sink.set_server_time(now);
        }
        // After a suspended browser tab, discard the elapsed silence rather than replaying it.
        if now - sim.next_trade > TimeDelta::seconds(5) {
            sim.next_trade = now;
        }
        while sim.next_trade <= now {
            sim.trade();
        }
        if sim.id != trade_id
            && let (Some(time), Some(sub)) = (empty, &sim.subscription)
            && let Some(bar) = sim
                .history_bars(
                    sub.timeframe,
                    sub.clock.clone(),
                    sub.extended_hours,
                    sim.adjusted,
                    true,
                )
                .into_iter()
                .find(|bar| sub.clock.same_bar(bar.time, time))
        {
            // The first execution replaces the carried open of an empty latest-page candle.
            sub.sink.push_bar(bar);
        }
        if second_changed {
            sim.options.retain(|(_, sink)| sink.is_active());
            for (query, sink) in &sim.options {
                sink.push(sim.options_volume(query));
            }
            sim.push_option_chains();
        }
        if second_changed && let Some(sub) = &sim.subscription {
            sub.sink.set_server_time(now);
            if sim
                .shown_trade(
                    &Tick::new(now, sim.price_ticks as f64 * sim.tick_size, 0.0, None),
                    sub.extended_hours,
                )
                .is_some()
            {
                sub.sink.advance_time(now);
                if let Some(quote) = sim.quote(now) {
                    let sink = sub.sink.clone();
                    let symbol = sim.symbol.clone();
                    sim.capture.push(
                        &symbol,
                        now,
                        egui_charts::data::MarketEvent::Quote(quote.clone()),
                    );
                    sink.push_quote(quote);
                }
            }
        }
        let to_trade = (sim.next_trade - now).to_std().unwrap_or_default();
        let to_second = std::time::Duration::from_millis(
            (1000 - now.timestamp_millis().rem_euclid(1000)) as u64,
        );
        to_trade.min(to_second).min(to_stream)
    }
}

/// The catalog entry of `symbol`, in any case.
fn catalog(symbol: &str) -> Option<&'static DemoSymbol> {
    DemoSymbol::catalog()
        .iter()
        .find(|spec| spec.symbol.eq_ignore_ascii_case(symbol))
}

/// Decimals of the prices of a catalog symbol.
pub(super) fn price_decimals(symbol: &str) -> Option<u8> {
    Some(if catalog(symbol)?.start_price < 10.0 {
        4
    } else {
        2
    })
}

impl Simulation {
    fn set_price_unit(&mut self, cents: bool) {
        if self.cents == cents {
            return;
        }
        let factor = if cents { 100.0 } else { 0.01 };
        self.cents = cents;
        self.tick_size *= factor;
        for bar in self.history.iter_mut().chain(&mut self.daily_history) {
            bar.open *= factor;
            bar.high *= factor;
            bar.low *= factor;
            bar.close *= factor;
        }
        for trade in &mut self.trades {
            trade.price *= factor;
        }
        self.market = None;
        self.orders = None;
        self.capture = super::replay::Capture::new();
        self.comparison_snapshot = None;
        self.push_option_chains();
    }

    /// Open time of the bar that an instant at `time` joins on `clock`: on a daily or longer
    /// clock with a session, the bar of its trading date in the symbol's hours; otherwise
    /// `clock.bar_open(time)`.
    fn instant_bar_open(
        &self,
        clock: &BarClock,
        timeframe: Timeframe,
        time: DateTime<Utc>,
    ) -> DateTime<Utc> {
        if clock.has_session()
            && timeframe.duration_ms() >= Timeframe::Day1.duration_ms()
            && let (Some(hours), Some(session)) = (self.hours, DemoSymbol::session(&self.symbol))
        {
            let date = hours.trading_date(time);
            let offset = crate::sampledata::session_clock_offset(clock, &session);
            clock.bar_open(date.and_hms_opt(12, 0, 0).unwrap().and_utc() - offset)
        } else {
            clock.bar_open(time)
        }
    }

    fn history_page(&self, request: &HistoryRequest) -> HistoryPage {
        let recent = request.before.is_none() && self.initializing.is_none();
        let mut bars = self.history_bars(
            request.timeframe,
            request.clock.clone(),
            request.extended_hours,
            matches!(
                request.conversion.as_deref(),
                Some("adjusted" | "cents-adjusted")
            ),
            recent,
        );
        let open = self.instant_bar_open(&request.clock, request.timeframe, self.now);
        if recent
            && request.timeframe.duration_ms() > 0
            && (!request.clock.has_session()
                || self
                    .hours
                    .is_none_or(|hours| hours.is_open(self.now, request.extended_hours)))
            && let Some(last) = bars.last()
            && last.time < open
        {
            bars.push(Bar::new(
                open, last.close, last.close, last.close, last.close, 0.0,
            ));
        }
        let factor = self.unit_factor(request.conversion.as_deref());
        for bar in &mut bars {
            bar.open *= factor;
            bar.high *= factor;
            bar.low *= factor;
            bar.close *= factor;
        }
        super::feeds::history_page(&bars, request.since, request.before, request.count)
    }

    /// The factor from this source's price unit to the one `conversion` asks for: 100 from
    /// dollars to cents, 0.01 back and otherwise 1.
    fn unit_factor(&self, conversion: Option<&str>) -> f64 {
        match (
            conversion.is_some_and(|c| c.starts_with("cents")),
            self.cents,
        ) {
            (true, false) => 100.0,
            (false, true) => 0.01,
            _ => 1.0,
        }
    }

    /// Up to `request.count` executions of `[since, before)`, the newest when there are more, on
    /// the chart's session and price basis: the retained ones and, before them, those re-created
    /// for the archived minutes. History ends with the first archived minute. Every execution has
    /// a millisecond of its own, so the count never splits an instant.
    fn trade_page(&self, request: &TradeRequest) -> TradePage {
        let before = request.before.unwrap_or(DateTime::<Utc>::MAX_UTC);
        let since = request.since.unwrap_or(DateTime::<Utc>::MIN_UTC);
        let count = request.count;
        if count == 0 || since >= before {
            return TradePage::new(Vec::new(), false);
        }
        let extended = self.extended_hours().unwrap_or(false);
        let shown = |trade: &Tick| {
            (since..before)
                .contains(&trade.ts)
                .then(|| self.shown_trade(trade, extended))
                .flatten()
        };
        let end = self.trades.partition_point(|trade| trade.ts < before);
        let mut page: Vec<_> = (self.trades.range(..end).rev())
            .take_while(|trade| trade.ts >= since)
            .filter_map(|trade| self.shown_trade(trade, extended))
            .take(count)
            .collect();
        let archived = &self.history[..self.archived_end()];
        let end = archived.partition_point(|bar| bar.time < before);
        for bar in archived[..end].iter().rev() {
            if page.len() == count || bar.time + TimeDelta::minutes(1) <= since {
                break;
            }
            // A closed minute shows no executions, so it need not be re-created.
            if self.shown_price(bar.time, bar.close, extended).is_some() {
                let left = count - page.len();
                let trades = self.minute_trades(bar);
                page.extend(trades.iter().rev().filter_map(shown).take(left));
            }
        }
        let full = page.len() == count;
        let end_of_history = !full && self.history.first().is_none_or(|first| first.time >= since);
        page.reverse();
        let factor = self.unit_factor(request.conversion.as_deref());
        for trade in &mut page {
            trade.price *= factor;
        }
        if page.is_empty() && !end_of_history {
            // The walk stopped at `since`; older executions continue before it.
            return TradePage::new(page, false).with_continue_before(since);
        }
        TradePage::new(page, end_of_history)
    }

    /// The footprint rows of the newest four hours at most of `request`'s range, built from the
    /// executions [`Self::trade_page`] answers for it. A latest range runs from the bar of the
    /// first retained execution to the open of the bar of the newest one, whose executions reach
    /// the chart on the stream.
    fn footprint_page(&self, request: &FootprintRequest) -> Result<FootprintPage, FeedError> {
        let (Some(first), Some(newest)) = (self.trades.front(), self.trades.back()) else {
            return Err(FeedError::NotSupported);
        };
        let clock = &request.clock;
        let before = request.before.unwrap_or_else(|| clock.bar_open(newest.ts));
        let since = request.since.unwrap_or_else(|| clock.bar_open(first.ts));
        let mut trades = TradeRequest::new(request.symbol.clone(), usize::MAX);
        trades.before = Some(before);
        // Re-created minutes hold a few hundred executions each; the chart asks again for the rest.
        trades.since = Some(since.max(before - TimeDelta::hours(4)));
        trades.conversion = request.conversion.clone();
        let page = self.trade_page(&trades);
        let mut rows = Footprint::new(clock.clone(), request.tick_size, request.ticks_per_row)?;
        for trade in &page.trades {
            rows.push(trade)?;
        }
        let mut bars: Vec<_> = rows.bars().values().cloned().collect();
        let start = bars.len().saturating_sub(request.count);
        let bars = bars.split_off(start);
        let end_of_history = page.end_of_history && start == 0;
        Ok(FootprintPage::new(bars, before, end_of_history))
    }

    /// Up to `request.count` columns of `[since, before)` on the request's cadence grid, the
    /// newest when there are more: in each, a book quoted one tick around the last shown execution
    /// before the column ends, rows as the request groups them. A latest page ends with the last
    /// whole period. Only periods in the session have columns, and history ends with the first
    /// archived minute.
    fn depth_page(&self, request: &DepthRequest) -> Result<DepthPage, FeedError> {
        let config = &request.config;
        DepthHistory::new(config.clone())?;
        let Some(cadence) = config.cadence.num_nanoseconds() else {
            return Err(FeedError::InvalidData(format!(
                "depth history cadence {} is too long",
                config.cadence
            )));
        };
        if !(request.tick_size.is_finite() && request.tick_size > 0.0) {
            return Err(FeedError::InvalidData(format!(
                "depth tick size must be finite and positive, got {}",
                request.tick_size
            )));
        }
        if (config.orders.as_ref()).is_some_and(|filter| *filter != OrderFilter::default()) {
            // Re-created history has no individual orders to filter.
            return Err(FeedError::NotSupported);
        }
        if request.count == 0
            || request
                .since
                .zip(request.before)
                .is_some_and(|(s, b)| s >= b)
        {
            return Ok(DepthPage::new(Vec::new(), false));
        }
        let Some(oldest) = self.history.first().map(|bar| bar.time) else {
            return Ok(DepthPage::new(Vec::new(), true));
        };
        let nanos = |time: DateTime<Utc>| {
            time.timestamp_nanos_opt()
                .unwrap_or(if time.timestamp() < 0 {
                    i64::MIN
                } else {
                    i64::MAX
                })
        };
        // The newest column opens before `before`, or ends by `now` on a latest page.
        let mut start = match request.before {
            Some(before) => nanos(before).saturating_sub(1).div_euclid(cadence),
            None => nanos(self.now).div_euclid(cadence).saturating_sub(1),
        }
        .saturating_mul(cadence);
        let lower = request.since.map_or(i64::MIN, |since| {
            let since = nanos(since);
            since
                .div_euclid(cadence)
                .saturating_add(i64::from(since.rem_euclid(cadence) > 0))
                .saturating_mul(cadence)
        });
        let extended = self.extended_hours().unwrap_or(false);
        let factor = self.unit_factor(request.conversion.as_deref());
        let seed = DemoSymbol::find(&self.symbol).seed;
        let archived = &self.history[..self.archived_end()];
        // Sessions and re-created executions change by the minute: keep both for the minute at hand.
        let mut session = (i64::MIN, false);
        let mut minute = (DateTime::<Utc>::MIN_UTC, Vec::new());
        let mut columns = Vec::new();
        let mut end_of_history = false;
        while start >= lower && columns.len() < request.count {
            let time = DateTime::from_timestamp_nanos(start);
            let end = time + config.cadence;
            if end <= oldest {
                end_of_history = true;
                break;
            }
            let opened = time.timestamp().div_euclid(60);
            if session.0 != opened {
                session = (opened, self.shown_price(time, 0.0, extended).is_some());
            }
            if session.1 {
                let last = end - TimeDelta::nanoseconds(1);
                let at = archived.partition_point(|bar| bar.time <= last);
                let price = match at.checked_sub(1).map(|at| &archived[at]) {
                    Some(bar)
                        if last - bar.time < TimeDelta::minutes(1)
                            && self.shown_price(bar.time, bar.close, extended).is_some() =>
                    {
                        if minute.0 != bar.time {
                            minute = (bar.time, self.minute_trades(bar));
                        }
                        (minute.1.iter().rev())
                            .find(|trade| trade.ts < end)
                            .and_then(|trade| self.shown_price(trade.ts, trade.price, extended))
                    }
                    _ => self.newest_shown(end, extended).map(|(_, price)| price),
                };
                let Some(price) = price else {
                    end_of_history = true;
                    break;
                };
                let ticks = (price / self.tick_size).round() as i64;
                // Levels run away from the touch, so the rows they fall in come best first.
                let side = |sign: i64| {
                    let mut rows: Vec<(i64, f64)> = Vec::new();
                    for distance in 0..super::market::DEPTH {
                        let level = ticks + sign * (1 + distance);
                        let price = level as f64 * self.tick_size * factor;
                        let row = ((price / request.tick_size).round() as i64)
                            .div_euclid(i64::from(config.ticks_per_row));
                        let size = resting_at(seed, level, distance, opened);
                        if let Some((held, total)) = rows.last_mut()
                            && *held == row
                        {
                            *total += size;
                        } else if rows.len() == config.rows {
                            break;
                        } else {
                            rows.push((row, size));
                        }
                    }
                    rows
                };
                let mut column = DepthColumn::default();
                column.time = time;
                column.span = config.cadence;
                column.bids = side(-1);
                column.asks = side(1);
                columns.push(column);
            }
            let Some(earlier) = start.checked_sub(cadence) else {
                break;
            };
            start = earlier;
        }
        columns.reverse();
        if columns.is_empty() && !end_of_history {
            // Only `since` can stop a walk that found no column; it lies before `before`.
            if let Some(since) = request.since {
                return Ok(DepthPage::new(columns, false).with_continue_before(since));
            }
        }
        Ok(DepthPage::new(columns, end_of_history))
    }

    /// The executions of the archived minute `bar`, re-created so that they fold back into it:
    /// the first at its open, one at its high and one at its low, the last at its close, sizes
    /// adding up to its volume, each at its own millisecond and with its own id.
    fn minute_trades(&self, bar: &Bar) -> Vec<Tick> {
        let mut random = mix(DemoSymbol::find(&self.symbol).seed ^ bar.time.timestamp() as u64);
        let mut draw = move || {
            random = mix(random);
            random
        };
        let volume = bar.volume;
        // Archived volumes are whole: generated minutes hold at least 400, streamed ones a fill of
        // at least 10.
        let whole = volume >= 4.0 && volume.fract() == 0.0;
        debug_assert!(whole, "volume {volume}");
        if !whole {
            return Vec::new();
        }
        // Fill sizes as the stream draws them.
        let mut sizes = Vec::new();
        let mut left = volume;
        while left > 0.0 {
            let u = (draw() % 1000 + 1) as f64 / 1001.0;
            let size = (10.0 / u.sqrt()).round().min(left);
            sizes.push(size);
            left -= size;
        }
        if sizes.len() < 4 {
            let quarter = (volume / 4.0).floor();
            sizes = vec![quarter, quarter, quarter, volume - 3.0 * quarter];
        }
        let n = sizes.len();
        // Distinct milliseconds and ids within the minute.
        debug_assert!(n <= 60_000, "{n} executions");
        let tick = |price: f64| (price / self.tick_size).round() as i64;
        let (open, high, low, close) = (
            tick(bar.open),
            tick(bar.high),
            tick(bar.low),
            tick(bar.close),
        );
        let at_high = 1 + (draw() % (n as u64 - 2)) as usize;
        let mut at_low = 1 + (draw() % (n as u64 - 3)) as usize;
        if at_low >= at_high {
            at_low += 1;
        }
        let mut waypoints = [(0, open), (at_high, high), (at_low, low), (n - 1, close)];
        waypoints.sort_unstable();
        // A path through the waypoints with a few ticks of noise, inside the bar's range.
        let mut ticks = Vec::with_capacity(n);
        for pair in waypoints.windows(2) {
            let ((from, a), (to, b)) = (pair[0], pair[1]);
            ticks.push(a);
            for i in from + 1..to {
                let line = a + (b - a) * (i - from) as i64 / (to - from) as i64;
                ticks.push((line + (draw() % 5) as i64 - 2).clamp(low, high));
            }
        }
        ticks.push(close);
        let minute = bar.time.timestamp().div_euclid(60) as u64;
        let mut previous = open;
        (ticks.into_iter().zip(sizes).enumerate())
            .map(|(i, (k, size))| {
                // The bar's own prices at its open, close and extremes keep its values exact.
                let price = if i == 0 {
                    bar.open
                } else if i == n - 1 {
                    bar.close
                } else if k == high {
                    bar.high
                } else if k == low {
                    bar.low
                } else {
                    k as f64 * self.tick_size
                };
                let side = if k >= previous {
                    OrderSide::Buy
                } else {
                    OrderSide::Sell
                };
                previous = k;
                let time = bar.time + TimeDelta::milliseconds(i as i64 * 60_000 / n as i64);
                Tick::new(time, price, size, Some(side))
                    .with_id(SYNTHETIC_IDS | (minute << 16) | i as u64)
            })
            .collect()
    }

    fn history_bars(
        &self,
        timeframe: Timeframe,
        clock: BarClock,
        extended_hours: bool,
        adjusted: bool,
        recent: bool,
    ) -> Vec<Bar> {
        let session = if !clock.has_session() {
            SessionType::Full24x7
        } else if extended_hours {
            SessionType::ETH
        } else {
            SessionType::RTH
        };
        if timeframe.duration_ms() < 60_000 || timeframe.duration_ms() % 60_000 != 0 {
            // Trade-based bars keep their grouping anchor in the execution stream.
            if !recent || timeframe.duration_ms() <= 0 {
                return Vec::new();
            }
            let trades: Vec<_> = self
                .trades
                .iter()
                .filter(|trade| {
                    session == SessionType::Full24x7
                        || self
                            .hours
                            .is_none_or(|hours| hours.is_open(trade.ts, extended_hours))
                })
                .cloned()
                .map(|mut trade| {
                    if adjusted
                        && let Some((dividend, factor)) = self.dividend
                        && trade.ts < dividend
                    {
                        trade.price *= factor;
                    }
                    trade.price += self.roll_offset(trade.ts);
                    trade
                })
                .collect();
            return aggregate_trades(&trades, clock).expect("generated executions");
        }
        // Native minutes already fold the retained executions, including their unfinished minute.
        let end = if recent {
            self.history.len()
        } else {
            self.archived_end()
        };
        let source = &self.history[..end];
        let mut shown = session_bars(
            &self.symbol,
            source,
            session,
            adjusted,
            self.dividend.map(|(time, _)| time),
        );
        self.unroll(&mut shown);
        self.resampled_history(&shown, timeframe, clock, extended_hours, adjusted, None)
    }

    fn resampled_history(
        &self,
        minutes: &[Bar],
        timeframe: Timeframe,
        clock: BarClock,
        extended_hours: bool,
        adjusted: bool,
        before: Option<DateTime<Utc>>,
    ) -> Vec<Bar> {
        if timeframe.duration_ms() < Timeframe::Day1.duration_ms() {
            return resample(minutes, Timeframe::Min1, clock).expect("nested minute history");
        }
        let mut days: Vec<_> = self
            .daily_history
            .iter()
            .filter(|bar| {
                before.is_none_or(|time| {
                    bar.time
                        .date_naive()
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_utc()
                        + TimeDelta::days(1)
                        <= time
                })
            })
            .cloned()
            .map(|mut bar| {
                if adjusted
                    && let Some((dividend, factor)) = self.dividend
                    && bar.time < dividend
                {
                    bar.open *= factor;
                    bar.high *= factor;
                    bar.low *= factor;
                    bar.close *= factor;
                }
                bar
            })
            .collect();
        self.unroll(&mut days);
        let session = DemoSymbol::session(&self.symbol).unwrap_or_else(us_equity_session);
        let mut bars = session_calendar_history(&days, minutes, clock.clone(), &session);
        if self.settlement_as_close && DemoSymbol::find(&self.symbol).exchange == "Futures" {
            let now = before.map_or(self.now, |time| time.min(self.now));
            let settlements = self.collect_settlements(&days, minutes, now);
            self.apply_settlements(
                &mut bars,
                &settlements,
                timeframe,
                &clock,
                extended_hours,
                now,
            );
        }
        bars
    }

    /// What the roll moves a price at `time` by: the expiring contract's prices sit
    /// `ROLL_TICKS` lower without back adjustment.
    fn roll_offset(&self, time: DateTime<Utc>) -> f64 {
        match self.roll {
            Some(roll) if !self.back_adjust && time < roll => -(ROLL_TICKS as f64) * self.tick_size,
            _ => 0.0,
        }
    }

    /// Moves the bars before the roll onto the expiring contract's level; `bars` are in time order.
    fn unroll(&self, bars: &mut [Bar]) {
        let Some(roll) = self.roll.filter(|_| !self.back_adjust) else {
            return;
        };
        let offset = -(ROLL_TICKS as f64) * self.tick_size;
        for bar in bars {
            if bar.time >= roll {
                break;
            }
            bar.open += offset;
            bar.high += offset;
            bar.low += offset;
            bar.close += offset;
        }
    }

    /// Collects the weekday 16:00 New York settlements from the daily archive and completed
    /// 15:59 New York minutes up to `now`.
    fn collect_settlements(
        &self,
        days: &[Bar],
        minutes: &[Bar],
        now: DateTime<Utc>,
    ) -> Vec<(chrono::NaiveDate, DateTime<Utc>, f64)> {
        use chrono::{Datelike, TimeZone, Weekday};

        let zone = us_equity_zone();
        let is_weekday = |day: chrono::NaiveDate| {
            matches!(
                day.weekday(),
                Weekday::Mon | Weekday::Tue | Weekday::Wed | Weekday::Thu | Weekday::Fri
            )
        };
        let tick = self.tick_size;
        let mut settlements: Vec<(chrono::NaiveDate, DateTime<Utc>, f64)> =
            Vec::with_capacity(days.len() + 8);
        for day in days {
            let date = day.time.date_naive();
            if !is_weekday(date) {
                continue;
            }
            let at = zone
                .from_local_datetime(&date.and_time(SETTLEMENT_TIME))
                .single()
                .expect("the settlement instant exists")
                .to_utc();
            let price = (((day.open / tick).round() + 3.0 * (day.close / tick).round()) / 4.0)
                .round()
                * tick;
            settlements.push((date, at, price));
        }
        for minute in minutes {
            let end = minute.time + TimeDelta::minutes(1);
            if end > now {
                break;
            }
            let local = end.with_timezone(&zone);
            if is_weekday(local.date_naive()) && local.time() == SETTLEMENT_TIME {
                settlements.push((local.date_naive(), end, minute.close));
            }
        }
        settlements
    }

    /// Replaces the close of completed daily and longer futures bars with the last 16:00 New York
    /// settlement in each bar's span, clamped to `[low, high]`.
    fn apply_settlements(
        &self,
        bars: &mut [Bar],
        settlements: &[(chrono::NaiveDate, DateTime<Utc>, f64)],
        timeframe: Timeframe,
        clock: &BarClock,
        extended_hours: bool,
        now: DateTime<Utc>,
    ) {
        if settlements.is_empty() {
            return;
        }
        if clock.has_session()
            && let (Some(hours), Some(session)) = (self.hours, DemoSymbol::session(&self.symbol))
        {
            let offset = crate::sampledata::session_clock_offset(clock, &session);
            let utc_clock =
                BarClock::new(timeframe).with_session(us_equity_zone(), session, extended_hours);
            let mut next = 0;
            let len = bars.len();
            for (i, bar) in bars.iter_mut().enumerate() {
                let mut settled = None;
                while next < settlements.len() {
                    let (date, _, price) = settlements[next];
                    let slot =
                        clock.bar_open(date.and_hms_opt(12, 0, 0).unwrap().and_utc() - offset);
                    if slot < bar.time {
                        next += 1;
                        continue;
                    }
                    if slot > bar.time {
                        break;
                    }
                    settled = Some((date, price));
                    next += 1;
                }
                if let Some((date, price)) = settled {
                    let completed = i + 2 < len || {
                        let utc_open =
                            utc_clock.bar_open(date.and_hms_opt(0, 0, 0).unwrap().and_utc());
                        hours
                            .bar_session_close(utc_open, timeframe, extended_hours)
                            .is_some_and(|close| close <= now)
                    };
                    if completed {
                        bar.close = price.clamp(bar.low, bar.high);
                    }
                }
            }
            return;
        }
        let mut next = 0;
        for i in 0..bars.len() {
            let start = bars[i].time;
            let end = bars.get(i + 1).map(|bar| bar.time);
            while next < settlements.len() && settlements[next].1 < start {
                next += 1;
            }
            let mut settled = None;
            while next < settlements.len() && end.is_none_or(|end| settlements[next].1 < end) {
                settled = Some(settlements[next].2);
                next += 1;
            }
            if let Some(price) = settled
                && !clock.same_bar(start, now)
            {
                bars[i].close = price.clamp(bars[i].low, bars[i].high);
            }
        }
    }

    /// The displayed symbol's session, also when this is the host rather than its stream.
    fn extended_hours(&self) -> Option<bool> {
        self.subscription
            .as_ref()
            .map(|sub| sub.extended_hours)
            .or_else(|| {
                self.streams.iter().find_map(|feed| {
                    let sim = feed.state();
                    let sub = sim.subscription.as_ref()?;
                    (sub.symbol == self.symbol).then_some(sub.extended_hours)
                })
            })
    }

    fn options_volume(&self, query: &OptionsVolumeQuery) -> Vec<OptionsVolume> {
        if query.symbol != self.symbol || query.expiries.is_empty() {
            return Vec::new();
        }
        let price = self.price_ticks as f64 * self.tick_size;
        let step = 10_f64.powf((price.abs().max(1.0) * 0.002).log10().floor());
        let center = (price / step).round();
        let expiries = (*query.expiries.end() - *query.expiries.start()).num_days() as f64 + 1.0;
        (-12..=12)
            .map(|offset| {
                let weight = (13 - i32::abs(offset)) as f64;
                let live = (self.id % 100) as f64;
                OptionsVolume::new(
                    (center + offset as f64) * step,
                    expiries * (weight * (30 + offset) as f64 + live),
                    expiries * (weight * (30 - offset) as f64 + live / 2.0),
                )
            })
            .collect()
    }

    /// The listed contracts of `symbol` expiring in `expiries`, priced at the last trade, or none
    /// for a symbol the feed does not show. Open interest is a daily figure around the listed
    /// strikes; volume grows with every execution; prices, implied volatility and gamma follow
    /// the price.
    fn option_quotes(
        &self,
        symbol: &str,
        expiries: &RangeInclusive<NaiveDate>,
    ) -> Vec<OptionQuote> {
        if symbol != self.symbol {
            return Vec::new();
        }
        let price = self.price_ticks as f64 * self.tick_size;
        let today = self.now.date_naive();
        let step = strike_spacing(price);
        let center_index = (price / (10.0 * step)).round() as i64 * 10;
        let center = center_index as f64 * step;
        let inv_sqrt_tau = 1.0 / std::f64::consts::TAU.sqrt();
        let mut rows = Vec::new();
        for expiry in option_expiries(today) {
            if !expiries.contains(&expiry) {
                continue;
            }
            let days = (expiry - today).num_days().max(0);
            let years = (days as f64 + 0.5) / 365.0;
            let sqrt_years = years.sqrt();
            let monthly = if (15..=21).contains(&expiry.day()) && expiry.weekday() == Weekday::Fri {
                3.0
            } else {
                1.0
            };
            let date_tag = expiry.format("%y%m%d");
            for n in center_index - 30..=center_index + 30 {
                let strike = n as f64 * step;
                let x = (strike / price).ln();
                let iv = 0.22 + 0.5 * x * x - 0.1 * x;
                let v = iv * sqrt_years;
                let d1 = (-x + v * v / 2.0) / v;
                let d2 = d1 - v;
                let call = (price * normal_cdf(d1) - strike * normal_cdf(d2)).max(0.0);
                let put = (call - price + strike).max(0.0);
                let gamma = (-d1 * d1 / 2.0).exp() * inv_sqrt_tau / (price * v);
                let shape = (-((strike / center).ln() / 0.12).powi(2)).exp();
                let round = if n % 5 == 0 { 2.0 } else { 1.0 };
                let jitter = 0.8
                    + 0.4
                        * ((n as f64 * 12.9898 + expiry.num_days_from_ce() as f64 * 78.233).sin()
                            * 43_758.545_3)
                            .fract()
                            .abs();
                for (kind, code, mid) in
                    [(OptionKind::Call, 'C', call), (OptionKind::Put, 'P', put)]
                {
                    let spread = (mid * 0.02).max(self.tick_size);
                    let bid =
                        ((mid - spread / 2.0) / self.tick_size).floor().max(0.0) * self.tick_size;
                    let ask = ((mid + spread / 2.0) / self.tick_size).ceil() * self.tick_size;
                    let side = match kind {
                        OptionKind::Call if strike > center => 1.3,
                        OptionKind::Put if strike < center => 1.3,
                        _ => 0.8,
                    };
                    let open_interest = (4_000.0 * shape * side * round * monthly * jitter).round();
                    let volume = (open_interest * 0.25 * (1.0 + self.id as f64 / 2_000.0)
                        / (1.0 + days as f64 / 7.0))
                        .round();
                    let mut quote = OptionQuote::new(
                        format!("{symbol}-{date_tag}-{code}{strike}"),
                        expiry,
                        strike,
                        kind,
                        self.now,
                    );
                    quote.multiplier = Some(100.0);
                    quote.bid = Some(bid);
                    quote.ask = Some(ask);
                    quote.volume = Some(volume);
                    quote.open_interest = Some(open_interest);
                    quote.implied_volatility = Some(iv);
                    quote.gamma = Some(gamma);
                    quote.underlying_price = Some(price);
                    rows.push(quote);
                }
            }
        }
        rows
    }

    /// Pushes every live chain and gamma exposure snapshot again, dropping subscriptions no
    /// consumer holds.
    fn push_option_chains(&mut self) {
        self.chains.retain(|(_, sink)| sink.is_active());
        for (query, sink) in &self.chains {
            // A refused snapshot shows as the chain's error.
            let _ = sink.push(self.option_quotes(&query.symbol, &query.expiries));
        }
        self.exposures.retain(|(_, sink)| sink.is_active());
        for (query, sink) in &self.exposures {
            self.push_exposure(query, sink);
        }
    }

    /// Gamma exposure of the chain in `query`, with the demo model's zero-gamma level 2% below
    /// the price on the strike grid. Nothing is pushed while the chain is empty.
    fn push_exposure(&self, query: &OptionExposureQuery, sink: &OptionExposureSink) {
        let quotes = self.option_quotes(&query.symbol, &query.expiries);
        if let Ok(Some(mut exposure)) = OptionExposure::gamma(&quotes) {
            let price = self.price_ticks as f64 * self.tick_size;
            let step = strike_spacing(price);
            exposure.zero_gamma = Some((price * 0.98 / step).round() * step);
            let _ = sink.push(exposure);
        }
    }

    fn session(&self, extended_hours: bool) -> SessionType {
        if self.continuous {
            SessionType::Full24x7
        } else if extended_hours {
            SessionType::ETH
        } else {
            SessionType::RTH
        }
    }

    fn archived_end(&self) -> usize {
        self.trades.front().map_or(self.history.len(), |first| {
            let open = BarClock::new(Timeframe::Min1).bar_open(first.ts);
            self.history.partition_point(|bar| bar.time < open)
        })
    }

    fn shown_history(&self, source: &[Bar], extended_hours: bool) -> Vec<Bar> {
        let mut bars = session_bars(
            &self.symbol,
            source,
            self.session(extended_hours),
            self.adjusted,
            self.dividend.map(|(time, _)| time),
        );
        self.unroll(&mut bars);
        bars
    }

    /// The price at `time` on the chart's session and price basis, `None` outside the session.
    fn shown_price(&self, time: DateTime<Utc>, price: f64, extended_hours: bool) -> Option<f64> {
        if !self.continuous
            && let Some(hours) = self.hours
            && !hours.is_open(time, extended_hours)
        {
            return None;
        }
        let mut price = price + self.roll_offset(time);
        if self.adjusted
            && let Some((dividend, factor)) = self.dividend
            && time < dividend
        {
            price *= factor;
        }
        Some(price)
    }

    fn shown_trade(&self, trade: &Tick, extended_hours: bool) -> Option<Tick> {
        let price = self.shown_price(trade.ts, trade.price, extended_hours)?;
        let mut trade = trade.clone();
        trade.price = price;
        Some(trade)
    }

    /// The newest trade or history close before `before` in `session`. Each closed candidate
    /// moves the bound to the preceding session, including when the stream has gaps.
    fn newest(
        &self,
        mut before: DateTime<Utc>,
        session: SessionType,
    ) -> Option<(DateTime<Utc>, f64)> {
        loop {
            let extended = session == SessionType::ETH;
            if session != SessionType::Full24x7 {
                before = latest_open_end(&self.symbol, before, extended);
            }
            let trades = self.trades.partition_point(|trade| trade.ts < before);
            let history = &self.history[..self.archived_end()];
            let bars = history.partition_point(|bar| bar.time < before);
            let (time, price) = self
                .trades
                .range(..trades)
                .next_back()
                .map(|trade| (trade.ts, trade.price))
                .or_else(|| history[..bars].last().map(|bar| (bar.time, bar.close)))?;
            if session == SessionType::Full24x7
                || self.hours.is_none_or(|hours| hours.is_open(time, extended))
            {
                return Some((time, price));
            }
            before = time;
        }
    }

    /// The newest price on the chart's session and dividend basis.
    fn newest_shown(
        &self,
        before: DateTime<Utc>,
        extended_hours: bool,
    ) -> Option<(DateTime<Utc>, f64)> {
        let session = if self.hours.is_some() {
            self.session(extended_hours)
        } else {
            SessionType::Full24x7
        };
        let (time, price) = self.newest(before, session)?;
        Some((time, self.shown_price(time, price, extended_hours)?))
    }

    fn random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    /// The best bid and ask of the subscription's book.
    fn quote(&self, ts: DateTime<Utc>) -> Option<Level1Quote> {
        self.market
            .as_ref()
            .map(|market| market.quote(ts))
            .or_else(|| {
                self.streams.iter().find_map(|feed| {
                    let sim = feed.state();
                    let market = sim.market.as_ref()?;
                    (sim.symbol == self.symbol && sim.cents == self.cents).then(|| market.quote(ts))
                })
            })
    }

    /// The price in ticks a trade at the current price would show at.
    fn shown_ticks(&self, now: DateTime<Utc>, extended_hours: bool) -> Option<i64> {
        let price = self.price_ticks as f64 * self.tick_size;
        let shown = self.shown_trade(&Tick::new(now, price, 0.0, None), extended_hours)?;
        Some((shown.price / self.tick_size).round() as i64)
    }

    fn trade(&mut self) {
        let random_step = (self.random() % 11) as i64 - 5;
        // Six rapid fills periodically sweep the order-level symbol, alternating direction.
        let sweep = self.symbol == ORDER_LEVEL_SYMBOL
            && self.id % 1_000 < 6
            && self
                .capture
                .detectors
                .as_ref()
                .is_some_and(|detectors| detectors.settings().stop_runs.enabled);
        let step = if sweep {
            if (self.id / 1_000).is_multiple_of(2) {
                1
            } else {
                -1
            }
        } else {
            random_step
        };
        self.price_ticks = (self.price_ticks + step).max(1);
        let u = (self.random() % 1000 + 1) as f64 / 1001.0;
        let size = (10.0 / u.sqrt()).round();
        let side = if step >= 0 {
            OrderSide::Buy
        } else {
            OrderSide::Sell
        };
        let trade = Tick::new(
            self.next_trade,
            self.price_ticks as f64 * self.tick_size,
            size,
            Some(side),
        )
        .with_id(self.id);
        self.id += 1;
        *self.volume_by_day.entry(trade.ts.date_naive()).or_default() += trade.size;
        self.signals.retain(Events::is_active);
        if self.initializing.is_none() {
            for events in &self.signals {
                events.push(SignalEvent::Upsert(live_signal(trade.ts, trade.price)));
            }
        }

        if self.initializing.is_none()
            && let Some(sub) = &self.subscription
            && let Some(mut shown) = self.shown_trade(&trade, sub.extended_hours)
        {
            let price = (shown.price / self.tick_size).round() as i64;
            // The book before this trade holds the quote it printed against.
            if let Some(market) = &self.market {
                let quote = market.quote(trade.ts);
                shown = shown.with_bid_ask(quote.bid, quote.ask);
            }
            if self.capture.needs_checkpoint(trade.ts)
                && let Some(market) = &self.market
            {
                self.capture.record(
                    &self.symbol,
                    trade.ts,
                    book_snapshot(market, self.orders.as_ref(), trade.ts),
                );
            }
            self.capture.push(
                &self.symbol,
                shown.ts,
                egui_charts::data::MarketEvent::Trade(shown.clone()),
            );
            sub.sink.push_tick(shown);
            // A subscription made while no trade was shown gets its book with the first one.
            let market = self.market.get_or_insert_with(|| {
                let market = Market::new(&self.symbol, self.tick_size, price, self.random);
                self.orders =
                    order_level(&self.symbol, &market, trade.ts, self.tick_size, self.random);
                push_snapshot(sub, &market, self.orders.as_ref(), trade.ts);
                self.capture.push(
                    &self.symbol,
                    trade.ts,
                    book_snapshot(&market, self.orders.as_ref(), trade.ts),
                );
                market
            });
            let (sequence, delta) = market.trade(trade.ts, price, side, size);
            match &mut self.orders {
                Some(orders) => orders.apply(&sub.sink, delta, Some((side, price))),
                None => {
                    self.capture.push(
                        &self.symbol,
                        trade.ts,
                        egui_charts::data::MarketEvent::DepthDelta {
                            sequence,
                            book: delta.clone(),
                        },
                    );
                    sub.sink.push_depth_delta(sequence, delta);
                }
            }
            for _ in 0..CHURN_PER_TRADE {
                let (sequence, delta) = market.churn(trade.ts);
                match &mut self.orders {
                    Some(orders) => orders.apply(&sub.sink, delta, None),
                    None => {
                        self.capture.push(
                            &self.symbol,
                            trade.ts,
                            egui_charts::data::MarketEvent::DepthDelta {
                                sequence,
                                book: delta.clone(),
                            },
                        );
                        sub.sink.push_depth_delta(sequence, delta);
                    }
                }
            }
            if let Some(orders) = &mut self.orders {
                for (sequence, event) in orders.take_recorded() {
                    self.capture.push(
                        &self.symbol,
                        trade.ts,
                        egui_charts::data::MarketEvent::Order { sequence, event },
                    );
                }
            }
            let quote = market.quote(trade.ts);
            self.capture.push(
                &self.symbol,
                trade.ts,
                egui_charts::data::MarketEvent::Quote(quote.clone()),
            );
            sub.sink.push_quote(quote);
        }
        match self.history.last_mut() {
            Some(bar) if trade.ts >= bar.time && trade.ts - bar.time < TimeDelta::minutes(1) => {
                bar.high = bar.high.max(trade.price);
                bar.low = bar.low.min(trade.price);
                bar.close = trade.price;
                bar.volume += trade.size;
            }
            _ => self.history.push(Bar::new(
                BarClock::new(Timeframe::Min1).bar_open(trade.ts),
                trade.price,
                trade.price,
                trade.price,
                trade.price,
                trade.size,
            )),
        }
        if trade.ts >= self.retain_from {
            self.trades.push_back(trade);
        }
        if self.trades.len() > RETAINED_TRADES {
            // Archive whole minutes so replay never loses the beginning of a time bar.
            let clock = BarClock::new(Timeframe::Min1);
            let oldest = clock.bar_open(self.trades.front().unwrap().ts);
            let end = oldest + TimeDelta::minutes(1);
            while self.trades.front().is_some_and(|trade| trade.ts < end) {
                self.trades.pop_front();
            }
            let archived = self.archived_end();
            if archived > 10_000 {
                for bar in self.history.drain(..archived - 10_000) {
                    let dividend = self.dividend.map(|(time, _)| time);
                    if let Some(day) = self.daily_history.last_mut().filter(|day| {
                        day.time.date_naive() == bar.time.date_naive()
                            && dividend.is_none_or(|time| (day.time < time) == (bar.time < time))
                    }) {
                        day.high = day.high.max(bar.high);
                        day.low = day.low.min(bar.low);
                        day.close = bar.close;
                        day.volume += bar.volume;
                    } else {
                        self.daily_history.push(bar.clone());
                    }
                    let day = bar.time.date_naive();
                    if let Some(volume) = self.volume_by_day.get_mut(&day) {
                        *volume -= bar.volume;
                        if *volume <= 0.0 {
                            self.volume_by_day.remove(&day);
                        }
                    }
                }
            }
        }
        // Keep the price RNG sequence independent of the daily profile and clustered arrivals.
        let delay = 50
            + self.random() % 100
            + if self.random().is_multiple_of(13) {
                400
            } else {
                0
            };
        let intensity = arrival_intensity(self.next_trade.timestamp());
        let delay = if sweep {
            10
        } else {
            (delay as f64 / intensity).round().max(1.0) as i64
        };
        self.next_trade += TimeDelta::milliseconds(delay);
    }
}

/// The same daily activity and two-minute arrival clusters for bars and executions.
fn arrival_intensity(seconds: i64) -> f64 {
    let phase = seconds.rem_euclid(86_400) as f64 / 86_400.0 * std::f64::consts::TAU;
    let session = 1.0 + 0.6 * phase.cos();
    let mut burst = (seconds.div_euclid(120) as u64).wrapping_mul(0x9e3779b97f4a7c15);
    burst = (burst ^ (burst >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    session * (0.25 + 3.0 * ((burst >> 32) as f64 / u32::MAX as f64).powi(3))
}

/// The individual orders behind `market`, a new book of `symbol`, when its feed sends them.
fn order_level(
    symbol: &str,
    market: &Market,
    ts: DateTime<Utc>,
    tick_size: f64,
    seed: u64,
) -> Option<Orders> {
    (symbol == ORDER_LEVEL_SYMBOL).then(|| Orders::new(&market.snapshot(ts).1, tick_size, seed))
}

/// Pushes the whole book of `sub`: its individual orders when the feed sends them, otherwise
/// the aggregate depth. An aggregate push would discard the order queue.
fn push_snapshot(sub: &Subscription, market: &Market, orders: Option<&Orders>, ts: DateTime<Utc>) {
    match orders {
        Some(orders) => {
            let (sequence, orders) = orders.snapshot();
            sub.sink.push_order_snapshot(sequence, ts, orders);
        }
        None => {
            let (sequence, book) = market.snapshot(ts);
            sub.sink.push_depth_snapshot(sequence, book);
        }
    }
}

fn live_signal(time: DateTime<Utc>, price: f64) -> Signal {
    let mut signal = Signal::new(
        SignalId("live".into()),
        SignalShape::Marker {
            time,
            price: Some(price),
            direction: Direction::Neutral,
        },
        "Live analytics",
    );
    signal.label = Some("Host tick".into());
    signal.tooltip = Some("Synthetic analytics updated by the demo host.".into());
    signal
}

impl Signals for LiveFeed {
    fn subscribe(&self, symbol: &str, timeframe: Timeframe, events: Events<SignalEvent>) {
        if self.state().symbol != symbol {
            return;
        }
        self.1.subscribe(symbol, timeframe, events.clone());
        let bars = self.snapshot(timeframe, BarClock::new(timeframe), false);
        if let Some(last) = bars.last() {
            events.push(SignalEvent::Upsert(live_signal(last.time, last.close)));
            let first = &bars[bars.len().saturating_sub(20)];
            let mut signal = Signal::new(
                SignalId("zone".into()),
                SignalShape::Zone {
                    from: first.time,
                    to: Some(last.time),
                    low: first.low,
                    high: first.high,
                },
                "Zones",
            );
            signal.label = Some("Host zone".into());
            signal.tooltip = Some("A price zone supplied by the demo host.".into());
            events.push(SignalEvent::Upsert(signal));
            let mut signal = Signal::new(
                SignalId("level".into()),
                SignalShape::Level {
                    price: first.high,
                    from: Some(first.time),
                },
                "Levels",
            );
            signal.label = Some("Host level".into());
            signal.tooltip = Some("A level supplied by the demo host.".into());
            events.push(SignalEvent::Upsert(signal));
        }
        self.state().signals.push(events);
    }

    fn clicked(&self, id: &SignalId) {
        log::info!("Selected host signal: {}", id.0);
    }
}

fn metric_points(sim: &Simulation) -> Vec<MetricPoint> {
    let oldest = sim.history.first().map_or(sim.now, |bar| bar.time);
    let mut points: Vec<_> = (0..=(sim.now - oldest).num_seconds().max(0) / 300)
        .map(|i| open_interest(oldest + TimeDelta::seconds(i * 300)))
        .collect();
    // Include the developing five-minute point even when the oldest bar has an offset.
    let current = open_interest(sim.now);
    if points.last().is_none_or(|point| point.time != current.time) {
        points.push(current);
    }
    points
}

fn open_interest(time: DateTime<Utc>) -> MetricPoint {
    let slot = time.timestamp().div_euclid(300) * 300;
    MetricPoint::new(
        DateTime::from_timestamp(slot, 0).unwrap(),
        100_000.0 + (slot as f64 / 3600.0).sin() * 8_000.0,
    )
}

/// The expiries the demo lists on `today` (UTC) for every symbol: Mondays, Wednesdays and Fridays
/// of the next 14 days, Fridays of the next 56 days and the third Friday of this month and the
/// next six, from `today` on, ascending without duplicates.
fn option_expiries(today: NaiveDate) -> Vec<NaiveDate> {
    let mut dates: Vec<NaiveDate> = (0..56)
        .map(|offset| today + TimeDelta::days(offset))
        .filter(|date| match date.weekday() {
            Weekday::Mon | Weekday::Wed => *date < today + TimeDelta::days(14),
            Weekday::Fri => true,
            _ => false,
        })
        .collect();
    let first = today.with_day(1).expect("first of the month");
    dates.extend((0..=6).filter_map(|months| {
        let month = first.checked_add_months(Months::new(months))?;
        NaiveDate::from_weekday_of_month_opt(month.year(), month.month(), Weekday::Fri, 3)
            .filter(|date| *date >= today)
    }));
    dates.sort_unstable();
    dates.dedup();
    dates
}

/// The listed strike spacing for `price`: 1, 2 or 5 times a power of ten, between 0.4% and 1%
/// of the price.
fn strike_spacing(price: f64) -> f64 {
    let unit = 10_f64.powf((price * 0.01).log10().floor());
    let ratio = price * 0.01 / unit;
    unit * if ratio < 2.0 {
        1.0
    } else if ratio < 5.0 {
        2.0
    } else {
        5.0
    }
}

/// The standard normal distribution function, accurate to 1.5e-7 (Abramowitz and Stegun 7.1.26).
fn normal_cdf(z: f64) -> f64 {
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = 1.0 - poly * (-x * x).exp();
    0.5 * (1.0 + erf.copysign(z))
}

impl Datafeed for LiveFeed {
    fn options_volume(&self, query: OptionsVolumeQuery, sink: OptionsVolumeSink) {
        let mut sim = self.state();
        sink.push(sim.options_volume(&query));
        sim.options.push((query, sink));
    }

    fn option_expiries(&self, _: &str, reply: Reply<Vec<NaiveDate>>) {
        reply.send(Ok(option_expiries(self.state().now.date_naive())));
    }

    fn option_chain(&self, query: OptionChainQuery, sink: OptionChainSink) {
        // The synthetic chain is live only.
        if query.as_of.is_some() {
            sink.report_error(FeedError::NotSupported);
            return;
        }
        let mut sim = self.state();
        let _ = sink.push(sim.option_quotes(&query.symbol, &query.expiries));
        sim.chains.push((query, sink));
    }

    fn option_exposure(&self, query: OptionExposureQuery, sink: OptionExposureSink) {
        if query.as_of.is_some() || query.kind != OptionExposureKind::Gamma {
            sink.report_error(FeedError::NotSupported);
            return;
        }
        let mut sim = self.state();
        sim.push_exposure(&query, &sink);
        sim.exposures.push((query, sink));
    }

    fn metrics(&self, symbol: &str, reply: Reply<Vec<MetricSeries>>) {
        let metrics = if symbol == self.state().symbol {
            let mut series = MetricSeries::new(
                "open_interest",
                "Open interest",
                egui_charts::scales::StudyFormat::Volume,
            );
            series.unit = "contracts".into();
            vec![series]
        } else {
            Vec::new()
        };
        reply.send(Ok(metrics));
    }

    fn metric_history(&self, request: MetricRequest, reply: Reply<MetricPage>) {
        let sim = self.state();
        if request.symbol != sim.symbol || request.metric != "open_interest" {
            reply.send(Err(FeedError::NotSupported));
            return;
        }
        let mut points: Vec<_> = metric_points(&sim)
            .into_iter()
            .filter(|point| request.before.is_none_or(|before| point.time < before))
            .collect();
        let start = points.len().saturating_sub(request.count);
        reply.send(Ok(MetricPage::new(points.split_off(start), start == 0)));
    }

    fn subscribe_metric(&self, subscription: MetricSubscription) {
        let mut sim = self.state();
        if subscription.symbol != sim.symbol || subscription.metric != "open_interest" {
            return;
        }
        subscription.sink.set_server_time(sim.now);
        subscription.sink.push_metric(open_interest(sim.now));
        sim.metrics.push(subscription);
    }

    fn price_targets(&self, symbol: &str, reply: Reply<egui_charts::data::PriceTargets>) {
        if symbol != TARGETS_SYMBOL {
            reply.send(Err(FeedError::NotSupported));
            return;
        }
        let sim = self.state();
        let close = sim.price_ticks as f64 * sim.tick_size;
        let published = sim.now.date_naive();
        reply.send(Ok(egui_charts::data::PriceTargets::new(
            close * 1.20,
            close * 1.08,
            close * 0.85,
            24,
            published,
            published + TimeDelta::days(365),
        )));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        self.set_symbol(symbol);
        self.set_price_unit(false);
        reply.send(Ok(self.instrument()));
    }

    fn resolve_converted(&self, symbol: &str, conversion: &str, reply: Reply<Instrument>) {
        if !matches!(conversion, "adjusted" | "cents" | "cents-adjusted") {
            reply.send(Err(FeedError::NotSupported));
            return;
        }
        self.set_symbol(symbol);
        self.set_price_unit(conversion.starts_with("cents"));
        reply.send(Ok(self.instrument()));
    }

    fn price_targets_converted(
        &self,
        symbol: &str,
        conversion: &str,
        reply: Reply<egui_charts::data::PriceTargets>,
    ) {
        if !matches!(conversion, "adjusted" | "cents" | "cents-adjusted") {
            reply.send(Err(FeedError::NotSupported));
            return;
        }
        // The simulation already prices in the unit `resolve_converted` chose.
        self.price_targets(symbol, reply);
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let mut sim = self.state();
        if let Some(feed) = sim
            .streams
            .iter()
            .find(|feed| feed.state().symbol == request.symbol)
        {
            feed.history(request, reply);
        } else if request.symbol != sim.symbol {
            let now = sim.now;
            let feed = LiveFeed::new(&request.symbol, now);
            feed.set_futures(sim.back_adjust, sim.settlement_as_close);
            sim.streams.push(feed);
            sim.streams.last().unwrap().history(request, reply);
        } else if sim.subscription.is_none()
            || (request.before.is_none() && sim.initializing.is_none())
        {
            // Cached latest pages serve every chart while another subscription backfills executions.
            reply.send(Ok(sim.history_page(&request)));
        } else {
            // Other subscribed requests wait for complete tick bootstrap.
            sim.history_requests.push_back((request, reply));
        }
    }

    fn trades(&self, request: TradeRequest, reply: Reply<TradePage>) {
        let mut sim = self.state();
        if let Some(feed) = sim
            .streams
            .iter()
            .find(|feed| feed.state().symbol == request.symbol)
        {
            feed.trades(request, reply);
        } else if request.symbol != sim.symbol {
            reply.send(Err(FeedError::NotSupported));
        } else if sim.initializing.is_some() {
            // Generation may still archive minutes and move the stream's first execution.
            sim.trade_requests.push_back((request, reply));
        } else {
            reply.send(Ok(sim.trade_page(&request)));
        }
    }

    fn footprints(&self, request: FootprintRequest, reply: Reply<FootprintPage>) {
        let mut sim = self.state();
        if let Some(feed) = sim
            .streams
            .iter()
            .find(|feed| feed.state().symbol == request.symbol)
        {
            feed.footprints(request, reply);
        } else if request.symbol != sim.symbol
            || request.symbol != PREPARED_FOOTPRINT_SYMBOL
            || request.timeframe != Timeframe::Min1
        {
            reply.send(Err(FeedError::NotSupported));
        } else if sim.initializing.is_some() {
            // Generation may still archive minutes and move the stream's first execution.
            sim.footprint_requests.push_back((request, reply));
        } else {
            reply.send(sim.footprint_page(&request));
        }
    }

    fn depth_history(&self, request: DepthRequest, reply: Reply<DepthPage>) {
        let mut sim = self.state();
        if let Some(feed) = sim
            .streams
            .iter()
            .find(|feed| feed.state().symbol == request.symbol)
        {
            feed.depth_history(request, reply);
        } else if request.symbol != sim.symbol {
            reply.send(Err(FeedError::NotSupported));
        } else if sim.initializing.is_some() {
            // The book follows executions that are still being generated.
            sim.depth_requests.push_back((request, reply));
        } else {
            reply.send(sim.depth_page(&request));
        }
    }

    fn subscribe(&self, subscription: Subscription) {
        let (feed, back_adjust, settlement_as_close) = {
            let sim = self.state();
            let feed = sim
                .streams
                .iter()
                .find(|feed| feed.state().symbol == subscription.symbol)
                .map(|feed| {
                    let copy = feed.fork();
                    copy.state().history_requests =
                        std::mem::take(&mut feed.state().history_requests);
                    copy
                });
            (feed, sim.back_adjust, sim.settlement_as_close)
        };
        let feed = feed.unwrap_or_else(|| self.fork());
        feed.set_symbol(&subscription.symbol);
        let session = if !subscription.clock.has_session() {
            SessionType::Full24x7
        } else if subscription.extended_hours {
            SessionType::ETH
        } else {
            SessionType::RTH
        };
        feed.set_price_unit(
            subscription
                .conversion
                .as_deref()
                .is_some_and(|c| c.starts_with("cents")),
        );
        feed.set_view(
            session,
            matches!(
                subscription.conversion.as_deref(),
                Some("adjusted" | "cents-adjusted")
            ),
        );
        feed.set_futures(back_adjust, settlement_as_close);
        feed.set_paused(false);
        self.1
            .track(&feed.instrument())
            .expect("synthetic tick size");
        let mut sim = feed.state();
        subscription.sink.set_server_time(sim.now);
        sim.capture = super::replay::Capture::new();
        sim.capture.detectors = Some(self.1.clone());
        sim.bootstrap = Some(0);
        subscription.sink.set_status(FeedStatus::Connecting);
        sim.subscription = Some(subscription);
        drop(sim);
        let mut sim = self.state();
        sim.streams.retain(|other| {
            let other = other.state();
            other.subscription.is_some() || other.symbol != feed.state().symbol
        });
        sim.streams.push(feed);
    }

    fn unsubscribe(&self, id: SubscriptionId) {
        let mut sim = self.state();
        sim.metrics.retain(|sub| sub.id != id);
        let Some(index) = sim.streams.iter().position(|feed| {
            feed.state()
                .subscription
                .as_ref()
                .is_some_and(|sub| sub.id == id)
        }) else {
            return;
        };
        let feed = sim.streams.remove(index);
        let mut source = feed.state();
        if sim
            .streams
            .iter()
            .any(|other| other.state().symbol == source.symbol)
        {
            return;
        }
        source.subscription = None;
        source.bootstrap = None;
        source.market = None;
        source.orders = None;
        source.continuous = sim.continuous;
        source.adjusted = sim.adjusted;
        source.back_adjust = sim.back_adjust;
        source.settlement_as_close = sim.settlement_as_close;
        drop(source);
        sim.streams.push(feed);
    }

    fn request_depth_snapshot(&self, id: SubscriptionId) {
        for feed in &self.state().streams {
            let sim = feed.state();
            if let (Some(sub), Some(market)) = (&sim.subscription, &sim.market)
                && sub.id == id
            {
                push_snapshot(sub, market, sim.orders.as_ref(), sim.now);
            }
        }
    }

    /// The catalog symbols ranked on their synthetic quotes.
    fn hotlist(&self, query: HotlistQuery, reply: Reply<Vec<HotlistEntry>>) {
        reply.send(Ok(super::feeds::hotlist(&query, self)));
    }

    /// The catalog symbols screened on their synthetic quotes.
    fn screen(&self, query: ScreenerQuery, reply: Reply<Vec<ScreenerRow>>) {
        reply.send(super::feeds::screen(&query, self));
    }

    /// Synthetic releases, earnings, dividends and offerings.
    fn calendar(&self, query: CalendarQuery, reply: Reply<Vec<CalendarEvent>>) {
        reply.send(Ok(super::feeds::calendar(&query, Utc::now())));
    }

    /// Synthetic stories about the catalog symbols.
    fn news(&self, query: NewsQuery, reply: Reply<Vec<NewsStory>>) {
        reply.send(Ok(super::feeds::news(&query, self.now())));
    }

    /// Synthetic statistics, profile and category derived from the catalog entry of `symbol`.
    fn symbol_details(&self, symbol: &str, reply: Reply<SymbolDetails>) {
        let Some(spec) = DemoSymbol::catalog()
            .iter()
            .find(|spec| spec.symbol.eq_ignore_ascii_case(symbol))
        else {
            reply.send(Err(FeedError::SymbolNotFound(symbol.into())));
            return;
        };
        let decimals = if spec.start_price < 10.0 { 4 } else { 2 };
        let price = |factor: f64| format!("{:.*}", decimals, spec.start_price * factor);
        let kind = match spec.exchange {
            "Crypto" => "Cryptocurrency",
            "Index" => "Index",
            "Forex" => "Currency pair",
            "Futures" => "Futures",
            "Synthetic" => "Fund",
            _ => "Stock",
        };
        let pair = |label: &str, value: String| (label.to_owned(), value);
        reply.send(Ok(SymbolDetails::new(
            vec![pair(
                "52-week range",
                format!("{} - {}", price(0.82), price(1.17)),
            )],
            vec![pair(
                "Source",
                "Synthetic data generated by the demo".into(),
            )],
        )
        .with_url("https://github.com/userFRM/egui-charts/blob/main/examples/demo/sampledata.rs")
        .with_category(kind)));
    }
}

/// Registers the chain Options Volume Profile on Profiles. Each study it creates reads the live
/// chain and gamma exposure of the symbol `live` shows at that moment, over every listed expiry.
pub(super) fn register_options_profile(factory: &mut IndicatorFactory, live: &Arc<LiveFeed>) {
    let live = Arc::clone(live);
    factory.register_in(
        IndicatorFactory::PROFILES,
        "Options Volume Profile",
        move || {
            let (symbol, dates) = {
                let sim = live.state();
                (sim.symbol.clone(), option_expiries(sim.now.date_naive()))
            };
            let listed = dates[0]..=*dates.last().expect("listed expiry");
            // The frame loop pushes snapshots before the chart draws and repaints at least every
            // second, so the subscriptions need no wake of their own.
            let chain = OptionChain::new(
                &*live,
                OptionChainQuery::new(&symbol, listed.clone()),
                || {},
            )
            .expect("demo symbol and listed expiries");
            let exposure = OptionExposureHandle::new(
                &*live,
                OptionExposureQuery::new(&symbol, listed, OptionExposureKind::Gamma),
                || {},
            )
            .expect("demo symbol and listed expiries");
            Box::new(
                OptionsVolumeProfile::from_chain(chain, symbol, dates)
                    .and_then(|profile| profile.with_exposure(exposure))
                    .expect("gamma exposure over the listed expiries"),
            )
        },
    );
}

#[cfg(test)]
mod tests {
    use super::super::feeds::DemoQuotes;
    use super::*;
    use crate::sampledata::us_equity_hours;
    use egui_charts::ChartBuilder;
    use egui_charts::widget::SeriesId;
    use std::sync::Arc;

    fn ready_feed(symbol: &str, now: DateTime<Utc>) -> LiveFeed {
        let feed = LiveFeed::new(symbol, now);
        for _ in 0..10_000 {
            if !feed.loading() {
                return feed;
            }
            feed.advance(now);
        }
        panic!("synthetic history did not finish loading");
    }

    fn load_chart(feed: &LiveFeed, chart: &mut Chart, ctx: &egui::Context) {
        for _ in 0..4 {
            super::super::tests::finish_feed(feed);
            ctx.run_ui(egui::RawInput::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            if !feed.loading() {
                return;
            }
        }
        panic!("retained executions did not finish loading");
    }

    #[test]
    fn price_unit_changes_include_the_daily_archive() {
        let now = "2026-11-03T15:00:00Z".parse().unwrap();
        let feed = LiveFeed::generate("SAMPLE", now);
        let histories: Vec<_> = [Timeframe::Day1, Timeframe::Week1, Timeframe::Month1]
            .into_iter()
            .map(|timeframe| {
                let bars = feed.snapshot(timeframe, BarClock::new(timeframe), false);
                assert!(bars.len() > 300);
                (timeframe, bars)
            })
            .collect();
        for cents in [true, false] {
            feed.set_price_unit(cents);
            let factor = if cents { 100.0 } else { 1.0 };
            for (timeframe, raw) in &histories {
                let bars = feed.snapshot(*timeframe, BarClock::new(*timeframe), false);
                assert_eq!(raw.len(), bars.len());
                for (usd, converted) in raw.iter().zip(&bars) {
                    assert_eq!((usd.time, usd.volume), (converted.time, converted.volume));
                    for (usd, converted) in
                        [usd.open, usd.high, usd.low, usd.close].into_iter().zip([
                            converted.open,
                            converted.high,
                            converted.low,
                            converted.close,
                        ])
                    {
                        assert!((usd * factor - converted).abs() < 1e-7);
                    }
                }
            }
        }
    }

    /// Alert messages read the currencies the alert feed reports: a synthetic pair's own ticker
    /// as its base currency against the dollar, and the dollar alone for a stock.
    #[test]
    fn demo_alerts_read_the_pair_currencies() {
        use egui_charts::model::{Alert, AlertCondition};
        use egui_charts::services::{AlertEngine, AlertEvaluator, AlertEvent};
        // A weekday inside the regular session, so the stock trades.
        let now = "2026-11-03T15:00:00Z".parse().unwrap();
        let ctx = egui::Context::default();
        for (symbol, expected) in [("FOREXA", "FOREXA/USD"), ("STOCKA", "/USD")] {
            let feed = Arc::new(ready_feed(symbol, now));
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let mut alert = Alert::new(symbol, AlertCondition::Above(0.0));
            alert.timeframe = Some(Timeframe::Min1);
            alert.message = "{{syminfo.basecurrency}}/{{syminfo.currency}}".into();
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    if let AlertEvent::TriggeredForSymbol { message, .. } = event {
                        sink.lock().unwrap().push(message.clone());
                    }
                });
            let mut errors = Vec::new();
            for _ in 0..50 {
                if !delivered.lock().unwrap().is_empty() {
                    break;
                }
                feed.advance(now);
                errors.extend(evaluator.poll(&engine, &IndicatorFactory::new(), &[], &ctx, now));
            }
            assert_eq!(
                *delivered.lock().unwrap(),
                [expected],
                "{symbol}: {errors:?}"
            );
        }
    }

    #[test]
    fn cached_archive_is_visible_before_bootstrap_and_joins_retained_ticks() {
        use egui_charts::services::AlertFeed;

        let now = "2026-10-24T02:59:59Z".parse().unwrap();
        for (interval, initialized, count) in [
            ("1min", false, 20_000),
            ("45min", false, 20_000),
            ("1D", false, 20_000),
            ("1min", true, 20),
        ] {
            let timeframe = interval.parse().unwrap();
            let feed = Arc::new(if initialized {
                ready_feed("SAMPLE", now)
            } else {
                LiveFeed::new("SAMPLE", now)
            });
            feed.set_paused(true);
            let ctx = egui::Context::default();
            let mut chart = ChartBuilder::new()
                .with_feed(feed.clone())
                .with_symbol("SAMPLE")
                .with_timeframe(timeframe)
                .with_initial_bars(count)
                .build();
            ctx.run_ui(Default::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            let comparison = chart.add_comparison("SAMPLE", egui::Color32::BLUE);
            feed.refresh_comparison(&mut chart, comparison);
            assert!(!chart.bars(SeriesId::MAIN).is_empty(), "{interval}");
            if !initialized {
                assert_eq!(chart.bars(SeriesId::MAIN), chart.bars(comparison));
                assert!(
                    feed.loading(),
                    "showing the archive must not finish loading"
                );
            }

            let mut alerts = AlertFeed::new(
                feed.clone(),
                AlertFeed::history_request("SAMPLE", timeframe),
                None,
            );
            for _ in 0..3 {
                assert!(alerts.poll(&ctx, now).is_empty());
                if !initialized {
                    assert!(alerts.bars().is_empty(), "alerts must wait for bootstrap");
                }
            }

            load_chart(&feed, &mut chart, &ctx);
            feed.refresh_comparison(&mut chart, comparison);
            assert!(alerts.poll(&ctx, now).is_empty());
            let expected = feed.snapshot(timeframe, chart.bar_clock(), chart.extended_hours());
            let actual = chart.bars(SeriesId::MAIN);
            assert_eq!(&actual[actual.len() - expected.len()..], expected);
            assert_eq!(chart.bars(comparison), expected);
            // Alert history requests 1,000 bars; subscription bootstrap must not add older days.
            let alerts = alerts.bars();
            assert_eq!(
                &alerts[alerts.len().saturating_sub(1000)..],
                &expected[expected.len().saturating_sub(1000)..]
            );
            let sim = feed.state();
            assert!(sim.trades.front().unwrap().ts > sim.retain_from);
            let open = BarClock::new(Timeframe::Min1).bar_open(now);
            let trades: Vec<_> = sim
                .trades
                .iter()
                .filter(|trade| trade.ts >= open)
                .cloned()
                .collect();
            assert!(!trades.is_empty());
            assert_eq!(
                chart
                    .trades(SeriesId::MAIN)
                    .filter(|trade| trade.ts >= open)
                    .cloned()
                    .collect::<Vec<_>>(),
                trades
            );
            if timeframe == Timeframe::Min1 {
                let last = chart.bars(SeriesId::MAIN).last().unwrap();
                assert_eq!(last.open, trades.first().unwrap().price);
                assert_eq!(last.close, trades.last().unwrap().price);
                assert_eq!(
                    last.high,
                    trades
                        .iter()
                        .map(|trade| trade.price)
                        .fold(f64::NEG_INFINITY, f64::max)
                );
                assert_eq!(
                    last.low,
                    trades
                        .iter()
                        .map(|trade| trade.price)
                        .fold(f64::INFINITY, f64::min)
                );
                assert_eq!(
                    last.volume,
                    trades.iter().map(|trade| trade.size).sum::<f64>()
                );
            }
        }
    }

    #[test]
    fn replay_exit_restores_each_charts_live_edge_before_tick_backfill() {
        let start = "2026-11-03T15:00:58Z".parse().unwrap();
        let feed = Arc::new(ready_feed("SAMPLE", start));
        feed.set_paused(true);
        let ctx = egui::Context::default();
        let frame = |chart: &mut Chart, width| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui);
                },
            )
        };
        let mut charts = Vec::new();
        for timeframe in [
            Timeframe::Min1,
            Timeframe::Min5,
            Timeframe::Day1,
            Timeframe::Sec1,
        ] {
            let mut chart = ChartBuilder::new()
                .with_feed(feed.clone())
                .with_symbol("SAMPLE")
                .with_timeframe(timeframe)
                .with_initial_bars(2_000)
                .build();
            chart.set_liquidity_heatmap(true);
            load_chart(&feed, &mut chart, &ctx);
            charts.push(chart);
        }
        let now = start + TimeDelta::seconds(1);
        feed.set_paused(false);
        feed.advance(now);
        feed.set_paused(true);
        let held: Vec<_> = charts
            .iter_mut()
            .map(|chart| {
                // Older depth columns page in, a page a frame, while the view reaches past them:
                // let them settle, so that only leaving the replay could change them.
                let mut oldest = None;
                for _ in 0..1_000 {
                    frame(chart, 1440.0).drop_without_applying_deltas();
                    let depth = chart.depth_history(SeriesId::MAIN).unwrap();
                    let first = depth.columns().next().map(|column| column.time);
                    if first == oldest {
                        break;
                    }
                    oldest = first;
                }
                let last = chart.bars(SeriesId::MAIN).last().unwrap().clone();
                let trades: Vec<_> = chart.trades(SeriesId::MAIN).cloned().collect();
                let depth: Vec<_> = chart
                    .depth_history(SeriesId::MAIN)
                    .unwrap()
                    .columns()
                    .cloned()
                    .collect();
                assert!(
                    !depth.is_empty(),
                    "the last minute must have sampled liquidity"
                );
                (last, trades, depth)
            })
            .collect();
        let layout = egui_charts::widget::ChartLayout::default();
        layout.set_replay_time(
            &mut charts.iter_mut().collect::<Vec<_>>(),
            0,
            egui_charts::model::ReplayScope::AllCharts,
            Some(now - TimeDelta::minutes(30)),
        );
        assert!(charts.iter().all(|chart| chart.replay_time().is_some()));
        layout.set_replay_time(
            &mut charts.iter_mut().collect::<Vec<_>>(),
            0,
            egui_charts::model::ReplayScope::AllCharts,
            None,
        );
        // Resolve, load the latest pages and subscribe, without draining the backfill.
        for _ in 0..3 {
            for chart in &mut charts {
                frame(chart, 1440.0).drop_without_applying_deltas();
            }
        }
        feed.advance(now);
        for (chart, (last, trades, depth)) in charts.iter_mut().zip(&held) {
            for theme in [
                egui_charts::theme::Theme::light(),
                egui_charts::theme::Theme::dark(),
            ] {
                chart.set_theme(&ctx, &theme);
                for width in [360.0, 1440.0] {
                    let output = frame(chart, width);
                    assert_eq!(chart.bars(SeriesId::MAIN).last(), Some(last));
                    assert!(chart.order_book(SeriesId::MAIN).is_some());
                    assert!(
                        output.shapes.iter().any(|shape| {
                            matches!(&shape.shape, egui::Shape::Text(text)
                                if text.galley.text() == "BUY"
                                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                        }),
                        "the current quote must be visible on the first resumed frames"
                    );
                    output.drop_without_applying_deltas();
                }
            }
            assert_eq!(
                chart.trades(SeriesId::MAIN).cloned().collect::<Vec<_>>(),
                *trades
            );
            assert_eq!(
                chart
                    .depth_history(SeriesId::MAIN)
                    .unwrap()
                    .columns()
                    .cloned()
                    .collect::<Vec<_>>(),
                *depth
            );
        }
        for _ in 0..RETAINED_TRADES.div_ceil(LOAD_BATCH) + 4 {
            feed.advance(now);
            for (chart, (last, _, _)) in charts.iter_mut().zip(&held) {
                frame(chart, 1440.0).drop_without_applying_deltas();
                assert_eq!(chart.bars(SeriesId::MAIN).last(), Some(last));
            }
            if !feed.loading() {
                break;
            }
        }
        assert!(!feed.loading());
        feed.set_paused(false);
        feed.advance(now + TimeDelta::milliseconds(500));
        for chart in &mut charts {
            frame(chart, 1440.0).drop_without_applying_deltas();
            let expected = feed.snapshot(
                chart.timeframe().unwrap(),
                chart.bar_clock(),
                chart.extended_hours(),
            );
            assert_eq!(chart.bars(SeriesId::MAIN).last(), expected.last());
        }
    }

    #[test]
    fn recordings_follow_symbols_and_survive_replay_pause() {
        let now = "2026-10-23T14:59:59Z".parse().unwrap();
        let feed = Arc::new(ready_feed("SAMPLE", now));
        let detectors = feed.detectors();
        let mut settings = detectors.settings();
        settings.liquidity.enabled = true;
        settings.liquidity.rule.threshold = egui_charts::services::Threshold::Fixed(10.0);
        detectors.set_settings(settings);
        let ctx = egui::Context::default();
        let symbols = ["SAMPLE", ORDER_LEVEL_SYMBOL];
        let mut charts = Vec::new();
        for symbol in symbols {
            let mut chart = ChartBuilder::new()
                .with_feed(feed.clone())
                .with_symbol(symbol)
                .with_initial_bars(100)
                .build();
            load_chart(&feed, &mut chart, &ctx);
            charts.push(chart);
        }
        for stream in &feed.state().streams {
            let mut sim = stream.state();
            let symbol = sim.symbol.clone();
            let kind = egui_charts::services::DetectionKind::LargeLiquidity;
            let before = detectors.counts(&symbol, kind, now);
            assert!(before.total > 0);
            let event = book_snapshot(sim.market.as_ref().unwrap(), sim.orders.as_ref(), now);
            sim.capture.record(&symbol, now, event);
            assert_eq!(
                detectors.counts(&symbol, kind, now),
                before,
                "a recording checkpoint must not restart live liquidity detections"
            );
        }
        for second in 1..=420 {
            feed.advance(now + TimeDelta::seconds(second));
        }
        feed.set_paused(true);
        for (symbol, mut chart) in symbols.into_iter().zip(charts) {
            feed.set_symbol(symbol);
            let mut events = Vec::new();
            feed.read_recording(&mut events);
            assert!(matches!(
                events[0].event,
                egui_charts::data::MarketEvent::DepthSnapshot { .. }
                    | egui_charts::data::MarketEvent::OrderSnapshot { .. }
            ));
            assert!(events[0].time > now, "expired chunks must be removed");
            let trades: Vec<_> = events
                .iter()
                .filter_map(|event| match &event.event {
                    egui_charts::data::MarketEvent::Trade(trade) => Some(trade),
                    _ => None,
                })
                .collect();
            assert!(
                !trades.is_empty() && trades.iter().all(|t| t.bid.is_some() && t.ask.is_some()),
                "{symbol} records the quote each trade printed against"
            );
            assert!(events.last().unwrap().time - events[0].time <= TimeDelta::minutes(5));
            let mut encoded = egui_charts::data::RecordingWriter::new(Vec::new()).unwrap();
            for event in &events {
                encoded.write(event).unwrap();
            }
            assert!(encoded.get_ref().len() <= 8 * 1024 * 1024);
            assert!(events.windows(2).all(|pair| (pair[0].time, pair[0].sequence) < (pair[1].time, pair[1].sequence)));
            let driver = Arc::new(
                egui_charts::data::ReplayDriver::new(events.clone(), vec![feed.instrument()])
                    .unwrap(),
            );
            driver.seek(events[0].time);
            let mut replay = ChartBuilder::new()
                .with_feed(driver)
                .with_symbol(symbol)
                .build();
            for _ in 0..4 {
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    replay.show(ui);
                })
                .drop_without_applying_deltas();
            }
            let book = replay
                .order_book(SeriesId::MAIN)
                .expect("oldest retained point has a book");
            assert!(!book.bids.is_empty() && !book.asks.is_empty());
            let mut newest = None;
            for event in &events {
                assert_eq!(event.symbol, symbol);
                newest = Some(event.time);
            }
            assert!(
                newest.is_some_and(|time| time > now),
                "{symbol} must include recorded live updates"
            );
            chart.set_replay_time(Some(now));
            let mut retained = Vec::new();
            feed.read_recording(&mut retained);
            assert_eq!(
                retained, events,
                "{symbol} must retain its recording when replay unsubscribes"
            );
        }
    }

    /// Resolving and subscribing another symbol must leave the existing histories and streams
    /// on their own symbols and sessions, including reloads across an hour or the regular close.
    #[test]
    fn subscriptions_keep_their_symbols_after_a_third_symbol_resolves() {
        for (now, session) in [
            ("2026-10-23T14:59:59Z", SessionType::Full24x7),
            ("2026-10-23T19:59:59Z", SessionType::ETH),
        ] {
            let now = now.parse().unwrap();
            let feed = Arc::new(ready_feed("SAMPLE", now));
            feed.set_view(session, false);
            let ctx = egui::Context::default();
            let frame = |chart: &mut egui_charts::Chart| {
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    chart.show(ui);
                })
                .drop_without_applying_deltas();
            };
            let mut charts = Vec::new();
            let mut references = Vec::new();
            for (symbol, extended) in [
                ("SAMPLE", false),
                ("FOREXA", false),
                (ORDER_LEVEL_SYMBOL, false),
                ("SAMPLE", true),
            ] {
                let mut chart = ChartBuilder::new()
                    .with_feed(feed.clone())
                    .with_symbol(symbol)
                    .with_initial_bars(100)
                    .build();
                chart.set_extended_hours(extended);
                load_chart(&feed, &mut chart, &ctx);
                charts.push(chart);
                let reference = ready_feed(symbol, now);
                reference.set_view(session, false);
                references.push(reference);
            }
            for seconds in [2, 4, 6, 8, 10, 12] {
                if seconds == 12 {
                    charts.pop();
                    references.pop();
                } else if seconds >= 4 {
                    let chart = &mut charts[(seconds / 2 - 2) as usize];
                    chart.reload_feed();
                    load_chart(&feed, chart, &ctx);
                }
                let at = now + TimeDelta::seconds(seconds);
                feed.advance(at);
                for (chart, reference) in charts.iter_mut().zip(&references) {
                    reference.advance(at);
                    frame(chart);
                    let expected = reference.snapshot(
                        chart.timeframe().unwrap(),
                        chart.bar_clock(),
                        chart.extended_hours(),
                    );
                    let actual = chart.bars(SeriesId::MAIN);
                    assert!(!actual.is_empty(), "{}", chart.symbol());
                    assert_eq!(
                        actual,
                        &expected[expected.len() - actual.len()..],
                        "{} at {at}",
                        chart.symbol()
                    );
                    let state = chart.feed_state(SeriesId::MAIN).unwrap();
                    assert_eq!(state.rejected_depth, 0, "{}", chart.symbol());
                    assert_eq!(
                        chart.order_queue(SeriesId::MAIN).is_some(),
                        chart.symbol() == ORDER_LEVEL_SYMBOL
                    );
                }
            }
            drop(charts);
            for seconds in [14, 16, 18] {
                let at = now + TimeDelta::seconds(seconds);
                feed.advance(at);
                for reference in &references {
                    reference.advance(at);
                }
            }
            for reference in references {
                let mut chart = ChartBuilder::new()
                    .with_feed(feed.clone())
                    .with_symbol(reference.instrument().symbol)
                    .with_initial_bars(100)
                    .build();
                load_chart(&feed, &mut chart, &ctx);
                let expected = reference.snapshot(
                    chart.timeframe().unwrap(),
                    chart.bar_clock(),
                    chart.extended_hours(),
                );
                let actual = chart.bars(SeriesId::MAIN);
                assert!(!actual.is_empty(), "{} after reopening", chart.symbol());
                assert_eq!(
                    actual,
                    &expected[expected.len() - actual.len()..],
                    "{} after reopening",
                    chart.symbol()
                );
            }
        }
    }

    #[test]
    fn options_queries_resume_after_switching_back_to_the_underlying() {
        use egui_charts::studies::{Indicator, OptionsVolumeProfile};

        let now = "2026-10-23T19:07:05Z".parse().unwrap();
        let feed = ready_feed("SAMPLE", now);
        let expiry = now.date_naive() + TimeDelta::days(30);
        let study = OptionsVolumeProfile::new(
            &feed,
            OptionsVolumeQuery::new("SAMPLE", expiry..=expiry),
            1.0,
            || {},
        )
        .unwrap();
        assert!(!study.volume_profiles(0..10).is_empty());
        for (seconds, symbol, shown) in [(1, "STOCKA", false), (2, "SAMPLE", true)] {
            feed.set_symbol(symbol);
            feed.advance(now + TimeDelta::seconds(seconds));
            assert_eq!(study.volume_profiles(0..10).is_empty(), !shown, "{symbol}");
        }
    }

    /// Each symbol with trading hours exposes its session on its instrument and shows trades only
    /// inside regular or extended windows, excluding the futures daily pause and weekend closure.
    #[test]
    fn trades_show_only_inside_their_symbols_hours() {
        let now: DateTime<Utc> = "2026-10-23T22:00:00Z".parse().unwrap();
        let sample = ready_feed("SAMPLE", now);
        sample.set_view(SessionType::RTH, false);
        let futures = ready_feed("INDEXFZ2026", now);
        futures.set_view(SessionType::RTH, false);
        for (symbol, feed) in [("SAMPLE", &sample), ("INDEXFZ2026", &futures)] {
            assert!(feed.instrument().session.is_some(), "{symbol}");
        }
        // October 2026 is EDT (UTC-4).
        for (symbol, feed, time, rth, eth) in [
            ("SAMPLE", &sample, "2026-10-23T21:30:00Z", false, true),
            ("INDEXFZ2026", &futures, "2026-10-23T20:00:00Z", true, true),
            ("INDEXFZ2026", &futures, "2026-10-23T20:30:00Z", false, true),
            (
                "INDEXFZ2026",
                &futures,
                "2026-10-22T21:30:00Z",
                false,
                false,
            ),
            ("INDEXFZ2026", &futures, "2026-10-22T22:30:00Z", false, true),
            (
                "INDEXFZ2026",
                &futures,
                "2026-10-24T16:00:00Z",
                false,
                false,
            ),
            ("INDEXFZ2026", &futures, "2026-10-25T22:30:00Z", false, true),
        ] {
            let trade = Tick::new(time.parse().unwrap(), 100.0, 1.0, None);
            assert_eq!(
                feed.state().shown_trade(&trade, false).is_some(),
                rth,
                "{symbol} RTH at {time}"
            );
            assert_eq!(
                feed.state().shown_trade(&trade, true).is_some(),
                eth,
                "{symbol} ETH at {time}"
            );
        }
    }

    /// Adjustment changes older OHLC prices in the live history, while later bars, timestamps
    /// and volumes keep their raw values in either session.
    #[test]
    fn the_dividend_adjustment_shows_in_the_live_history() {
        for (now, stock_date, fund_date) in [
            (
                "2026-03-06T22:00:00Z",
                "2026-03-03T14:53:00Z",
                "2026-03-04T14:31:00Z",
            ),
            (
                "2026-03-09T14:00:00Z",
                "2026-03-04T14:53:00Z",
                "2026-03-05T14:31:00Z",
            ),
        ] {
            let now = now.parse().unwrap();
            for (symbol, factor, dividend) in
                [("STOCKB", 0.97, stock_date), ("SAMPLE", 0.98, fund_date)]
            {
                let dividend = dividend.parse::<DateTime<Utc>>().unwrap();
                let feed = ready_feed(symbol, now);
                for (session, extended) in [
                    (SessionType::RTH, false),
                    (SessionType::ETH, true),
                    (SessionType::Full24x7, false),
                ] {
                    let bars = |adjusted| {
                        feed.set_view(session, adjusted);
                        feed.snapshot(Timeframe::Min1, BarClock::new(Timeframe::Min1), extended)
                    };
                    let (raw, adjusted) = (bars(false), bars(true));
                    let split = raw.partition_point(|bar| bar.time < dividend);
                    assert_eq!(raw.len(), adjusted.len(), "{symbol} at {now}");
                    assert!(0 < split && split < raw.len(), "{symbol} at {now}: {split}");
                    assert_eq!(&raw[split..], &adjusted[split..]);
                    for (raw, adjusted) in raw[..split].iter().zip(&adjusted) {
                        assert_eq!((raw.time, raw.volume), (adjusted.time, adjusted.volume));
                        for (raw, adjusted) in [raw.open, raw.high, raw.low, raw.close]
                            .into_iter()
                            .zip([adjusted.open, adjusted.high, adjusted.low, adjusted.close])
                        {
                            assert!((raw * factor - adjusted).abs() < 1e-9);
                        }
                    }
                    assert_eq!(bars(false), raw);
                }
            }
        }
    }

    /// Closed nights and weekends keep the newest extended-session price and its own time.
    #[test]
    fn the_extended_quote_is_the_newest_trade_inside_an_extended_window() {
        for (now, end, session) in [
            (
                "2026-03-08T15:00:00Z",
                "2026-03-07T01:00:00Z",
                ExtendedSession::PostMarket,
            ),
            (
                "2026-03-09T12:00:00Z",
                "2026-03-09T12:00:00Z",
                ExtendedSession::PreMarket,
            ),
        ] {
            let end = end.parse::<DateTime<Utc>>().unwrap();
            for symbol in ["STOCKA", "SAMPLE"] {
                let feed = ready_feed(symbol, now.parse().unwrap());
                for view in [SessionType::RTH, SessionType::ETH, SessionType::Full24x7] {
                    for adjusted in [false, true] {
                        feed.set_view(view, adjusted);
                        let (time, _, _, extended) = feed.regular_quote().unwrap();
                        let extended = extended.unwrap();
                        assert!(us_equity_hours().is_open(time, false));
                        assert_eq!(extended.session, session, "{symbol} at {now}");
                        assert!(
                            (end - TimeDelta::minutes(1)..end).contains(&extended.time),
                            "{symbol} at {now}: {}",
                            extended.time
                        );
                        assert!(extended.time > time);
                        assert!(us_equity_hours().is_open(extended.time, true));
                        assert!(!us_equity_hours().is_open(extended.time, false));
                    }
                }
            }
        }
        for symbol in ["STOCKA", "SAMPLE", "TOKENA"] {
            let feed = ready_feed(symbol, "2026-10-26T15:00:00Z".parse().unwrap());
            if matches!(symbol, "STOCKA" | "SAMPLE") {
                assert!(feed.regular_quote().unwrap().3.is_none());
            } else {
                assert!(feed.regular_quote().is_none());
            }
        }
    }

    /// A bounded lookup must return the same price as walking the whole raw stream, including
    /// the history fallback when the retained trades are all outside the selected session.
    #[test]
    fn bounded_quote_lookups_keep_the_last_displayed_prices() {
        for now in ["2026-03-06T14:30:00Z", "2026-03-09T08:00:00Z"] {
            for symbol in ["STOCKA", "SAMPLE", "TOKENA"] {
                let feed = ready_feed(symbol, now.parse().unwrap());
                for session in [SessionType::RTH, SessionType::ETH, SessionType::Full24x7] {
                    for adjusted in [false, true] {
                        feed.set_view(session, adjusted);
                        let sim = feed.state();
                        let extended = session == SessionType::ETH;
                        if let Some((dividend, factor)) = sim.dividend {
                            for (time, price) in [
                                (
                                    dividend - TimeDelta::minutes(1),
                                    if adjusted { 100.0 * factor } else { 100.0 },
                                ),
                                (dividend, 100.0),
                            ] {
                                let trade =
                                    Tick::new(time, 100.0, 7.0, Some(OrderSide::Buy)).with_id(42);
                                let mut expected = trade.clone();
                                expected.price = price;
                                assert_eq!(sim.shown_trade(&trade, extended), Some(expected));
                            }
                        }
                        let latest = sim.trades.back().unwrap().ts + TimeDelta::nanoseconds(1);
                        for before in [
                            latest,
                            latest.date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc(),
                            latest + TimeDelta::days(7),
                        ] {
                            let expected = sim
                                .trades
                                .iter()
                                .rev()
                                .filter(|trade| trade.ts < before)
                                .find_map(|trade| sim.shown_trade(trade, extended))
                                .map(|trade| (trade.ts, trade.price))
                                .or_else(|| {
                                    sim.shown_history(&sim.history, extended)
                                        .iter()
                                        .rev()
                                        .find(|bar| bar.time < before)
                                        .map(|bar| (bar.time, bar.close))
                                });
                            assert_eq!(
                                sim.newest_shown(before, extended),
                                expected,
                                "{symbol} at {now}, {session:?}, adjusted {adjusted}, before {before}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Minute volume must reflect clustered arrivals and the daily activity profile.
    #[test]
    fn minute_volume_varies_across_a_full_generated_day() {
        let now = "2026-10-23T19:07:05Z".parse().unwrap();
        let feed = ready_feed("SAMPLE", now);
        let sim = feed.state();
        let end = sim.archived_end();
        let day = &sim.history[end - 1440..end];
        let mean = day.iter().map(|bar| bar.volume).sum::<f64>() / day.len() as f64;
        let variance = day
            .iter()
            .map(|bar| (bar.volume - mean).powi(2))
            .sum::<f64>()
            / day.len() as f64;
        let cv = variance.sqrt() / mean;
        assert!((0.4..1.2).contains(&cv), "minute volume CV: {cv}");
        let trades: Vec<_> = sim.trades.iter().cloned().collect();
        let minutes = aggregate_trades(&trades, Timeframe::Min1).unwrap();
        let counts: Vec<_> = minutes[1..minutes.len() - 1]
            .iter()
            .map(|bar| {
                trades.partition_point(|trade| trade.ts < bar.time + TimeDelta::minutes(1))
                    - trades.partition_point(|trade| trade.ts < bar.time)
            })
            .collect();
        let mean = counts.iter().sum::<usize>() as f64 / counts.len() as f64;
        let variance = counts
            .iter()
            .map(|count| (*count as f64 - mean).powi(2))
            .sum::<f64>()
            / counts.len() as f64;
        assert!(
            variance.sqrt() / mean > 0.3,
            "arrivals must vary, not only trade sizes"
        );
    }

    #[test]
    fn a_subscription_before_the_session_gets_depth_when_trading_starts() {
        let now = "2026-10-23T13:29:59Z".parse().unwrap();
        let feed = Arc::new(ready_feed("SAMPLE", now));
        feed.set_view(SessionType::RTH, false);
        let mut chart = ChartBuilder::new()
            .with_feed(feed.clone())
            .with_symbol("SAMPLE")
            .with_initial_bars(100)
            .build();
        chart.set_extended_hours(false);
        let ctx = egui::Context::default();
        let frame = |chart: &mut egui_charts::Chart| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
        };
        load_chart(&feed, &mut chart, &ctx);
        assert!(chart.order_book(SeriesId::MAIN).is_none());
        feed.advance(now + TimeDelta::seconds(3));
        frame(&mut chart);
        let book = chart
            .order_book(SeriesId::MAIN)
            .expect("the opening trade starts depth");
        assert!(book.best_bid().is_some() && book.best_ask().is_some());
    }

    #[test]
    fn opening_state_gates_synthetic_stop_runs() {
        let now = "2026-10-23T14:00:00Z".parse().unwrap();
        for enabled in [false, true] {
            let feed = LiveFeed::new(ORDER_LEVEL_SYMBOL, now);
            let detectors = feed.detectors();
            let mut settings = detectors.settings();
            settings.stop_runs.enabled = enabled;
            detectors.set_settings(settings);
            let mut sim = feed.state();
            sim.capture.detectors = Some(detectors);
            sim.id = 1_000;
            sim.next_trade = now;
            let mut rapid = true;
            for _ in 0..6 {
                let time = sim.next_trade;
                sim.trade();
                rapid &= sim.next_trade - time == TimeDelta::milliseconds(10);
            }
            assert_eq!(rapid, enabled);
        }
    }

    /// Guards the two kinds of demo feed: the futures contract keeps the chart's book of
    /// individual orders without one rejected event, with orders in both demo size tiers and of
    /// both recent and older placement, and the other instruments keep aggregate depth.
    #[test]
    fn the_futures_contract_streams_individual_orders_and_the_others_aggregate_depth() {
        use egui_charts::data::OrderFilter;

        let start: DateTime<Utc> = "2026-10-23T14:00:00Z".parse().unwrap();
        for (symbol, order_level) in [(ORDER_LEVEL_SYMBOL, true), ("TOKENA", false)] {
            let feed = Arc::new(LiveFeed::new(symbol, start));
            let detectors = feed.detectors();
            let mut settings = detectors.settings();
            settings.big_trades.enabled = true;
            settings.stop_runs.enabled = true;
            settings.liquidity.enabled = true;
            settings.big_trades.rule.threshold = egui_charts::services::Threshold::Fixed(10.0);
            settings.liquidity.rule.threshold = egui_charts::services::Threshold::Fixed(10.0);
            settings.liquidity.alert = true;
            detectors.set_settings(settings);
            let mut chart = ChartBuilder::new()
                .with_feed(feed.clone())
                .with_symbol(symbol)
                .with_initial_bars(100)
                .build();
            let ctx = egui::Context::default();
            // Subscribe before generating history so it includes the enabled stop-run bursts.
            ctx.run_ui(egui::RawInput::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            load_chart(&feed, &mut chart, &ctx);
            for step in 0..=240 {
                feed.advance(start + TimeDelta::milliseconds(500 * step));
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    chart.show(ui);
                })
                .drop_without_applying_deltas();
            }
            let state = chart.feed_state(SeriesId::MAIN).unwrap();
            for kind in [
                egui_charts::services::DetectionKind::BigTrade,
                egui_charts::services::DetectionKind::StopRun,
                egui_charts::services::DetectionKind::LargeLiquidity,
            ] {
                if kind == egui_charts::services::DetectionKind::StopRun && !order_level {
                    continue;
                }
                assert!(
                    detectors.counts(symbol, kind, feed.now()).total > 0,
                    "{symbol} {kind:?}"
                );
            }
            assert!(
                !detectors.take_alerts().is_empty(),
                "live depth reaches the detector service"
            );
            assert_eq!(state.rejected_depth, 0, "{symbol}");
            let queue = chart.order_queue(SeriesId::MAIN);
            assert_eq!(queue.is_some(), order_level, "{symbol}");
            let Some(queue) = queue else { continue };
            let sizes = Vec::from_iter(
                (queue.largest_orders(&OrderFilter::default()).into_iter()).map(|o| o.size),
            );
            let tiers = super::super::ORDER_TIERS;
            assert!(sizes.iter().any(|&s| s >= tiers.large), "large: {sizes:?}");
            assert!(
                sizes
                    .iter()
                    .any(|&s| (tiers.notable..tiers.large).contains(&s)),
                "notable: {sizes:?}"
            );
            let mut recent = OrderFilter::default();
            recent.max_age = Some(TimeDelta::seconds(10));
            let mut older = OrderFilter::default();
            older.min_age = Some(TimeDelta::seconds(60));
            for filter in [recent, older] {
                let book = queue.filtered("", &filter).unwrap();
                assert!(!book.bids.is_empty() && !book.asks.is_empty(), "{filter:?}");
            }
        }
    }

    /// Archiving executions must preserve their price path, volume and the bucket crossing
    /// the archive boundary, including when a calendar or session choice rebuilds the stream.
    #[test]
    fn history_joins_retained_executions_without_changing_ohlcv() {
        let now = "2026-10-23T19:07:05Z".parse().unwrap();
        let feed = Arc::new(ready_feed("SAMPLE", now));
        feed.set_paused(true);
        {
            let sim = feed.state();
            let end = sim.archived_end();
            let last = &sim.history[end - 1];
            assert!((last.close - sim.trades.front().unwrap().price).abs() <= 0.051);
            let minutes =
                aggregate_trades(&Vec::from_iter(sim.trades.iter().cloned()), Timeframe::Min1)
                    .unwrap();
            for bars in [&sim.history[end - 60..end], &minutes[..60]] {
                let volume = bars.iter().map(|bar| bar.volume).sum::<f64>() / 60.0;
                let range = bars.iter().map(|bar| bar.high - bar.low).sum::<f64>() / 60.0;
                assert!(
                    (4000.0..14000.0).contains(&volume),
                    "volume per minute: {volume}"
                );
                assert!(
                    (0.7..1.5).contains(&range),
                    "price range per minute: {range}"
                );
            }
        }
        {
            let sim = feed.state();
            let first = &sim.history[0];
            assert_eq!(
                [first.open, first.high, first.low, first.close, first.volume],
                [735.0, 735.29, 734.38, 734.66, 2839.0]
            );
        }
        let ctx = egui::Context::default();
        let mut chart = ChartBuilder::new()
            .with_feed(feed.clone())
            .with_symbol("SAMPLE")
            .with_initial_bars(20_000)
            .build();
        let frame = |chart: &mut egui_charts::Chart| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
        };
        let mut options = chart.chart_options().clone();
        options.time_scale.timezone = egui_charts::config::TimezoneMode::nyse();
        chart = chart.with_chart_options(options);
        for interval in [
            "1min", "45min", "4h", "1D", "1W", "1M", "1s", "5s", "10s", "15s", "30s", "45s", "90s",
            "1t", "10t", "100t", "1000t",
        ] {
            let timeframe = interval.parse().unwrap();
            chart.set_timeframe(timeframe);
            load_chart(&feed, &mut chart, &ctx);
            let expected = feed.snapshot(timeframe, chart.bar_clock(), chart.extended_hours());
            assert_eq!(
                chart.bars(SeriesId::MAIN).len(),
                expected.len(),
                "{interval}"
            );
            for (actual, expected) in chart.bars(SeriesId::MAIN).iter().zip(&expected) {
                assert_eq!(actual, expected, "{interval}");
            }
            if interval == "45min" {
                let join = expected
                    .iter()
                    .find(|bar| {
                        bar.time == "2026-10-23T16:45:00Z".parse::<DateTime<Utc>>().unwrap()
                    })
                    .unwrap();
                // Independently folded across the archived and retained executions.
                for (actual, expected) in [join.open, join.high, join.low, join.close, join.volume]
                    .into_iter()
                    .zip([784.98, 787.37, 783.51, 785.34, 387_265.0])
                {
                    assert!((actual - expected).abs() < 1e-9);
                }
            }
        }
        // The chart's session flag, not a separate demo selection, drives both sources.
        feed.set_view(SessionType::RTH, false);
        for extended in [true, false] {
            chart.set_extended_hours(extended);
            chart.set_timeframe(Timeframe::Min1);
            load_chart(&feed, &mut chart, &ctx);
            let expected = feed.snapshot(Timeframe::Min1, chart.bar_clock(), extended);
            assert_eq!(chart.bars(SeriesId::MAIN), expected);
            let last = expected.last().unwrap();
            let previous = expected
                .iter()
                .rev()
                .find(|bar| bar.time.date_naive() < last.time.date_naive())
                .unwrap();
            assert_eq!(feed.day_change(), Some((last.close, previous.close)));
            let hours = us_equity_hours();
            assert!(expected.iter().all(|bar| hours.is_open(bar.time, extended)));
        }
        let bars = chart.bars(SeriesId::MAIN).to_vec();
        feed.advance(now + TimeDelta::seconds(2));
        frame(&mut chart);
        assert_eq!(
            chart.bars(SeriesId::MAIN),
            bars,
            "pause must freeze executions"
        );
        feed.set_paused(false);
        feed.advance(now + TimeDelta::seconds(2));
        frame(&mut chart);
        assert_ne!(
            chart.bars(SeriesId::MAIN),
            bars,
            "resume must deliver executions"
        );
        let filled = {
            let mut sim = feed.state();
            while sim.trades.len() < RETAINED_TRADES {
                sim.trade();
            }
            sim.next_trade
        };
        let midnight = (filled + TimeDelta::days(1))
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        for time in [
            filled,
            midnight - TimeDelta::milliseconds(1),
            midnight + TimeDelta::seconds(2),
        ] {
            {
                let mut sim = feed.state();
                sim.now = time;
                sim.next_trade = time;
                sim.trade();
            }
            let expected = {
                let sim = feed.state();
                let mut days = BTreeMap::new();
                for (time, size) in sim.history[..sim.archived_end()]
                    .iter()
                    .map(|bar| (bar.time, bar.volume))
                    .chain(sim.trades.iter().map(|trade| (trade.ts, trade.size)))
                {
                    *days.entry(time.date_naive()).or_insert(0.0) += size;
                }
                let today = days.remove(&time.date_naive()).unwrap_or(0.0);
                let previous: Vec<f64> = days.into_values().skip(1).collect();
                (
                    today,
                    previous.iter().sum::<f64>() / previous.len().max(1) as f64,
                )
            };
            assert_eq!(feed.daily_volume(), expected);
            assert_eq!(feed.quote(time).unwrap().volume, Some(expected.0));
        }
        let whole = ready_feed("TOKENA", "2026-10-24T02:00:00Z".parse().unwrap());
        {
            let sim = whole.state();
            assert_eq!(sim.archived_end(), 7 * 24 * 60);
            assert_eq!(sim.history[0].time.time(), chrono::NaiveTime::MIN);
        }
        assert_eq!(whole.daily_volume().1, 78_510_388.0 / 7.0);
    }

    /// Scrolled back past the stream, a footprint chart and the liquidity heatmap find executions
    /// and depth on older bars: every whole minute's executions rebuild the bar `history` gives it,
    /// so none repeats or is missing where the stream starts, and the depth columns run on into
    /// the live ones.
    #[test]
    fn footprint_and_heatmap_scroll_back_into_executions_and_depth_before_the_stream() {
        let start: DateTime<Utc> = "2026-10-23T19:07:05Z".parse().unwrap();
        // A 24-hour instrument, the order-level contract and the session instrument.
        for symbol in ["TOKENA", ORDER_LEVEL_SYMBOL, "SAMPLE"] {
            let feed = Arc::new(ready_feed(symbol, start));
            if symbol == "SAMPLE" {
                feed.set_view(SessionType::RTH, false);
            }
            let (stream_start, tick_size) = {
                let sim = feed.state();
                (sim.trades.front().unwrap().ts, sim.tick_size)
            };
            let ctx = egui::Context::default();
            let frame = |chart: &mut Chart| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    chart.show(ui);
                })
                .drop_without_applying_deltas();
            };
            let mut chart = ChartBuilder::new()
                .with_feed(feed.clone())
                .with_symbol(symbol)
                .build();
            chart.set_timeframe(Timeframe::Min1);
            chart.set_chart_type(egui_charts::model::ChartType::VolumeFootprint);
            chart.set_depth_history(Some(super::super::depth_history(symbol)));
            chart.set_liquidity_heatmap(true);
            for _ in 0..4 {
                super::super::tests::finish_feed(&feed);
                frame(&mut chart);
            }
            for step in 1..=50 {
                feed.advance(start + TimeDelta::milliseconds(100 * step));
                frame(&mut chart);
            }
            feed.set_paused(true);
            let target = stream_start - TimeDelta::minutes(15);
            chart.scroll_to_time(target);
            for _ in 0..300 {
                super::super::tests::finish_feed(&feed);
                frame(&mut chart);
                let depth = chart.depth_history(SeriesId::MAIN).unwrap();
                if depth.columns().next().is_some_and(|c| c.time <= target)
                    && chart
                        .trades(SeriesId::MAIN)
                        .next()
                        .is_some_and(|t| t.ts < target)
                {
                    break;
                }
            }
            let trades: Vec<_> = chart.trades(SeriesId::MAIN).cloned().collect();
            let depth: Vec<_> = (chart.depth_history(SeriesId::MAIN).unwrap().columns())
                .cloned()
                .collect();
            assert!(
                trades[0].ts < target,
                "{symbol}: executions from {}",
                trades[0].ts
            );
            assert!(
                depth[0].time <= target,
                "{symbol}: depth from {}",
                depth[0].time
            );
            let ids: std::collections::BTreeSet<_> = trades.iter().map(|t| t.id.unwrap()).collect();
            assert_eq!(ids.len(), trades.len(), "{symbol}: repeated executions");
            // A missing execution lowers the volume of its minute, a repeated one raises it.
            let now = feed.now();
            let mut checked = 0;
            for bar in chart.bars(SeriesId::MAIN) {
                let end = bar.time + TimeDelta::minutes(1);
                if bar.time <= trades[0].ts || end > now {
                    continue;
                }
                let minute = &trades[trades.partition_point(|t| t.ts < bar.time)
                    ..trades.partition_point(|t| t.ts < end)];
                assert!(
                    !minute.is_empty(),
                    "{symbol}: no executions at {}",
                    bar.time
                );
                let prices = minute.iter().map(|t| t.price);
                assert_eq!(
                    [
                        minute[0].price,
                        prices.clone().fold(f64::NEG_INFINITY, f64::max),
                        prices.fold(f64::INFINITY, f64::min),
                        minute[minute.len() - 1].price,
                        minute.iter().map(|t| t.size).sum::<f64>(),
                    ],
                    [bar.open, bar.high, bar.low, bar.close, bar.volume],
                    "{symbol} {}",
                    bar.time
                );
                checked += 1;
            }
            assert!(checked >= 60, "{symbol}: {checked} minutes checked");
            // The session instrument's book has no columns while its market is closed.
            let hours = us_equity_hours();
            for pair in depth.windows(2) {
                let end = pair[0].time + pair[0].span;
                assert!(
                    end == pair[1].time
                        || (end < pair[1].time && symbol == "SAMPLE" && !hours.is_open(end, false)),
                    "{symbol}: columns from {} to {}",
                    pair[0].time,
                    pair[1].time
                );
            }
            // The page's newest column is quoted one tick around the last execution before the
            // stream's book; the orders behind it are not known.
            let join = (depth.iter())
                .find(|c| c.time == start - TimeDelta::seconds(1))
                .unwrap();
            let last = trades.iter().rev().find(|t| t.ts < start).unwrap();
            let ticks = (last.price / tick_size).round() as i64;
            assert_eq!(
                (join.bids[0].0, join.asks[0].0),
                (ticks - 1, ticks + 1),
                "{symbol}"
            );
            assert!(join.largest_bid_orders.is_empty() && join.largest_ask_orders.is_empty());
        }
    }

    /// The controller publishes the subscribed quotes once per frame, and the first push after a
    /// drain wakes the UI. A push that repeats the last quote therefore kept the demo repainting
    /// every frame forever, even paused with nothing on screen changing: #852. An unchanged
    /// market must now leave the UI idle.
    #[test]
    fn an_unchanged_market_lets_the_demo_go_idle() {
        use egui_charts::model::Watchlist;
        use egui_charts::ui::widget_bar::WatchlistPanel;
        use std::time::Duration;
        let ctx = egui::Context::default();
        let now = "2026-10-23T19:07:05Z".parse().unwrap();
        let live = Arc::new(ready_feed("STOCKA", now));
        live.set_paused(true);
        for symbol in ["STOCKB", "TOKENA"] {
            live.market_quote(symbol, now);
        }
        super::super::tests::finish_feed(&live);
        let quotes = Arc::new(DemoQuotes::new(live));
        let mut panel =
            WatchlistPanel::new(vec![Watchlist::from_text("Watchlist", "STOCKB,TOKENA")]);
        panel.set_service(quotes.clone());
        let mut time = 0.0;
        let mut delays = Vec::new();
        for _ in 0..8 {
            time += 1.0 / 60.0;
            quotes.publish(now);
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    panel.poll(ui.ctx());
                    panel.show(ui);
                },
            );
            delays.push(out.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
            out.drop_without_applying_deltas();
        }
        // The first frame subscribes, which pushes the current quotes; egui then paints one more
        // frame to let things settle, and the subscription stamps its quotes from the feed's
        // clock, which differs from the fixed one of this test by one more push.
        assert_eq!(
            delays[0],
            Duration::ZERO,
            "the first frame subscribes and pushes"
        );
        for delay in &delays[2..] {
            assert_eq!(
                *delay,
                Duration::MAX,
                "publishing an unchanged quote only woke the UI"
            );
        }
    }

    /// The deduplication must not swallow a real move: once a subscribed symbol's rounded price
    /// differs from the one pushed before, the push reaches the panel and wakes the UI.
    #[test]
    fn a_changed_quote_still_wakes_the_ui() {
        use egui_charts::model::Watchlist;
        use egui_charts::ui::widget_bar::WatchlistPanel;
        use std::time::Duration;
        let ctx = egui::Context::default();
        let now = "2026-10-23T22:07:05Z".parse().unwrap();
        let live = Arc::new(ready_feed("STOCKA", now));
        live.set_paused(true);
        for symbol in ["STOCKB", "TOKENA"] {
            live.market_quote(symbol, now);
        }
        super::super::tests::finish_feed(&live);
        let quotes = Arc::new(DemoQuotes::new(live.clone()));
        let mut panel =
            WatchlistPanel::new(vec![Watchlist::from_text("Watchlist", "STOCKB,TOKENA")]);
        panel.set_service(quotes.clone());
        let mut time = 0.0;
        let mut frame = |panel: &mut WatchlistPanel, at: DateTime<Utc>| {
            time += 1.0 / 60.0;
            quotes.publish(at);
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    panel.poll(ui.ctx());
                    panel.show(ui);
                },
            );
            let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            out.drop_without_applying_deltas();
            delay
        };
        // The first two frames subscribe and settle, the third is idle.
        assert_eq!(frame(&mut panel, now), Duration::ZERO);
        frame(&mut panel, now);
        assert_eq!(
            frame(&mut panel, now),
            Duration::MAX,
            "an unchanged market must settle idle before the move"
        );
        let (moved, symbol) = (1..=120)
            .map(|seconds| now + chrono::Duration::seconds(seconds))
            .find_map(|at| {
                ["STOCKB", "TOKENA"].iter().find_map(|symbol| {
                    (live.market_quote(symbol, now).map(|q| q.last)
                        != live.market_quote(symbol, at).map(|q| q.last))
                    .then_some((at, *symbol))
                })
            })
            .expect("the synthetic market moves within two minutes");
        assert!(
            frame(&mut panel, moved) < Duration::MAX,
            "a changed price must wake the UI"
        );
        assert_eq!(
            panel.quote(symbol).map(|quote| quote.last),
            live.market_quote(symbol, moved).map(|quote| quote.last),
            "the panel shows the price that woke it"
        );

        // After hours the regular price is fixed, but details must receive the new trade and volume.
        live.set_symbol("SAMPLE");
        panel.set_selected("SAMPLE");
        frame(&mut panel, now);
        frame(&mut panel, now);
        assert_eq!(frame(&mut panel, now), Duration::MAX);
        let before = panel.quote("SAMPLE").unwrap().clone();
        live.set_paused(false);
        let after = now + TimeDelta::seconds(2);
        live.advance(after);
        live.set_paused(true);
        let expected = live.quote(after).unwrap();
        assert_eq!(
            (before.last, before.prev_close),
            (expected.last, expected.prev_close)
        );
        assert_ne!(before.extended, expected.extended);
        assert_ne!(before.volume, expected.volume);
        assert!(frame(&mut panel, after) < Duration::MAX);
        assert_eq!(panel.quote("SAMPLE"), Some(&expected));
        frame(&mut panel, after);
        assert_eq!(frame(&mut panel, after), Duration::MAX);

        // A trade timestamp within the displayed minute changes nothing; crossing it must refresh.
        live.state().trades.back_mut().unwrap().ts += TimeDelta::milliseconds(1);
        assert_eq!(frame(&mut panel, after), Duration::MAX);
        live.state().trades.back_mut().unwrap().ts += TimeDelta::minutes(1);
        assert!(frame(&mut panel, after) < Duration::MAX);
        assert_eq!(panel.quote("SAMPLE"), live.quote(after).as_ref());

        // A book update alone must reach the quote used by the order ticket.
        for price in [76_500, 76_501] {
            live.state().market = Some(Market::new("SAMPLE", 0.01, price, 42));
            assert!(frame(&mut panel, after) < Duration::MAX);
            assert_eq!(panel.quote("SAMPLE"), live.quote(after).as_ref());
            frame(&mut panel, after);
            assert_eq!(frame(&mut panel, after), Duration::MAX);
        }

        // Symbols without trading hours stamp every frame, though details only displays hours and
        // minutes.
        live.set_symbol("INDEXA");
        panel = WatchlistPanel::new(vec![Watchlist::new("Watchlist")]);
        panel.set_service(quotes.clone());
        panel.set_selected("INDEXA");
        frame(&mut panel, after);
        frame(&mut panel, after);
        assert_eq!(frame(&mut panel, after), Duration::MAX);
        assert_eq!(
            frame(&mut panel, after + TimeDelta::milliseconds(1)),
            Duration::MAX
        );
        let next_minute = after + TimeDelta::minutes(1);
        assert!(frame(&mut panel, next_minute) < Duration::MAX);
        assert_eq!(panel.quote("INDEXA"), live.quote(next_minute).as_ref());
    }

    /// Trade-by-trade updates of a live capture step through every execution as the replay
    /// driver counts it, order fills, executions that share the capture's last timestamp and a
    /// repeated trade id included, and a step back restores the execution before it.
    #[test]
    fn live_capture_executions_are_trade_replay_positions() {
        use super::super::tests::settle;
        use egui_charts::data::{MarketEvent, OrderEvent, RestingOrder};
        use egui_charts::ui::floating_replay_control::ReplayControlAction;

        let ctx = egui::Context::default();
        let start: DateTime<Utc> = "2026-11-12T15:00:00Z".parse().unwrap();
        // Executions in a minute of their own after the captured stream, behind an order snapshot.
        let minute = start + TimeDelta::minutes(2);
        let s = |n: i64| minute + TimeDelta::seconds(n);
        let tick = |time, price, size| Tick::new(time, price, size, Some(OrderSide::Buy));
        let execute = OrderEvent::Execute {
            id: 1,
            size: 2.0,
            trade: Some(tick(s(2), 102.0, 2.0)),
        };
        let ns = TimeDelta::nanoseconds(1);
        let trade = |time, price, size| (time, MarketEvent::Trade(tick(time, price, size)));
        let traded = |id, price, size| {
            (
                minute,
                MarketEvent::Trade(tick(minute, price, size).with_id(id)),
            )
        };
        for (name, events, expected) in [
            (
                "equal time",
                vec![
                    trade(minute, 101.0, 1.0),
                    trade(minute, 102.0, 2.0),
                    trade(minute, 103.0, 4.0),
                ],
                vec![
                    (minute + ns * 3, 7.0, 103.0, true),
                    (minute + ns * 2, 3.0, 102.0, false),
                    (minute + ns, 1.0, 101.0, false),
                ],
            ),
            (
                "repeated id",
                vec![
                    traded(1 << 40, 101.0, 1.0),
                    traded(1 << 40, 101.0, 1.0),
                    traded((1 << 40) + 1, 103.0, 2.0),
                ],
                vec![
                    (minute + ns * 2, 3.0, 103.0, true),
                    (minute + ns, 1.0, 101.0, false),
                ],
            ),
            (
                "order fill",
                vec![
                    trade(s(1), 101.0, 1.0),
                    (
                        s(2),
                        MarketEvent::Order {
                            sequence: 1,
                            event: execute,
                        },
                    ),
                    trade(s(3), 103.0, 4.0),
                ],
                vec![
                    (s(3) + ns, 7.0, 103.0, true),
                    (s(2) + ns, 3.0, 102.0, false),
                    (s(1) + ns, 1.0, 101.0, false),
                ],
            ),
        ] {
            let mut app = super::super::DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            settle(&mut app, &ctx);
            app.switch_timeframe(Timeframe::Min1);
            app.advance_sample_to(start + TimeDelta::seconds(90));
            settle(&mut app, &ctx);
            let snapshot = (
                minute,
                MarketEvent::OrderSnapshot {
                    sequence: 0,
                    orders: vec![RestingOrder::new(1, OrderSide::Sell, 102.0, 2.0)],
                },
            );
            {
                // The capture `read_recording` reads.
                let mut sim = app.live.state();
                let symbol = sim.symbol.clone();
                let (cents, adjusted) = (sim.cents, sim.adjusted);
                let stream = sim.streams.iter().position(|feed| {
                    let feed = feed.state();
                    feed.symbol == symbol && feed.cents == cents && feed.adjusted == adjusted
                });
                for (time, event) in std::iter::once(snapshot).chain(events) {
                    match stream {
                        Some(at) => sim.streams[at].state().capture.push(&symbol, time, event),
                        None => sim.capture.push(&symbol, time, event),
                    }
                }
            }
            app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
            app.set_replay_interval(Timeframe::Ticks(std::num::NonZeroU64::MIN));
            settle(&mut app, &ctx);
            let position = |app: &super::super::DemoApp| {
                let bar = app.chart.bars(SeriesId::MAIN).last().unwrap();
                (
                    app.chart.replay_time().unwrap(),
                    bar.volume,
                    bar.close,
                    app.chart.replay_driver().unwrap().is_finished(),
                )
            };
            app.handle_replay_control(ReplayControlAction::GoToEnd);
            settle(&mut app, &ctx);
            let mut positions = vec![position(&app)];
            for _ in 1..expected.len() {
                app.handle_replay_control(ReplayControlAction::PreviousBar);
                settle(&mut app, &ctx);
                positions.push(position(&app));
            }
            assert_eq!(positions, expected, "{name}");
        }
    }

    /// The demo's futures contracts open with one Electronic trading hours row, paint the
    /// electronic band on intraday charts and drop it when unchecked, while stocks keep their
    /// phase rows.
    #[test]
    fn futures_contracts_offer_one_electronic_background() {
        use super::super::DemoApp;
        use super::super::tests::{settle, ui_click, ui_frame};
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        let size = egui::vec2(1440.0, 900.0);
        let scroll_to = |app: &mut DemoApp, label: &str| -> Option<egui::Pos2> {
            let wheel = |dy: f32| {
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    source: egui::MouseWheelSource::Wheel,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0.0, dy),
                    modifiers: Default::default(),
                }]
            };
            let show = |app: &mut DemoApp, events| {
                ui_frame(&ctx, size, events, |ui| app.show_dialogs(ui.ctx()))
            };
            show(
                app,
                vec![egui::Event::PointerMoved(egui::pos2(900.0, 450.0))],
            );
            show(app, wheel(5000.0));
            for _ in 0..20 {
                for _ in 0..10 {
                    show(app, vec![]);
                }
                if let Some((_, rect)) = show(app, vec![])
                    .into_iter()
                    .find(|(text, _)| text == label)
                {
                    return Some(rect.center());
                }
                show(app, wheel(-150.0));
            }
            None
        };
        let electronic_rects = |app: &mut DemoApp| -> usize {
            settle(app, &ctx);
            let fill = app.chart.config().electronic_hours_color;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| eframe::App::ui(&mut *app, ui, &mut eframe::Frame::_new_kittest()),
            );
            let plot = app.chart.get_rendered_price_rect();
            let count = output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(
                        &shape.shape,
                        egui::Shape::Rect(rect)
                            if rect.fill == fill && plot.intersects(rect.rect)
                    )
                })
                .count();
            output.drop_without_applying_deltas();
            count
        };

        app.switch_symbol(ORDER_LEVEL_SYMBOL);
        app.switch_timeframe(Timeframe::Min5);
        assert!(
            electronic_rects(&mut app) > 0,
            "futures intraday chart must shade its electronic trading hours by default"
        );
        app.open_chart_settings_dialog();
        assert!(scroll_to(&mut app, "Electronic trading hours").is_some());
        assert!(scroll_to(&mut app, "Pre-market").is_none());
        let toggle = scroll_to(&mut app, "Electronic trading hours").expect("futures row");
        ui_click(&ctx, size, toggle, |ui| app.show_dialogs(ui.ctx()));
        let ok = scroll_to(&mut app, "Ok").expect("Ok");
        ui_click(&ctx, size, ok, |ui| app.show_dialogs(ui.ctx()));
        assert!(!app.settings_dialog.is_open);
        assert!(!app.chart.config().shade_electronic_hours);
        assert_eq!(electronic_rects(&mut app), 0);

        app.switch_symbol("STOCKA");
        app.open_chart_settings_dialog();
        assert!(scroll_to(&mut app, "Pre-market").is_some());
        assert!(scroll_to(&mut app, "Electronic trading hours").is_none());
        app.settings_dialog.close();
    }

    /// The demo's currency pair has a pip size, so the chart settings Trading tab offers pips for
    /// positions, and a position shown in pips writes them on its line. The tab's line width and
    /// length reach the trading lines on Ok.
    #[test]
    fn forex_pips_and_line_settings_apply_from_the_trading_tab() {
        use super::super::DemoApp;
        use super::super::tests::ui_frame;
        use egui::accesskit::Role;
        use egui_charts::chart::PnlUnit;
        use egui_charts::model::OrderSide;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        let size = egui::vec2(1440.0, 900.0);
        app.switch_symbol("FOREXA");
        // Line length applies only to lines that stop short of the chart's left edge.
        app.trading.display.extend_lines = false;
        app.open_chart_settings_dialog();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(size)
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, app: &mut Box<DemoApp>| {
                    eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_label("Trading").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ComboBox, "Profit & loss unit")
            .click();
        h.run_steps(3);
        h.get_by_label("Pips").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::SpinButton, "Line width")
            .set_value_accesskit(2.0);
        h.run_steps(3);
        h.get_by_role_and_label(Role::SpinButton, "Line length")
            .set_value_accesskit(50.0);
        h.run_steps(3);
        h.get_by_label("Ok").click();
        h.run_steps(3);
        let mut app = h.into_state();
        let display = &app.trading.display;
        assert_eq!(
            (
                display.position_pnl_unit,
                display.line_width,
                display.line_length
            ),
            (PnlUnit::Pips, 2.0, 0.5)
        );
        let symbol = app.chart.symbol().to_owned();
        let last = app.chart.bars(SeriesId::MAIN).last().unwrap().close;
        app.chart
            .price_scale_mut()
            .set_range(last * 0.99, last * 1.01);
        app.paper.set_price(&symbol, last);
        app.trading.set_service(app.paper.clone());
        app.trading.poll(&ctx, &mut app.toasts);
        // One frame connects the account and loads the symbol's trading rules.
        ui_frame(&ctx, size, vec![], |ui| {
            app.chart.show(ui);
            app.trading.show(ui, &mut app.chart);
        });
        app.trading.poll(&ctx, &mut app.toasts);
        app.trading.display.instant_orders = true;
        app.trading.trade(symbol.clone(), OrderSide::Buy);
        app.trading.poll(&ctx, &mut app.toasts);
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = ui_frame(&ctx, size, vec![], |ui| {
                app.chart.show(ui);
                app.trading.show(ui, &mut app.chart);
            });
        }
        // The paper account fills at its own last price, so only the unit is fixed.
        let pane = app.chart.get_chart_mapping().rect;
        assert!(
            texts
                .iter()
                .any(|(text, rect)| text.ends_with(" pips") && pane.contains(rect.center())),
            "{texts:?}"
        );
    }

    #[test]
    fn the_synthetic_chain_lists_each_expiry_and_refreshes_with_trades() {
        use chrono::NaiveDate;
        use egui_charts::data::{
            OptionChain, OptionChainQuery, OptionExposureHandle, OptionExposureKind,
            OptionExposureQuery, OptionKind, ReplyReader,
        };

        let now = "2026-10-23T19:07:05Z".parse().unwrap();
        let feed = ready_feed("SAMPLE", now);
        let dates = [
            "2026-10-23",
            "2026-10-26",
            "2026-10-28",
            "2026-10-30",
            "2026-11-02",
            "2026-11-04",
            "2026-11-06",
            "2026-11-13",
            "2026-11-20",
            "2026-11-27",
            "2026-12-04",
            "2026-12-11",
            "2026-12-18",
            "2027-01-15",
            "2027-02-19",
            "2027-03-19",
            "2027-04-16",
        ]
        .map(|date| date.parse::<NaiveDate>().unwrap());

        let (listed, reply) = ReplyReader::new();
        feed.option_expiries("SAMPLE", reply);
        assert_eq!(listed.take(), Some(Ok(dates.to_vec())));

        let range = dates[0]..=dates[16];
        let chain =
            OptionChain::new(&feed, OptionChainQuery::new("SAMPLE", range.clone()), || {}).unwrap();
        assert_eq!(chain.error(), None);
        let rows = chain.rows();
        assert_eq!(rows.len(), 2_074);
        let mut seen_expiries: Vec<NaiveDate> = rows.iter().map(|row| row.expiry).collect();
        seen_expiries.sort_unstable();
        seen_expiries.dedup();
        assert_eq!(seen_expiries, dates);
        for date in dates {
            let calls: Vec<f64> = rows
                .iter()
                .filter(|row| row.expiry == date && row.kind == OptionKind::Call)
                .map(|row| row.strike)
                .collect();
            let puts: Vec<f64> = rows
                .iter()
                .filter(|row| row.expiry == date && row.kind == OptionKind::Put)
                .map(|row| row.strike)
                .collect();
            assert_eq!(calls.len(), 61, "{date}");
            assert_eq!(calls, puts, "{date}");
        }
        let price = {
            let sim = feed.state();
            sim.price_ticks as f64 * sim.tick_size
        };
        for row in rows.iter() {
            assert!(row.volume.is_some(), "{}", row.symbol);
            assert!(row.open_interest.is_some(), "{}", row.symbol);
            assert!(row.implied_volatility.is_some(), "{}", row.symbol);
            assert!(row.gamma.is_some(), "{}", row.symbol);
            assert_eq!(row.multiplier, Some(100.0), "{}", row.symbol);
            assert!(row.bid.unwrap() <= row.ask.unwrap(), "{}", row.symbol);
            assert_eq!(row.underlying_price, Some(price), "{}", row.symbol);
        }

        let exposure = OptionExposureHandle::new(
            &feed,
            OptionExposureQuery::new("SAMPLE", range.clone(), OptionExposureKind::Gamma),
            || {},
        )
        .unwrap();
        assert_eq!(exposure.error(), None);
        assert!(
            exposure
                .snapshot()
                .is_some_and(|snapshot| snapshot.zero_gamma.is_some() && !snapshot.rows.is_empty())
        );

        let mut historical_chain = OptionChainQuery::new("SAMPLE", range.clone());
        historical_chain.as_of = Some(now);
        assert_eq!(
            OptionChain::new(&feed, historical_chain, || {})
                .unwrap()
                .error(),
            Some(FeedError::NotSupported)
        );
        assert_eq!(
            OptionExposureHandle::new(
                &feed,
                OptionExposureQuery::new("SAMPLE", range, OptionExposureKind::Delta),
                || {},
            )
            .unwrap()
            .error(),
            Some(FeedError::NotSupported)
        );

        let before_id = feed.state().id;
        let before_volume: f64 = rows.iter().map(|row| row.volume.unwrap()).sum();
        feed.advance(now + TimeDelta::seconds(60));
        assert!(feed.state().id > before_id);
        let after_volume: f64 = chain.rows().iter().map(|row| row.volume.unwrap()).sum();
        assert!(
            after_volume > before_volume,
            "volume must refresh with executions: {after_volume} <= {before_volume}"
        );

        feed.set_symbol("STOCKA");
        assert!(chain.rows().is_empty());
        feed.set_symbol("SAMPLE");
        assert_eq!(chain.rows().len(), 2_074);
    }

    /// Toggling futures choices updates subscribed streams for multi-timeframe study history,
    /// `read_recording` matches `back_adjust`, and continuous-futures generation ignores ticker case.
    #[test]
    fn futures_choices_update_subscribed_streams_recordings_and_lowercase_symbol() {
        use egui_charts::studies::{PivotPoints, PivotTimeframe};

        let now: DateTime<Utc> = "2026-11-18T15:30:00Z".parse().unwrap();
        let roll: DateTime<Utc> = "2026-11-16T23:00:00Z".parse().unwrap();
        let ctx = egui::Context::default();

        // 1. Subscribed stream + multi-timeframe study (PivotPoints requesting Day1 on an Hour1
        // INDEXF1! chart): toggling back_adjust_futures before reload_feed must update streams[0]
        // so the study's archive daily bars before roll_date shift by +20.0.
        let feed = Arc::new(ready_feed(CONTINUOUS_FUTURES, now));
        feed.set_view(SessionType::ETH, false);
        let mut chart = ChartBuilder::new()
            .with_feed(feed.clone())
            .with_symbol(CONTINUOUS_FUTURES)
            .with_timeframe(Timeframe::Hour1)
            .with_initial_bars(200)
            .build();
        chart.set_extended_hours(true);
        let study_id = chart.add_indicator(Box::new(
            PivotPoints::new().with_timeframe(PivotTimeframe::Weekly),
        ));
        let pump = |feed: &LiveFeed, chart: &mut Chart| {
            load_chart(feed, chart, &ctx);
            for _ in 0..4 {
                super::super::tests::finish_feed(feed);
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    chart.show(ui);
                })
                .drop_without_applying_deltas();
            }
        };
        pump(&feed, &mut chart);
        let first_pivot = |chart: &Chart| {
            let bars = chart.bars(SeriesId::MAIN);
            let (_, ind) = chart
                .indicators()
                .find(|(id, _)| *id == study_id)
                .expect("PivotPoints study");
            bars.iter()
                .enumerate()
                .find_map(|(i, bar)| {
                    let value = ind.values().value(0, i)?;
                    (bar.time < roll && value.is_finite()).then_some((bar.time, value))
                })
                .expect("pre-roll daily pivot")
        };
        let (bar_time, raw_pivot) = first_pivot(&chart);
        // Confirm the main stream is subscribed before toggling futures choices.
        assert!(
            feed.state()
                .streams
                .iter()
                .any(|stream| stream.state().subscription.is_some()),
            "expected an active subscribed child stream"
        );
        assert!(feed.set_futures(true, true));
        chart.reload_feed();
        pump(&feed, &mut chart);
        let (adj_time, adj_pivot) = first_pivot(&chart);
        assert_eq!(adj_time, bar_time);
        assert!(
            (adj_pivot - (raw_pivot + 20.0)).abs() < 1e-6,
            "pre-roll daily study pivot must shift by +20.0: raw={raw_pivot} adj={adj_pivot}"
        );

        // 2. read_recording must require source.back_adjust == sim.back_adjust.
        let rec_feed = ready_feed(CONTINUOUS_FUTURES, now);
        let stream = rec_feed.fork();
        stream.state().capture.push(
            CONTINUOUS_FUTURES,
            now,
            egui_charts::data::MarketEvent::OrderSnapshot {
                sequence: 0,
                orders: Vec::new(),
            },
        );
        stream.state().capture.push(
            CONTINUOUS_FUTURES,
            now,
            egui_charts::data::MarketEvent::Trade(Tick::new(now, 5_100.0, 1.0, None)),
        );
        {
            let mut sim = rec_feed.state();
            sim.back_adjust = true;
            sim.streams.push(stream);
        }
        let mut events = Vec::new();
        rec_feed.read_recording(&mut events);
        assert!(
            events.is_empty(),
            "read_recording must not read a child stream with a different back_adjust basis"
        );
        rec_feed.state().streams[0].state().back_adjust = true;
        rec_feed.read_recording(&mut events);
        assert_eq!(events.len(), 2);

        // 3. LiveFeed::generate must recognise CONTINUOUS_FUTURES case-insensitively.
        let lower = LiveFeed::generate("indexf1!", now);
        assert!(
            lower.state().roll.is_some(),
            "lowercase indexf1! must still carry the continuous contract roll"
        );
        let clock = BarClock::new(Timeframe::Day1);
        let raw_days = lower.snapshot(Timeframe::Day1, clock.clone(), true);
        lower.set_futures(true, true);
        let adj_days = lower.snapshot(Timeframe::Day1, clock, true);
        assert!(raw_days[10].time < roll);
        assert!((adj_days[10].close - (raw_days[10].close + 20.0)).abs() < 1e-6);
    }

    #[test]
    fn daily_session_bar_opens_follow_trading_dates() {
        let ctx = egui::Context::default();

        // 1. comparison_snapshot uses the trading-date bar open on daily session clocks rather
        // than display-timezone midnight: Wednesday 10:30 EST (Thu 00:30 JST) stays on Wednesday
        // in Asia/Tokyo, and Tuesday 18:00 EST opens Wednesday on UTC.
        let wed_now: DateTime<Utc> = "2026-11-18T15:30:00Z".parse().unwrap();
        let tokyo_feed = Arc::new(ready_feed(CONTINUOUS_FUTURES, wed_now));
        tokyo_feed.set_view(SessionType::ETH, false);
        let mut tokyo_options = egui_charts::config::ChartOptions::default();
        tokyo_options.time_scale.timezone =
            egui_charts::config::TimezoneMode::Timezone("Asia/Tokyo".parse().unwrap());
        let mut tokyo_chart = ChartBuilder::new()
            .with_feed(tokyo_feed.clone())
            .with_symbol(CONTINUOUS_FUTURES)
            .with_timeframe(Timeframe::Day1)
            .with_chart_options(tokyo_options)
            .with_initial_bars(32)
            .build();
        tokyo_chart.set_extended_hours(true);
        load_chart(&tokyo_feed, &mut tokyo_chart, &ctx);
        assert_eq!(
            tokyo_feed
                .comparison_snapshot(&tokyo_chart, SeriesId::MAIN)
                .open,
            "2026-11-17T15:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );

        let open_at: DateTime<Utc> = "2026-11-17T23:00:00Z".parse().unwrap();
        let open_feed = Arc::new(ready_feed(CONTINUOUS_FUTURES, open_at));
        open_feed.set_view(SessionType::ETH, false);
        open_feed.set_paused(true);
        let mut utc_chart = ChartBuilder::new()
            .with_feed(open_feed.clone())
            .with_symbol(CONTINUOUS_FUTURES)
            .with_timeframe(Timeframe::Day1)
            .with_initial_bars(32)
            .build();
        utc_chart.set_extended_hours(true);
        load_chart(&open_feed, &mut utc_chart, &ctx);
        let wed_utc: DateTime<Utc> = "2026-11-18T00:00:00Z".parse().unwrap();
        assert_eq!(
            open_feed
                .comparison_snapshot(&utc_chart, SeriesId::MAIN)
                .open,
            wed_utc
        );

        // 2. Live advance across 18:00 EST on a UTC daily session chart replaces the empty
        // forming Wednesday candle's carried Tuesday settlement open with Wednesday's first trade.
        let before = utc_chart
            .bars(SeriesId::MAIN)
            .last()
            .expect("empty Wednesday forming bar")
            .clone();
        assert_eq!(before.time, wed_utc);
        assert_eq!(before.volume, 0.0);

        let after_at = open_at + TimeDelta::seconds(4);
        open_feed.set_paused(false);
        open_feed.advance(after_at);
        open_feed.set_paused(true);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            utc_chart.show(ui);
        })
        .drop_without_applying_deltas();
        let live_wed = utc_chart
            .bars(SeriesId::MAIN)
            .last()
            .expect("live Wednesday bar")
            .clone();
        let expected_wed = open_feed
            .snapshot(
                Timeframe::Day1,
                utc_chart.bar_clock(),
                utc_chart.extended_hours(),
            )
            .pop()
            .expect("snapshot Wednesday bar");
        assert_eq!(live_wed.time, wed_utc);
        assert!(live_wed.volume > 0.0);
        assert_ne!(before.open, expected_wed.open);
        assert_eq!(live_wed, expected_wed);
    }
}
