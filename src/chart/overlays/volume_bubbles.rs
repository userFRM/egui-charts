//! # Volume Bubbles Overlay
//!
//! Draws the trades of the chart's series as bubbles, grouped as [`BubbleGrouping`] says, by
//! default marking at most the 20 largest visible trades of at least the mean plus two standard
//! deviations of the visible sizes, one bubble each, with an area proportional to the size.
//! The colour shows the aggressor side or the delta, as [`BubbleColor`] says.
//! Turn them on with [`Chart::set_volume_bubbles`](crate::widget::Chart::set_volume_bubbles).

use crate::model::{Bar, BarClock, OrderSide, Placement, Tick, Timeframe};
use crate::tokens::DESIGN_TOKENS;
use chrono::{DateTime, TimeDelta, Utc};
use egui::{Color32, Mesh, Painter, Pos2, Shape, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

/// The most bubbles the default large-trade rule draws in a view, so a dense view stays sparse.
const DEFAULT_BUBBLES: usize = 20;

/// Configuration for volume bubbles overlay. Serializable, so a host can keep it with its chart
/// settings; fields missing from older documents take their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeBubblesConfig {
    /// Minimum bubble diameter, the size of every smaller bubble, reduced in crowded automatic
    /// views.
    pub min_diameter: f32,
    /// Maximum bubble diameter, limited by screen density with automatic grouping.
    pub max_diameter: f32,
    /// Opacity for bubbles
    pub opacity: u8,
    /// Color for buy trades
    pub buy_color: Color32,
    /// Color for sell trades
    pub sell_color: Color32,
    /// Color for bubbles without a side
    pub neutral_color: Color32,
    /// What the colour of a bubble shows
    pub color_by: BubbleColor,
    /// Size scaling mode
    pub scaling_mode: BubbleScalingMode,
    /// Volumes more than this many standard deviations above the mean of the visible bubbles
    /// draw at the maximum diameter, so one large print does not shrink the rest. Infinity
    /// turns the clamp off and is saved as `null` in JSON.
    #[serde(deserialize_with = "null_as_infinity")]
    pub clamp_std_devs: f64,
    /// Show border around bubbles, fainter in crowded automatic views.
    pub show_border: bool,
    /// Border color
    pub border_color: Color32,
    /// Bubbles with less volume are neither drawn nor scaled over. Without one,
    /// [`Ungrouped`](BubbleGrouping::Ungrouped) and
    /// [`AggressiveOrder`](BubbleGrouping::AggressiveOrder) and [`Burst`](BubbleGrouping::Burst)
    /// draw at most the 20 largest visible
    /// trades of at least the mean plus two standard deviations of the visible trades' sizes,
    /// the latest of those tied at the 20th size first, and the other groupings draw every
    /// bubble. `Some(0.0)` draws every trade. A trade is visible when it is centred inside the
    /// plot in price and time.
    pub min_size_filter: Option<f64>,
    /// Which trades share a bubble.
    pub grouping: BubbleGrouping,
    /// Shades each bubble as a sphere lit from the top left; `false` draws flat discs. Defaults to
    /// `true`.
    pub shaded: bool,
    /// Use each disc's colour for its outline, at opacity at least 224. Requires `show_border`.
    /// `false` keeps the fixed `border_color` used by older settings.
    pub border_by_side: bool,
    /// Label bubbles of at least this diameter in points with their volume. Labels that cannot
    /// fit inside the disc or would overlap another label are omitted. `None` keeps labels off.
    pub label_min_diameter: Option<f32>,
}

// JSON writes infinity as null; retain the supported unclamped setting when loading it.
fn null_as_infinity<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or(f64::INFINITY))
}

impl Default for VolumeBubblesConfig {
    fn default() -> Self {
        Self {
            min_diameter: DESIGN_TOKENS.spacing.sm,
            max_diameter: DESIGN_TOKENS.sizing.charts_ext.volume_bubbles_max_diameter,
            opacity: 128,
            buy_color: DESIGN_TOKENS.semantic.chart.bullish,
            sell_color: DESIGN_TOKENS.semantic.chart.bearish,
            neutral_color: DESIGN_TOKENS.semantic.ui.text_muted_dark,
            color_by: BubbleColor::Side,
            scaling_mode: BubbleScalingMode::Area,
            clamp_std_devs: f64::INFINITY,
            show_border: false,
            border_color: Color32::from_rgba_unmultiplied(255, 255, 255, 100),
            min_size_filter: None,
            grouping: BubbleGrouping::Ungrouped,
            shaded: true,
            border_by_side: false,
            label_min_diameter: None,
        }
    }
}

impl VolumeBubblesConfig {
    /// A sparse, flat style for a heatmap or price line, with translucent teal buys and purple
    /// sells, stronger side-coloured outlines, volume labels on large discs and 150 ms bursts.
    /// Existing defaults and serialized settings keep their original appearance.
    pub fn outlined() -> Self {
        Self {
            opacity: 96,
            buy_color: Color32::from_rgb(0, 155, 140),
            sell_color: Color32::from_rgb(175, 65, 200),
            show_border: true,
            border_by_side: true,
            shaded: false,
            label_min_diameter: Some(24.0),
            grouping: BubbleGrouping::Burst(TimeDelta::milliseconds(150)),
            ..Self::default()
        }
    }
}

/// Which trades share a bubble. Each group is one bubble, whatever the chart's bar interval,
/// except for [`Automatic`](Self::Automatic).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum BubbleGrouping {
    /// One bubble per bar and price level, the level being the instrument's tick size, or every
    /// traded price when the feed reports none. Crowded views merge nearby bars and levels into
    /// screen cells, retaining total volume and aggressor sides. Diameters leave space between
    /// cells and crowded bubbles use fainter borders; spacious views keep the configured sizes.
    Automatic,
    /// One bubble per execution, at its own time and price, so fills of one price and instant
    /// stay separate bubbles even when they land on one pixel. Considers every visible execution,
    /// at most the chart's bounded trade store, and draws those that
    /// [`min_size_filter`](VolumeBubblesConfig::min_size_filter) leaves, or without one at most the
    /// 20 largest of at least the mean plus two standard deviations of the visible sizes.
    Ungrouped,
    /// One bubble per price level and time window. Windows start on multiples of their length
    /// counted from the Unix epoch, and a bubble sits in the middle of its window. A length
    /// below a millisecond counts as one millisecond.
    TimeWindow(TimeDelta),
    /// One bubble per bar and price level of this height, which must be finite and positive,
    /// else every traded price has its own bubble. Levels of a bar on one pixel row merge.
    PriceStep(f64),
    /// One bubble per this many consecutive executions, at the time of the last of them and the
    /// volume-weighted price of all of them. The newest group grows until it is full. Groups
    /// count from the oldest held execution, and a count of zero counts as one.
    Executions(usize),
    /// One bubble per aggressive order, the executions with one
    /// [`aggressor_order_id`](crate::model::Tick::aggressor_order_id) at one exchange timestamp,
    /// at that time and their volume-weighted price, as
    /// [`SizeBasis::AggressiveOrder`](crate::data::SizeBasis::AggressiveOrder) measures orders.
    /// An execution without an aggressor order id is a bubble of its own.
    /// [`min_size_filter`](VolumeBubblesConfig::min_size_filter) applies to the combined size,
    /// and without one the orders are ranked as [`Ungrouped`](Self::Ungrouped) ranks executions.
    AggressiveOrder,
    /// Consecutive executions of the same aggressor side separated by at most this duration.
    /// The bubble grows at its last execution's time and its volume-weighted price. A pause or
    /// side change opens a new burst. Groups are retained as trades arrive and do not change
    /// with the bar interval, scrolling or zoom. Sub-millisecond gaps count as one millisecond.
    /// Without a fixed minimum, bursts are ranked as [`Ungrouped`](Self::Ungrouped) ranks trades.
    Burst(TimeDelta),
}

/// How to scale bubble sizes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BubbleScalingMode {
    /// Linear scaling
    Linear,
    /// Logarithmic scaling (better for large range)
    Logarithmic,
    /// Square root scaling
    SquareRoot,
    /// The diameter is proportional to the square root of the volume counted from zero, so the
    /// area is proportional to the volume, and the largest bubble takes the maximum diameter.
    Area,
}

/// What the colour of a bubble shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum BubbleColor {
    /// The aggressor side with more volume, or the neutral colour on a tie and when no trade
    /// has a side.
    Side,
    /// The delta as a share of the volume with a side: the sell colour when every trade sold,
    /// the buy colour when every trade bought, and the blend between them in between.
    Delta,
    /// Two circles on one centre, each sized by its own side's volume, so the smaller one shows
    /// inside the larger: the sell colour for the bid side, the buy colour for the ask side.
    /// Volume of unknown side is left out, and a bubble without any volume with a side is one
    /// neutral circle.
    Split,
    /// The sign of the delta picks the buy or sell colour, and its absolute size, relative to
    /// the largest absolute delta of the visible bubbles, the opacity, down to a fifth of it.
    /// A zero delta, and a bubble without volume with a side, take the neutral colour.
    AbsoluteDelta,
    /// The delta as a share of the whole volume, unknown side included: the neutral colour
    /// when it is zero, fading to the buy or sell colour as the share nears 100%, so volume of
    /// unknown side pulls the colour toward neutral.
    DeltaPercent,
    /// The neutral colour for every bubble: the diameter alone shows the volume.
    Volume,
}

/// The trades of one bubble.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Bubble {
    /// Open time of the bar, middle of the window, or time of the execution or of the last one.
    pub(crate) at: DateTime<Utc>,
    /// The price level, or the traded price without a step.
    pub(crate) price: f64,
    /// Volume of the trades that bought.
    pub(crate) buy: f64,
    /// Volume of the trades that sold.
    pub(crate) sell: f64,
    /// Volume of every trade, with those of unknown side.
    pub(crate) volume: f64,
    pub(crate) trades: usize,
    /// Trades that bought, so a side left without trades shows no rounding residue.
    pub(crate) buys: usize,
    /// Trades that sold.
    pub(crate) sells: usize,
}

impl Bubble {
    /// Adds the trades of `other`, a bubble drawn at the same place.
    fn merge(&mut self, other: &Bubble) {
        self.buy += other.buy;
        self.sell += other.sell;
        self.volume += other.volume;
        self.trades += other.trades;
        self.buys += other.buys;
        self.sells += other.sells;
    }

    /// Adds an execution to a group drawn at the time of its last execution and at its
    /// volume-weighted price, or the last price while no execution has volume.
    fn add_execution(&mut self, trade: &Tick) {
        let scale = self.volume.max(trade.size);
        if scale > 0.0 {
            let weight = (trade.size / scale) / (self.volume / scale + trade.size / scale);
            let difference = trade.price - self.price;
            self.price = if difference.is_finite() {
                self.price + difference * weight
            } else {
                // Opposite finite extremes can have an infinite difference.
                self.price * (1.0 - weight) + trade.price * weight
            };
        } else {
            self.price = trade.price;
        }
        self.merge(&Self::of(trade));
        self.at = trade.ts;
    }

    /// Removes `trade`, the first execution of the group, without walking the rest; `last` is
    /// its last execution, whose price a group without volume is drawn at. `false` when the
    /// rest's volume-weighted price cannot be recovered and the group must be rebuilt.
    fn remove_first(&mut self, trade: &Tick, last: &Tick) -> bool {
        let rest = self.volume - trade.size;
        let price = if rest > self.volume * 1e-9 {
            (self.price * self.volume - trade.price * trade.size) / rest
        } else if self.volume == 0.0 {
            last.price
        } else {
            // Subtraction lost the small remainder's price and may have lost its volume too.
            f64::NAN
        };
        if !price.is_finite() {
            return false;
        }
        self.price = price;
        count(&mut self.trades, &mut self.volume, -trade.size, false);
        match trade.side {
            Some(OrderSide::Buy) => count(&mut self.buys, &mut self.buy, -trade.size, false),
            Some(OrderSide::Sell) => count(&mut self.sells, &mut self.sell, -trade.size, false),
            None => {}
        }
        true
    }

    /// The side of a burst's executions, `None` for executions without one.
    fn side(&self) -> Option<OrderSide> {
        if self.buys > 0 {
            Some(OrderSide::Buy)
        } else if self.sells > 0 {
            Some(OrderSide::Sell)
        } else {
            None
        }
    }

    /// The bubble of consecutive executions: at the time of the last, at their volume-weighted
    /// price, or the last price when none has volume.
    fn of_group<'a>(trades: impl Iterator<Item = &'a Tick>) -> Self {
        let mut group = Self::default();
        for trade in trades {
            group.add_execution(trade);
        }
        group
    }

    /// The bubble of one execution.
    fn of(trade: &Tick) -> Self {
        let (buy, sell) = match trade.side {
            Some(OrderSide::Buy) => (trade.size, 0.0),
            Some(OrderSide::Sell) => (0.0, trade.size),
            None => (0.0, 0.0),
        };
        Self {
            at: trade.ts,
            price: trade.price,
            buy,
            sell,
            volume: trade.size,
            trades: 1,
            buys: usize::from(trade.side == Some(OrderSide::Buy)),
            sells: usize::from(trade.side == Some(OrderSide::Sell)),
        }
    }
}

/// Counts a trade in (`added`) or out, `count` being the trades whose volume `sum` holds.
fn count(count: &mut usize, sum: &mut f64, size: f64, added: bool) {
    *count = match added {
        true => *count + 1,
        false => count.saturating_sub(1),
    };
    *sum = if *count == 0 { 0.0 } else { *sum + size };
}

/// The trades the chart holds, summed as the grouping says, and how to draw them.
pub(crate) struct VolumeBubbles {
    pub(crate) config: VolumeBubblesConfig,
    clock: BarClock,
    /// The bar of the latest per-bar trade, so a stream of trades finds its session once per
    /// trading date.
    placement: Placement,
    step: Option<f64>,
    /// Milliseconds of a time window, for [`BubbleGrouping::TimeWindow`].
    window: i64,
    /// Executions of a group, for [`BubbleGrouping::Executions`].
    group: usize,
    /// By bar open time or window start, then price level, so the bubbles of a run of bars are
    /// one range. Empty for the groupings that keep the trades.
    bubbles: BTreeMap<(DateTime<Utc>, i64), Bubble>,
    /// The held trades by time, for the groupings that keep them: those of the chart's bounded
    /// trade store, which says when one is evicted.
    trades: VecDeque<Tick>,
    bursts: VecDeque<Bubble>,
    /// Trades evicted from the front of `trades`, so groups of executions keep their edges as
    /// the oldest trades go.
    evicted: usize,
    /// The mesh of the last frame, refilled in place once the tessellator has let go of it.
    mesh: Mutex<Arc<Mesh>>,
}

impl VolumeBubbles {
    /// Sums `trades` as the configured grouping says, a price level being the configured step
    /// high, else `tick_size`.
    pub(crate) fn new<'a>(
        config: VolumeBubblesConfig,
        clock: BarClock,
        tick_size: Option<f64>,
        trades: impl IntoIterator<Item = &'a Tick>,
    ) -> Self {
        let step = match config.grouping {
            BubbleGrouping::PriceStep(step) => Some(step),
            _ => tick_size,
        }
        .filter(|step| step.is_finite() && *step > 0.0);
        let window = match config.grouping {
            BubbleGrouping::TimeWindow(window) | BubbleGrouping::Burst(window) => {
                window.num_milliseconds().max(1)
            }
            _ => 1,
        };
        let group = match config.grouping {
            BubbleGrouping::Executions(count) => count.max(1),
            _ => 1,
        };
        let mut bubbles = Self {
            config,
            clock,
            placement: Placement::default(),
            step,
            window,
            group,
            bubbles: BTreeMap::new(),
            trades: VecDeque::new(),
            bursts: VecDeque::new(),
            evicted: 0,
            mesh: Mutex::default(),
        };
        for trade in trades {
            bubbles.fold(trade, true);
        }
        bubbles
    }

    /// Adds a trade the chart took (`added`), or takes out one it dropped.
    pub(crate) fn fold(&mut self, trade: &Tick, added: bool) {
        if matches!(
            self.config.grouping,
            BubbleGrouping::Ungrouped
                | BubbleGrouping::Executions(_)
                | BubbleGrouping::AggressiveOrder
                | BubbleGrouping::Burst(_)
        ) {
            self.fold_trade(trade, added);
            return;
        }
        let (level, price) = match self.step {
            Some(step) => {
                let level = (trade.price / step).round();
                (level as i64, level * step)
            }
            // Trades are finite, so equal keys are equal prices; the flip orders negative prices
            // as `f64::total_cmp` does.
            None => {
                let bits = trade.price.to_bits() as i64;
                (bits ^ (((bits >> 63) as u64) >> 1) as i64, trade.price)
            }
        };
        let (open, at) = match self.config.grouping {
            BubbleGrouping::TimeWindow(_) => {
                let millis = trade.ts.timestamp_millis();
                let start = millis - millis.rem_euclid(self.window);
                let start = DateTime::from_timestamp_millis(start).unwrap_or(trade.ts);
                (start, start + TimeDelta::milliseconds(self.window / 2))
            }
            _ => {
                let bar = self.placement.open(&self.clock, trade.ts);
                (bar, bar)
            }
        };
        let key = (open, level);
        let bubble = self.bubbles.entry(key).or_insert_with(|| Bubble {
            at,
            price,
            ..Bubble::default()
        });
        let size = if added { trade.size } else { -trade.size };
        count(&mut bubble.trades, &mut bubble.volume, size, added);
        match trade.side {
            Some(OrderSide::Buy) => count(&mut bubble.buys, &mut bubble.buy, size, added),
            Some(OrderSide::Sell) => count(&mut bubble.sells, &mut bubble.sell, size, added),
            None => {}
        }
        if bubble.trades == 0 {
            self.bubbles.remove(&key);
        }
    }

    /// Keeps `trade` in time order, after those at the same instant, or drops one equal to it.
    fn fold_trade(&mut self, trade: &Tick, added: bool) {
        if added {
            let at = self.trades.partition_point(|held| held.ts <= trade.ts);
            let append = at == self.trades.len();
            self.trades.insert(at, trade.clone());
            if matches!(self.config.grouping, BubbleGrouping::Burst(_)) {
                if append {
                    self.append_burst(trade);
                } else {
                    self.insert_burst(at, trade);
                }
            }
            return;
        }
        let first = self.trades.partition_point(|held| held.ts < trade.ts);
        let end = self.trades.partition_point(|held| held.ts <= trade.ts);
        if let Some(at) = (first..end).find(|&at| self.trades[at] == *trade) {
            self.trades.remove(at);
            self.evicted += usize::from(at == 0);
            if matches!(self.config.grouping, BubbleGrouping::Burst(_)) {
                if at == 0 {
                    let count = self.bursts.front().map_or(0, |b| b.trades);
                    if count <= 1 {
                        self.bursts.pop_front();
                    } else if !self.bursts[0].remove_first(trade, &self.trades[count - 2]) {
                        self.bursts[0] = Bubble::of_group(self.trades.iter().take(count - 1));
                    }
                } else {
                    let (index, start) = self.burst_before(at, self.trades.len() + 1);
                    self.refold_bursts(index, start);
                }
            }
        }
    }

    fn append_burst(&mut self, trade: &Tick) {
        if let Some(last) = self.bursts.back_mut()
            && trade.side == last.side()
            && trade.ts - last.at <= TimeDelta::milliseconds(self.window)
        {
            last.add_execution(trade);
            return;
        }
        self.bursts.push_back(Bubble::of(trade));
    }

    /// The burst holding the trade before index `at`, where a trade is inserted or removed, and
    /// the index of its first trade, among bursts that held `held` trades; the first burst for
    /// `at` 0. Walks back from the newest burst, as late trades are mostly recent.
    fn burst_before(&self, at: usize, held: usize) -> (usize, usize) {
        let (mut index, mut start) = (self.bursts.len(), held);
        while index > 0 && start >= at {
            index -= 1;
            start -= self.bursts[index].trades;
        }
        (index, start)
    }

    /// Groups a late `trade`, inserted at `at`: inside a burst of its side, between two of its
    /// trades, it joins that burst; otherwise the bursts from the one before it are refolded.
    fn insert_burst(&mut self, at: usize, trade: &Tick) {
        let (index, start) = self.burst_before(at, self.trades.len() - 1);
        if let Some(burst) = self.bursts.get_mut(index)
            && at > 0
            && at < start + burst.trades
            && trade.side == burst.side()
        {
            let last = burst.at;
            burst.add_execution(trade);
            burst.at = last;
            return;
        }
        self.refold_bursts(index, start);
    }

    /// Drops the bursts from `index` on and groups the trades again from `start`, the first
    /// trade of that burst: corrections can arrive out of order, and the earlier bursts stay.
    fn refold_bursts(&mut self, index: usize, start: usize) {
        self.bursts.truncate(index);
        for at in start..self.trades.len() {
            let trade = self.trades[at].clone();
            self.append_burst(&trade);
        }
    }

    /// The bubbles from the bars that open from `first` to `last`, in time order, by price level
    /// within a bar. With a time window, those of the windows that start from a window before
    /// `first`; with executions kept, those of the executions at those times, and of the groups
    /// they belong to.
    pub(crate) fn between(
        &self,
        first: DateTime<Utc>,
        last: DateTime<Utc>,
    ) -> impl Iterator<Item = Bubble> {
        let last = last.max(first);
        let mut shown = Vec::new();
        match self.config.grouping {
            BubbleGrouping::Burst(_) => {
                let from = self.bursts.partition_point(|b| b.at < first);
                shown.extend(
                    self.bursts
                        .iter()
                        .skip(from)
                        .take_while(|b| b.at <= last)
                        .cloned(),
                );
            }
            BubbleGrouping::Ungrouped => {
                let from = self.trades.partition_point(|t| t.ts < first);
                shown.extend(
                    self.trades
                        .iter()
                        .skip(from)
                        .take_while(|t| t.ts <= last)
                        .map(Bubble::of),
                );
            }
            BubbleGrouping::Executions(_) => {
                let from = self.trades.partition_point(|t| t.ts < first);
                let to = self.trades.partition_point(|t| t.ts <= last);
                // Whole groups: from the edge at or before the first trade to the one after the
                // last.
                let mut at = from - ((self.evicted + from) % self.group).min(from);
                let end = to + (self.group - (self.evicted + to) % self.group) % self.group;
                while from < to && at < end.min(self.trades.len()) {
                    let next =
                        (at + self.group - (self.evicted + at) % self.group).min(self.trades.len());
                    shown.push(Bubble::of_group(self.trades.range(at..next)));
                    at = next;
                }
            }
            BubbleGrouping::AggressiveOrder => {
                let from = self.trades.partition_point(|t| t.ts < first);
                let to = self.trades.partition_point(|t| t.ts <= last);
                // An order's fills share its instant, so each instant's fills are grouped on their own,
                // in the order of each order's first fill.
                let mut orders: Vec<Bubble> = Vec::new();
                let mut index: HashMap<u64, usize> = HashMap::new();
                let mut at = from;
                while at < to {
                    let instant = self.trades[at].ts;
                    while at < to && self.trades[at].ts == instant {
                        let fill = &self.trades[at];
                        match fill.aggressor_order_id.and_then(|id| index.get(&id)) {
                            Some(&i) => orders[i].add_execution(fill),
                            None => {
                                if let Some(id) = fill.aggressor_order_id {
                                    index.insert(id, orders.len());
                                }
                                orders.push(Bubble::of_group(std::iter::once(fill)));
                            }
                        }
                        at += 1;
                    }
                    shown.append(&mut orders);
                    index.clear();
                }
            }
            _ => {
                let lower = match self.config.grouping {
                    BubbleGrouping::TimeWindow(_) => first - TimeDelta::milliseconds(self.window),
                    _ => first,
                };
                let range = (lower, i64::MIN)..=(last, i64::MAX);
                shown.extend(self.bubbles.range(range).map(|(_, bubble)| bubble.clone()));
            }
        }
        shown.into_iter()
    }

    /// Draws the bubbles of `bars`, the visible bars, the `i`th bar's at `x(i)` and `spacing`
    /// apart. Bubbles that do not sit on a bar's centre are placed in its slot by their time, on a
    /// daily or longer clock with a session in the bar of their trading date, by the time since
    /// its first instant.
    pub(crate) fn render(
        &self,
        painter: &Painter,
        bars: &[Bar],
        spacing: f32,
        x: impl Fn(usize) -> f32,
        price_to_y: impl Fn(f64) -> f32,
    ) {
        if bars.is_empty() {
            return;
        }
        let slot = self.clock.timeframe().map_or(0, |t| t.duration_ms());
        // The clock walks a calendar for each call, so each bar's open is asked once.
        let opens: Vec<_> = bars
            .iter()
            .map(|bar| self.clock.bar_open(bar.time))
            .collect();
        let open_of = |i: usize| opens[i];
        let slot_of = |i: usize| match bars.get(i + 1) {
            Some(_) if slot > 0 => slot.min((open_of(i + 1) - open_of(i)).num_milliseconds()),
            Some(_) => (open_of(i + 1) - open_of(i)).num_milliseconds(),
            None => slot,
        };
        let end = opens[opens.len() - 1] + TimeDelta::milliseconds(slot_of(bars.len() - 1));
        // On a daily or longer clock with a session a bar holds its trading dates, whose
        // executions can start before its open and end after the next bar's.
        let instants = self.clock.has_session()
            && slot >= Timeframe::Day1.duration_ms()
            && !matches!(
                self.config.grouping,
                BubbleGrouping::Automatic | BubbleGrouping::PriceStep(_)
            );
        let reach = TimeDelta::days(if instants { 2 } else { 0 });
        let first = opens[0]
            .checked_sub_signed(reach)
            .unwrap_or(DateTime::<Utc>::MIN_UTC);
        let last = end
            .checked_add_signed(reach)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let (mut placement, mut start) = (Placement::default(), None);
        let mut shown: Vec<(f32, f32, Bubble)> = Vec::new();
        for bubble in self.between(first, last) {
            let i = match instants {
                true => opens
                    .binary_search(&placement.open(&self.clock, bubble.at))
                    .ok(),
                false => opens
                    .partition_point(|open| *open <= bubble.at)
                    .checked_sub(1),
            };
            let Some(i) = i else { continue };
            // The first instant of the bar, found once per bar: bubbles come in time order.
            let from = match start {
                Some((bar, from)) if bar == i => from,
                _ if instants => {
                    let from = self.clock.instant_start(bubble.at);
                    start = Some((i, from));
                    from
                }
                _ => open_of(i),
            };
            let elapsed = (bubble.at - from).num_milliseconds();
            let (x, merges) = match self.config.grouping {
                BubbleGrouping::Automatic | BubbleGrouping::PriceStep(_) => {
                    if open_of(i) != bubble.at {
                        continue;
                    }
                    (x(i), true)
                }
                _ if elapsed < slot_of(i) => {
                    let share = elapsed as f32 / slot_of(i) as f32;
                    (x(i) + (share - 0.5) * spacing, false)
                }
                _ if slot_of(i) == 0 && elapsed == 0 => (x(i), false),
                _ => continue,
            };
            // A bar's levels come in price order, so those on one row are adjacent.
            let y = price_to_y(bubble.price).round();
            match shown.last_mut() {
                Some((at, row, merged)) if merges && (*at, *row) == (x, y) => merged.merge(&bubble),
                _ => shown.push((x, y, bubble)),
            }
        }
        let max_diameter = if self.config.grouping == BubbleGrouping::Automatic {
            group_on_screen(&mut shown, spacing).min(self.config.max_diameter)
        } else {
            self.config.max_diameter
        };
        let ranked = self.config.min_size_filter.is_none()
            && matches!(
                self.config.grouping,
                BubbleGrouping::Ungrouped
                    | BubbleGrouping::AggressiveOrder
                    | BubbleGrouping::Burst(_)
            );
        // Invisible trades must not set either the size scale or the automatic threshold.
        let plot = painter.clip_rect();
        shown.retain(|(x, y, _)| plot.contains(Pos2::new(*x, *y)));
        let min_size = match self.config.min_size_filter {
            Some(size) => size,
            None if ranked => std_devs_above_mean(shown.iter().map(|(_, _, b)| b.volume), 2.0),
            None => f64::NEG_INFINITY,
        };
        shown.retain(|(_, _, bubble)| bubble.volume >= min_size);
        if ranked && shown.len() > DEFAULT_BUBBLES {
            let mut volumes: Vec<f64> = shown.iter().map(|(_, _, b)| b.volume).collect();
            let cut = *volumes
                .select_nth_unstable_by(DEFAULT_BUBBLES - 1, |a, b| b.total_cmp(a))
                .1;
            let room = DEFAULT_BUBBLES - volumes.iter().filter(|v| **v > cut).count();
            // `shown` is in time order, so the oldest trades tied at the cut go first.
            let mut older = volumes.iter().filter(|v| **v == cut).count() - room;
            shown.retain(|(_, _, bubble)| {
                let dropped = bubble.volume == cut && older > 0;
                older -= usize::from(dropped);
                bubble.volume >= cut && !dropped
            });
        }
        let mut scale = Scale::new(
            &self.config,
            shown.iter().flat_map(|(_, _, b)| {
                let (discs, n) = self.discs(b, 0.0);
                discs.into_iter().take(n).map(|(volume, _)| volume)
            }),
        );
        scale.max_diameter = max_diameter;
        if max_diameter < self.config.max_diameter {
            scale.min_diameter = scale.min_diameter.min(max_diameter / 4.0);
        }
        let max_delta = shown
            .iter()
            .map(|(_, _, b)| (b.buy - b.sell).abs())
            .fold(0.0, f64::max);
        let border = self.config.show_border.then(|| {
            if max_diameter < self.config.max_diameter {
                self.config.border_color.gamma_multiply(0.5)
            } else {
                self.config.border_color
            }
        });
        // One mesh for every bubble: the tessellator takes far longer over a circle shape per
        // bubble than over copying these vertices, and a fresh mesh of this size every frame
        // costs about as much again in page faults.
        let mut last = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        let mut mesh = Arc::try_unwrap(std::mem::take(&mut *last)).unwrap_or_default();
        mesh.clear();
        for (x, y, bubble) in &shown {
            let (outlines, _) =
                self.discs_with_opacity(bubble, max_delta, self.config.opacity.max(224));
            let center = Pos2::new(*x, *y);
            let (discs, n) = self.discs(bubble, max_delta);
            for (index, &(volume, color)) in discs[..n].iter().enumerate() {
                let border = if self.config.show_border && self.config.border_by_side {
                    Some(outlines[index].1)
                } else {
                    border
                };
                let radius = scale.diameter(volume) / 2.0;
                add_disc(
                    &mut mesh,
                    center,
                    radius,
                    color,
                    border,
                    self.config.shaded,
                    painter.pixels_per_point(),
                );
            }
        }
        *last = Arc::new(mesh);
        painter.add(Shape::Mesh(Arc::clone(&last)));
        drop(last);
        if let Some(minimum) = self
            .config
            .label_min_diameter
            .filter(|d| d.is_finite() && *d > 0.0)
        {
            use crate::theme::ThemeExt;
            let color = painter.ctx().active_theme().ui.text;
            let mut occupied = HashSet::new();
            for (x, y, bubble) in &shown {
                let (discs, _) = self.discs(bubble, max_delta);
                let diameter = scale.diameter(discs[0].0);
                let center = Pos2::new(*x, *y);
                if diameter < minimum || !painter.clip_rect().contains(center) {
                    continue;
                }
                let text = crate::scales::StudyFormat::Volume.format(bubble.volume, None);
                let galley = painter.layout_no_wrap(text, egui::FontId::proportional(10.0), color);
                if galley.size().length() > diameter - 4.0 {
                    continue;
                }
                let rect = egui::Rect::from_center_size(center, galley.size()).expand(2.0);
                let cells: Vec<_> = ((rect.left() / 32.0).floor() as i32
                    ..=(rect.right() / 32.0).floor() as i32)
                    .flat_map(|x| {
                        ((rect.top() / 16.0).floor() as i32..=(rect.bottom() / 16.0).floor() as i32)
                            .map(move |y| (x, y))
                    })
                    .collect();
                if cells.iter().any(|cell| occupied.contains(cell)) {
                    continue;
                }
                occupied.extend(cells);
                painter.galley(center - galley.size() * 0.5, galley, color);
            }
        }
    }

    /// The circles of a bubble, the largest first, as the volume that sizes each and its colour,
    /// and how many of the two there are.
    fn discs(&self, bubble: &Bubble, max_delta: f64) -> ([(f64, Color32); 2], usize) {
        self.discs_with_opacity(bubble, max_delta, self.config.opacity)
    }

    fn discs_with_opacity(
        &self,
        bubble: &Bubble,
        max_delta: f64,
        opacity: u8,
    ) -> ([(f64, Color32); 2], usize) {
        let config = &self.config;
        let mut discs = [(bubble.volume, self.color(bubble, max_delta, opacity)); 2];
        if config.color_by != BubbleColor::Split || bubble.buy + bubble.sell <= 0.0 {
            return (discs, 1);
        }
        let mut sides = [
            (bubble.sell, bubble.sells, config.sell_color),
            (bubble.buy, bubble.buys, config.buy_color),
        ];
        sides.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut n = 0;
        for (volume, trades, color) in sides {
            if trades > 0 {
                discs[n] = (volume, with_opacity(color, opacity));
                n += 1;
            }
        }
        (discs, n)
    }

    fn color(&self, bubble: &Bubble, max_delta: f64, mut opacity: u8) -> Color32 {
        let config = &self.config;
        let sided = bubble.buy + bubble.sell;
        let delta = bubble.buy - bubble.sell;
        let base = match config.color_by {
            BubbleColor::Volume => config.neutral_color,
            BubbleColor::DeltaPercent if bubble.volume > 0.0 => {
                let share = (delta.abs() / bubble.volume).min(1.0) as f32;
                let side = if delta >= 0.0 {
                    config.buy_color
                } else {
                    config.sell_color
                };
                config.neutral_color.lerp_to_gamma(side, share)
            }
            _ if bubble.buys + bubble.sells == 0 || sided <= 0.0 => config.neutral_color,
            BubbleColor::Side if bubble.buy > bubble.sell => config.buy_color,
            BubbleColor::Side if bubble.sell > bubble.buy => config.sell_color,
            BubbleColor::Delta => {
                let buy_share = (bubble.buy / sided) as f32;
                config.sell_color.lerp_to_gamma(config.buy_color, buy_share)
            }
            BubbleColor::AbsoluteDelta if delta != 0.0 => {
                let share = (delta.abs() / max_delta).min(1.0) as f32;
                opacity = (f32::from(opacity) * (0.2 + 0.8 * share)).round() as u8;
                if delta > 0.0 {
                    config.buy_color
                } else {
                    config.sell_color
                }
            }
            _ => config.neutral_color,
        };
        with_opacity(base, opacity)
    }
}

/// Merges crowded automatic bubbles on a 12-point grid and returns the diameter that leaves a
/// quarter of the available spacing clear. Sparse bars and levels keep their exact positions.
fn group_on_screen(shown: &mut Vec<(f32, f32, Bubble)>, spacing: f32) -> f32 {
    let gap = shown
        .windows(2)
        .filter(|pair| pair[0].0 == pair[1].0)
        .map(|pair| (pair[0].1 - pair[1].1).abs())
        .fold(f32::INFINITY, f32::min);
    let width = spacing.max(12.0);
    let merge_x = spacing < 12.0;
    let merge_y = gap < 12.0 || merge_x;
    if merge_y {
        let mut cells: BTreeMap<_, (f32, f32, Bubble)> = BTreeMap::new();
        for (mut x, mut y, bubble) in shown.drain(..) {
            if merge_x {
                x = ((x / width).floor() + 0.5) * width;
            }
            y = (y / 12.0).round() * 12.0;
            cells
                .entry((x.to_bits(), y.to_bits()))
                .and_modify(|(_, _, merged)| merged.merge(&bubble))
                .or_insert((x, y, bubble));
        }
        shown.extend(cells.into_values());
    }
    0.75 * width.min(if merge_y { 12.0 } else { gap })
}

fn with_opacity(color: Color32, opacity: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), opacity)
}

/// Appends a disc of `fill` to `mesh`, ringed outside by a hairline of `border`, with edges
/// faded over one physical pixel as the tessellator fades them. The polygon has the fewest sides
/// that keep it within a quarter of a physical pixel of the circle at `pixels_per_point`. With
/// `shaded`, the fan's apex moves towards the top left and takes a lighter colour at the fill's
/// opacity, at no extra vertex.
fn add_disc(
    mesh: &mut Mesh,
    center: Pos2,
    radius: f32,
    fill: Color32,
    border: Option<Color32>,
    shaded: bool,
    pixels_per_point: f32,
) {
    let half = 0.5 / pixels_per_point;
    let inner = (radius - half).max(0.0);
    let width = DESIGN_TOKENS.stroke.hairline;
    // Ring radii and colours from the centre out; a hairline no wider than the fade peaks once.
    let rings: &[(f32, Color32)] = match border {
        None => &[(inner, fill), (radius + half, Color32::TRANSPARENT)],
        Some(border) if width <= 2.0 * half => &[
            (inner, fill),
            (radius + half, border),
            (radius + width + half, Color32::TRANSPARENT),
        ],
        Some(border) => &[
            (inner, fill),
            (radius + half, border),
            (radius + width - half, border),
            (radius + width + half, Color32::TRANSPARENT),
        ],
    };
    let outer = rings[rings.len() - 1].0 * pixels_per_point;
    let max_step = (1.0 - 0.25 / outer).clamp(-1.0, 1.0).acos();
    let sides = ((std::f32::consts::PI / max_step).ceil() as u32).clamp(8, 256);
    let (sin, cos) = (std::f32::consts::TAU / sides as f32).sin_cos();
    let per_side = rings.len() as u32;
    let first = mesh.vertices.len() as u32;
    mesh.reserve_vertices(1 + (sides * per_side) as usize);
    mesh.reserve_triangles((sides * (2 * per_side - 1)) as usize);
    if shaded {
        mesh.colored_vertex(
            center - Vec2::splat(inner / 3.0),
            fill.lerp_to_gamma(Color32::from_white_alpha(fill.a()), 0.4),
        );
    } else {
        mesh.colored_vertex(center, fill);
    }
    let mut direction = Vec2::X;
    for side in 0..sides {
        for &(r, color) in rings {
            mesh.colored_vertex(center + r * direction, color);
        }
        direction = Vec2::new(
            direction.x * cos - direction.y * sin,
            direction.x * sin + direction.y * cos,
        );
        let a = first + 1 + side * per_side;
        let b = first + 1 + (side + 1) % sides * per_side;
        mesh.add_triangle(first, a, b);
        for ring in 0..per_side - 1 {
            mesh.add_triangle(a + ring, b + ring, a + ring + 1);
            mesh.add_triangle(b + ring, b + ring + 1, a + ring + 1);
        }
    }
}

/// The mean of `volumes` plus `std_devs` of their population standard deviations, kept as a
/// running mean so that equal volumes reach it exactly instead of missing it by a rounding error.
fn std_devs_above_mean(volumes: impl Iterator<Item = f64>, std_devs: f64) -> f64 {
    let (mut count, mut mean, mut squares) = (0.0, 0.0, 0.0);
    for volume in volumes {
        count += 1.0;
        let before = volume - mean;
        mean += before / count;
        squares += before * (volume - mean);
    }
    mean + std_devs * (squares / f64::max(count, 1.0)).sqrt()
}

/// Diameters for the volumes of the bubbles drawn together.
struct Scale {
    low: f64,
    high: f64,
    mode: BubbleScalingMode,
    min_diameter: f32,
    max_diameter: f32,
}

impl Scale {
    /// Spans the diameters over `volumes`, the largest clamped to the configured number of
    /// standard deviations above their mean.
    fn new(config: &VolumeBubblesConfig, volumes: impl Iterator<Item = f64> + Clone) -> Self {
        let cap = std_devs_above_mean(volumes.clone(), config.clamp_std_devs);
        let low = volumes.clone().fold(f64::INFINITY, f64::min);
        let high = volumes.fold(f64::NEG_INFINITY, f64::max).min(cap);
        Self {
            low,
            high,
            mode: config.scaling_mode,
            min_diameter: config.min_diameter,
            max_diameter: config.max_diameter,
        }
    }

    fn diameter(&self, volume: f64) -> f32 {
        let scaled = |volume: f64| match self.mode {
            BubbleScalingMode::Linear => volume,
            BubbleScalingMode::Logarithmic => volume.max(0.0).ln_1p(),
            BubbleScalingMode::SquareRoot | BubbleScalingMode::Area => volume.max(0.0).sqrt(),
        };
        let (low, high) = (scaled(self.low), scaled(self.high));
        if self.mode == BubbleScalingMode::Area {
            let share = scaled(volume.min(self.high)) / high.max(f64::MIN_POSITIVE);
            return (share as f32 * self.max_diameter).max(self.min_diameter);
        }
        if high <= low {
            return (self.min_diameter + self.max_diameter) / 2.0;
        }
        let share = ((scaled(volume.min(self.high)) - low) / (high - low)).clamp(0.0, 1.0);
        self.min_diameter + share as f32 * (self.max_diameter - self.min_diameter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::trades::Trades;
    use BubbleGrouping::{
        AggressiveOrder, Automatic, Executions, PriceStep, TimeWindow, Ungrouped,
    };

    /// A trade `second` seconds after 10:00.
    fn trade(second: i64, price: f64, size: f64, side: Option<OrderSide>) -> Tick {
        let ts = "2024-03-15T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        Tick::new(ts + TimeDelta::seconds(second), price, size, side)
    }

    /// Asserts the discs of five one-minute bars from 10:00, `spacing` apart from x = 100, y being
    /// 200 less the price. Each disc is `(x, y, diameter, fill, border)`.
    fn assert_draws(
        name: &str,
        config: VolumeBubblesConfig,
        spacing: f32,
        trades: &[Tick],
        expected: Vec<(f32, f32, f32, Color32, Option<Color32>)>,
    ) {
        assert_draws_in(
            egui::Rect::EVERYTHING,
            name,
            config,
            spacing,
            trades,
            expected,
        );
    }

    /// [`assert_draws`] through a painter clipped to `plot`.
    fn assert_draws_in(
        plot: egui::Rect,
        name: &str,
        config: VolumeBubblesConfig,
        spacing: f32,
        trades: &[Tick],
        expected: Vec<(f32, f32, f32, Color32, Option<Color32>)>,
    ) {
        let bars: Vec<_> = (0..5)
            .map(|i| {
                Bar::new(
                    trade(i * 60, 0.0, 0.0, None).ts,
                    100.0,
                    101.0,
                    20.0,
                    80.0,
                    1.0,
                )
            })
            .collect();
        let shaded = config.shaded;
        let bubbles = VolumeBubbles::new(config, BarClock::new(Timeframe::Min1), Some(1.0), trades);
        let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            bubbles.render(
                &ui.painter().with_clip_rect(plot),
                &bars,
                spacing,
                |i| 100.0 + spacing * i as f32,
                |p| 200.0 - p as f32,
            );
        });
        output.textures_delta.clear();
        let mesh = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap();
        let mut wanted = Mesh::default();
        for (x, y, diameter, color, border) in expected {
            add_disc(
                &mut wanted,
                Pos2::new(x, y),
                diameter / 2.0,
                color,
                border,
                shaded,
                1.0,
            );
        }
        assert_eq!(mesh.vertices.len(), wanted.vertices.len(), "{name}");
        assert_eq!(mesh.indices, wanted.indices, "{name}");
        for (got, expected) in mesh.vertices.iter().zip(&wanted.vertices) {
            assert!(
                (got.pos - expected.pos).length() < 1e-4,
                "{name}: {got:?} vs {expected:?}"
            );
            assert_eq!(got.color, expected.color, "{name}");
        }
    }

    /// Guards the aggregation in data space and its bound: trades of one one-minute bar at one
    /// price level make one bubble wherever they sit on screen, a bubble is stamped with its
    /// bar, the level is the configured step else the tick size, and a trade the store evicts
    /// leaves its bubble, so the bubbles never hold more than the bounded store, nor a rounding
    /// residue on a side whose trades all left.
    #[test]
    fn bubbles_sum_the_held_trades_per_bar_and_price_level() {
        let (buy, sell) = (Some(OrderSide::Buy), Some(OrderSide::Sell));
        let ten = "2024-03-15T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let ten_one = ten + TimeDelta::minutes(1);
        #[rustfmt::skip]
        let cases = [
            ("a level and a bar make one bubble", Automatic, Some(0.5), 10,
                vec![trade(1, 100.1, 2.0, buy), trade(50, 99.9, 3.0, sell), trade(59, 100.2, 1.0, None),
                    trade(61, 100.0, 4.0, buy)],
                vec![(ten, 100.0, 2.0, 3.0, 6.0, 3, 1, 1), (ten_one, 100.0, 4.0, 0.0, 4.0, 1, 1, 0)]),
            ("the configured step wins over the tick size", PriceStep(1.0), Some(0.5), 10,
                vec![trade(1, 100.4, 1.0, buy), trade(2, 99.6, 1.0, buy), trade(3, 101.0, 1.0, sell)],
                vec![(ten, 100.0, 2.0, 0.0, 2.0, 2, 2, 0), (ten, 101.0, 0.0, 1.0, 1.0, 1, 0, 1)]),
            ("without a step every price has its own bubble", Automatic, None, 10,
                vec![trade(1, 100.1, 1.0, buy), trade(2, 100.2, 1.0, buy), trade(3, 100.1, 2.0, buy)],
                vec![(ten, 100.1, 3.0, 0.0, 3.0, 2, 2, 0), (ten, 100.2, 1.0, 0.0, 1.0, 1, 1, 0)]),
            ("an evicted trade leaves its bubble", Automatic, Some(1.0), 2,
                vec![trade(1, 100.0, 1.0, buy), trade(61, 100.0, 2.0, sell), trade(62, 101.0, 5.0, buy)],
                vec![(ten_one, 100.0, 0.0, 2.0, 2.0, 1, 0, 1), (ten_one, 101.0, 5.0, 0.0, 5.0, 1, 1, 0)]),
            ("a side whose trades were all evicted holds no volume", Automatic, Some(1.0), 1,
                vec![trade(1, 100.0, 0.1, buy), trade(2, 100.0, 0.2, buy), trade(3, 100.0, 1.0, None)],
                vec![(ten, 100.0, 0.0, 0.0, 1.0, 1, 0, 0)]),
        ];
        for (name, grouping, tick_size, capacity, trades, expected) in cases {
            let config = VolumeBubblesConfig {
                grouping,
                ..VolumeBubblesConfig::default()
            };
            let clock = BarClock::new(Timeframe::Min1);
            let mut bubbles = VolumeBubbles::new(config, clock, tick_size, []);
            let mut store = Trades::new(capacity);
            for trade in trades {
                let mut pending = store.empty();
                pending.push(trade);
                store.append(pending, &mut |trade, added| bubbles.fold(trade, added));
            }
            let got = Vec::from_iter((bubbles.between(ten, ten_one)).map(|b| {
                (
                    b.at, b.price, b.buy, b.sell, b.volume, b.trades, b.buys, b.sells,
                )
            }));
            assert_eq!(got, expected, "{name}");
        }
    }

    /// Guards the shape of a bubble at 1x and 2x: every side stays within a quarter of a physical
    /// pixel of the circle, the fill ends half a pixel inside the radius, and the edge fades to
    /// nothing half a pixel past the radius, or past the hairline outside it with a border. Too
    /// few sides, a rotation that drifts or a ring at the wrong radius fails it. A shaded bubble
    /// differs only in the fan's first vertex, a lighter one offset towards the top left.
    #[test]
    fn bubbles_stay_round_and_fade_over_one_pixel() {
        let (fill, border) = (Color32::RED, Color32::WHITE);
        for (radius, ppp, with_border, shaded) in [
            (2.0, 1.0, false, false),
            (2.0, 2.0, true, false),
            (12.0, 1.0, true, false),
            (20.0, 1.0, false, false),
            (20.0, 2.0, true, false),
            (20.0, 1.0, false, true),
            (2.0, 2.0, true, true),
        ] {
            let half = 0.5 / ppp;
            let rings = match (with_border, ppp) {
                (false, _) => vec![(radius - half, fill), (radius + half, Color32::TRANSPARENT)],
                (true, 1.0) => vec![
                    (radius - half, fill),
                    (radius + half, border),
                    (radius + 1.0 + half, Color32::TRANSPARENT),
                ],
                (true, _) => vec![
                    (radius - half, fill),
                    (radius + half, border),
                    (radius + 1.0 - half, border),
                    (radius + 1.0 + half, Color32::TRANSPARENT),
                ],
            };
            let center = Pos2::new(100.0, 50.0);
            let mut mesh = Mesh::default();
            add_disc(
                &mut mesh,
                center,
                radius,
                fill,
                with_border.then_some(border),
                shaded,
                ppp,
            );
            let case = format!("radius {radius} at {ppp}x, border {with_border}, shaded {shaded}");
            assert!(mesh.is_valid(), "{case}");
            // 0.4 of the way from the red fill to white, a third of the fill's radius up and left.
            let (apex, color) = if shaded {
                (
                    center - Vec2::splat((radius - half) / 3.0),
                    Color32::from_rgb(255, 102, 102),
                )
            } else {
                (center, fill)
            };
            assert!((mesh.vertices[0].pos - apex).length() < 1e-3, "{case}");
            assert_eq!(mesh.vertices[0].color, color, "{case}");
            let sides = (mesh.vertices.len() - 1) / rings.len();
            assert_eq!(
                mesh.indices.len(),
                3 * sides * (2 * rings.len() - 1),
                "{case}"
            );
            for (ring, (r, color)) in rings.iter().enumerate() {
                let at = |side: usize| mesh.vertices[1 + side % sides * rings.len() + ring];
                for side in 0..sides {
                    let (a, b) = (at(side), at(side + 1));
                    assert!(((a.pos - center).length() - r).abs() < 1e-3, "{case}");
                    assert_eq!(a.color, *color, "{case}");
                    let middle = (a.pos + b.pos.to_vec2()) / 2.0;
                    let error = (r - (middle - center).length()) * ppp;
                    assert!((0.0..=0.25).contains(&error), "{case}: {error} px");
                }
            }
        }
        // The highlight keeps the opacity: 0.4 from premultiplied (128, 0, 0, 128) to gray 128.
        let mut mesh = Mesh::default();
        let fill = Color32::from_rgba_premultiplied(128, 0, 0, 128);
        add_disc(&mut mesh, Pos2::ZERO, 20.0, fill, None, true, 1.0);
        assert_eq!(
            mesh.vertices[0].color,
            Color32::from_rgba_premultiplied(128, 51, 51, 128)
        );
    }

    /// Guards the clamp of outliers: the sizes span the bubbles drawn together, and a volume
    /// beyond the mean plus `clamp_std_devs` standard deviations draws at the maximum diameter
    /// without shrinking the others. Expected values from the population formula computed
    /// independently.
    #[test]
    fn a_large_print_does_not_shrink_the_other_bubbles() {
        let volumes = [[10.0; 9].as_slice(), &[20.0, 1000.0]].concat();
        let config = |clamp_std_devs| VolumeBubblesConfig {
            min_diameter: 0.0,
            max_diameter: 100.0,
            scaling_mode: BubbleScalingMode::Linear,
            clamp_std_devs,
            ..VolumeBubblesConfig::default()
        };
        for (clamp, expected) in [
            (f64::INFINITY, [0.0, 1.010_101, 100.0]),
            (1.0, [0.0, 2.664_954, 100.0]),
        ] {
            let scale = Scale::new(&config(clamp), volumes.iter().copied());
            let got = [10.0, 20.0, 1000.0].map(|volume| scale.diameter(volume));
            for (got, expected) in got.into_iter().zip(expected) {
                assert!(
                    (got - expected).abs() < 1e-4,
                    "clamp {clamp}: {got} vs {expected}"
                );
            }
        }
    }

    /// Guards the groupings that do not follow the bar interval: fills of one instant and price
    /// stay separate when ungrouped, a time window and a price level make one bubble, and groups
    /// of executions keep their edges when the store evicts the oldest trade, so a bubble does
    /// not change shape as the tape moves. Expected values worked out by hand: `(seconds after
    /// 10:00, price, buy, sell, volume)`.
    #[test]
    fn groupings_other_than_the_bar_make_the_expected_bubbles() {
        let (buy, sell) = (Some(OrderSide::Buy), Some(OrderSide::Sell));
        let ten = "2024-03-15T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let tape = || {
            vec![
                trade(1, 100.0, 2.0, buy),
                trade(2, 102.0, 2.0, sell),
                trade(2, 102.0, 1.0, None),
                trade(12, 100.0, 3.0, sell),
            ]
        };
        #[rustfmt::skip]
        let cases = [
            ("ungrouped keeps fills of one instant and price apart", Ungrouped, 10,
                vec![(1, 100.0, 2.0, 0.0, 2.0), (2, 102.0, 0.0, 2.0, 2.0),
                    (2, 102.0, 0.0, 0.0, 1.0), (12, 100.0, 0.0, 3.0, 3.0)]),
            ("a time window and a level make one bubble, in the middle of the window", TimeWindow(TimeDelta::seconds(10)), 10,
                vec![(5, 100.0, 2.0, 0.0, 2.0), (5, 102.0, 0.0, 2.0, 3.0), (15, 100.0, 0.0, 3.0, 3.0)]),
            ("executions group at the volume weighted price and the last time", Executions(2), 10,
                vec![(2, 101.0, 2.0, 2.0, 4.0), (12, 100.5, 0.0, 3.0, 4.0)]),
            ("an eviction leaves the other groups as they were", Executions(2), 3,
                vec![(2, 102.0, 0.0, 2.0, 2.0), (12, 100.5, 0.0, 3.0, 4.0)]),
        ];
        for (name, grouping, capacity, expected) in cases {
            let config = VolumeBubblesConfig {
                grouping,
                ..VolumeBubblesConfig::default()
            };
            let clock = BarClock::new(Timeframe::Min1);
            let mut bubbles = VolumeBubbles::new(config, clock, Some(1.0), []);
            let mut store = Trades::new(capacity);
            for trade in tape() {
                let mut pending = store.empty();
                pending.push(trade);
                store.append(pending, &mut |trade, added| bubbles.fold(trade, added));
            }
            let got = Vec::from_iter(
                bubbles
                    .between(ten, ten + TimeDelta::minutes(1))
                    .map(|b| ((b.at - ten).num_seconds(), b.price, b.buy, b.sell, b.volume)),
            );
            assert_eq!(got, expected, "{name}");
        }
        // Prices and sizes whose products overflow still average to their price.
        let huge = [trade(1, 1e200, 1e200, buy), trade(2, 1e200, 1e200, buy)];
        let config = VolumeBubblesConfig {
            grouping: Executions(2),
            ..VolumeBubblesConfig::default()
        };
        let bubbles = VolumeBubbles::new(config, BarClock::new(Timeframe::Min1), Some(1.0), &huge);
        let prices: Vec<f64> = bubbles
            .between(ten, ten + TimeDelta::minutes(1))
            .map(|b| b.price)
            .collect();
        assert_eq!(prices, [1e200]);
        let opposite = [trade(1, -1e308, 1.0, buy), trade(2, 1e308, 1.0, buy)];
        let config = VolumeBubblesConfig {
            grouping: Executions(2),
            ..VolumeBubblesConfig::default()
        };
        let bubbles =
            VolumeBubbles::new(config, BarClock::new(Timeframe::Min1), Some(1.0), &opposite);
        assert_eq!(
            bubbles
                .between(ten, ten + TimeDelta::minutes(1))
                .next()
                .unwrap()
                .price,
            0.0
        );
    }

    /// Guards the colour rules: the delta as a share of the volume with a side differs from the
    /// share of all volume, which unknown-side trades pull toward neutral; the absolute delta
    /// fades against the largest visible one; split shows both sides in circles of their own
    /// volume, the larger first; plain volume ignores the side.
    #[test]
    fn each_colour_mode_colours_the_bubble_as_documented() {
        let config = |color_by| VolumeBubblesConfig {
            color_by,
            opacity: 200,
            buy_color: Color32::from_rgb(0, 255, 0),
            sell_color: Color32::from_rgb(255, 0, 0),
            neutral_color: Color32::from_rgb(100, 100, 100),
            ..VolumeBubblesConfig::default()
        };
        let bubble = |buy: f64, sell: f64, unknown: f64| Bubble {
            buy,
            sell,
            volume: buy + sell + unknown,
            buys: usize::from(buy > 0.0),
            sells: usize::from(sell > 0.0),
            trades: 1,
            ..Bubble::default()
        };
        let with = |c: Color32, a: u8| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
        let (green, red, gray) = (
            Color32::from_rgb(0, 255, 0),
            Color32::from_rgb(255, 0, 0),
            Color32::from_rgb(100, 100, 100),
        );
        #[rustfmt::skip]
        let cases = [
            (BubbleColor::Delta, bubble(2.0, 0.0, 2.0), 4.0, vec![(4.0, with(green, 200))]),
            (BubbleColor::DeltaPercent, bubble(2.0, 0.0, 2.0), 4.0, vec![(4.0, with(Color32::from_rgb(50, 178, 50), 200))]),
            (BubbleColor::DeltaPercent, bubble(0.0, 3.0, 0.0), 4.0, vec![(3.0, with(red, 200))]),
            (BubbleColor::DeltaPercent, bubble(0.0, 0.0, 5.0), 4.0, vec![(5.0, with(gray, 200))]),
            (BubbleColor::AbsoluteDelta, bubble(4.0, 0.0, 1.0), 4.0, vec![(5.0, with(green, 200))]),
            (BubbleColor::AbsoluteDelta, bubble(0.0, 1.0, 0.0), 4.0, vec![(1.0, with(red, 80))]),
            (BubbleColor::AbsoluteDelta, bubble(2.0, 2.0, 0.0), 4.0, vec![(4.0, with(gray, 200))]),
            (BubbleColor::Split, bubble(3.0, 1.0, 9.0), 0.0, vec![(3.0, with(green, 200)), (1.0, with(red, 200))]),
            (BubbleColor::Split, bubble(1.0, 3.0, 0.0), 0.0, vec![(3.0, with(red, 200)), (1.0, with(green, 200))]),
            (BubbleColor::Split, bubble(0.0, 0.0, 2.0), 0.0, vec![(2.0, with(gray, 200))]),
            (BubbleColor::Volume, bubble(4.0, 0.0, 0.0), 0.0, vec![(4.0, with(gray, 200))]),
        ];
        for (mode, bubble, max_delta, expected) in cases {
            let bubbles =
                VolumeBubbles::new(config(mode), BarClock::new(Timeframe::Min1), None, []);
            let (discs, n) = bubbles.discs(&bubble, max_delta);
            assert_eq!(discs[..n], expected[..], "{mode:?} {bubble:?}");
        }
    }

    /// Guards automatic screen density in both directions, conservation of volume and side
    /// through grouping and filtering, and the original sizes and borders where space permits
    /// or the grouping is explicit. Expected centres, totals and linear diameters are by hand.
    #[test]
    fn automatic_bubbles_leave_space_and_preserve_the_summarized_executions() {
        let (buy, sell) = (Some(OrderSide::Buy), Some(OrderSide::Sell));
        let tape = vec![
            trade(1, 100.0, 2.0, buy),
            trade(61, 99.0, 3.0, sell),
            trade(121, 100.0, 1.0, None),
            trade(181, 80.0, 12.0, buy),
            trade(241, 60.0, 9.0, sell),
        ];
        let config = VolumeBubblesConfig {
            scaling_mode: BubbleScalingMode::Linear,
            clamp_std_devs: f64::INFINITY,
            show_border: true,
            ..VolumeBubblesConfig::default()
        };
        let (green, red) = (
            with_opacity(config.buy_color, config.opacity),
            with_opacity(config.sell_color, config.opacity),
        );
        let [r, g, b, a] = config
            .border_color
            .to_array()
            .map(|channel| channel.div_ceil(2));
        let soft_border = Some(Color32::from_rgba_premultiplied(r, g, b, a));
        let border = Some(config.border_color);
        #[rustfmt::skip]
        let cases = [
            // A 12-point screen cell sums 2 buy + 3 sell + 1 unknown = 6 lots.
            // Diameters span 2.25..9 points for 6..12 lots, with half-opacity borders.
            ("session", Automatic, 3.0, None, tape.clone(),
                vec![(102.0, 96.0, 2.25, red, soft_border), (114.0, 120.0, 9.0, green, soft_border),
                     (114.0, 144.0, 5.625, red, soft_border)]),
            ("filter after screen grouping", Automatic, 3.0, Some(5.0), tape.clone(),
                vec![(102.0, 96.0, 2.25, red, soft_border), (114.0, 120.0, 9.0, green, soft_border),
                     (114.0, 144.0, 5.625, red, soft_border)]),
            ("vertical stack", Automatic, 80.0, None,
                vec![trade(1, 100.0, 2.0, buy), trade(2, 99.0, 3.0, sell), trade(61, 80.0, 12.0, buy), trade(121, 60.0, 8.5, sell)],
                vec![(100.0, 96.0, 2.25, red, soft_border), (180.0, 120.0, 9.0, green, soft_border),
                     (260.0, 144.0, 5.625, red, soft_border)]),
            ("spacious detail", Automatic, 80.0, None,
                vec![trade(1, 100.0, 2.0, buy), trade(61, 20.0, 12.0, sell)],
                vec![(100.0, 100.0, 4.0, green, border), (180.0, 180.0, 40.0, red, border)]),
            ("explicit grouping", PriceStep(1.0), 3.0, None, tape,
                vec![(100.0, 100.0, 4.0 + 36.0 / 11.0, green, border),
                     (103.0, 101.0, 4.0 + 72.0 / 11.0, red, border),
                     (106.0, 100.0, 4.0, with_opacity(config.neutral_color, config.opacity), border),
                     (109.0, 120.0, 40.0, green, border),
                     (112.0, 140.0, 4.0 + 288.0 / 11.0, red, border)]),
        ];
        for (name, grouping, spacing, min_size_filter, trades, expected) in cases {
            let config = VolumeBubblesConfig {
                grouping,
                min_size_filter,
                ..config.clone()
            };
            assert_draws(name, config, spacing, &trades, expected);
        }
    }

    #[test]
    fn bursts_grow_live_without_changing_with_the_visible_range() {
        let config: VolumeBubblesConfig =
            serde_json::from_str(r#"{"grouping":{"Burst":[0,150000000]}}"#).unwrap();
        let at = trade(0, 100.0, 0.0, None).ts;
        let tick =
            |ms, price, size, side| Tick::new(at + TimeDelta::milliseconds(ms), price, size, side);
        let ticks = [
            tick(0, 100.0, 10.0, Some(OrderSide::Buy)),
            tick(100, 102.0, 30.0, Some(OrderSide::Buy)),
            tick(150, 101.0, 5.0, Some(OrderSide::Sell)),
            tick(400, 103.0, 20.0, Some(OrderSide::Buy)),
        ];
        let mut bubbles = VolumeBubbles::new(config, BarClock::new(Timeframe::Min1), Some(1.0), []);
        for tick in &ticks {
            bubbles.fold(tick, true);
        }
        let values = |bubbles: &VolumeBubbles, first| {
            bubbles
                .between(first, at + TimeDelta::seconds(1))
                .map(|b| {
                    (
                        b.at.signed_duration_since(at).num_milliseconds(),
                        b.price,
                        b.volume,
                        b.buy,
                        b.sell,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            values(&bubbles, at),
            [
                (100, 101.5, 40.0, 40.0, 0.0),
                (150, 101.0, 5.0, 0.0, 5.0),
                (400, 103.0, 20.0, 20.0, 0.0)
            ]
        );
        assert_eq!(
            values(&bubbles, at + TimeDelta::milliseconds(50))[0],
            (100, 101.5, 40.0, 40.0, 0.0)
        );
        bubbles.fold(&ticks[0], false);
        let first = bubbles
            .between(at, at + TimeDelta::seconds(1))
            .next()
            .unwrap();
        assert_eq!((first.price, first.volume), (102.0, 30.0));
        let late = tick(450, 104.0, 20.0, Some(OrderSide::Buy));
        bubbles.fold(&late, true);
        let last = bubbles
            .between(at, at + TimeDelta::seconds(1))
            .last()
            .unwrap();
        assert_eq!((last.price, last.volume), (103.5, 40.0));
        // A late trade between two of a burst's trades, on its side, joins it at its last time.
        let joined = tick(420, 105.0, 20.0, Some(OrderSide::Buy));
        bubbles.fold(&joined, true);
        assert_eq!(values(&bubbles, at)[2], (450, 104.0, 60.0, 60.0, 0.0));
        // Evicting the oldest trade of a burst keeps the rest of it at their weighted price.
        for tick in &ticks[1..] {
            bubbles.fold(tick, false);
        }
        assert_eq!(values(&bubbles, at), [(450, 104.5, 40.0, 40.0, 0.0)]);
        // A late trade of the other side splits the burst it lands in.
        bubbles.fold(&tick(430, 99.0, 10.0, Some(OrderSide::Sell)), true);
        assert_eq!(
            values(&bubbles, at),
            [
                (420, 105.0, 20.0, 20.0, 0.0),
                (430, 99.0, 10.0, 0.0, 10.0),
                (450, 104.0, 20.0, 20.0, 0.0)
            ]
        );

        // Removing nearly all volume must retain the small trades' weighted price.
        let ticks = [
            tick(0, 100.0, 100.0, Some(OrderSide::Buy)),
            tick(50, 100.0, 1e-8, Some(OrderSide::Buy)),
            tick(100, 102.0, 1e-8, Some(OrderSide::Buy)),
        ];
        let mut bubbles = VolumeBubbles::new(
            bubbles.config.clone(),
            BarClock::new(Timeframe::Min1),
            Some(1.0),
            ticks.iter(),
        );
        bubbles.fold(&ticks[0], false);
        assert_eq!(values(&bubbles, at), [(100, 101.0, 2e-8, 2e-8, 0.0)]);
    }

    #[test]
    fn thousands_of_bursts_share_one_circle_mesh() {
        let start = trade(0, 100.0, 0.0, None).ts;
        let mut bubbles = VolumeBubbles::new(
            VolumeBubblesConfig {
                min_size_filter: Some(0.0),
                label_min_diameter: None,
                ..VolumeBubblesConfig::outlined()
            },
            BarClock::new(Timeframe::Min1),
            Some(1.0),
            [],
        );
        let begin = std::time::Instant::now();
        for i in 0..5000 {
            bubbles.fold(
                &Tick::new(
                    start + TimeDelta::milliseconds(i * 2),
                    100.0,
                    1.0,
                    Some(if i % 2 == 0 {
                        OrderSide::Buy
                    } else {
                        OrderSide::Sell
                    }),
                ),
                true,
            );
        }
        let folded = begin.elapsed();
        assert_eq!(
            bubbles
                .between(start, start + TimeDelta::minutes(1))
                .count(),
            5000
        );
        let bars = [Bar::new(start, 100.0, 101.0, 99.0, 100.0, 5000.0)];
        let ctx = egui::Context::default();
        let render = std::time::Instant::now();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            bubbles.render(ui.painter(), &bars, 1000.0, |_| 500.0, |_| 100.0);
        });
        output.textures_delta.clear();
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|shape| matches!(&shape.shape, Shape::Mesh(_)))
                .count(),
            1
        );
        eprintln!(
            "5000 burst appends: {folded:?}; one mesh frame: {:?}",
            render.elapsed()
        );
    }

    #[test]
    fn side_outlines_keep_the_aggressor_colour_at_stronger_opacity() {
        let config: VolumeBubblesConfig = serde_json::from_str(
            r#"{"min_size_filter":0,"shaded":false,"show_border":true,"border_by_side":true}"#,
        )
        .unwrap();
        assert_draws(
            "side outline",
            config.clone(),
            60.0,
            &[trade(30, 100.0, 400.0, Some(OrderSide::Buy))],
            vec![(
                100.0,
                100.0,
                config.max_diameter,
                with_opacity(config.buy_color, 128),
                Some(with_opacity(config.buy_color, 224)),
            )],
        );
    }

    #[test]
    fn large_bubbles_label_their_volume() {
        let config: VolumeBubblesConfig =
            serde_json::from_str(r#"{"min_size_filter":0,"shaded":false,"label_min_diameter":24}"#)
                .unwrap();
        let ticks = [trade(30, 100.0, 400.0, Some(OrderSide::Buy))];
        let bars = [Bar::new(
            trade(0, 0.0, 0.0, None).ts,
            100.0,
            101.0,
            99.0,
            100.0,
            400.0,
        )];
        let bubbles = VolumeBubbles::new(config, BarClock::new(Timeframe::Min1), Some(1.0), &ticks);
        let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            bubbles.render(ui.painter(), &bars, 60.0, |_| 100.0, |_| 100.0);
        });
        output.textures_delta.clear();
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["400"]);
    }

    /// Guards the default look: only trades of at least the mean plus two standard deviations of
    /// the visible sizes draw, at half opacity without a border, the diameter proportional to the
    /// square root of the size counted from zero and held at the minimum, an absolute size
    /// replaces the threshold, and explicit scaling keeps its stretch.
    /// Expected values by hand: the session has 202 trades, sum 1,100, squares 172,200, so a mean
    /// of 5.446, a deviation of 28.685 and a threshold of 62.82. Of 3,000 trades of sizes
    /// `10 / sqrt(u)`, 74 reach the threshold of 63.1 and only the largest 20 draw, the 21st being
    /// 120, so that the count does not grow with the trades in view.
    #[test]
    fn default_bubbles_mark_the_large_trades_by_area() {
        let (buy, sell) = (Some(OrderSide::Buy), Some(OrderSide::Sell));
        let config = VolumeBubblesConfig::default();
        let (green, red) = (
            with_opacity(config.buy_color, 128),
            with_opacity(config.sell_color, 128),
        );
        let mut session = Vec::from_iter((0..200).map(|i| trade(i, 90.0, (i % 5 + 1) as f64, buy)));
        session.extend([trade(30, 100.0, 100.0, buy), trade(150, 60.0, 400.0, sell)]);
        let sized = |sizes: [f64; 3]| {
            Vec::from_iter(
                [30, 90, 150]
                    .into_iter()
                    .zip(sizes)
                    .map(|(second, size)| trade(second, 100.0, size, buy)),
            )
        };
        let orders = || {
            let mut tape: Vec<_> = (100..=104)
                .map(|price| trade(10, price as f64, 10.0, buy).with_aggressor_order_id(1))
                .collect();
            tape.extend([
                trade(20, 100.0, 50.0, sell),
                trade(30, 100.0, 20.0, buy).with_aggressor_order_id(2),
                trade(30, 101.0, 30.0, sell).with_aggressor_order_id(3),
                trade(30, 102.0, 30.0, buy).with_aggressor_order_id(2),
                trade(30, 103.0, 10.0, sell).with_aggressor_order_id(3),
                trade(40, 100.0, 30.0, buy),
                trade(40, 100.0, 30.0, buy),
                trade(50, 104.0, 40.0, sell).with_aggressor_order_id(1),
            ]);
            tape
        };
        let ranked = || {
            let mut tape = orders()[..5].to_vec();
            tape.extend((20..40).map(|second| trade(second, 90.0, 1.0, buy)));
            tape
        };
        let spots = [100.0, 180.0, 260.0].map(|x| (x, 100.0));
        #[rustfmt::skip]
        let cases = [
("each fill alone: of an order's five 10-lot fills and a single 50-lot sell only the sell reaches 50",
    VolumeBubblesConfig { min_size_filter: Some(50.0), ..config.clone() }, orders(),
    vec![(86.666_67, 100.0, 40.0, red, None)]),
("an aggressive order is its fills at one time, drawn at their volume-weighted price",
    VolumeBubblesConfig { min_size_filter: Some(50.0), grouping: AggressiveOrder, ..config.clone() }, orders(),
    vec![(73.333_33, 98.0, 40.0, green, None), (86.666_67, 100.0, 40.0, red, None), (100.0, 99.0, 40.0, green, None)]),
("without a minimum the large-trade rule ranks the orders",
    VolumeBubblesConfig { grouping: AggressiveOrder, ..config.clone() }, ranked(),
    vec![(73.333_33, 98.0, 40.0, green, None)]),
            ("only the large prints draw, a quarter of the size at half the diameter",
                VolumeBubblesConfig::default(), session,
                vec![(100.0, 100.0, 20.0, green, None), (260.0, 140.0, 40.0, red, None)]),
            ("equal sizes all reach the threshold",
                VolumeBubblesConfig::default(), sized([0.1; 3]),
                spots.map(|(x, y)| (x, y, 40.0, green, None)).to_vec()),
            ("an absolute size replaces the threshold",
                VolumeBubblesConfig { min_size_filter: Some(5.0), ..config.clone() }, sized([4.0, 5.0, 100.0]),
                vec![(180.0, 100.0, 8.944_272, green, None), (260.0, 100.0, 40.0, green, None)]),
            ("no bubble is smaller than the minimum diameter",
                VolumeBubblesConfig { min_size_filter: Some(0.0), ..config.clone() }, sized([0.01, 1.0, 400.0]),
                vec![(100.0, 100.0, 4.0, green, None), (180.0, 100.0, 4.0, green, None), (260.0, 100.0, 40.0, green, None)]),
            ("explicit square root scaling keeps its stretch",
                VolumeBubblesConfig { min_size_filter: Some(0.0), scaling_mode: BubbleScalingMode::SquareRoot, ..config.clone() },
                sized([1.0, 4.0, 16.0]),
                vec![(100.0, 100.0, 4.0, green, None), (180.0, 100.0, 16.0, green, None), (260.0, 100.0, 40.0, green, None)]),
            ("of trades tied at the 20th size the latest draw",
                VolumeBubblesConfig::default(),
                Vec::from_iter((0..30).map(|second| trade(second, 100.0, 1.0, buy))),
                Vec::from_iter((10..30).map(|second| (100.0 + (second as f32 / 60.0 - 0.5) * 80.0, 100.0, 40.0, green, None)))),
            ("an absolute size draws every trade it admits, past the 20",
                VolumeBubblesConfig { min_size_filter: Some(1.0), ..VolumeBubblesConfig::default() },
                Vec::from_iter((0..30).map(|second| trade(second, 100.0, 1.0, buy))),
                Vec::from_iter((0..30).map(|second| (100.0 + (second as f32 / 60.0 - 0.5) * 80.0, 100.0, 40.0, green, None)))),
            ("a dense view draws only the 20 largest trades",
                VolumeBubblesConfig::default(),
                Vec::from_iter((0..3000).map(|j: i64| {
                    trade(j / 10, 100.0, (10.0 / ((j + 1) as f64 / 3001.0).sqrt()).round(), buy)
                })),
                Vec::from_iter(
                    [548.0, 387.0, 316.0, 274.0, 245.0, 224.0, 207.0, 194.0, 183.0, 173.0,
                        165.0, 158.0, 152.0, 146.0, 141.0, 137.0, 133.0, 129.0, 126.0, 122.0_f32]
                        .into_iter()
                        .enumerate()
                        .map(|(j, size)| {
                            let x = if j < 10 { 60.0 } else { 184.0 / 3.0 };
                            (x, 100.0, 40.0 * (size / 548.0).sqrt(), green, None)
                        }),
                )),
        ];
        for (name, config, trades, expected) in cases {
            assert_draws(name, config, 80.0, &trades, expected);
        }
    }

    /// Guards the ranking of the default rule against a manual price zoom and the edge bars: 25
    /// trades of size 50 the plot cannot show, above it or in the clipped part of the first bar,
    /// must not take the 20 places from the five of size 40 inside it. Expected values by hand:
    /// above the plot, 305 trades stay, 300 of size 1 and 5 of size 40, a mean of 1.64, a deviation
    /// of 4.95 and a threshold of 11.5; left of it, seconds 0 to 29 of the first bar leave, so 275
    /// stay and the threshold is 1.71 + 2 × 5.21 = 12.1. Seconds 100 to 104 are 40 to 44 seconds
    /// into the second bar, at x = 180 + (s / 60 - 1/2) × 80, and the largest of the drawn trades
    /// takes the maximum diameter.
    #[test]
    fn default_bubbles_rank_only_the_trades_inside_the_plot() {
        let buy = Some(OrderSide::Buy);
        let config = VolumeBubblesConfig::default();
        let green = with_opacity(config.buy_color, 128);
        let expected = [193.333_33, 194.666_67, 196.0, 197.333_33, 198.666_67]
            .map(|x| (x, 100.0, 40.0, green, None))
            .to_vec();
        let zoomed = egui::Rect::from_x_y_ranges(0.0..=1000.0, 80.0..=200.0);
        let edge_bar = egui::Rect::from_x_y_ranges(100.0..=1000.0, 0.0..=200.0);
        for (name, plot, large_price) in [
            ("larger trades above a zoomed plot", zoomed, 150.0),
            (
                "larger trades in the clipped part of the first bar",
                edge_bar,
                100.0,
            ),
        ] {
            let mut tape = Vec::from_iter((0..300).map(|second| trade(second, 90.0, 1.0, buy)));
            tape.extend((0..25).map(|second| trade(second, large_price, 50.0, buy)));
            tape.extend((100..105).map(|second| trade(second, 100.0, 40.0, buy)));
            for min_size_filter in [None, Some(39.0)] {
                assert_draws_in(
                    plot,
                    name,
                    VolumeBubblesConfig {
                        min_size_filter,
                        ..config.clone()
                    },
                    80.0,
                    &tape,
                    expected.clone(),
                );
            }
        }
    }

    /// Guards the exact position of ungrouped bubbles: a fill sits in its bar's slot at the
    /// share of the bar interval that had elapsed, and two fills of one instant and price draw
    /// two circles on one spot instead of one, while a price step still merges the levels of a
    /// bar that fall on one pixel row. Stamps inside a minute or daily slot leave every
    /// grouping at the same position, including trades before the first visible stamp.
    #[test]
    fn bubbles_follow_their_bar_slots_and_execution_times() {
        let ten = "2024-03-15T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        // A clock and the open of the first of two bars.
        let at_ten = |timeframe| {
            let clock = BarClock::new(timeframe);
            let open = clock.bar_open(ten);
            (clock, open)
        };
        let mesh = |grouping, fills: &[(i64, f64)], stamp, (clock, open): (BarClock, _)| {
            let slot = clock.timeframe().map_or(0, |t| t.duration_ms());
            let bars = [0, slot].map(|ms| {
                Bar::new(
                    open + TimeDelta::milliseconds(ms) + TimeDelta::seconds(stamp),
                    100.0,
                    101.0,
                    99.0,
                    100.0,
                    1.0,
                )
            });
            // Flat, so that a disc's first vertex is its centre.
            let config = VolumeBubblesConfig {
                grouping,
                shaded: false,
                ..VolumeBubblesConfig::default()
            };
            let trades = Vec::from_iter(
                fills
                    .iter()
                    .map(|&(s, p)| Tick::new(open + TimeDelta::seconds(s), p, 1.0, None)),
            );
            let bubbles = VolumeBubbles::new(config, clock, Some(1.0), &trades);
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                bubbles.render(
                    ui.painter(),
                    &bars,
                    50.0,
                    |i| 100.0 + 50.0 * i as f32,
                    |price| 200.0 - price as f32,
                );
            });
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Mesh(mesh) => Some(Arc::clone(mesh)),
                    _ => None,
                })
                .unwrap_or_default()
        };
        let centres = |grouping, fills: &[(i64, f64)], at| {
            let mesh = mesh(grouping, fills, 0, at);
            let sides = mesh.vertices.len() / fills.len();
            Vec::from_iter(
                mesh.vertices
                    .chunks(sides)
                    .map(|disc| (disc[0].pos.x, disc[0].pos.y)),
            )
        };
        // A quarter into the first bar, half way, and three quarters into the second.
        assert_eq!(
            centres(
                Ungrouped,
                &[(15, 100.0), (30, 99.0), (75, 99.0), (30, 99.0)],
                at_ten(Timeframe::Min1)
            ),
            [
                (87.5, 100.0),
                (100.0, 101.0),
                (100.0, 101.0),
                (137.5, 101.0)
            ]
        );
        // 99.0 and 99.25 both round to row 101: one disc, as large as a lone fill's.
        assert_eq!(
            mesh(
                PriceStep(0.25),
                &[(15, 99.0), (20, 99.25)],
                0,
                at_ten(Timeframe::Min1)
            )
            .vertices
            .len(),
            mesh(Ungrouped, &[(15, 99.0)], 0, at_ten(Timeframe::Min1))
                .vertices
                .len()
        );
        for (timeframe, stamp, second) in [
            (Timeframe::Min1, 30, 60),
            (Timeframe::Day1, 4 * 3600, 86400),
        ] {
            for grouping in [Automatic, PriceStep(1.0)] {
                let fills = [(40, 100.0), (second + 40, 101.0)];
                let opens = mesh(grouping, &fills, 0, at_ten(timeframe));
                let inside = mesh(grouping, &fills, stamp, at_ten(timeframe));
                assert!(!opens.vertices.is_empty());
                assert_eq!(
                    inside.vertices, opens.vertices,
                    "{grouping:?} {timeframe:?}"
                );
            }
        }
        // 150 + (10/60 - 1/2) * 50 = 133 1/3; the first slot also retains
        // executions before its stamp: 100 + (15/60 - 1/2) * 50 = 87.5.
        // Ten-second windows sit at seconds 15 and 75, the latter at x = 137.5.
        for (grouping, second_x) in [
            (Ungrouped, 133.33333),
            (Executions(1), 133.33333),
            (TimeWindow(TimeDelta::seconds(10)), 137.5),
        ] {
            let fills = [(15, 100.0), (70, 101.0)];
            let inside = mesh(grouping, &fills, 30, at_ten(Timeframe::Min1));
            let opens = mesh(grouping, &fills, 0, at_ten(Timeframe::Min1));
            assert_eq!(inside.vertices, opens.vertices, "{grouping:?}");
            let second = inside.vertices.len() / 2;
            assert!((inside.vertices[0].pos.x - 87.5).abs() < 0.01);
            assert!((inside.vertices[second].pos.x - second_x).abs() < 0.01);
        }
        // Chicago futures trade 17:00 to 16:00 local, CST being UTC-6: Monday's date runs from
        // Sunday 23:00 UTC, its bar opening at 06:00 UTC, and 05:00 UTC on Tuesday is Tuesday's.
        #[cfg(feature = "timezones")]
        {
            use crate::model::{Session, SessionWindow, TimezoneId};
            use chrono::{NaiveTime, Weekday::*};
            let chicago = TimezoneId::named("America/Chicago").unwrap();
            let hm = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
            let day = BarClock::new(Timeframe::Day1)
                .with_timezone(chicago.clone())
                .with_session(
                    chicago,
                    Session::new([SessionWindow::new(
                        [Mon, Tue, Wed, Thu, Fri],
                        hm(17),
                        hm(16),
                    )]),
                    false,
                );
            let monday = "2024-01-08T06:00:00Z".parse::<DateTime<Utc>>().unwrap();
            let fills = [(11 * 3600, 100.0), (23 * 3600, 101.0)];
            // 18 of 24 hours after Sunday 23:00: 100 + (0.75 - 0.5) * 50; 6 hours into
            // Tuesday's date: 150 + (0.25 - 0.5) * 50. Per-bar discs sit on their bars.
            for (grouping, expected) in [
                (Ungrouped, [(112.5, 100.0), (137.5, 99.0)]),
                (Automatic, [(100.0, 100.0), (150.0, 99.0)]),
            ] {
                let centres = centres(grouping, &fills, (day.clone(), monday));
                assert_eq!(centres.len(), 2, "{grouping:?}");
                for ((x, y), (ex, ey)) in centres.into_iter().zip(expected) {
                    assert!(
                        (x - ex).abs() < 0.01 && (y - ey).abs() < 0.01,
                        "{grouping:?} {x} {y}"
                    );
                }
            }
        }
    }
}
