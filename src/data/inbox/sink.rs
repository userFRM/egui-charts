//! The producer side of the inbox: the sink a feed pushes through and the folding of ticks, trades
//! and books into what the chart drains.

use super::{Inbox, Live, TakenIds, Updates};
use crate::data::depth::{Book, Lost};
use crate::data::depth_history::Sampler;
use crate::data::merge::{Origin, fold, valid};
use crate::data::trades::{self, Trades};
use crate::data::{
    FeedError, FeedStatus, OrderEvent, OrderQueue, RestingOrder, SubscriptionId, ViewId,
};
use crate::model::{Bar, BarClock, Level1Quote, OrderBook, OrderBookLevel, Placement, Tick};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::btree_map::Entry;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum undrained bar slots per live subscription, independent of raw trade retention.
const MAX_PENDING_BARS: usize = 100_000;

/// Undrained bars past which a replay opens no more flat candles: a recording with a wrong
/// timestamp must not fill the memory with quiet slots. Its executions still arrive.
const MAX_QUIET_BARS: usize = 2_000_000;

/// Rebuilds bars from chronological executions using the live sink's aggregation rules.
/// Count intervals start at the first accepted trade in `trades`; retain that grouping anchor
/// when joining history to live data. Duplicate ids are ignored. Invalid or late trades and
/// overflowing volumes return an error. Periods without executions are omitted.
///
/// ```
/// use egui_charts::data::aggregate_trades;
/// use egui_charts::model::Tick;
/// use chrono::Utc;
/// let trades = vec![Tick::new(Utc::now(), 100.0, 2.0, None)];
/// let bars = aggregate_trades(&trades, "10t".parse::<egui_charts::model::Timeframe>().unwrap()).unwrap();
/// assert_eq!(bars[0].volume, 2.0);
/// ```
pub fn aggregate_trades(
    trades: &[Tick],
    clock: impl Into<BarClock>,
) -> Result<Vec<Bar>, FeedError> {
    aggregate_trades_with_tick_size(trades, clock, None)
}

/// Rebuilds trade bars as `aggregate_trades` does, with an instrument tick size for range bars.
/// The tick size must be positive and finite for a range interval.
pub fn aggregate_trades_with_tick_size(
    trades: &[Tick],
    clock: impl Into<BarClock>,
    tick_size: Option<f64>,
) -> Result<Vec<Bar>, FeedError> {
    let Some(last) = trades.last() else {
        return Ok(Vec::new());
    };
    let clock: BarClock = clock.into();
    if matches!(clock.timeframe(), Some(crate::model::Timeframe::Range(_)))
        && !tick_size.is_some_and(|size| size.is_finite() && size > 0.0)
    {
        return Err(FeedError::InvalidData(format!(
            "a range interval needs a finite tick size above zero, got {tick_size:?}"
        )));
    }
    let inbox = Arc::new(Inbox::default());
    let sink = inbox.subscribe(String::new(), clock, trades.len(), tick_size);
    sink.set_server_time(last.ts);
    {
        // A finite historical batch owns its output; only live pushes need the pending limit.
        let mut state = inbox.state();
        let live = state
            .subscriptions
            .get_mut(&sink.id)
            .expect("active subscription");
        let system = Utc::now();
        for (at, trade) in trades.iter().enumerate() {
            let (rejected, late) = (live.updates.rejected, live.updates.late_ticks);
            live.tick(trade.clone(), system);
            let reason = if live.updates.late_ticks > late {
                "is out of time order".to_owned()
            } else if live.updates.rejected == rejected {
                continue;
            } else if !trade.price.is_finite() {
                return Err(FeedError::InvalidData(format!(
                    "trade {at} price must be finite, got {:?}",
                    trade.price
                )));
            } else if !trade.size.is_finite() || trade.size < 0.0 {
                return Err(FeedError::InvalidData(format!(
                    "trade {at} size must be finite and at least 0, got {:?}",
                    trade.size
                )));
            } else if trade.ts > last.ts {
                format!("is later than the last trade, at {}", last.ts)
            } else {
                "does not fold into the bars of the interval".to_owned()
            };
            return Err(FeedError::InvalidData(format!(
                "trade {at} at {} {reason}",
                trade.ts
            )));
        }
    }
    let (_, updates) = inbox.drain().updates.pop().expect("active subscription");
    Ok(updates.bars.into_values().map(|(bar, _)| bar).collect())
}

impl Inbox {
    /// A sink for a new subscription, whose ticks fold into bars of `clock` and wait in a store of
    /// `trade_capacity`, and whose book keys prices by integer ticks of `tick_size`.
    pub(crate) fn subscribe(
        self: &Arc<Self>,
        symbol: String,
        clock: BarClock,
        trade_capacity: usize,
        tick_size: Option<f64>,
    ) -> Sink {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = SubscriptionId(NEXT.fetch_add(1, Ordering::Relaxed));
        let live = Live {
            #[cfg(feature = "widget")]
            non_trade: false,
            symbol,
            clock,
            placement: Placement::default(),
            forming: None,
            offset: TimeDelta::zero(),
            count_bar: None,
            delta: 0.0,
            event_closed: false,
            last_trade: None,
            last_close: None,
            empty: false,
            book: Book::new(tick_size),
            orders: None,
            orders_changed: false,
            tick_size,
            sampler: None,
            study_inputs: Vec::new(),
            taken: TakenIds {
                order: VecDeque::new(),
                ids: HashSet::new(),
                capacity: trade_capacity,
            },
            rebuilt_bars: 0,
            rebuild_clean: false,
            queued_from: Some(TradeBars::default()),
            updates: Updates::new(Trades::new(trade_capacity)),
        };
        let mut state = self.state();
        state.subscriptions.insert(id, live);
        state.changed();
        Sink {
            inbox: Arc::clone(self),
            id,
        }
    }
}

/// Live updates for one subscription. Cheap to clone and usable from any thread; pushes never
/// wait for the chart to catch up.
///
/// ```
/// use chrono::Utc;
/// use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply, Subscription};
/// use egui_charts::model::{OrderBook, OrderBookLevel, Tick, OrderSide};
///
/// struct Exchange;
///
/// impl Datafeed for Exchange {
///     fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
///         reply.send(Ok(HistoryPage::default()));
///     }
///
///     /// A real feed pushes from its connection's thread or task.
///     fn subscribe(&self, subscription: Subscription) {
///         let sink = subscription.sink;
///         let level = |price, size| OrderBookLevel { price, size, order_cnt: None };
///         let symbol = subscription.symbol;
///         let book = |bids, asks| OrderBook { ts: Utc::now(), symbol: symbol.clone(), bids, asks };
///
///         sink.push_depth_snapshot(7, book(vec![level(99.75, 3.0)], vec![level(100.0, 2.0)]));
///         let side = Some(OrderSide::Buy);
///         sink.push_tick(Tick::new(Utc::now(), 100.0, 2.0, side).with_id(41_207));
///         // The buy took the whole offer at 100.
///         sink.push_depth_delta(8, &book(vec![], vec![level(100.0, 0.0)]));
///     }
/// }
/// ```
///
/// Pending bars are capped at 100,000 slots independently of raw trades. Overflow discards
/// the oldest slots and asks the chart to load the history again, as
/// [`Self::reload_history`] does.
#[derive(Clone)]
pub struct Sink {
    pub(super) inbox: Arc<Inbox>,
    pub(crate) id: SubscriptionId,
}

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Sink {
    /// Identity of the chart feed attachment this sink belongs to. It matches the
    /// [`Reply::view_id`](super::Reply::view_id) of that attachment's history requests, but it survives a symbol or
    /// interval change, so compare the subscription's symbol and interval too. See [`ViewId`].
    pub fn view_id(&self) -> ViewId {
        self.inbox.view_id()
    }

    /// Starts a new replay position on this subscription. The next chart drain clears prior
    /// bars, trades, depth, quote and sampled history before applying subsequent pushes. Resets
    /// trade ids and partial event bars too, so rewinding cannot double-count or retain future
    /// state. Hosts coordinate outstanding history replies and call this on every symbol's sink
    /// before dispatching `ReplayClock::seek`. Keep using the same subscription and sampler grid.
    pub fn reset_replay(&self, time: DateTime<Utc>) {
        self.update(|live| {
            #[cfg(feature = "widget")]
            {
                live.non_trade = false;
            }
            live.forming = None;
            live.count_bar = None;
            live.delta = 0.0;
            live.event_closed = false;
            live.last_trade = None;
            live.last_close = None;
            live.empty = false;
            live.offset = time - Utc::now();
            live.book = Book::new(live.tick_size);
            live.orders = None;
            live.orders_changed = true;
            live.sampler = live.sampler.take().map(|s| Sampler::new(s.config));
            live.taken.order.clear();
            live.taken.ids.clear();
            live.updates = Updates::new(live.updates.trades.empty());
            live.updates.reset = true;
            live.queued_from = Some(TradeBars::default());
            live.updates.replay_depth = live.sampler.as_ref().map(|sampler| {
                crate::data::DepthHistory::new(sampler.config.clone())
                    .expect("existing depth history configuration")
            });
            for input in &live.study_inputs {
                input.clear();
            }
        });
    }

    /// Starts a replay position that is rebuilt before the chart can drain: a rebuild is finite,
    /// so its bars do not count against the pending limit. Ended by [`Self::finish_rebuild`].
    pub(crate) fn start_rebuild(&self, time: DateTime<Utc>) {
        self.reset_replay(time);
        self.update(|live| {
            live.rebuilt_bars = usize::MAX;
            live.rebuild_clean = true;
        });
    }

    /// Keeps the rebuilt bars out of the pending limit until the chart drains them, and puts
    /// pushes after them back under it: frames may run before that drain.
    pub(crate) fn finish_rebuild(&self) {
        self.update(|live| live.rebuilt_bars = live.updates.bars.len());
    }

    /// Opens the flat candles a live feed's regular heartbeats would have opened in the slots
    /// after the newest one and before that of `now`. A replay calls this as its clock jumps,
    /// so its candles do not depend on where its frames land; a live heartbeat opens only its
    /// own slot, since a stream that was away cannot tell a quiet market from a lost connection.
    pub(crate) fn open_quiet_slots(&self, now: DateTime<Utc>) {
        self.push(|live| live.open_quiet_slots(now));
    }

    /// [`Self::advance_time`] for a replay frame that stayed at `now`: the slot of `now` was
    /// settled when the replay got there, and finding it again allocates on a clock with a
    /// session.
    pub(crate) fn hold_time(&self, now: DateTime<Utc>) {
        self.push(|live| {
            let sampled = live.sample_book(now);
            if live
                .clock
                .timeframe()
                .is_none_or(|tf| tf.duration_ms() <= 0)
            {
                return sampled;
            }
            live.updates.time = live.updates.time.max(Some(now));
            sampled || !live.study_inputs.is_empty()
        });
    }

    /// A bar of the subscribed timeframe, stamped with its open or any instant inside it:
    /// replaces the bar it shares a slot with, appends a newer one, corrects an older one. A bar
    /// of a day or longer is stamped inside its calendar period, as [`HistoryPage::bars`] describes. A
    /// bar stamped too far ahead of the feed's current time is rejected, as
    /// [`Sink::set_server_time`] describes.
    ///
    /// [`HistoryPage::bars`]: crate::data::HistoryPage::bars
    pub fn push_bar(&self, bar: Bar) {
        let system = Utc::now();
        self.update(|live| {
            let slot = live.clock.bar_open(bar.time);
            if !valid(&bar) || live.ahead(slot, system) {
                live.updates.rejected += 1;
                return;
            }
            live.note_non_trade();
            let regroups = live.clock.timeframe().is_some_and(|tf| tf.is_trade_based())
                && live.forming.is_none_or(|last| slot >= last);
            if regroups {
                live.count_bar = None;
                live.event_closed = false;
                live.delta = 0.0;
                live.last_trade = Some(slot);
                for input in &live.study_inputs {
                    input.set_trade_bar(slot);
                }
            }
            if live.forming.is_none_or(|last| slot >= last) {
                if !bar.is_whitespace() {
                    live.last_close = Some(bar.close);
                }
                live.empty = false;
            }
            live.forming = live.forming.max(Some(slot));
            if regroups {
                // Executions queued before the bar were grouped apart from those after it.
                let idle = live.queued().next().is_none();
                live.queued_from = idle.then(|| live.grouping());
            }
            live.updates.bars.insert(slot, (bar, Origin::Live));
        });
    }

    /// A trade, folded into the bar of its slot and kept for order flow, the oldest trades making
    /// room for new ones. On a daily or longer clock with a session its slot is the bar of its
    /// trading date, as `data::resample_with_session` dates history. Its size is added to that
    /// bar's volume, also when the bar came from a history page. Trades that arrive before
    /// history extend only the page's newest bar, which must count only trades the stream did not
    /// send, or the feed must hold those trades until the page is answered. Completed page bars
    /// replace bars built from ticks. A feed that cannot tell pushes bars instead. Trades older
    /// than the last accepted execution or forming bar are dropped, and so is a trade whose id is
    /// among those of the last trades the subscription folded, as many as its trade store holds.
    /// A trade stamped too far ahead of the feed's current time is rejected, as
    /// [`Sink::set_server_time`] describes.
    /// Repeated ids can complete missing aggressor and resting order ids without adding volume.
    ///
    /// Trade-based intervals start at the first accepted execution of the subscription. Replay the
    /// retained executions on resubscription to rebuild a partial bar. Count bars use the first
    /// trade's time; if that would duplicate a bar time, it advances by one nanosecond. Original
    /// execution times remain unchanged. Volume and delta fills split exactly at the threshold;
    /// range bars need the instrument tick size and close at the first real fill reaching it.
    /// A fill producing more than 100,000 bars is rejected atomically. A pushed trade-based bar must be complete: the next trade
    /// starts a fresh bar. History pages should contain complete trade-based bars only.
    pub fn push_tick(&self, tick: Tick) {
        let system = Utc::now();
        self.update(|live| live.tick(tick, system));
    }

    /// Advances a time-based stream through `now`, opening an empty forming candle at the
    /// current clock boundary when there has been no execution. Empty candles have zero volume
    /// and carry the close of the newest bar before them that is not whitespace, whether this
    /// stream or a history page delivered it, before or after the heartbeat; their first trade
    /// sets the real open, high and low. Count bars never advance without trades. A clock with a
    /// session opens a candle only inside the windows the subscription selected: a heartbeat
    /// outside them only advances the stream's time, and the first one inside the next session
    /// opens that session's slot at the last close. Call from a trusted feed heartbeat, after
    /// seeding a bar or execution; invalid or future clock values obey the same rule as trade
    /// timestamps. Heartbeats also close due depth-history periods, including on count intervals.
    pub fn advance_time(&self, now: DateTime<Utc>) {
        let system = Utc::now();
        self.push(|live| {
            let sampled = live.sample_book(now);
            if live
                .clock
                .timeframe()
                .is_none_or(|tf| tf.duration_ms() <= 0)
            {
                return sampled;
            }
            let open = live.placement.open(&live.clock, now);
            if live.ahead(open, system) {
                return false;
            }
            live.updates.time = live.updates.time.max(Some(now));
            let Some(close) = live.last_close else {
                return sampled || !live.study_inputs.is_empty();
            };
            if !live.clock.is_open(now) || live.forming.is_none_or(|last| open <= last) {
                return sampled || !live.study_inputs.is_empty();
            }
            live.open_empty(open, close);
            live.bound_bars();
            true
        });
    }

    /// The whole order book, numbered `sequence`, at most 10,000 levels per side: a deeper book is
    /// rejected. It replaces the book; the next delta carries `sequence + 1`. Levels are keyed by
    /// the nearest integer tick of the instrument's [`tick_size`](crate::model::Instrument::tick_size),
    /// when it has one, so prices that differ by a rounding error are one level and the latest
    /// size pushed for it holds. A crossed book is kept as pushed.
    pub fn push_depth_snapshot(&self, sequence: u64, book: OrderBook) {
        self.update(|live| {
            live.depth(book.ts, None, |depth| depth.snapshot(sequence, book));
        });
    }

    /// The levels that changed since the update numbered `sequence - 1`, each with its new size; a
    /// size of 0 removes the level. The `symbol` of `changes` is ignored. Taken by reference, so a
    /// feed can clear and refill one `OrderBook` for every delta instead of allocating its levels
    /// per message. Changes are sorted by price and merged in one pass, with the last entry for
    /// each price winning. A delta numbered at or below the last one applied is ignored. After a
    /// gap, before the first snapshot, or when a side would exceed 10,000 levels, the book is
    /// cleared and the chart calls [`Datafeed::request_depth_snapshot`] once; a snapshot pushed
    /// before the chart sees the loss cancels the call. Keep pushing deltas while the snapshot is
    /// fetched: those pushed while the book waits are held, the oldest dropped beyond 10,000
    /// levels in all, and the snapshot applies the ones numbered above its own sequence.
    ///
    /// [`Datafeed::request_depth_snapshot`]: crate::data::Datafeed::request_depth_snapshot
    pub fn push_depth_delta(&self, sequence: u64, changes: &OrderBook) {
        self.update(|live| {
            let levels = [&changes.bids[..], &changes.asks[..]];
            live.depth(changes.ts, Some(levels), |depth| {
                depth.delta(sequence, changes)
            });
        });
    }

    /// Replaces the per-order book, at most 10,000 orders per side, listed in queue order.
    /// The next event has `sequence + 1`; events buffered during resync above the snapshot's
    /// sequence apply afterwards. Gaps and invalid events clear both books and ask the feed for
    /// a new snapshot once through `Datafeed::request_depth_snapshot`. Use either order events
    /// or aggregated deltas for a subscription; an aggregated push discards the order queues.
    pub fn push_order_snapshot(
        &self,
        sequence: u64,
        time: DateTime<Utc>,
        orders: Vec<RestingOrder>,
    ) {
        self.update(|live| {
            live.sample_book(time);
            let book = live
                .orders
                .get_or_insert_with(|| OrderQueue::new(live.tick_size));
            let result = book.set_snapshot(sequence, time, orders);
            let trades = book.take_executions();
            live.sync_orders(time, result, None);
            for trade in trades {
                live.tick(trade, Utc::now());
            }
        });
    }

    /// Applies one order event with consecutive sequencing. Repeated sequences are ignored;
    /// while waiting for a snapshot at most 10,000 consecutive events are kept. Unknown cancels,
    /// duplicate adds, invalid sizes and oversized executions lose the book. An execution's
    /// optional trade enters the raw trade store and carries the resting order id it filled.
    pub fn push_order_event(&self, sequence: u64, time: DateTime<Utc>, event: OrderEvent) {
        self.update(|live| {
            live.sample_book(time);
            let book = live
                .orders
                .get_or_insert_with(|| OrderQueue::new(live.tick_size));
            let id = match &event {
                OrderEvent::Add(order) => order.id,
                OrderEvent::Modify { id, .. }
                | OrderEvent::Cancel { id }
                | OrderEvent::Execute { id, .. } => *id,
            };
            let result = book.event(sequence, time, event);
            let trades = book.take_executions();
            live.sync_orders(time, result, Some(id));
            for trade in trades {
                live.tick(trade, Utc::now());
            }
        });
    }

    /// Latest best bid and ask. Bursts coalesce to the newest timestamp (last arrival on a tie).
    /// Non-finite prices and negative or non-finite sizes are rejected without replacing the
    /// pending quote. A crossed quote, its bid above its ask, is kept, as the top of a crossed
    /// book (see [`OrderBook::is_crossed`]). Times obey the feed-clock rule of [`Self::set_server_time`].
    /// The subscription supplies the instrument identity; the
    /// sink ignores a quote whose symbol differs from its subscribed symbol.
    pub fn push_quote(&self, quote: Level1Quote) {
        let system = Utc::now();
        self.update(|live| {
            if quote.symbol != live.symbol {
                return;
            }
            let open = live.placement.open(&live.clock, quote.ts);
            if !quote.bid.is_finite()
                || !quote.ask.is_finite()
                || !quote.bid_size.is_finite()
                || !quote.ask_size.is_finite()
                || quote.bid_size < 0.0
                || quote.ask_size < 0.0
                || live.ahead(open, system)
            {
                live.updates.error =
                    Some(FeedError::InvalidData("invalid best bid/ask quote".into()));
            } else if live
                .updates
                .quote
                .as_ref()
                .is_none_or(|old| quote.ts >= old.ts)
            {
                live.note_non_trade();
                if let Some(tick) = live.tick_size {
                    for input in &live.study_inputs {
                        input.push_quote(&live.clock, &quote, tick);
                    }
                }
                live.updates.quote = Some(quote);
            }
        });
    }

    /// The feed's current time, from a clock other than the times it pushes, such as its server's
    /// heartbeat or time message: reporting the time of the trade or bar about to be pushed would
    /// let a wrong time through. The time runs on with the system clock until the next call; until
    /// the first, the system clock stands in.
    ///
    /// A bar or trade is rejected when its slot opens more than one slot after the slot of this
    /// time and more than a minute after this time, or more than two weeks for bars of a day or
    /// longer, which a feed stamps on their trading date. A time in the wrong unit, such as
    /// milliseconds read as seconds, therefore cannot make every later trade late, while a system
    /// clock a few seconds slow rejects nothing. A replay or simulation calls this before its first
    /// push, whenever its clock jumps, and at least once per bar while its clock runs at another
    /// speed.
    pub fn set_server_time(&self, now: DateTime<Utc>) {
        let offset = now - Utc::now();
        // Not a push: the chart shows nothing new, so it is not woken.
        let mut state = self.inbox.state();
        if let Some(live) = state.subscriptions.get_mut(&self.id) {
            live.offset = offset;
            state.changed();
        }
    }

    /// The connection status. The latest one wins.
    pub fn set_status(&self, status: FeedStatus) {
        self.update(|live| live.updates.status = Some(status));
    }

    /// An error of the live stream. The latest one wins.
    pub fn report_error(&self, error: FeedError) {
        self.update(|live| live.updates.error = Some(error));
    }

    /// Notifies the host that its symbol search catalog should be refreshed. Coalesces within
    /// a frame; the chart exposes arrivals through `FeedState::symbol_catalog_revision`.
    pub fn symbols_changed(&self) {
        self.update(|live| live.updates.symbols_changed = true);
    }

    /// Asks the chart to discard this subscription's history and load it again when the feed
    /// discovers missing or incorrect bars, such as after a stream gap it cannot fill. On its
    /// next frame the chart ends this subscription, discards all pushes since its last read,
    /// including those after this call, requests the latest history page and subscribes with a
    /// new sink, as `Chart::reload_feed` does for the chart's own series. A study's history of
    /// another symbol or interval and an `AlertFeed` reload the same way.
    ///
    /// Repeated calls before a read make one reload; calling on every new subscription causes
    /// repeated reloads. A later [`Self::reset_replay`] before the read cancels this request
    /// along with the data it discards. Ignored once the subscription ends.
    ///
    /// ```
    /// use egui_charts::data::SinkReader;
    /// use egui_charts::model::Timeframe;
    ///
    /// let (reader, sink) = SinkReader::new("ES", Timeframe::Min1, None);
    /// sink.reload_history();
    /// sink.reload_history();
    /// assert!(reader.take().reload);
    /// assert!(!reader.take().reload);
    /// ```
    pub fn reload_history(&self) {
        self.update(|live| live.updates.reload = true);
    }

    /// False once the subscription ended. Pushes are ignored from then on.
    pub fn is_active(&self) -> bool {
        self.inbox.state().subscriptions.contains_key(&self.id)
    }

    pub(super) fn update(&self, update: impl FnOnce(&mut Live)) {
        self.push(|live| {
            update(live);
            live.bound_bars();
            true
        });
    }

    fn push(&self, update: impl FnOnce(&mut Live) -> bool) {
        self.inbox.push(|state| {
            let Some(live) = state.subscriptions.get_mut(&self.id) else {
                return false;
            };
            let wake = update(live);
            if !wake && !state.woken {
                // A heartbeat that need not wake the chart still invalidates its prior plan.
                state.changed();
            }
            wake
        });
    }
}

impl TakenIds {
    fn insert(&mut self, id: u64) {
        if self.ids.insert(id) {
            self.order.push_back(id);
            if self.order.len() > self.capacity
                && let Some(oldest) = self.order.pop_front()
            {
                self.ids.remove(&oldest);
            }
        }
    }
}

/// The part of `remaining` that fills a bar up to `room`. A fill that reaches the room within
/// the rounding of its sum (see [`crate::data::footprint::meets_threshold`]) takes all of
/// itself, so the bar closes on it and the next execution opens the next bar whole.
fn fill_to(remaining: f64, room: f64, limit: f64) -> f64 {
    if remaining <= room + limit * 1e-9 {
        remaining
    } else {
        room
    }
}

/// Exact execution allocations shared by chart bars and standalone stream inputs.
#[derive(Clone, Debug, Default)]
pub(crate) struct TradeBars {
    pub(crate) forming: Option<DateTime<Utc>>,
    current: Option<(Bar, u64)>,
    delta: f64,
    pub(in crate::data) closed: bool,
    last: Option<DateTime<Utc>>,
}

impl TradeBars {
    /// The grouping can be copied without retaining or allocating host data.
    #[cfg(feature = "widget")]
    pub(crate) fn is_plain(&self) -> bool {
        self.current
            .as_ref()
            .is_none_or(|(bar, _)| bar.colors.is_none() && bar.payload.is_none())
    }

    pub(crate) fn push(
        &mut self,
        timeframe: crate::model::Timeframe,
        tick: &Tick,
        tick_size: Option<f64>,
    ) -> Result<Vec<(Bar, f64)>, ()> {
        use crate::model::{OrderSide, Timeframe};
        if self.last.is_some_and(|last| tick.ts < last) {
            return Err(());
        }
        let mut forming = self.forming;
        let mut current = self.current.clone();
        let (mut delta, mut closed) = (self.delta, self.closed);
        let mut remaining = tick.size;
        let mut bars = Vec::new();
        loop {
            if bars.len() == 100_000 {
                return Err(());
            }
            let starts = closed || current.is_none();
            let (old, count) = if starts {
                let time = match forming.filter(|last| *last >= tick.ts) {
                    Some(last) => last
                        .checked_add_signed(TimeDelta::nanoseconds(1))
                        .ok_or(())?,
                    None => tick.ts,
                };
                delta = 0.0;
                (
                    Bar::new(time, tick.price, tick.price, tick.price, tick.price, 0.0),
                    0,
                )
            } else {
                current.clone().ok_or(())?
            };
            let size = match timeframe {
                Timeframe::Volume(limit) => fill_to(
                    remaining,
                    limit.get() as f64 - old.volume,
                    limit.get() as f64,
                ),
                Timeframe::Delta(limit) => match tick.side {
                    Some(OrderSide::Buy) => {
                        fill_to(remaining, limit.get() as f64 - delta, limit.get() as f64)
                    }
                    Some(OrderSide::Sell) => {
                        fill_to(remaining, limit.get() as f64 + delta, limit.get() as f64)
                    }
                    None => remaining,
                },
                _ => remaining,
            };
            let fill = Bar::new(
                old.time, tick.price, tick.price, tick.price, tick.price, size,
            );
            let bar = fold(&old, &fill).ok_or(())?;
            delta += match tick.side {
                Some(OrderSide::Buy) => size,
                Some(OrderSide::Sell) => -size,
                None => 0.0,
            };
            closed = match timeframe {
                Timeframe::Ticks(limit) => count + 1 >= limit.get(),
                Timeframe::Volume(limit) => {
                    crate::data::footprint::meets_threshold(bar.volume, limit.get() as f64)
                }
                Timeframe::Delta(limit) => {
                    crate::data::footprint::meets_threshold(delta.abs(), limit.get() as f64)
                }
                Timeframe::Range(ticks) => {
                    let tick_size = tick_size.filter(|s| s.is_finite() && *s > 0.0).ok_or(())?;
                    let range = ticks.get() as f64 * tick_size;
                    if !range.is_finite() {
                        return Err(());
                    }
                    (bar.high / tick_size).round() - (bar.low / tick_size).round()
                        >= ticks.get() as f64
                }
                _ => return Err(()),
            };
            forming = Some(bar.time);
            current = Some((bar.clone(), count + 1));
            bars.push((bar, size));
            let left = remaining - size;
            if left <= 0.0 {
                break;
            }
            if left == remaining {
                return Err(());
            }
            remaining = left;
        }
        self.forming = forming;
        self.current = current;
        self.delta = delta;
        self.closed = closed;
        self.last = Some(tick.ts);
        Ok(bars)
    }
}

impl Live {
    fn note_non_trade(&mut self) {
        #[cfg(feature = "widget")]
        {
            self.non_trade = true;
        }
    }

    /// After a drain the queued anchor and the live grouping are one state. Do not copy either
    /// until we know they agree and there is no heap-owned bar data.
    #[cfg(feature = "widget")]
    pub(super) fn checkpoint_grouping(&self) -> Option<&TradeBars> {
        self.queued_from.as_ref().filter(|group| {
            group.is_plain()
                && group.current == self.count_bar
                && group.forming == self.forming
                && group.delta.to_bits() == self.delta.to_bits()
                && group.closed == self.event_closed
                && group.last == self.last_trade
        })
    }

    #[cfg(feature = "widget")]
    pub(super) fn restore_grouping(&mut self, group: &TradeBars) {
        self.forming = group.forming;
        self.count_bar.clone_from(&group.current);
        self.delta = group.delta;
        self.event_closed = group.closed;
        self.last_trade = group.last;
        self.queued_from = Some(group.clone());
    }

    #[cfg(any(feature = "widget", feature = "alert-engine"))]
    pub(super) fn connect_study_inputs(&mut self, inputs: Vec<crate::data::OrderFlowInput>) {
        let trade_based = self.clock.timeframe().is_some_and(|tf| tf.is_trade_based());
        for input in &inputs {
            if self.study_inputs.iter().any(|old| input.same_source(old)) {
                continue;
            }
            // The chart filled it from the executions that a reset waiting for its drain discards.
            if self.updates.reset {
                input.clear();
            }
            if trade_based {
                // The chart rebuilt drained history; include the executions still queued.
                self.give_queued(input);
            }
        }
        // A newly connected source holds what the chart rebuilt, not what this rebuild pushed.
        if inputs.len() != self.study_inputs.len()
            || !(inputs.iter().zip(&self.study_inputs)).all(|(new, old)| new.same_source(old))
        {
            self.rebuild_clean = false;
        }
        self.study_inputs = inputs;
    }

    /// Replays queued executions from the grouping the sink allocated them from. Queue loss or
    /// regrouping by a pushed bar makes replay unreliable, so the source leaves those bars out.
    #[cfg(any(feature = "widget", feature = "alert-engine"))]
    fn give_queued(&self, input: &crate::data::OrderFlowInput) {
        let mut grouping =
            (self.queued_from.clone()).filter(|_| self.updates.trades.lost_until().is_none());
        let parts = grouping.as_mut().and_then(|grouping| {
            let timeframe = self.clock.timeframe()?;
            (self.queued())
                .map(|trade| {
                    let bars = grouping.push(timeframe, trade, self.tick_size).ok()?;
                    Some((trade, bars))
                })
                .collect::<Option<Vec<_>>>()
        });
        match parts {
            Some(parts) => {
                // A source that holds nothing yet lacks the drained executions of that bar.
                if let Some(open) = self.queued_from.as_ref().and_then(|bars| bars.forming) {
                    input.set_trade_bar(open);
                }
                for (trade, bars) in parts {
                    for (i, (bar, size)) in bars.into_iter().enumerate() {
                        input.push_trade_part(&self.clock, trade, bar.time, size, i == 0);
                    }
                }
            }
            None => {
                let newest = (self.queued().map(|trade| trade.ts))
                    .chain(self.updates.trades.lost_until())
                    .max();
                if let (Some(open), Some(until)) = (self.forming, newest) {
                    input.leave_out_queued(open, until);
                }
            }
        }
        if let Some(open) = self.forming {
            input.set_trade_bar(open);
        }
    }

    /// Queued executions without repeats that only complete the order ids of drained ones.
    fn queued(&self) -> impl Iterator<Item = &Tick> {
        let repeats = &self.updates.repeats;
        (self.updates.trades.iter()).filter(|t| t.id.is_none_or(|id| !repeats.contains(&id)))
    }

    /// The stream's grouping of trade-based bars, which its next execution continues.
    pub(super) fn grouping(&self) -> TradeBars {
        TradeBars {
            forming: self.forming,
            current: self.count_bar.clone(),
            delta: self.delta,
            closed: self.event_closed,
            last: self.last_trade,
        }
    }

    fn bound_bars(&mut self) {
        while self.updates.bars.len() > MAX_PENDING_BARS.saturating_add(self.rebuilt_bars) {
            self.updates.bars.pop_first();
            // The held bars now miss the evicted slot: the reader must load history again.
            self.updates.reload = true;
        }
    }

    /// The empty forming candle of the slot opening at `open`, carrying the last `close`.
    fn open_empty(&mut self, open: DateTime<Utc>, close: f64) {
        self.updates.bars.insert(
            open,
            (
                Bar::new(open, close, close, close, close, 0.0),
                Origin::Ticks(0),
            ),
        );
        self.forming = Some(open);
        self.empty = true;
    }

    /// See [`Sink::open_quiet_slots`]. Reports whether it opened any. Stops short of the bars
    /// that may wait undrained, so that no slot is dropped and no reload is asked for one.
    fn open_quiet_slots(&mut self, now: DateTime<Utc>) -> bool {
        let (Some(close), Some(mut newest)) = (self.last_close, self.forming) else {
            return false;
        };
        if self
            .clock
            .timeframe()
            .is_none_or(|tf| tf.duration_ms() <= 0 || tf.is_trade_based())
        {
            return false;
        }
        let target = self.placement.open(&self.clock, now);
        let limit = MAX_PENDING_BARS
            .saturating_add(self.rebuilt_bars)
            .min(MAX_QUIET_BARS);
        let mut opened = false;
        while newest < target && self.updates.bars.len() + 1 < limit {
            let Some(slot) = (self.clock.next_trading_open(newest))
                .filter(|slot| *slot > newest && *slot < target)
            else {
                break;
            };
            self.open_empty(slot, close);
            newest = slot;
            opened = true;
        }
        opened
    }

    /// Whether the slot opening at `open` is too far ahead of the feed's current time, `system`
    /// being the system clock's, by the rule of [`Sink::set_server_time`].
    fn ahead(&self, open: DateTime<Utc>, system: DateTime<Utc>) -> bool {
        let Some(now) = system.checked_add_signed(self.offset) else {
            return false;
        };
        // A system clock may lag the exchange by seconds, and a bar of a day or longer is stamped
        // on its trading date, which can be days ahead. A clock of unknown timeframe gets the
        // longer allowance.
        let intraday = self
            .clock
            .timeframe()
            .is_some_and(|tf| tf.duration_ms() < TimeDelta::days(1).num_milliseconds());
        let allowance = if intraday {
            TimeDelta::minutes(1)
        } else {
            TimeDelta::weeks(2)
        };
        let beyond = now
            .checked_add_signed(allowance)
            .is_some_and(|limit| open > limit);
        // The slot before `open`'s is later than now's: `open` is two or more slots ahead.
        beyond
            && open
                .checked_sub_signed(TimeDelta::milliseconds(1))
                .is_some_and(|before| self.clock.bar_open(before) > self.clock.instant_open(now))
    }

    fn tick(&mut self, tick: Tick, system: DateTime<Utc>) {
        let live = self;

        if live.clock.timeframe().is_some_and(|tf| tf.is_trade_based()) {
            if !trades::valid(&tick) || live.ahead(tick.ts, system) {
                live.updates.rejected += 1;
            } else if let Some(id) = tick.id.filter(|id| live.taken.ids.contains(id)) {
                live.updates.repeated_ticks += 1;
                if tick.aggressor_order_id.is_some() || tick.resting_order_id.is_some() {
                    // A queued execution takes the ids itself; a drained one's repeat waits for the store.
                    if !live.updates.trades.holds(id) {
                        live.updates.repeats.insert(id);
                    }
                    live.updates.trades.push(tick);
                }
            } else if live.last_trade.is_some_and(|last| tick.ts < last) {
                live.updates.late_ticks += 1;
            } else if live.fold_trade_bar(&tick).is_err() {
                live.updates.rejected += 1;
            } else {
                live.last_trade = Some(tick.ts);
                if let Some(id) = tick.id {
                    live.taken.insert(id);
                }
                live.updates.trades.push(tick);
            }
            return;
        }
        let (open, price) = (live.placement.open(&live.clock, tick.ts), tick.price);
        let ticks = Bar::new(open, price, price, price, price, tick.size);
        let ahead = live.ahead(open, system);
        let updates = &mut live.updates;
        if !trades::valid(&tick) || ahead {
            updates.rejected += 1;
        } else if tick.id.is_some_and(|id| live.taken.ids.contains(&id)) {
            updates.repeated_ticks += 1;
            if tick.aggressor_order_id.is_some() || tick.resting_order_id.is_some() {
                updates.trades.push(tick);
            }
        } else if live.last_trade.is_some_and(|last| tick.ts < last)
            || live.forming.is_some_and(|forming| open < forming)
        {
            updates.late_ticks += 1;
        } else {
            let replace_empty = live.empty && live.forming == Some(open);
            let origin = if replace_empty {
                Origin::TicksAfterHeartbeat(1)
            } else {
                Origin::Ticks(1)
            };
            match updates.bars.entry(open) {
                Entry::Occupied(mut pending) if replace_empty => {
                    pending.insert((ticks, origin));
                }
                Entry::Occupied(mut pending) => {
                    let (bar, origin) = pending.get_mut();
                    let Some(folded) = fold(bar, &ticks) else {
                        updates.rejected += 1;
                        return;
                    };
                    *bar = folded;
                    if let Origin::Ticks(trades) | Origin::TicksAfterHeartbeat(trades) = origin {
                        *trades += 1;
                    }
                }
                Entry::Vacant(slot) => {
                    slot.insert((ticks, origin));
                }
            }
            live.last_trade = Some(tick.ts);
            live.last_close = Some(price);
            live.empty = false;
            live.forming = Some(open);
            if let Some(id) = tick.id {
                live.taken.insert(id);
            }
            updates.trades.push(tick);
        }
    }

    /// Folds exact thresholds before publishing any execution allocation to studies.
    fn fold_trade_bar(&mut self, tick: &Tick) -> Result<(), ()> {
        let mut state = self.grouping();
        let bars = state.push(self.clock.timeframe().ok_or(())?, tick, self.tick_size)?;
        self.forming = state.forming;
        self.count_bar = state.current;
        self.delta = state.delta;
        self.event_closed = state.closed;
        for (i, (bar, size)) in bars.into_iter().enumerate() {
            for input in &self.study_inputs {
                input.push_trade_part(&self.clock, tick, bar.time, size, i == 0);
            }
            self.updates.bars.insert(bar.time, (bar, Origin::Live));
        }
        Ok(())
    }

    /// Applies a depth update stamped `ts`, sampling the book as it stood before when the update
    /// opens a new period of the depth history. An update stamped more than a minute after the
    /// feed's time samples nothing: it would hold the open period, and every later column, until
    /// that time passed.
    fn sample_book(&mut self, ts: DateTime<Utc>) -> bool {
        let Some(sampler) = &mut self.sampler else {
            return false;
        };
        if (Utc::now().checked_add_signed(self.offset + TimeDelta::minutes(1)))
            .is_none_or(|limit| ts > limit)
        {
            // Preserve the last observed interval before the skipped event changes its book.
            self.depth_preview();
            return false;
        }
        // The orders a filtered history samples, summed and the largest at each price, as they
        // stood before this update, only when the update opens a period.
        let (mut summed_book, mut largest_book);
        let (book, largest, queue) = match &sampler.config.orders {
            Some(filter) if sampler.due(ts) => {
                let levels = self.orders.as_ref().and_then(|queue| {
                    let summed = queue.filtered(&self.symbol, filter).ok()?;
                    let filtered = (queue, summed.ts);
                    Some((
                        summed,
                        queue.largest_levels(filter),
                        queue.sequence(),
                        filtered,
                    ))
                });
                let Some((summed, sizes, sequence, filtered)) = levels else {
                    sampler.lose();
                    return false;
                };
                summed_book = Book::new(self.tick_size);
                largest_book = Book::new(self.tick_size);
                // A queue waiting for a snapshot leaves both without one, so the period has no
                // column and the update's period opens.
                if let Some(sequence) = sequence {
                    let _ = summed_book.snapshot(sequence, summed);
                    let _ = largest_book.snapshot(sequence, sizes);
                }
                (&summed_book, Some(&largest_book), Some(filtered))
            }
            _ => (&self.book, None, None),
        };
        if let Some(column) = sampler.sample(ts, book, largest, queue) {
            self.updates.depth_preview = Some(None);
            if let Some(history) = &mut self.updates.replay_depth {
                history.push(column);
                return true;
            }
            let columns = &mut self.updates.depth_columns;
            if columns.len() == sampler.config.page_columns() {
                columns.pop_front();
            }
            columns.push_back(column);
            return true;
        }
        false
    }

    /// Sends the chart the open depth interval as the book stands now, once per drain rather
    /// than after every update.
    pub(super) fn depth_preview(&mut self) {
        let Some(sampler) = self.sampler.as_mut().filter(|sampler| sampler.previewing()) else {
            return;
        };
        let preview = match &sampler.config.orders {
            None => sampler.preview(&self.book, None, None),
            Some(filter) => {
                let books = self.orders.as_ref().and_then(|queue| {
                    let summed = queue.filtered(&self.symbol, filter).ok()?;
                    let filtered = (queue, summed.ts);
                    let mut book = Book::new(self.tick_size);
                    let mut largest = Book::new(self.tick_size);
                    book.snapshot(0, summed).ok()?;
                    largest.snapshot(0, queue.largest_levels(filter)).ok()?;
                    Some((book, largest, filtered))
                });
                let Some((book, largest, filtered)) = books else {
                    sampler.lose();
                    self.updates.depth_preview = Some(None);
                    return;
                };
                sampler.preview(&book, Some(&largest), Some(filtered))
            }
        };
        self.updates.depth_preview = Some(preview);
    }

    /// Derives the aggregate book from the order queue after the event naming order `id`, or
    /// after a snapshot for `None`.
    fn sync_orders(&mut self, time: DateTime<Utc>, result: Result<(), Lost>, id: Option<u64>) {
        self.orders_changed = true;
        let queue = self.orders.as_ref().expect("order book");
        // The book derived from a queue that waits for a snapshot waits too, rather than holding
        // an empty snapshot of it.
        let derived = match queue.sequence() {
            Some(sequence) => self
                .book
                .snapshot(sequence, queue.aggregate(&self.symbol, 0.0)),
            None => Err(self.book.lose(false)),
        };
        self.depth_result(time, result.and(derived), Touched::Order(id));
    }

    /// Applies an aggregate update that changes `levels`, bids then asks, or replaces the book
    /// for `None`.
    fn depth(
        &mut self,
        ts: DateTime<Utc>,
        levels: Option<[&[OrderBookLevel]; 2]>,
        apply: impl FnOnce(&mut Book) -> Result<(), Lost>,
    ) {
        self.sample_book(ts);
        self.orders = None;
        self.orders_changed = true;
        let result = apply(&mut self.book);
        self.depth_result(ts, result, Touched::Levels(levels));
    }

    fn depth_result(&mut self, ts: DateTime<Utc>, result: Result<(), Lost>, touched: Touched) {
        self.note_non_trade();
        let lost = result.is_err();
        match result {
            // The book holds a snapshot newer than any loss, so a pending request is moot.
            Ok(()) => self.updates.resnapshot = false,
            Err(lost) => {
                self.updates.rejected_depth += u64::from(lost.invalid);
                self.updates.resnapshot |= lost.request;
            }
        }
        if (Utc::now().checked_add_signed(self.offset + TimeDelta::minutes(1)))
            .is_some_and(|limit| ts <= limit)
        {
            // Only what the update changed is observed; the open interval is built on drain.
            if let Some(sampler) = &mut self.sampler {
                match (&sampler.config.orders, &self.orders, touched) {
                    _ if lost => sampler.lose(),
                    (Some(_), None, _) => sampler.lose(),
                    (Some(_), Some(queue), Touched::Order(id)) => {
                        sampler.observe_orders(ts, self.tick_size, queue, id)
                    }
                    // Aggregate depth never reaches an order-level history.
                    (Some(_), Some(_), Touched::Levels(_)) => {}
                    (None, _, Touched::Order(_)) => sampler.observe(ts, &self.book, None),
                    (None, _, Touched::Levels(levels)) => sampler.observe(ts, &self.book, levels),
                }
                if !sampler.previewing() {
                    self.updates.depth_preview = Some(None);
                }
            }
            for input in &self.study_inputs {
                match input.order_filter() {
                    None => {
                        input.book_levels(&self.clock, ts, self.book.levels().filter(|_| !lost))
                    }
                    Some(filter) => {
                        let book = (self.orders.as_ref())
                            .and_then(|queue| queue.filtered(&self.symbol, &filter).ok())
                            .filter(|_| !lost);
                        input.push_book(&self.clock, ts, book.as_ref());
                    }
                }
            }
        } else if let Some(sampler) = &mut self.sampler {
            sampler.skip();
        }
    }
}

/// What a depth update changed, so that the depth history observes only that.
enum Touched<'a> {
    /// These aggregate levels, bids then asks, or the whole book.
    Levels(Option<[&'a [OrderBookLevel]; 2]>),
    /// The order of this id, or every order.
    Order(Option<u64>),
}
