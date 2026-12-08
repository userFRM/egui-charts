//! One event clock for host-supplied trades, quotes and depth across instruments.

use super::inbox::{RebuildPoint, RestoreRefused};
use super::{
    Datafeed, DepthHistory, DepthPage, DepthRequest, FeedCapabilities, FeedError, HistoryPage,
    HistoryRequest, OrderEvent, RecordingReader, Reply, RestingOrder, Sink, Subscription,
    SubscriptionId,
};
use crate::model::session::WindowKind;
use crate::model::{
    ExchangeSessionProvider, FeedService, Instrument, Level1Quote, OrderBook, Tick, TimezoneId,
};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Recorded market data. Book sequencing is independent of the replay's merge sequence.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MarketEvent {
    /// One raw fill.
    Trade(Tick),
    /// Best bid and ask.
    Quote(Level1Quote),
    /// A periodic aggregated book snapshot, also a depth seek anchor.
    DepthSnapshot {
        /// Exchange sequence number for this book stream.
        sequence: u64,
        /// Aggregated price levels in this snapshot or delta.
        book: OrderBook,
    },
    /// Changed aggregated levels.
    DepthDelta {
        /// Exchange sequence number for this book stream.
        sequence: u64,
        /// Aggregated price levels in this snapshot or delta.
        book: OrderBook,
    },
    /// A periodic per-order snapshot in queue order, also a depth seek anchor.
    OrderSnapshot {
        /// Exchange sequence number for this book stream.
        sequence: u64,
        /// Resting orders in queue order.
        orders: Vec<RestingOrder>,
    },
    /// One sequenced resting order change.
    Order {
        /// Exchange sequence number for this book stream.
        sequence: u64,
        /// Change to one resting order.
        event: OrderEvent,
    },
}

/// One instrument's event at an observation instant. The host supplies a merge sequence to
/// break timestamp ties within a symbol, including ties between trades and book messages.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ReplayEvent {
    /// Instrument routed to the corresponding subscription by the host.
    pub symbol: String,
    /// Observation time used by the shared clock. Payload timestamps must agree.
    pub time: DateTime<Utc>,
    /// Tie breaker within a symbol; independent of exchange book sequence numbers.
    pub sequence: u64,
    /// Market data observed at this instant.
    pub event: MarketEvent,
}

impl ReplayEvent {
    /// An event with an explicit observation time and tie-breaking sequence.
    pub fn new(
        symbol: impl Into<String>,
        time: DateTime<Utc>,
        sequence: u64,
        event: MarketEvent,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            time,
            sequence,
            event,
        }
    }

    /// Pushes into this symbol's sink using recorded market time. Hosts call this outside egui
    /// context locks, exactly as with live feed pushes. Does not perform routing or disk I/O.
    pub fn push_to(&self, sink: &Sink) {
        sink.set_server_time(self.time);
        match &self.event {
            MarketEvent::Trade(trade) => sink.push_tick(trade.clone()),
            MarketEvent::Quote(quote) => sink.push_quote(quote.clone()),
            MarketEvent::DepthSnapshot { sequence, book } => {
                sink.push_depth_snapshot(*sequence, book.clone())
            }
            MarketEvent::DepthDelta { sequence, book } => sink.push_depth_delta(*sequence, book),
            MarketEvent::OrderSnapshot { sequence, orders } => {
                sink.push_order_snapshot(*sequence, self.time, orders.clone())
            }
            MarketEvent::Order { sequence, event } => {
                sink.push_order_event(*sequence, self.time, event.clone())
            }
        }
    }

    /// The trade of an execution a subscription folds into bars, including an order's fill.
    fn trade(&self) -> Option<&Tick> {
        match &self.event {
            MarketEvent::Trade(trade)
            | MarketEvent::Order {
                event:
                    OrderEvent::Execute {
                        trade: Some(trade), ..
                    },
                ..
            } => Some(trade),
            _ => None,
        }
    }

    /// The services this event supplies when played.
    fn services(&self) -> impl Iterator<Item = FeedService> {
        use FeedService::*;
        let book: &[FeedService] = match self.event {
            MarketEvent::DepthSnapshot { .. } | MarketEvent::DepthDelta { .. } => {
                &[Depth, DepthHistory]
            }
            MarketEvent::OrderSnapshot { .. } | MarketEvent::Order { .. } => {
                &[Depth, DepthHistory, OrderDepth]
            }
            MarketEvent::Quote(_) => &[BestBidAsk],
            MarketEvent::Trade(_) => &[],
        };
        let trade: &[FeedService] = match self.trade() {
            Some(trade) if trade.side.is_some() => &[LiveTrades, TradeSides],
            Some(_) => &[LiveTrades],
            None => &[],
        };
        book.iter().chain(trade).copied()
    }

    /// An execution a subscription folds into bars, including an order's fill.
    fn execution(&self) -> bool {
        self.trade().is_some()
    }

    fn book_event(&self) -> bool {
        matches!(
            self.event,
            MarketEvent::DepthSnapshot { .. }
                | MarketEvent::DepthDelta { .. }
                | MarketEvent::OrderSnapshot { .. }
                | MarketEvent::Order { .. }
        )
    }
    fn snapshot(&self) -> bool {
        matches!(
            self.event,
            MarketEvent::DepthSnapshot { .. } | MarketEvent::OrderSnapshot { .. }
        )
    }
}

/// A deterministic clock merging all instruments by time, sequence, then symbol. Advancing uses
/// wall-clock elapsed time times the speed, never a bar index. Hosts own the input and scheduling.
/// Seek rebuilds trades from the start and depth from the latest preceding snapshot per symbol.
///
/// ```
/// use egui_charts::data::{MarketEvent, ReplayClock, ReplayEvent};
/// use egui_charts::model::Tick;
/// use std::time::Duration;
/// let time = chrono::Utc::now();
/// let event = ReplayEvent::new("A", time, 0,
///     MarketEvent::Trade(Tick::new(time, 100.0, 2.0, None)));
/// let mut clock = ReplayClock::new(vec![event]).unwrap();
/// clock.set_speed(2.0).unwrap();
/// assert_eq!(clock.advance(Duration::ZERO).unwrap().len(), 1);
/// assert!(clock.is_finished());
/// ```
#[derive(Clone, Debug)]
pub struct ReplayClock {
    events: Arc<[ReplayEvent]>,
    /// Latest time or one-trade stamp through each event, with a symbol's executions stamped
    /// at least one nanosecond apart as one-trade bars are. A trade id the symbol already
    /// executed takes no stamp, as one-trade bars skip it.
    due: Arc<[DateTime<Utc>]>,
    cursor: usize,
    time: DateTime<Utc>,
    speed: f64,
    fractional_nanos: f64,
}

impl ReplayClock {
    /// Sorts events into deterministic replay order. Duplicate time/sequence keys within one
    /// symbol or disagreeing payload timestamps/symbols are invalid; equal keys across symbols
    /// are ordered by symbol. Start at the first event, with no events consumed yet.
    pub fn new(mut events: Vec<ReplayEvent>) -> Result<Self, FeedError> {
        events
            .sort_by(|a, b| (a.time, a.sequence, &a.symbol).cmp(&(b.time, b.sequence, &b.symbol)));
        if let Some(event) = events.iter().find(|event| !valid(event)) {
            return Err(FeedError::InvalidData(format!(
                "replay event of {:?} at {} with sequence {} is invalid",
                event.symbol, event.time, event.sequence
            )));
        }
        if let Some(pair) = events.windows(2).find(|w| {
            (w[0].time, w[0].sequence, &w[0].symbol) == (w[1].time, w[1].sequence, &w[1].symbol)
        }) {
            let event = &pair[0];
            return Err(FeedError::InvalidData(format!(
                "replay events of {:?} at {} share sequence {}",
                event.symbol, event.time, event.sequence
            )));
        }
        let due: Arc<[DateTime<Utc>]> = {
            let mut stamps = HashMap::<&str, DateTime<Utc>>::new();
            // A symbol's repeated trade ids take no stamp, as `aggregate_trades` skips them.
            let mut taken = HashMap::<&str, HashSet<u64>>::new();
            let mut latest = DateTime::<Utc>::MIN_UTC;
            events
                .iter()
                .map(|event| {
                    let mut at = event.time;
                    if let Some(trade) = event.trade()
                        && trade.id.is_none_or(|id| {
                            taken.entry(event.symbol.as_str()).or_default().insert(id)
                        })
                    {
                        if let Some(last) = stamps.get(event.symbol.as_str()) {
                            let next = last.checked_add_signed(TimeDelta::nanoseconds(1));
                            at = at.max(next.unwrap_or(DateTime::<Utc>::MAX_UTC));
                        }
                        stamps.insert(event.symbol.as_str(), at);
                    }
                    latest = latest.max(at);
                    latest
                })
                .collect()
        };
        let time = events.first().map_or(DateTime::default(), |e| e.time);
        Ok(Self {
            events: events.into(),
            due,
            cursor: 0,
            time,
            speed: 1.0,
            fractional_nanos: 0.0,
        })
    }

    /// Current market time.
    pub fn time(&self) -> DateTime<Utc> {
        self.time
    }
    /// Playback multiplier; zero pauses the clock.
    pub fn speed(&self) -> f64 {
        self.speed
    }
    /// Sets a finite non-negative multiplier, preserving sub-nanosecond elapsed time.
    pub fn set_speed(&mut self, speed: f64) -> Result<(), FeedError> {
        if !speed.is_finite() || speed < 0.0 {
            return Err(FeedError::InvalidData(format!(
                "replay speed must be finite and at least 0, got {speed:?}"
            )));
        }
        self.speed = speed;
        Ok(())
    }
    /// Whether every recorded event has been consumed.
    pub fn is_finished(&self) -> bool {
        self.cursor == self.events.len()
    }

    /// Advances by real elapsed time at the selected speed, returning newly due events once,
    /// including events at the new time. A paused clock consumes nothing. Overflow is an error
    /// without changing the cursor or time. Sub-nanosecond progress is retained between calls.
    pub fn advance(&mut self, elapsed: Duration) -> Result<&[ReplayEvent], FeedError> {
        if self.speed == 0.0 {
            return Ok(&[]);
        }
        let nanos = elapsed.as_secs_f64() * self.speed * 1e9 + self.fractional_nanos;
        if !nanos.is_finite() || nanos >= i64::MAX as f64 {
            return Err(FeedError::InvalidData(
                "replay elapsed time overflow".into(),
            ));
        }
        let time = self
            .time
            .checked_add_signed(TimeDelta::nanoseconds(nanos as i64))
            .ok_or_else(|| FeedError::InvalidData("replay clock overflow".into()))?;
        self.fractional_nanos = nanos.fract();
        self.time = time;
        let start = self.cursor;
        self.cursor = self.events.partition_point(|e| e.time <= time);
        Ok(&self.events[start..self.cursor])
    }

    fn position(&mut self, time: DateTime<Utc>) {
        self.time = time;
        self.fractional_nanos = 0.0;
        self.cursor = self.events.partition_point(|event| event.time <= time);
    }

    /// Stops before the first event or execution stamp after `time`, keeping replay order.
    fn position_execution(&mut self, time: DateTime<Utc>) {
        self.time = time;
        self.fractional_nanos = 0.0;
        self.cursor = self.due.partition_point(|due| *due <= time);
    }

    /// Keeps subscriptions from opening candles past an execution held back inside an instant.
    fn market_time(&self) -> DateTime<Utc> {
        self.events
            .get(self.cursor)
            .map_or(self.time, |next| next.time.min(self.time))
    }

    /// Seeks inclusively to `time`. Before pushing these events, call `Sink::reset_replay` on
    /// every participating sink. Trades rebuild bars from the beginning; book messages before
    /// each symbol's latest snapshot are skipped. A symbol without a snapshot starts empty and
    /// follows normal gap/resync rules. Subsequent `advance` returns only events after the seek.
    pub fn seek(&mut self, time: DateTime<Utc>) -> impl Iterator<Item = ReplayEvent> {
        self.position(time);
        let events = &self.events[..self.cursor];
        let mut anchors = HashMap::new();
        for (at, event) in events.iter().enumerate().filter(|(_, e)| e.snapshot()) {
            anchors.insert(event.symbol.as_str(), at);
        }
        events.iter().enumerate().filter_map(move |(at, event)| {
            if event.book_event()
                && anchors
                    .get(event.symbol.as_str())
                    .is_some_and(|anchor| at < *anchor)
            {
                if let MarketEvent::Order {
                    event:
                        OrderEvent::Execute {
                            id,
                            trade: Some(trade),
                            ..
                        },
                    ..
                } = &event.event
                {
                    let trade = trade.clone().with_resting_order_id(*id);
                    return Some(ReplayEvent::new(
                        &event.symbol,
                        event.time,
                        event.sequence,
                        MarketEvent::Trade(trade),
                    ));
                }
                return None;
            }
            Some(event.clone())
        })
    }
}

/// A recording-backed feed and playback driver for every symbol in one session.
///
/// Attach the same `Arc<ReplayDriver>` to each chart with `ChartBuilder::with_feed`. Call
/// [`advance`](Self::advance) outside egui context locks before drawing, even while paused, to
/// publish the shared time to quiet symbols. Zero speed pauses; seeking is inclusive. Hosts own
/// capture, storage and scheduling. Bar aggregation, book gaps and trade deduplication use the
/// live sink's rules. A new subscription reconstructs the current position, including when its
/// interval changes. No history request can return events beyond the playback position.
/// With [`set_checkpoint_budget`](Self::set_checkpoint_budget), a seek resumes each subscription
/// from a saved state instead of the first event.
/// A subscription receives the executions inside the instrument's session windows that
/// [`Subscription::extended_hours`] and [`Subscription::overnight_hours`] select; book events
/// and quotes apply at every hour, so the book stays continuous.
/// It answers [`capabilities`](Datafeed::capabilities) with the services of all its symbols, so
/// depth, footprint and order flow controls stay offered for the symbols whose events supply them.
///
/// ```
/// use egui_charts::data::{MarketEvent, RecordingWriter, ReplayDriver, ReplayEvent};
/// use egui_charts::model::{Instrument, Tick};
/// use std::time::Duration;
/// let time = chrono::Utc::now();
/// let mut capture = RecordingWriter::new(Vec::new())?;
/// capture.write(&ReplayEvent::new("A", time, 0,
///     MarketEvent::Trade(Tick::new(time, 100.0, 2.0, None))))?;
/// let bytes = capture.finish()?;
/// let replay = ReplayDriver::load(bytes.as_slice(), vec![Instrument::new("A")])?;
/// replay.advance(Duration::ZERO)?;
/// replay.set_speed(0.0)?;
/// replay.seek(time);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ReplayDriver {
    state: Mutex<Playback>,
    // Serialize pushes without blocking readouts or unsubscribe while a waker waits on egui.
    dispatch: Mutex<Checkpoints>,
}

/// Seek checkpoints a [`ReplayDriver`] holds, and what its last seek replayed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ReplayCheckpointStats {
    /// Checkpoints held for the active subscriptions.
    pub checkpoints: usize,
    /// Their estimated size in bytes, as [`ReplayDriver::set_checkpoint_budget`] counts it.
    pub bytes: usize,
    /// Events the last [`ReplayDriver::seek`] pushed, summed over the subscriptions it rebuilt.
    pub seek_events: usize,
    /// Subscriptions the last seek resumed from a checkpoint rather than from the first event.
    pub seek_resumed: usize,
}

/// Events of a subscription between its first two checkpoints. Later spacings double it.
const FIRST_SPACING: usize = 4096;

/// The checkpoints of every subscription, within the host's budget.
#[derive(Default)]
struct Checkpoints {
    budget: usize,
    bytes: usize,
    routes: HashMap<SubscriptionId, RoutePoints>,
}

struct RoutePoints {
    /// Checkpoints lie at multiples of this many of the route's own events.
    spacing: usize,
    /// Ascending by `ordinal`.
    points: Vec<Point>,
}

impl Default for RoutePoints {
    fn default() -> Self {
        Self {
            spacing: FIRST_SPACING,
            points: Vec::new(),
        }
    }
}

struct Point {
    /// Events of the route's symbol pushed before it.
    ordinal: usize,
    /// Index of the next recorded event.
    cursor: usize,
    state: RebuildPoint,
}

impl std::fmt::Debug for ReplayDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplayDriver").finish_non_exhaustive()
    }
}

struct Playback {
    clock: ReplayClock,
    instruments: HashMap<String, Instrument>,
    /// Replaced when a subscription starts or ends, so a frame shares them without copying.
    routes: Arc<[Route]>,
    /// Written after every change to the checkpoints, so reading it never waits for a seek.
    stats: ReplayCheckpointStats,
}

/// The services a recording can supply, in the order the driver reports them.
const RECORDED_SERVICES: [FeedService; 6] = [
    FeedService::LiveTrades,
    FeedService::TradeSides,
    FeedService::BestBidAsk,
    FeedService::Depth,
    FeedService::DepthHistory,
    FeedService::OrderDepth,
];

/// Where one subscription's events go.
#[derive(Clone)]
struct Route {
    id: SubscriptionId,
    symbol: String,
    sink: Sink,
    /// The instrument's trading hours; `None` trades around the clock.
    hours: Option<ExchangeSessionProvider>,
    extended_hours: bool,
    overnight_hours: bool,
}

impl ReplayDriver {
    /// Validates a complete recording and its host-supplied instrument metadata. Every recorded
    /// symbol must have exactly one instrument; its tick size is needed for price-based bars.
    /// Playback starts at the first event, with none consumed, at normal speed.
    ///
    /// Each instrument's [`services`](Instrument::services) are replaced by those its recorded
    /// events supply: executions give live trades, with trade sides when any execution has an
    /// aggressor side, quotes give the best bid and ask, and book events give depth and depth
    /// history, with order depth for per-order events. A symbol without events supplies none.
    pub fn new(events: Vec<ReplayEvent>, instruments: Vec<Instrument>) -> Result<Self, FeedError> {
        let count = instruments.len();
        let mut instruments: HashMap<_, _> = instruments
            .into_iter()
            .map(|instrument| (instrument.symbol.clone(), instrument))
            .collect();
        if count != instruments.len()
            || events
                .iter()
                .any(|event| !instruments.contains_key(&event.symbol))
        {
            return Err(FeedError::InvalidData(
                "missing or duplicate replay instrument".into(),
            ));
        }
        // One pass over the events, as a host may load many symbols.
        let mut supplied: HashMap<&str, [bool; RECORDED_SERVICES.len()]> = HashMap::new();
        for event in &events {
            let flags = supplied.entry(event.symbol.as_str()).or_default();
            for service in event.services() {
                if let Some(i) = RECORDED_SERVICES.iter().position(|s| *s == service) {
                    flags[i] = true;
                }
            }
        }
        for instrument in instruments.values_mut() {
            let flags = supplied.get(instrument.symbol.as_str());
            let services = RECORDED_SERVICES
                .into_iter()
                .enumerate()
                .filter(|(i, _)| flags.is_some_and(|flags| flags[*i]))
                .map(|(_, service)| service);
            instrument.services = Some(services.collect());
        }
        Ok(Self {
            state: Mutex::new(Playback {
                clock: ReplayClock::new(events)?,
                instruments,
                routes: Arc::new([]),
                stats: ReplayCheckpointStats::default(),
            }),
            dispatch: Mutex::default(),
        })
    }

    /// Loads the same stream that [`super::RecordingWriter`] writes. Read errors retain their
    /// original kind; malformed recordings and duplicate merge keys report `InvalidData`.
    pub fn load(reader: impl Read, instruments: Vec<Instrument>) -> io::Result<Self> {
        let mut reader = RecordingReader::new(reader)?;
        let mut events = Vec::new();
        while let Some(event) = reader.read()? {
            events.push(event);
        }
        Self::new(events, instruments)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn state(&self) -> MutexGuard<'_, Playback> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The inclusive playback position shared by all subscriptions.
    pub fn time(&self) -> DateTime<Utc> {
        self.state().clock.time()
    }

    /// First and last recorded observation instants, for transport bounds; `None` when empty.
    pub fn time_range(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let state = self.state();
        Some((
            state.clock.events.first()?.time,
            state.clock.events.last()?.time,
        ))
    }

    /// Playback multiplier; zero pauses.
    pub fn speed(&self) -> f64 {
        self.state().clock.speed()
    }

    /// Sets a finite, non-negative playback multiplier.
    pub fn set_speed(&self, speed: f64) -> Result<(), FeedError> {
        self.state().clock.set_speed(speed)
    }

    /// Whether every event has been published.
    pub fn is_finished(&self) -> bool {
        self.state().clock.is_finished()
    }

    /// Advances once by wall-clock elapsed time and routes due events by symbol. Publishes the
    /// resulting time to every sink, including quiet symbols and paused frames, and opens the
    /// flat candles of the quiet slots it passed, so the candles do not depend on the speed. A
    /// frame that moves nothing allocates nothing. Clock errors leave the position and
    /// subscriptions unchanged.
    pub fn advance(&self, elapsed: Duration) -> Result<(), FeedError> {
        let _dispatch = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        let (events, start, end, time, moved, routes) = {
            let mut state = self.state();
            let before = state.clock.time();
            let count = state.clock.advance(elapsed)?.len();
            let end = state.clock.cursor;
            let time = state.clock.time();
            (
                Arc::clone(&state.clock.events),
                end - count,
                end,
                state.clock.market_time(),
                count > 0 || time != before,
                state.routes(),
            )
        };
        for event in &events[start..end] {
            for route in routes.iter().filter(|route| route.symbol == event.symbol) {
                route.deliver(event);
            }
        }
        for route in routes.iter() {
            if moved {
                route.publish(time);
            } else {
                route.sink.set_server_time(time);
                route.sink.hold_time(time);
            }
        }
        Ok(())
    }

    /// Reconstructs every active subscription through `time`, clearing all later state first.
    /// Replays book history as well as trades from the first event, or from the latest
    /// checkpoint at or before `time`: starting at the latest book snapshot would lose earlier
    /// heatmap columns. No later snapshot or execution is exposed.
    /// The bars equal those of playback through `time` at any speed, and none is dropped for
    /// the pending bar limit however long the recording. Call outside egui context locks, as
    /// with live pushes.
    pub fn seek(&self, time: DateTime<Utc>) {
        self.reposition(time, false);
    }

    /// Seeks as [`seek`](Self::seek) does, counting executions as one-trade bars stamp them.
    /// [`aggregate_trades`](super::aggregate_trades) stamps a symbol's executions at least one
    /// nanosecond apart. This seek stops before the first execution of any symbol stamped after
    /// `time`, and before every event recorded after it. Seeking to a one-trade bar's time thus
    /// reveals its execution and none of the later ones at the same instant, on every
    /// subscription. Where no execution stamps move past `time`, it equals `seek`.
    /// [`time`](Self::time) reports `time`; subscriptions see the first held-back event's time
    /// when earlier, so no candle opens past it. Playback continues by recorded time: the next
    /// advance at a positive speed delivers the held executions. Stamps count every recorded
    /// execution of a symbol, whatever hours a subscription selects, except a trade id the
    /// symbol already executed, which `aggregate_trades` skips as well; a source that filters
    /// executions otherwise can have different stamps inside an equal-time chain. Call outside
    /// egui context locks, as with `seek`.
    pub fn seek_execution(&self, time: DateTime<Utc>) {
        self.reposition(time, true);
    }

    fn reposition(&self, time: DateTime<Utc>, executions: bool) {
        let mut store = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        let (events, end, market, routes) = {
            let mut state = self.state();
            if executions {
                state.clock.position_execution(time);
            } else {
                state.clock.position(time);
            }
            (
                Arc::clone(&state.clock.events),
                state.clock.cursor,
                state.clock.market_time(),
                state.routes(),
            )
        };
        store.prune(&routes);
        let (mut pushed, mut resumed) = (0, 0);
        for route in routes.iter() {
            let (count, from_point) = route.rebuild(&events[..end], market, &mut store);
            pushed += count;
            resumed += usize::from(from_point);
        }
        let mut state = self.state();
        state.stats.seek_events = pushed;
        state.stats.seek_resumed = resumed;
        store.publish(&mut state.stats);
    }

    /// Lets seeks resume from checkpoints held in about `bytes` of memory, one budget for this
    /// driver that all its subscriptions share; 0, the default, keeps none, and every seek replays
    /// from the first event. While it rebuilds a subscription, on a
    /// seek or a new subscription, the driver saves the subscription's feed state every few
    /// thousand of its events, thinning them evenly when the budget fills, and a later seek
    /// resumes from the latest one at or before its time. Bars, executions, book, depth history
    /// and order-flow inputs equal those of a replay from the first event. Playback saves
    /// nothing: a seek past a position reached only by playing resumes from the latest
    /// checkpoint before it. A subscription whose interval, hours, depth history or connected
    /// studies change starts over. Sizes count the bars, executions, book levels, depth columns
    /// and order-flow rows held, not allocator overhead. Waits for a seek or advance in progress.
    pub fn set_checkpoint_budget(&self, bytes: usize) {
        let mut store = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        store.budget = bytes;
        if bytes == 0 {
            store.routes.clear();
            store.bytes = 0;
        }
        store.fit();
        store.publish(&mut self.state().stats);
    }

    /// The checkpoints held and the work of the last seek.
    pub fn checkpoint_stats(&self) -> ReplayCheckpointStats {
        self.state().stats
    }
}

impl Checkpoints {
    /// Drops the checkpoints of ended subscriptions.
    fn prune(&mut self, routes: &[Route]) {
        let mut freed = 0;
        self.routes.retain(|id, points| {
            let active = routes.iter().any(|route| route.id == *id);
            if !active {
                freed = usize::saturating_add(freed, points.bytes());
            }
            active
        });
        self.bytes = self.bytes.saturating_sub(freed);
    }

    fn remove(&mut self, id: SubscriptionId) {
        if let Some(points) = self.routes.remove(&id) {
            self.bytes = self.bytes.saturating_sub(points.bytes());
        }
    }

    /// Saves `route` after its `ordinal`-th event, the one before `cursor`, when its spacing
    /// asks for a checkpoint there.
    fn capture(&mut self, route: &Route, ordinal: usize, cursor: usize) {
        let points = self.routes.entry(route.id).or_default();
        if !ordinal.is_multiple_of(points.spacing)
            || points.points.iter().any(|point| point.ordinal == ordinal)
        {
            return;
        }
        let Some(state) = route.sink.capture_rebuild(self.budget) else {
            return;
        };
        self.bytes = self.bytes.saturating_add(state.bytes());
        let at = points
            .points
            .partition_point(|point| point.ordinal < ordinal);
        let point = Point {
            ordinal,
            cursor,
            state,
        };
        points.points.insert(at, point);
        self.fit();
    }

    /// Halves the checkpoints of the largest route, keeping every other one, until they fit.
    fn fit(&mut self) {
        while self.bytes > self.budget {
            let Some(points) = (self.routes.iter_mut())
                .max_by_key(|(id, points)| (points.bytes(), std::cmp::Reverse(id.0)))
                .map(|(_, points)| points)
                .filter(|points| !points.points.is_empty())
            else {
                // Nothing is held: a total that saturated starts over.
                self.bytes = 0;
                return;
            };
            let spacing = points.spacing.saturating_mul(2);
            let mut freed = 0;
            points.points.retain(|point| {
                let kept = point.ordinal.is_multiple_of(spacing);
                if !kept {
                    freed = usize::saturating_add(freed, point.state.bytes());
                }
                kept
            });
            points.spacing = spacing;
            self.bytes = self.bytes.saturating_sub(freed);
        }
    }

    fn publish(&self, stats: &mut ReplayCheckpointStats) {
        stats.checkpoints = self.routes.values().map(|points| points.points.len()).sum();
        stats.bytes = self.bytes;
    }
}

impl RoutePoints {
    fn bytes(&self) -> usize {
        (self.points.iter()).fold(0, |sum, point| sum.saturating_add(point.state.bytes()))
    }
}

impl Playback {
    /// The active routes, dropping those of ended subscriptions.
    fn routes(&mut self) -> Arc<[Route]> {
        if self.routes.iter().any(|route| !route.sink.is_active()) {
            let active = self.routes.iter().filter(|route| route.sink.is_active());
            self.routes = active.cloned().collect();
        }
        Arc::clone(&self.routes)
    }
}

impl Route {
    /// Pushes `event`, as a live feed of the selected hours would: an execution outside them
    /// reaches neither bars nor the trade store, and an order execution still fills the book.
    fn deliver(&self, event: &ReplayEvent) {
        let execution = event.execution();
        if !execution {
            event.push_to(&self.sink);
        } else if self.hours.as_ref().is_none_or(|hours| {
            hours.is_open(event.time, self.extended_hours)
                && (self.overnight_hours
                    || hours.window_kind(event.time) != Some(WindowKind::Overnight))
        }) {
            self.sink.open_quiet_slots(event.time);
            event.push_to(&self.sink);
        } else if let MarketEvent::Order {
            sequence,
            event: OrderEvent::Execute { id, size, .. },
        } = &event.event
        {
            let stripped = OrderEvent::Execute {
                id: *id,
                size: *size,
                trade: None,
            };
            self.sink.set_server_time(event.time);
            self.sink.push_order_event(*sequence, event.time, stripped);
        }
    }

    /// Hands `time` to the sink, with the flat candles of the quiet slots up to it.
    fn publish(&self, time: DateTime<Utc>) {
        self.sink.set_server_time(time);
        self.sink.open_quiet_slots(time);
        self.sink.advance_time(time);
    }

    /// Reconstructs this subscription through `events`, which end at `time`, from its latest
    /// checkpoint inside them when it has one, saving more as `store` asks. Returns the events
    /// pushed and whether it resumed from a checkpoint.
    fn rebuild(
        &self,
        events: &[ReplayEvent],
        time: DateTime<Utc>,
        store: &mut Checkpoints,
    ) -> (usize, bool) {
        self.sink.start_rebuild(time);
        // By index, never by time: events sharing a timestamp may straddle a checkpoint.
        let restored = (store.routes.get(&self.id))
            .and_then(|points| points.points.iter().rfind(|p| p.cursor <= events.len()))
            .map(|point| {
                (
                    self.sink.restore_rebuild(&point.state),
                    point.cursor,
                    point.ordinal,
                )
            });
        let (mut cursor, mut ordinal, mut resumed) = (0, 0, false);
        match restored {
            Some((Ok(()), at, count)) => (cursor, ordinal, resumed) = (at, count, true),
            Some((Err(RestoreRefused::Incompatible), ..)) => store.remove(self.id),
            Some((Err(RestoreRefused::Busy), ..)) | None => {}
        }
        let mut pushed = 0;
        for (at, event) in events.iter().enumerate().skip(cursor) {
            if event.symbol != self.symbol {
                continue;
            }
            self.deliver(event);
            pushed += 1;
            ordinal += 1;
            // Every spacing is a multiple of the first: most events skip the store.
            if store.budget > 0 && ordinal.is_multiple_of(FIRST_SPACING) {
                store.capture(self, ordinal, at + 1);
            }
        }
        self.publish(time);
        self.sink.finish_rebuild();
        (pushed, resumed)
    }
}

impl Datafeed for ReplayDriver {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        // Each instrument holds the services its own events supply; the feed reports them all.
        let capabilities = {
            let state = self.state();
            FeedCapabilities::new().with_services(RECORDED_SERVICES.into_iter().filter(|service| {
                (state.instruments.values())
                    .any(|i| i.services.as_ref().is_some_and(|s| s.contains(service)))
            }))
        };
        reply.send(Ok(capabilities));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        let instrument = self
            .state()
            .instruments
            .get(symbol)
            .cloned()
            .ok_or(FeedError::NotSupported);
        reply.send(instrument);
    }

    fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
        // The subscription rebuilds all bars through the cursor, including its partial bar.
        reply.send(Ok(HistoryPage::new(Vec::new(), true)));
    }

    fn subscribe(&self, subscription: Subscription) {
        let mut store = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        let position = {
            let mut state = self.state();
            let hours = state
                .instruments
                .get(&subscription.symbol)
                .filter(|_| subscription.conversion.is_none())
                .map(|instrument| {
                    let zone = (instrument.time_zone.clone()).unwrap_or_else(TimezoneId::utc);
                    (instrument.session.clone())
                        .map(|session| ExchangeSessionProvider::new(zone, Some(session)))
                });
            hours.map(|hours| {
                let route = Route {
                    id: subscription.id,
                    symbol: subscription.symbol.clone(),
                    sink: subscription.sink.clone(),
                    hours,
                    extended_hours: subscription.extended_hours,
                    overnight_hours: subscription.overnight_hours,
                };
                let others = state.routes.iter().cloned();
                state.routes = others.chain([route.clone()]).collect();
                (
                    route,
                    Arc::clone(&state.clock.events),
                    state.clock.cursor,
                    state.clock.market_time(),
                )
            })
        };
        let Some((route, events, end, time)) = position else {
            subscription.sink.report_error(FeedError::NotSupported);
            return;
        };
        store.prune(&self.state().routes());
        route.rebuild(&events[..end], time, &mut store);
        store.publish(&mut self.state().stats);
    }

    fn unsubscribe(&self, id: SubscriptionId) {
        let mut state = self.state();
        if state.routes.iter().any(|route| route.id == id) {
            let others = state.routes.iter().filter(|route| route.id != id);
            state.routes = others.cloned().collect();
        }
    }

    fn depth_history(&self, request: DepthRequest, reply: Reply<DepthPage>) {
        let _dispatch = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        if request.conversion.is_some()
            || !request.tick_size.is_finite()
            || request.tick_size <= 0.0
        {
            reply.send(Err(FeedError::NotSupported));
            return;
        }
        if let Err(error) = DepthHistory::new(request.config.clone()) {
            reply.send(Err(error));
            return;
        }
        let (events, end, time) = {
            let state = self.state();
            let time = state.clock.market_time();
            let horizon = request
                .before
                .and_then(|before| before.checked_add_signed(request.config.cadence))
                .map_or(time, |before| before.min(time));
            let end = state
                .clock
                .events
                .partition_point(|event| event.time <= horizon)
                .min(state.clock.cursor);
            (Arc::clone(&state.clock.events), end, horizon)
        };
        let inbox = Arc::new(super::inbox::Inbox::default());
        let sink = inbox.subscribe(
            request.symbol.clone(),
            crate::model::Timeframe::Min1.into(),
            0,
            Some(request.tick_size),
        );
        inbox.sample_depth(sink.id, Some(request.config));
        sink.reset_replay(time);
        for event in &events[..end] {
            if event.symbol == request.symbol && event.book_event() {
                event.push_to(&sink);
            }
        }
        sink.set_server_time(time);
        sink.advance_time(time);
        let (_, updates) = inbox
            .drain()
            .updates
            .pop()
            .expect("replay depth subscription");
        let history = updates.replay_depth.expect("replay depth history");
        let mut columns: Vec<_> = history
            .columns()
            .filter(|column| {
                request.before.is_none_or(|before| column.time < before)
                    && request.since.is_none_or(|since| column.time >= since)
            })
            .cloned()
            .collect();
        let start = columns.len().saturating_sub(request.count);
        reply.send(Ok(DepthPage::new(columns.split_off(start), start == 0)));
    }
}

pub(super) fn valid(event: &ReplayEvent) -> bool {
    match &event.event {
        MarketEvent::Trade(t) => t.ts == event.time && super::trades::valid(t),
        MarketEvent::Quote(q) => {
            q.ts == event.time
                && q.symbol == event.symbol
                && [q.bid, q.ask, q.bid_size, q.ask_size]
                    .iter()
                    .all(|v| v.is_finite())
                && q.bid_size >= 0.0
                && q.ask_size >= 0.0
        }
        MarketEvent::DepthSnapshot { book, .. } | MarketEvent::DepthDelta { book, .. } => {
            book.ts == event.time
                && book.symbol == event.symbol
                && book.bids.len().max(book.asks.len()) <= super::depth::MAX_LEVELS
                && book
                    .bids
                    .iter()
                    .chain(&book.asks)
                    .all(|l| l.price.is_finite() && l.size.is_finite() && l.size >= 0.0)
        }
        MarketEvent::OrderSnapshot { orders, .. } => {
            let bids = orders
                .iter()
                .filter(|o| o.side == crate::model::OrderSide::Buy)
                .count();
            let mut ids = HashSet::new();
            bids <= super::depth::MAX_LEVELS
                && orders.len() - bids <= super::depth::MAX_LEVELS
                && orders.iter().all(|o| valid_order(o) && ids.insert(o.id))
        }
        MarketEvent::Order { event: order, .. } => match order {
            OrderEvent::Add(order) => valid_order(order),
            OrderEvent::Modify { price, size, .. } => {
                price.is_none_or(f64::is_finite) && size.is_none_or(|s| s.is_finite() && s >= 0.0)
            }
            OrderEvent::Cancel { .. } => true,
            OrderEvent::Execute { size, trade, .. } => {
                size.is_finite()
                    && *size > 0.0
                    && trade.as_ref().is_none_or(|t| {
                        t.ts == event.time && super::trades::valid(t) && t.size == *size
                    })
            }
        },
    }
}

fn valid_order(order: &RestingOrder) -> bool {
    order.price.is_finite() && order.size.is_finite() && order.size > 0.0
}

#[cfg(test)]
mod tests {
    use super::super::inbox::Inbox;
    use super::*;
    use crate::model::{
        Bar, BarClock, OrderBookLevel, OrderSide, Session, SessionWindow, Timeframe,
    };
    use chrono::{NaiveTime, Weekday};
    use std::sync::Arc;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(s, 0).unwrap()
    }
    fn trade(symbol: &str, s: i64, seq: u64, price: f64) -> ReplayEvent {
        ReplayEvent::new(
            symbol,
            at(s),
            seq,
            MarketEvent::Trade(Tick::new(at(s), price, 1.0, Some(OrderSide::Buy)).with_id(seq)),
        )
    }
    fn snapshot(s: i64, seq: u64, size: f64) -> ReplayEvent {
        ReplayEvent::new(
            "A",
            at(s),
            seq,
            MarketEvent::DepthSnapshot {
                sequence: seq,
                book: OrderBook {
                    ts: at(s),
                    symbol: "A".into(),
                    bids: vec![OrderBookLevel {
                        price: 99.0,
                        size,
                        order_cnt: None,
                    }],
                    asks: vec![],
                },
            },
        )
    }

    #[test]
    fn shared_clock_orders_events_scales_elapsed_time_and_seeks_from_snapshots() {
        let events = vec![
            trade("B", 2, 3, 20.0),
            snapshot(0, 0, 5.0),
            trade("A", 1, 2, 11.0),
            trade("A", 1, 1, 10.0),
            snapshot(2, 4, 7.0),
            trade("A", 3, 5, 12.0),
        ];
        let mut clock = ReplayClock::new(events).unwrap();
        clock.set_speed(2.0).unwrap();
        let due: Vec<_> = clock
            .advance(Duration::from_millis(500))
            .unwrap()
            .iter()
            .map(|e| (e.symbol.as_str(), e.sequence))
            .collect();
        assert_eq!(due, [("A", 0), ("A", 1), ("A", 2)]);
        clock.set_speed(0.0).unwrap();
        assert!(clock.advance(Duration::from_secs(10)).unwrap().is_empty());
        assert_eq!(clock.time(), at(1));
        clock.set_speed(1.0).unwrap();
        let inbox = Arc::new(Inbox::default());
        let a = inbox.subscribe("A".into(), Timeframe::Min1.into(), 100, Some(1.0));
        let b = inbox.subscribe("B".into(), Timeframe::Min1.into(), 100, Some(1.0));
        for cutoff in [3, 1, 2, -1, 3] {
            a.reset_replay(at(cutoff));
            b.reset_replay(at(cutoff));
            let due: Vec<_> = clock.seek(at(cutoff)).collect();
            if cutoff >= 2 {
                assert!(!due.iter().any(|e| e.sequence == 0));
            }
            for event in due {
                event.push_to(if event.symbol == "A" { &a } else { &b });
            }
            let updates = inbox.drain().updates;
            let a = &updates.iter().find(|(id, _)| *id == a.id).unwrap().1;
            let b = &updates.iter().find(|(id, _)| *id == b.id).unwrap().1;
            assert!(a.reset && b.reset);
            assert_eq!(
                a.trades.iter().count(),
                if cutoff >= 3 {
                    3
                } else if cutoff >= 1 {
                    2
                } else {
                    0
                }
            );
            assert_eq!(b.trades.iter().count(), usize::from(cutoff >= 2));
            if cutoff >= 0 {
                assert_eq!(
                    a.depth.as_ref().unwrap().bids[0].size,
                    if cutoff >= 2 { 7.0 } else { 5.0 }
                );
            }
        }
        assert!(clock.is_finished());
        assert!(clock.set_speed(f64::NAN).is_err());
        let previous = clock.time();
        assert!(clock.advance(Duration::MAX).is_err());
        assert_eq!(clock.time(), previous);
        let order = RestingOrder::new(9, OrderSide::Sell, 100.0, 4.0);
        let mut orders = ReplayClock::new(vec![
            ReplayEvent::new(
                "A",
                at(0),
                0,
                MarketEvent::OrderSnapshot {
                    sequence: 0,
                    orders: vec![order.clone()],
                },
            ),
            ReplayEvent::new(
                "A",
                at(1),
                1,
                MarketEvent::Order {
                    sequence: 1,
                    event: OrderEvent::Execute {
                        id: 9,
                        size: 2.0,
                        trade: Some(Tick::new(at(1), 100.0, 2.0, Some(OrderSide::Buy)).with_id(55)),
                    },
                },
            ),
            ReplayEvent::new(
                "A",
                at(2),
                2,
                MarketEvent::OrderSnapshot {
                    sequence: 2,
                    orders: vec![RestingOrder { size: 2.0, ..order }],
                },
            ),
        ])
        .unwrap();
        a.reset_replay(at(2));
        for event in orders.seek(at(2)) {
            event.push_to(&a);
        }
        let (_, updates) = inbox
            .drain()
            .updates
            .into_iter()
            .find(|(id, _)| *id == a.id)
            .unwrap();
        let fills: Vec<_> = updates.trades.iter().collect();
        assert_eq!((fills.len(), fills[0].resting_order_id), (1, Some(9)));
        assert_eq!(updates.orders.unwrap().orders().next().unwrap().size, 2.0);
        let mut fractional = ReplayClock::new(vec![trade("A", 0, 0, 1.0)]).unwrap();
        fractional.set_speed(0.5).unwrap();
        fractional.advance(Duration::from_nanos(1)).unwrap();
        assert_eq!(fractional.time(), at(0));
        fractional.advance(Duration::from_nanos(1)).unwrap();
        assert_eq!(fractional.time(), at(0) + TimeDelta::nanoseconds(1));
    }

    #[test]
    fn recording_driver_routes_two_symbols_and_rewinds_bars_quotes_books_and_heatmap() {
        use super::super::{DepthHistoryConfig, RecordingWriter};
        let order = RestingOrder::new(9, OrderSide::Sell, 20.0, 6.0)
            .with_participant(42)
            .with_placed(at(-30));
        let quote = |symbol: &str, time, sequence, bid| {
            ReplayEvent::new(
                symbol,
                at(time),
                sequence,
                MarketEvent::Quote(Level1Quote {
                    ts: at(time),
                    symbol: symbol.into(),
                    bid,
                    ask: bid + 1.0,
                    bid_size: 3.0,
                    ask_size: 4.0,
                }),
            )
        };
        let delta = |time, sequence, size| {
            let mut event = snapshot(time, sequence, size);
            if let MarketEvent::DepthSnapshot { sequence, book } = event.event {
                event.event = MarketEvent::DepthDelta { sequence, book };
            }
            event
        };
        let events = vec![
            snapshot(0, 0, 5.0),
            ReplayEvent::new(
                "B",
                at(0),
                0,
                MarketEvent::OrderSnapshot {
                    sequence: 0,
                    orders: vec![order.clone()],
                },
            ),
            trade("A", 0, 10, 10.0),
            trade("B", 0, 10, 20.0),
            delta(1, 1, 7.0),
            ReplayEvent::new(
                "B",
                at(1),
                1,
                MarketEvent::Order {
                    sequence: 1,
                    event: OrderEvent::Execute {
                        id: 9,
                        size: 2.0,
                        trade: Some(Tick::new(at(1), 20.0, 2.0, Some(OrderSide::Buy)).with_id(55)),
                    },
                },
            ),
            quote("A", 1, 20, 9.0),
            quote("B", 1, 20, 19.0),
            delta(2, 2, 8.0),
            trade("A", 2, 11, 12.0),
            ReplayEvent::new(
                "B",
                at(2),
                2,
                MarketEvent::Order {
                    sequence: 2,
                    event: OrderEvent::Modify {
                        id: 9,
                        price: None,
                        size: Some(3.0),
                        keep_priority: true,
                    },
                },
            ),
            snapshot(3, 3, 99.0),
            ReplayEvent::new(
                "B",
                at(3),
                3,
                MarketEvent::OrderSnapshot {
                    sequence: 3,
                    orders: vec![RestingOrder {
                        size: 99.0,
                        ..order
                    }],
                },
            ),
            quote("A", 3, 20, 98.0),
            trade("A", 4, 12, 99.0),
        ];
        let mut writer = RecordingWriter::new(Vec::new()).unwrap();
        writer.capture(events.iter().cloned().map(Ok)).unwrap();
        let bytes = writer.finish().unwrap();
        let load = || {
            ReplayDriver::load(
                bytes.as_slice(),
                vec![
                    Instrument::new("A").with_tick_size(1.0),
                    Instrument::new("B").with_tick_size(1.0),
                ],
            )
            .unwrap()
        };
        let connect = |driver: &ReplayDriver| {
            let inbox = Arc::new(Inbox::default());
            let mut sinks = Vec::new();
            for symbol in ["A", "B"] {
                let sink = inbox.subscribe(symbol.into(), Timeframe::Min1.into(), 100, Some(1.0));
                inbox.sample_depth(sink.id, Some(DepthHistoryConfig::default()));
                driver.subscribe(Subscription {
                    id: sink.id,
                    symbol: symbol.into(),
                    timeframe: Timeframe::Min1,
                    clock: Timeframe::Min1.into(),
                    extended_hours: true,
                    overnight_hours: true,
                    adjusted: false,
                    conversion: None,
                    sink: sink.clone(),
                });
                sinks.push(sink);
            }
            inbox.drain();
            (inbox, sinks)
        };
        let state = |inbox: &Inbox, sinks: &[Sink]| {
            let mut updates = inbox.drain().updates;
            sinks
                .iter()
                .map(|sink| {
                    let (_, update) = updates
                        .swap_remove(updates.iter().position(|(id, _)| *id == sink.id).unwrap());
                    assert_eq!(
                        (update.rejected, update.rejected_depth, update.late_ticks),
                        (0, 0, 0)
                    );
                    (
                        update
                            .bars
                            .into_values()
                            .map(|(bar, _)| bar)
                            .collect::<Vec<_>>(),
                        update.trades.iter().cloned().collect::<Vec<_>>(),
                        update.quote,
                        update.depth,
                        update
                            .orders
                            .map(|queue| queue.orders().cloned().collect::<Vec<_>>()),
                        update
                            .replay_depth
                            .map(|history| history.columns().cloned().collect())
                            .unwrap_or(update.depth_columns),
                        update.time,
                    )
                })
                .collect::<Vec<_>>()
        };
        let fresh = load();
        let (fresh_inbox, fresh_sinks) = connect(&fresh);
        fresh.set_speed(2.0).unwrap();
        fresh.advance(Duration::from_secs(1)).unwrap(); // 1 wall second * 2 = market second 2.
        let expected = state(&fresh_inbox, &fresh_sinks);
        assert_eq!(
            expected[0].0,
            [crate::model::Bar::new(at(0), 10.0, 12.0, 10.0, 12.0, 2.0)]
        );
        assert_eq!(
            expected[1].0,
            [crate::model::Bar::new(at(0), 20.0, 20.0, 20.0, 20.0, 3.0)]
        );
        assert_eq!(expected[0].3.as_ref().unwrap().bids[0].size, 8.0);
        assert_eq!(expected[1].4.as_ref().unwrap()[0].size, 3.0);
        assert_eq!(expected[1].4.as_ref().unwrap()[0].placed, Some(at(-30)));
        assert_eq!(
            expected[0]
                .5
                .iter()
                .map(|column| column.bids[0].1)
                .collect::<Vec<_>>(),
            [5.0, 7.0]
        );
        assert_eq!(
            expected[1]
                .5
                .iter()
                .map(|column| column.asks[0].1)
                .collect::<Vec<_>>(),
            [6.0, 4.0]
        );
        let replay = load();
        let (inbox, sinks) = connect(&replay);
        let fresh_later = load();
        let (later_inbox, later_sinks) = connect(&fresh_later);
        fresh_later.advance(Duration::from_secs(4)).unwrap();
        let later = state(&later_inbox, &later_sinks);
        assert_eq!(later[1].5.back().unwrap().time, at(3));
        assert_eq!(
            later[1].5.back().unwrap().asks[0].1,
            99.0,
            "the shared clock must sample a quiet symbol's standing book"
        );
        replay.seek(at(4));
        assert_eq!(
            state(&inbox, &sinks),
            later,
            "seek must retain heatmap history before the latest snapshots"
        );
        replay.set_speed(0.0).unwrap();
        replay.seek(at(2)); // Cross both snapshots backward; none of their size 99 may survive.
        assert_eq!(state(&inbox, &sinks), expected);
        replay.advance(Duration::from_secs(20)).unwrap();
        assert_eq!(replay.time(), at(2));
        assert!(
            state(&inbox, &sinks)
                .iter()
                .all(|update| update.6 == Some(at(2)))
        );
        replay.set_speed(0.5).unwrap();
        replay.advance(Duration::from_secs(1)).unwrap();
        let quiet = at(2) + TimeDelta::milliseconds(500);
        assert_eq!(replay.time(), quiet);
        assert!(
            state(&inbox, &sinks)
                .iter()
                .all(|update| update.6 == Some(quiet))
        );
        replay.seek(at(-1));
        assert!(
            state(&inbox, &sinks)
                .iter()
                .all(|update| update.0.is_empty()
                    && update.1.is_empty()
                    && update.2.is_none()
                    && update.3.is_none()
                    && update.4.is_none()
                    && update.5.is_empty())
        );

        let mut capture = RecordingWriter::new(Vec::new()).unwrap();
        assert_eq!(
            capture
                .capture([
                    Ok(events[0].clone()),
                    Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "capture stream failed"
                    )),
                ])
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(
            RecordingReader::new(capture.finish().unwrap().as_slice())
                .unwrap()
                .read()
                .unwrap()
                .is_some()
        );

        struct FailedRead;
        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "capture stream failed",
                ))
            }
        }
        assert_eq!(
            ReplayDriver::load(bytes.as_slice().chain(FailedRead), Vec::new())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn readouts_and_unsubscribe_do_not_wait_for_playback_wakers() {
        use std::sync::mpsc;
        let replay = Arc::new(
            ReplayDriver::new(vec![trade("A", 0, 0, 10.0)], vec![Instrument::new("A")]).unwrap(),
        );
        let inbox = Arc::new(Inbox::default());
        let sink = inbox.subscribe("A".into(), Timeframe::Min1.into(), 100, None);
        let id = sink.id;
        replay.subscribe(Subscription {
            id,
            symbol: "A".into(),
            timeframe: Timeframe::Min1,
            clock: Timeframe::Min1.into(),
            extended_hours: true,
            overnight_hours: true,
            adjusted: false,
            conversion: None,
            sink,
        });
        inbox.drain();
        let (woken, waking) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = Mutex::new(resume);
        inbox.set_waker(move || {
            woken.send(()).unwrap();
            resume.lock().unwrap().recv().unwrap();
        });
        let producer = replay.clone();
        let pushing = std::thread::spawn(move || producer.advance(Duration::ZERO).unwrap());
        waking.recv_timeout(Duration::from_secs(5)).unwrap();
        let (finished, finish) = mpsc::channel();
        let removing = std::thread::spawn(move || {
            let time = replay.time();
            replay.unsubscribe(id);
            finished.send(time).unwrap();
        });
        let result = finish.recv_timeout(Duration::from_secs(5));
        release.send(()).unwrap();
        pushing.join().unwrap();
        removing.join().unwrap();
        assert_eq!(
            result.unwrap(),
            at(0),
            "a UI readout or drop must not wait on its own waker"
        );
    }

    fn connect(driver: &ReplayDriver, clock: BarClock, hours: (bool, bool)) -> Arc<Inbox> {
        let inbox = Arc::new(Inbox::default());
        let sink = inbox.subscribe("A".into(), clock.clone(), 100, Some(1.0));
        driver.subscribe(Subscription {
            id: sink.id,
            symbol: "A".into(),
            timeframe: clock.timeframe().unwrap(),
            clock,
            extended_hours: hours.0,
            overnight_hours: hours.1,
            adjusted: false,
            conversion: None,
            sink,
        });
        inbox
    }

    fn drained_bars(inbox: &Inbox) -> (Vec<Bar>, Option<FeedError>) {
        let (_, update) = inbox.drain().updates.pop().unwrap();
        let bars = update.bars.into_values().map(|(bar, _)| bar).collect();
        (bars, update.error)
    }

    /// A January day of 2024 in UTC, five hours after the time in New York.
    fn utc(day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        chrono::NaiveDate::from_ymd_opt(2024, 1, day)
            .and_then(|date| date.and_hms_opt(hour, minute, second))
            .unwrap()
            .and_utc()
    }

    /// January weekdays in New York: regular hours from 09:30 to 16:00, extended hours around them.
    fn new_york(instrument: Instrument) -> (Instrument, TimezoneId, Session) {
        let zone = TimezoneId::fixed_offset(-5 * 3600).unwrap();
        let days = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        let hm = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let session = Session::new([SessionWindow::new(days, hm(9, 30), hm(16, 0))])
            .with_extended_windows([
                SessionWindow::new(days, hm(4, 0), hm(9, 30)),
                SessionWindow::new(days, hm(16, 0), hm(20, 0)),
            ]);
        let mut instrument = instrument.with_tick_size(1.0);
        instrument.time_zone = Some(zone.clone());
        instrument.session = Some(session.clone());
        (instrument, zone, session)
    }

    fn fill(time: DateTime<Utc>, sequence: u64, price: f64) -> ReplayEvent {
        ReplayEvent::new(
            "A",
            time,
            sequence,
            MarketEvent::Trade(Tick::new(time, price, 1.0, None).with_id(sequence)),
        )
    }

    /// The subscription's hours select executions; the book follows every event.
    #[test]
    fn a_subscription_receives_the_executions_of_the_hours_it_selected() {
        let (mut instrument, zone, session) = new_york(Instrument::new("A"));
        let days = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        let hm = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let session =
            session.with_overnight_windows([SessionWindow::new(days, hm(20, 0), hm(4, 0))]);
        instrument.session = Some(session.clone());
        // Tuesday 2024-01-02: a pre-market order and fills from 08:00, a regular fill at 09:31.
        let execution = utc(2, 13, 0, 30);
        let events = vec![
            fill(utc(2, 8, 0, 0), 4, 45.0),
            ReplayEvent::new(
                "A",
                utc(2, 12, 59, 0),
                0,
                MarketEvent::OrderSnapshot {
                    sequence: 0,
                    orders: vec![RestingOrder::new(7, OrderSide::Buy, 40.0, 5.0)],
                },
            ),
            fill(utc(2, 13, 0, 0), 1, 50.0),
            ReplayEvent::new(
                "A",
                execution,
                2,
                MarketEvent::Order {
                    sequence: 1,
                    event: OrderEvent::Execute {
                        id: 7,
                        size: 2.0,
                        trade: Some(
                            Tick::new(execution, 40.0, 2.0, Some(OrderSide::Sell)).with_id(2),
                        ),
                    },
                },
            ),
            fill(utc(2, 14, 31, 0), 3, 100.0),
        ];
        let regular = (utc(2, 14, 31, 0), 100.0, 1.0);
        let overnight = (utc(2, 8, 0, 0), 45.0, 1.0);
        let pre = (utc(2, 13, 0, 0), 40.0, 3.0);
        for (hours, expected) in [
            ((false, false), vec![regular]),
            ((true, false), vec![pre, regular]),
            ((true, true), vec![overnight, pre, regular]),
            ((false, true), vec![regular]),
        ] {
            let driver = ReplayDriver::new(events.clone(), vec![instrument.clone()]).unwrap();
            let clock = BarClock::new(Timeframe::Min1).with_session_hours(
                zone.clone(),
                session.clone(),
                hours.0,
                hours.1,
            );
            let inbox = connect(&driver, clock, hours);
            driver.seek(utc(2, 14, 31, 30));
            let (_, update) = inbox.drain().updates.pop().unwrap();
            let executed: Vec<_> = (update.bars.values())
                .filter(|(bar, _)| bar.volume > 0.0)
                .map(|(bar, _)| (bar.time, bar.close, bar.volume))
                .collect();
            assert_eq!(executed, expected, "hours {hours:?}");
            assert_eq!(
                update.trades.iter().count(),
                expected.len() + usize::from(hours.0),
                "held executions, hours {hours:?}"
            );
            let book = update.depth.expect("the order book");
            assert_eq!(book.bids[0].size, 3.0, "hours {hours:?}");
        }
    }

    /// The candles shown must not depend on how the position was reached.
    #[test]
    fn a_seek_and_playback_at_any_speed_build_the_same_flat_candles() {
        let flat = |at_time, close| Bar::new(at_time, close, close, close, close, 0.0);
        let traded = |at_time, close| Bar::new(at_time, close, close, close, close, 1.0);
        let (instrument, zone, session) = new_york(Instrument::new("A"));
        let clock = BarClock::new(Timeframe::Min1);
        let session_clock = clock.clone().with_session(zone, session, false);
        for (events, instrument, clock, position, frames, expected) in [
            // Around the clock: minutes 1 and 2 have no execution.
            (
                vec![trade("A", 10, 0, 10.0), trade("A", 190, 1, 12.0)],
                Instrument::new("A").with_tick_size(1.0),
                clock,
                at(210),
                &[1, 7, 65, 200][..],
                vec![
                    traded(at(0), 10.0),
                    flat(at(60), 10.0),
                    flat(at(120), 10.0),
                    traded(at(180), 12.0),
                ],
            ),
            // Friday 15:58 and Monday 09:31 in New York: the slots of the closed market have none.
            (
                vec![
                    fill(utc(5, 20, 58, 10), 0, 10.0),
                    fill(utc(8, 14, 31, 10), 1, 12.0),
                ],
                instrument,
                session_clock,
                utc(8, 14, 32, 30),
                &[60, 3 * 86_400][..],
                vec![
                    traded(utc(5, 20, 58, 0), 10.0),
                    flat(utc(5, 20, 59, 0), 10.0),
                    flat(utc(8, 14, 30, 0), 10.0),
                    traded(utc(8, 14, 31, 0), 12.0),
                    flat(utc(8, 14, 32, 0), 12.0),
                ],
            ),
        ] {
            let driver = || ReplayDriver::new(events.clone(), vec![instrument.clone()]).unwrap();
            for &seconds in frames {
                let played = driver();
                let inbox = connect(&played, clock.clone(), (false, false));
                played.advance(Duration::ZERO).unwrap();
                while played.time() < position {
                    let left = (position - played.time()).to_std().unwrap();
                    let frame = Duration::from_secs(seconds).min(left);
                    played.advance(frame).unwrap();
                }
                let (bars, _) = drained_bars(&inbox);
                assert_eq!(bars, expected, "{seconds} seconds per frame");
            }
            let sought = driver();
            let inbox = connect(&sought, clock.clone(), (false, false));
            sought.seek(position);
            assert_eq!(drained_bars(&inbox).0, expected, "sought");
        }
    }

    /// A rebuild is finite and its bars are drained whole, also after a frame that runs first.
    #[test]
    fn a_seek_rebuilds_more_bars_than_the_pending_limit() {
        let count = 100_001;
        for timeframe in [Timeframe::Sec1, Timeframe::Ticks(std::num::NonZeroU64::MIN)] {
            let events = (0..=count).map(|s| trade("A", s, s as u64, 10.0)).collect();
            let driver =
                ReplayDriver::new(events, vec![Instrument::new("A").with_tick_size(1.0)]).unwrap();
            let inbox = connect(&driver, timeframe.into(), (true, false));
            inbox.drain();
            driver.seek(at(count - 1));
            driver.advance(Duration::from_secs(1)).unwrap();
            let (bars, error) = drained_bars(&inbox);
            assert_eq!(
                (bars.len(), bars.first().map(|bar| bar.time), error),
                (count as usize + 1, Some(at(0)), None),
                "{timeframe:?}"
            );
        }
    }

    /// A seek from a checkpoint shows what a seek from the first event shows, and pushes only
    /// the events after the checkpoint.
    #[cfg(any(feature = "widget", feature = "alert-engine"))]
    #[test]
    fn a_seek_resumes_from_the_latest_checkpoint_before_it() {
        use super::super::{DepthHistoryConfig, OrderFlowInput, OrderFlowKind};
        let at_ms = |i: usize| DateTime::from_timestamp_millis(i as i64).unwrap();
        let level = |price, size| OrderBookLevel {
            price,
            size,
            order_cnt: None,
        };
        let book = |i, bids, asks| OrderBook {
            ts: at_ms(i),
            symbol: "A".into(),
            bids,
            asks,
        };
        // A snapshot each 1,000 events, a delta 500 after it, a quote each 10 and trades between.
        let events: Vec<_> = (0..10_000)
            .map(|i| {
                let sequence = 2 * (i / 1000) as u64;
                let event = match (i % 1000, i % 10) {
                    (0, _) => MarketEvent::DepthSnapshot {
                        sequence,
                        book: book(
                            i,
                            vec![level(99.0, (i / 1000 + 1) as f64)],
                            vec![level(101.0, 1.0)],
                        ),
                    },
                    (500, _) => MarketEvent::DepthDelta {
                        sequence: sequence + 1,
                        book: book(i, vec![level(99.0, 0.5)], vec![]),
                    },
                    (_, 5) => MarketEvent::Quote(Level1Quote {
                        ts: at_ms(i),
                        symbol: "A".into(),
                        bid: 99.0,
                        ask: 101.0,
                        bid_size: 1.0,
                        ask_size: 1.0,
                    }),
                    _ => MarketEvent::Trade(
                        Tick::new(at_ms(i), 100.0, 1.0, Some(OrderSide::Buy)).with_id(i as u64),
                    ),
                };
                ReplayEvent::new("A", at_ms(i), i as u64, event)
            })
            .collect();
        let timeframe = Timeframe::Volume(std::num::NonZeroU64::new(5).unwrap());
        let connect = |budget| {
            let driver = ReplayDriver::new(
                events.clone(),
                vec![Instrument::new("A").with_tick_size(1.0)],
            )
            .unwrap();
            driver.set_checkpoint_budget(budget);
            let inbox = Arc::new(Inbox::default());
            let sink = inbox.subscribe("A".into(), timeframe.into(), 100_000, Some(1.0));
            inbox.sample_depth(sink.id, Some(DepthHistoryConfig::default()));
            let input = OrderFlowInput::new(OrderFlowKind::SideVolume);
            inbox.study_inputs(sink.id, vec![input.clone()]);
            driver.subscribe(Subscription {
                id: sink.id,
                symbol: "A".into(),
                timeframe,
                clock: timeframe.into(),
                extended_hours: true,
                overnight_hours: true,
                adjusted: false,
                conversion: None,
                sink: sink.clone(),
            });
            inbox.drain();
            (driver, inbox, sink, input)
        };
        let shown = |inbox: &Inbox, input: &OrderFlowInput| {
            let (_, update) = inbox.drain().updates.pop().unwrap();
            let bars: Vec<_> = update.bars.into_values().map(|(bar, _)| bar).collect();
            let trades: Vec<_> = update.trades.iter().cloned().collect();
            let columns: Vec<_> = update.replay_depth.unwrap().columns().cloned().collect();
            (
                bars,
                trades,
                update.depth,
                columns,
                update.quote,
                input.values(),
            )
        };
        let (driver, inbox, sink, input) = connect(usize::MAX);
        let (reference, reference_inbox, _, reference_input) = connect(0);
        let stats = |checkpoints, seek_events, seek_resumed| {
            let stats = driver.checkpoint_stats();
            assert_eq!(
                (stats.checkpoints, stats.seek_events, stats.seek_resumed),
                (checkpoints, seek_events, seek_resumed)
            );
            stats
        };
        // Checkpoints after the 4,096th and 8,192nd events: one symbol, so at those cursors.
        driver.seek(at_ms(9999));
        inbox.drain();
        stats(2, 10_000, 0);
        driver.seek(at_ms(6999));
        stats(2, 7000 - 4096, 1);
        reference.seek(at_ms(6999));
        let resumed = shown(&inbox, &input);
        assert!(resumed == shown(&reference_inbox, &reference_input));
        let (bars, trades, depth, columns, quote, values) = resumed;
        // 7 snapshots, 7 deltas and 700 quotes leave 6,286 trades: 1,257 full bars and one of 1.
        assert_eq!((bars.len(), bars.last().unwrap().volume), (1258, 1.0));
        assert_eq!((trades.len(), values.len()), (6286, 1258));
        assert_eq!(values.values().last(), Some(&[1.0, 0.0, 1.0]));
        assert_eq!(depth.unwrap().bids[0].size, 0.5);
        assert_eq!(quote.unwrap().ts, at_ms(6995));
        assert!(!columns.is_empty());
        // Another depth history: the checkpoints no longer apply and new ones replace them.
        let config = DepthHistoryConfig {
            cadence: TimeDelta::seconds(2),
            ..Default::default()
        };
        inbox.sample_depth(sink.id, Some(config));
        driver.seek(at_ms(9999));
        let held = stats(2, 10_000, 0);
        // Thinning keeps every other checkpoint: the one after 8,192 events.
        driver.set_checkpoint_budget(held.bytes - 1);
        stats(1, 10_000, 0);
        driver.seek(at_ms(6999));
        stats(1, 7000, 0);
        driver.seek(at_ms(9999));
        stats(1, 10_000 - 8192, 1);
        driver.set_checkpoint_budget(0);
        assert_eq!((stats(0, 1808, 1).bytes), 0);
    }
}
