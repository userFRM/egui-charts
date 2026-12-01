//! Rising and falling wedges.
//!
//! Detects two converging trendlines through confirmed swing pivots, and confirms the wedge when
//! the close leaves it on the side the pattern points to.
//!
//! # Rule
//!
//! Swing pivots are confirmed `right` bars after their bar and alternate between highs and lows
//! (see [`PivotPointsHighLow`](super::PivotPointsHighLow)). Whenever the swings change, the latest
//! `touches` pivot highs and `touches` pivot lows form a candidate when:
//!
//! ```text
//! Rising:   highs rise, lows rise, both lines slope up, the lower line more steeply
//! Falling:  highs fall, lows fall, both lines slope down, the upper line more steeply
//! Both:     width at the last anchor <= width at the first anchor * (100 - convergence) / 100
//!           and the anchors span at most max_bars bars
//! ```
//!
//! The upper line joins the first and last pivot high and the lower line the first and last pivot
//! low; every pivot between them must keep the direction, which is how touches are counted. A
//! candidate is developing: its lines are output on every bar from the bar it is found until it
//! is confirmed, replaced or ends. The wedge is confirmed on the first bar that closes below the
//! lower line of a rising wedge or above the upper line of a falling one. It ends without
//! confirmation when the close leaves it on the other side, when the lines meet, or after
//! `max_bars` bars from the first anchor. A confirmed wedge consumes its pivots, so the next
//! candidate needs new ones.
//!
//! The outputs are the developing upper and lower lines and, on the confirmation bar only, the
//! price of the line the close broke. The legend reads the two lines; the breakout value only
//! places its mark, so the legend omits it and the price scale starts without its tag. The table
//! lists the developing wedge and the last `history` confirmed ones with the times of their
//! anchors and confirmation. With `drawings`, their boundaries span the first pivot through the
//! latest usable bar or the breakout, retaining the same confirmed history as the table. Breakout
//! marks carry the wedge's name. Turning off Draw wedge and name keeps the post-discovery lines
//! and unnamed marks of older saves. Numerical outputs remain causal in either presentation.
//! Bars with a non-finite high, low or close are skipped. The defaults are 5 bars on each side of
//! a pivot, 2 touches, a convergence of 10 percent, at most 100 bars and 5 confirmed wedges.

use super::swings::{Swing, Swings};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues, StudyCell, StudyTable};
use chrono::{DateTime, Utc};
use egui::Color32;
use std::collections::VecDeque;

/// A wedge that slopes up and narrows, confirmed by a close below its lower line.
pub type RisingWedge = Wedge<true>;
/// A wedge that slopes down and narrows, confirmed by a close above its upper line.
pub type FallingWedge = Wedge<false>;

/// A rising or falling wedge found from confirmed swing pivots.
#[derive(Clone, Debug)]
pub struct Wedge<const RISING: bool> {
    left: usize,
    right: usize,
    touches: usize,
    convergence: usize,
    max_bars: usize,
    history: usize,
    draw_pattern: bool,
    values: IndicatorValues,
    stepper: Stepper<State>,
    table: StudyTable,
    colors: [Color32; 3],
    visible: bool,
    #[cfg(feature = "drawings")]
    drawings: Vec<crate::drawings::Drawing>,
    #[cfg(feature = "drawings")]
    drawing_plots: Vec<usize>,
}

/// A line through two points, by position among the usable bars.
#[derive(Clone, Copy, Debug)]
struct Line {
    from: (f64, f64),
    to: (f64, f64),
}

impl Line {
    fn at(&self, x: f64) -> f64 {
        self.from.1 + (self.to.1 - self.from.1) * (x - self.from.0) / (self.to.0 - self.from.0)
    }
}

/// The fitted boundaries and the first and last swing that define them.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    upper: Line,
    lower: Line,
    first: Swing,
    last: Swing,
}

/// A frozen wedge ending at its confirming source bar.
#[derive(Clone, Debug)]
struct Confirmed {
    candidate: Candidate,
    time: DateTime<Utc>,
    level: f64,
    #[cfg(feature = "drawings")]
    end: (usize, usize), // source index, usable-bar position
}

/// Causal calculation state; source coordinates include skipped bars.
#[derive(Clone, Debug, Default)]
struct State {
    swings: Swings,
    candidate: Option<Candidate>,
    confirmed: VecDeque<Confirmed>,
    #[cfg(feature = "drawings")]
    source_len: usize,
    #[cfg(feature = "drawings")]
    last_usable: Option<(usize, usize)>,
}

impl<const RISING: bool> Wedge<RISING> {
    /// Pivots with `left` and `right` bars on each side, `touches` pivot highs and lows per
    /// wedge, a narrowing of at least `convergence` percent, at most `max_bars` bars between the
    /// first and last anchor and the last `history` confirmed wedges listed and drawn. Lengths are
    /// raised to at least 1, touches to 2 and at most 10, convergence to at most 100 and history to
    /// at most 100. Numeric breakout values and names remain after boundaries leave that history.
    ///
    /// ```
    /// use egui_charts::studies::{FallingWedge, RisingWedge};
    /// let rising = RisingWedge::new(5, 5, 2, 10, 100, 5);
    /// let falling = FallingWedge::new(5, 5, 2, 10, 100, 5);
    /// ```
    pub fn new(
        left: usize,
        right: usize,
        touches: usize,
        convergence: usize,
        max_bars: usize,
        history: usize,
    ) -> Self {
        Self {
            left: left.max(1),
            right: right.max(1),
            touches: touches.clamp(2, 10),
            convergence: convergence.min(100),
            max_bars: max_bars.max(1),
            history: history.clamp(1, 100),
            draw_pattern: true,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            table: StudyTable {
                title: if RISING {
                    "Rising Wedge"
                } else {
                    "Falling Wedge"
                }
                .into(),
                columns: ["Wedge", "Anchors", "Confirmed"].map(String::from).to_vec(),
                rows: Vec::new(),
                ..Default::default()
            },
            colors: if RISING {
                [palette::GREEN, palette::GREEN, palette::RED]
            } else {
                [palette::RED, palette::RED, palette::GREEN]
            },
            visible: true,
            #[cfg(feature = "drawings")]
            drawings: Vec::new(),
            #[cfg(feature = "drawings")]
            drawing_plots: Vec::new(),
        }
    }

    /// The wedge the latest `touches` pivot highs and lows form, if any.
    fn detect(&self, pivots: &VecDeque<Swing>) -> Option<Candidate> {
        let used = self.touches * 2;
        let pivots = pivots.range(pivots.len().checked_sub(used)?..);
        let rises = |a: f64, b: f64| if RISING { b > a } else { b < a };
        let side = |high: bool| -> Option<Vec<Swing>> {
            let swings: Vec<_> = pivots.clone().filter(|s| s.high == high).copied().collect();
            swings
                .windows(2)
                .all(|pair| rises(pair[0].price, pair[1].price))
                .then_some(swings)
        };
        let (highs, lows) = (side(true)?, side(false)?);
        let line = |swings: &[Swing]| {
            let (a, b) = (swings[0], swings[swings.len() - 1]);
            Line {
                from: (a.position as f64, a.price),
                to: (b.position as f64, b.price),
            }
        };
        let (upper, lower) = (line(&highs), line(&lows));
        let slope = |line: Line| (line.to.1 - line.from.1) / (line.to.0 - line.from.0);
        let (upper_slope, lower_slope) = (slope(upper), slope(lower));
        let converging = if RISING {
            upper_slope > 0.0 && lower_slope > upper_slope
        } else {
            lower_slope < 0.0 && upper_slope < lower_slope
        };
        let first = *pivots.clone().next()?;
        let last = *pivots.clone().last()?;
        let (start, end) = (first.position as f64, last.position as f64);
        let (before, after) = (
            upper.at(start) - lower.at(start),
            upper.at(end) - lower.at(end),
        );
        let narrows = before > 0.0
            && after > 0.0
            && after * 100.0 <= before * (100 - self.convergence) as f64;
        (converging && narrows && last.position - first.position <= self.max_bars).then_some(
            Candidate {
                upper,
                lower,
                first,
                last,
            },
        )
    }

    #[cfg(feature = "drawings")]
    fn rebuild_drawings(&mut self, data: &[Bar]) {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};

        self.drawings.clear();
        self.drawing_plots.clear();
        if !self.draw_pattern {
            return;
        }
        let state = self.stepper.state();
        let wedges = state
            .confirmed
            .iter()
            .map(|wedge| (wedge.candidate, wedge.end))
            .chain(state.candidate.zip(state.last_usable));
        for (candidate, end) in wedges {
            let first = (candidate.first.index, candidate.first.position);
            let mut anchors = vec![first];
            let mut previous = first;
            // Only skipped runs bend a line in source coordinates; usable interiors are collinear.
            for (index, bar) in data.iter().enumerate().take(end.0 + 1).skip(first.0 + 1) {
                if [bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
                    let next = (index, previous.1 + 1);
                    if index > previous.0 + 1 {
                        anchors.extend([previous, next]);
                    }
                    previous = next;
                }
            }
            anchors.push(end);
            anchors.dedup();
            for (plot, line) in [candidate.upper, candidate.lower].into_iter().enumerate() {
                let points: Option<Vec<_>> = anchors
                    .iter()
                    .map(|&(index, position)| {
                        let x = index as f32;
                        let price = line.at(position as f64);
                        (x.is_finite() && price.is_finite()).then_some(ChartPoint::new(x, price))
                    })
                    .collect();
                let Some(points) = points else { continue };
                let style = self.plot_style(plot);
                for pair in points.windows(2) {
                    let mut drawing = Drawing::new(self.drawings.len(), DrawingToolType::TrendLine);
                    drawing.chart_points = pair.to_vec();
                    drawing.completed = true;
                    drawing.extend_left = false;
                    drawing.extend_right = false;
                    drawing.fill_color = None;
                    drawing.label = Some(self.name().to_owned());
                    drawing.color = style.color.to_srgba_unmultiplied();
                    drawing.stroke_width = style.width;
                    drawing.line_style = style.pattern;
                    self.drawings.push(drawing);
                    self.drawing_plots.push(plot);
                }
            }
        }
    }
}

/// Construct with the conventional default parameters.
impl<const RISING: bool> Default for Wedge<RISING> {
    fn default() -> Self {
        Self::new(5, 5, 2, 10, 100, 5)
    }
}

impl<const RISING: bool> Indicator for Wedge<RISING> {
    crate::studies::inputs::study_inputs!(self;
        left: length("Pivot bars left", 1, usize::MAX),
        right: length("Pivot bars right", 1, usize::MAX),
        touches: length("Touches per line", 2, 10),
        convergence: length("Minimum convergence (%)", 0, 100),
        max_bars: length("Maximum bars", 1, usize::MAX),
        history: length("Confirmed wedges listed", 1, 100),
        draw_pattern: toggle("Draw wedge and name")
    ; {});

    fn name(&self) -> &str {
        if RISING {
            "Rising Wedge"
        } else {
            "Falling Wedge"
        }
    }

    fn desc(&self) -> &str {
        if RISING {
            "Rising Wedge - Converging upward trendlines through swing pivots, confirmed by a close below the lower line"
        } else {
            "Falling Wedge - Converging downward trendlines through swing pivots, confirmed by a close above the upper line"
        }
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let capacity = self.touches * 2;
        let mut stepper = std::mem::take(&mut self.stepper);
        let mut values = std::mem::take(&mut self.values);
        stepper.run(data, from, &mut values, |state, bar| {
            #[cfg(feature = "drawings")]
            let source_index = {
                let index = state.source_len;
                state.source_len += 1;
                index
            };
            if ![bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
                state.swings.skip();
                return IndicatorValue::None;
            }
            let x = state.swings.position as f64;
            #[cfg(feature = "drawings")]
            {
                state.last_usable = Some((source_index, state.swings.position));
            }
            if state.swings.push(bar, self.left, self.right, capacity) {
                state.candidate = self.detect(&state.swings.pivots);
            }
            let mut row = [f64::NAN; 3];
            if let Some(candidate) = state.candidate {
                let (upper, lower) = (candidate.upper.at(x), candidate.lower.at(x));
                let first = candidate.first.position as f64;
                let broke = if RISING {
                    bar.close < lower
                } else {
                    bar.close > upper
                };
                let left_other_side = if RISING {
                    bar.close > upper
                } else {
                    bar.close < lower
                };
                if broke {
                    state.confirmed.push_front(Confirmed {
                        candidate,
                        time: bar.time,
                        level: if RISING { lower } else { upper },
                        #[cfg(feature = "drawings")]
                        end: (source_index, state.swings.position - 1),
                    });
                    state.confirmed.truncate(self.history);
                    row = [upper, lower, if RISING { lower } else { upper }];
                    state.candidate = None;
                    state.swings.pivots.clear();
                } else if left_other_side || upper <= lower || x - first > self.max_bars as f64 {
                    state.candidate = None;
                } else {
                    row[..2].copy_from_slice(&[upper, lower]);
                }
            }
            IndicatorValue::Multiple(row.to_vec())
        });
        let state = stepper.state();
        let time = |time: DateTime<Utc>| time.format("%Y-%m-%d %H:%M").to_string();
        let anchors =
            |first: &Swing, last: &Swing| format!("{} to {}", time(first.time), time(last.time));
        let text = |text: String| StudyCell::Text(text);
        self.table.rows = state
            .candidate
            .iter()
            .map(|c| {
                vec![
                    text("Developing".into()),
                    text(anchors(&c.first, &c.last)),
                    text("-".into()),
                ]
            })
            .chain(state.confirmed.iter().map(|c| {
                vec![
                    text(format!("Broke {:.2}", c.level)),
                    text(anchors(&c.candidate.first, &c.candidate.last)),
                    text(time(c.time)),
                ]
            }))
            .collect();
        if self.table.rows.is_empty() {
            self.table
                .rows
                .push(["No wedge", "-", "-"].map(|t| text(t.into())).to_vec());
        }
        self.stepper = stepper;
        self.values = values;
        #[cfg(feature = "drawings")]
        self.rebuild_drawings(data);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn table(&self) -> Option<&StudyTable> {
        Some(&self.table)
    }

    #[cfg(feature = "drawings")]
    fn drawings(&self) -> &[crate::drawings::Drawing] {
        &self.drawings
    }

    #[cfg(feature = "drawings")]
    fn drawings_use_plot_style(&self) -> bool {
        false
    }

    #[cfg(feature = "drawings")]
    fn drawing_plot(&self, index: usize) -> Option<usize> {
        self.drawing_plots.get(index).copied()
    }

    #[cfg(feature = "drawings")]
    fn drawing_replaces_plot(&self, line: usize) -> bool {
        self.draw_pattern && line < 2
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        (self.draw_pattern && line == 2 && self.values.value(2, bar).is_some())
            .then(|| self.name().to_owned())
    }

    fn plot_tooltip(&self, line: usize, bar: usize) -> Option<String> {
        self.plot_text(line, bar)
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: if line < 2 { 2.0 } else { 1.0 },
            pattern: crate::model::LineStyle::Solid,
            plot_type: match line {
                // A developing line exists only while its wedge does.
                0 | 1 => crate::studies::PlotType::LineWithBreaks,
                _ if RISING => crate::studies::PlotType::TriangleDown,
                _ => crate::studies::PlotType::TriangleUp,
            },
            visible: true,
        }
    }

    // A breakout's value only places its mark on the line it broke, which the legend reads.
    fn legend_lines(&self) -> Vec<usize> {
        vec![0, 1]
    }

    fn plot_tagged(&self, line: usize) -> bool {
        line < 2
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (old, new) in self.colors.iter_mut().zip(colors) {
            *old = new;
        }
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
        ["Upper Line", "Lower Line", "Confirmed Breakout"]
            .map(String::from)
            .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_bars(closes: &[f64]) -> Vec<Bar> {
        super::super::hlc_bars(&closes.iter().map(|&c| (c, c, c)).collect::<Vec<_>>())
    }

    fn lines<const RISING: bool>(wedge: &Wedge<RISING>, bars: &[Bar]) -> [Vec<Option<f64>>; 3] {
        let mut wedge = wedge.clone();
        wedge.calculate(bars);
        [0, 1, 2].map(|line| {
            (0..bars.len())
                .map(|at| wedge.values().value(line, at))
                .collect()
        })
    }

    /// One pivot on each side, two touches, by hand. Pivots: low 10 at bar 1, high 20 at 3, low 14
    /// at 5 and high 23 at 7, confirmed on bar 8. The upper line has slope 3/4 and the lower 1, so
    /// they meet and the width falls from 8.5 at bar 1 to 7 at bar 7. At bar 8 the lines are 23.75
    /// and 17, at bar 9 24.5 and 18. Bar 10 closes at 17.5 under the lower line 19: confirmed.
    /// Negated prices give the falling wedge, confirmed by a close over its upper line.
    #[test]
    fn wedges_follow_the_swing_and_breakout_rules() {
        let rising = [
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
        ];
        let (up, down) = (
            RisingWedge::new(1, 1, 2, 0, 100, 5),
            FallingWedge::new(1, 1, 2, 0, 100, 5),
        );
        let nan = None;
        let bars = flat_bars(&rising);
        assert_eq!(
            lines(&up, &bars),
            [
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(23.75),
                    Some(24.5),
                    Some(25.25)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(17.0),
                    Some(18.0),
                    Some(19.0)
                ]
                .to_vec(),
                [nan, nan, nan, nan, nan, nan, nan, nan, nan, nan, Some(19.0)].to_vec(),
            ]
        );
        let mut wedge = up.clone();
        wedge.calculate(&bars);
        let rows: Vec<_> = wedge
            .table()
            .unwrap()
            .rows
            .iter()
            .map(|row| format!("{row:?}"))
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].contains("Broke 19.00")
                && rows[0].contains("1970-01-02 00:00 to 1970-01-08 00:00")
        );
        assert!(rows[0].contains("1970-01-11 00:00"), "{}", rows[0]);
        super::super::assert_replay_matches_batch(&up, &bars);
        // The second high 19 is under the first 20, so no rising wedge forms; the falling one needs
        // falling lows, and the rising series has none.
        let ambiguous = flat_bars(&[
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 19.0, 18.0, 17.0, 16.0,
        ]);
        assert!(lines(&up, &ambiguous).iter().flatten().all(Option::is_none));
        assert!(lines(&down, &bars).iter().flatten().all(Option::is_none));
        // The mirror image is the falling wedge, its lines swapped and confirmed over the upper.
        let mirrored = flat_bars(&rising.map(|price| -price));
        assert_eq!(
            lines(&down, &mirrored),
            [
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-17.0),
                    Some(-18.0),
                    Some(-19.0)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-23.75),
                    Some(-24.5),
                    Some(-25.25)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-19.0)
                ]
                .to_vec(),
            ]
        );
        // Bar 9 closes at 25 over the upper line 24.5, which ends the wedge unconfirmed. The low 21
        // on bar 8 is confirmed then and forms a wedge whose upper line is the same, so it ends too.
        let invalidated = flat_bars(&[
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
        ]);
        let [upper, _, confirmed] = lines(&up, &invalidated);
        assert_eq!(upper[8], Some(23.75));
        assert!(upper[9..].iter().chain(&confirmed).all(Option::is_none));

        #[cfg(feature = "drawings")]
        for (mut wedge, bars, sign) in [
            (
                Box::new(up.clone()) as Box<dyn Indicator>,
                bars.clone(),
                1.0,
            ),
            (Box::new(down.clone()), mirrored.clone(), -1.0),
        ] {
            for end in 1..=bars.len() {
                wedge.update(&bars[..end], end - 1);
                if end < 9 {
                    assert!(wedge.drawings().is_empty());
                    continue;
                }
                assert_eq!(wedge.drawings().len(), 2, "two pivot-spanning boundaries");
                let upper = [
                    (1.0, 18.5),
                    ((end - 1) as f32, 20.0 + 0.75 * (end as f64 - 4.0)),
                ];
                let lower = [(1.0, 10.0), ((end - 1) as f32, end as f64 + 8.0)];
                for (plot, points) in [upper, lower].into_iter().enumerate() {
                    let source = if sign > 0.0 { plot } else { 1 - plot };
                    let drawing = &wedge.drawings()[source];
                    assert_eq!(wedge.drawing_plot(source), Some(source));
                    assert_eq!(drawing.label.as_deref(), Some(wedge.name()));
                    assert_eq!(
                        drawing
                            .chart_points
                            .iter()
                            .map(|p| (p.bar_idx, p.price))
                            .collect::<Vec<_>>(),
                        points.map(|(x, y)| (x, sign * y))
                    );
                }
                let mut fresh = wedge.clone();
                fresh.calculate(&bars[..end]);
                assert_eq!(geometry(wedge.as_ref()), geometry(fresh.as_ref()));
            }
            let confirmed = geometry(wedge.as_ref());
            let mut edited = bars.clone();
            edited[10] = Bar::new(
                bars[10].time,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                1.0,
            );
            wedge.update(&edited, 10);
            let replacement = if sign > 0.0 {
                [
                    vec![(3.0, 20.0), (10.0, 25.25)],
                    vec![(3.0, 11.0), (10.0, 21.5)],
                ]
            } else {
                [
                    vec![(3.0, -11.0), (10.0, -21.5)],
                    vec![(3.0, -20.0), (10.0, -25.25)],
                ]
            };
            assert_eq!(
                geometry(wedge.as_ref()),
                replacement
                    .clone()
                    .into_iter()
                    .enumerate()
                    .map(|(i, points)| (Some(i), points))
                    .collect::<Vec<_>>()
            );
            wedge.update(&bars, 10);
            assert_eq!(geometry(wedge.as_ref()), confirmed);

            for invalid in [f64::NAN, f64::INFINITY] {
                let mut closes: Vec<_> = bars.iter().map(|b| b.close).collect();
                closes.insert(4, invalid);
                let gapped = flat_bars(&closes);
                wedge.calculate(&gapped);
                let upper = [(1.0, 18.5), (3.0, 20.0), (5.0, 20.75), (11.0, 25.25)];
                let lower = [(1.0, 10.0), (3.0, 12.0), (5.0, 13.0), (11.0, 19.0)];
                let expected: Vec<_> = (0..2)
                    .flat_map(|plot| {
                        let points = if (plot == 0) == (sign > 0.0) {
                            upper
                        } else {
                            lower
                        };
                        points
                            .windows(2)
                            .map(move |pair| {
                                (
                                    Some(plot),
                                    pair.iter().map(|&(x, y)| (x, sign * y)).collect::<Vec<_>>(),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                assert_eq!(geometry(wedge.as_ref()), expected);
                assert_eq!(wedge.values().value(2, 11), Some(sign * 19.0));
                assert!(wedge.drawings().iter().all(|d| d.completed
                    && !d.extend_left
                    && !d.extend_right
                    && d.fill_color.is_none()));
            }
            let mut trailing = bars[..10].to_vec();
            wedge.calculate(&trailing);
            let developing = geometry(wedge.as_ref());
            trailing.push(Bar::whitespace(bars[10].time));
            wedge.update(&trailing, 10);
            assert_eq!(geometry(wedge.as_ref()), developing);
            wedge.calculate(&bars);
            let mut unused_fields = bars.clone();
            for bar in &mut unused_fields {
                bar.open = f64::NAN;
                bar.volume = f64::INFINITY;
            }
            wedge.calculate(&unused_fields);
            assert_eq!(geometry(wedge.as_ref()), confirmed);

            let mut prepended = vec![bars[0].clone(), bars[0].clone()];
            prepended[0].time -= chrono::TimeDelta::days(2);
            prepended[1].time -= chrono::TimeDelta::days(1);
            prepended.extend(bars.clone());
            wedge.set_visible(false);
            wedge.update(&prepended, 0);
            wedge.set_visible(true);
            let shifted: Vec<_> = confirmed
                .iter()
                .map(|(plot, points)| {
                    (
                        *plot,
                        points
                            .iter()
                            .map(|&(x, y)| (x + 2.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(geometry(wedge.as_ref()), shifted);
            assert_eq!(wedge.values().value(2, 12), Some(sign * 19.0));

            let invalidated = flat_bars(
                &[
                    12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
                ]
                .map(|p| sign * p),
            );
            wedge.update(&invalidated, 9);
            assert!(wedge.drawings().is_empty());
            assert!(
                wedge.values().value(0, 8).is_some(),
                "old causal values remain readable"
            );
            wedge.calculate(&bars);
            wedge.update(&bars[..5], 5);
            assert!(wedge.drawings().is_empty());
            wedge.calculate(&bars);
            wedge.calculate(&[]);
            assert!(wedge.drawings().is_empty());
            assert_eq!(wedge.plot_text(2, 10), None);

            wedge
                .set_input("history", crate::studies::InputValue::Length(1))
                .unwrap();
            let mut repeated = bars.clone();
            repeated.extend(bars.iter().cloned().map(|mut bar| {
                bar.time += chrono::TimeDelta::days(11);
                bar
            }));
            wedge.calculate(&repeated);
            assert_eq!(wedge.drawings().len(), 2);
            let expected: Vec<_> = confirmed
                .iter()
                .map(|(plot, points)| {
                    (
                        *plot,
                        points
                            .iter()
                            .map(|&(x, y)| (x + 11.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(geometry(wedge.as_ref()), expected);
            assert_eq!(wedge.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(wedge.values().value(2, 21), Some(sign * 19.0));
            assert_eq!(wedge.plot_text(2, 10).as_deref(), Some(wedge.name()));
            repeated[21] = Bar::new(
                repeated[21].time,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                1.0,
            );
            wedge.update(&repeated, 21);
            assert_eq!(wedge.drawings().len(), 4);
            assert_eq!(&geometry(wedge.as_ref())[..2], confirmed);
            let replacement: Vec<_> = replacement
                .into_iter()
                .enumerate()
                .map(|(plot, points)| {
                    (
                        Some(plot),
                        points
                            .into_iter()
                            .map(|(x, y)| (x + 11.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(&geometry(wedge.as_ref())[2..], replacement);
            assert_eq!(wedge.values().value(2, 21), None);
            let mut fresh = wedge.clone();
            fresh.calculate(&repeated);
            assert_eq!(geometry(wedge.as_ref()), geometry(fresh.as_ref()));
            wedge
                .set_input("draw_pattern", crate::studies::InputValue::Toggle(false))
                .unwrap();
            wedge.calculate(&bars);
            assert!(wedge.drawings().is_empty());
            assert_eq!(wedge.values().value(2, 10), Some(sign * 19.0));
        }

        #[cfg(feature = "drawings")]
        {
            let mut wedge = up.clone();
            wedge.calculate(&flat_bars(&rising.map(|price| price - 10.0)));
            assert_eq!(wedge.drawings().len(), 2);
            assert_eq!(wedge.drawings()[1].chart_points[0].price, 0.0);
            let extreme = flat_bars(&rising[..9].iter().map(|p| p * 6.6e306).collect::<Vec<_>>());
            wedge.calculate(&extreme);
            // The lower interpolation's intermediate product overflows at discovery; the
            // independently finite upper boundary remains usable.
            assert_eq!(wedge.drawings().len(), 1);
            assert_eq!(wedge.drawing_plot(0), Some(0));
            assert!(
                wedge
                    .drawings()
                    .iter()
                    .flat_map(|d| &d.chart_points)
                    .all(|p| p.bar_idx.is_finite() && p.price.is_finite())
            );
            for closes in [vec![], vec![1.0], vec![1.0; 30]] {
                wedge.calculate(&flat_bars(&closes));
                assert!(wedge.drawings().is_empty());
            }
        }
    }

    #[cfg(feature = "drawings")]
    type Geometry = Vec<(Option<usize>, Vec<(f32, f64)>)>;

    #[cfg(feature = "drawings")]
    fn geometry(study: &dyn Indicator) -> Geometry {
        study
            .drawings()
            .iter()
            .enumerate()
            .map(|(i, drawing)| {
                (
                    study.drawing_plot(i),
                    drawing
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn wedges_open_with_two_touches_and_keep_saved_settings() {
        use crate::studies::{IndicatorFactory, InputValue};
        for study in [
            Box::new(RisingWedge::default()) as Box<dyn Indicator>,
            Box::new(FallingWedge::default()),
        ] {
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(2))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(true))
            );
        }
        for name in ["Rising Wedge", "Falling Wedge"] {
            let mut study = IndicatorFactory::default().create(name).unwrap();
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|i| i.id == "touches")
                    .unwrap()
                    .value,
                InputValue::Length(2)
            );
            let path = [12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0];
            let mut closes: Vec<_> = (0..=54)
                .map(|i| {
                    let at = (i / 6).min(8);
                    path[at] + (path[at + 1] - path[at]) * (i - at * 6) as f64 / 6.0
                })
                .collect();
            closes.extend([19.8, 19.6, 19.4, 19.2, 19.0, 17.5]);
            let sign = if name == "Rising Wedge" { 1.0 } else { -1.0 };
            study.calculate(&flat_bars(
                &closes.iter().map(|p| sign * p).collect::<Vec<_>>(),
            ));
            assert!((0..47).all(|i| study.values().value(0, i).is_none()));
            assert_eq!(
                study.values().value(0, 47),
                Some(if sign > 0.0 {
                    23.625
                } else {
                    -(10.0 + 41.0 / 6.0)
                })
            );
            assert_eq!(study.values().value(2, 60), Some(sign * 19.0));
            assert!((0..60).all(|i| study.values().value(2, i).is_none()));
        }
        #[cfg(feature = "drawings")]
        use crate::studies::ConfiguredStudy;
        use crate::studies::StudyTemplate;
        // Literal saves from the preceding release, including omitted inputs and optional fields.
        for (literal, touches) in [
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":5}],["right",{"Length":5}],["touches",{"Length":3}],["convergence",{"Length":10}],["max_bars",{"Length":100}],["history",{"Length":5}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                3,
            ),
            (
                r#"{"name":"Falling Wedge","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.FallingWedge.html","plots":[{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                3,
            ),
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":1}],["right",{"Length":1}],["touches",{"Length":2}],["convergence",{"Length":0}],["max_bars",{"Length":100}],["history",{"Length":5}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[111,7,90,128],"width":3.0,"pattern":"Dashed","plot_type":"Line","visible":false},{"color":[20,180,230,255],"width":5.0,"pattern":"Dotted","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":6,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                2,
            ),
            (
                r#"{"name":"Falling Wedge","inputs":[["touches",{"Length":4}]],"settings":{"plots":[{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true}],"precision":null,"hidden_intervals":[]},"visible":true}"#,
                4,
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(literal).unwrap();
            // Pane identities have no saved styles; their omitted inputs migrate independently.
            let mut identity = saved.clone();
            identity.settings.plots.clear();
            let own = IndicatorFactory::default()
                .create(&saved.name)
                .unwrap()
                .inputs();
            let identity = identity.upgraded(&saved.name, &own, true).unwrap();
            assert!(identity.settings.plots.is_empty());
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "draw_pattern" && *value == InputValue::Toggle(false))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "touches" && *value == InputValue::Length(touches))
            );

            let alert = crate::model::AlertStudy::new(0, &saved.name, saved.inputs.clone());
            let mut alert_template = saved.clone();
            alert_template.name = alert.name;
            alert_template.inputs = alert.inputs;
            alert_template.settings = IndicatorFactory::default()
                .create(&saved.name)
                .unwrap()
                .settings();
            let alert_study = alert_template.create().unwrap();
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(touches))
            );
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(false))
            );
            let mut expected_settings = saved.settings.clone();
            expected_settings.user_edit_enabled = Some(true);
            expected_settings.plot_variants.resize_with(3, Vec::new);
            let restored = vec![saved.create().unwrap()];
            #[cfg(feature = "ui")]
            let restored = {
                let mut restored = restored;
                use crate::widget::Chart;
                let mut chart = Chart::new(crate::model::BarData::new());
                let id = chart.add_indicator(saved.create().unwrap());
                let mut snapshot = chart.snapshot().unwrap();
                snapshot
                    .studies
                    .iter_mut()
                    .find(|s| s.id == id.0)
                    .unwrap()
                    .study = saved.clone();
                chart.restore(&snapshot).unwrap();
                restored.push(
                    chart
                        .indicators()
                        .find(|(_, s)| s.name() == saved.name)
                        .unwrap()
                        .1
                        .clone_box(),
                );
                restored
            };
            #[cfg(feature = "drawings")]
            let restored = {
                let mut restored = restored;
                use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
                use crate::widget::Chart;
                let mut chart =
                    Chart::new(crate::model::BarData::from_bars(flat_bars(&[1.0, 2.0])));
                let mut host = Drawing::new(1, DrawingToolType::TrendLine);
                host.chart_points = vec![ChartPoint::new(0.0, 1.0), ChartPoint::new(1.0, 2.0)];
                host.completed = true;
                chart.drawings_mut().add_drawing(host).unwrap();
                let mut copied = serde_json::to_value(&saved).unwrap();
                copied["overlay"] = serde_json::json!(true);
                copied["scale"] =
                    serde_json::json!(saved.scale.unwrap_or(crate::studies::StudyScale::Main));
                let id = chart
                    .paste_indicator(
                        &format!("egui-charts-study\n{copied}"),
                        &IndicatorFactory::default(),
                    )
                    .unwrap();
                restored.push(chart.indicator_mut(id).unwrap().clone_box());
                assert_eq!(
                    chart.drawings().drawings.len(),
                    1,
                    "derived geometry leaves host drawings alone"
                );
                restored
            };
            for study in restored {
                let mut study = study;
                for _ in 0..2 {
                    let inputs = study.inputs();
                    let touch_input = inputs.iter().find(|i| i.id == "touches").unwrap();
                    assert_eq!(touch_input.value, InputValue::Length(touches));
                    assert_eq!(touch_input.default, InputValue::Length(2));
                    assert!(inputs.iter().any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(false)));
                    for (id, value) in &saved.inputs {
                        assert_eq!(&inputs.iter().find(|i| i.id == *id).unwrap().value, value);
                    }
                    assert_eq!(study.settings(), expected_settings);
                    if let Some(scale) = saved.scale {
                        assert_eq!(study.scale(), scale);
                    }
                    let bars = flat_bars(&[
                        12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
                    ]);
                    study.calculate(&bars);
                    assert_eq!(study.plot_text(2, 10), None);
                    #[cfg(feature = "drawings")]
                    {
                        assert!(study.drawings().is_empty());
                        assert!(!study.drawing_replaces_plot(0));
                        assert!(!study.drawing_replaces_plot(1));
                    }
                    if touches == 2 {
                        assert_eq!(study.values().value(2, 10), Some(19.0));
                    }
                    let again = StudyTemplate::from_study(study.as_ref());
                    study = again.create().unwrap();
                }
            }
        }
        for name in ["Rising Wedge", "Falling Wedge"] {
            for draw_pattern in [true, false] {
                for touches in [None, Some(2), Some(3)] {
                    let study = IndicatorFactory::default().create(name).unwrap();
                    let mut saved = StudyTemplate::from_study(study.as_ref());
                    saved
                        .inputs
                        .retain(|(id, _)| id != "touches" && id != "draw_pattern");
                    saved
                        .inputs
                        .push(("draw_pattern".into(), InputValue::Toggle(draw_pattern)));
                    if let Some(touches) = touches {
                        saved
                            .inputs
                            .push(("touches".into(), InputValue::Length(touches)));
                    }
                    saved.settings.plots[0].width = 3.0;
                    saved.settings.plots[1].pattern = crate::model::LineStyle::Dashed;
                    for _ in 0..2 {
                        let study = saved.create().unwrap();
                        assert_eq!(study.settings(), saved.settings);
                        assert!(study.inputs().iter().any(|i| i.id == "draw_pattern"
                            && i.value == InputValue::Toggle(draw_pattern)));
                        assert!(study.inputs().iter().any(|i| i.id == "touches"
                            && i.value == InputValue::Length(touches.unwrap_or(2))));
                        saved = StudyTemplate::from_study(study.as_ref());
                    }
                }
            }
            let mut factory = IndicatorFactory::default();
            if name == "Rising Wedge" {
                factory.register(name, || Box::new(RisingWedge::new(1, 1, 4, 0, 100, 5)));
            } else {
                factory.register(name, || Box::new(FallingWedge::new(1, 1, 4, 0, 100, 5)));
            }
            let mut saved = StudyTemplate::from_study(factory.create(name).unwrap().as_ref());
            saved.inputs.clear();
            let host = saved.create_with(&factory).unwrap();
            assert!(
                host.inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(4))
            );
            assert!(
                host.inputs()
                    .iter()
                    .any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(true))
            );
        }
        #[cfg(feature = "drawings")]
        {
            use crate::model::{BarClock, Timeframe};
            use crate::studies::StudyData;
            let mut closes = vec![
                12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
            ];
            let bars = flat_bars(&closes);
            let halves: Vec<_> = bars
                .iter()
                .flat_map(|bar| {
                    [0, 12].map(|hours| {
                        let mut half = bar.clone();
                        half.time += chrono::TimeDelta::hours(hours);
                        half
                    })
                })
                .collect();
            closes.insert(4, f64::NAN);
            let gapped = flat_bars(&closes);
            let symbol = ("calculation_symbol", InputValue::Symbol("OTHER".into()));
            let day = (
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Day1)),
            );
            let half_day: Timeframe = "12h".parse().unwrap();
            // What the chart draws of the upper and the lower line, by the chart's own bars.
            type Lines = [Vec<(f32, f64)>; 2];
            type Row<'a> = (
                &'a str,
                (&'a str, InputValue),
                (Timeframe, &'a [Bar]),
                &'a [Bar],
                bool,
                Lines,
            );
            let rows: [Row; 4] = [
                (
                    "a symbol with the chart's bar times",
                    symbol.clone(),
                    (Timeframe::Day1, &bars),
                    &bars,
                    true,
                    [
                        vec![(1.0, 18.5), (10.0, 25.25)],
                        vec![(1.0, 10.0), (10.0, 19.0)],
                    ],
                ),
                (
                    "a longer interval, on the last chart bar of each of its bars",
                    day.clone(),
                    (half_day, &halves),
                    &bars,
                    false,
                    [
                        vec![(3.0, 18.5), (21.0, 25.25)],
                        vec![(3.0, 10.0), (21.0, 19.0)],
                    ],
                ),
                (
                    "a longer interval whose last bar, the breakout, has not closed",
                    day,
                    (half_day, &halves),
                    &bars,
                    true,
                    [
                        vec![(3.0, 18.5), (19.0, 24.5)],
                        vec![(3.0, 10.0), (19.0, 18.0)],
                    ],
                ),
                (
                    "a gapped symbol whose first pivot lies before the chart",
                    symbol,
                    (Timeframe::Day1, &gapped[2..]),
                    &gapped,
                    true,
                    [
                        vec![(1.0, 20.0), (3.0, 20.75), (9.0, 25.25)],
                        vec![(1.0, 12.0), (3.0, 13.0), (9.0, 19.0)],
                    ],
                ),
            ];
            for (name, (id, value), (timeframe, chart), history, wait, lines) in rows {
                let mut study =
                    ConfiguredStudy::new(Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)));
                study.set_timeframe(timeframe);
                study.set_input(id, value).unwrap();
                study
                    .set_input("wait_for_close", InputValue::Toggle(wait))
                    .unwrap();
                let source = StudyData {
                    request: study.data_requests().remove(0),
                    bars: history,
                    clock: BarClock::new(Timeframe::Day1),
                    instrument: None,
                    timeframe: Timeframe::Day1,
                    chart: None,
                };
                study.update_data(chart, 0, &[source]);
                let expected: Vec<_> = lines
                    .iter()
                    .enumerate()
                    .flat_map(|(plot, line)| line.windows(2).map(move |p| (Some(plot), p.to_vec())))
                    .collect();
                for study in [&study, &study.clone()] {
                    let mut drawn = geometry(study);
                    let mut drawings = study.drawings().iter();
                    drawn.retain(|_| drawings.next().unwrap().visible);
                    assert_eq!(drawn, expected, "{name}");
                    assert_eq!(
                        [0, 1, 2].map(|line| study.drawing_replaces_plot(line)),
                        [true, true, false],
                        "{name}"
                    );
                }
                study.update_data(chart, 0, &[]);
                assert!(study.drawings().is_empty(), "{name}: no history");
            }
        }
    }

    #[test]
    fn wedges_name_only_their_confirmed_breakouts() {
        for mut study in [
            Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
            Box::new(FallingWedge::new(1, 1, 2, 0, 100, 5)),
        ] {
            let sign = if study.name() == "Rising Wedge" {
                1.0
            } else {
                -1.0
            };
            let mut bars = flat_bars(
                &[
                    12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
                ]
                .map(|p| sign * p),
            );
            study.calculate(&bars);
            assert_eq!(study.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
            assert_eq!(study.plot_tooltip(2, 10).as_deref(), Some(study.name()));
            for (line, bar) in (0..4).flat_map(|line| (0..12).map(move |bar| (line, bar))) {
                if (line, bar) != (2, 10) {
                    assert_eq!(study.plot_text(line, bar), None);
                    assert_eq!(study.plot_tooltip(line, bar), None);
                }
            }
            bars[10].close = sign * 22.0;
            study.update(&bars, 10);
            assert_eq!(study.plot_text(2, 10), None);
            bars[10].close = sign * 17.5;
            study.update(&bars, 10);
            assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
            study
                .set_input("draw_pattern", crate::studies::InputValue::Toggle(false))
                .unwrap();
            study.calculate(&bars);
            assert_eq!(study.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(study.plot_text(2, 10), None);
            assert_eq!(study.plot_tooltip(2, 10), None);
        }
    }
}
