//! Support and resistance lines through swing pivots, drawn to their breakout.

use super::ATR;
use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
use crate::model::{Bar, LineStyle};
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, PlotStyle, PlotType, ShapeSide, palette,
};
use egui::Color32;

/// The most recent bars with prices used to find lines.
const WINDOW: usize = 5000;
/// Wilder's average true range period for swings and touch bands.
const ATR_PERIOD: usize = 14;
/// Bars on each side of a pivot counted as a touch.
const TOUCH_PIVOT: usize = 3;
/// The fraction of the shorter base that overlapping lines must share.
const OVERLAP: f64 = 0.3;
/// The longest extension, as a multiple of the base's bar count.
const MAX_EXTENSION: usize = 2;

/// Which swing sizes lines are built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineSize {
    Small,
    Large,
    Both,
}

impl LineSize {
    /// The label study inputs show for this choice.
    fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Large => "Large",
            Self::Both => "Both",
        }
    }

    /// Bars on each side of a pivot and the smallest swing in average true ranges, small first.
    fn swings(self) -> &'static [(usize, f64)] {
        match self {
            Self::Small => &[(5, 2.0)],
            Self::Large => &[(25, 5.0)],
            Self::Both => &[(5, 2.0), (25, 5.0)],
        }
    }
}

/// Support and resistance lines drawn automatically through swing pivots of the last 5000
/// bars with prices, each up to its breakout.
///
/// New studies try every pair of lows (support) or highs (resistance) in each swing sequence.
/// All pivot pairs can be turned off to join only consecutive same-side pivots, which studies
/// saved without this input retain.
/// Small swings join pivots with 5 bars on each side and a swing above 2 times the 14-bar
/// average true range at the swing's first pivot; large swings 25 bars and 5 times. Line size
/// chooses Small, Large or Both. A line's base runs between its pivots, and its touch band
/// reaches half the average true range at its pivots to either side of it. A line is dropped
/// when a close crosses its base, or when a low (support) or high (resistance) inside its base
/// reaches its touch band or lies beyond the line, and is a pivot with at least as many bars on
/// each side as its second pivot. With Both, a small line whose base lies within the base and
/// touch band of a large line of its kind is dropped too. Of two remaining lines of one kind
/// that run within a touch band of each other for more than 30% of the shorter base, the one
/// with more touches by 3-bar pivots is kept, then the one with greater total drawn length,
/// then the one whose second pivot is larger, then the steeper.
///
/// A kept line runs to its breakout, the bar of the last of Bars to breakout consecutive closes
/// beyond it, and one not broken runs on to the right, as long as that extension is at most
/// twice the line's base; otherwise only the base is drawn. Bars without a finite high, low
/// and close are skipped when finding pivots, but retain their horizontal slots. Every update
/// recalculates the lines.
///
/// Plot 0 styles the support lines and plot 1 the resistance lines; with Show pivots on, each
/// marks the two pivots of its lines, at their low or high, and holds those prices as values.
/// These values only place the marks: the legend lists neither, and the price scale starts
/// without their tags. Generated lines belong to the study, not the editable drawing list; read
/// them with [`Indicator::drawings`].
///
/// ```
/// use egui_charts::studies::{AutoTrendLines, Indicator};
/// # let bars: Vec<egui_charts::model::Bar> = Vec::new();
/// let mut study = AutoTrendLines::new().with_bars_to_breakout(5).with_pivots(true);
/// study.calculate(&bars);
/// let lines = study.drawings();
/// # assert!(lines.is_empty());
/// ```
#[derive(Clone, Debug)]
pub struct AutoTrendLines {
    bars_to_breakout: usize,
    line_size: LineSize,
    all_pivot_pairs: bool,
    show_pivots: bool,
    atr: ATR,
    drawings: Vec<Drawing>,
    /// The plot that styles each of `drawings`: 0 Support, 1 Resistance.
    drawing_plots: Vec<usize>,
    /// The bars whose values mark pivots, cleared before the next calculation.
    anchors: Vec<usize>,
    values: IndicatorValues,
    colors: [Color32; 2],
    visible: bool,
}

impl AutoTrendLines {
    /// Construct with 3 bars to breakout, all small and large pivot pairs and no pivot marks.
    pub fn new() -> Self {
        Self {
            bars_to_breakout: 3,
            line_size: LineSize::Both,
            all_pivot_pairs: true,
            show_pivots: false,
            atr: ATR::new(ATR_PERIOD),
            drawings: Vec::new(),
            drawing_plots: Vec::new(),
            anchors: Vec::new(),
            values: IndicatorValues::new(),
            colors: [palette::BLUE, palette::RED],
            visible: true,
        }
    }

    /// Set the consecutive closes beyond a line that break it, at least 1.
    pub fn with_bars_to_breakout(mut self, bars: usize) -> Self {
        self.bars_to_breakout = bars.max(1);
        self
    }

    /// Mark the two pivots of every drawn line, and hold their prices as values.
    pub fn with_pivots(mut self, show: bool) -> Self {
        self.show_pivots = show;
        self
    }
}

/// Construct with the defaults of [`new`](Self::new).
impl Default for AutoTrendLines {
    fn default() -> Self {
        Self::new()
    }
}

/// The pivot size of position `k`, with the first of equal extremes winning, up to `cap`.
fn reach(values: &[f64], k: usize, cap: usize) -> usize {
    let left = values[..k]
        .iter()
        .rev()
        .take(cap)
        .take_while(|&&v| v < values[k])
        .count();
    let right = values[k + 1..]
        .iter()
        .take(cap)
        .take_while(|&&v| v <= values[k])
        .count();
    left.min(right)
}

/// Full pivot reaches of finite extremes, with the first equal extreme winning.
fn pivot_reaches(values: &[f64]) -> Vec<usize> {
    let mut reaches = vec![0; values.len()];
    let mut stack: Vec<usize> = Vec::with_capacity(values.len());
    for k in 0..values.len() {
        while stack.last().is_some_and(|&p| values[p] < values[k]) {
            stack.pop();
        }
        reaches[k] = stack.last().map_or(k, |&p| k - p - 1);
        stack.push(k);
    }
    stack.clear();
    for k in (0..values.len()).rev() {
        while stack.last().is_some_and(|&p| values[p] <= values[k]) {
            stack.pop();
        }
        let right = stack.last().map_or(values.len() - k - 1, |&p| p - k - 1);
        reaches[k] = reaches[k].min(right);
        stack.push(k);
    }
    reaches
}

#[derive(Clone, Copy, Debug)]
struct Pivot {
    k: usize,
    high: bool,
    price: f64,
    atr: f64,
}

/// Alternate confirmed extremes, measuring each reversal against its starting pivot's ATR.
fn swings(highs: &[f64], neg_lows: &[f64], atr: &[f64], size: usize, multiple: f64) -> Vec<Pivot> {
    let mut pivots: Vec<Pivot> = Vec::new();
    for k in 0..highs.len() {
        if !atr[k].is_finite() {
            continue;
        }
        let first_high = pivots.last().is_none_or(|last| !last.high);
        for high in [first_high, !first_high] {
            let values = if high { highs } else { neg_lows };
            if reach(values, k, size) != size {
                continue;
            }
            let pivot = Pivot {
                k,
                high,
                price: if high { highs[k] } else { -neg_lows[k] },
                atr: atr[k],
            };
            if let Some(last) = pivots.last_mut() {
                let movement = if high {
                    pivot.price - last.price
                } else {
                    last.price - pivot.price
                };
                if high == last.high {
                    if movement > 0.0 {
                        *last = pivot;
                    }
                    continue;
                }
                if movement <= multiple * last.atr {
                    continue;
                }
            }
            pivots.push(pivot);
        }
    }
    pivots
}

#[derive(Debug)]
struct Line<'a> {
    /// Source positions of the usable bars indexed by the pivots and endpoint.
    idx: &'a [usize],
    support: bool,
    a: Pivot,
    b: Pivot,
    end: usize,
    broken: bool,
    ray: bool,
    touches: usize,
    strength: usize,
}

impl Line<'_> {
    fn base(&self) -> usize {
        self.idx[self.b.k] - self.idx[self.a.k]
    }

    fn at(&self, k: usize) -> f64 {
        self.a.price
            + (self.b.price - self.a.price) * (self.idx[k] - self.idx[self.a.k]) as f64
                / self.base() as f64
    }

    fn zone(&self) -> f64 {
        (self.a.atr + self.b.atr) / 4.0
    }

    fn length(&self) -> usize {
        self.idx[self.end] - self.idx[self.a.k]
    }

    fn slope(&self) -> f64 {
        (self.b.price - self.a.price).abs() / self.base() as f64
    }

    fn beyond(&self, k: usize, close: f64) -> bool {
        let price = self.at(k);
        price.is_finite()
            && if self.support {
                close < price
            } else {
                close > price
            }
    }

    /// Whether a low (support) or high (resistance) at `k` reaches the touch band or crosses
    /// the line: a touch when ranking, and a rejected base for a pivot as large as the second.
    fn touched(&self, k: usize, extreme: f64) -> bool {
        let price = self.at(k);
        price.is_finite()
            && if self.support {
                extreme <= price + self.zone()
            } else {
                extreme >= price - self.zone()
            }
    }

    /// Length of the shared base inside either line's touch band, measured continuously.
    fn overlaps(&self, other: &Self) -> bool {
        let start = self.a.k.max(other.a.k);
        let end = self.b.k.min(other.b.k);
        if self.support != other.support || end <= start {
            return false;
        }
        let ds = self.at(start) - other.at(start);
        let de = self.at(end) - other.at(end);
        let tolerance = self.zone().max(other.zone());
        let (start, end) = (self.idx[start], self.idx[end]);
        let shared = (end - start) as f64;
        let length = if ds == de {
            if ds.abs() <= tolerance { shared } else { 0.0 }
        } else {
            let at = |v: f64| {
                (start as f64 + (v - ds) / (de - ds) * shared).clamp(start as f64, end as f64)
            };
            (at(tolerance) - at(-tolerance)).abs()
        };
        length > OVERLAP * self.base().min(other.base()) as f64
    }

    /// Whether this base is wholly inside a same-kind line's base and touch band.
    fn base_inside_band(&self, other: &Self) -> bool {
        let zone = other.zone();
        self.support == other.support
            && self.a.k >= other.a.k
            && self.b.k <= other.b.k
            && zone.is_finite()
            && [self.a, self.b]
                .iter()
                .all(|pivot| (pivot.price - other.at(pivot.k)).abs() <= zone)
    }
}

impl Indicator for AutoTrendLines {
    crate::studies::inputs::study_inputs!(self;
        bars_to_breakout: length("Bars to breakout", 1, usize::MAX),
        line_size: choice("Line size", [LineSize::Small, LineSize::Large, LineSize::Both]),
        all_pivot_pairs: toggle("All pivot pairs"),
        show_pivots: toggle("Show pivots")
    ; {});

    fn name(&self) -> &str {
        "Auto Trend Line"
    }

    fn desc(&self) -> &str {
        "Support and resistance lines through swing pivots, drawn to their breakout"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        if from == 0 {
            self.values = IndicatorValues::missing(data.len());
        } else {
            for &bar in &self.anchors {
                if bar < self.values.len() {
                    self.values.set(bar, IndicatorValue::None);
                }
            }
            self.values.resize(data.len(), IndicatorValue::None);
        }
        self.anchors.clear();
        self.atr.update(data, from);
        let mut idx: Vec<_> = data
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, bar)| [bar.high, bar.low, bar.close].iter().all(|p| p.is_finite()))
            .take(WINDOW)
            .map(|(i, _)| i)
            .collect();
        idx.reverse();
        let highs: Vec<_> = idx.iter().map(|&i| data[i].high).collect();
        let neg_lows: Vec<_> = idx.iter().map(|&i| -data[i].low).collect();
        let high_reaches = pivot_reaches(&highs);
        let low_reaches = pivot_reaches(&neg_lows);
        let closes: Vec<_> = idx.iter().map(|&i| data[i].close).collect();
        let atr: Vec<_> = idx
            .iter()
            .map(|&i| self.atr.values().value(0, i).unwrap_or(f64::NAN))
            .collect();
        let mut candidates: Vec<Line<'_>> = Vec::new();
        for &(size, multiple) in self.line_size.swings() {
            let pivots = swings(&highs, &neg_lows, &atr, size, multiple);
            let mut lines = Vec::new();
            for support in [true, false] {
                let points: Vec<_> = pivots.iter().filter(|p| p.high != support).collect();
                let strengths = if support { &low_reaches } else { &high_reaches };
                for (i, &a) in points.iter().enumerate() {
                    let ends = &points[i + 1..];
                    let ends = if self.all_pivot_pairs {
                        ends
                    } else {
                        &ends[..ends.len().min(1)]
                    };
                    for &b in ends {
                        let (a, b) = (*a, *b);
                        let mut line = Line {
                            idx: &idx,
                            support,
                            a,
                            b,
                            end: b.k,
                            broken: false,
                            ray: false,
                            touches: 0,
                            strength: strengths[b.k],
                        };
                        // Drop the line for a close beyond its base, or for a pivot at least as
                        // large as its second pivot that reaches its touch band or crosses it.
                        let zone = line.zone();
                        if (a.k + 1..b.k).any(|k| {
                            let extreme = if support { -neg_lows[k] } else { highs[k] };
                            line.beyond(k, closes[k])
                                || (zone.is_finite()
                                    && strengths[k] >= line.strength
                                    && line.touched(k, extreme))
                        }) {
                            continue;
                        }
                        let limit = MAX_EXTENSION * line.base();
                        let mut run = 0;
                        for (k, &close) in closes
                            .iter()
                            .enumerate()
                            .skip(b.k + 1)
                            .take_while(|(k, _)| idx[*k] - idx[b.k] <= limit)
                        {
                            run = if line.beyond(k, close) { run + 1 } else { 0 };
                            if run == self.bars_to_breakout {
                                line.end = k;
                                line.broken = true;
                                break;
                            }
                        }
                        if !line.broken && idx[idx.len() - 1] - idx[b.k] <= limit {
                            line.end = idx.len() - 1;
                            line.ray = true;
                        }
                        line.touches = (a.k..=line.end)
                            .filter(|&k| {
                                let extreme = if support { -neg_lows[k] } else { highs[k] };
                                strengths[k] >= TOUCH_PIVOT && line.touched(k, extreme)
                            })
                            .count();
                        lines.push(line);
                    }
                }
            }
            // Scales run small first, so the candidates so far are the smaller lines.
            candidates.retain(|small| !lines.iter().any(|large| small.base_inside_band(large)));
            candidates.extend(lines);
        }
        candidates.sort_by(|a, b| {
            b.touches
                .cmp(&a.touches)
                .then_with(|| b.length().cmp(&a.length()))
                .then_with(|| b.strength.cmp(&a.strength))
                .then_with(|| b.slope().total_cmp(&a.slope()))
        });
        let mut kept: Vec<Line<'_>> = Vec::new();
        for line in candidates {
            if !kept.iter().any(|other| line.overlaps(other)) {
                kept.push(line);
            }
        }
        kept.sort_by_key(|line| (line.a.k, line.b.k, !line.support));
        self.drawings.clear();
        self.drawing_plots.clear();
        for line in kept {
            let plot = usize::from(!line.support);
            let mut drawing = Drawing::new(0, DrawingToolType::TrendLine);
            drawing.completed = true;
            drawing.color = self.colors[plot].to_srgba_unmultiplied();
            drawing.chart_points = vec![
                ChartPoint::new(idx[line.a.k] as f32, line.a.price),
                if line.broken {
                    ChartPoint::new(idx[line.end] as f32, line.at(line.end))
                } else {
                    ChartPoint::new(idx[line.b.k] as f32, line.b.price)
                },
            ];
            drawing.extend_right = line.ray;
            self.drawings.push(drawing);
            self.drawing_plots.push(plot);
            if self.show_pivots {
                for pivot in [line.a, line.b] {
                    let bar = idx[pivot.k];
                    let mut row = [
                        self.values.value(0, bar).unwrap_or(f64::NAN),
                        self.values.value(1, bar).unwrap_or(f64::NAN),
                    ];
                    row[plot] = pivot.price;
                    self.values.set(bar, IndicatorValue::Multiple(row.to_vec()));
                    self.anchors.push(bar);
                }
            }
        }
    }

    fn is_incremental(&self) -> bool {
        true
    }

    // A pivot's value only places its mark; the lines are drawings with no output.
    fn legend_lines(&self) -> Vec<usize> {
        Vec::new()
    }

    fn plot_tagged(&self, _line: usize) -> bool {
        false
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn line_names(&self) -> Vec<String> {
        vec!["Support".into(), "Resistance".into()]
    }

    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors[line.min(1)],
            width: 1.0,
            pattern: LineStyle::Solid,
            plot_type: if line == 0 {
                PlotType::TriangleUp
            } else {
                PlotType::TriangleDown
            },
            visible: true,
        }
    }

    fn plot_shape_side(&self, line: usize) -> ShapeSide {
        // Support lines join pivot lows, resistance lines pivot highs.
        if line == 0 {
            ShapeSide::Below
        } else {
            ShapeSide::Above
        }
    }

    fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }

    fn drawings_use_plot_style(&self) -> bool {
        false
    }

    fn drawing_plot(&self, index: usize) -> Option<usize> {
        self.drawing_plots.get(index).copied()
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (slot, color) in self.colors.iter_mut().zip(colors) {
            *slot = color;
        }
    }

    fn is_overlay(&self) -> bool {
        true
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    // Its drawings sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{IndicatorFactory, InputValue};

    const F1: &[(usize, f64)] = &[
        (0, 100.0),
        (14, 100.0),
        (24, 110.0),
        (34, 100.0),
        (46, 112.0),
        (56, 102.0),
        (70, 116.0),
        (90, 96.0),
        (100, 106.0),
    ];
    const PAIRS: &[(usize, f64)] = &[
        (0, 110.0),
        (20, 100.0),
        (30, 106.0),
        (40, 102.0),
        (50, 110.0),
        (60, 104.0),
        (80, 112.0),
        (100, 112.0),
    ];
    const A: &[(usize, f64)] = &[
        (0, 120.0),
        (10, 130.0),
        (40, 100.0),
        (70, 130.0),
        (100, 100.5),
        (106, 106.5),
        (114, 99.6),
        (117, 99.6),
        (147, 129.6),
        (170, 107.0),
    ];
    const B: &[(usize, f64)] = &[
        (0, 120.0),
        (10, 130.0),
        (40, 100.0),
        (70, 130.0),
        (100, 100.5),
        (106, 106.5),
        (112, 101.2),
        (115, 103.7),
        (120, 99.6),
        (123, 99.6),
        (153, 129.6),
        (177, 106.0),
    ];
    /// The low at 64 replaces the flat low at 40, whose close of 92 at bar 41 lies below the
    /// support from 20 to 64 (93.27 there).
    const CROSSED: &[(usize, f64)] = &[
        (0, 110.0),
        (10, 110.0),
        (20, 100.0),
        (26, 106.0),
        (40, 92.0),
        (60, 92.0),
        (64, 88.0),
        (80, 104.0),
        (92, 92.0),
        (104, 100.0),
    ];
    /// With `narrow` bars, the support from the low at 20 to the low at 80, a pivot over the 12
    /// bars after it, runs through the low at 40 (100.5), a pivot over 13 bars.
    const TOUCHED: &[(usize, f64)] = &[
        (0, 110.0),
        (20, 100.0),
        (30, 101.5),
        (40, 101.0),
        (60, 115.0),
        (80, 103.0),
        (92, 110.0),
    ];

    /// Linear closes move at most 1 per bar, with high/low 1 away: every true range is 2,
    /// ATR14 is 2 from bar 13, the small/large swing thresholds are 4/10 and touch bands are 1.
    fn path(turns: &[(usize, f64)]) -> Vec<Bar> {
        (0..=turns.last().unwrap().0)
            .map(|bar| {
                let pair = turns.windows(2).find(|pair| bar <= pair[1].0).unwrap();
                let (a, b) = (pair[0], pair[1]);
                let close = a.1 + (b.1 - a.1) * (bar - a.0) as f64 / (b.0 - a.0) as f64;
                Bar::new(
                    chrono::DateTime::from_timestamp(bar as i64 * 60, 0).unwrap(),
                    close,
                    close + 1.0,
                    close - 1.0,
                    close,
                    1.0,
                )
            })
            .collect()
    }

    /// `path` bars 0.5 on each side of their close: true ranges are 1, then 1.2 and 1.1 after
    /// the low at 40 of `TOUCHED`, so its support has a touch band of about 0.53.
    fn narrow(turns: &[(usize, f64)]) -> Vec<Bar> {
        let mut bars = path(turns);
        for bar in &mut bars {
            bar.high -= 0.5;
            bar.low += 0.5;
        }
        bars
    }

    type ExpectedLine = (usize, (usize, f64), (usize, f64), bool);

    fn check_lines(
        study: &dyn Indicator,
        expected: &[ExpectedLine],
        label: &str,
        plot: Option<usize>,
    ) {
        let drawings: Vec<_> = study
            .drawings()
            .iter()
            .enumerate()
            .filter(|&(i, _)| plot.is_none_or(|plot| study.drawing_plot(i) == Some(plot)))
            .collect();
        assert_eq!(drawings.len(), expected.len(), "{label}");
        for ((i, drawing), &(plot, a, b, ray)) in drawings.into_iter().zip(expected) {
            assert_eq!(study.drawing_plot(i), Some(plot), "{label} line {i}");
            assert_eq!(drawing.tool_type, DrawingToolType::TrendLine);
            assert!(drawing.completed && !drawing.extend_left);
            assert_eq!(drawing.extend_right, ray, "{label} line {i}");
            assert_eq!(drawing.chart_points.len(), 2);
            for (point, (bar, price)) in drawing.chart_points.iter().zip([a, b]) {
                assert_eq!(point.bar_idx, bar as f32, "{label} line {i}");
                assert!(
                    (point.price - price).abs() < 1e-9,
                    "{label} line {i}: {} != {price}",
                    point.price
                );
            }
        }
    }

    /// All same-side pairs reach the ranker, including a long base with a weaker inner pivot.
    #[test]
    fn auto_trend_lines_rank_all_same_side_pairs() {
        // True ranges are 2, so ATR14 is 2 and the touch half-band is 1. The lows at
        // 40 and 60 reach 16 and 17 bars: the inner low does not reject the long base.
        for size in 0..3 {
            for plot in 0..2 {
                let large = size != 0;
                let flip = |price| if plot == 0 { price } else { 220.0 - price };
                let turns: Vec<_> = PAIRS
                    .iter()
                    .map(|&(k, p)| {
                        (
                            if large { k * 5 } else { k },
                            flip(if large { 200.0 + 3.0 * (p - 100.0) } else { p }),
                        )
                    })
                    .collect();
                let bars = path(&turns);
                let mut study = AutoTrendLines::new();
                study
                    .set_input("line_size", InputValue::Choice(size))
                    .unwrap();
                study.calculate(&bars);
                let (a, b) = if large {
                    ((100, flip(199.0)), (300, flip(211.0)))
                } else {
                    ((20, flip(99.0)), (60, flip(103.0)))
                };
                check_lines(&study, &[(plot, a, b, true)], "all pairs", Some(plot));
            }
        }
        let bars = path(PAIRS);
        let mut gapped = bars.clone();
        gapped.splice(41..41, (0..20).map(|_| Bar::whitespace(bars[40].time)));
        for (k, bar) in gapped.iter_mut().enumerate() {
            bar.time = chrono::DateTime::from_timestamp(k as i64 * 60, 0).unwrap();
        }
        let mut broken = bars.clone();
        for k in 101..=103 {
            broken.push(Bar::new(
                chrono::DateTime::from_timestamp(k * 60, 0).unwrap(),
                105.0,
                106.0,
                104.0,
                105.0,
                1.0,
            ));
        }
        for (label, data, end, ray) in [
            ("source slots", gapped, (80, 103.0), true),
            ("three strict closes", broken, (103, 107.3), false),
        ] {
            let mut study = AutoTrendLines::new().with_pivots(true);
            study.calculate(&data);
            check_lines(&study, &[(0, (20, 99.0), end, ray)], label, Some(0));
            let second = if ray { 80 } else { 60 };
            for k in 0..data.len() {
                let expected = if k == 20 {
                    Some(99.0)
                } else if k == second {
                    Some(103.0)
                } else {
                    None
                };
                assert_eq!(
                    study.values().value(0, k).filter(|p| p.is_finite()),
                    expected,
                    "{label} mark {k}"
                );
            }
        }
    }

    /// Catalogue inputs select both scales, ranked overlaps and exact breakout endpoints;
    /// equality at the extension limit and the first equal extreme retain their intended side.
    #[test]
    fn auto_trend_lines_follow_their_pivots_inputs_and_breakouts() {
        use InputValue::{Choice, Length, Toggle};
        let f1 = path(F1);
        let a = path(A);
        let crossed = path(CROSSED);
        let mut turns = F1.to_vec();
        turns.push((5050, 106.0));
        let window = path(&turns);
        let normal = |end| {
            vec![
                (1, (24, 111.0), (46, 113.0), false),
                (
                    0,
                    (34, 99.0),
                    (end, 99.0 + 2.0 * (end - 34) as f64 / 22.0),
                    false,
                ),
                (1, (46, 113.0), (70, 117.0), true),
                (0, (56, 101.0), (90, 95.0), true),
            ]
        };
        let a_small = vec![
            (0, (40, 99.0), (116, 99.0 + 0.5 * 76.0 / 60.0), false),
            (1, (70, 131.0), (120, 131.0 - 23.5 * 50.0 / 36.0), false),
            (0, (100, 99.5), (114, 98.6), false),
            (1, (106, 107.5), (147, 130.6), true),
        ];
        let mut no_breakout = normal(85);
        no_breakout[1] = (0, (34, 99.0), (56, 101.0), true);
        let mut past_limit = f1.clone();
        past_limit.insert(91, Bar::whitespace(f1[90].time));
        for (k, bar) in past_limit.iter_mut().enumerate() {
            bar.time = chrono::DateTime::from_timestamp(k as i64 * 60, 0).unwrap();
        }
        let mut past_limit_lines = no_breakout.clone();
        past_limit_lines[1].3 = false;
        let rows = [
            ("F1 adjacent", &f1, vec![], normal(85)),
            (
                "F1 five closes",
                &f1,
                vec![("bars_to_breakout", Length(5))],
                normal(87),
            ),
            (
                "F1 extension limit",
                &f1,
                vec![("bars_to_breakout", Length(30))],
                no_breakout,
            ),
            (
                "F1 whitespace beyond extension limit",
                &past_limit,
                vec![("bars_to_breakout", Length(30))],
                past_limit_lines,
            ),
            ("F1 small", &f1, vec![("line_size", Choice(0))], normal(85)),
            ("F1 large", &f1, vec![("line_size", Choice(1))], vec![]),
            (
                "A both ranks length",
                &a,
                vec![],
                vec![(0, (40, 99.0), (114, 98.6), true), a_small[1], a_small[3]],
            ),
            ("A small", &a, vec![("line_size", Choice(0))], a_small),
            (
                "A large",
                &a,
                vec![("line_size", Choice(1))],
                vec![(0, (40, 99.0), (114, 98.6), true)],
            ),
            (
                "crossed base",
                &crossed,
                vec![],
                vec![
                    (1, (26, 107.0), (80, 105.0), true),
                    (0, (64, 87.0), (92, 91.0), true),
                ],
            ),
            (
                "W last 5000",
                &window,
                vec![],
                vec![
                    (0, (56, 101.0), (90, 95.0), false),
                    (1, (70, 117.0), (106, 105.0), false),
                ],
            ),
        ];
        for (label, bars, inputs, expected) in rows {
            let mut study = IndicatorFactory::new().create("Auto Trend Line").unwrap();
            study.set_input("all_pivot_pairs", Toggle(false)).unwrap();
            for (id, value) in inputs {
                study.set_input(id, value).unwrap();
            }
            study.calculate(bars);
            check_lines(study.as_ref(), &expected, label, None);
            assert_eq!(study.values().len(), bars.len());
            assert!(
                study
                    .values()
                    .to_rows()
                    .iter()
                    .all(|v| matches!(v, IndicatorValue::None))
            );
        }
        let mut study = IndicatorFactory::new().create("Auto Trend Line").unwrap();
        for (id, default) in [
            ("bars_to_breakout", Length(3)),
            ("line_size", Choice(2)),
            ("all_pivot_pairs", Toggle(true)),
            ("show_pivots", Toggle(false)),
        ] {
            let inputs = study.inputs();
            let input = inputs.iter().find(|input| input.id == id).unwrap();
            assert_eq!(input.value, default);
            assert_eq!(input.default, default);
        }
        study.set_input("all_pivot_pairs", Toggle(false)).unwrap();
        study.set_input("show_pivots", Toggle(true)).unwrap();
        study.calculate(&f1);
        check_lines(study.as_ref(), &normal(85), "F1 pivots", None);
        for bar in 0..f1.len() {
            for (plot, points) in [
                (0, &[(34, 99.0), (56, 101.0), (90, 95.0)][..]),
                (1, &[(24, 111.0), (46, 113.0), (70, 117.0)][..]),
            ] {
                let expected = points.iter().find(|&&(k, _)| k == bar).map(|&(_, p)| p);
                let actual = study.values().value(plot, bar).filter(|v| v.is_finite());
                assert_eq!(actual, expected, "plot {plot} bar {bar}");
            }
        }
    }

    /// Appends and revised live closes add and withdraw breakouts, matching a fresh study's
    /// drawings and pivot columns after each change.
    #[test]
    fn auto_trend_lines_follow_live_bars() {
        let bars = path(F1);
        let mut revised = bars[..86].to_vec();
        revised[85] = Bar::new(bars[85].time, 104.0, 105.0, 103.0, 104.0, 1.0);
        // Revising the old low moves its pivot from 56 to 55, which must clear the old mark.
        let mut moved = bars.clone();
        moved[56] = Bar::new(bars[56].time, 104.0, 105.0, 103.0, 104.0, 1.0);
        let mut study = AutoTrendLines::new().with_pivots(true);
        study.calculate(&bars[..85]);
        for (data, from, end, price, ray) in [
            (&bars[..85], 0, 56, 101.0, true),
            (&bars[..86], 85, 85, 99.0 + 2.0 * 51.0 / 22.0, false),
            (&revised[..], 85, 56, 101.0, true),
            (&bars[..86], 85, 85, 99.0 + 2.0 * 51.0 / 22.0, false),
            (&bars[..], 86, 85, 99.0 + 2.0 * 51.0 / 22.0, false),
            (&moved[..], 56, 83, 106.0, false),
            (&bars[..], 56, 85, 99.0 + 2.0 * 51.0 / 22.0, false),
        ] {
            study.update(data, from);
            let mut fresh = AutoTrendLines::new().with_pivots(true);
            fresh.calculate(data);
            assert_eq!(
                format!("{:?}", study.drawings()),
                format!("{:?}", fresh.drawings())
            );
            assert_eq!(
                format!("{:?}", study.values().to_rows()),
                format!("{:?}", fresh.values().to_rows())
            );
            let line = study
                .drawings()
                .iter()
                .find(|line| line.chart_points[0].bar_idx == 34.0)
                .unwrap();
            assert_eq!(line.extend_right, ray);
            assert_eq!(line.chart_points[1].bar_idx, end as f32);
            assert!((line.chart_points[1].price - price).abs() < 1e-9);
        }
        let bars = path(PAIRS);
        let mut revised = bars.clone();
        revised[40].low = 100.0;
        let mut broken = bars.clone();
        for k in 101..=103 {
            broken.push(Bar::new(
                chrono::DateTime::from_timestamp(k * 60, 0).unwrap(),
                105.0,
                106.0,
                104.0,
                105.0,
                1.0,
            ));
        }
        let mut withdrawn = broken.clone();
        withdrawn[103] = Bar::new(broken[103].time, 109.0, 110.0, 108.0, 109.0, 1.0);
        let long = [(0, (20, 99.0), (60, 103.0), true)];
        let early = [
            (0, (20, 99.0), (40, 101.0), true),
            (0, (40, 101.0), (60, 103.0), true),
        ];
        let corrected = [
            (0, (20, 99.0), (40, 100.0), false),
            (0, (40, 100.0), (60, 103.0), true),
        ];
        let breakout = [(0, (20, 99.0), (103, 107.3), false)];
        let mut study = AutoTrendLines::new().with_pivots(true);
        for (label, data, from, expected) in [
            ("second reach 16", &bars[..77], 0, &early[..]),
            ("second reach 17", &bars[..78], 77, &long[..]),
            ("three touches", &bars[..], 78, &long[..]),
            ("strong inner low", &revised[..], 40, &corrected[..]),
            ("inner low restored", &bars[..], 40, &long[..]),
            ("truncated", &bars[..77], 77, &early[..]),
            ("reappended", &bars[..78], 77, &long[..]),
            ("breakout", &broken[..], 78, &breakout[..]),
            ("breakout withdrawn", &withdrawn[..], 103, &long[..]),
        ] {
            study.update(data, from);
            check_lines(&study, expected, label, Some(0));
            for k in 0..data.len() {
                let mark = expected
                    .iter()
                    .flat_map(|&(_, a, b, _)| [a, b])
                    .find(|&(bar, _)| bar == k)
                    .map(|(_, price)| price);
                // A breakout endpoint does not replace the second anchor's pivot mark.
                let mark = if label == "breakout" {
                    if k == 20 {
                        Some(99.0)
                    } else if k == 60 {
                        Some(103.0)
                    } else {
                        None
                    }
                } else {
                    mark
                };
                assert_eq!(
                    study.values().value(0, k).filter(|p| p.is_finite()),
                    mark,
                    "{label} mark {k}"
                );
            }
            let mut fresh = AutoTrendLines::new().with_pivots(true);
            fresh.calculate(data);
            assert_eq!(
                format!("{:?}", study.drawings()),
                format!("{:?}", fresh.drawings()),
                "{label}"
            );
            for i in 0..study.drawings().len() {
                assert_eq!(study.drawing_plot(i), fresh.drawing_plot(i), "{label}");
            }
            assert_eq!(
                format!("{:?}", study.values().to_rows()),
                format!("{:?}", fresh.values().to_rows()),
                "{label}"
            );
        }
    }

    /// A low (support) or high (resistance, the prices mirrored) inside a base that reaches its
    /// touch band or crosses the line and is a pivot over at least as many bars as the second
    /// pivot drops the line; a weaker pivot or one above a support's band (below a resistance's)
    /// does not. Appended bars that enlarge the second pivot, and a revised inner pivot, restore
    /// and withdraw the line and its marks.
    #[test]
    fn auto_trend_lines_reject_bases_touching_equal_or_stronger_pivots() {
        let turns = |mid30, mid40| {
            let mut turns = TOUCHED.to_vec();
            turns[2].1 = mid30;
            turns[3].1 = mid40;
            turns
        };
        let check_marks = |study: &AutoTrendLines, expected: &[ExpectedLine], label: &str| {
            for bar in 0..study.values().len() {
                for plot in 0..2 {
                    let mark = expected
                        .iter()
                        .flat_map(|&(line_plot, a, b, _)| [(line_plot, a), (line_plot, b)])
                        .find(|&(line_plot, (k, _))| line_plot == plot && k == bar)
                        .map(|(_, (_, price))| price);
                    let value = study.values().value(plot, bar).filter(|v| v.is_finite());
                    assert_eq!(value, mark, "{label}: plot {plot} bar {bar}");
                }
            }
        };
        // The narrow lows at 40 are pivots over 13, 12 and 11 bars, on the support and 0.1 and
        // 0.2 above it; the wide ones over 13 and 12 bars, on and beyond its band's edge of 1.
        let rows = [
            ("stronger pivot", turns(101.5, 101.0), false, None),
            ("equal pivot", turns(101.5, 101.1), false, None),
            (
                "weaker pivot",
                turns(101.5, 101.2),
                false,
                Some([(20, 99.5), (80, 102.5)]),
            ),
            ("pivot on the band edge", turns(103.0, 102.0), true, None),
            (
                "pivot beyond the band",
                turns(103.0, 102.1),
                true,
                Some([(20, 99.0), (80, 102.0)]),
            ),
        ];
        for (label, turns, wide, line) in rows {
            for plot in 0..2 {
                let flip =
                    |(k, price): (usize, f64)| (k, if plot == 0 { price } else { 220.0 - price });
                let turns: Vec<_> = turns.iter().copied().map(flip).collect();
                let bars = if wide { path(&turns) } else { narrow(&turns) };
                let expected: Vec<ExpectedLine> = line
                    .iter()
                    .map(|&[a, b]| (plot, flip(a), flip(b), true))
                    .collect();
                let mut study = AutoTrendLines::new().with_pivots(true);
                study.calculate(&bars);
                let label = format!("{label}, plot {plot}");
                check_lines(&study, &expected, &label, None);
                check_marks(&study, &expected, &label);
            }
        }
        // A low of 95 at bar 40 (a high of 125 mirrored), 5 below the support from 20 to 80, is
        // a pivot over 40 bars against 12 at bar 80, so it rejects that base though its close of
        // 102.1 stays above the line. The supports through the low remain, and the swing down to
        // it keeps the high at 30 as the first pivot of a resistance to 60.
        for plot in 0..2 {
            let flip = |price: f64| if plot == 0 { price } else { 220.0 - price };
            let turns: Vec<_> = turns(103.0, 102.1)
                .into_iter()
                .map(|(k, price)| (k, flip(price)))
                .collect();
            let mut bars = path(&turns);
            if plot == 0 {
                bars[40].low = 95.0;
            } else {
                bars[40].high = 125.0;
            }
            let expected: [ExpectedLine; 3] = [
                (plot, (20, flip(99.0)), (40, flip(95.0)), false),
                (1 - plot, (30, flip(104.0)), (60, flip(116.0)), true),
                (plot, (40, flip(95.0)), (80, flip(102.0)), true),
            ];
            let label = format!("pivot through the line, plot {plot}");
            let mut study = AutoTrendLines::new().with_pivots(true);
            study.calculate(&bars);
            check_lines(&study, &expected, &label, None);
            check_marks(&study, &expected, &label);
        }
        // Whitespace retains source slots: the low at 40 is 0.571428... above the drawn
        // support from 20 to 160, outside its unchanged half-band of about 0.528099.
        for plot in 0..2 {
            let turns: Vec<_> = TOUCHED
                .iter()
                .map(|&(k, price)| (k, if plot == 0 { price } else { 220.0 - price }))
                .collect();
            let plain = narrow(&turns);
            let mut gapped = plain.clone();
            gapped.splice(41..41, (0..80).map(|_| Bar::whitespace(plain[40].time)));
            for (k, bar) in gapped.iter_mut().enumerate() {
                bar.time = chrono::DateTime::from_timestamp(k as i64 * 60, 0).unwrap();
            }
            let expected = if plot == 0 {
                [(0, (20, 99.5), (160, 102.5), true)]
            } else {
                [(1, (20, 120.5), (160, 117.5), true)]
            };
            let mut study = AutoTrendLines::new().with_pivots(true);
            for (label, bars, from, expected) in [
                ("before gap", &plain, 0, &[][..]),
                ("gap inserted", &gapped, 41, &expected[..]),
                ("gap removed", &plain, 41, &[][..]),
                ("gap restored", &gapped, 41, &expected[..]),
            ] {
                study.update(bars, from);
                check_lines(&study, expected, label, None);
                check_marks(&study, expected, label);
                let mut fresh = AutoTrendLines::new().with_pivots(true);
                fresh.calculate(bars);
                check_lines(&fresh, expected, label, None);
                check_marks(&fresh, expected, label);
            }
        }
        // Appended bars enlarge the second pivot: over 13 bars it ties the low at 40, over 14 it
        // is larger.
        let mut grown = TOUCHED.to_vec();
        grown.push((94, 111.0));
        let grown = narrow(&grown);
        // A low of 100.3 at 40 is a pivot over 14 bars, 0.2 below the support.
        let mut revised = grown.clone();
        revised[40] = Bar::new(grown[40].time, 100.8, 101.3, 100.3, 100.8, 1.0);
        let kept = [(0, (20, 99.5), (80, 102.5), true)];
        let mut study = AutoTrendLines::new().with_pivots(true);
        for (label, data, from, expected) in [
            ("second pivot over 13 bars", &grown[..94], 0, &[][..]),
            ("second pivot over 14 bars", &grown[..], 94, &kept[..]),
            ("pivot at 40 revised to 14 bars", &revised[..], 40, &[][..]),
            ("pivot at 40 revised back", &grown[..], 40, &kept[..]),
        ] {
            study.update(data, from);
            check_lines(&study, expected, label, None);
            check_marks(&study, expected, label);
        }
    }

    /// A small line whose base lies within a large line's base and touch band, its edge
    /// included, is dropped before overlapping lines are ranked, though it has more touches,
    /// while a small line reaching beyond that band stays, as support and mirrored as
    /// resistance. Small lines alone keep all three, as they do while the large line's second
    /// pivot is unconfirmed.
    #[test]
    fn auto_trend_lines_drop_small_bases_inside_large_bands_before_ranking() {
        use InputValue::Choice;
        let small = [
            (0, (40, 99.0), (122, 99.0 + 0.5 * 82.0 / 60.0), false),
            (0, (100, 99.5), (121, 99.5 + 0.7 * 21.0 / 12.0), false),
            (0, (112, 100.2), (120, 98.6), false),
        ];
        let both = [
            (0, (40, 99.0), (120, 98.6), true),
            (0, (100, 99.5), (121, 99.5 + 0.7 * 21.0 / 12.0), false),
        ];
        // The low at 100 lies on the edge of the large support's band, then a millionth beyond.
        let mut edge = B.to_vec();
        edge[4].1 = 100.625;
        edge[8].1 = 99.5;
        edge[9].1 = 99.5;
        let mut beyond = edge.clone();
        beyond[4].1 = 100.625001;
        // Stretching the large base from 40..120 to 40..200 puts the small endpoint at 180
        // 1.0625 above it, outside the band, so the three small lines remain eligible.
        let mut gapped_edge = path(&edge);
        let gap_time = gapped_edge[40].time;
        gapped_edge.splice(41..41, (0..80).map(|_| Bar::whitespace(gap_time)));
        for (k, bar) in gapped_edge.iter_mut().enumerate() {
            bar.time = chrono::DateTime::from_timestamp(k as i64 * 60, 0).unwrap();
        }
        let mirrored: Vec<_> = B.iter().map(|&(k, price)| (k, 220.0 - price)).collect();
        let rows = [
            ("B both", path(B), vec![], 0, both.to_vec()),
            (
                "B small",
                path(B),
                vec![("line_size", Choice(0))],
                0,
                small.to_vec(),
            ),
            (
                "B large",
                path(B),
                vec![("line_size", Choice(1))],
                0,
                both[..1].to_vec(),
            ),
            (
                "B mirrored",
                path(&mirrored),
                vec![],
                1,
                vec![
                    (1, (40, 121.0), (120, 121.4), true),
                    (1, (100, 120.5), (121, 120.5 - 0.7 * 21.0 / 12.0), false),
                ],
            ),
            (
                "band edge",
                path(&edge),
                vec![],
                0,
                vec![
                    (0, (40, 99.0), (120, 98.5), true),
                    (0, (100, 99.625), (121, 99.625 + 0.575 * 21.0 / 12.0), false),
                ],
            ),
            (
                "beyond the band edge",
                path(&beyond),
                vec![],
                0,
                vec![
                    (0, (40, 99.0), (122, 99.0 + 0.625001 * 82.0 / 60.0), false),
                    (
                        0,
                        (100, 99.625001),
                        (121, 99.625001 + 0.574999 * 21.0 / 12.0),
                        false,
                    ),
                    (0, (112, 100.2), (120, 98.5), false),
                ],
            ),
            (
                "gap moves the small base outside the large band",
                gapped_edge,
                vec![],
                0,
                vec![
                    (0, (40, 99.0), (202, 99.0 + 0.625 * 162.0 / 140.0), false),
                    (0, (180, 99.625), (201, 100.63125), false),
                    (0, (192, 100.2), (200, 98.5), false),
                ],
            ),
        ];
        for (label, bars, inputs, plot, expected) in rows {
            let mut study = IndicatorFactory::new().create("Auto Trend Line").unwrap();
            for (id, value) in inputs {
                study.set_input(id, value).unwrap();
            }
            study.calculate(&bars);
            check_lines(study.as_ref(), &expected, label, Some(plot));
        }
        // The 25th bar after the low at 120, bar 145, makes it a large pivot.
        let b = path(B);
        let mut study = AutoTrendLines::new();
        let steps = [
            (145, 0, &small[..]),
            (146, 145, &both[..]),
            (145, 145, &small[..]),
        ];
        for (len, from, expected) in steps {
            study.update(&b[..len], from);
            check_lines(&study, expected, &format!("B {len} bars"), Some(0));
        }
    }
}
