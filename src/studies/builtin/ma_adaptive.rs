//! Moving Average Adaptive indicator.
//!
//! An average of the close whose smoothing follows how far price moved over the period, measured
//! against the volatility of its logarithmic returns: a move large against that volatility pulls
//! the average toward the close, a small one leaves it nearly unchanged.
//!
//! # Formula
//!
//! ```text
//! r[t]     = ln(Close[t] / Close[t-1])
//! sigma[t] = population standard deviation of r over the last N bars
//! Z[t]     = ln(Close[t] / Close[t-N]) / (sigma[t] * sqrt(N))
//! alpha[t] = min(0.1 * |Z[t]|, 1)
//! MAA[t]   = MAA[t-1] + alpha[t] * (Close[t] - MAA[t-1])
//! ```
//!
//! The first value is on bar N and starts from the close of bar N - 1. A bar where Z is undefined,
//! such as a window without movement or one holding a zero close or a change of sign, has no value, and
//! the average starts again from that bar's close. A move without volatility takes the close.
//!
//! # Default parameters
//!
//! `MovingAverageAdaptive::new(10)`.
//!
//! # Example
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{Indicator, MovingAverageAdaptive};
//!
//! let mut maa = MovingAverageAdaptive::new(10);
//! maa.calculate(&bars);
//! assert!(maa.values().value(0, 9).is_none());
//! assert!(maa.values().value(0, 10).is_some());
//! ```

use crate::model::Bar;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;
use std::collections::VecDeque;

/// Moving Average Adaptive: an average of the close smoothed by the volatility of its logarithmic
/// returns. Overlay indicator drawn on the price chart.
#[derive(Clone, Debug)]
pub struct MovingAverageAdaptive {
    period: usize,
    values: IndicatorValues,
    stepper: Stepper<State>,
    color: Color32,
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    /// The latest finite closes, oldest first: up to N + 1 while a value is computed, then N.
    closes: VecDeque<f64>,
    /// The logarithmic returns between consecutive closes, the latest N.
    returns: VecDeque<f64>,
    /// The latest value, or the latest close where there was none.
    previous: f64,
}

impl MovingAverageAdaptive {
    /// Create with a lookback of `period` bars, raised to at least 2, the shortest the Period
    /// input accepts.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(2),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            color: Color32::from_rgb(171, 71, 188),
            visible: true,
        }
    }

    /// Set the line colour.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// Construct with the conventional default period of 10.
impl Default for MovingAverageAdaptive {
    fn default() -> Self {
        Self::new(10)
    }
}

impl Indicator for MovingAverageAdaptive {
    crate::studies::inputs::study_inputs!(self;
        period: length("Period", 2, 10_000)
    ; {});

    fn name(&self) -> &str {
        "Moving Average Adaptive"
    }

    fn desc(&self) -> &str {
        "Moving Average Adaptive - Smoothing weighted by the volatility of logarithmic returns"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let period = self.period;
        let n = period as f64;
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let close = bar.close;
                if !close.is_finite() {
                    return IndicatorValue::None;
                }
                if let Some(&last) = state.closes.back() {
                    state.returns.push_back((close / last).ln());
                    if state.returns.len() > period {
                        state.returns.pop_front();
                    }
                }
                state.closes.push_back(close);
                // N + 1 closes supply the move over N bars and N returns.
                if state.closes.len() <= period {
                    state.previous = close;
                    return IndicatorValue::None;
                }
                let first = state.closes.pop_front().unwrap();
                let mean = state.returns.iter().sum::<f64>() / n;
                let squares: f64 = state.returns.iter().map(|r| (r - mean).powi(2)).sum();
                let deviation = (squares / n).sqrt();
                let z = (close / first).ln() / (deviation * n.sqrt());
                // `f64::min` would turn a NaN weight into 1, so an undefined Z is caught first.
                if z.is_nan() {
                    state.previous = close;
                    return IndicatorValue::None;
                }
                let alpha = (0.1 * z.abs()).min(1.0);
                let value = (close - state.previous) * alpha + state.previous;
                state.previous = value;
                IndicatorValue::Single(value)
            });
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(&color) = colors.first() {
            self.color = color;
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

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        vec![format!("MAA({})", self.period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::test_support::make_bar;

    /// Each step weighs the move over the period against the population deviation of the
    /// logarithmic returns, from the previous close; a bar whose weight is undefined has no value
    /// and starts the average again from its close.
    #[test]
    fn smoothing_follows_the_volatility_of_logarithmic_returns() {
        // Bar 2 of the first row: returns ln 1.01 and ln(103/101), deviation half their
        // difference, Z = ln 1.03 / (deviation * sqrt 2) = 4.32819, so 101 + 2 * 0.432819.
        let usual = [
            None,
            None,
            Some(101.86564197042087),
            Some(101.87201713381407),
            Some(102.21958398914964),
            Some(102.30459315213852),
            Some(102.70495708018977),
            Some(102.96877131374114),
        ];
        type Row<'a> = (&'a str, &'a [f64], &'a [Option<f64>]);
        let rows: [Row; 3] = [
            (
                "usual",
                &[100.0, 101.0, 103.0, 102.0, 106.0, 104.0, 109.0, 107.0],
                &usual,
            ),
            // Z = 0 / 0 on bars 2 and 3; bar 4 restarts from 100 with Z = sqrt 2.
            (
                "flat",
                &[100.0, 100.0, 100.0, 100.0, 101.0],
                &[
                    None,
                    None,
                    None,
                    None,
                    Some(100.0 + 0.1 * std::f64::consts::SQRT_2),
                ],
            ),
            // The zero close puts infinite returns in the windows of bars 2 and 3; bars 4 and 5
            // move far beyond their deviation and take the close.
            (
                "zero close",
                &[100.0, 0.0, 101.0, 102.0, 103.0, 104.0],
                &[None, None, None, None, Some(103.0), Some(104.0)],
            ),
        ];
        let close = |g: &Option<f64>, w: &Option<f64>| match (g, w) {
            (Some(g), Some(w)) => (g - w).abs() <= 1e-12 * w.abs(),
            (g, w) => g == w,
        };
        let mut failures = Vec::new();
        for (label, closes, want) in rows {
            let bars: Vec<Bar> = closes.iter().map(|&c| make_bar(c)).collect();
            let mut study = MovingAverageAdaptive::new(2);
            study.calculate(&bars);
            let got: Vec<Option<f64>> = (0..bars.len())
                .map(|i| study.values().value(0, i))
                .collect();
            if got.len() != want.len() || !got.iter().zip(want).all(|(g, w)| close(g, w)) {
                failures.push(format!("{label}: {got:?}, want {want:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
