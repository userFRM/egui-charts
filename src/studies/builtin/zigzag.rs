use super::clamp_param;
use crate::model::Bar;
use crate::scales::StudyFormat;
use crate::studies::palette;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues, LabelPlacement, StudyLabel};
use egui::Color32;

/// ZigZag mode - what price to use
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ZigZagMode {
    /// Use high/low for zigzag points
    #[default]
    HighLow,
    /// Use close price only
    Close,
    /// Use typical price (HLC/3)
    Typical,
}

impl ZigZagMode {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::HighLow => "High/Low",
            Self::Close => "Close",
            Self::Typical => "Typical",
        }
    }
}

/// How a Zig Zag label writes the change from the previous pivot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ZigZagChange {
    /// The price difference, signed.
    #[default]
    Price,
    /// The percentage of the previous pivot's price, signed.
    Percent,
}

impl ZigZagChange {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Price => "Price",
            Self::Percent => "Percent",
        }
    }
}

/// A pivot as the detection keeps it: its position in `prices` and price, and whether it is a
/// high.
type Swing = ((usize, f64), bool);

/// One swing pivot in source-bar order. The last confirmed pivot can still give way to a more
/// extreme one of its side, and the projected pivots after it can move, disappear or take its
/// place.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ZigZagPivot {
    /// Index in the bars passed to [`Indicator::calculate`], including skipped bars.
    pub bar_index: usize,
    /// Price of the swing extreme.
    pub price: f64,
    /// Whether this is a high; highs and lows alternate.
    pub is_high: bool,
}

/// Zig Zag: straight lines between swing pivots whose prices differ by at least
/// `deviation_percent`.
///
/// - A bar whose prices in the chosen mode are not finite has no value and is left out, as if it
///   were not in the series. A bar whose prices are not positive is never a pivot and is not
///   counted in the pivot legs, and a leg is drawn across it. A series with no positive prices
///   has no values, because the percentage filter needs positive prices.
/// - `depth` is the number of pivot legs: a bar is a pivot high when its high is above the highs
///   of `depth / 2` bars before it (rounded down) and at or above those of as many bars after
///   it, so the last of those bars confirms it. Pivot lows mirror this. A depth of 1 retains
///   two bars on each side. A bar holds one pivot at most, its high when it is both.
/// - The first pivot found starts the line. A later pivot of the same side takes the last
///   pivot's place when it is more extreme, and a pivot of the other side is added when its price
///   differs from the last pivot's by at least `deviation_percent` of it. Pivots can be fewer
///   than `depth` bars apart.
/// - With projected pivots, on by default, the latest bars, too recent to confirm a pivot, can
///   hold projected ones: each bar that already beats the bars before it and is not passed by
///   those after it is taken as the rule above takes a pivot. A projected pivot beyond the last
///   confirmed one of its side takes its place, as the price passed it without first reversing
///   by the deviation, and the line runs from the pivot before it. Projected pivots move or
///   disappear as bars arrive and change none of the confirmed pivots.
/// - With the extension to the last bar, on by default, a last segment runs from the last pivot,
///   projected or not, to the close of the latest bar whose prices in the chosen mode are finite,
///   straight across the bars between as a leg is. It is no pivot and has no label, and there is
///   none when that bar is the last pivot's or its close is not finite. Without it the bars after
///   the last pivot have no value. Bars before the first pivot have no value.
/// - Labels show each pivot's price and its change from the previous pivot in parentheses, as a
///   price difference or a percentage, with the volume of the leg that ends at it on a second
///   line, written with the precision chosen in the study's settings or else the instrument's
///   volume decimals. The line after the last confirmed pivot drawn, to the projected pivots and
///   the latest close, moves with the latest bars and is drawn dashed; the legs between
///   confirmed pivots keep the line's pattern.
#[derive(Clone, Debug)]
pub struct ZigZag {
    /// Min percentage change to register a swing
    deviation_percent: f64,
    /// The pivot legs, or for the automatic drawings the bars from an extreme to the bar that
    /// confirms a reversal from it.
    depth: usize,
    /// Price mode
    mode: ZigZagMode,
    values: IndicatorValues,
    pivots: Vec<ZigZagPivot>,
    source_len: usize,
    finite: Vec<usize>,
    prices: Vec<(usize, f64, f64)>,
    completed: Vec<((usize, f64), bool)>,
    /// The reversal detector of the automatic drawings.
    #[cfg(feature = "drawings")]
    detector: Detector,
    before_last: Checkpoint,
    color: Color32,
    visible: bool,
    price_labels: bool,
    change_labels: bool,
    change_mode: ZigZagChange,
    volume_labels: bool,
    /// Whether a last segment runs from the last pivot to the latest close.
    extend_to_last_bar: bool,
    /// Whether the latest bars may add a projected pivot after the last confirmed one.
    projected_pivots: bool,
    /// How many of the last of `pivots` are projected pivots.
    projected: usize,
    /// The instrument's price decimals and those of the study's presentation settings.
    precision: Option<usize>,
    label_precision: Option<usize>,
    /// The instrument's volume decimals, for leg volumes without a chosen precision.
    volume_decimals: Option<usize>,
    labels: Vec<StudyLabel>,
}

#[cfg(feature = "drawings")]
#[derive(Clone, Copy, Debug, Default)]
struct Detector {
    extremes: Option<((usize, f64), (usize, f64))>,
    trend: Option<(bool, (usize, f64))>,
}

#[derive(Clone, Debug, Default)]
struct Checkpoint {
    #[cfg(feature = "drawings")]
    detector: Detector,
    finite: usize,
    prices: usize,
    completed: usize,
    /// The last entry of `completed`, which a more extreme pivot of its side can replace.
    last_completed: Option<((usize, f64), bool)>,
}

impl ZigZag {
    /// The smallest deviation in percent that [`new`](Self::new) and the input accept.
    pub(crate) const MIN_DEVIATION: f64 = 0.000_01;
    /// The largest deviation in percent.
    pub(crate) const MAX_DEVIATION: f64 = 100.0;

    /// `deviation_percent` is clamped into 0.00001 to 100, NaN to 0.00001. `depth` is the number
    /// of pivot legs; each side uses `depth / 2` bars (rounded down), while values below 2 keep
    /// the legacy two-bar window. Pivots are labelled with their price, change and leg volume,
    /// projected pivots are on and the line extends to the last bar.
    pub fn new(deviation_percent: f64, depth: usize) -> Self {
        Self {
            deviation_percent: clamp_param(
                deviation_percent,
                Self::MIN_DEVIATION,
                Self::MAX_DEVIATION,
            ),
            depth: depth.max(1),
            mode: ZigZagMode::HighLow,
            values: IndicatorValues::new(),
            pivots: Vec::new(),
            source_len: 0,
            finite: Vec::new(),
            prices: Vec::new(),
            completed: Vec::new(),
            #[cfg(feature = "drawings")]
            detector: Detector::default(),
            before_last: Checkpoint::default(),
            color: palette::BLUE,
            visible: true,
            price_labels: true,
            change_labels: true,
            change_mode: ZigZagChange::Price,
            volume_labels: true,
            extend_to_last_bar: true,
            projected_pivots: true,
            projected: 0,
            precision: None,
            label_precision: None,
            volume_decimals: None,
            labels: Vec::new(),
        }
    }

    /// The pivots the study draws, in source-bar order: the confirmed ones, then the projected
    /// ones when projected pivots are on and the latest bars hold any. A projected pivot takes
    /// the last confirmed one's place when the price has passed it. Every pivot before the last
    /// confirmed one is final.
    pub fn pivots(&self) -> &[ZigZagPivot] {
        &self.pivots
    }

    /// The depth as given: the pivot legs of the study, or for the automatic drawings the bars
    /// from an extreme to the bar that confirms a reversal from it.
    #[cfg(feature = "drawings")]
    pub(super) fn depth(&self) -> usize {
        self.depth
    }

    /// Sets the depth the automatic drawings confirm reversals with, at least 1.
    #[cfg(feature = "drawings")]
    pub(super) fn set_depth(&mut self, depth: usize) {
        self.depth = depth.max(1);
    }

    /// Select high/low, close or typical prices for the pivots.
    pub fn with_mode(mut self, mode: ZigZagMode) -> Self {
        self.mode = mode;
        self
    }

    /// Set the plot color.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    /// Labels each pivot, above highs and below lows, with its price, its change from the
    /// previous pivot (`None` leaves it out) and the volume of the leg that ends at it, from the
    /// bar after the previous pivot through the pivot's bar. The price and change share the
    /// first line, the volume takes the second. A new study shows all three, the change as a
    /// price difference.
    pub fn with_labels(mut self, price: bool, change: Option<ZigZagChange>, volume: bool) -> Self {
        self.price_labels = price;
        self.change_labels = change.is_some();
        self.change_mode = change.unwrap_or(self.change_mode);
        self.volume_labels = volume;
        self
    }

    /// Whether a last segment runs from the last pivot to the close of the latest bar whose prices
    /// in the chosen mode are finite. It is on by default and changes neither
    /// [`pivots`](Self::pivots) nor the labels.
    pub fn with_extend_to_last_bar(mut self, extend: bool) -> Self {
        self.extend_to_last_bar = extend;
        self
    }

    /// Whether the latest bars, too recent to confirm a pivot, can add projected ones after the
    /// last confirmed pivot, or in its place when the price has passed it. It is on by default
    /// and changes none of the confirmed pivots.
    pub fn with_projected_pivots(mut self, project: bool) -> Self {
        self.projected_pivots = project;
        self
    }

    /// Rewrites the labels of the pivots from `fixed` on: the earlier ones and their legs are
    /// final, and the last one moves.
    fn refresh_labels(&mut self, data: &[Bar], fixed: usize) {
        if !(self.price_labels || self.change_labels || self.volume_labels) {
            self.labels.clear();
            return;
        }
        let kept = fixed.checked_sub(1).map_or(0, |last| {
            let bar = self.pivots[last].bar_index;
            self.labels.partition_point(|label| label.bar <= bar)
        });
        self.labels.truncate(kept);
        let precision = self.label_precision.or(self.precision);
        let volume_precision = self.label_precision.or(self.volume_decimals);
        for (k, pivot) in self.pivots.iter().enumerate().skip(fixed) {
            let mut head = Vec::new();
            let mut lines = Vec::new();
            if self.price_labels {
                head.push(StudyFormat::Price.format(pivot.price, precision));
            }
            if let Some(previous) = k.checked_sub(1).map(|k| self.pivots[k]) {
                let change = pivot.price - previous.price;
                let sign = if change > 0.0 { "+" } else { "" };
                if self.change_labels {
                    head.push(match self.change_mode {
                        ZigZagChange::Price => {
                            format!("({sign}{})", StudyFormat::Price.format(change, precision))
                        }
                        ZigZagChange::Percent => {
                            let percent = change / previous.price * 100.0;
                            format!("({sign}{})", StudyFormat::Percent.format(percent, Some(2)))
                        }
                    });
                }
                if self.volume_labels {
                    let first = self.finite.binary_search(&previous.bar_index).unwrap() + 1;
                    let last = self.finite.binary_search(&pivot.bar_index).unwrap();
                    let volume: f64 = self.finite[first..=last]
                        .iter()
                        .map(|&bar| data[bar].volume)
                        .filter(|volume| volume.is_finite())
                        .sum();
                    lines.push(match (self.label_precision, self.volume_decimals) {
                        // Volume decimals stand below a thousand; K, M and B values keep two.
                        (None, Some(decimals)) if volume.is_finite() => {
                            crate::scales::VolumeFormatter {
                                precision: decimals.min(12),
                            }
                            .format_with_min_unit_decimals(volume, 2)
                        }
                        _ => StudyFormat::Volume.format(volume, volume_precision),
                    });
                }
            }
            if !head.is_empty() {
                lines.insert(0, head.join(" "));
            }
            if !lines.is_empty() {
                self.labels.push(StudyLabel {
                    bar: pivot.bar_index,
                    price: pivot.price,
                    text: lines.join("\n"),
                    placement: if pivot.is_high {
                        LabelPlacement::Above
                    } else {
                        LabelPlacement::Below
                    },
                    plot: 0,
                });
            }
        }
    }

    /// Get price value based on mode
    fn get_price(&self, bar: &Bar, is_high: bool) -> f64 {
        match self.mode {
            ZigZagMode::HighLow => {
                if is_high {
                    bar.high
                } else {
                    bar.low
                }
            }
            ZigZagMode::Close => bar.close,
            ZigZagMode::Typical => (bar.high + bar.low + bar.close) / 3.0,
        }
    }

    fn tail_from(&self, data: &[Bar], from: usize) -> usize {
        if self.source_len > 0 && from >= self.source_len - 1 && data.len() >= self.source_len {
            from.min(self.source_len)
        } else {
            0
        }
    }

    /// Resume swing detection without interpolating lines that automatic drawings do not use.
    /// `threshold` gives, for a source bar index, the percentage a reversal confirmed on that
    /// bar must reach, in place of the fixed deviation; a threshold that is not a positive
    /// number confirms no reversal.
    #[cfg(feature = "drawings")]
    pub(super) fn update_swings(
        &mut self,
        data: &[Bar],
        from: usize,
        threshold: Option<&dyn Fn(usize) -> f64>,
    ) -> usize {
        let deviation = self.deviation_percent;
        let fixed_threshold = move |_: usize| deviation;
        let threshold = threshold.unwrap_or(&fixed_threshold);
        let fixed = self.resume(data, from, 0, |zigzag, p| zigzag.process(p, threshold));
        if let Some((up, (point, price))) = self.detector.trend {
            self.pivots.push(ZigZagPivot {
                bar_index: self.finite[self.prices[point].0],
                price,
                is_high: up,
            });
        }
        fixed
    }

    /// Resume the study's pivot detection, then add the projected pivots, in place of the last
    /// confirmed one when the price has passed it.
    fn update_pivots(&mut self, data: &[Bar], from: usize) -> usize {
        // The last confirmed pivot can still give way to a more extreme one of its side.
        let fixed = self.resume(data, from, 1, Self::confirm);
        let (passed, projection) = if self.projected_pivots {
            self.projection()
        } else {
            (false, Vec::new())
        };
        if passed {
            self.pivots.pop();
        }
        self.projected = projection.len();
        self.pivots.extend(projection);
        fixed
    }

    /// Detects pivots from the bar at `from` on, rolling back to the checkpoint before the last
    /// bar when that bar changed. `step` takes each bar whose prices are finite and positive by
    /// its index in `prices`. Of the confirmed pivots, all but the last `open` are final, and the
    /// rest are listed again. Returns how many pivots are final.
    fn resume(
        &mut self,
        data: &[Bar],
        from: usize,
        open: usize,
        mut step: impl FnMut(&mut Self, usize),
    ) -> usize {
        let start = self.tail_from(data, from);
        if start == 0 {
            self.finite.clear();
            self.prices.clear();
            self.completed.clear();
            #[cfg(feature = "drawings")]
            {
                self.detector = Detector::default();
            }
            self.before_last = Checkpoint::default();
        } else if start < self.source_len {
            self.finite.truncate(self.before_last.finite);
            self.prices.truncate(self.before_last.prices);
            self.completed.truncate(self.before_last.completed);
            if let (Some(last), Some(saved)) =
                (self.completed.last_mut(), self.before_last.last_completed)
            {
                *last = saved;
            }
            #[cfg(feature = "drawings")]
            {
                self.detector = self.before_last.detector;
            }
        }
        let fixed = self.completed.len().saturating_sub(open);
        self.pivots.truncate(fixed);
        for (source, bar) in data.iter().enumerate().skip(start) {
            if source + 1 == data.len() {
                self.before_last = Checkpoint {
                    #[cfg(feature = "drawings")]
                    detector: self.detector,
                    finite: self.finite.len(),
                    prices: self.prices.len(),
                    completed: self.completed.len(),
                    last_completed: self.completed.last().copied(),
                };
            }
            let (high, low) = (self.get_price(bar, true), self.get_price(bar, false));
            if !high.is_finite() || !low.is_finite() {
                continue;
            }
            let sequence = self.finite.len();
            self.finite.push(source);
            if high <= 0.0 || low <= 0.0 {
                continue;
            }
            self.prices.push((sequence, high, low));
            let point = self.prices.len() - 1;
            step(self, point);
        }
        self.pivots.extend(
            self.completed[fixed..]
                .iter()
                .map(|&((point, price), is_high)| ZigZagPivot {
                    bar_index: self.finite[self.prices[point].0],
                    price,
                    is_high,
                }),
        );
        self.source_len = data.len();
        fixed
    }

    /// Half the pivot legs, rounded down; legacy depth 1 retains two bars on each side.
    fn half(&self) -> usize {
        if self.depth < 2 { 2 } else { self.depth / 2 }
    }

    /// The price of the bar at `c` in `prices` when it is a pivot of its side among the bars
    /// through `last`: beyond each of the `half` bars before it and passed by none after it.
    fn pivot_price(&self, c: usize, half: usize, last: usize, is_high: bool) -> Option<f64> {
        let price = |q: usize| {
            if is_high {
                self.prices[q].1
            } else {
                self.prices[q].2
            }
        };
        let pivot = price(c);
        ((c - half..c).all(|q| beyond(pivot, price(q), is_high))
            && (c + 1..=last).all(|q| !beyond(price(q), pivot, is_high)))
        .then_some(pivot)
    }

    /// Whether a pivot at `price` differs by the deviation from the last pivot, of the other side,
    /// at `last`: a high must rise that far from the low before it and a low fall that far.
    fn reaches(&self, price: f64, last: f64, is_high: bool) -> bool {
        let change = (price - last) / last * 100.0;
        if is_high {
            change >= self.deviation_percent
        } else {
            change <= -self.deviation_percent
        }
    }

    /// Registers the pivot that the bar at `k` in `prices` confirms, half the pivot legs back.
    fn confirm(&mut self, k: usize) {
        let half = self.half();
        if k < 2 * half {
            return;
        }
        let last = self.completed.last().copied();
        if let Some((pivot, same_side)) = self.register(last, k - half, half, k) {
            if same_side {
                self.completed.pop();
            }
            self.completed.push(pivot);
        }
    }

    /// The pivot that the bar at `c` in `prices` adds after `last` among the bars through `end`,
    /// and whether it takes the place of `last`, a pivot of its side that it passes.
    fn register(
        &self,
        last: Option<Swing>,
        c: usize,
        half: usize,
        end: usize,
    ) -> Option<(Swing, bool)> {
        // A bar that is both a pivot high and a pivot low holds its high.
        [true, false].into_iter().find_map(|is_high| {
            let price = self.pivot_price(c, half, end, is_high)?;
            let same_side = last.is_some_and(|(_, side)| side == is_high);
            let registers = match last {
                None => true,
                Some(((_, previous), _)) if same_side => beyond(price, previous, is_high),
                Some(((_, previous), _)) => self.reaches(price, previous, is_high),
            };
            registers.then_some((((c, price), is_high), same_side))
        })
    }

    /// The pivots that the latest bars, too recent to confirm one, project: each bar with `half`
    /// bars before it but fewer after registers as `confirm` would register it among the bars it
    /// has, after the last confirmed pivot and the pivots projected before it. Returns whether
    /// the first takes the last confirmed pivot's place, which the price passed without first
    /// reversing by the deviation, and the projected pivots. Of two bars of one side, fewer than
    /// `half` apart, the later would beat the earlier, so each side projects one pivot at most.
    fn projection(&self) -> (bool, Vec<ZigZagPivot>) {
        let (mut passed, mut projected) = (false, Vec::new());
        let Some(&(mut last)) = self.completed.last() else {
            return (passed, projected);
        };
        let (half, end) = (self.half(), self.prices.len() - 1);
        // The bars with `half` bars before them but fewer after; the last pivot comes earlier.
        for j in (end + 1).saturating_sub(half).max(half)..=end {
            let Some((pivot, same_side)) = self.register(Some(last), j, half, end) else {
                continue;
            };
            if same_side && projected.pop().is_none() {
                passed = true;
            }
            let ((point, price), is_high) = pivot;
            projected.push(ZigZagPivot {
                bar_index: self.finite[self.prices[point].0],
                price,
                is_high,
            });
            last = pivot;
        }
        (passed, projected)
    }

    #[cfg(feature = "drawings")]
    fn process(&mut self, mut p: usize, threshold: &dyn Fn(usize) -> f64) {
        let bars = &self.prices;
        let Some((mut top, mut bottom)) = self.detector.extremes else {
            self.detector.extremes = Some(((p, bars[p].1), (p, bars[p].2)));
            return;
        };
        let depth = self.depth;
        let finite = &self.finite;
        let reaches = |p: usize, change: f64| {
            let threshold = threshold(finite[bars[p].0]);
            threshold > 0.0 && change >= threshold
        };
        let rises = |from: (usize, f64), p: usize| {
            bars[p].0 - bars[from.0].0 >= depth && reaches(p, (bars[p].1 - from.1) / from.1 * 100.0)
        };
        let falls = |from: (usize, f64), p: usize| {
            bars[p].0 - bars[from.0].0 >= depth && reaches(p, (from.1 - bars[p].2) / from.1 * 100.0)
        };
        while p < bars.len() {
            let (_, high, low) = bars[p];
            // The pivot a reversal confirms at this bar, and whether the new leg goes up.
            let mut reversal = None;
            match &mut self.detector.trend {
                None => {
                    if high > top.1 {
                        top = (p, high);
                    }
                    if low < bottom.1 {
                        bottom = (p, low);
                    }
                    // A bar confirming both reversals confirms the earlier extreme.
                    let (rise, fall) = (rises(bottom, p), falls(top, p));
                    if rise && !(fall && top.0 < bottom.0) {
                        reversal = Some((bottom, true));
                    } else if fall {
                        reversal = Some((top, false));
                    }
                }
                Some((up, extreme)) => {
                    let (extends, reverses) = if *up {
                        (high > extreme.1, falls(*extreme, p))
                    } else {
                        (low < extreme.1, rises(*extreme, p))
                    };
                    if extends {
                        *extreme = (p, if *up { high } else { low });
                    } else if reverses {
                        reversal = Some((*extreme, !*up));
                    }
                }
            }
            if let Some((pivot, up)) = reversal {
                self.completed.push((pivot, !up));
                // The new leg starts at the swing's extreme since the pivot, not at the confirming
                // bar; the bars after it are judged again against the leg.
                let extreme = (pivot.0 + 1..=p)
                    .map(|q| (q, if up { bars[q].1 } else { bars[q].2 }))
                    .reduce(|best, c| {
                        if (c.1 > best.1) == up && c.1 != best.1 {
                            c
                        } else {
                            best
                        }
                    })
                    .expect("the pivot comes before this bar");
                self.detector.trend = Some((up, extreme));
                p = extreme.0;
            }
            p += 1;
        }
        self.detector.extremes = Some((top, bottom));
    }
}

/// Whether `price` is beyond `other` on the side `is_high`: above it for a high, below for a low.
fn beyond(price: f64, other: f64, is_high: bool) -> bool {
    if is_high {
        price > other
    } else {
        price < other
    }
}

/// Construct with the conventional default parameters.
impl Default for ZigZag {
    fn default() -> Self {
        Self::new(5.0, 10)
    }
}

impl Indicator for ZigZag {
    fn line_style(&self, _line: usize) -> crate::studies::IndicatorLineStyle {
        crate::studies::IndicatorLineStyle {
            width: 2.0,
            ..Default::default()
        }
    }

    crate::studies::inputs::study_inputs!(self;
        deviation_percent: number("Deviation percent", Self::MIN_DEVIATION, Self::MAX_DEVIATION),
        depth: length("Pivot legs", 2, usize::MAX),
        mode: choice("Mode", [ZigZagMode::HighLow, ZigZagMode::Close, ZigZagMode::Typical]),
        projected_pivots: toggle("Calculate projected pivots"),
        extend_to_last_bar: toggle("Extend to last bar"),
        price_labels: toggle("Show price"),
        change_labels: toggle("Show change"),
        change_mode: choice("Change as", [ZigZagChange::Price, ZigZagChange::Percent]),
        volume_labels: toggle("Show leg volume")
    ; {});

    fn name(&self) -> &str {
        "ZigZag"
    }

    fn desc(&self) -> &str {
        "ZigZag - Filters out minor price movements to show significant swings"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let start = self.tail_from(data, from);
        if start == 0 {
            self.values = IndicatorValues::missing(data.len());
        } else {
            let confirmed = if start < self.source_len {
                self.before_last.completed
            } else {
                self.completed.len()
            };
            // The legs after the pivot before the last confirmed one can move, up to the latest
            // bar, which a projection or an extension may have reached.
            if let Some(first) = self.pivots.get(confirmed.saturating_sub(2)) {
                let first = self.finite.partition_point(|&bar| bar < first.bar_index);
                for &bar in &self.finite[first..] {
                    self.values.set(bar, IndicatorValue::None);
                }
            }
            self.values.resize(data.len(), IndicatorValue::None);
        }
        let fixed = self.update_pivots(data, from);
        for leg in self.pivots[fixed.saturating_sub(1)..].windows(2) {
            let first = self.finite.binary_search(&leg[0].bar_index).unwrap();
            let end = self.finite.binary_search(&leg[1].bar_index).unwrap();
            for position in first..=end {
                let t = (position - first) as f64 / (end - first) as f64;
                self.values.set(
                    self.finite[position],
                    IndicatorValue::Single(leg[0].price + (leg[1].price - leg[0].price) * t),
                );
            }
        }
        if self.extend_to_last_bar
            && let (Some(&pivot), Some(&last)) = (self.pivots.last(), self.finite.last())
            && last > pivot.bar_index
            && data[last].close.is_finite()
        {
            let first = self.finite.binary_search(&pivot.bar_index).unwrap();
            let end = self.finite.len() - 1;
            let close = data[last].close;
            // From the pivot itself, which has no leg into it when it is the only one.
            for position in first..=end {
                let t = (position - first) as f64 / (end - first) as f64;
                self.values.set(
                    self.finite[position],
                    IndicatorValue::Single(pivot.price + (close - pivot.price) * t),
                );
            }
        }
        self.refresh_labels(data, fixed);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn set_instrument(&mut self, instrument: Option<&crate::model::Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        let volume_decimals = instrument
            .and_then(|instrument| instrument.volume_decimals)
            .map(usize::from);
        let changed = (precision, volume_decimals) != (self.precision, self.volume_decimals);
        self.precision = precision;
        self.volume_decimals = volume_decimals;
        changed
    }

    fn labels(&self) -> &[StudyLabel] {
        &self.labels
    }

    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision;
    }

    /// The last confirmed pivot drawn: the legs between confirmed pivots keep the line's pattern,
    /// while the legs to projected pivots and the extension after it move with the latest bars.
    fn provisional_after(&self, line: usize) -> Option<usize> {
        let confirmed = self.pivots.len() - self.projected;
        let pivot = self.pivots.get(confirmed.saturating_sub(1));
        pivot.filter(|_| line == 0).map(|pivot| pivot.bar_index)
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.color = colors[0];
        }
    }

    fn is_overlay(&self) -> bool {
        true // Drawn on price chart
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    // Its labels sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        vec![format!(
            "ZigZag({}%, {})",
            self.deviation_percent, self.depth
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Instrument;
    use crate::studies::test_support::make_range_bar as make_bar;

    /// The (high, low) bars of the pivot-legs fixture: at 5% and 4 pivot legs, a high of 110 on
    /// bar 3 (confirmed by bar 5), a low of 99 on bar 5 (confirmed by bar 7) and a projected high
    /// of 109 on bar 8, which has one bar after it, beats bars 6 and 7, is not passed by bar 9
    /// and is 10.10% above 99.
    const LEGS: [(f64, f64); 10] = [
        (101.0, 100.0),
        (103.0, 102.0),
        (106.0, 105.0),
        (110.0, 109.0),
        (104.0, 103.0),
        (103.0, 99.0),
        (106.0, 104.0),
        (108.0, 107.0),
        (109.0, 106.0),
        (107.0, 105.0),
    ];

    /// On the `LEGS` bars the leg to bar 5 holds volumes 1200.25 and 800.5, 2000.75 in all, the
    /// leg to the projected pivot at bar 8 holds 750.375, (99 - 110) / 110 = -10% and
    /// (109 - 99) / 99 = 10.10%. Without a chosen precision or volume decimals the volumes read
    /// 2.00K and 750; three volume decimals give 2.001K and 750.375, and a chosen precision of 1
    /// gives 2.0K and 750.4, with prices such as 110.0, whatever the volume decimals.
    #[test]
    fn pivots_are_labelled_and_the_last_leg_is_provisional() {
        let volumes = [
            100.0, 100.0, 100.0, 100.0, 1200.25, 800.5, 300.125, 200.125, 250.125, 40.0,
        ];
        let mut data: Vec<Bar> = LEGS
            .iter()
            .zip(volumes)
            .map(|(&(high, low), volume)| Bar {
                volume,
                ..make_bar(high, low, low)
            })
            .collect();
        let study = || ZigZag::new(5.0, 4);
        let price_change = &[
            (3, "110.00"),
            (5, "99.00 (-11.00)\n2.00K"),
            (8, "109.00 (+10.00)\n750"),
        ][..];
        // `None` keeps the labels a new study opens with.
        for (shown, want) in [
            (None, price_change),
            (Some((true, Some(ZigZagChange::Price), true)), price_change),
            (
                Some((true, Some(ZigZagChange::Percent), true)),
                &[
                    (3, "110.00"),
                    (5, "99.00 (-10.00%)\n2.00K"),
                    (8, "109.00 (+10.10%)\n750"),
                ][..],
            ),
            (
                Some((true, None, true)),
                &[(3, "110.00"), (5, "99.00\n2.00K"), (8, "109.00\n750")][..],
            ),
            (
                Some((false, Some(ZigZagChange::Percent), false)),
                &[(5, "(-10.00%)"), (8, "(+10.10%)")][..],
            ),
            (Some((false, None, true)), &[(5, "2.00K"), (8, "750")][..]),
            (Some((false, None, false)), &[][..]),
        ] {
            let mut zigzag = match shown {
                Some((price, change, volume)) => study().with_labels(price, change, volume),
                None => study(),
            };
            zigzag.calculate(&data);
            let got: Vec<_> = zigzag
                .labels()
                .iter()
                .map(|label| (label.bar, label.text.as_str()))
                .collect();
            assert_eq!(got, want);
            for label in zigzag.labels() {
                let placement = if label.bar == 5 {
                    LabelPlacement::Below
                } else {
                    LabelPlacement::Above
                };
                assert_eq!(label.placement, placement);
            }
        }

        // A chosen precision sets the prices and the volume; without one the volume takes the
        // instrument's volume decimals, and the prices keep two decimals, as COIN sets none.
        let coin = Instrument::new("COIN").with_volume_decimals(3);
        for (name, instrument, chosen, want) in [
            (
                "volume decimals",
                Some(&coin),
                None,
                [
                    "110.00",
                    "99.00 (-11.00)\n2.001K",
                    "109.00 (+10.00)\n750.375",
                ],
            ),
            (
                "chosen precision",
                Some(&coin),
                Some(1),
                ["110.0", "99.0 (-11.0)\n2.0K", "109.0 (+10.0)\n750.4"],
            ),
            (
                "chosen precision without volume decimals",
                None,
                Some(1),
                ["110.0", "99.0 (-11.0)\n2.0K", "109.0 (+10.0)\n750.4"],
            ),
        ] {
            let mut zigzag = study();
            zigzag.set_instrument(instrument);
            zigzag.set_label_precision(chosen);
            zigzag.calculate(&data);
            let got: Vec<_> = zigzag
                .labels()
                .iter()
                .map(|label| label.text.as_str())
                .collect();
            assert_eq!(got, want, "{name}");
        }
        // Volume decimals alone change the labels, so the chart must calculate again; the same
        // metadata again must not.
        let mut zigzag = study();
        assert_eq!(
            [
                zigzag.set_instrument(Some(&coin)),
                zigzag.set_instrument(Some(&coin))
            ],
            [true, false]
        );

        // From the last confirmed pivot on, the line can still move: bars 5 and 7 confirm the
        // high at bar 3 and the low at bar 5, the latest bars project a high, and bar 10 confirms
        // the high at bar 8.
        let mut zigzag = study();
        zigzag.calculate(&data[..5]);
        assert_eq!(zigzag.provisional_after(0), None);
        zigzag.update(&data[..8], 5);
        assert_eq!(zigzag.provisional_after(0), Some(5));
        zigzag.update(&data, 8);
        assert_eq!(zigzag.provisional_after(0), Some(5));
        data.push(make_bar(106.0, 104.0, 104.0));
        zigzag.update(&data, 10);
        assert_eq!(zigzag.provisional_after(0), Some(8));
        assert_eq!(zigzag.provisional_after(1), None);
    }

    /// The extension follows every tick without changing pivots or labels. At 5% and 4 pivot
    /// legs without projected pivots, the `LEGS` bars, closing at their lows, keep a high of 110
    /// at bar 3 and a low of 99 at bar 5 throughout: bar 10's high of 110 keeps bar 8 from being
    /// confirmed.
    #[test]
    fn the_extension_reaches_the_latest_close_on_every_tick() {
        let nan = f64::NAN;
        let bar = |(high, low, close)| make_bar(high, low, close);
        let mut data: Vec<Bar> = LEGS
            .iter()
            .map(|&(high, low)| bar((high, low, low)))
            .collect();
        let mut on = ZigZag::new(5.0, 4).with_projected_pivots(false);
        let mut off = on.clone().with_extend_to_last_bar(false);
        on.calculate(&data);
        off.calculate(&data);
        // (the bar written at `from`, values with the extension from bar 3 on)
        type Step<'a> = (Option<(usize, (f64, f64, f64))>, &'a [Option<f64>]);
        let steps: &[Step] = &[
            (
                None,
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    Some(100.5),
                    Some(102.0),
                    Some(103.5),
                    Some(105.0),
                ],
            ),
            (
                Some((9, (107.0, 105.0, 106.0))),
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    Some(100.75),
                    Some(102.5),
                    Some(104.25),
                    Some(106.0),
                ],
            ),
            (
                Some((10, (nan, nan, nan))),
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    Some(100.75),
                    Some(102.5),
                    Some(104.25),
                    Some(106.0),
                    None,
                ],
            ),
            // A finite high/low with no close withdraws the extension on this tick.
            (
                Some((10, (110.0, 105.0, nan))),
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
            ),
            (
                Some((10, (110.0, 105.0, 108.0))),
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    Some(100.8),
                    Some(102.6),
                    Some(104.4),
                    Some(106.2),
                    Some(108.0),
                ],
            ),
            // A non-positive high/low cannot be a pivot, but its finite close ends the extension.
            (
                Some((11, (0.0, 0.0, 104.0))),
                &[
                    Some(110.0),
                    Some(104.5),
                    Some(99.0),
                    Some(99.0 + 5.0 / 6.0),
                    Some(99.0 + 10.0 / 6.0),
                    Some(101.5),
                    Some(99.0 + 20.0 / 6.0),
                    Some(99.0 + 25.0 / 6.0),
                    Some(104.0),
                ],
            ),
        ];
        for (step, &(write, want)) in steps.iter().enumerate() {
            if let Some((from, prices)) = write {
                if from == data.len() {
                    data.push(bar(prices));
                } else {
                    data[from] = bar(prices);
                }
                on.update(&data, from);
                off.update(&data, from);
            }
            assert_eq!(on.pivots(), off.pivots(), "step {step}");
            assert_eq!(on.labels(), off.labels(), "step {step}");
            assert_eq!(
                on.provisional_after(0),
                off.provisional_after(0),
                "step {step}"
            );
            let last = on.pivots().last().unwrap().bar_index;
            let got: Vec<_> = (3..data.len())
                .map(|bar| on.values().value(0, bar))
                .collect();
            assert_eq!(got.len(), want.len(), "step {step}");
            for (bar, (got, want)) in (3..).zip(got.iter().zip(want)) {
                match (got, want) {
                    (Some(got), Some(want)) => {
                        assert!(
                            (got - want).abs() < 1e-9,
                            "step {step} bar {bar}: {got} != {want}"
                        )
                    }
                    _ => assert_eq!(got, want, "step {step} bar {bar}"),
                }
                let without = off.values().value(0, bar);
                let expected = if bar <= last { *got } else { None };
                assert_eq!(
                    without, expected,
                    "step {step} bar {bar} without the extension"
                );
            }
        }
    }

    /// At 4 pivot legs and 5%, a low of 90 at bar 2 and a high of 110 at bar 5 are confirmed, and
    /// the price reaches 120 at bar 8 without falling 5% from 110 (107 is 2.73% below it): the
    /// projection runs from the low at bar 2 to bar 8, (120 - 90) above it, in place of the high
    /// at bar 5, which keeps no label. The mirrored series falls from 110 to 90 and then to 80.
    /// After the high at bar 8 a price of 100, 16.67% below 120, is projected too. Without
    /// projected pivots the confirmed pivots stay, and the dashes start at the last one.
    #[test]
    fn the_projection_moves_on_past_a_passed_pivot() {
        let rising = [100.0, 95.0, 90.0, 95.0, 100.0, 110.0, 107.0, 108.0, 120.0];
        let falling = rising.map(|price| 200.0 - price);
        let reversing = [rising.as_slice(), &[100.0]].concat();
        for (name, prices, projected, pivots, labels, at_5, dashed_after) in [
            (
                "rising then reversing",
                &reversing[..],
                true,
                &[(2, false), (8, true), (9, false)][..],
                &[(2, "90.00"), (8, "120.00 (+30.00)"), (9, "100.00 (-20.00)")][..],
                105.0,
                2,
            ),
            (
                "rising",
                &rising[..],
                true,
                &[(2, false), (8, true)][..],
                &[(2, "90.00"), (8, "120.00 (+30.00)")][..],
                105.0,
                2,
            ),
            (
                "falling",
                &falling[..],
                true,
                &[(2, true), (8, false)][..],
                &[(2, "110.00"), (8, "80.00 (-30.00)")][..],
                95.0,
                2,
            ),
            (
                "rising without projected pivots",
                &rising[..],
                false,
                &[(2, false), (5, true)][..],
                &[(2, "90.00"), (5, "110.00 (+20.00)")][..],
                110.0,
                5,
            ),
            (
                "falling without projected pivots",
                &falling[..],
                false,
                &[(2, true), (5, false)][..],
                &[(2, "110.00"), (5, "90.00 (-20.00)")][..],
                90.0,
                5,
            ),
        ] {
            let data: Vec<Bar> = prices.iter().map(|&p| make_bar(p, p, p)).collect();
            let study = ZigZag::new(5.0, 4)
                .with_projected_pivots(projected)
                .with_extend_to_last_bar(false)
                .with_labels(true, Some(ZigZagChange::Price), false);
            let mut full = study.clone();
            full.calculate(&data);
            let mut live = study;
            live.calculate(&data[..data.len() - 1]);
            live.update(&data, data.len() - 1);
            for (way, zigzag) in [("full", &full), ("live", &live)] {
                let got: Vec<_> = (zigzag.pivots().iter())
                    .map(|pivot| (pivot.bar_index, pivot.is_high))
                    .collect();
                assert_eq!(got, pivots, "{name}, {way}");
                let got: Vec<_> = (zigzag.labels().iter())
                    .map(|label| (label.bar, label.text.as_str()))
                    .collect();
                assert_eq!(got, labels, "{name}, {way}");
                assert_eq!(zigzag.values().value(0, 5), Some(at_5), "{name}, {way}");
                assert_eq!(
                    zigzag.provisional_after(0),
                    Some(dashed_after),
                    "{name}, {way}"
                );
            }
            assert_eq!(
                format!("{:?}", live.values().to_rows()),
                format!("{:?}", full.values().to_rows()),
                "{name}"
            );
        }
    }

    /// The default study without projected pivots, at 5% and 10 pivot legs, confirms 26, 29 and
    /// 27 pivots on three seeded random walks of 400 bars, as the usual pivot-legs rule does.
    #[test]
    fn pivot_legs_find_the_usual_pivots_on_random_walks() {
        let walk = |mut seed: u64| -> Vec<Bar> {
            let mut unit = move || {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            let mut close = 100.0;
            (0..400)
                .map(|_| {
                    let open = close + (unit() - 0.5) * 0.6;
                    close = open * (1.0 + (unit() - 0.5) * 0.04);
                    let high = open.max(close) * (1.0 + unit() * 0.01);
                    let low = open.min(close) * (1.0 - unit() * 0.01);
                    make_bar(high, low, close)
                })
                .collect()
        };
        for (seed, count, first, last) in [
            (
                1,
                26,
                [
                    (8, true),
                    (23, false),
                    (34, true),
                    (48, false),
                    (56, true),
                    (64, false),
                ],
                (394, false),
            ),
            (
                2,
                29,
                [
                    (10, true),
                    (29, false),
                    (44, true),
                    (49, false),
                    (64, true),
                    (77, false),
                ],
                (382, true),
            ),
            (
                3,
                27,
                [
                    (13, true),
                    (29, false),
                    (38, true),
                    (43, false),
                    (66, true),
                    (80, false),
                ],
                (390, true),
            ),
        ] {
            let mut zigzag = ZigZag::default().with_projected_pivots(false);
            zigzag.calculate(&walk(seed));
            let pivots: Vec<_> = (zigzag.pivots().iter())
                .map(|pivot| (pivot.bar_index, pivot.is_high))
                .collect();
            assert_eq!(pivots.len(), count, "seed {seed}");
            assert_eq!(pivots[..6], first, "seed {seed}");
            assert_eq!(pivots.last(), Some(&last), "seed {seed}");
        }
    }

    /// Expected pivots and values worked by hand from the pivot-legs rule and checked against an
    /// independent model of it.
    #[test]
    fn zigzag_draws_lines_between_pivots() {
        // (name, study, (high, low) per bar, (bar, is_high) per pivot, expected value per bar)
        type Case<'a> = (
            &'a str,
            ZigZag,
            &'a [(f64, f64)],
            &'a [(usize, bool)],
            &'a [Option<f64>],
        );
        let nan = f64::NAN;
        let without_projection = || ZigZag::new(5.0, 4).with_projected_pivots(false);
        let alone = || without_projection().with_extend_to_last_bar(false);
        // A low of 100 at bar 2, then a high at bar 4: 105 is exactly 5% above it, 104.99 just
        // short of that.
        let reached = [
            (103.0, 102.0),
            (102.0, 101.0),
            (101.0, 100.0),
            (103.0, 102.0),
            (105.0, 104.0),
            (104.0, 103.0),
            (103.0, 102.0),
        ];
        let mut missed = reached;
        missed[4] = (104.99, 104.0);
        let scaled_missed = missed.map(|(high, low)| (high * 1e306, low * 1e306));
        // A NaN bar before bar 4 has no value, and a bar touching zero before bar 6 a leg value;
        // neither is counted in the pivot legs.
        let mut skipped = LEGS.to_vec();
        skipped.insert(6, (0.5, 0.0));
        skipped.insert(4, (nan, nan));
        let confirmed_only = [
            None,
            None,
            None,
            Some(110.0),
            Some(104.5),
            Some(99.0),
            Some(100.5),
            Some(102.0),
            Some(103.5),
            Some(105.0),
        ];
        let three_pivot_values = [
            None,
            None,
            None,
            Some(110.0),
            Some(104.5),
            Some(99.0),
            Some(99.0 + 10.0 / 3.0),
            Some(99.0 + 20.0 / 3.0),
            Some(109.0),
            Some(105.0),
        ];
        let cases: &[Case] = &[
            (
                "pivot legs",
                ZigZag::new(5.0, 4),
                &LEGS,
                &[(3, true), (5, false), (8, true)],
                &three_pivot_values,
            ),
            (
                "without projected pivots",
                without_projection(),
                &LEGS,
                &[(3, true), (5, false)],
                &confirmed_only,
            ),
            (
                "two pivot legs look one bar each side",
                ZigZag::new(5.0, 2).with_projected_pivots(false),
                &LEGS,
                &[(3, true), (5, false), (8, true)],
                &three_pivot_values,
            ),
            (
                "three pivot legs look one bar each side",
                ZigZag::new(5.0, 3).with_projected_pivots(false),
                &LEGS,
                &[(3, true), (5, false), (8, true)],
                &three_pivot_values,
            ),
            (
                "legacy depth one keeps two bars each side",
                ZigZag::new(5.0, 1).with_projected_pivots(false),
                &LEGS,
                &[(3, true), (5, false)],
                &confirmed_only,
            ),
            (
                "constructor depth zero keeps two bars each side",
                ZigZag::new(5.0, 0).with_projected_pivots(false),
                &LEGS,
                &[(3, true), (5, false)],
                &confirmed_only,
            ),
            (
                "skipped bars",
                ZigZag::new(5.0, 4),
                &skipped,
                &[(3, true), (6, false), (10, true)],
                &[
                    None,
                    None,
                    None,
                    Some(110.0),
                    None,
                    Some(104.5),
                    Some(99.0),
                    Some(101.5),
                    Some(104.0),
                    Some(106.5),
                    Some(109.0),
                    Some(105.0),
                ],
            ),
            (
                // Closes are the lows here; the highs must not set the pivots.
                "close mode",
                ZigZag::new(5.0, 4).with_mode(ZigZagMode::Close),
                &LEGS,
                &[(3, true), (5, false), (7, true)],
                &[
                    None,
                    None,
                    None,
                    Some(109.0),
                    Some(104.0),
                    Some(99.0),
                    Some(103.0),
                    Some(107.0),
                    Some(106.0),
                    Some(105.0),
                ],
            ),
            (
                // The low of 105 at bar 4 is 4.55% below the high at bar 2 and not drawn; the
                // high of 112 at bar 6 then takes that high's place.
                "same-side pivot replaces the last",
                alone(),
                &[
                    (101.0, 100.0),
                    (102.0, 101.0),
                    (110.0, 108.0),
                    (108.0, 106.0),
                    (107.0, 105.0),
                    (109.0, 107.0),
                    (112.0, 110.0),
                    (109.0, 106.0),
                    (106.0, 95.0),
                    (98.0, 96.0),
                    (99.0, 97.0),
                    (100.0, 98.0),
                ],
                &[(6, true), (8, false)],
                &[
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    Some(112.0),
                    Some(103.5),
                    Some(95.0),
                    None,
                    None,
                    None,
                ],
            ),
            (
                "deviation reached",
                alone(),
                &reached,
                &[(2, false), (4, true)],
                &[
                    None,
                    None,
                    Some(100.0),
                    Some(102.5),
                    Some(105.0),
                    None,
                    None,
                ],
            ),
            (
                "deviation missed",
                alone(),
                &missed,
                &[(2, false)],
                &[None; 7],
            ),
            (
                "deviation missed at large finite prices",
                alone(),
                &scaled_missed,
                &[(2, false)],
                &[None; 7],
            ),
            (
                // A deviation of 0 is raised to 0.00001, so the 4.99% rise confirms the high.
                "deviation 0",
                ZigZag::new(0.0, 4)
                    .with_projected_pivots(false)
                    .with_extend_to_last_bar(false),
                &missed,
                &[(2, false), (4, true)],
                &[
                    None,
                    None,
                    Some(100.0),
                    Some(102.495),
                    Some(104.99),
                    None,
                    None,
                ],
            ),
            (
                // Bar 2 is both a pivot high and a pivot low 18% below it; it holds the high.
                "one pivot per bar",
                alone(),
                &[
                    (103.0, 101.0),
                    (104.0, 102.0),
                    (110.0, 90.0),
                    (105.0, 95.0),
                    (104.0, 96.0),
                ],
                &[(2, true)],
                &[None; 5],
            ),
            (
                "flat",
                ZigZag::new(5.0, 4),
                &[(100.0, 100.0); 6],
                &[],
                &[None; 6],
            ),
            (
                "negative prices",
                ZigZag::new(5.0, 4),
                &[
                    (-1.0, -2.0),
                    (-3.0, -4.0),
                    (-5.0, -6.0),
                    (-1.0, -2.0),
                    (3.0, 2.0),
                    (-4.0, -5.0),
                ],
                &[],
                &[None; 6],
            ),
        ];
        for (name, zz, bars, pivots, expected) in cases {
            let data: Vec<Bar> = bars.iter().map(|&(h, l)| make_bar(h, l, l)).collect();
            let mut zz = zz.clone();
            zz.calculate(&data);
            let got: Vec<_> = (zz.pivots().iter())
                .map(|pivot| (pivot.bar_index, pivot.is_high))
                .collect();
            assert_eq!(got, *pivots, "{name}");
            let got: Vec<Option<f64>> = zz
                .values()
                .to_rows()
                .iter()
                .map(|v| match v {
                    IndicatorValue::Single(x) => Some(*x),
                    _ => None,
                })
                .collect();
            assert_eq!(got.len(), expected.len(), "{name}");
            for (i, (g, e)) in got.iter().zip(expected.iter()).enumerate() {
                match (g, e) {
                    (Some(g), Some(e)) => {
                        assert!((g - e).abs() < 1e-9, "{name} bar {i}: {g} != {e}")
                    }
                    (None, None) => {}
                    _ => panic!("{name} bar {i}: got {g:?}, expected {e:?}\n  got {got:?}"),
                }
            }
            if matches!(zz.depth, 2 | 3) {
                let mut incremental = zz.clone();
                incremental.calculate(&data[..9]);
                assert_eq!(
                    incremental
                        .pivots()
                        .iter()
                        .map(|pivot| (pivot.bar_index, pivot.is_high))
                        .collect::<Vec<_>>(),
                    [(3, true), (5, false)],
                    "{name} before bar 9"
                );
                incremental.update(&data, 9);
                assert_eq!(incremental.pivots(), zz.pivots(), "{name} after bar 9");
                assert_eq!(
                    format!("{:?}", incremental.values().to_rows()),
                    format!("{:?}", zz.values().to_rows()),
                    "{name} after bar 9"
                );
            }
            let before = format!("{:?}", (zz.inputs(), zz.pivots(), zz.values().to_rows()));
            for (deviation, accepted) in [
                (0.0, false),
                (0.000_01, true),
                (100.0, true),
                (150.0, false),
            ] {
                let mut edited = zz.clone();
                let result = edited.set_input(
                    "deviation_percent",
                    crate::studies::InputValue::Number(deviation),
                );
                assert_eq!(result.is_ok(), accepted, "{name} {deviation}");
                if !accepted {
                    assert!(
                        matches!(result, Err(crate::studies::StudyError::InvalidInput { .. })),
                        "{name} {deviation}"
                    );
                    assert_eq!(
                        format!(
                            "{:?}",
                            (edited.inputs(), edited.pivots(), edited.values().to_rows())
                        ),
                        before,
                        "{name} {deviation}"
                    );
                }
            }
        }
        // Pivot legs start at 2.
        let mut zz = ZigZag::default();
        assert!(matches!(
            zz.set_input("depth", crate::studies::InputValue::Length(1)),
            Err(crate::studies::StudyError::InvalidInput { .. })
        ));
        assert!(
            zz.set_input("depth", crate::studies::InputValue::Length(2))
                .is_ok()
        );
    }
}
