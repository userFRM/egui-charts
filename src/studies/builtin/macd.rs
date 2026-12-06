//! Moving Average Convergence Divergence (MACD) indicator.
//!
//! MACD is a trend-following momentum indicator that shows the
//! relationship between two moving averages of closing prices,
//! exponential by default. It consists of three output lines plotted in
//! a separate sub-pane.
//!
//! # Components
//!
//! 1. **MACD line** = EMA(fast) - EMA(slow)
//! 2. **Signal line** = EMA(MACD line, signal_period)
//! 3. **Histogram** = MACD line - Signal line
//!
//! # Default parameters
//!
//! `MACD::new(12, 26, 9)` -- the classic (12, 26, 9) setting.
//!
//! # Interpretation
//!
//! - MACD crossing above signal: bullish momentum.
//! - MACD crossing below signal: bearish momentum.
//! - Histogram shrinking toward zero: momentum slowing.
//! - Divergence between MACD and price: potential reversal.
//!
//! Alert conditions fire when the histogram turns: from at or below zero to above it, and from
//! at or above zero to below it.
//!
//! # Averages
//!
//! Each exponential average starts from the simple average of its first values. The MACD line
//! starts once both averages have a value, on bar `max(fast, slow) - 1`. The signal, simple or
//! exponential, averages only MACD values, so it and the histogram start `signal - 1` bars later
//! (bar 33 with 12, 26 and 9). A bar with a non-finite close has no value and is skipped by the
//! averages.
//!
//! # Default colours
//!
//! - MACD line: blue ([`palette::BLUE`](crate::studies::palette::BLUE))
//! - Signal line: orange ([`palette::ORANGE`](crate::studies::palette::ORANGE))
//! - Histogram: teal above zero and red below, with lighter tints where it falls above zero or
//!   rises below it. Each of the four states has its own colour in the Style tab; a flat or
//!   first column counts as falling.
//!
//! # Example
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{MACD, Indicator, IndicatorValue};
//!
//! let mut macd = MACD::new(12, 26, 9);
//! macd.calculate(&bars);
//!
//! if let IndicatorValue::Multiple(vals) = &macd.values().to_rows()[50] {
//!     let (macd_line, signal, histogram) = (vals[0], vals[1], vals[2]);
//! }
//! ```

use super::price_oscillator::{Mean, OscillatorAverage};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Moving Average Convergence Divergence (MACD) indicator.
///
/// A three-line momentum oscillator: MACD line, signal line, and histogram.
/// Drawn in a separate sub-pane (`is_overlay = false`).
#[derive(Clone, Debug)]
pub struct MACD {
    fast_period: usize,
    slow_period: usize,
    signal_period: usize,
    first_seed: bool,
    /// Formula of the fast and slow averages.
    oscillator_average: OscillatorAverage,
    /// Formula of the signal line.
    signal_average: OscillatorAverage,
    values: IndicatorValues,
    stepper: Stepper<[Mean; 3]>,
    colors: Vec<Color32>,
    visible: bool,
}

impl MACD {
    /// Create a new MACD indicator.
    ///
    /// # Arguments
    /// * `fast_period` -- Period for the fast EMA (default: 12).
    /// * `slow_period` -- Period for the slow EMA (default: 26).
    /// * `signal_period` -- Period for the signal-line EMA (default: 9).
    pub fn new(fast_period: usize, slow_period: usize, signal_period: usize) -> Self {
        Self {
            fast_period: fast_period.max(1),
            slow_period: slow_period.max(1),
            signal_period: signal_period.max(1),
            first_seed: false,
            oscillator_average: OscillatorAverage::Exponential,
            signal_average: OscillatorAverage::Exponential,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: vec![
                palette::BLUE,           // MACD line
                palette::ORANGE,         // Signal line
                palette::HISTOGRAM_TEAL, // Histogram: positive and rising
                palette::LIGHT_TEAL,
                palette::HISTOGRAM_RED,
                palette::LIGHT_RED,
            ],
            visible: true,
        }
    }

    pub(crate) fn seeded_from_first(mut self, first: bool) -> Self {
        self.first_seed = first;
        self
    }

    /// Choose the formula of the fast and slow averages and of the signal line; both exponential
    /// by default.
    pub fn with_averages(
        mut self,
        oscillator: OscillatorAverage,
        signal: OscillatorAverage,
    ) -> Self {
        self.oscillator_average = oscillator;
        self.signal_average = signal;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for MACD {
    fn default() -> Self {
        Self::new(12, 26, 9)
    }
}

impl Indicator for MACD {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        fast_period: length("Fast period", 1, usize::MAX),
        slow_period: length("Slow period", 1, usize::MAX),
        signal_period: length("Signal period", 1, usize::MAX),
        oscillator_average: choice("Oscillator MA", [OscillatorAverage::Exponential, OscillatorAverage::Simple]),
        signal_average: choice("Signal MA", [OscillatorAverage::Exponential, OscillatorAverage::Simple])
    ; {});

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: if line == 2 {
                crate::studies::PlotType::Columns
            } else {
                crate::studies::PlotType::Line
            },
            visible: true,
        }
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        if line != 2 {
            return None;
        }
        histogram_color(&self.values, bar, &self.colors[2..])
    }

    fn plot_variants(&self, line: usize) -> Vec<crate::studies::PlotVariant> {
        histogram_variants(line, &self.colors[3..])
    }

    fn plot_variant(&self, line: usize, bar: usize) -> Option<usize> {
        histogram_variant(&self.values, line, bar)
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn name(&self) -> &str {
        "MACD"
    }

    fn desc(&self) -> &str {
        "MACD - Trend-following momentum indicator"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let seed = |length| if self.first_seed { 1 } else { length };
        self.stepper
            .run(data, from, &mut self.values, |means, bar| {
                if !bar.close.is_finite() {
                    return IndicatorValue::None;
                }
                let average = self.oscillator_average;
                let macd = means[0].next_seeded(
                    average,
                    bar.close,
                    self.fast_period,
                    seed(self.fast_period),
                ) - means[1].next_seeded(
                    average,
                    bar.close,
                    self.slow_period,
                    seed(self.slow_period),
                );
                // Either average still filling its window.
                if !macd.is_finite() {
                    return IndicatorValue::None;
                }
                let signal = means[2].next_seeded(
                    self.signal_average,
                    macd,
                    self.signal_period,
                    seed(self.signal_period),
                );
                IndicatorValue::Multiple(vec![macd, signal, macd - signal])
            });
    }

    fn is_incremental(&self) -> bool {
        true
    }

    /// Histogram turns, keeping the upward condition first so saved alerts keep their direction.
    fn alert_conditions(&self) -> Vec<String> {
        ["Falling to rising", "Rising to falling"]
            .map(str::to_owned)
            .into()
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let histogram = self.values.value(2, bar)?;
        let before = self.values.value(2, bar.checked_sub(1)?)?;
        match condition {
            0 => Some(before <= 0.0 && histogram > 0.0),
            1 => Some(before >= 0.0 && histogram < 0.0),
            _ => None,
        }
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.clone()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if colors.len() >= 3 {
            self.colors = colors;
            if self.colors.len() < 6 {
                self.colors.truncate(3);
            }
            self.colors.resize(6, self.colors[2]);
        } else if !colors.is_empty() {
            self.colors = vec![colors[0]; 6];
        }
    }

    fn set_color(&mut self, line: usize, color: Color32) {
        match line {
            0 | 1 => self.colors[line] = color,
            2 => self.colors[2..].fill(color),
            _ => {}
        }
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            height: None,
            range: None,
            levels: vec![(0.0, palette::MUTED.gamma_multiply_u8(128), "Zero Line")],
            fill_between_levels: false,
        }
    }

    fn is_overlay(&self) -> bool {
        false // MACD is drawn in separate pane
    }

    fn line_count(&self) -> usize {
        3
    }

    fn line_names(&self) -> Vec<String> {
        vec![
            format!(
                "MACD({},{},{})",
                self.fast_period, self.slow_period, self.signal_period
            ),
            "Signal".to_string(),
            "Histogram".to_string(),
        ]
    }

    /// The histogram, then the MACD and signal lines.
    fn legend_lines(&self) -> Vec<usize> {
        vec![2, 0, 1]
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
}

/// Names of the histogram states after the one its plot colour paints (rising at or above
/// zero), in the order of the shades that follow the plot colour.
const HISTOGRAM_STATES: [&str; 3] = [
    "Falling above zero",
    "Falling below zero",
    "Rising below zero",
];

/// The state of the histogram in output line 2 at `bar`: 0 rising at or above zero, 1 falling,
/// level or first at or above zero, 2 falling, level or first below zero, 3 rising below zero.
/// Bars without a value are skipped when finding the previous one.
fn histogram_state(values: &IndicatorValues, bar: usize) -> Option<usize> {
    let value = values.value(2, bar)?;
    let previous = (0..bar).rev().find_map(|bar| values.value(2, bar));
    Some(if value >= 0.0 {
        usize::from(!previous.is_some_and(|p| value > p))
    } else {
        2 + usize::from(previous.is_some_and(|p| value > p))
    })
}

/// Column colour of a histogram in output line 2 from `shades`, one per [`histogram_state`].
pub(super) fn histogram_color(
    values: &IndicatorValues,
    bar: usize,
    shades: &[Color32],
) -> Option<Color32> {
    shades.get(histogram_state(values, bar)?).copied()
}

/// The states of histogram plot `line` beside its plot colour, coloured from `shades`, the
/// three shades after the plot colour. Other plots have none.
pub(super) fn histogram_variants(
    line: usize,
    shades: &[Color32],
) -> Vec<crate::studies::PlotVariant> {
    if line != 2 {
        return Vec::new();
    }
    HISTOGRAM_STATES
        .into_iter()
        .zip(shades)
        .map(|(name, &color)| crate::studies::PlotVariant::new(name, color))
        .collect()
}

/// The [`histogram_variants`] state of plot `line` at `bar`, or `None` for its plot colour,
/// another plot and a bar without a value.
pub(super) fn histogram_variant(
    values: &IndicatorValues,
    line: usize,
    bar: usize,
) -> Option<usize> {
    if line != 2 {
        return None;
    }
    histogram_state(values, bar)?.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::ConfiguredStudy;

    /// Leaving zero fires a turn; touching it does not. The simple averages give exact
    /// histograms of missing, missing, 1, 0, 1.
    #[test]
    fn alert_conditions_fire_where_the_histogram_turns_through_zero() {
        let bars = |closes: Vec<f64>| -> Vec<Bar> {
            closes
                .into_iter()
                .map(|close| Bar {
                    close,
                    ..crate::studies::test_support::make_range_bar(close + 1.0, close - 1.0, close)
                })
                .collect()
        };
        let mut study = MACD::default();
        study.calculate(&bars([100.0; 40].into_iter().chain([99.0]).collect()));
        assert_eq!(
            study.alert_conditions(),
            ["Falling to rising", "Rising to falling"]
        );
        for (condition, expected) in [(0, vec![]), (1, vec![40])] {
            let got: Vec<_> = (0..41)
                .filter(|&bar| study.alert_condition(condition, bar) == Some(true))
                .collect();
            assert_eq!(got, expected, "condition {condition}");
        }
        let mut study =
            MACD::new(1, 2, 2).with_averages(OscillatorAverage::Simple, OscillatorAverage::Simple);
        study.calculate(&bars(vec![100.0, 100.0, 104.0, 108.0, 116.0]));
        for (condition, expected) in [
            (0, [None, None, None, Some(false), Some(true)]),
            (1, [None, None, None, Some(false), Some(false)]),
        ] {
            let got: Vec<_> = (0..5)
                .map(|bar| study.alert_condition(condition, bar))
                .collect();
            assert_eq!(got, expected, "condition {condition}");
        }
        assert_eq!(study.alert_condition(2, 4), None);
    }

    #[test]
    fn histogram_palette_survives_edits_and_saved_explicit_colours() {
        let study = MACD {
            values: [1.0, 2.0, 1.5, f64::NAN, -1.0, -2.0, -1.5, 0.0]
                .into_iter()
                .map(|value| IndicatorValue::Multiple(vec![0.0, 0.0, value]))
                .collect(),
            ..MACD::default()
        };
        let expected = [
            Some(palette::LIGHT_TEAL),
            Some(palette::HISTOGRAM_TEAL),
            Some(palette::LIGHT_TEAL),
            None,
            Some(palette::HISTOGRAM_RED),
            Some(palette::HISTOGRAM_RED),
            Some(palette::LIGHT_RED),
            Some(palette::HISTOGRAM_TEAL),
        ];
        let colours = |study: &dyn Indicator| -> Vec<_> {
            (0..8).map(|bar| study.plot_color(2, bar)).collect()
        };
        assert_eq!(colours(&study), expected);
        assert_eq!(study.plot_color(0, 1), None);
        let mut configured = ConfiguredStudy::new(Box::new(study.clone()));
        configured
            .apply_settings(&[], configured.settings())
            .unwrap();
        assert_eq!(colours(&configured), expected);
        let mut settings = configured.settings();
        settings.plots[0].color = Color32::YELLOW;
        configured.apply_settings(&[], settings).unwrap();
        assert_eq!(colours(&configured), expected);
        let snapshot = configured.snapshot_settings();
        configured.set_color(2, Color32::WHITE);
        assert_eq!(configured.plot_color(2, 1), Some(Color32::WHITE));
        configured.restore_settings(&snapshot).unwrap();
        assert_eq!(colours(&configured), expected);
        // A saved single histogram colour stays solid even when it equals the new up colour.
        for color in [palette::UP, palette::HISTOGRAM_TEAL, Color32::YELLOW] {
            let mut legacy = study.clone();
            legacy.set_colors(vec![palette::BLUE, palette::ORANGE, color]);
            assert!(
                (0..8)
                    .filter(|&bar| bar != 3)
                    .all(|bar| legacy.plot_color(2, bar) == Some(color))
            );
            let snapshot = legacy.snapshot_settings();
            configured.restore_settings(&snapshot).unwrap();
            assert_eq!(colours(&configured), colours(&legacy));
        }
    }

    /// Each histogram state has its own colour in the Style tab, saved with the study and its
    /// templates and undone with it. Saves from before keep their look: the four shades under
    /// the default plot colour, every column in an explicit one.
    #[test]
    fn histogram_states_offer_four_saved_colours() {
        use crate::studies::{IndicatorFactory, StudyTemplate};
        use std::collections::HashSet;
        // Sines of different periods give every state in the closes and in the volumes.
        let bars: Vec<Bar> = (0..300)
            .map(|i| {
                let x = f64::from(i);
                let close = 100.0 + 10.0 * (x / 9.0).sin();
                let volume = 1_000.0 + 500.0 * (x / 7.0).sin();
                let time = chrono::DateTime::from_timestamp(i64::from(i) * 60, 0).unwrap();
                Bar::new(time, close, close + 1.0, close - 1.0, close, volume)
            })
            .collect();
        let defaults = [
            palette::HISTOGRAM_TEAL,
            palette::LIGHT_TEAL,
            palette::HISTOGRAM_RED,
            palette::LIGHT_RED,
        ];
        let states = [
            ("Falling above zero", palette::LIGHT_TEAL),
            ("Falling below zero", palette::HISTOGRAM_RED),
            ("Rising below zero", palette::LIGHT_RED),
        ];
        let new = [
            Color32::from_rgb(0, 0, 128),
            Color32::from_rgb(1, 2, 3),
            Color32::from_rgb(1, 2, 4),
            Color32::from_rgb(1, 2, 5),
        ];
        let drawn = |study: &dyn Indicator| -> Vec<Color32> {
            (0..bars.len())
                .filter(|&bar| study.plot_value(2, bar).is_some())
                .map(|bar| study.plot_color(2, bar).unwrap())
                .collect()
        };
        let factory = IndicatorFactory::new();
        for name in ["MACD", "PPO", "PVO"] {
            let mut study = ConfiguredStudy::new(factory.create(name).unwrap());
            study.calculate(&bars);
            let offered: Vec<_> = study.settings().plot_variants[2]
                .iter()
                .map(|variant| (variant.name.clone(), variant.color))
                .collect();
            let wanted: Vec<_> = states.iter().map(|&(n, c)| (n.to_owned(), c)).collect();
            assert_eq!(offered, wanted, "{name}");
            let before = drawn(&study);
            assert_eq!(
                before.iter().copied().collect::<HashSet<_>>(),
                defaults.into_iter().collect(),
                "{name}"
            );
            // Each control recolours exactly the columns of its own state.
            let recoloured: Vec<_> = before
                .iter()
                .map(|colour| new[defaults.iter().position(|d| d == colour).unwrap()])
                .collect();
            let opening = study.snapshot_settings();
            let mut edited = study.settings();
            edited.plots[2].color = new[0];
            for (variant, &colour) in edited.plot_variants[2].iter_mut().zip(&new[1..]) {
                variant.color = colour;
            }
            study.apply_settings(&[], edited).unwrap();
            study.calculate(&bars);
            assert_eq!(drawn(&study), recoloured, "{name}");
            let mut restored = StudyTemplate::from_study(&study).create().unwrap();
            restored.calculate(&bars);
            assert_eq!(drawn(restored.as_ref()), recoloured, "{name} template");
            let changed = study.snapshot_settings();
            study.restore_settings(&opening).unwrap();
            study.calculate(&bars);
            assert_eq!(drawn(&study), before, "{name} undo");
            study.restore_settings(&changed).unwrap();
            study.calculate(&bars);
            assert_eq!(drawn(&study), recoloured, "{name} redo");
            // Older saves omitted the states or listed none for each plot.
            for variants in [Vec::new(), vec![Vec::new(); 3]] {
                for saved in [palette::HISTOGRAM_TEAL, Color32::BLACK] {
                    let mut old = StudyTemplate::from_study(&ConfiguredStudy::new(
                        factory.create(name).unwrap(),
                    ));
                    old.settings.plots[2].color = saved;
                    old.settings.plots[2].width = 3.5;
                    old.settings.plot_variants = variants.clone();
                    let mut restored = old.create().unwrap();
                    restored.calculate(&bars);
                    let expected = if saved == palette::HISTOGRAM_TEAL {
                        before.clone()
                    } else {
                        vec![saved; before.len()]
                    };
                    assert_eq!(drawn(restored.as_ref()), expected, "{name} saved before");
                    let widths: Vec<_> = restored
                        .plot_variants(2)
                        .iter()
                        .map(|variant| variant.width)
                        .collect();
                    assert_eq!(widths, [3.5; 3], "{name} saved width");
                }
            }
        }
        // Saved on origin/main 46b1b4b27 with the Histogram colour edited to purple at width 2.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"MACD","inputs":[["fast_period",{"Length":12}],["slow_period",{"Length":26}],["signal_period",{"Length":9}],["oscillator_average",{"Choice":0}],["signal_average",{"Choice":0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}],["closes_only",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MACD.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[156,39,176,255],"width":2.0,"pattern":"Solid","plot_type":"Columns","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#).unwrap();
        let mut restored = saved.create().unwrap();
        restored.calculate(&bars);
        // The histogram starts on bar 33 with lengths 12, 26 and 9.
        let purple = Color32::from_rgb(156, 39, 176);
        assert_eq!(drawn(restored.as_ref()), vec![purple; bars.len() - 33]);
        let widths: Vec<_> = restored
            .plot_variants(2)
            .iter()
            .map(|variant| variant.width)
            .collect();
        assert_eq!(widths, [2.0; 3]);
    }
}
