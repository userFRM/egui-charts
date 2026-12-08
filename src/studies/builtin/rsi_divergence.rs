//! RSI Divergence Indicator.
//!
//! The RSI with the divergences between its swings and the price's: a regular divergence,
//! where price makes a new extreme the RSI does not confirm, warns of a reversal; a hidden
//! divergence, where the RSI makes the new extreme, of a continuation.
//!
//! # Rule
//!
//! The RSI is Wilder's RSI of the chosen source, Close by default ([`RSI`](super::RSI)). Its pivots
//! use `left` and `right` bars on each side as in
//! [`PivotPointsHighLow`](super::PivotPointsHighLow), so a pivot is known `right` bars later.
//! Pivots compare the bars' highs and lows whatever the source. Each pivot low is compared with
//! the previous pivot low `q` when `min_range <= p - q - 1 <= max_range` bars lie between them:
//!
//! ```text
//! Regular bullish: RSI[p] > RSI[q] and low[p] < low[q]
//! Hidden bullish:  RSI[p] < RSI[q] and low[p] > low[q]
//! Regular bearish: RSI[p] < RSI[q] and high[p] > high[q]   (pivot highs)
//! Hidden bearish:  RSI[p] > RSI[q] and high[p] < high[q]   (pivot highs)
//! ```
//!
//! Each divergence is a segment of the RSI from `q` to `p`, the values interpolated so that
//! the line joins the two pivots, and a "Bull", "H Bull", "Bear" or "H Bear" mark at the RSI
//! of `p`. Hidden divergences are off by default. The defaults are an RSI of 14, 5 bars on
//! each side of a pivot and 5 to 60 bars between pivots.
//!
//! Values read in the chart symbol's price format unless a precision is chosen, and only the RSI
//! shows its latest value on the price scale.
//!
//! # Alerts
//!
//! Conditions 0 to 3, Regular bullish divergence, Hidden bullish divergence, Regular bearish
//! divergence and Hidden bearish divergence, hold on the bar that confirms a divergence of their
//! kind, the `right`th usable bar after its mark, and never while that kind's Plot input is off.
//!
//! # Example
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..120).map(|i| { let p = 100.0 + (i as f64 * 0.2).sin() * (5.0 + i as f64 * 0.05); egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p, 1_000.0) }).collect();
//! use egui_charts::studies::{Indicator, RsiDivergence};
//!
//! let mut divergence = RsiDivergence::default();
//! divergence.calculate(&bars);
//! // Each "Bull" mark sits on the RSI at the second pivot of a regular bullish divergence.
//! for bar in 0..bars.len() {
//!     if let Some(text) = divergence.plot_text(5, bar) {
//!         assert_eq!(text, "Bull");
//!         assert_eq!(divergence.values().value(5, bar), divergence.values().value(0, bar));
//!     }
//! }
//! ```

use super::rsi::State as RsiState;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// RSI values closer than this are equal: the RSI is the same number whenever the averages
/// scale together, as on a flat bar, but rounds to neighbouring floats.
const RSI_TIE: f64 = 1e-9;

/// Text of the marks of the regular bullish, hidden bullish, regular bearish and hidden bearish
/// divergence.
pub(super) const MARKS: [&str; 4] = ["Bull", "H Bull", "Bear", "H Bear"];

/// RSI Divergence Indicator: the RSI with regular and hidden divergences against price.
#[derive(Clone, Debug)]
pub struct RsiDivergence {
    period: usize,
    left: usize,
    right: usize,
    min_range: usize,
    max_range: usize,
    bullish: bool,
    hidden_bullish: bool,
    bearish: bool,
    hidden_bearish: bool,
    values: IndicatorValues,
    stepper: Stepper<State>,
    undo: Confirmed,
    /// Confirming source bars and condition indices, sorted by bar then condition.
    confirmations: Vec<(usize, usize)>,
    /// The colour of each plot, in the order of `line_names`.
    plot_colors: [Color32; 9],
    fill_color: Color32,
    visible: bool,
}

#[derive(Clone, Copy, Debug)]
struct Pivot {
    source: usize,
    position: usize,
    rsi: f64,
    high: f64,
    low: f64,
}

#[derive(Clone, Debug, Default)]
struct State {
    source: usize,
    rsi: RsiState,
    pivots: Pivots,
}

/// The pivots a divergence search compares and the outputs it draws each divergence on.
pub(super) struct Search {
    left: usize,
    right: usize,
    min_range: usize,
    max_range: usize,
    /// The segment and mark outputs of the regular bullish, hidden bullish, regular bearish and
    /// hidden bearish divergence, `None` for one that is not shown.
    lines: [Option<(usize, usize)>; 4],
}

impl Search {
    /// The regular divergences between the default pivots: the bullish and bearish segments on
    /// outputs `first` and `first + 1`, their marks on the two outputs after.
    pub(super) fn regular(first: usize) -> Self {
        let RsiDivergence {
            left,
            right,
            min_range,
            max_range,
            ..
        } = RsiDivergence::default();
        Self {
            left,
            right,
            min_range,
            max_range,
            lines: [
                Some((first, first + 2)),
                None,
                Some((first + 1, first + 3)),
                None,
            ],
        }
    }
}

/// The bars a divergence search still compares and the last pivot low and high. A study keeps
/// it in its checkpointed state.
#[derive(Clone, Debug, Default)]
pub(super) struct Pivots {
    position: usize,
    window: std::collections::VecDeque<Pivot>,
    previous: [Option<Pivot>; 2],
}

/// A divergence found on bar `confirming`: its segment over `sources`, from one pivot's RSI to
/// the other's, and its mark on the last of them.
pub(super) struct Segment {
    pub(super) lines: (usize, usize),
    sources: Vec<usize>,
    from: f64,
    to: f64,
    pub(super) confirming: usize,
}

impl Pivots {
    /// Adds bar `source`, whose prices are finite and whose RSI is NaN until it has a value, and
    /// pushes the divergences that bar confirms onto `found`. A bar with a missing price is not
    /// added, so it takes no place between pivots.
    pub(super) fn next(
        &mut self,
        search: &Search,
        source: usize,
        rsi: f64,
        high: f64,
        low: f64,
        found: &mut Vec<Segment>,
    ) {
        let keep = search
            .left
            .max(search.max_range.saturating_add(1))
            .saturating_add(search.right)
            .saturating_add(1);
        self.window.push_back(Pivot {
            source,
            position: self.position,
            rsi,
            high,
            low,
        });
        self.position += 1;
        if self.window.len() > keep {
            self.window.pop_front();
        }
        let Some(at) = self
            .window
            .len()
            .checked_sub(search.right.saturating_add(1))
            .filter(|&at| at >= search.left)
        else {
            return;
        };
        let p = self.window[at];
        let mut window = self.window.range(at - search.left..);
        if !window.all(|pivot| pivot.rsi.is_finite()) {
            return;
        }
        for high in [false, true] {
            let before = self.window.range(at - search.left..at).all(|v| {
                if high {
                    v.rsi <= p.rsi + RSI_TIE
                } else {
                    v.rsi >= p.rsi - RSI_TIE
                }
            });
            let after = self.window.range(at + 1..).all(|v| {
                if high {
                    v.rsi < p.rsi - RSI_TIE
                } else {
                    v.rsi > p.rsi + RSI_TIE
                }
            });
            if !(before && after) {
                continue;
            }
            let previous = self.previous[usize::from(high)].replace(p);
            let Some(q) = previous else {
                continue;
            };
            if !(search.min_range..=search.max_range).contains(&(p.position - q.position - 1)) {
                continue;
            }
            let divergences = if high {
                [(2, false, true), (3, true, false)]
            } else {
                [(0, true, false), (1, false, true)]
            };
            for (kind, rsi_rises, price_rises) in divergences {
                let Some(lines) = search.lines[kind] else {
                    continue;
                };
                // Prices compare exactly, so the rule holds at any price scale.
                let moved = |rises: bool, from: f64, to: f64, tie: f64| {
                    if rises {
                        to > from + tie
                    } else {
                        to < from - tie
                    }
                };
                let price = |pivot: Pivot| if high { pivot.high } else { pivot.low };
                if moved(rsi_rises, q.rsi, p.rsi, RSI_TIE)
                    && moved(price_rises, price(q), price(p), 0.0)
                {
                    found.push(Segment {
                        lines,
                        sources: self
                            .window
                            .iter()
                            .filter(|v| (q.position..=p.position).contains(&v.position))
                            .map(|v| v.source)
                            .collect(),
                        from: q.rsi,
                        to: p.rsi,
                        confirming: source,
                    });
                }
            }
        }
    }
}

/// What the divergences confirmed on the last bar replaced. A study keeps it beside its values,
/// so that a correction of that bar can withdraw them.
#[derive(Clone, Debug, Default)]
pub(super) struct Confirmed(Vec<(usize, usize, f64)>);

impl Confirmed {
    /// Readies `values` for an update from bar `from` of `len`: a last bar about to be
    /// recalculated gives back what its divergences replaced. `false` when no bar changed, where
    /// the update must do nothing so that a later correction can still withdraw them.
    pub(super) fn begin(&mut self, values: &mut IndicatorValues, len: usize, from: usize) -> bool {
        let old = values.len();
        if old > 0 && from == old && len == old {
            return false;
        }
        if old > 0 && from == old - 1 && len >= old {
            // A developing confirmation can be withdrawn, restoring the earlier segment it replaced.
            for &(line, bar, value) in &self.0 {
                values.set_value(line, bar, value);
            }
        }
        self.0.clear();
        true
    }

    /// Draws `found` on `values` of `len` bars, each segment interpolated so that the line joins
    /// its two pivots.
    pub(super) fn draw(&mut self, values: &mut IndicatorValues, found: Vec<Segment>, len: usize) {
        for segment in found {
            let mut set = |line: usize, bar: usize, value: f64| {
                if segment.confirming + 1 == len {
                    self.0
                        .push((line, bar, values.value(line, bar).unwrap_or(f64::NAN)));
                }
                values.set_value(line, bar, value);
            };
            let (line, mark) = segment.lines;
            let last = segment.sources.len() - 1;
            for (position, &bar) in segment.sources.iter().enumerate() {
                let t = position as f64 / last as f64;
                set(line, bar, segment.from + (segment.to - segment.from) * t);
            }
            set(mark, segment.sources[last], segment.to);
        }
    }
}

impl RsiDivergence {
    /// RSI of `period`, pivots with `left` and `right` bars on each side, lengths raised to
    /// at least 1, and `min_range` to `max_range` bars between two pivots compared.
    pub fn new(
        period: usize,
        left: usize,
        right: usize,
        min_range: usize,
        max_range: usize,
    ) -> Self {
        let (green, red) = (palette::GREEN, palette::RED);
        // Hidden divergences are drawn at a fifth of the opacity.
        let hidden = |c: Color32| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 51);
        Self {
            period: period.max(1),
            left: left.max(1),
            right: right.max(1),
            min_range,
            max_range,
            bullish: true,
            hidden_bullish: false,
            bearish: true,
            hidden_bearish: false,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            undo: Confirmed::default(),
            confirmations: Vec::new(),
            plot_colors: [
                palette::BLUE,
                green,
                hidden(green),
                red,
                hidden(red),
                green,
                green,
                red,
                red,
            ],
            fill_color: palette::LIGHT_BLUE.gamma_multiply_u8(26),
            visible: true,
        }
    }

    /// Which divergences to show: regular bullish, hidden bullish, regular bearish and hidden
    /// bearish.
    pub fn with_divergences(
        mut self,
        bullish: bool,
        hidden_bullish: bool,
        bearish: bool,
        hidden_bearish: bool,
    ) -> Self {
        (
            self.bullish,
            self.hidden_bullish,
            self.bearish,
            self.hidden_bearish,
        ) = (bullish, hidden_bullish, bearish, hidden_bearish);
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for RsiDivergence {
    fn default() -> Self {
        Self::new(14, 5, 5, 5, 60)
    }
}

impl Indicator for RsiDivergence {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    /// Replace the close alone so divergence comparisons keep the original highs and lows.
    fn update_source(&mut self, data: &[Bar], from: usize, source: &[f64]) {
        let bars: Vec<_> = data
            .iter()
            .enumerate()
            .map(|(at, bar)| Bar {
                close: source.get(at).copied().unwrap_or(f64::NAN),
                ..bar.clone()
            })
            .collect();
        self.update(&bars, from);
    }

    fn level_style(&self, _value: f64) -> crate::model::LineStyle {
        crate::model::LineStyle::Dotted
    }

    fn level_fill_color(&self) -> Color32 {
        self.fill_color
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("RSI period", 1, usize::MAX),
        right: length("Pivot lookback right", 1, usize::MAX),
        left: length("Pivot lookback left", 1, usize::MAX),
        max_range: length("Max of lookback range", 0, usize::MAX),
        min_range: length("Min of lookback range", 0, usize::MAX),
        bullish: toggle("Plot bullish"),
        hidden_bullish: toggle("Plot hidden bullish"),
        bearish: toggle("Plot bearish"),
        hidden_bearish: toggle("Plot hidden bearish")
    ; {});

    fn name(&self) -> &str {
        "RSI Divergence Indicator"
    }

    fn desc(&self) -> &str {
        "RSI Divergence Indicator - Regular and hidden divergences between RSI and price swings"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let old = self.values.len();
        if !self.undo.begin(&mut self.values, data.len(), from) {
            return;
        }
        // The bar the stepper resumes from: confirmations from it on are found again.
        let start = if old > 0 && from >= old - 1 && data.len() >= old {
            from.min(old)
        } else {
            0
        };
        let kept = self.confirmations.partition_point(|&(bar, _)| bar < start);
        self.confirmations.truncate(kept);
        let search = Search {
            left: self.left,
            right: self.right,
            min_range: self.min_range,
            max_range: self.max_range,
            lines: [
                self.bullish.then_some((1, 5)),
                self.hidden_bullish.then_some((2, 6)),
                self.bearish.then_some((3, 7)),
                self.hidden_bearish.then_some((4, 8)),
            ],
        };
        let mut found = Vec::new();
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let source = state.source;
                state.source += 1;
                if ![bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
                    return IndicatorValue::None;
                }
                let rsi = match state.rsi.next(bar, self.period) {
                    IndicatorValue::Single(value) if value.is_finite() => value,
                    _ => f64::NAN,
                };
                state
                    .pivots
                    .next(&search, source, rsi, bar.high, bar.low, &mut found);
                let mut row = vec![f64::NAN; 9];
                row[0] = rsi;
                IndicatorValue::Multiple(row)
            });
        // Found in bar order, each bar's kinds in order, so the list stays sorted.
        self.confirmations.extend(
            found
                .iter()
                .map(|segment| (segment.confirming, segment.lines.0 - 1)),
        );
        self.undo.draw(&mut self.values, found, data.len());
    }

    fn is_incremental(&self) -> bool {
        true
    }

    /// The four kinds of divergence on their confirming bars, in a fixed order.
    fn alert_conditions(&self) -> Vec<String> {
        [
            "Regular bullish divergence",
            "Hidden bullish divergence",
            "Regular bearish divergence",
            "Hidden bearish divergence",
        ]
        .map(str::to_owned)
        .into()
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let enabled = [
            self.bullish,
            self.hidden_bullish,
            self.bearish,
            self.hidden_bearish,
        ]
        .get(condition)
        .copied()?;
        self.values.value(0, bar)?;
        Some(enabled && self.confirmations.binary_search(&(bar, condition)).is_ok())
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        use crate::studies::PlotType::{Line, LineWithBreaks, TriangleDown, TriangleUp};
        // A table like the colours: a `match` on the line crashed the optimiser of the compiler
        // the performance job pins once inlined into `settings`. Each divergence is a segment
        // between two pivots, missing elsewhere.
        let plot_types = [
            Line,
            LineWithBreaks,
            LineWithBreaks,
            LineWithBreaks,
            LineWithBreaks,
            TriangleUp,
            TriangleUp,
            TriangleDown,
            TriangleDown,
        ];
        let line = line.min(8);
        crate::studies::PlotStyle {
            color: self.plot_colors[line],
            width: 2.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: plot_types[line],
            visible: true,
        }
    }

    fn plot_label_colors(&self, line: usize) -> Option<(Color32, Color32)> {
        (line >= 5).then_some((self.plot_colors[line.min(8)], Color32::WHITE))
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        let mark = MARKS.get(line.checked_sub(5)?)?;
        self.values.value(line, bar).map(|_| mark.to_string())
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    /// The colour of each of the nine plots in turn, then the band between the levels.
    fn colors(&self) -> Vec<Color32> {
        let mut colors = self.plot_colors.to_vec();
        colors.push(self.fill_color);
        colors
    }

    /// Each colour recolours the plot in its place, and a tenth the band between the levels,
    /// which a list without one gives the RSI's colour at a low opacity.
    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (slot, color) in self.plot_colors.iter_mut().zip(&colors) {
            *slot = *color;
        }
        if !colors.is_empty() {
            self.fill_color = colors.get(9).copied().unwrap_or_else(|| {
                let rsi = self.plot_colors[0];
                Color32::from_rgba_unmultiplied(rsi.r(), rsi.g(), rsi.b(), 16)
            });
        }
    }

    fn pane(&self) -> crate::studies::StudyPane {
        let gray = palette::GRAY;
        crate::studies::StudyPane {
            height: Some(138.0),
            range: Some((0.0, 100.0)),
            levels: vec![
                (70.0, gray, "Overbought"),
                (50.0, gray, "Middle"),
                (30.0, gray, "Oversold"),
            ],
            fill_between_levels: true,
        }
    }

    fn is_overlay(&self) -> bool {
        false
    }

    /// Readings follow the chart symbol's price format unless the Style tab chooses a precision.
    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    /// Only the RSI shows its latest value on the price scale; the divergence segments and their
    /// marks stay in the pane.
    fn plot_tagged(&self, line: usize) -> bool {
        line == 0
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        [
            "RSI",
            "Regular Bullish",
            "Hidden Bullish",
            "Regular Bearish",
            "Hidden Bearish",
            "Regular Bullish Label",
            "Hidden Bullish Label",
            "Regular Bearish Label",
            "Hidden Bearish Label",
        ]
        .map(String::from)
        .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::StudyTemplate;

    /// Saved while the study held one colour per kind of divergence, with Hidden Bullish styled
    /// gold and the Regular Bearish Label brown, apart from their kind.
    const SAVED: &str = r#"{"name":"RSI Divergence Indicator","inputs":[["period",{"Length":14}],["right",{"Length":5}],["left",{"Length":5}],["max_range",{"Length":60}],["min_range",{"Length":5}],["bullish",{"Toggle":true}],["hidden_bullish",{"Toggle":false}],["bearish",{"Toggle":true}],["hidden_bearish",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.RsiDivergence.html","plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[255,215,0,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[48,11,14,51],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[165,42,42,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[3,15,25,26],"untagged_plots":[0,1,2,3,4,5,6,7,8],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;

    /// Closes step by one about 11, every high 20 and low 0 but a high of 19 on bar 6 and a low
    /// of -1 on bar 7, so an RSI of 2 is 50, 75, 37.5, 68.75, 84.375, 42.1875 and 71.09375 from
    /// bar 2. With one bar on each side of a pivot, pivot highs 3 and 6 make a hidden bearish
    /// divergence, its RSI rising from 75 to 84.375 as the high falls, marked on 6 and confirmed
    /// on 7; pivot lows 4 and 7 a regular bullish one, from 37.5 to 42.1875 as the low falls,
    /// marked on 7 and confirmed on 8. Reflected about 11, the RSI is 100 less each value, the
    /// highs and lows trade places and the two become hidden bullish on 7 and regular bearish on 8.
    /// `gap` inserts a bar with that close before bar 7, which is not a usable bar.
    fn swings(reflect: bool, gap: Option<f64>) -> Vec<Bar> {
        let closes = [10.0, 11.0, 10.0, 11.0, 10.0, 11.0, 12.0, 11.0, 12.0];
        let mut bars: Vec<_> = closes
            .iter()
            .enumerate()
            .map(|(at, &close)| {
                let high = if at == 6 { 19.0 } else { 20.0 };
                let low = if at == 7 { -1.0 } else { 0.0 };
                let (close, high, low) = if reflect {
                    (22.0 - close, 22.0 - low, 22.0 - high)
                } else {
                    (close, high, low)
                };
                let time = chrono::DateTime::from_timestamp(at as i64 * 60, 0).unwrap();
                Bar::new(time, close, high, low, close, 1.0)
            })
            .collect();
        if let Some(close) = gap {
            let bar = Bar {
                close,
                ..bars[6].clone()
            };
            bars.insert(7, bar);
        }
        bars
    }

    /// Each kind of divergence holds on the bar that confirms it, the usable bar after its mark,
    /// only while its Plot input is on, and as a live bar confirms, withdraws and confirms it
    /// again or a correction removes its pivot.
    #[test]
    fn divergence_alerts_follow_confirming_bars_and_their_inputs() {
        use crate::studies::InputValue;
        let names = [
            "Regular bullish divergence",
            "Hidden bullish divergence",
            "Regular bearish divergence",
            "Hidden bearish divergence",
        ];
        let toggles = ["bullish", "hidden_bullish", "bearish", "hidden_bearish"];
        let holds = |study: &RsiDivergence, len: usize| -> [Vec<usize>; 4] {
            std::array::from_fn(|condition| {
                (0..len)
                    .filter(|&bar| study.alert_condition(condition, bar) == Some(true))
                    .collect()
            })
        };
        let study = |on: [bool; 4]| {
            RsiDivergence::new(2, 1, 1, 1, 2).with_divergences(on[0], on[1], on[2], on[3])
        };
        // The confirming bars of each kind, in the order of the conditions.
        type Kinds = [&'static [usize]; 4];
        // An unusable bar between the pivot at 6 and the bar after it moves both confirmations a
        // bar further from their marks.
        let rows: [(bool, Option<f64>, Kinds); 4] = [
            (false, None, [&[8], &[], &[], &[7]]),
            (true, None, [&[], &[7], &[8], &[]]),
            (false, Some(f64::NAN), [&[9], &[], &[], &[8]]),
            (true, Some(f64::INFINITY), [&[], &[8], &[9], &[]]),
        ];
        for (reflect, gap, expected) in rows {
            let bars = swings(reflect, gap);
            let len = bars.len();
            let row = format!("reflected {reflect}, gap {gap:?}");
            for mask in 0..16 {
                let on = std::array::from_fn(|kind| mask & (1 << kind) != 0);
                let mut divergence = study(on);
                divergence.calculate(&bars);
                assert_eq!(divergence.alert_conditions(), names, "{row}");
                let shown: [Vec<usize>; 4] = std::array::from_fn(|kind| {
                    if on[kind] {
                        expected[kind].to_vec()
                    } else {
                        Vec::new()
                    }
                });
                assert_eq!(holds(&divergence, len), shown, "{row}, inputs {on:?}");
            }
            let mut full = study([true; 4]);
            full.calculate(&bars);
            assert_eq!(full.alert_condition(0, 1), None, "{row}: warm-up");
            assert_eq!(full.alert_condition(0, len), None, "{row}");
            assert_eq!(full.alert_condition(4, len - 1), None, "{row}");
            assert_eq!(full.alert_condition(0, 2), Some(false), "{row}");
            if gap.is_some() {
                assert_eq!(full.alert_condition(0, 7), None, "{row}: unusable bar");
            }
            // Switching a kind off withdraws its alerts before the study recalculates.
            let mut off = full.clone();
            for toggle in toggles {
                off.set_input(toggle, InputValue::Toggle(false)).unwrap();
            }
            assert_eq!(holds(&off, len), <[Vec<usize>; 4]>::default(), "{row}");
            // Bar by bar, each bar arriving and then corrected to itself, as a live bar is.
            let mut live = study([true; 4]);
            for end in 1..=len {
                live.update(&bars[..end], end - 1);
                live.update(&bars[..end], end - 1);
                let clipped = expected.map(|confirmed| {
                    let early = confirmed.iter().filter(|&&bar| bar < end);
                    early.copied().collect::<Vec<_>>()
                });
                assert_eq!(holds(&live, end), clipped, "{row}, {end} bars");
            }
        }

        let bars = swings(false, None);
        let mut study = study([true; 4]);
        study.calculate(&bars);
        // A close of 10 on the last bar lowers its RSI to 21.09375, below the pivot low's at 7,
        // and withdraws the regular bullish divergence, which the close of 12 brings back.
        let mut lower = bars.clone();
        lower[8].close = 10.0;
        study.update(&lower, 8);
        assert_eq!(holds(&study, 9), [vec![], vec![], vec![], vec![7]]);
        assert_eq!(study.plot_text(5, 7), None);
        study.update(&bars, 8);
        assert_eq!(holds(&study, 9), [vec![8], vec![], vec![], vec![7]]);
        assert_eq!(study.plot_text(5, 7).as_deref(), Some("Bull"));
        // A high of 20 on bar 6 leaves pivot highs 3 and 6 level: no hidden bearish divergence.
        let mut level = bars.clone();
        level[6].high = 20.0;
        study.update(&level, 6);
        assert_eq!(holds(&study, 9), [vec![8], vec![], vec![], vec![]]);
        assert_eq!(study.plot_text(8, 6), None);
    }

    /// Selecting a source changes only the RSI prices; divergence comparisons keep the wicks.
    #[test]
    fn the_source_replaces_the_close_and_pivots_keep_the_wicks() {
        use crate::model::PriceSource;
        use crate::studies::{ConfiguredStudy, InputValue, StudySource};
        let bars: Vec<_> = (0..240)
            .map(|i| {
                let p = 100.0 + (i as f64 * 0.2).sin() * (5.0 + i as f64 * 0.05);
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    p - 0.4,
                    p + 1.0 + (i / 30 % 2) as f64 * 8.0,
                    p - 2.0 - (i / 30 % 3) as f64 * 8.0,
                    p,
                    1000.0,
                )
            })
            .collect();
        let mut raw = RsiDivergence::default();
        raw.calculate(&bars);
        assert!(
            (0..bars.len())
                .any(|bar| raw.plot_text(5, bar).is_some() || raw.plot_text(7, bar).is_some())
        );
        let mut configured = ConfiguredStudy::new(Box::new(RsiDivergence::default()));
        let input = configured
            .inputs()
            .into_iter()
            .find(|input| input.id == "source")
            .unwrap();
        let close = InputValue::Source(StudySource::Price(PriceSource::Close));
        assert_eq!(input.value, close);
        assert_eq!(input.default, close);
        configured.calculate(&bars);
        assert_eq!(
            format!("{:?}", configured.values()),
            format!("{:?}", raw.values())
        );
        configured
            .set_input(
                "source",
                InputValue::Source(StudySource::Price(PriceSource::Open)),
            )
            .unwrap();
        configured.calculate(&bars);
        let sourced: Vec<_> = bars
            .iter()
            .map(|bar| Bar {
                close: bar.open,
                ..bar.clone()
            })
            .collect();
        raw.calculate(&sourced);
        assert_eq!(
            format!("{:?}", configured.values()),
            format!("{:?}", raw.values())
        );
        // The varying wicks make replacing every price with the source observably wrong.
        let expected = format!("{:?}", raw.values());
        let flattened: Vec<_> = sourced
            .iter()
            .map(|bar| Bar {
                high: bar.close,
                low: bar.close,
                ..bar.clone()
            })
            .collect();
        raw.calculate(&flattened);
        assert_ne!(format!("{:?}", raw.values()), expected);
    }

    /// A colour list names each of the nine plots in turn, so a saved study restores as it was
    /// saved, and recolouring the RSI line, or Hidden Bullish through its own colour, leaves every
    /// other plot the colour it had and never reads the level fill as a plot colour. Its saved
    /// Plot inputs decide which divergences alert.
    #[test]
    fn a_colour_list_names_each_plot_in_turn() {
        let restored = || {
            serde_json::from_str::<StudyTemplate>(SAVED)
                .unwrap()
                .create()
                .unwrap()
        };
        let plots = |study: &dyn Indicator| -> Vec<Color32> {
            (0..9).map(|line| study.plot_style(line).color).collect()
        };
        assert_eq!(
            restored()
                .inputs()
                .iter()
                .find(|input| input.id == "source")
                .map(|input| &input.value),
            Some(&crate::studies::InputValue::Source(
                crate::studies::StudySource::Price(crate::model::PriceSource::Close)
            ))
        );
        let (green, red) = (palette::GREEN, palette::RED);
        let saved_plots = [
            palette::BLUE,
            green,
            Color32::GOLD,
            red,
            Color32::from_rgba_unmultiplied(242, 54, 69, 51),
            green,
            green,
            Color32::BROWN,
            red,
        ];
        assert_eq!(plots(restored().as_ref()), saved_plots);
        // Its saved inputs keep the hidden divergences off, so only the regular ones alert.
        let mut study = restored();
        for (id, length) in [
            ("period", 2),
            ("right", 1),
            ("left", 1),
            ("max_range", 2),
            ("min_range", 1),
        ] {
            study
                .set_input(id, crate::studies::InputValue::Length(length))
                .unwrap();
        }
        let bars = swings(false, None);
        study.calculate(&bars);
        let holds = |condition| -> Vec<usize> {
            (0..bars.len())
                .filter(|&bar| study.alert_condition(condition, bar) == Some(true))
                .collect()
        };
        assert_eq!(study.alert_conditions().len(), 4);
        assert_eq!([0, 1, 2, 3].map(holds), [vec![8], vec![], vec![], vec![]]);
        // The RSI line recoloured by a list of one colour, and Hidden Bullish by its own.
        type Recolour = fn(&mut dyn Indicator, Color32);
        let rows: [(Recolour, usize); 2] = [
            (|study, color| study.set_colors(vec![color]), 0),
            (|study, color| study.set_color(2, color), 2),
        ];
        for (recolour, line) in rows {
            let mut study = restored();
            recolour(study.as_mut(), Color32::WHITE);
            let mut expected = saved_plots;
            expected[line] = Color32::WHITE;
            assert_eq!(plots(study.as_ref()), expected, "recoloured plot {line}");
        }
    }

    /// A new study reads in the symbol's decimals unless a precision is chosen and shows only
    /// the RSI on the price scale, while one saved before keeps its two decimals and no values on
    /// the scale.
    #[test]
    fn new_studies_read_symbol_decimals_and_tag_the_rsi_while_saves_keep_theirs() {
        use crate::model::Instrument;
        use crate::studies::ConfiguredStudy;
        let mut study = ConfiguredStudy::new(Box::new(RsiDivergence::default()));
        for (tick, precision, want) in [
            (None, None, "55.12"),
            (Some(0.0001), None, "55.1235"),
            (Some(1.0), None, "55"),
            (Some(0.0001), Some(1), "55.1"),
        ] {
            let instrument = tick.map(|tick| Instrument::new("T").with_tick_size(tick));
            study.set_instrument(instrument.as_ref());
            let mut settings = study.settings();
            settings.precision = precision;
            study.apply_settings(&[], settings).unwrap();
            assert_eq!(
                study.format_value(55.123456),
                want,
                "{tick:?}, {precision:?}"
            );
        }
        let tagged = |study: &dyn Indicator| -> Vec<usize> {
            (0..9).filter(|&line| study.plot_tagged(line)).collect()
        };
        assert_eq!(tagged(&study), [0]);
        let mut saved = serde_json::from_str::<StudyTemplate>(SAVED)
            .unwrap()
            .create()
            .unwrap();
        saved.set_instrument(Some(&Instrument::new("T").with_tick_size(0.0001)));
        assert_eq!(saved.format_value(55.123456), "55.12");
        assert_eq!(tagged(saved.as_ref()), Vec::<usize>::new());
    }
}
