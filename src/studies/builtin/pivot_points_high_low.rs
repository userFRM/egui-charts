//! Pivot Points High Low.
//!
//! Marks swing highs and lows: a pivot high is a bar whose high is the highest of a window of
//! `left` bars before it and `right` bars after it, a pivot low mirrors it with lows. Each of
//! the newest 500 pivots, by the bar that confirms it, is labelled with its price: rounded to the
//! instrument's tick at that price and written at its price precision, or written at the
//! precision chosen in the study's settings without rounding, and with two decimals when neither
//! is known. Older pivots keep their value and mark. These values only place the marks and their
//! labels: the legend lists neither, and the price scale starts without their tags.
//! High and low label text colours are independent Style inputs, both defaulting to `#363A45`.
//!
//! # Rule
//!
//! ```text
//! Pivot high at bar p: high[p] >= high[p - left ..= p - 1] and high[p] > high[p + 1 ..= p + right]
//! Pivot low at bar p:  low[p]  <= low[p - left ..= p - 1]  and low[p]  < low[p + 1 ..= p + right]
//! ```
//!
//! Of equal extremes in one window the newest is the pivot. A pivot needs its full window, so
//! it is known `right` bars after its bar, and the first `left` bars have none. The defaults
//! are 10 bars on each side for both highs and lows.
//!
//! # Example
//!
//! ```rust
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Indicator, PivotPointsHighLow};
//!
//! let bars: Vec<Bar> = [1.0, 3.0, 3.0, 2.0, 1.0]
//!     .into_iter()
//!     .enumerate()
//!     .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64 * 60, 0).unwrap(), p, p, p, p, 1.0))
//!     .collect();
//! let mut pivots = PivotPointsHighLow::new(2, 2, 2, 2);
//! pivots.calculate(&bars);
//! // The newer of the two equal highs is the pivot, labelled with its price.
//! assert_eq!(pivots.values().value(0, 2), Some(3.0));
//! assert_eq!(pivots.plot_text(0, 2).as_deref(), Some("3.00"));
//! ```

use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{rolling_max, update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValues, InputKind, InputValue, StudyError, StudyInput};
use egui::Color32;

const LABEL_TEXT_COLOR: Color32 = Color32::from_rgb(54, 58, 69);

/// The most pivots labelled with their price: the newest by the bar that confirms each, where a
/// pivot low confirmed on a bar is newer than a pivot high confirmed on the same bar.
const MAX_LABELS: usize = 500;

/// Whether each value is a pivot: at least each of the `left` values before it and above each
/// of the `right` values after it, every value of that window finite. `high` false finds
/// lows. Lengths must be at least 1.
pub(super) fn pivots(values: &[f64], left: usize, right: usize, high: bool) -> Vec<bool> {
    let x: Vec<f64> = values.iter().map(|&v| if high { v } else { -v }).collect();
    let before = rolling_max(x.iter().copied(), left);
    let after = rolling_max(x.iter().copied(), right);
    let mut finite = 0;
    // Finite values ending at each index.
    let runs: Vec<usize> = x
        .iter()
        .map(|v| {
            finite = if v.is_finite() { finite + 1 } else { 0 };
            finite
        })
        .collect();
    (0..x.len())
        .map(|p| {
            let (Some(start), Some(end)) = (p.checked_sub(left), p.checked_add(right)) else {
                return false;
            };
            end < x.len() && runs[end] > end - start && before[p - 1] <= x[p] && after[end] < x[p]
        })
        .collect()
}

/// [`pivots`] over a stream of bars: the window of the last `left + right + 1` bars with finite
/// highs and lows, from which each new bar confirms the pivot `right` bars before it.
#[derive(Clone, Debug, Default)]
pub(super) struct Swings {
    window: std::collections::VecDeque<(usize, f64, f64)>,
}

impl Swings {
    /// Adds the bar at `index` and returns the pivot high and the pivot low it confirms, each as
    /// its bar and price. A bar without a finite high and low is skipped, as if it were absent.
    pub(super) fn push(
        &mut self,
        index: usize,
        bar: &Bar,
        left: usize,
        right: usize,
    ) -> [Option<(usize, f64)>; 2] {
        if !(bar.high.is_finite() && bar.low.is_finite()) {
            return [None, None];
        }
        let size = left.saturating_add(right).saturating_add(1);
        self.window.push_back((index, bar.high, bar.low));
        if self.window.len() > size {
            self.window.pop_front();
        }
        if self.window.len() < size {
            return [None, None];
        }
        let (at, high, low) = self.window[left];
        let before = || self.window.range(..left);
        let after = || self.window.range(left + 1..);
        [
            (before().all(|w| w.1 <= high) && after().all(|w| w.1 < high)).then_some((at, high)),
            (before().all(|w| w.2 >= low) && after().all(|w| w.2 > low)).then_some((at, low)),
        ]
    }
}

/// Pivot Points High Low: swing highs and lows, each labelled with its price.
#[derive(Clone, Debug)]
pub struct PivotPointsHighLow {
    high_left: usize,
    high_right: usize,
    low_left: usize,
    low_right: usize,
    values: IndicatorValues,
    high_color: Color32,
    low_color: Color32,
    high_text_color: Color32,
    low_text_color: Color32,
    visible: bool,
    /// The instrument's price decimals and those of the study's presentation settings.
    precision: Option<usize>,
    label_precision: Option<usize>,
    /// The instrument's tick size and tick tiers, without its other details, for
    /// `Instrument::tick_at` to give each label's price step.
    ticks: Option<crate::model::Instrument>,
    /// The first bar of each line whose pivot keeps its label: older pivots keep their value
    /// and mark without the price.
    labelled_from: [usize; 2],
}

impl PivotPointsHighLow {
    /// Pivot highs with `high_left` and `high_right` bars on each side and pivot lows with
    /// `low_left` and `low_right`, each raised to at least 1.
    pub fn new(high_left: usize, high_right: usize, low_left: usize, low_right: usize) -> Self {
        Self {
            high_left: high_left.max(1),
            high_right: high_right.max(1),
            low_left: low_left.max(1),
            low_right: low_right.max(1),
            values: IndicatorValues::new(),
            high_color: palette::WHITE,
            low_color: palette::WHITE,
            high_text_color: LABEL_TEXT_COLOR,
            low_text_color: LABEL_TEXT_COLOR,
            visible: true,
            precision: None,
            label_precision: None,
            ticks: None,
            labelled_from: [0, 0],
        }
    }

    /// The values over `data`, every bar of which has a finite high and low.
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::missing(data.len());
        if !data.is_empty() {
            // Both columns exist, so a bar with one pivot still has a value per line.
            values.set_value(1, 0, f64::NAN);
        }
        let highs: Vec<f64> = data.iter().map(|b| b.high).collect();
        let lows: Vec<f64> = data.iter().map(|b| b.low).collect();
        for (line, prices, left, right) in [
            (0, highs, self.high_left, self.high_right),
            (1, lows, self.low_left, self.low_right),
        ] {
            for (bar, pivot) in pivots(&prices, left, right, line == 0)
                .into_iter()
                .enumerate()
            {
                if pivot {
                    values.set_value(line, bar, prices[bar]);
                }
            }
        }
        values
    }

    /// [`labelled_from`](Self::labelled_from) for the current values over `data`: each line's
    /// pivots from the newest, ranked by the finite bars after each less the line's right length,
    /// which counts back to the bar that confirmed it, and merged until `MAX_LABELS` are taken.
    // shortcut: rescans from the newest bar on each update; keep counts per update window if long
    // lengths on very long histories show in tick timings.
    fn label_starts(&self, data: &[Bar]) -> [usize; 2] {
        let len = self.values.len().min(data.len());
        let pivots = |line: usize, right: usize| {
            let mut after = 0usize;
            (0..len)
                .rev()
                .filter_map(move |bar| {
                    let age = self
                        .values
                        .value(line, bar)
                        .map(|_| (after.saturating_sub(right), bar));
                    after += usize::from(data[bar].high.is_finite() && data[bar].low.is_finite());
                    age
                })
                .peekable()
        };
        let mut sides = [pivots(0, self.high_right), pivots(1, self.low_right)];
        let mut starts = [len; 2];
        for _ in 0..MAX_LABELS {
            let [highs, lows] = &mut sides;
            let line = match (highs.peek(), lows.peek()) {
                // The low label of a confirming bar is created after its high label.
                (Some(high), Some(low)) => usize::from(low.0 <= high.0),
                (Some(_), None) => 0,
                (None, Some(_)) => 1,
                (None, None) => break,
            };
            if let Some((_, bar)) = sides[line].next() {
                starts[line] = bar;
            }
        }
        starts
    }
}

/// Construct with the conventional default parameters.
impl Default for PivotPointsHighLow {
    fn default() -> Self {
        Self::new(10, 10, 10, 10)
    }
}

impl Indicator for PivotPointsHighLow {
    fn inputs(&self) -> Vec<StudyInput> {
        let mut inputs = Vec::with_capacity(6);
        for (id, label, value) in [
            ("high_left", "Pivot high left bars", self.high_left),
            ("high_right", "Pivot high right bars", self.high_right),
            ("low_left", "Pivot low left bars", self.low_left),
            ("low_right", "Pivot low right bars", self.low_right),
        ] {
            inputs.push(
                StudyInput::new(
                    id,
                    label,
                    InputValue::Length(value),
                    InputKind::Length(1, usize::MAX),
                )
                .with_default(InputValue::Length(10)),
            );
        }
        for (id, label, value) in [
            (
                "high_text_color",
                "Pivot high text colour",
                self.high_text_color,
            ),
            (
                "low_text_color",
                "Pivot low text colour",
                self.low_text_color,
            ),
        ] {
            inputs.push(
                StudyInput::new(id, label, InputValue::Color(value), InputKind::Color)
                    .with_default(InputValue::Color(LABEL_TEXT_COLOR))
                    .in_style_tab(),
            );
        }
        inputs
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), StudyError> {
        let input = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| StudyError::UnknownInput(id.into()))?;
        if !input.accepts(&value) {
            return Err(StudyError::invalid_input(id));
        }
        match (id, value) {
            ("high_left", InputValue::Length(value)) => self.high_left = value,
            ("high_right", InputValue::Length(value)) => self.high_right = value,
            ("low_left", InputValue::Length(value)) => self.low_left = value,
            ("low_right", InputValue::Length(value)) => self.low_right = value,
            ("high_text_color", InputValue::Color(value)) => self.high_text_color = value,
            ("low_text_color", InputValue::Color(value)) => self.low_text_color = value,
            _ => unreachable!(),
        }
        self.calculate(&[]);
        Ok(())
    }

    fn name(&self) -> &str {
        "Pivot Points High Low"
    }

    fn desc(&self) -> &str {
        "Pivot Points High Low - Swing highs and lows labelled with their price"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        // Confirmation of a right-hand window can change earlier pivot bars.
        let from = usable_behind(self.high_right.max(self.low_right), |b| {
            b.high.is_finite() && b.low.is_finite()
        })(data, from.min(self.values.len()).min(data.len()));
        let mut values = std::mem::take(&mut self.values);
        update_window(
            &mut values,
            data,
            from,
            usable_behind(self.high_left.max(self.low_left), |b| {
                b.high.is_finite() && b.low.is_finite()
            }),
            |data| {
                over_finite_bars(
                    data,
                    |b| b.high.is_finite() && b.low.is_finite(),
                    |data| self.compute(data),
                )
            },
        );
        self.values = values;
        self.labelled_from = self.label_starts(data);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: if line == 0 {
                self.high_color
            } else {
                self.low_color
            },
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            // The label sits over a downward triangle and under an upward one.
            plot_type: if line == 0 {
                crate::studies::PlotType::TriangleDown
            } else {
                crate::studies::PlotType::TriangleUp
            },
            visible: true,
        }
    }

    fn plot_shape_side(&self, line: usize) -> crate::studies::ShapeSide {
        // A pivot high is its bar's high, a pivot low its low.
        if line == 0 {
            crate::studies::ShapeSide::Above
        } else {
            crate::studies::ShapeSide::Below
        }
    }

    fn plot_label_colors(&self, line: usize) -> Option<(Color32, Color32)> {
        Some(if line == 0 {
            (self.high_color, self.high_text_color)
        } else {
            (self.low_color, self.low_text_color)
        })
    }

    fn set_instrument(&mut self, instrument: Option<&crate::model::Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        let ticks = instrument
            .filter(|instrument| instrument.tick_at(0.0).is_some())
            .map(|instrument| {
                let mut ticks = crate::model::Instrument::new("");
                ticks.tick_size = instrument.tick_size;
                ticks.tick_tiers = instrument.tick_tiers.clone();
                ticks
            });
        // Refresh the study copies drawn by price-based chart types when the labels change.
        let changed = precision != self.precision || ticks != self.ticks;
        self.precision = precision;
        self.ticks = ticks;
        changed
    }

    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision;
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        if !self
            .labelled_from
            .get(line)
            .is_some_and(|&from| bar >= from)
        {
            return None;
        }
        let value = self.values.value(line, bar)?;
        if let Some(precision) = self.label_precision {
            return Some(crate::scales::StudyFormat::Price.format(value, Some(precision)));
        }
        // The nearest multiple of the tick at the price, halfway values away from zero.
        let stepped = self
            .ticks
            .as_ref()
            .and_then(|ticks| ticks.tick_at(value))
            .map(|tick| (value / tick).round() * tick)
            .filter(|stepped| stepped.is_finite())
            .unwrap_or(value);
        Some(crate::scales::StudyFormat::Price.format(stepped, self.precision))
    }

    // A pivot's value only places its mark and label, which already shows the price.
    fn legend_lines(&self) -> Vec<usize> {
        Vec::new()
    }

    fn plot_tagged(&self, _line: usize) -> bool {
        false
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.high_color, self.low_color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(&color) = colors.first() {
            self.high_color = color;
        }
        if let Some(&color) = colors.get(1) {
            self.low_color = color;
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
        vec!["Pivot High".to_string(), "Pivot Low".to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    use crate::studies::{InputKind, InputValue, StudyError, StudyTemplate};

    const HIGH_FILL: Color32 = Color32::from_rgb(17, 31, 47);
    const LOW_FILL: Color32 = Color32::from_rgb(61, 23, 43);
    const HIGH_TEXT: Color32 = Color32::from_rgb(211, 173, 37);
    const LOW_TEXT: Color32 = Color32::from_rgb(41, 197, 223);
    const OLD_TEXT: Color32 = Color32::from_rgb(54, 58, 69);

    fn label_bars() -> Vec<Bar> {
        flat_bars([1.0, 3.0, 2.0, 0.0, 1.0])
    }

    fn flat_bars(prices: impl IntoIterator<Item = f64>) -> Vec<Bar> {
        prices
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                Bar::new(
                    Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                    p,
                    p,
                    p,
                    p,
                    1.0,
                )
            })
            .collect()
    }

    /// Text edits keep each side and its fill independent, reject invalid values atomically,
    /// and retain the four length declarations when adding Style inputs.
    #[test]
    fn pivot_label_text_colours_are_independent() {
        let mut study = PivotPointsHighLow::new(1, 1, 1, 1);
        for fresh in [&study, &PivotPointsHighLow::default()] {
            for line in 0..2 {
                assert_eq!(
                    fresh.plot_label_colors(line),
                    Some((palette::WHITE, OLD_TEXT))
                );
            }
        }
        study
            .set_input("high_text_color", InputValue::Color(HIGH_TEXT))
            .unwrap();
        assert_eq!(
            study.plot_label_colors(0),
            Some((palette::WHITE, HIGH_TEXT))
        );
        assert_eq!(study.plot_label_colors(1), Some((palette::WHITE, OLD_TEXT)));
        study
            .set_input("low_text_color", InputValue::Color(LOW_TEXT))
            .unwrap();
        study.set_colors(vec![HIGH_FILL]);
        study.set_colors(vec![HIGH_FILL, LOW_FILL]);
        assert_eq!(study.colors(), [HIGH_FILL, LOW_FILL]);
        assert_eq!(study.plot_label_colors(0), Some((HIGH_FILL, HIGH_TEXT)));
        assert_eq!(study.plot_label_colors(1), Some((LOW_FILL, LOW_TEXT)));
        assert_eq!(study.plot_label_colors(2), study.plot_label_colors(1));
        let inputs = study.inputs();
        assert_eq!(
            inputs.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            [
                "high_left",
                "high_right",
                "low_left",
                "low_right",
                "high_text_color",
                "low_text_color",
            ]
        );
        let clamped = PivotPointsHighLow::new(0, 0, 0, 0);
        for (index, input) in inputs.iter().enumerate() {
            if index < 4 {
                assert!(matches!(input.kind, InputKind::Length(1, usize::MAX)));
                assert_eq!(input.value, InputValue::Length(1));
                assert_eq!(input.default, InputValue::Length(10));
                assert!(!input.style);
                assert_eq!(clamped.inputs()[index].value, InputValue::Length(1));
            } else {
                assert!(matches!(input.kind, InputKind::Color));
                assert_eq!(
                    input.value,
                    InputValue::Color([HIGH_TEXT, LOW_TEXT][index - 4])
                );
                assert_eq!(input.default, InputValue::Color(OLD_TEXT));
                assert!(input.style);
            }
        }
        for (id, line) in [("high_text_color", 0), ("low_text_color", 1)] {
            let other = study.plot_label_colors(1 - line);
            study
                .set_input(id, InputValue::Color(Color32::TRANSPARENT))
                .unwrap();
            assert_eq!(
                study.plot_label_colors(line).unwrap().1,
                Color32::TRANSPARENT
            );
            assert_eq!(study.plot_label_colors(1 - line), other);
        }
        study.calculate(&label_bars());
        study
            .set_input("high_text_color", InputValue::Color(HIGH_TEXT))
            .unwrap();
        assert_eq!(study.values().len(), 0);
        study.calculate(&label_bars());
        // 3 is above both neighbours; 0 is below both neighbours. No other bar qualifies.
        for (line, want) in [
            [None, Some(3.0), None, None, None],
            [None, None, None, Some(0.0), None],
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                (0..5)
                    .map(|bar| study.values().value(line, bar))
                    .collect::<Vec<_>>(),
                want
            );
        }
        assert_eq!(study.plot_text(0, 1).as_deref(), Some("3.00"));
        assert_eq!(study.plot_text(1, 3).as_deref(), Some("0.00"));
        let before = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
        for input in inputs {
            for wrong in if input.style {
                vec![InputValue::Length(1)]
            } else {
                vec![InputValue::Length(0), InputValue::Color(HIGH_TEXT)]
            } {
                assert!(
                    matches!(study.set_input(&input.id, wrong), Err(StudyError::InvalidInput { id, .. }) if id == input.id)
                );
            }
            assert_eq!(
                serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap(),
                before
            );
            assert_eq!(study.values().value(0, 1), Some(3.0));
            assert_eq!(study.values().value(1, 3), Some(0.0));
        }
        assert!(
            matches!(study.set_input("unknown", InputValue::Color(HIGH_TEXT)), Err(StudyError::UnknownInput(id)) if id == "unknown")
        );
        assert_eq!(study.values().value(0, 1), Some(3.0));
    }

    /// A literal study saved before text inputs existed retains its appearance; partial input
    /// lists, edited colours and alpha survive templates, settings snapshots and layouts.
    #[test]
    fn pivot_label_text_colours_survive_saved_settings() {
        const LEGACY: &str = r#"{
            "name":"Pivot Points High Low",
            "inputs":[["high_left",{"Length":1}],["high_right",{"Length":1}],
                      ["low_left",{"Length":1}],["low_right",{"Length":1}]],
            "settings":{"plots":[
                {"color":[17,31,47,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},
                {"color":[61,23,43,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false}
            ],"precision":3,"hidden_intervals":[]},"visible":false
        }"#;
        fn check(study: &dyn Indicator, text: [Color32; 2]) {
            for (line, fill) in [HIGH_FILL, LOW_FILL].into_iter().enumerate() {
                assert_eq!(study.plot_label_colors(line), Some((fill, text[line])));
                let input = study
                    .inputs()
                    .into_iter()
                    .find(|i| i.id == ["high_text_color", "low_text_color"][line])
                    .unwrap();
                assert_eq!(input.value, InputValue::Color(text[line]));
                assert_eq!(input.default, InputValue::Color(OLD_TEXT));
            }
            let settings = study.settings();
            assert_eq!(
                settings.plots[0].plot_type,
                crate::studies::PlotType::TriangleDown
            );
            assert_eq!(
                settings.plots[1].plot_type,
                crate::studies::PlotType::TriangleUp
            );
            assert_eq!(settings.plots[0].width, 1.0);
            assert_eq!(settings.plots[1].width, 2.0);
            assert!(settings.plots[0].visible);
            assert!(!settings.plots[1].visible);
            assert_eq!(settings.precision, Some(3));
            assert!(!study.user_visible());
            for id in ["high_left", "high_right", "low_left", "low_right"] {
                assert_eq!(
                    study
                        .inputs()
                        .into_iter()
                        .find(|i| i.id == id)
                        .unwrap()
                        .value,
                    InputValue::Length(1)
                );
            }
        }
        for supplied in [
            [None, None],
            [Some(HIGH_TEXT), None],
            [None, Some(LOW_TEXT)],
            [Some(HIGH_TEXT), Some(LOW_TEXT)],
            [Some(Color32::TRANSPARENT), Some(LOW_TEXT)],
        ] {
            let mut template: StudyTemplate = serde_json::from_str(LEGACY).unwrap();
            for (id, color) in ["high_text_color", "low_text_color"]
                .into_iter()
                .zip(supplied)
            {
                if let Some(color) = color {
                    template.inputs.push((id.into(), InputValue::Color(color)));
                }
            }
            let expected = supplied.map(|color| color.unwrap_or(OLD_TEXT));
            let mut study = template.create().unwrap();
            check(study.as_ref(), expected);
            let saved = serde_json::to_string(&StudyTemplate::from_study(study.as_ref())).unwrap();
            let restored: StudyTemplate = serde_json::from_str(&saved).unwrap();
            check(restored.create().unwrap().as_ref(), expected);
            let snapshot = study.snapshot_settings();
            let mut settings = study.settings();
            settings.plots[0].color = Color32::BLACK;
            study
                .apply_settings(
                    &[
                        ("high_text_color".into(), InputValue::Color(Color32::RED)),
                        ("low_text_color".into(), InputValue::Color(Color32::GREEN)),
                    ],
                    settings,
                )
                .unwrap();
            study.restore_settings(&snapshot).unwrap();
            check(study.as_ref(), expected);

            #[cfg(feature = "ui")]
            {
                use crate::model::BarData;
                use crate::widget::{Chart, ChartLayoutMode, SavedLayout};
                let mut chart = Chart::new(BarData::from_bars(label_bars()));
                chart.add_indicator(study);
                let mut snapshot = chart.snapshot().unwrap();
                // Keep omissions in the layout document too, rather than resaving defaults.
                snapshot.studies[0].study.inputs = template.inputs;
                let layout = SavedLayout::new(ChartLayoutMode::Single, vec![snapshot]);
                let saved = SavedLayout::from_json(&layout.to_json().unwrap()).unwrap();
                let mut chart = Chart::new(BarData::from_bars(label_bars()));
                let mut existing = PivotPointsHighLow::default();
                existing.set_colors(vec![Color32::RED, Color32::GREEN]);
                existing
                    .set_input("high_text_color", InputValue::Color(Color32::RED))
                    .unwrap();
                existing
                    .set_input("low_text_color", InputValue::Color(Color32::GREEN))
                    .unwrap();
                chart.add_indicator(Box::new(existing));
                chart.restore(&saved.charts[0]).unwrap();
                let restored = chart
                    .indicators()
                    .find(|(_, s)| s.name() == "Pivot Points High Low")
                    .unwrap()
                    .1;
                check(restored, expected);
                assert_eq!(chart.indicators().count(), 1);
            }
        }
    }

    /// The configured wrapper and painter keep selected text and fill colours in either theme
    /// and scale direction, including the original appearance with omitted inputs.
    #[cfg(feature = "widget")]
    #[test]
    fn pivot_label_text_colours_reach_the_painted_labels() {
        use crate::model::BarData;
        use crate::theme::Theme;
        use crate::widget::{Chart, test_frames::shapes};
        for theme in [Theme::light(), Theme::dark()] {
            for inverted in [false, true] {
                for edited in [false, true] {
                    let mut chart = Chart::new(BarData::from_bars(label_bars()));
                    chart.price_scale_mut().options_mut().invert_scale = inverted;
                    let id = chart.add_indicator(Box::new(PivotPointsHighLow::new(1, 1, 1, 1)));
                    let study = chart.indicator_mut(id).unwrap();
                    let mut settings = study.settings();
                    settings.plots[0].color = HIGH_FILL;
                    settings.plots[1].color = LOW_FILL;
                    let inputs = if edited {
                        vec![
                            ("high_text_color".into(), InputValue::Color(HIGH_TEXT)),
                            ("low_text_color".into(), InputValue::Color(LOW_TEXT)),
                        ]
                    } else {
                        vec![]
                    };
                    study.apply_settings(&inputs, settings).unwrap();
                    chart.fit_content();
                    let ctx = egui::Context::default();
                    chart.set_theme(&ctx, &theme);
                    shapes(&ctx, &mut chart, 0.0, vec![]);
                    let painted = shapes(&ctx, &mut chart, 1.0, vec![]);
                    for (caption, foreground, fill) in [
                        ("3.00", if edited { HIGH_TEXT } else { OLD_TEXT }, HIGH_FILL),
                        ("0.00", if edited { LOW_TEXT } else { OLD_TEXT }, LOW_FILL),
                    ] {
                        let text = painted
                            .iter()
                            .find_map(|shape| match shape {
                                egui::Shape::Text(text)
                                    if text.galley.job.text == caption
                                        && text
                                            .galley
                                            .job
                                            .sections
                                            .iter()
                                            .all(|s| s.format.color == foreground) =>
                                {
                                    Some(text)
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| {
                                panic!("missing {caption} in {foreground:?}, inverted={inverted}")
                            });
                        let bounds = text.galley.rect.translate(text.pos.to_vec2());
                        assert!(
                            painted
                                .iter()
                                .any(|shape| matches!(shape, egui::Shape::Rect(rect)
                            if rect.fill == fill && rect.rect.contains_rect(bounds))),
                            "missing fill behind {caption}"
                        );
                    }
                }
            }
        }
    }

    /// Only the newest 500 pivots by confirming bar keep their label, a low confirmed on a bar
    /// being newer than a high confirmed on it; every pivot keeps its value, and a streamed bar
    /// that confirms a pivot moves the window.
    #[test]
    fn pivot_labels_keep_the_newest_500() {
        // Labels and values over both lines.
        fn counts(study: &PivotPointsHighLow, bars: usize) -> (usize, usize) {
            let cells = || (0..2).flat_map(|line| (0..bars).map(move |bar| (line, bar)));
            (
                cells()
                    .filter(|&(line, bar)| study.plot_text(line, bar).is_some())
                    .count(),
                cells()
                    .filter(|&(line, bar)| study.values().value(line, bar).is_some())
                    .count(),
            )
        }
        // Highs at odd bars, lows at even bars from 2, each confirmed on the next bar.
        let bars = flat_bars((0..1203).map(|i| if i % 2 == 1 { 2.0 } else { 1.0 }));
        let mut study = PivotPointsHighLow::new(1, 1, 1, 1);
        study.calculate(&bars[..1202]);
        assert_eq!(counts(&study, 1202), (500, 1200));
        assert_eq!(study.plot_text(0, 701).as_deref(), Some("2.00"));
        assert_eq!(study.plot_text(1, 700), None);
        assert_eq!(study.plot_text(0, 699), None);
        assert_eq!(study.values().value(1, 700), Some(1.0));
        study.update(&bars, 1202);
        assert_eq!(counts(&study, 1203), (500, 1201));
        assert_eq!(study.plot_text(0, 701), None);
        assert_eq!(study.values().value(0, 701), Some(2.0));
        assert_eq!(study.plot_text(1, 702).as_deref(), Some("1.00"));
        assert_eq!(study.plot_text(0, 1201).as_deref(), Some("2.00"));

        // Highs at 6k + 3 confirmed on 6k + 4, lows at 6k confirmed on 6k + 5: by confirming bar
        // the oldest are H3 (bar 4), H9 (10), L6 (11), so H9 loses its label before L6 does.
        let pattern = [1.0, 2.0, 3.0, 4.0, 3.0, 2.0];
        let bars = flat_bars((0..1511).map(|i| pattern[i % 6]));
        let mut study = PivotPointsHighLow::new(1, 1, 1, 5);
        study.calculate(&bars);
        assert_eq!(counts(&study, 1511), (500, 502));
        assert_eq!(study.plot_text(0, 3), None);
        assert_eq!(study.plot_text(0, 9), None);
        assert_eq!(study.plot_text(1, 6).as_deref(), Some("1.00"));
        assert_eq!(study.plot_text(0, 15).as_deref(), Some("4.00"));
        assert_eq!(study.values().value(0, 9), Some(4.0));
    }

    /// Without a precision chosen in the study's settings, a label is the pivot rounded to the
    /// instrument's tick at its price, at the instrument's decimals; a chosen precision writes the
    /// unrounded price, and without a tick the price is written as it is.
    #[test]
    fn pivot_labels_round_to_the_price_step_unless_precision_is_set() {
        use crate::model::Instrument;
        let bars = flat_bars([100.0, 100.35, 100.0]);
        let quarter = Instrument::new("X").with_tick_size(0.25);
        for (instrument, precision, expected) in [
            // 100.35 / 0.25 = 401.4, to 401 ticks: 100.25.
            (Some(quarter.clone()), None, "100.25"),
            (Some(quarter.clone()), Some(3), "100.350"),
            // The tier from 100 gives a 0.5 tick: 200.7 to 201 ticks, 100.5.
            (Some(quarter.with_tick_tier(100.0, 0.5)), None, "100.50"),
            // 20.07 to 20 ticks of 5, no decimals.
            (Some(Instrument::new("X").with_tick_size(5.0)), None, "100"),
            (
                Some(Instrument::new("X").with_tick_size(1e-8)),
                None,
                "100.35000000",
            ),
            (None, None, "100.35"),
        ] {
            let mut study = PivotPointsHighLow::new(1, 1, 1, 1);
            assert_eq!(
                study.set_instrument(instrument.as_ref()),
                instrument.is_some()
            );
            assert!(!study.set_instrument(instrument.as_ref()));
            study.set_label_precision(precision);
            study.calculate(&bars);
            assert_eq!(study.plot_text(0, 1).as_deref(), Some(expected));
        }
    }

    /// A stream of bars confirms exactly the pivots of the batch rule over its finite bars, each
    /// `right` finite bars later, skipping a bar without a price. The PivotsHL rows in
    /// `studies/reference/expected.txt` independently pin the batch rule used as the reference.
    #[test]
    fn swings_confirm_the_pivots_of_the_batch_rule() {
        let highs: Vec<f64> = (0..200u32)
            .map(|i| {
                if i == 90 {
                    f64::NAN
                } else {
                    f64::from(i * 7919 % 31) + 1.0
                }
            })
            .collect();
        let bar = |i: usize, p: f64| {
            Bar::new(
                Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                p,
                p,
                p,
                p,
                1.0,
            )
        };
        let finite: Vec<usize> = (0..highs.len()).filter(|&i| highs[i].is_finite()).collect();
        let prices: Vec<f64> = finite.iter().map(|&i| highs[i]).collect();
        for (left, right) in [(1, 1), (3, 2), (2, 5)] {
            let mut swings = Swings::default();
            let mut streamed = [vec![false; prices.len()], vec![false; prices.len()]];
            for (i, &p) in highs.iter().enumerate() {
                for (line, pivot) in swings
                    .push(i, &bar(i, p), left, right)
                    .into_iter()
                    .enumerate()
                {
                    if let Some((at, price)) = pivot {
                        streamed[line][finite.binary_search(&at).unwrap()] = true;
                        assert_eq!(price, highs[at]);
                    }
                }
            }
            assert_eq!(
                streamed[0],
                pivots(&prices, left, right, true),
                "{left} {right}"
            );
            assert_eq!(
                streamed[1],
                pivots(&prices, left, right, false),
                "{left} {right}"
            );
        }
    }
}
