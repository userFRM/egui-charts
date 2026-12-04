//! The order book over time, for liquidity heatmaps: columns of resting size per price row on a
//! fixed time grid. The newest columns keep the grid's cadence; older ones merge in pairs, so the
//! history reaches far back in bounded memory.

use super::FeedError;
use super::depth::Book;
use super::{OrderQueue, RestingOrder};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

/// Resolutions a history keeps: the newest columns, then columns merged from two of them, from
/// four, and so on up to 128.
const TIERS: usize = 8;

/// How a [`DepthHistory`] samples the order book.
///
/// A column holds at most `rows` rows per side of 24 bytes each, 32 when it samples individual
/// orders, and the history at most `columns * 8` columns: about 24 MB with the defaults, or
/// 32 MB sampling individual orders (see [`max_memory`](Self::max_memory)), which span at least
/// 42 hours (see [`span`](Self::span)).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DepthHistoryConfig {
    /// Length of a column. The book is sampled at the end of every period of this length counted
    /// from the Unix epoch, and the sample stands for the whole period. A period that ends while
    /// the book waits for a snapshot, before the first one or after a sequence gap or an unusable
    /// update, has no column. At least a millisecond; one second by default.
    pub cadence: TimeDelta,
    /// Price rows kept per side of each column, those nearest the best bid and ask. 100 by
    /// default.
    pub rows: usize,
    /// Ticks of the instrument's tick size grouped into one price row, their sizes summed. 1 by
    /// default.
    pub ticks_per_row: u32,
    /// Columns kept at each of 8 resolutions. The newest `columns` columns are samples; when there
    /// are more, the two oldest merge into one, and the merged columns overflow into the next
    /// resolution in the same way. At least 2; 600 by default, or chosen for a retention by
    /// [`with_retention`](Self::with_retention).
    pub columns: usize,
    /// How long to keep columns, measured back from the newest column's end. Columns ending at
    /// or before that cutoff leave on the next sample or page, and the chart requests no depth
    /// page before it. Must be positive. `None`, the default, keeps every column the tiers hold.
    /// [`with_retention`](Self::with_retention) also chooses [`columns`](Self::columns).
    pub retention: Option<TimeDelta>,
    /// Sample the individual resting orders this filter accepts, summed into rows, instead of
    /// the aggregate prices the feed sends, and record the largest of them in each row (see
    /// [`DepthColumn::largest_bid_orders`]); `Some(OrderFilter::default())` samples every order.
    /// Needs a feed that sends order events, see
    /// [`Sink::push_order_event`](crate::data::Sink::push_order_event): with aggregate depth only
    /// no column is sampled, and a period in which the filter cannot be applied (see
    /// [`OrderFilterUnavailable`](crate::data::OrderFilterUnavailable)) has no column. `None`
    /// samples the aggregate book.
    pub orders: Option<crate::data::OrderFilter>,
}

impl Default for DepthHistoryConfig {
    fn default() -> Self {
        Self {
            cadence: TimeDelta::seconds(1),
            rows: 100,
            ticks_per_row: 1,
            columns: 600,
            retention: None,
            orders: None,
        }
    }
}

impl DepthHistoryConfig {
    /// Keeps columns for `retention`, choosing the fewest [`columns`](Self::columns) per tier
    /// that span that time after continuous sampling, at least 2. Set [`cadence`](Self::cadence)
    /// first. `None` restores the default 600 columns. A non-positive retention or cadence only
    /// sets `retention`; [`DepthHistory::new`] rejects invalid configurations.
    ///
    /// ```
    /// use chrono::TimeDelta;
    /// use egui_charts::data::DepthHistoryConfig;
    ///
    /// let config = DepthHistoryConfig::default().with_retention(Some(TimeDelta::hours(1)));
    /// assert_eq!(config.columns, 15);
    /// assert_eq!(config.span(), TimeDelta::hours(1));
    /// ```
    pub fn with_retention(mut self, retention: Option<TimeDelta>) -> Self {
        let cadence = nanos(self.cadence);
        match retention.map(nanos) {
            None => self.columns = Self::default().columns,
            Some(wanted) if wanted > 0 && cadence > 0 => {
                // Full tiers hold at least 255 * columns - 127 cadences.
                let cadences = (wanted + cadence - 1) / cadence;
                self.columns = usize::try_from((cadences + 127 + 254) / 255)
                    .unwrap_or(usize::MAX)
                    .max(2);
            }
            Some(_) => {}
        }
        self.retention = retention;
        self
    }

    /// The time covered after continuous sampling: `cadence * (255 * columns - 127)`, the least
    /// the eight full tiers hold, limited by [`retention`](Self::retention) when set. About
    /// 42 hours and 28 minutes by default. Large configurations saturate at [`TimeDelta::MAX`].
    pub fn span(&self) -> TimeDelta {
        let cadences = (self.columns as i128)
            .saturating_mul(255)
            .saturating_sub(127)
            .max(0);
        let full = delta(nanos(self.cadence).saturating_mul(cadences));
        self.retention.map_or(full, |retention| retention.min(full))
    }

    /// Estimated maximum heap bytes for full tiers and `rows` rows per side, including largest
    /// orders when [`orders`](Self::orders) is set. Excludes allocator overhead; about 24 MB by
    /// default. Saturates at [`usize::MAX`] for large configurations.
    pub fn max_memory(&self) -> usize {
        let largest = if self.orders.is_some() {
            size_of::<f64>()
        } else {
            0
        };
        let rows = self
            .rows
            .saturating_mul(size_of::<(i64, f64)>() + size_of::<f64>() + largest)
            .saturating_mul(2);
        // The column, its shared counts and the pointer a tier holds.
        let column =
            size_of::<DepthColumn>() + 2 * size_of::<usize>() + size_of::<Arc<DepthColumn>>();
        self.columns
            .saturating_mul(TIERS)
            .saturating_mul(column.saturating_add(rows))
    }

    /// Page size and limit of sampled columns waiting for a frame. Retention lowers tier
    /// capacity, but keeps at least 600 here to preserve paging speed and hidden charts.
    pub(crate) fn page_columns(&self) -> usize {
        if self.retention.is_some() {
            self.columns.max(Self::default().columns)
        } else {
            self.columns
        }
    }
}

/// The resting size at each price row of the book over `[time, time + span)`, and the largest
/// individual order in each row when the history samples individual orders.
///
/// ```
/// use egui_charts::data::DepthColumn;
///
/// let mut column = DepthColumn::default();
/// column.bids = vec![(100, 5.0)];
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DepthColumn {
    /// Start of the column, on the cadence grid.
    pub time: DateTime<Utc>,
    /// Length of the column: a whole number of cadences. A sample spans more than one cadence
    /// when the book did not change for longer, and a merged column spans the two it merged.
    pub span: TimeDelta,
    /// Bid rows, best first, as `(row, size)`: the row is the price in integer ticks of the
    /// instrument's tick size divided by `ticks_per_row`, rounded down, and the size is the
    /// resting size of the row's ticks, averaged over the span. A merged column keeps the rows of
    /// both columns, so its first row is the best bid of either.
    pub bids: Vec<(i64, f64)>,
    /// Ask rows, best first, as in [`bids`](Self::bids).
    pub asks: Vec<(i64, f64)>,
    /// For a column sampled from individual orders (see [`DepthHistoryConfig::orders`]), the size
    /// of the largest accepted order in each row of [`bids`](Self::bids), in the same order, or 0
    /// for a row in which no order is known. A merged column keeps the larger of the two at each
    /// row, so the value can exceed the row's size averaged over the span. Empty for a column of
    /// aggregate depth, whose orders are not known.
    pub largest_bid_orders: Vec<f64>,
    /// The largest accepted order in each row of [`asks`](Self::asks), as in
    /// [`largest_bid_orders`](Self::largest_bid_orders).
    pub largest_ask_orders: Vec<f64>,
    /// Sum of resting size times its observed age in seconds, one per bid row. Empty when the
    /// source did not record ages. New size starts at zero; reductions keep the surviving size's
    /// average age. Aggregate depth cannot identify which individual orders survived. A snapshot
    /// starts observation at zero unless an order-level source supplies placement times, and a
    /// sequence gap resets observation. Compaction averages these moments
    /// over time, like resting size, so changing the view never restarts observation.
    pub bid_size_seconds: Vec<f64>,
    /// Ask-row size times observed age, as in [`bid_size_seconds`](Self::bid_size_seconds).
    pub ask_size_seconds: Vec<f64>,
}

/// Columns of the order book of one chart, oldest first. Turn it on with
/// `Chart::set_depth_history` and read it with `Chart::depth_history`.
///
/// ```
/// use egui_charts::data::{DepthHistory, DepthHistoryConfig};
///
/// let mut config = DepthHistoryConfig::default();
/// config.ticks_per_row = 4;
/// let history = DepthHistory::new(config).unwrap();
/// assert_eq!(history.columns().count(), 0);
/// ```
#[derive(Clone, Debug)]
pub struct DepthHistory {
    config: DepthHistoryConfig,
    /// Column `k` holds columns merged from up to `2^k` samples, oldest first. Every column of a
    /// tier is older than those of the tiers before it.
    /// Shared, so that a heatmap tells a column it drew from a new one by identity instead of
    /// keeping a copy of every column to compare with.
    tiers: Vec<VecDeque<Arc<DepthColumn>>>,
}

impl DepthHistory {
    /// An empty history, or an error if `config` breaks one of its limits.
    pub fn new(config: DepthHistoryConfig) -> Result<Self, FeedError> {
        if config.cadence < TimeDelta::milliseconds(1) {
            return Err(FeedError::InvalidData(format!(
                "depth history cadence must be at least one millisecond, got {}",
                config.cadence
            )));
        }
        if config.rows == 0 {
            return Err(FeedError::InvalidData(
                "depth history rows must be at least 1, got 0".into(),
            ));
        }
        if config.ticks_per_row == 0 {
            return Err(FeedError::InvalidData(
                "depth history ticks_per_row must be at least 1, got 0".into(),
            ));
        }
        if config.columns < 2 {
            return Err(FeedError::InvalidData(format!(
                "depth history columns must be at least 2, got {}",
                config.columns
            )));
        }
        if let Some(retention) = config.retention.filter(|r| *r <= TimeDelta::zero()) {
            return Err(FeedError::InvalidData(format!(
                "depth history retention must be positive, got {retention}"
            )));
        }
        Ok(Self {
            config,
            tiers: vec![VecDeque::new(); TIERS],
        })
    }

    /// The configuration the history samples with.
    pub fn config(&self) -> &DepthHistoryConfig {
        &self.config
    }

    /// Every column, oldest first. Consecutive columns are adjacent unless the chart lost columns
    /// or the book could not be sampled between them, see [`DepthHistoryConfig::cadence`] and
    /// [`DepthHistoryConfig::orders`].
    pub fn columns(&self) -> impl DoubleEndedIterator<Item = &DepthColumn> {
        self.shared().map(Arc::as_ref)
    }

    /// The columns of [`columns`](Self::columns), shared. A column is replaced, never changed, so
    /// a clone of the same `Arc` is the same column.
    pub(crate) fn shared(&self) -> impl DoubleEndedIterator<Item = &Arc<DepthColumn>> {
        self.tiers.iter().rev().flatten()
    }

    /// Merges a historical page, preserving every held column on overlap and keeping time gaps.
    /// Older columns merge to the oldest tier's resolution, and columns that fill a gap to the
    /// resolution of the tier they join; either completes a short held column right after it.
    /// Full columns merge only when their tier overflows.
    /// Columns must use this history's grid and sorted, unique rows, with finite non-negative
    /// sizes and at most `config.rows` per side. Invalid pages leave the history unchanged.
    /// A side's largest orders, if it has any, are one per row, finite and not negative.
    /// Memory remains bounded by the configured tiers. Returns the number of input columns
    /// retained, including those merged to a coarser resolution. Columns beyond the oldest
    /// tier's capacity or older than the [`retention`](DepthHistoryConfig::retention) are dropped
    /// and do not count.
    pub fn merge_page(&mut self, mut page: Vec<DepthColumn>) -> Result<usize, FeedError> {
        let cadence = self.config.cadence;
        let valid_side = |side: &[(i64, f64)], largest: &[f64], ages: &[f64], bid: bool| {
            side.len() <= self.config.rows
                && (largest.is_empty() || largest.len() == side.len())
                && (ages.is_empty() || ages.len() == side.len())
                && side
                    .iter()
                    .map(|(_, size)| size)
                    .chain(largest)
                    .chain(ages)
                    .all(|size| size.is_finite() && *size >= 0.0)
                && side.windows(2).all(|w| {
                    if bid {
                        w[0].0 > w[1].0
                    } else {
                        w[0].0 < w[1].0
                    }
                })
        };
        if page.iter().any(|c| {
            start(c.time, cadence) != Some(c.time)
                || c.span <= TimeDelta::zero()
                || c.span
                    .num_nanoseconds()
                    .zip(cadence.num_nanoseconds())
                    .is_none_or(|(span, cadence)| span % cadence != 0)
                || c.time.checked_add_signed(c.span).is_none()
                || !valid_side(&c.bids, &c.largest_bid_orders, &c.bid_size_seconds, true)
                || !valid_side(&c.asks, &c.largest_ask_orders, &c.ask_size_seconds, false)
        }) {
            return Err(FeedError::InvalidData(
                "invalid historical depth columns".into(),
            ));
        }
        page.sort_by_key(|c| c.time);
        let mut held: Vec<_> = self.shared().cloned().collect();
        let mut accepted = Vec::new();
        for column in page {
            let at = held.partition_point(|c| c.time < column.time);
            let overlaps = (at > 0 && held[at - 1].time + held[at - 1].span > column.time)
                || held
                    .get(at)
                    .is_some_and(|c| c.time < column.time + column.span);
            if !overlaps {
                let column = Arc::new(column);
                held.insert(at, Arc::clone(&column));
                accepted.push(column);
            }
        }
        if accepted.is_empty() {
            return Ok(0);
        }
        let mut older = 0;
        if let Some(k) = self.tiers.iter().rposition(|tier| !tier.is_empty()) {
            older = accepted.partition_point(|c| c.time < self.tiers[k][0].time);
            let held = std::mem::take(&mut self.tiers[k]);
            self.tiers[k] = self.merge_run(k, accepted[..older].iter().cloned().collect(), held);
        }
        // Columns that fill a gap are placed by span and age, as live corrections are; runs of
        // them finer than their tier then merge to its resolution, as older columns do above.
        let placed: Vec<_> = accepted[older..]
            .iter()
            .map(|column| (self.insert_column(Arc::clone(column)), column))
            .collect();
        let cadence = self.config.cadence;
        let finer =
            |(tier, column): &(usize, &Arc<DepthColumn>)| resolution(cadence, column.span) < *tier;
        for run in placed
            .chunk_by(|a, b| a.0 == b.0 && finer(a) == finer(b) && a.1.time + a.1.span == b.1.time)
        {
            let (tier, first) = run[0];
            if finer(&run[0]) {
                let at = self.tiers[tier].partition_point(|c| c.time < first.time);
                let mut after = self.tiers[tier].split_off(at);
                let columns = after.drain(..run.len()).collect();
                let mut merged = self.merge_run(tier, columns, after);
                self.tiers[tier].append(&mut merged);
            }
        }
        self.compact();
        self.retain_recent();
        let oldest = self.columns().next().expect("accepted columns").time;
        Ok(accepted.len() - accepted.partition_point(|c| c.time < oldest))
    }

    #[cfg(feature = "widget")]
    pub(crate) fn clear(&mut self) {
        self.tiers.iter_mut().for_each(VecDeque::clear);
    }

    /// Live columns supersede overlapping history, including a page answered in the same drain.
    pub(crate) fn push(&mut self, column: impl Into<Arc<DepthColumn>>) {
        let column = column.into();
        if self
            .columns()
            .next_back()
            .is_some_and(|last| last.time + last.span > column.time)
        {
            let end = column.time + column.span;
            for tier in &mut self.tiers {
                tier.retain(|c| c.time >= end || c.time + c.span <= column.time);
            }
            self.insert_column(column);
        } else {
            self.tiers[0].push_back(column);
        }
        self.compact();
        self.retain_recent();
    }

    /// Columns wholly before this instant are outside the retention.
    fn retention_cutoff(&self) -> Option<DateTime<Utc>> {
        let newest = self.columns().next_back()?;
        (newest.time + newest.span).checked_sub_signed(self.config.retention?)
    }

    /// First cadence period that a historical page can still contribute to.
    #[cfg(feature = "widget")]
    pub(crate) fn retention_start(&self) -> Option<DateTime<Utc>> {
        start(self.retention_cutoff()?, self.config.cadence)
    }

    /// Reconfigures the tiers and immediately removes columns outside the chosen retention.
    #[cfg(feature = "widget")]
    pub(crate) fn set_retention(&mut self, retention: Option<TimeDelta>) {
        self.config = self.config.clone().with_retention(retention);
        self.compact();
        self.retain_recent();
    }

    fn retain_recent(&mut self) {
        let Some(cutoff) = self.retention_cutoff() else {
            return;
        };
        for tier in self.tiers.iter_mut().rev() {
            while tier.front().is_some_and(|c| c.time + c.span <= cutoff) {
                tier.pop_front();
            }
            if !tier.is_empty() {
                break;
            }
        }
    }

    /// Places a column by its span, constrained by the ages of the held tiers, and returns its
    /// tier. Older live corrections join the oldest occupied tier, leaving the newer resolutions
    /// intact.
    fn insert_column(&mut self, column: Arc<DepthColumn>) -> usize {
        let tier = if let Some(k) = self.tiers.iter().rposition(|tier| !tier.is_empty())
            && column.time < self.tiers[k][0].time
        {
            k
        } else {
            let lower = self
                .tiers
                .iter()
                .rposition(|tier| tier.back().is_some_and(|c| c.time > column.time))
                .unwrap_or(0);
            let upper = self
                .tiers
                .iter()
                .position(|tier| tier.front().is_some_and(|c| c.time < column.time))
                .unwrap_or(TIERS - 1);
            resolution(self.config.cadence, column.span).clamp(lower, upper)
        };
        let at = self.tiers[tier].partition_point(|c| c.time < column.time);
        self.tiers[tier].insert(at, column);
        tier
    }

    /// `columns`, new and oldest first, merged to the resolution of `tier` and followed by
    /// `after`, the columns of that tier after them: the newest first complete a short column at
    /// the front of `after`, then the rest merge in pairs `tier` times, working back from `after`
    /// and leaving a short column at the oldest end.
    fn merge_run(
        &self,
        tier: usize,
        mut columns: VecDeque<Arc<DepthColumn>>,
        mut after: VecDeque<Arc<DepthColumn>>,
    ) -> VecDeque<Arc<DepthColumn>> {
        // Complete a short boundary before it consumes a whole slot of the tier.
        if let Some(span) = self.config.cadence.checked_mul(1 << tier) {
            while columns
                .back()
                .zip(after.front())
                .is_some_and(|(older, newer)| {
                    older.time + older.span == newer.time && older.span + newer.span <= span
                })
            {
                let older = columns.pop_back().expect("an older column");
                let newer = after.pop_front().expect("a newer column");
                after.push_front(Arc::new(merge(&older, &newer, self.config.rows)));
            }
        }
        // Work back from the boundary, leaving a short column at the oldest end.
        for _ in 0..tier {
            let mut merged = VecDeque::new();
            while let Some(newer) = columns.pop_back() {
                let column = match columns.back() {
                    Some(older) if older.time + older.span == newer.time => {
                        let older = columns.pop_back().expect("an older column");
                        Arc::new(merge(&older, &newer, self.config.rows))
                    }
                    _ => newer,
                };
                merged.push_front(column);
            }
            columns = merged;
        }
        columns.append(&mut after);
        columns
    }

    /// Promotes only overflow, keeping columns in all other tiers at their held resolution.
    fn compact(&mut self) {
        for tier in 0..TIERS {
            while self.tiers[tier].len() > self.config.columns {
                let older = self.tiers[tier].pop_front().expect("a full tier");
                if tier == TIERS - 1 {
                    continue;
                }
                // A column lost between the two would be averaged over the time it does not cover.
                let merged = match self.tiers[tier].front() {
                    Some(newer) if older.time + older.span == newer.time => {
                        let newer = self.tiers[tier].pop_front().expect("a newer column");
                        Arc::new(merge(&older, &newer, self.config.rows))
                    }
                    _ => older,
                };
                self.tiers[tier + 1].push_back(merged);
            }
        }
    }
}

/// Size resting since `at`, in Unix nanoseconds, with its size-weighted age in seconds then.
#[derive(Clone)]
struct Aged {
    size: f64,
    moment: f64,
    at: i64,
}

impl Aged {
    fn fresh(size: f64, at: i64) -> Self {
        Self {
            size,
            moment: 0.0,
            at,
        }
    }

    /// Size times age at `ts`: the size held since `at` aged with it.
    fn moment(&self, ts: i64) -> f64 {
        // Whole seconds plus the fraction, as `TimeDelta::as_seconds_f64` adds them.
        let elapsed = ts.saturating_sub(self.at).max(0);
        let seconds = (elapsed / 1_000_000_000) as f64 + (elapsed % 1_000_000_000) as f64 / 1e9;
        (self.moment + self.size * seconds).min(f64::MAX)
    }

    /// Holds `size` from `ts`: added size starts at zero, a reduction keeps its share of the age.
    fn set(&mut self, ts: i64, size: f64) {
        let aged = self.moment(ts);
        self.moment = if size < self.size {
            aged * (size / self.size)
        } else {
            aged
        };
        (self.size, self.at) = (size, ts);
    }
}

/// An order seen in the queue, with the row it rests in.
#[derive(Clone)]
struct ObservedOrder {
    side: usize,
    row: i64,
    aged: Aged,
}

/// Samples a book into columns on the grid of a [`DepthHistoryConfig`].
#[derive(Clone)]
pub(crate) struct Sampler {
    pub(crate) config: DepthHistoryConfig,
    /// Start and end of the period of the last update, whose sample is not taken yet.
    open: Option<(DateTime<Utc>, DateTime<Utc>)>,
    observed: Option<DateTime<Utc>>,
    /// Time of the last observation whose open interval the chart has not been sent yet.
    pending: Option<DateTime<Utc>>,
    /// An update went unobserved, so the next observation reads the whole book.
    stale: bool,
    /// Every row of aggregate depth, by side: at most as many as the book has levels.
    resting: [BTreeMap<i64, Aged>; 2],
    /// Reused distinct row keys of one side's changed levels.
    changed: Vec<i64>,
    /// Every order of an order-level source, by id, observed whatever the filter.
    orders: HashMap<u64, ObservedOrder>,
}

impl Sampler {
    pub(crate) fn new(config: DepthHistoryConfig) -> Self {
        Self {
            config,
            open: None,
            observed: None,
            pending: None,
            stale: false,
            resting: Default::default(),
            changed: Vec::new(),
            orders: HashMap::new(),
        }
    }

    /// Conservative payload estimate for replay checkpoints, including tree node overhead.
    pub(crate) fn clone_bytes(&self) -> usize {
        self.resting
            .iter()
            .map(|side| side.len().saturating_mul(64))
            .fold(self.orders.len().saturating_mul(128), usize::saturating_add)
            .saturating_add(self.changed.len().saturating_mul(size_of::<i64>()))
    }

    /// Whether an update stamped `ts` opens a period after the open one, so that `sample` reads
    /// the book.
    pub(crate) fn due(&self, ts: DateTime<Utc>) -> bool {
        self.open.is_some_and(|(_, end)| ts >= end)
    }

    /// The book cannot be sampled: the period that was open has no column, nor does the time until
    /// the next sample.
    pub(crate) fn lose(&mut self) {
        self.open = None;
        self.observed = None;
        self.pending = None;
        self.resting = Default::default();
        self.orders.clear();
    }

    /// Called before `book` applies an update stamped `ts`. When the update opens a later period,
    /// returns the book as it stood since the end of the open period's last update: one column
    /// from the open period to the update's. An update stamped before the open period's start
    /// samples nothing. `None` also for a book without a tick size or a snapshot: the periods up
    /// to the update's have no column, and the update's period opens. `largest` holds the largest
    /// order at each price of the orders `book` sums and gives the column's largest orders; `None`
    /// for aggregate depth, whose columns record none. `queue` holds those orders, with the time
    /// `book` filtered them at.
    pub(crate) fn sample(
        &mut self,
        ts: DateTime<Utc>,
        book: &Book,
        largest: Option<&Book>,
        queue: Option<(&OrderQueue, DateTime<Utc>)>,
    ) -> Option<DepthColumn> {
        if self.open.is_some_and(|(_, end)| ts < end) {
            return None;
        }
        let period = start(ts, self.config.cadence)?;
        let end = period.checked_add_signed(self.config.cadence)?;
        let (open, _) = self.open.replace((period, end))?;
        self.column(open, period - open, period, book, largest, queue)
    }

    /// An update the book applied is not observed, so the next observation reads it whole.
    pub(crate) fn skip(&mut self) {
        self.stale = true;
    }

    /// The time an update stamped `ts` is observed at: sequence order owns the book, so a late
    /// exchange timestamp cannot rewind the age clock. `None` loses the book for a time beyond
    /// nanosecond timestamps, which no cadence period can hold either.
    fn observe_at(&mut self, ts: DateTime<Utc>) -> Option<(DateTime<Utc>, i64)> {
        let ts = ts.max(self.observed.unwrap_or(ts));
        let Some(nanos) = ts.timestamp_nanos_opt() else {
            self.lose();
            return None;
        };
        (self.observed, self.pending) = (Some(ts), Some(ts));
        Some((ts, nanos))
    }

    /// Observes aggregate rows after an update: the rows of the changed `levels`, bids then
    /// asks, or every row for `None`. Only those rows are touched. A size increase adds fresh
    /// volume; a decrease removes a proportional share of the age moment.
    pub(crate) fn observe(
        &mut self,
        ts: DateTime<Utc>,
        book: &Book,
        levels: Option<[&[crate::model::OrderBookLevel]; 2]>,
    ) {
        let ticks = self.config.ticks_per_row;
        let Some(levels) = levels.filter(|_| !std::mem::take(&mut self.stale)) else {
            let Some(sides) = book.rows(ticks, usize::MAX, |a, b| (a + b).min(f64::MAX)) else {
                self.lose();
                return;
            };
            let Some((_, ts)) = self.observe_at(ts) else {
                return;
            };
            for (held, rows) in self.resting.iter_mut().zip(sides) {
                let mut old = std::mem::take(held);
                for (row, size) in rows {
                    let aged = match old.remove(&row) {
                        Some(mut aged) => {
                            aged.set(ts, size);
                            aged
                        }
                        None => Aged::fresh(size, ts),
                    };
                    held.insert(row, aged);
                }
            }
            return;
        };
        let Some((_, ts)) = self.observe_at(ts) else {
            return;
        };
        for (side, levels) in levels.into_iter().enumerate() {
            if levels.is_empty() {
                continue;
            }
            let Some(rows) = book.changed_rows(side == 0, levels, ticks, &mut self.changed) else {
                self.lose();
                return;
            };
            for (row, size) in rows {
                let held = &mut self.resting[side];
                if size <= 0.0 {
                    held.remove(&row);
                } else {
                    (held.entry(row))
                        .and_modify(|aged| aged.set(ts, size))
                        .or_insert_with(|| Aged::fresh(size, ts));
                }
            }
            if self.changed.capacity() > super::depth::MAX_LEVELS {
                self.changed = Vec::new();
            }
        }
    }

    /// Observes the orders of an order-level source after an update: the order `id` names, or
    /// every order for `None`. Each surviving order keeps its own age, so cancelling an old order
    /// does not age a young one. Placement times seed orders seen for the first time; added size
    /// and a move to another row start at zero.
    pub(crate) fn observe_orders(
        &mut self,
        ts: DateTime<Utc>,
        tick: Option<f64>,
        queue: &OrderQueue,
        id: Option<u64>,
    ) {
        let Some((ts, now)) = self.observe_at(ts) else {
            return;
        };
        let id = id.filter(|_| !std::mem::take(&mut self.stale));
        let Some(tick) = tick.filter(|tick| tick.is_finite() && *tick > 0.0) else {
            return;
        };
        let ticks = i64::from(self.config.ticks_per_row);
        let observe = |orders: &mut HashMap<u64, ObservedOrder>, order: &RestingOrder| {
            let side = usize::from(order.side == crate::model::OrderSide::Sell);
            let row = ((order.price / tick).round() as i64).div_euclid(ticks);
            let aged = match orders.remove(&order.id) {
                Some(mut old) if (old.side, old.row) == (side, row) => {
                    old.aged.set(now, order.size);
                    old.aged
                }
                Some(_) => Aged::fresh(order.size, now),
                None => Aged {
                    moment: order.placed.map_or(0.0, |placed| {
                        (order.size * (ts - placed).as_seconds_f64().max(0.0)).min(f64::MAX)
                    }),
                    ..Aged::fresh(order.size, now)
                },
            };
            orders.insert(order.id, ObservedOrder { side, row, aged });
        };
        match id {
            Some(id) => match queue.orders().find(|order| order.id == id) {
                Some(order) => observe(&mut self.orders, order),
                None => {
                    self.orders.remove(&id);
                }
            },
            None => {
                let mut old = std::mem::take(&mut self.orders);
                for order in queue.orders() {
                    if let Some(seen) = old.remove(&order.id) {
                        self.orders.insert(order.id, seen);
                    }
                    observe(&mut self.orders, order);
                }
            }
        }
    }

    /// The open cadence interval at the last observation, once per call after it: replaced by
    /// the next one and never put in archived tiers. Arguments as for [`sample`](Self::sample).
    pub(crate) fn preview(
        &mut self,
        book: &Book,
        largest: Option<&Book>,
        queue: Option<(&OrderQueue, DateTime<Utc>)>,
    ) -> Option<DepthColumn> {
        let ts = self.pending.take()?;
        let (open, end) = self.open?;
        if ts < open || ts >= end {
            return None;
        }
        self.column(open, self.config.cadence, ts, book, largest, queue)
    }

    /// Whether an observation waits for [`preview`](Self::preview).
    pub(crate) fn previewing(&self) -> bool {
        self.pending.is_some()
    }

    fn column(
        &self,
        time: DateTime<Utc>,
        span: TimeDelta,
        at: DateTime<Utc>,
        book: &Book,
        largest: Option<&Book>,
        queue: Option<(&OrderQueue, DateTime<Utc>)>,
    ) -> Option<DepthColumn> {
        let (ticks, rows) = (self.config.ticks_per_row, self.config.rows);
        let [bids, asks] = book.rows(ticks, rows, |a, b| (a + b).min(f64::MAX))?;
        let [largest_bid_orders, largest_ask_orders]: [Vec<f64>; 2] = largest
            .and_then(|book| book.rows(ticks, rows, f64::max))
            .map(|sides| sides.map(|side| side.into_iter().map(|(_, size)| size).collect()))
            .unwrap_or_default();
        let at = at.timestamp_nanos_opt()?;
        let [bid_size_seconds, ask_size_seconds] = if self.observed.is_none() {
            Default::default()
        } else if let Some((filter, (queue, filtered))) = self.config.orders.as_ref().zip(queue) {
            // The accepted orders' ages summed by row in queue order; bids run down, asks up.
            let mut sums = [vec![0.0; bids.len()], vec![0.0; asks.len()]];
            for order in queue
                .orders()
                .filter(|order| filter.accepts(order, filtered))
            {
                let Some(seen) = self.orders.get(&order.id) else {
                    continue;
                };
                let found = if seen.side == 0 {
                    bids.binary_search_by(|(row, _)| seen.row.cmp(row))
                } else {
                    asks.binary_search_by(|(row, _)| row.cmp(&seen.row))
                };
                if let Ok(at_row) = found {
                    let sum = &mut sums[seen.side][at_row];
                    *sum = (*sum + seen.aged.moment(at)).min(f64::MAX);
                }
            }
            sums
        } else {
            [(0, &bids), (1, &asks)].map(|(side, rows)| {
                (rows.iter())
                    .map(|(row, _)| {
                        (self.resting[side].get(row)).map_or(0.0, |aged| aged.moment(at))
                    })
                    .collect()
            })
        };
        Some(DepthColumn {
            time,
            span,
            bids,
            asks,
            largest_bid_orders,
            largest_ask_orders,
            bid_size_seconds,
            ask_size_seconds,
        })
    }
}

/// The finest tier whose resolution, `cadence` doubled once per tier, is at least `span`.
fn resolution(cadence: TimeDelta, span: TimeDelta) -> usize {
    (0..TIERS - 1)
        .find(|&k| {
            cadence
                .checked_mul(1 << k)
                .is_none_or(|limit| span <= limit)
        })
        .unwrap_or(TIERS - 1)
}

/// Start of the period of `cadence` that holds `ts`, counted from the Unix epoch.
fn start(ts: DateTime<Utc>, cadence: TimeDelta) -> Option<DateTime<Utc>> {
    let (ts, cadence) = (ts.timestamp_nanos_opt()?, cadence.num_nanoseconds()?);
    Some(DateTime::from_timestamp_nanos(
        ts.checked_sub(ts.rem_euclid(cadence))?,
    ))
}

/// Exact signed nanoseconds, including durations outside the i64 nanosecond range.
fn nanos(delta: TimeDelta) -> i128 {
    i128::from(delta.num_seconds()) * 1_000_000_000 + i128::from(delta.subsec_nanos())
}

fn delta(n: i128) -> TimeDelta {
    let n = n.clamp(nanos(TimeDelta::MIN), nanos(TimeDelta::MAX));
    TimeDelta::new(
        i64::try_from(n.div_euclid(1_000_000_000)).expect("clamped"),
        n.rem_euclid(1_000_000_000) as u32,
    )
    .expect("clamped")
}

/// One column spanning `older` and `newer`, adjacent, each row's size averaged over their spans
/// and its largest order the larger of the two.
fn merge(older: &DepthColumn, newer: &DepthColumn, rows: usize) -> DepthColumn {
    let span = older.span + newer.span;
    let weight = |part: TimeDelta| part.as_seconds_f64() / span.as_seconds_f64();
    let (a, b) = (weight(older.span), weight(newer.span));
    let (bids, largest_bid_orders) = merge_side(
        (&older.bids, &older.largest_bid_orders),
        (&newer.bids, &newer.largest_bid_orders),
        (a, b),
        rows,
        |row| -row,
    );
    let (asks, largest_ask_orders) = merge_side(
        (&older.asks, &older.largest_ask_orders),
        (&newer.asks, &newer.largest_ask_orders),
        (a, b),
        rows,
        |row| row,
    );
    let moments = |rows: &[(i64, f64)],
                   old: &[(i64, f64)],
                   new: &[(i64, f64)],
                   old_age: &[f64],
                   new_age: &[f64]| {
        if (!old.is_empty() && old_age.is_empty()) || (!new.is_empty() && new_age.is_empty()) {
            return Vec::new();
        }
        let mut values = BTreeMap::<i64, f64>::new();
        for (levels, ages, weight) in [(old, old_age, a), (new, new_age, b)] {
            for ((row, _), age) in levels.iter().zip(ages) {
                *values.entry(*row).or_default() += age * weight;
            }
        }
        rows.iter()
            .map(|(row, _)| values.get(row).copied().unwrap_or(0.0))
            .collect()
    };
    let bid_size_seconds = moments(
        &bids,
        &older.bids,
        &newer.bids,
        &older.bid_size_seconds,
        &newer.bid_size_seconds,
    );
    let ask_size_seconds = moments(
        &asks,
        &older.asks,
        &newer.asks,
        &older.ask_size_seconds,
        &newer.ask_size_seconds,
    );
    DepthColumn {
        time: older.time,
        span,
        bids,
        asks,
        largest_bid_orders,
        largest_ask_orders,
        bid_size_seconds,
        ask_size_seconds,
    }
}

/// Merges two sides, best first, into their best `rows` rows, and their largest orders when
/// either side has them: the larger of the two at a shared row, 0 for a row of a side without
/// them. `order` ranks a row: lower is better.
fn merge_side(
    (older, older_largest): (&[(i64, f64)], &[f64]),
    (newer, newer_largest): (&[(i64, f64)], &[f64]),
    (a, b): (f64, f64),
    rows: usize,
    order: fn(i128) -> i128,
) -> (Vec<(i64, f64)>, Vec<f64>) {
    let known = !older_largest.is_empty() || !newer_largest.is_empty();
    let mut merged = Vec::with_capacity(rows.min(older.len() + newer.len()));
    let mut largest = Vec::with_capacity(if known { merged.capacity() } else { 0 });
    let (mut older, mut newer) = (
        older.iter().enumerate().peekable(),
        newer.iter().enumerate().peekable(),
    );
    while merged.len() < rows {
        let rank =
            |row: Option<&(usize, &(i64, f64))>| row.map(|(_, (row, _))| order(*row as i128));
        let (row, size, at) = match (rank(older.peek()), rank(newer.peek())) {
            (None, None) => break,
            (Some(x), Some(y)) if x == y => {
                let ((i, (row, x)), (j, (_, y))) = (older.next().unwrap(), newer.next().unwrap());
                (*row, x * a + y * b, (Some(i), Some(j)))
            }
            (Some(x), y) if y.is_none_or(|y| x < y) => {
                let (i, (row, x)) = older.next().unwrap();
                (*row, x * a, (Some(i), None))
            }
            _ => {
                let (j, (row, y)) = newer.next().unwrap();
                (*row, y * b, (None, Some(j)))
            }
        };
        merged.push((row, size));
        if known {
            let of = |side: &[f64], at: Option<usize>| {
                at.and_then(|at| side.get(at)).copied().unwrap_or(0.0)
            };
            largest.push(of(older_largest, at.0).max(of(newer_largest, at.1)));
        }
    }
    (merged, largest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(second: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(second, 0).unwrap()
    }

    fn column(second: i64, span: i64, bid: f64) -> DepthColumn {
        DepthColumn {
            time: at(second),
            span: TimeDelta::seconds(span),
            bids: vec![(100, bid)],
            ..Default::default()
        }
    }

    /// The tier bound is hand-calculated: ceil((ceil(retention / cadence) + 127) / 255).
    /// A cutoff drops columns ending exactly there, but keeps a straddling merged column.
    #[test]
    fn retention_chooses_columns_and_bounds_the_history() {
        for (retention, cadence, columns) in [
            (900_000, 1_000, 5),
            (3_600_000, 1_000, 15),
            (86_400_000, 60_000, 7),
            (3_600_000, 7_000, 3),
            (90_000, 500, 2),
            (1, 1_000, 2),
        ] {
            let retention = TimeDelta::milliseconds(retention);
            let cadence = TimeDelta::milliseconds(cadence);
            let config = DepthHistoryConfig {
                cadence,
                ..Default::default()
            }
            .with_retention(Some(retention));
            assert_eq!(
                (config.columns, config.retention, config.span()),
                (columns, Some(retention), retention)
            );
            let mut history = DepthHistory::new(config).unwrap();
            for i in 0..4 * 255 * columns {
                let time = at(0) + cadence * i as i32;
                history.push(DepthColumn {
                    time,
                    span: cadence,
                    ..Default::default()
                });
                let end = time + cadence;
                if end - at(0) >= retention {
                    let held = end - history.columns().next().unwrap().time;
                    assert!(
                        held >= retention && held < retention + cadence * 128,
                        "retention {retention}, cadence {cadence}, held {held}"
                    );
                }
            }
        }
        let default = DepthHistoryConfig::default();
        assert_eq!(default.span(), TimeDelta::seconds(152_873));
        assert_eq!(
            default
                .clone()
                .with_retention(Some(TimeDelta::hours(1)))
                .with_retention(None),
            default
        );
        for (orders, rows) in [
            (None, 23_040_000),
            (Some(crate::data::OrderFilter::default()), 30_720_000),
        ] {
            let config = DepthHistoryConfig {
                orders,
                ..default.clone()
            };
            assert!((rows..rows + 4_800 * 256).contains(&config.max_memory()));
        }
        let huge = DepthHistoryConfig {
            cadence: TimeDelta::MAX,
            columns: usize::MAX,
            rows: usize::MAX,
            ..default.clone()
        };
        assert_eq!(huge.span(), TimeDelta::MAX);
        assert_eq!(huge.max_memory(), usize::MAX);
        let longest = default.clone().with_retention(Some(TimeDelta::MAX));
        if usize::BITS >= 64 {
            assert_eq!(longest.span(), TimeDelta::MAX);
        } else {
            assert_eq!(longest.columns, usize::MAX);
        }
        let mut history = DepthHistory::new(DepthHistoryConfig {
            retention: Some(TimeDelta::seconds(12)),
            ..default
        })
        .unwrap();
        for second in 100..110 {
            history.push(column(second, 1, 1.0));
        }
        assert_eq!(
            history.merge_page((90..100).map(|s| column(s, 1, 1.0)).collect()),
            Ok(2)
        );
        assert_eq!(history.columns().next().unwrap().time, at(98));
        history.push(column(110, 1, 1.0));
        assert_eq!(history.columns().next().unwrap().time, at(99));
        assert_eq!(history.columns().count(), 12);
    }

    /// Guards the decimation: a full tier must merge its two oldest columns into one spanning
    /// both, with each row's size averaged over their spans (rows missing on one side count as
    /// empty, the union stays best first and is cut to `rows`), and the history must stay bounded
    /// with columns oldest first. Columns that are not adjacent must not be averaged together.
    #[test]
    fn full_tiers_merge_adjacent_columns_by_time_weight() {
        // Spans of a cadence that is not a whole number of milliseconds.
        let older = DepthColumn {
            time: at(0),
            span: TimeDelta::microseconds(500),
            bids: vec![(101, 4.0), (99, 2.0)],
            asks: vec![(102, 6.0)],
            ..Default::default()
        };
        let newer = DepthColumn {
            time: at(0) + TimeDelta::microseconds(500),
            span: TimeDelta::microseconds(1_500),
            bids: vec![(100, 8.0), (99, 6.0)],
            asks: vec![(102, 2.0), (103, 4.0)],
            ..Default::default()
        };
        // 101: 4 * 1/4; 100: 8 * 3/4; 99: (2 * 1 + 6 * 3) / 4; cut to two rows.
        assert_eq!(
            merge(&older, &newer, 2),
            DepthColumn {
                time: at(0),
                span: TimeDelta::milliseconds(2),
                bids: vec![(101, 1.0), (100, 6.0)],
                asks: vec![(102, 3.0), (103, 3.0)],
                ..Default::default()
            }
        );

        let aged_older = DepthColumn {
            bid_size_seconds: vec![40.0, 20.0],
            ask_size_seconds: vec![60.0],
            ..older.clone()
        };
        let aged_newer = DepthColumn {
            bid_size_seconds: vec![160.0, 120.0],
            ask_size_seconds: vec![40.0, 80.0],
            ..newer.clone()
        };
        let aged = merge(&aged_older, &aged_newer, 2);
        assert_eq!(aged.bid_size_seconds, [10.0, 120.0]);
        assert_eq!(aged.ask_size_seconds, [45.0, 60.0]);

        // The largest order of a merged row is the larger of the two, 0 for a row of a column that
        // knows no order, and none when neither column knows any (above).
        let known = |column: &DepthColumn, bids: &[f64], asks: &[f64]| DepthColumn {
            largest_bid_orders: bids.to_vec(),
            largest_ask_orders: asks.to_vec(),
            ..column.clone()
        };
        let (older_known, newer_known) = (
            known(&older, &[3.0, 2.0], &[5.0]),
            known(&newer, &[7.0, 4.0], &[1.0, 3.0]),
        );
        for (older, newer, bids, asks) in [
            (&older_known, &newer, [3.0, 0.0], [5.0, 0.0]),
            (&older, &newer_known, [0.0, 7.0], [1.0, 3.0]),
            (&older_known, &newer_known, [3.0, 7.0], [5.0, 3.0]),
        ] {
            let merged = merge(older, newer, 2);
            assert_eq!(
                (merged.largest_bid_orders, merged.largest_ask_orders),
                (bids.to_vec(), asks.to_vec())
            );
        }

        let mut history = DepthHistory::new(config_columns(2)).unwrap();
        for second in 0..1_000 {
            history.push(column(second, 1, second as f64));
        }
        let spans = Vec::from_iter(history.columns().map(|c| c.span.num_seconds()));
        assert!(history.columns().count() <= 2 * TIERS, "{spans:?}");
        let times = Vec::from_iter(history.columns().map(|c| c.time));
        assert!(times.is_sorted(), "{times:?}");
        // The newest columns are samples and the oldest merged from 128 of them.
        assert_eq!((spans.first(), spans.last()), (Some(&128), Some(&1)));
        let first = history.columns().next().unwrap();
        let mean = (first.time.timestamp()..first.time.timestamp() + 128).sum::<i64>() / 128;
        assert_eq!(first.bids, [(100, mean as f64 + 0.5)]);

        let mut history = DepthHistory::new(config_columns(2)).unwrap();
        for (second, bid) in [(0, 1.0), (5, 3.0), (6, 5.0)] {
            history.push(column(second, 1, bid));
        }
        let held = Vec::from_iter(history.columns().map(|c| (c.time, c.span, c.bids[0].1)));
        let one = TimeDelta::seconds(1);
        assert_eq!(
            held,
            [(at(0), one, 1.0), (at(5), one, 3.0), (at(6), one, 5.0)]
        );
    }

    #[test]
    fn historical_pages_preserve_live_columns_and_gaps() {
        #[rustfmt::skip]
        let cases = [
            ("overlap", vec![column(1, 1, 1.0), column(2, 1, 99.0)],
                vec![(1, 1.0), (2, 2.0), (3, 3.0)]),
            ("gap", vec![column(-4, 1, 4.0)], vec![(-4, 4.0), (2, 2.0), (3, 3.0)]),
            ("empty", vec![], vec![(2, 2.0), (3, 3.0)]),
        ];
        for (name, page, expected) in cases {
            let mut history = DepthHistory::new(config_columns(10)).unwrap();
            history.push(column(2, 1, 2.0));
            history.push(column(3, 1, 3.0));
            history.merge_page(page).unwrap();
            let held: Vec<_> = history
                .columns()
                .map(|c| (c.time.timestamp(), c.bids[0].1))
                .collect();
            assert_eq!(held, expected, "{name}");
            history.push(column(3, 1, 30.0));
            assert_eq!(history.columns().filter(|c| c.time == at(3)).count(), 1);
            assert_eq!(history.columns().next_back().unwrap().bids, [(100, 30.0)]);
            let before: Vec<_> = history.columns().cloned().collect();
            assert!(history.merge_page(vec![column(1, -1, 1.0)]).is_err());
            let edge = DepthColumn {
                time: DateTime::from_timestamp_nanos(i64::MIN),
                ..column(1, 1, 1.0)
            };
            assert!(history.merge_page(vec![edge]).is_err());
            // A side's largest orders are one per row, finite and not negative.
            for invalid_values in [
                vec![1.0, 1.0],
                vec![f64::NAN],
                vec![-1.0],
                vec![f64::INFINITY],
            ] {
                for field in 0..3 {
                    let mut invalid = column(1, 1, 1.0);
                    match field {
                        0 => invalid.largest_bid_orders = invalid_values.clone(),
                        1 => invalid.bid_size_seconds = invalid_values.clone(),
                        _ => invalid.ask_size_seconds = invalid_values.clone(),
                    }
                    assert!(history.merge_page(vec![invalid]).is_err());
                }
            }
            assert_eq!(history.columns().cloned().collect::<Vec<_>>(), before);
        }

        // One streamed hour, then default-sized pages back through the promised 42 hours.
        let mut history = DepthHistory::new(DepthHistoryConfig::default()).unwrap();
        for second in 0..3_600 {
            history.push(column(second, 1, second as f64));
        }
        for page in 1..=246 {
            let before = history.columns().next().unwrap().time.timestamp();
            let older = (before - 600..before)
                .map(|s| column(s, 1, s.unsigned_abs() as f64))
                .collect();
            assert_eq!(history.merge_page(older).unwrap(), 600, "page {page}");
            assert!(
                history.columns().next().unwrap().time < at(before),
                "page {page}"
            );
        }
        assert_eq!(history.columns().next().unwrap().time, at(-41 * 3_600));
        // At capacity, the accepted count must match the samples that actually survive.
        let mut accepted = 600;
        for _ in 0..16 {
            let before = history.columns().next().unwrap().time.timestamp();
            accepted = history
                .merge_page((before - 600..before).map(|s| column(s, 1, 1.0)).collect())
                .unwrap();
            let oldest = history.columns().next().unwrap().time.timestamp();
            assert_eq!(accepted, (before - oldest) as usize);
            if accepted == 0 {
                break;
            }
        }
        assert_eq!(accepted, 0);
    }

    /// Paging and live corrections must leave unrelated, already merged columns at their
    /// resolution, including when a page fills a gap inside the held history. A page that fills
    /// a gap must merge to the resolution of the tier it joins, so that pages merged out of order
    /// hold the same columns as in order.
    #[test]
    fn history_updates_preserve_held_resolution() {
        let mut history = DepthHistory::new(config_columns(2)).unwrap();
        for second in 0..40 {
            history.push(column(second, 1, second as f64));
        }
        let before = history.tiers.clone();
        for page in [vec![], vec![column(0, 40, 99.0)]] {
            assert_eq!(history.merge_page(page).unwrap(), 0);
            assert_eq!(history.tiers, before);
        }
        for page in 1..=5 {
            let older = (-8 * page..-8 * (page - 1))
                .map(|s| column(s, 1, s.unsigned_abs() as f64))
                .collect();
            assert_eq!(history.merge_page(older).unwrap(), 8);
            for held in before.iter().flatten() {
                assert!(history.shared().any(|c| Arc::ptr_eq(c, held)));
            }
        }
        assert_eq!(history.columns().next().unwrap().time, at(-40));
        history.push(column(39, 1, 99.0));
        for held in before.iter().flatten().filter(|c| c.time < at(39)) {
            assert!(history.shared().any(|c| Arc::ptr_eq(c, held)));
        }
        let paged = history;

        // A coarse column followed by samples, with room for a page at each resolution.
        let mut history = DepthHistory::new(config_columns(3)).unwrap();
        history.merge_page(vec![column(0, 8, 4.0)]).unwrap();
        history.push(column(20, 1, 20.0));
        let held: Vec<_> = history.shared().cloned().collect();
        assert_eq!(
            history
                .merge_page(vec![column(8, 4, 8.0), column(16, 1, 16.0)])
                .unwrap(),
            2
        );
        history.push(column(12, 4, 12.0));
        for c in held {
            assert!(history.shared().any(|h| Arc::ptr_eq(h, &c)));
        }
        assert_eq!(
            history
                .columns()
                .map(|c| (c.time.timestamp(), c.span.num_seconds()))
                .collect::<Vec<_>>(),
            [(0, 8), (8, 4), (12, 4), (16, 1), (20, 1)]
        );
        for history in [&paged, &history] {
            assert!(
                history
                    .tiers
                    .iter()
                    .all(|tier| tier.len() <= history.config.columns)
            );
            let columns: Vec<_> = history.columns().collect();
            assert!(
                columns
                    .windows(2)
                    .all(|w| w[0].time + w[0].span <= w[1].time)
            );
        }

        // Pages of 24 samples behind a 16-second column, the third before the second: the second
        // then fills a gap in the 16-second tier, completes the 8-second column the first left
        // and merges the rest, as it does in order.
        for order in [[1, 2, 3], [1, 3, 2]] {
            let mut history = DepthHistory::new(DepthHistoryConfig::default()).unwrap();
            history.merge_page(vec![column(0, 16, 1.0)]).unwrap();
            for page in order {
                let older = (-24 * page..-24 * (page - 1))
                    .map(|s| column(s, 1, 1.0))
                    .collect();
                assert_eq!(history.merge_page(older).unwrap(), 24, "{order:?}");
            }
            assert_eq!(
                history
                    .columns()
                    .map(|c| (c.time.timestamp(), c.span.num_seconds()))
                    .collect::<Vec<_>>(),
                [
                    (-72, 8),
                    (-64, 16),
                    (-48, 16),
                    (-32, 16),
                    (-16, 16),
                    (0, 16)
                ],
                "{order:?}"
            );
        }
    }

    fn config_columns(columns: usize) -> DepthHistoryConfig {
        DepthHistoryConfig {
            columns,
            ..Default::default()
        }
    }
}
