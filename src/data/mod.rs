//! Historical and streaming market data contracts, aggregation and order flow data.
//!
//! Implement [`Datafeed`] to connect a chart to your backend, or use the data
//! containers and aggregation functions independently of a widget.
//!
//! # Connecting a feed
//!
//! Attach a feed with `ChartBuilder::with_feed`. Only [`Datafeed::history`] is
//! required. The chart calls the feed on the UI thread; implementations should
//! return promptly, answer each request once through [`Reply`] and push live updates
//! into the [`Sink`] of a [`Subscription`]. Replies and pushes can come from another
//! thread, runtime or browser task. The optional `http` adapter connects to a host's server;
//! no market data provider is built in.
//!
//! [`Subscription::clock`] and [`HistoryRequest::clock`] carry the same bar boundaries
//! so history and streaming aggregation agree. Symbol search is a separate
//! [`SymbolSearch`](crate::services::SymbolSearch) service.
//!
//! # Order flow and derived data
//!
//! Push executions, quotes and book updates through [`Sink`]. [`Footprint`] holds
//! executed volume at price; [`DepthHistory`] holds the book over time.
//! [`ReplayDriver`] loads host recordings and drives subscriptions through one [`ReplayClock`].
//! [`resample`] aggregates
//! bars into a longer interval, and [`VolumeProfile`] describes volume by price.
//!
//! The optional feed methods provide auxiliary study data and records for host UI,
//! including news, calendars, hotlists and screener rows. Unsupported requests use
//! [`FeedError::NotSupported`].

pub use crate::model::Bar;
pub use crate::model::FeedService;
pub use crate::model::Timeframe;
use crate::model::{BarClock, Instrument, SymbolType, Tick};
use chrono::{DateTime, Utc};
use std::error::Error;
use std::fmt;
use std::time::Duration;

pub(crate) mod depth;
mod depth_history;
mod financials;
mod footprint;
mod footprint_view;
#[cfg(feature = "http")]
pub mod http;
#[cfg_attr(
    not(any(test, feature = "widget")),
    expect(dead_code, reason = "only the chart widget consumes a feed")
)]
pub(crate) mod inbox;
mod market;
mod metrics;
pub use metrics::{
    MetricColors, MetricPage, MetricPlot, MetricPoint, MetricRequest, MetricSeries,
    MetricSubscription,
};
#[cfg_attr(
    not(any(test, feature = "widget", feature = "alert-engine")),
    expect(dead_code, reason = "only charts and alerts consume a feed")
)]
pub(crate) mod merge;
mod option_chain;
mod options_volume;
mod order_flow;
mod orders;
mod recording;
mod replay;
mod resample;
mod study;
mod targets;
mod volume_profile;
pub use depth_history::{DepthColumn, DepthHistory, DepthHistoryConfig};
pub use financials::{CompanyFinancials, FinancialPage, FinancialRow};
#[cfg(any(feature = "widget", feature = "studies"))]
pub use footprint::FootprintView;
#[cfg(any(feature = "studies", feature = "detectors"))]
pub(crate) use footprint::meets_threshold;
#[cfg(any(feature = "studies", feature = "widget"))]
pub(crate) use footprint::side_delta;
pub use footprint::{Footprint, FootprintBar, FootprintLevel, NodeSensitivity};
#[cfg(feature = "widget")]
pub(crate) use footprint::{FootprintState, PackedFootprintState};
pub use footprint_view::{FootprintBarView, FootprintBars, FootprintRows, FootprintSource};
pub use market::{
    CalendarEvent, CalendarKind, CalendarQuery, HotlistEntry, HotlistQuery, Importance, NewsQuery,
    NewsStory, ScreenerColumn, ScreenerColumnKind, ScreenerColumnSet, ScreenerCondition,
    ScreenerFilter, ScreenerQuery, ScreenerRow, ScreenerTextAnswer, ScreenerUniverse,
};
pub use option_chain::{
    OptionChain, OptionChainQuery, OptionChainSink, OptionExposure, OptionExposureHandle,
    OptionExposureKind, OptionExposureQuery, OptionExposureRow, OptionExposureSink, OptionKind,
    OptionQuote,
};
#[cfg(feature = "studies")]
pub(crate) use options_volume::OptionsVolumeSource;
pub use options_volume::{
    OptionsVolume, OptionsVolumeQuery, OptionsVolumeReader, OptionsVolumeSink,
};
#[cfg(any(feature = "studies", feature = "drawings"))]
pub(crate) use volume_profile::price_span;
#[cfg(feature = "widget")]
pub(crate) use volume_profile::value_area;
#[cfg(feature = "studies")]
pub(crate) use volume_profile::{
    CumulativeExposure, DevelopingVolume, ExposureProfile, OptionWalls, StrikeExposure, grid_row,
    whole_tick_rows,
};
#[cfg_attr(
    not(any(test, feature = "widget")),
    expect(dead_code, reason = "only the chart widget consumes a feed")
)]
pub(crate) mod trades;

pub use inbox::{
    Reply, ReplyReader, Sink, SinkReader, SinkUpdates, aggregate_trades,
    aggregate_trades_with_tick_size,
};
pub use order_flow::{BarBook, OrderFlowBars, OrderFlowFootprints, OrderFlowInput, OrderFlowKind};
#[cfg(feature = "widget")]
pub(crate) use order_flow::{FootprintGuard, PackedFootprintInput};
#[cfg(all(feature = "widget", feature = "studies"))]
pub(crate) use order_flow::{PackedTradeRate, RateGuard};
pub use orders::{
    OrderEvent, OrderFilter, OrderFilterUnavailable, OrderQueue, OrderSizeTier, OrderSizeTiers,
    RestingOrder,
};
pub use recording::{RecordingReader, RecordingWriter};
pub use replay::{MarketEvent, ReplayCheckpointStats, ReplayClock, ReplayDriver, ReplayEvent};
#[cfg(feature = "studies")]
pub(crate) use resample::resample_periods;
pub use resample::{resample, resample_with_session, resample_with_session_hours};
pub use study::{StudyChart, StudyData, StudyDataRequest};
pub use targets::PriceTargets;
pub use trades::{CombinedTrade, ConsumedOrder, SizeBasis, combine_trades};
pub use volume_profile::{
    ProfileDisplay, ProfileLevel, ProfileLevelKind, ProfilePlacement, ProfileSource, StudyProfile,
    VolumeProfile, VolumeProfileConfig,
};

/// `Send + Sync` on native targets. No bound on wasm32, where feeds hold JavaScript handles.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSend for T {}
/// `Send + Sync` on native targets. No bound on wasm32, where feeds hold JavaScript handles.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// Source of instrument metadata, history and live updates for a chart, given to it with
/// `ChartBuilder::with_feed`.
///
/// Methods are called on the UI thread and must return promptly. Do the work elsewhere and answer
/// through the [`Reply`] or [`Sink`] you were given, from any thread, runtime or browser task.
///
/// ```
/// use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply};
/// use egui_charts::model::Bar;
///
/// /// Bars held in memory, oldest first. Answers inline, without live updates.
/// struct InMemory(Vec<Bar>);
///
/// impl Datafeed for InMemory {
///     fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
///         let before = |bar: &Bar| request.before.is_none_or(|before| bar.time < before);
///         let end = self.0.partition_point(before);
///         let since = |bar: &Bar| request.since.is_some_and(|since| bar.time < since);
///         let first = self.0.partition_point(since).min(end);
///         let start = end.saturating_sub(request.count).max(first);
///         reply.send(Ok(HistoryPage::new(self.0[start..end].to_vec(), start == 0)));
///     }
/// }
/// ```
pub trait Datafeed: MaybeSend + 'static {
    /// What the feed offers as a whole, before any symbol is resolved: the intervals, exchanges
    /// and symbol classes its selectors may offer, and the optional services it supplies. The
    /// chart asks once when it attaches the feed and keeps the answer in
    /// `Chart::feed_capabilities` (requires `widget`). The default
    /// answers [`FeedCapabilities::default`], which reports nothing and so restricts nothing.
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::default()));
    }

    /// Describes `symbol`. The default reports [`Instrument::new`] of the symbol.
    /// The answer's [`symbol`](Instrument::symbol) may differ from `symbol`, such as `X:ABC` for
    /// `ABC`: a chart keeps the answer as the instrument of `symbol` and goes on asking for it.
    /// Fill [`Instrument::profile_resolutions`] to suggest the bars volume profile studies and
    /// drawings read. A chart that loads a symbol asks for its history and live updates only after
    /// this answers; a reload of the same symbol asks for history under the previous answer. After
    /// a first answer that is an error and not [recoverable](FeedError::is_recoverable) it asks for
    /// history as for an instrument that allows every interval, unless the prices are converted.
    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        reply.send(Ok(Instrument::new(symbol)));
    }

    /// Describes `symbol` with its prices converted to `conversion`, the currency or unit the
    /// host chose with `Chart::set_conversion` (requires `widget`). Label the
    /// instrument with the converted [`currency`](Instrument::currency) and
    /// [`unit`](Instrument::unit). The library converts nothing: the default answers
    /// [`FeedError::NotSupported`], which shows no data rather than unconverted data under a
    /// converted choice.
    fn resolve_converted(&self, symbol: &str, conversion: &str, reply: Reply<Instrument>) {
        let _ = (symbol, conversion);
        reply.send(Err(FeedError::NotSupported));
    }

    /// Up to `request.count` bars of the range `[request.since, request.before)`, the newest ones
    /// when there are more. Either end left `None` is unbounded: without `before` the range
    /// reaches the latest bar.
    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>);

    /// Starts pushing live updates into `subscription.sink` until `unsubscribe`. The default does
    /// nothing, which gives a history-only chart. See [`trades`](Self::trades) for the feed's
    /// obligation when joining the latest trade reply to this stream.
    fn subscribe(&self, subscription: Subscription) {
        let _ = subscription;
    }

    /// Stops what `subscribe` started. Pushes that arrive afterwards are ignored. The default does
    /// nothing; a producer can then poll [`Sink::is_active`] to know when to stop.
    ///
    /// Also called when the chart is dropped, which an application may do while egui holds the
    /// lock of its `Context`, for example inside `Context::input` or `Ui::input`. A push into a
    /// [`Sink`] or an answer through a [`Reply`] may wake a chart, and waking waits for that lock
    /// until the application's closure returns. So:
    ///
    /// - Return without waiting for a thread that pushes or answers: do not join it, and do not
    ///   take a lock it holds while it pushes or answers.
    /// - Answer or drop here only the replies of the chart that held `id`, and push into no other
    ///   subscription's `Sink`: another chart would be woken on this thread, which holds the
    ///   lock. A feed that cannot tell which chart a `Reply` is for keeps its replies and answers
    ///   them as usual; an answer for a dropped chart is never read.
    ///
    /// When the chart held the last reference to the feed, the feed's own `Drop` runs right
    /// after this call and must not wait for such a thread either.
    fn unsubscribe(&self, id: SubscriptionId) {
        let _ = id;
    }

    /// Up to `request.count` trades of the range `[request.since, request.before)`, the newest
    /// ones when there are more, so order flow survives a reload and follows the view back in
    /// time. If `count` or the feed's own limit would end the page partway through one timestamp,
    /// exclude that entire instant; if that would leave the page empty, send every trade of that
    /// instant instead, even more than `count`. The default answers [`FeedError::NotSupported`].
    ///
    /// For a latest request (`before` is `None`) made for a subscription, the feed must return a
    /// page that joins the start of that subscription's stream without an unreported gap, including
    /// pre-stream executions at the first live timestamp. A cache that may lag the stream is not
    /// sufficient on its own.
    fn trades(&self, request: TradeRequest, reply: Reply<TradePage>) {
        let _ = request;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Prepared execution rows for time-based volume footprint charts and studies declaring
    /// an [`OrderFlowInput::footprint`] source, including studies on candle charts. OHLC still
    /// comes from [`history`](Self::history); both replies must use the same request context.
    /// Held and live trades at or after [`FootprintPage::complete_before`] continue the page.
    /// Prepared rows survive raw-trade eviction; a changed request context or feed reset clears them.
    /// The default answers [`FeedError::NotSupported`] and keeps the trade-based loading path.
    fn footprints(&self, request: FootprintRequest, reply: Reply<FootprintPage>) {
        let _ = request;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Push complete options-volume snapshots for the underlying and inclusive expiry range.
    /// Each push replaces the previous figures, including an empty snapshot. Sum contracts
    /// across the requested expiries at each strike. Stop when `sink.is_active()` is false.
    /// The default supplies none; the library never fetches options data itself.
    fn options_volume(&self, query: OptionsVolumeQuery, sink: OptionsVolumeSink) {
        let _ = (query, sink);
    }

    /// Listed expiry dates for `underlying`, in ascending order with no duplicates.
    /// The default answers [`FeedError::NotSupported`]. Both options methods are declared by
    /// [`FeedService::OptionChain`]; the host supplies the data.
    fn option_expiries(&self, underlying: &str, reply: Reply<Vec<chrono::NaiveDate>>) {
        let _ = underlying;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Push complete snapshots of the listed contracts in `query`'s inclusive expiry range.
    /// Without [`as_of`](OptionChainQuery::as_of), keep pushing until the sink is inactive.
    /// With it, push one snapshot for that instant or report [`FeedError::NotSupported`].
    /// Unknown figures stay absent. See [`OptionQuote`] for units and [`OptionChainSink::push`]
    /// for validation. The default reports [`FeedError::NotSupported`] to the sink.
    ///
    /// ```
    /// use chrono::{NaiveDate, TimeZone, Utc};
    /// use egui_charts::data::{
    ///     Datafeed, HistoryPage, HistoryRequest, OptionChain, OptionChainQuery,
    ///     OptionChainSink, OptionKind, OptionQuote, Reply,
    /// };
    ///
    /// struct Feed;
    /// impl Datafeed for Feed {
    ///     fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
    ///         reply.send(Ok(HistoryPage::default()));
    ///     }
    ///     fn option_expiries(&self, _: &str, reply: Reply<Vec<NaiveDate>>) {
    ///         reply.send(Ok(vec![
    ///             NaiveDate::from_ymd_opt(2026, 12, 18).unwrap(),
    ///             NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
    ///         ]));
    ///     }
    ///     fn option_chain(&self, query: OptionChainQuery, sink: OptionChainSink) {
    ///         let time = Utc.with_ymd_and_hms(2026, 11, 2, 12, 0, 0).unwrap();
    ///         let mut row = OptionQuote::new(
    ///             "SAMPLE-261218-C100", *query.expiries.start(), 100.0, OptionKind::Call, time,
    ///         );
    ///         row.bid = Some(3.5);
    ///         row.open_interest = Some(1200.0);
    ///         row.gamma = Some(0.04);
    ///         sink.push(vec![row]).unwrap();
    ///     }
    /// }
    /// let expiry = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
    /// let chain = OptionChain::new(
    ///     &Feed, OptionChainQuery::new("SAMPLE", expiry..=expiry), || {},
    /// ).unwrap();
    /// let rows = chain.rows();
    /// assert_eq!(rows.len(), 1);
    /// assert_eq!(rows[0].bid, Some(3.5));
    /// assert_eq!(rows[0].open_interest, Some(1200.0));
    /// assert_eq!(rows[0].gamma, Some(0.04));
    /// assert_eq!(rows[0].ask, None);
    /// assert_eq!(rows[0].volume, None);
    /// assert_eq!(chain.error(), None);
    /// ```
    fn option_chain(&self, query: OptionChainQuery, sink: OptionChainSink) {
        let _ = query;
        sink.report_error(FeedError::NotSupported);
    }

    /// Push complete exposure snapshots for the underlying, inclusive expiry range and kind.
    /// Without [`as_of`](OptionExposureQuery::as_of), keep pushing until the sink is inactive;
    /// with it, answer once for that instant or report [`FeedError::NotSupported`] (the default).
    /// Declared by [`FeedService::OptionExposure`]. The host supplies the data and model.
    ///
    /// [`OptionExposureHandle::snapshot_or_gamma`] prefers the supplied snapshot unchanged over
    /// computed gamma. See [`OptionExposureSink::push`] for atomic validation and replacement.
    fn option_exposure(&self, query: OptionExposureQuery, sink: OptionExposureSink) {
        let _ = query;
        sink.report_error(FeedError::NotSupported);
    }

    /// One page of recorded depth on the requested grid. The default answers
    /// [`FeedError::NotSupported`]; live-only feeds need not implement this method.
    fn depth_history(&self, request: DepthRequest, reply: Reply<DepthPage>) {
        let _ = request;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Metrics offered for `symbol`, in display order. The default offers none.
    /// The host publishes the values; the library computes no instrument metrics.
    fn metrics(&self, symbol: &str, reply: Reply<Vec<MetricSeries>>) {
        let _ = symbol;
        reply.send(Ok(Vec::new()));
    }

    /// Metric history. The default answers [`FeedError::NotSupported`].
    fn metric_history(&self, request: MetricRequest, reply: Reply<MetricPage>) {
        let _ = request;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Start publishing metric points until [`Self::unsubscribe`]. The default does nothing.
    fn subscribe_metric(&self, subscription: MetricSubscription) {
        let _ = subscription;
    }

    /// Analyst price targets for `symbol`, in its own currency and unit. The chart asks while no
    /// conversion is chosen, and [`price_targets_converted`](Self::price_targets_converted)
    /// under one. The default answers [`FeedError::NotSupported`], which leaves the chart
    /// without targets and shows no error.
    fn price_targets(&self, symbol: &str, reply: Reply<crate::data::PriceTargets>) {
        let _ = symbol;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Analyst price targets for `symbol` in `conversion`, the currency or unit the host chose
    /// with `Chart::set_conversion` (requires `widget`), which
    /// [`resolve_converted`](Self::resolve_converted) also receives. The chart asks this instead
    /// of [`price_targets`](Self::price_targets) while a conversion is chosen. The library
    /// converts nothing: the default answers [`FeedError::NotSupported`], which leaves the chart
    /// without targets rather than drawing them in another currency, and shows no error.
    fn price_targets_converted(
        &self,
        symbol: &str,
        conversion: &str,
        reply: Reply<crate::data::PriceTargets>,
    ) {
        let _ = (symbol, conversion);
        reply.send(Err(FeedError::NotSupported));
    }

    /// Reported company figures for `symbol`, with periods oldest first and missing figures
    /// left as `None`. The host supplies the statements and their currency; no analytics or
    /// currency conversion run in the library. The default answers [`FeedError::NotSupported`],
    /// which keeps Financials out of the symbol details' More menu in the terminal. Declared by
    /// [`FeedService::Financials`].
    fn financials(&self, symbol: &str, reply: Reply<CompanyFinancials>) {
        let _ = symbol;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Key statistics and the company or contract profile of `symbol`, for the symbol details
    /// panel. The default answers [`FeedError::NotSupported`], and the panel then shows neither.
    fn symbol_details(&self, symbol: &str, reply: Reply<SymbolDetails>) {
        let _ = symbol;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Up to `query.limit` stories, newest first, for the news, highlights and symbol details
    /// panels. Answer [`FeedError::NotSupported`] (the default) to have the news and highlights
    /// panels say the feed has none.
    fn news(&self, query: NewsQuery, reply: Reply<Vec<NewsStory>>) {
        let _ = query;
        reply.send(Err(FeedError::NotSupported));
    }

    /// The events of one calendar that pass `query`'s filters, in time order, for the calendar
    /// panel and the symbol details' Upcoming events. Answer [`FeedError::NotSupported`] (the
    /// default) to have the calendar panel say the feed has none.
    fn calendar(&self, query: CalendarQuery, reply: Reply<Vec<CalendarEvent>>) {
        let _ = query;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Up to `query.limit` symbols that meet every filter of `query`, sorted as it asks, each
    /// with the values of its columns, for the screener. The feed does the screening. Answer
    /// [`FeedError::InvalidData`] for a filter it cannot apply, and [`FeedError::NotSupported`]
    /// (the default) to have the panel say the feed has none.
    fn screen(&self, query: ScreenerQuery, reply: Reply<Vec<ScreenerRow>>) {
        let _ = query;
        reply.send(Err(FeedError::NotSupported));
    }

    /// Up to `query.limit` symbols of the hotlist `query.list`, in the list's order, for the
    /// hotlists panel, only of `query.exchanges` and `query.countries` when they are not empty.
    /// Answer [`FeedError::NotSupported`] (the default) to have the panel say the feed has none.
    fn hotlist(&self, query: HotlistQuery, reply: Reply<Vec<HotlistEntry>>) {
        let _ = query;
        reply.send(Err(FeedError::NotSupported));
    }

    /// As [`screen`](Self::screen), for a query whose `text` describes the screen in words. The
    /// feed interprets the text with the other criteria and answers the rows with an explanation
    /// of how it understood them. Answer [`FeedError::NotSupported`] (the default) to have the
    /// panel say the feed takes no descriptions, and [`FeedError::InvalidData`] for one it cannot
    /// interpret.
    fn screen_text(&self, query: ScreenerQuery, reply: Reply<ScreenerTextAnswer>) {
        let _ = query;
        reply.send(Err(FeedError::NotSupported));
    }

    /// The order book of subscription `id` was lost to a gap, an unusable update or a book deeper
    /// than the limit: push a new snapshot with [`Sink::push_depth_snapshot`], and keep pushing
    /// deltas while it is fetched. The snapshot may be older than the latest delta: the chart
    /// holds the deltas pushed while the book waits and applies those numbered above the
    /// snapshot. Called once per loss: after an unusable snapshot the chart does not ask
    /// again, and the book stays empty until the feed pushes a usable one or the subscription
    /// restarts. The default does nothing, for feeds without depth.
    fn request_depth_snapshot(&self, id: SubscriptionId) {
        let _ = id;
    }
}

/// What a feed offers as a whole, answered by [`Datafeed::capabilities`]. Each list distinguishes
/// `None`, which the feed does not report and so restricts nothing, from `Some` of an empty
/// list, which it reports as offering none. Use [`declares`](Self::declares) when a service
/// needs explicit confirmation.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct FeedCapabilities {
    /// Intervals [`Datafeed::history`] answers for at least some symbol. A symbol's own
    /// [`supported_timeframes`](Instrument::supported_timeframes) narrows them further.
    pub timeframes: Option<Vec<Timeframe>>,
    /// Exchanges whose symbols the feed serves.
    pub exchanges: Option<Vec<String>>,
    /// Classes of symbol the feed serves.
    pub symbol_types: Option<Vec<SymbolType>>,
    /// Optional services the feed supplies for at least some symbol. A symbol's own
    /// [`services`](Instrument::services) narrows them further. Services absent from a
    /// reported list are unavailable.
    pub services: Option<Vec<FeedService>>,
}

impl FeedCapabilities {
    /// Reports no capability, which restricts nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets [`timeframes`](Self::timeframes).
    pub fn with_timeframes(mut self, timeframes: impl IntoIterator<Item = Timeframe>) -> Self {
        self.timeframes = Some(timeframes.into_iter().collect());
        self
    }

    /// Sets [`exchanges`](Self::exchanges).
    pub fn with_exchanges(mut self, exchanges: impl IntoIterator<Item = String>) -> Self {
        self.exchanges = Some(exchanges.into_iter().collect());
        self
    }

    /// Sets [`symbol_types`](Self::symbol_types).
    pub fn with_symbol_types(mut self, types: impl IntoIterator<Item = SymbolType>) -> Self {
        self.symbol_types = Some(types.into_iter().collect());
        self
    }

    /// Sets [`services`](Self::services).
    pub fn with_services(mut self, services: impl IntoIterator<Item = FeedService>) -> Self {
        self.services = Some(services.into_iter().collect());
        self
    }

    /// Whether to offer the controls of `service`: it is listed, or the feed reports no list.
    pub fn offers(&self, service: FeedService) -> bool {
        self.services
            .as_ref()
            .is_none_or(|services| services.contains(&service))
    }

    /// Whether `service` is explicitly reported for `instrument`. Its own list takes precedence;
    /// without one, the feed's list applies. A reported feed list must also include the service.
    /// With neither list reported, this returns false, unlike [`offers`](Self::offers).
    pub fn declares(&self, service: FeedService, instrument: &Instrument) -> bool {
        self.offers(service)
            && instrument
                .services
                .as_ref()
                .or(self.services.as_ref())
                .is_some_and(|services| services.contains(&service))
    }
}

/// A request for one page of history.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct HistoryRequest {
    /// Instrument identifier used by the host.
    pub symbol: String,
    /// Bar interval requested from the feed.
    pub timeframe: Timeframe,
    /// Calendar boundaries selected by the chart, shared by historical and streaming aggregation.
    pub clock: BarClock,
    /// Only bars that open strictly before this instant: the end of the range is exclusive.
    /// `None` is the initial load and asks for the latest bars.
    pub before: Option<DateTime<Utc>>,
    /// Only bars that open at or after this instant: the start of the range is inclusive. With
    /// `before` it bounds the range as `[since, before)`; answer the newest `count` bars of it.
    /// The chart sets it when it needs bars back to a time it does not hold, such as for
    /// `Chart::scroll_to_time` (requires `widget`). `None` bounds the range
    /// by `count` alone.
    pub since: Option<DateTime<Utc>>,
    /// Bars wanted. Fewer is fine; the chart asks again as the user scrolls back.
    pub count: usize,
    /// Include the instrument's pre-market and post-market windows as well as regular hours.
    pub extended_hours: bool,
    /// Include [`Session::overnight_windows`](crate::model::Session::overnight_windows) too.
    /// With `extended_hours`, this selects all hours. Without it, requests select regular hours.
    /// The chart requests regular, extended or all hours and never overnight hours alone.
    /// A host that builds the bars from finer ones passes `extended_hours` and `overnight_hours`
    /// to [`resample_with_session_hours`].
    pub overnight_hours: bool,
    /// Request dividend-adjusted bars when the instrument supports them. An unsupported feed
    /// returns unadjusted bars; [`Instrument::dividend_adjustment`] advertises the choice.
    pub adjusted: bool,
    /// The currency or unit the host chose, in which the bars are wanted, as
    /// [`Datafeed::resolve_converted`] described the symbol. `None` asks for the instrument's own.
    pub conversion: Option<String>,
}

impl HistoryRequest {
    /// The latest `count` bars of `symbol` at `timeframe`: regular hours, unadjusted and in the
    /// instrument's own currency, on the UTC calendar of [`BarClock::new`]. Assign
    /// [`before`](Self::before) and [`since`](Self::since) to bound the range, and
    /// [`clock`](Self::clock) and the other fields to match a chart.
    ///
    /// ```
    /// use egui_charts::data::HistoryRequest;
    /// use egui_charts::model::Timeframe;
    ///
    /// let mut request = HistoryRequest::new("AAPL", Timeframe::Min5, 500);
    /// request.before = Some("2026-01-05T15:00:00Z".parse()?);
    /// assert_eq!(request.since, None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(symbol: impl Into<String>, timeframe: Timeframe, count: usize) -> Self {
        Self {
            symbol: symbol.into(),
            timeframe,
            clock: BarClock::new(timeframe),
            before: None,
            since: None,
            count,
            extended_hours: false,
            overnight_hours: false,
            adjusted: false,
            conversion: None,
        }
    }
}

/// A declaration stays with its candle on resume. An inferred gap depends on the old grid.
#[cfg(feature = "widget")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnpricedReason {
    Declared,
    OffGrid,
}

#[cfg(feature = "widget")]
pub(crate) type UnpricedFootprints = std::collections::BTreeMap<DateTime<Utc>, UnpricedReason>;

/// One page of history. A page without bars ends scroll-back like `end_of_history` does, unless it
/// names where older bars continue with [`continue_before`](Self::continue_before), so a feed that
/// pages by time window can answer an empty window such as a weekend.
///
/// Trades streamed through [`Sink::push_tick`] extend the page's newest bar even when they arrive
/// first. That bar must count only trades the stream did not send, or the feed must hold those
/// trades until the page is answered. Completed page bars replace bars built from ticks.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct HistoryPage {
    /// Any order, each stamped with its open or any instant inside it: a bar stamped with its
    /// close time lands in the next bar. A bar of whole days, weeks or months is dated by the UTC
    /// calendar date of its timestamp and covers the calendar period of [`HistoryRequest::clock`]
    /// that holds that date, such as a day, a week from Monday or a calendar month, in UTC by
    /// default: stamp it on its trading date inside that period, at the later of 00:00 UTC on the
    /// date and the period's open. A session open on the evening before can fall in the period of
    /// the bar before, and one of the two bars is then dropped. The chart sorts, deduplicates and
    /// validates them.
    pub bars: Vec<Bar>,
    /// Nothing exists before the oldest returned bar (or before `request.before` when `bars` is
    /// empty).
    pub end_of_history: bool,
    /// On a page without bars: the window had none but older bars exist, and the chart asks
    /// again for the bars before this instant. It must be earlier than `request.before`, or
    /// the chart stops paging and reports [`FeedError::InvalidData`] instead of repeating the
    /// request. Ignored on a page with bars, which continues before its oldest bar.
    pub continue_before: Option<DateTime<Utc>>,
    /// Opens of closed time bars on this page whose trades cannot be priced on the
    /// instrument's tick grid. Use the exact opens from [`HistoryRequest::clock`].
    /// The chart keeps the candles and trades but leaves gaps in footprints reconstructed
    /// from those trades, including trades already held or received later. Prepared rows
    /// supplied by [`Datafeed::footprints`] remain authoritative. Empty by default.
    pub unpriced_footprints: Vec<DateTime<Utc>>,
}

impl HistoryPage {
    /// A page of `bars`, the last one when `end_of_history`.
    pub fn new(bars: Vec<Bar>, end_of_history: bool) -> Self {
        Self {
            bars,
            end_of_history,
            continue_before: None,
            unpriced_footprints: Vec::new(),
        }
    }

    /// Sets [`unpriced_footprints`](Self::unpriced_footprints). An open outside the
    /// requested range or without a matching candle on this page is ignored.
    pub fn with_unpriced_footprints(mut self, opens: Vec<DateTime<Utc>>) -> Self {
        self.unpriced_footprints = opens;
        self
    }

    /// Sets [`continue_before`](Self::continue_before).
    pub fn with_continue_before(mut self, before: DateTime<Utc>) -> Self {
        self.continue_before = Some(before);
        self
    }
}

/// A request for prepared execution rows on the chart's time and price grid.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FootprintRequest {
    /// Instrument identifier used by the host.
    pub symbol: String,
    /// Time-based bar interval requested from the feed.
    pub timeframe: Timeframe,
    /// The same calendar boundaries as [`HistoryRequest::clock`].
    pub clock: BarClock,
    /// Positive finite instrument tick size.
    pub tick_size: f64,
    /// Instrument ticks per price row. The chart requests one and groups rows for display.
    pub ticks_per_row: u32,
    /// Only bars opening strictly before this instant; `None` requests the latest page.
    pub before: Option<DateTime<Utc>>,
    /// Inclusive start of the required span. A reply may answer only its newest suffix;
    /// earlier unanswered history remains requestable.
    pub since: Option<DateTime<Utc>>,
    /// Maximum bars wanted, the newest ones in the requested range. A page exceeding this
    /// count is rejected as [`FeedError::InvalidData`], not truncated.
    pub count: usize,
    /// Include extended hours, with the same meaning as [`HistoryRequest::extended_hours`].
    pub extended_hours: bool,
    /// Include overnight windows too, as in
    /// [`HistoryRequest::overnight_hours`]. Requires `extended_hours`.
    pub overnight_hours: bool,
    /// Use the same adjustment as [`HistoryRequest::adjusted`].
    pub adjusted: bool,
    /// Requested price currency or unit; see [`HistoryRequest::conversion`].
    pub conversion: Option<String>,
}

impl FootprintRequest {
    /// The latest `count` bars of `symbol` at `timeframe`, in rows of one tick of `tick_size`,
    /// with the other fields as [`HistoryRequest::new`] sets them. Assign
    /// [`before`](Self::before) and [`since`](Self::since) to bound the range.
    ///
    /// ```
    /// use egui_charts::data::FootprintRequest;
    /// use egui_charts::model::Timeframe;
    ///
    /// let request = FootprintRequest::new("ES", Timeframe::Min1, 300, 0.25);
    /// assert_eq!(request.ticks_per_row, 1);
    /// ```
    pub fn new(
        symbol: impl Into<String>,
        timeframe: Timeframe,
        count: usize,
        tick_size: f64,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            timeframe,
            clock: BarClock::new(timeframe),
            tick_size,
            ticks_per_row: 1,
            before: None,
            since: None,
            count,
            extended_hours: false,
            overnight_hours: false,
            adjusted: false,
            conversion: None,
        }
    }
}

/// Prepared footprint history, validated as [`Footprint::from_bars`] before it is displayed.
///
/// An available page covers every execution from its first bar's first instant (or an empty
/// page's `continue_before`) to `complete_before`, exclusive: the bar's open, or on a daily or
/// longer clock with a session the open of its first trading date, which can come before it, as
/// `data::resample_with_session` dates history. Missing bars in that range had no executions.
/// Use [`unavailable`](Self::unavailable) for a gap in the host's recording; do not describe
/// missing data as empty history. A bounded answer ends at the requested `before`, with the
/// executions of the bars that open before it, and may leave an earlier suffix request to
/// finish the range.
/// [`partial`](Self::partial) explicitly marks supplied bars with missing executions; only
/// the painter displays those rows. Unmarked slots retain the complete/known-empty contract.
///
/// Supply matching OHLC through [`Datafeed::history`]. Individual trades remain available
/// through [`Datafeed::trades`] for consumers such as the tape and volume bubbles.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FootprintPage {
    /// Unique, clock-aligned bars on the requested grid within the requested `[since, before)`
    /// range. Owned bars may arrive in any order; shared bars must be strictly chronological.
    /// Unknown-side volume stays separate from bid and ask.
    pub bars: FootprintBars,
    /// Exclusive end of the answered span, later than every supplied bar's first instant.
    /// On an available page, every eligible trade before this instant is included, and
    /// none at this instant is. Held or live trades at or after it continue the initial
    /// page; trade IDs do not order or define this boundary.
    /// If a snapshot ends partway through one timestamp, exclude that entire instant.
    /// A bounded answer must end at [`FootprintRequest::before`], and leaves out the trades of
    /// the bar opening there. Internal fills must be clock-aligned and do not move the initial
    /// prepared/live boundary.
    /// Partial pages require alignment even for the initial reply, closing every marked
    /// slot. An unmarked trading-date bar holding this instant may seed the live bar with
    /// its executions before the cutoff, as on an available page. This boundary does not
    /// certify the executions in marked slots.
    pub complete_before: DateTime<Utc>,
    /// Nothing exists before the oldest returned bar, or the requested boundary for an empty
    /// terminal page. This does not certify or suppress internal recording gaps.
    pub end_of_history: bool,
    /// Start of an empty answered span. An available page certifies no executions between
    /// this instant and `complete_before`; an unavailable page makes no such claim.
    /// Ignored when the page has bars.
    pub continue_before: Option<DateTime<Utc>>,
    available: bool,
    pub(crate) partial_slots: Option<Vec<DateTime<Utc>>>,
}

impl FootprintPage {
    /// A page containing every execution before `complete_before`, from its first bar on.
    ///
    /// ```
    /// use egui_charts::data::{FootprintBar, FootprintLevel, FootprintPage};
    /// let time = "2026-01-05T00:00:00Z".parse()?;
    /// let cutoff = "2026-01-05T00:01:00Z".parse()?;
    /// let mut bar = FootprintBar::empty(time);
    /// bar.levels.insert(100, FootprintLevel {
    ///     level: 100, unknown: 3.0, unknown_trades: 1, ..Default::default()
    /// });
    /// bar.unknown = 3.0;
    /// let page = FootprintPage::new(vec![bar], cutoff, true);
    /// assert_eq!(page.bars.len(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(
        bars: Vec<FootprintBar>,
        complete_before: DateTime<Utc>,
        end_of_history: bool,
    ) -> Self {
        Self {
            bars: FootprintBars::Owned(bars),
            complete_before,
            end_of_history,
            continue_before: None,
            available: true,
            partial_slots: None,
        }
    }

    /// A page that keeps its immutable owner alive instead of copying its price rows.
    /// Bars must be in strictly ascending order, unlike the owned constructor. Shared payload
    /// equality is owner identity. The same admission validation applies to both forms.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use chrono::{DateTime, Utc};
    /// use egui_charts::data::{
    ///     FootprintBarView, FootprintLevel, FootprintPage, FootprintRows, FootprintSource,
    /// };
    /// struct SavedBar { time: DateTime<Utc>, rows: [FootprintLevel; 1] }
    /// impl FootprintSource for SavedBar {
    ///     fn len(&self) -> usize { 1 }
    ///     fn bar(&self, index: usize) -> FootprintBarView<'_> {
    ///         assert_eq!(index, 0);
    ///         let mut bar = FootprintBarView::new(self.time, FootprintRows::Slice(&self.rows));
    ///         bar.unknown = 3.0;
    ///         bar
    ///     }
    /// }
    /// let owner = Arc::new(SavedBar {
    ///     time: "2026-01-05T00:00:00Z".parse()?,
    ///     rows: [FootprintLevel {
    ///         level: 100, unknown: 3.0, unknown_trades: 1, ..Default::default()
    ///     }],
    /// });
    /// let cutoff = "2026-01-05T00:01:00Z".parse()?;
    /// let page = FootprintPage::from_shared(owner.clone(), cutoff, true);
    /// let second_chart = page.clone();
    /// assert_eq!(page, second_chart); // Both retain the same immutable owner.
    /// assert_eq!(page.bars.iter().next().unwrap().unknown, 3.0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_shared(
        source: std::sync::Arc<dyn FootprintSource>,
        complete_before: DateTime<Utc>,
        end_of_history: bool,
    ) -> Self {
        Self {
            bars: FootprintBars::Shared(source),
            complete_before,
            end_of_history,
            continue_before: None,
            available: true,
            partial_slots: None,
        }
    }

    /// Recorded rows with explicitly incomplete bar slots, never repaired automatically.
    ///
    /// Admission requires nonempty bars and a nonempty, strictly increasing list of unique,
    /// clock-aligned opens, each identifying a supplied bar. The exclusive `complete_before`
    /// must also be aligned, including on the initial reply. Owned bars may be unordered;
    /// shared bars remain chronological. Invalid declarations are preserved here and rejected
    /// against the request before changing admitted history.
    ///
    /// Unmarked slots are complete (or confirmed quiet). Marked rows draw with a translated
    /// "Partial data" warning, but profiles, studies and replay exclude them, even if raw trades
    /// arrive later. Reload or rebind the feed to correct them. `end_of_history` concerns older
    /// recordings, not completeness. Unknown-side volume alone does not make a slot partial.
    ///
    /// ```
    /// use egui_charts::data::{FootprintBar, FootprintBars, FootprintLevel, FootprintPage};
    /// let time = "2026-01-05T00:00:00Z".parse()?;
    /// let cutoff = "2026-01-05T00:01:00Z".parse()?;
    /// let mut bar = FootprintBar::empty(time);
    /// bar.levels.insert(100, FootprintLevel {
    ///     level: 100, unknown: 3.0, unknown_trades: 1, ..Default::default()
    /// });
    /// bar.unknown = 3.0;
    /// let page = FootprintPage::partial(FootprintBars::Owned(vec![bar]), cutoff, true, vec![time]);
    /// assert!(!page.is_available());
    /// assert_eq!(page.partial_slots(), Some([time].as_slice()));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn partial(
        bars: FootprintBars,
        complete_before: DateTime<Utc>,
        end_of_history: bool,
        partial_slots: Vec<DateTime<Utc>>,
    ) -> Self {
        Self {
            bars,
            complete_before,
            end_of_history,
            continue_before: None,
            available: false,
            partial_slots: Some(partial_slots),
        }
    }

    /// Borrow the explicitly incomplete slot opens, without allocating.
    /// `None` distinguishes complete and unavailable pages from an explicit partial declaration.
    /// `Some([])` remains a partial declaration and is rejected during admission.
    pub fn partial_slots(&self) -> Option<&[DateTime<Utc>]> {
        self.partial_slots.as_deref()
    }

    /// A contiguous span the host cannot supply, without claiming that no executions occurred.
    ///
    /// The answer covers `[from, before)` and a bounded request requires `before` to equal
    /// its exclusive boundary. It carries no bars. Loading can continue before `from`;
    /// prepared rows for this span are not retried until refresh or reconnect. Complete trade
    /// history can still supply its executions.
    /// Invalid boundaries or a subsequently added bar are rejected during admission.
    ///
    /// ```
    /// use egui_charts::data::FootprintPage;
    /// let from = "2026-01-05T10:00:00Z".parse()?;
    /// let before = "2026-01-05T11:00:00Z".parse()?;
    /// let page = FootprintPage::unavailable(from, before);
    /// assert!(!page.is_available());
    /// assert!(page.bars.is_empty());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn unavailable(from: DateTime<Utc>, before: DateTime<Utc>) -> Self {
        Self {
            bars: FootprintBars::Owned(Vec::new()),
            complete_before: before,
            end_of_history: false,
            continue_before: Some(from),
            available: false,
            partial_slots: None,
        }
    }

    /// Whether the page certifies complete executions, including a confirmed-empty span.
    /// `false` describes unavailable history or explicit [`partial`](Self::partial) slots,
    /// distinguished by [`partial_slots`](Self::partial_slots), not pending work or an error.
    pub fn is_available(&self) -> bool {
        self.available
    }

    /// Sets [`continue_before`](Self::continue_before) for an empty page.
    pub fn with_continue_before(mut self, before: DateTime<Utc>) -> Self {
        self.continue_before = Some(before);
        self
    }
}

/// A request for one page of trades.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TradeRequest {
    /// Instrument identifier used by the host.
    pub symbol: String,
    /// Only trades strictly before this instant: the end of the range is exclusive. `None` is the
    /// initial load and asks for the latest trades.
    pub before: Option<DateTime<Utc>>,
    /// Only trades at or after this instant: the start of the range is inclusive; see
    /// [`HistoryRequest::since`]. `None` bounds the range by `count` alone.
    pub since: Option<DateTime<Utc>>,
    /// Trades wanted. Fewer is fine.
    pub count: usize,
    /// The currency or unit the host chose, in which the prices are wanted; see
    /// [`HistoryRequest::conversion`].
    pub conversion: Option<String>,
}

impl TradeRequest {
    /// The latest `count` trades of `symbol`, priced in the instrument's own currency. Assign
    /// [`before`](Self::before) and [`since`](Self::since) to bound the range.
    ///
    /// ```
    /// use egui_charts::data::TradeRequest;
    ///
    /// let request = TradeRequest::new("ES", 10_000);
    /// assert_eq!(request.before, None);
    /// ```
    pub fn new(symbol: impl Into<String>, count: usize) -> Self {
        Self {
            symbol: symbol.into(),
            before: None,
            since: None,
            count,
            conversion: None,
        }
    }
}

/// One page of trades. A page without trades ends scroll-back like `end_of_history` does, unless
/// it names where older trades continue with [`continue_before`](Self::continue_before).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct TradePage {
    /// Oldest first; trades sharing a time keep their order. They feed order flow only: bars come
    /// from [`Datafeed::history`]. The chart drops invalid trades and takes as many as its trade
    /// store has room for, up to the oldest trade it holds: later ones are left to the live stream.
    /// A trade with an [`id`](Tick::id) the chart already holds is dropped, so history and live
    /// trades join exactly when both carry ids. Without ids, only trades older than every held
    /// trade are taken, and live trades at or before the newest trade a page added are dropped:
    /// trades at the boundary instant may be lost, never counted twice.
    pub trades: Vec<Tick>,
    /// Nothing exists before the oldest returned trade.
    pub end_of_history: bool,
    /// On a page without trades: older trades exist, and the chart asks again for those before
    /// this instant, which must be earlier than `request.before`; see
    /// [`HistoryPage::continue_before`].
    pub continue_before: Option<DateTime<Utc>>,
}

impl TradePage {
    /// A page of `trades`, the last one when `end_of_history`.
    pub fn new(trades: Vec<Tick>, end_of_history: bool) -> Self {
        Self {
            trades,
            end_of_history,
            continue_before: None,
        }
    }

    /// Sets [`continue_before`](Self::continue_before).
    pub fn with_continue_before(mut self, before: DateTime<Utc>) -> Self {
        self.continue_before = Some(before);
        self
    }
}

/// One page of recorded depth for a symbol, using the same price and time grid as live columns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DepthRequest {
    /// Instrument requested.
    pub symbol: String,
    /// Columns opening strictly before this instant: the end of the range is exclusive. `None`
    /// is the initial load and asks for the latest columns.
    pub before: Option<DateTime<Utc>>,
    /// Columns opening at or after this instant: the start of the range is inclusive; see
    /// [`HistoryRequest::since`]. `None` bounds the range by `count` alone.
    pub since: Option<DateTime<Utc>>,
    /// Maximum columns wanted.
    pub count: usize,
    /// Cadence, row grouping and limits of the receiving store.
    pub config: DepthHistoryConfig,
    /// Price of one tick, finite and positive.
    pub tick_size: f64,
    /// The currency or unit the host chose, in which the prices are wanted; see
    /// [`HistoryRequest::conversion`].
    pub conversion: Option<String>,
}

impl DepthRequest {
    /// Requests the latest `count` columns using `config` and the instrument's `tick_size`.
    pub fn new(
        symbol: impl Into<String>,
        count: usize,
        config: DepthHistoryConfig,
        tick_size: f64,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            before: None,
            since: None,
            count,
            config,
            tick_size,
            conversion: None,
        }
    }
}

/// Recorded depth columns. Empty pages end paging, including when `end_of_history` is false,
/// unless they name where older columns continue with [`continue_before`](Self::continue_before).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DepthPage {
    /// Columns on the requested grid; held live columns win on overlap. Gaps remain gaps.
    pub columns: Vec<DepthColumn>,
    /// Nothing exists before the oldest returned column.
    pub end_of_history: bool,
    /// On a page without columns: older columns exist, and the chart asks again for those
    /// before this instant, which must be earlier than `request.before`; see
    /// [`HistoryPage::continue_before`].
    pub continue_before: Option<DateTime<Utc>>,
}

impl DepthPage {
    /// A page of `columns`, the last one when `end_of_history`.
    pub fn new(columns: Vec<DepthColumn>, end_of_history: bool) -> Self {
        Self {
            columns,
            end_of_history,
            continue_before: None,
        }
    }

    /// Sets [`continue_before`](Self::continue_before).
    pub fn with_continue_before(mut self, before: DateTime<Utc>) -> Self {
        self.continue_before = Some(before);
        self
    }
}

/// Facts about one symbol as labelled values, already formatted for display, in the order to
/// show them. Supply only what is known: the panel shows a section only when it has values.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct SymbolDetails {
    /// Key statistics, such as `("Market capitalization", "2.95T USD")`.
    pub statistics: Vec<(String, String)>,
    /// The company or contract profile, such as `("Sector", "Technology")`.
    pub profile: Vec<(String, String)>,
    /// A page about the instrument, linked beside its name.
    pub url: Option<String>,
    /// What the instrument is, such as `"Technology • Software"`, shown under its name.
    pub category: Option<String>,
}

impl SymbolDetails {
    /// Details made of `statistics` and `profile`.
    pub fn new(statistics: Vec<(String, String)>, profile: Vec<(String, String)>) -> Self {
        Self {
            statistics,
            profile,
            url: None,
            category: None,
        }
    }

    /// Sets [`url`](Self::url).
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// Sets [`category`](Self::category).
    pub fn with_category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }
}

/// A live subscription: push its updates into `sink` until [`Datafeed::unsubscribe`] gets `id`.
#[derive(Debug)]
#[non_exhaustive]
pub struct Subscription {
    /// Identifier passed back to the feed when unsubscribing.
    pub id: SubscriptionId,
    /// Instrument identifier used by the host.
    pub symbol: String,
    /// Bar interval requested from the feed.
    pub timeframe: Timeframe,
    /// The same calendar boundaries supplied to history requests.
    pub clock: BarClock,
    /// Include the instrument's pre-market and post-market windows as well as regular hours.
    pub extended_hours: bool,
    /// Include overnight windows too, as in
    /// [`HistoryRequest::overnight_hours`]. Requires `extended_hours`.
    pub overnight_hours: bool,
    /// Use the same adjustment as [`HistoryRequest::adjusted`].
    pub adjusted: bool,
    /// The currency or unit the host chose, in which the updates are wanted; see
    /// [`HistoryRequest::conversion`].
    pub conversion: Option<String>,
    /// Destination for updates; stop publishing when it becomes inactive.
    pub sink: Sink,
}

impl Subscription {
    /// Live updates of `symbol` at `timeframe` into `sink`: regular hours, unadjusted and in the
    /// instrument's own currency, on the UTC calendar of [`BarClock::new`], as
    /// [`HistoryRequest::new`] sets them. Its [`id`](Self::id) is the sink's, which every clone of
    /// `sink` shares, so a feed can forward a subscription it received by building another one on
    /// `subscription.sink.clone()`.
    /// Assign [`clock`](Self::clock) and the other fields to match a chart. A [`SinkReader`]
    /// builds a sink outside a chart, to test [`Datafeed::subscribe`]; give it the same clock.
    ///
    /// ```
    /// use egui_charts::data::{
    ///     Datafeed, FeedStatus, HistoryPage, HistoryRequest, Reply, SinkReader, Subscription,
    /// };
    /// use egui_charts::model::{Tick, Timeframe};
    ///
    /// /// Reports the stream live and pushes two trades.
    /// struct Exchange;
    ///
    /// impl Datafeed for Exchange {
    ///     fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
    ///         reply.send(Ok(HistoryPage::default()));
    ///     }
    ///
    ///     fn subscribe(&self, subscription: Subscription) {
    ///         let sink = subscription.sink;
    ///         sink.set_status(FeedStatus::Live);
    ///         let at = |time: &str| time.parse().expect("a valid time");
    ///         sink.push_tick(Tick::new(at("2026-01-05T15:00:20Z"), 100.0, 2.0, None));
    ///         sink.push_tick(Tick::new(at("2026-01-05T15:00:40Z"), 101.0, 1.0, None));
    ///     }
    /// }
    ///
    /// let (reader, sink) = SinkReader::new("ES", Timeframe::Min1, None);
    /// let probe = sink.clone();
    /// Exchange.subscribe(Subscription::new("ES", Timeframe::Min1, sink));
    /// let updates = reader.take();
    /// assert_eq!(updates.status, Some(FeedStatus::Live));
    /// let [bar] = updates.bars.as_slice() else {
    ///     panic!("one bar, got {:?}", updates.bars);
    /// };
    /// assert_eq!(bar.time, "2026-01-05T15:00:00Z".parse::<chrono::DateTime<chrono::Utc>>()?);
    /// assert_eq!(
    ///     (bar.open, bar.high, bar.low, bar.close, bar.volume),
    ///     (100.0, 101.0, 100.0, 101.0, 3.0)
    /// );
    /// assert!(reader.take().bars.is_empty());
    /// drop(reader);
    /// assert!(!probe.is_active());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(symbol: impl Into<String>, timeframe: Timeframe, sink: Sink) -> Self {
        Self {
            id: sink.id,
            symbol: symbol.into(),
            timeframe,
            clock: BarClock::new(timeframe),
            extended_hours: false,
            overnight_hours: false,
            adjusted: false,
            conversion: None,
            sink,
        }
    }
}

/// Identifies a subscription. Unique within the process, so one feed can serve many charts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubscriptionId(u64);

/// Identifies one chart feed attachment: the binding between a chart (or one other-symbol
/// study series) and a [`Datafeed`], as seen by [`Reply::view_id`] and [`Sink::view_id`].
///
/// Unique within the process and opaque. Every history reply and live sink of one attachment
/// reports the same id, so a feed serving two charts of the same symbol and interval can tell
/// their requests apart. The id changes when `Chart::set_feed` binds a new feed, and each
/// other-symbol study series has its own. It does **not** change when the chart's symbol or
/// interval does, so a provider must still match the request's symbol and interval, never the
/// id alone, before tying a pending reply to a subscription. Replies that no chart requested
/// (storage, chats, alerts) carry an id of their own that matches no sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(u64);

/// Connection state of a live subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FeedStatus {
    /// A connection attempt is in progress.
    Connecting,
    /// The feed reports live data.
    Live,
    /// The connection is closed.
    Disconnected,
}

/// Why a feed or another service could not answer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FeedError {
    /// The feed or service does not offer this request.
    NotSupported,
    /// The service could not find the requested instrument.
    SymbolNotFound(String),
    /// The service has limited the request rate.
    RateLimited {
        /// Suggested delay before retrying, when supplied by the service.
        retry_after: Option<Duration>,
    },
    /// A transport error with a service-supplied message.
    Network(String),
    /// Invalid input or data, described by the service.
    InvalidData(String),
    /// The feed or service dropped a [`Reply`] without answering.
    Unanswered,
    /// A service error outside the other categories.
    Other(String),
}

impl FeedError {
    /// Whether retrying the same request can succeed without changing its inputs.
    pub fn is_recoverable(&self) -> bool {
        matches!(
            self,
            Self::Network(_) | Self::RateLimited { .. } | Self::Unanswered
        )
    }
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSupported => f.write_str("not supported"),
            Self::SymbolNotFound(symbol) => write!(f, "symbol not found: {symbol}"),
            Self::RateLimited {
                retry_after: Some(after),
            } => write!(f, "rate limited, retry after {after:?}"),
            Self::RateLimited { retry_after: None } => f.write_str("rate limited"),
            Self::Network(message) => write!(f, "network error: {message}"),
            Self::InvalidData(message) => write!(f, "invalid data: {message}"),
            Self::Unanswered => f.write_str("no answer"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl Error for FeedError {}

/// What the chart knows about one series' feed, for the application to show or log.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct FeedState {
    /// Last status pushed by the feed. `None` without a live subscription.
    pub status: Option<FeedStatus>,
    /// Catalog-change notifications received for this subscription, for host search refreshes.
    pub symbol_catalog_revision: u64,
    /// Whether a historical page is being requested, including while the chart waits for the
    /// symbol to resolve before asking for one.
    pub loading_history: bool,
    /// Whether the feed has reported that no older history remains.
    pub history_complete: bool,
    /// Whether no older trades remain to be loaded: the feed reported the end, answered nothing
    /// new, does not offer trades or the trade store is full.
    pub trade_history_complete: bool,
    /// Whether no older depth columns remain to be loaded.
    pub depth_history_complete: bool,
    /// Most recent feed error, when present.
    pub last_error: Option<FeedError>,
    /// Bars and ticks dropped by validation: non-finite values, a high or low on the wrong side of
    /// the open and close, negative volume, a tick or history bar that would overflow its slot's
    /// volume, or a time too far ahead of the feed's clock (see `Sink::set_server_time`).
    pub rejected_bars: u64,
    /// Trades older than the last accepted execution or forming bar, dropped.
    pub late_ticks: u64,
    /// Trades whose id is among those of the last trades the subscription folded, as many as its
    /// trade store holds, dropped: a feed replaying its last trades after a reconnect.
    pub repeated_ticks: u64,
    /// Order book snapshots and deltas dropped by validation: a non-finite price or size, a
    /// negative size. Each one clears the book until the feed pushes a new snapshot.
    pub rejected_depth: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_services_require_a_report_and_respect_both_lists() {
        use FeedService::{Depth, OrderDepth, Trades};

        for (feed, symbol, service, expected) in [
            (None, None, Depth, false),
            (Some(vec![Depth]), None, Depth, true),
            (Some(vec![Depth]), Some(vec![]), Depth, false),
            (None, Some(vec![Depth]), Depth, true),
            (Some(vec![Trades]), Some(vec![Depth]), Depth, false),
            (
                Some(vec![Depth, OrderDepth]),
                Some(vec![Depth]),
                Depth,
                true,
            ),
            (
                Some(vec![Depth, OrderDepth]),
                Some(vec![Depth]),
                OrderDepth,
                false,
            ),
            (Some(vec![]), Some(vec![Depth]), Depth, false),
            (Some(vec![]), None, Depth, false),
            (None, Some(vec![]), Depth, false),
            (None, Some(vec![Trades]), Depth, false),
            (Some(vec![Depth]), Some(vec![Trades]), Depth, false),
            (Some(vec![Trades]), None, Trades, true),
        ] {
            let mut capabilities = FeedCapabilities::new();
            if let Some(services) = feed {
                capabilities = capabilities.with_services(services);
            }
            let mut instrument = Instrument::new("A");
            if let Some(services) = symbol {
                instrument = instrument.with_services(services);
            }
            assert_eq!(
                capabilities.declares(service, &instrument),
                expected,
                "feed {:?}, symbol {:?}, service {service:?}",
                capabilities.services,
                instrument.services,
            );
        }

        assert!(FeedCapabilities::new().offers(Depth));
        assert!(!FeedCapabilities::new().with_services([]).offers(Depth));
    }
}
