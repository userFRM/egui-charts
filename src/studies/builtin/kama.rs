//! Kaufman Adaptive Moving Average (KAMA) indicator.
//!
//! KAMA is an adaptive moving average that adjusts its smoothing speed based
//! on the market's efficiency ratio. In trending markets it becomes more
//! responsive; in choppy, ranging markets it slows down to filter noise.
//!
//! # Formula
//!
//! ```text
//! Efficiency Ratio (ER) = |Close - Close[N]| / Sum(|Close[i] - Close[i-1]|, N)
//! Smoothing Constant (SC) = [ER * (fast_sc - slow_sc) + slow_sc]^2
//! KAMA[t] = KAMA[t-1] + SC * (Close[t] - KAMA[t-1])
//! ```
//!
//! KAMA starts at the close of bar N, the first bar with an efficiency ratio. A volatility
//! sum within 1e-10 of zero gives an efficiency ratio of 0.
//!
//! A supplied source replaces the close. Missing or non-finite linked outputs restart the
//! average, which seeds from the source at the first efficiency ratio after the gap. A missing
//! source on a bar whose own prices are non-finite is skipped, as in direct calculation.
//!
//! # Default parameters
//!
//! `KAMA::new(10)` with fast period 2 and slow period 30.
//!
//! # Example
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{KAMA, Indicator};
//!
//! let mut kama = KAMA::new(10);
//! kama.calculate(&bars);
//! ```

use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;
use std::collections::VecDeque;

/// Kaufman Adaptive Moving Average indicator.
///
/// Adapts its smoothing speed to market conditions via the efficiency
/// ratio. Overlay indicator drawn on the price chart.
#[derive(Clone, Debug)]
pub struct KAMA {
    /// Period for Efficiency Ratio calculation.
    period: usize,
    /// Fastest EMA period (typically 2).
    fast_period: usize,
    /// Slowest EMA period (typically 30).
    slow_period: usize,
    values: IndicatorValues,
    stepper: Stepper<State>,
    color: Color32,
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    closes: VecDeque<f64>,
    volatility: f64,
    kama: Option<f64>,
}

/// A volatility sum at or below this is a flat window, whose efficiency ratio is 0.
const FLAT: f64 = 1e-10;

/// The close assigned to a missing source on a finite price bar, to restart its average.
const RESTART: f64 = f64::INFINITY;

impl KAMA {
    /// Create a new KAMA indicator.
    ///
    /// # Arguments
    /// * `period` -- Efficiency ratio lookback period (default: 10).
    ///
    /// Fast/slow periods default to 2 and 30 respectively. Use
    /// [`with_periods`](Self::with_periods) to customise.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            fast_period: 2,
            slow_period: 30,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            color: palette::BLUE,
            visible: true,
        }
    }

    /// Set custom fast and slow EMA periods.
    pub fn with_periods(mut self, fast: usize, slow: usize) -> Self {
        self.fast_period = fast.max(1);
        self.slow_period = slow.max(1);
        self
    }

    /// Set a custom line colour (builder pattern).
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for KAMA {
    fn default() -> Self {
        Self::new(10)
    }
}

impl KAMA {
    /// Step through the bars, clearing the state at marked source gaps when `restarts` is set.
    fn run(&mut self, data: &[Bar], from: usize, restarts: bool) {
        let fast = 2.0 / (self.fast_period as f64 + 1.0);
        let slow = 2.0 / (self.slow_period as f64 + 1.0);
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let close = bar.close;
                if !close.is_finite() {
                    if restarts && close == RESTART {
                        *state = State::default();
                    }
                    return IndicatorValue::None;
                }
                if let Some(previous) = state.closes.back() {
                    state.volatility += (close - previous).abs();
                }
                state.closes.push_back(close);
                // N + 1 closes supply exactly N price changes.
                if state.closes.len() <= self.period {
                    return IndicatorValue::None;
                }
                let first = state.closes.pop_front().unwrap();
                let er = if state.volatility > FLAT {
                    (close - first).abs() / state.volatility
                } else {
                    0.0
                };
                let sc = (er * (fast - slow) + slow).powi(2);
                state.volatility =
                    (state.volatility - (state.closes.front().unwrap() - first).abs()).max(0.0);
                let next = state
                    .kama
                    .map_or(close, |previous| previous + sc * (close - previous));
                state.kama = Some(next);
                IndicatorValue::Single(next)
            });
    }
}

impl Indicator for KAMA {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("ER length", 1, usize::MAX),
        fast_period: length("Fast length", 1, usize::MAX),
        slow_period: length("Slow length", 1, usize::MAX)
    ; {});

    fn name(&self) -> &str {
        "KAMA"
    }

    fn desc(&self) -> &str {
        "Kaufman Adaptive Moving Average - Adjusts smoothing based on market efficiency"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.run(data, from, false);
    }

    /// Use the aligned source in place of the close. A missing or non-finite source on a finite
    /// price bar restarts the average, which seeds at the next efficiency ratio. A missing
    /// source on a non-finite price bar is skipped.
    fn update_source(&mut self, data: &[Bar], from: usize, source: &[f64]) {
        let bars: Vec<_> = data
            .iter()
            .enumerate()
            .map(|(at, bar)| {
                let priced = [bar.open, bar.high, bar.low, bar.close]
                    .iter()
                    .all(|price| price.is_finite());
                let close = match source.get(at).copied().filter(|value| value.is_finite()) {
                    Some(value) => value,
                    None if priced => RESTART,
                    None => f64::NAN,
                };
                Bar {
                    close,
                    ..bar.clone()
                }
            })
            .collect();
        self.run(&bars, from, true);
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
        if !colors.is_empty() {
            self.color = colors[0];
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
        vec![format!(
            "KAMA({}, {}, {})",
            self.period, self.fast_period, self.slow_period
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::test_support::make_bar;
    use crate::studies::{ConfiguredStudy, StudyTemplate};

    /// A missing linked output restarts the efficiency window and the average. For length 2
    /// on [1, 2, missing, 4, 5, 6, 7], the first ratio after the gap is at 6, which seeds KAMA;
    /// the next ratio is 1, so the next value is 6 + (2/3)^2 * (7 - 6) = 58/9.
    #[test]
    fn a_linked_source_restarts_where_it_has_no_value() {
        let bars = vec![make_bar(100.0); 7];
        let column = [1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0, 7.0];
        let expected = [None, None, None, None, None, Some(6.0), Some(58.0 / 9.0)];
        let check = |study: &dyn Indicator, expected: &[Option<f64>]| {
            assert_eq!(study.values().len(), expected.len());
            for (at, &want) in expected.iter().enumerate() {
                let got = study.values().value(0, at);
                match (got, want) {
                    (None, None) => {}
                    (Some(got), Some(want)) => assert!(
                        (got - want).abs() <= 1e-12 * want.abs(),
                        "bar {at}: got {got}, want {want}"
                    ),
                    _ => panic!("bar {at}: got {got:?}, want {want:?}"),
                }
            }
        };
        let mut study = ConfiguredStudy::new(Box::new(KAMA::new(2)));
        study.update_source(&bars, 0, &column);
        check(&study, &expected);
        let mut restored = StudyTemplate::from_study(&study).create().unwrap();
        restored.update_source(&bars, 0, &column);
        check(restored.as_ref(), &expected);

        let mut streaming = KAMA::new(2);
        for len in 1..=bars.len() {
            streaming.update_source(&bars[..len], len - 1, &column[..len]);
            check(&streaming, &expected[..len]);
        }
        let mut corrected = column;
        corrected[6] = 8.0;
        streaming.update_source(&bars, 6, &corrected);
        let mut expected_correction = expected;
        expected_correction[6] = Some(62.0 / 9.0);
        check(&streaming, &expected_correction);

        // A missing output after a seed must clear the smoother as well as the window.
        study.update_source(&bars, 0, &[1.0, 2.0, 3.0, f64::INFINITY, 5.0, 6.0, 7.0]);
        check(
            &study,
            &[None, None, Some(3.0), None, None, None, Some(7.0)],
        );
        study.update_source(&bars, 0, &column[..2]);
        check(&study, &[None; 7]);

        // A non-finite price bar still follows the direct-input skip policy.
        let priced: Vec<_> = column.into_iter().map(make_bar).collect();
        study.update_source(&priced, 0, &column);
        check(
            &study,
            &[
                None,
                None,
                None,
                Some(4.0),
                Some(4.444444444444445),
                Some(5.135802469135803),
                Some(5.964334705075446),
            ],
        );
    }

    /// Expected values from Kaufman's definition (n price changes per
    /// efficiency ratio), starting at the close of bar n and taking an ER of 0 for a volatility
    /// sum within 1e-10 of zero; fast 2, slow 30.
    #[test]
    fn calculate_matches_kaufman_reference() {
        // (name, period, closes, expected KAMA per bar)
        type Case = (&'static str, usize, &'static [f64], &'static [Option<f64>]);
        let cases: &[Case] = &[
            (
                "choppy",
                4,
                &[10.0, 11.0, 10.5, 12.0, 11.0, 13.0, 12.5, 14.0, 13.0, 13.5],
                &[
                    None,
                    None,
                    None,
                    None,
                    Some(11.0),
                    Some(11.186509423054689),
                    Some(11.308998607901609),
                    Some(11.559947166441425),
                    Some(11.694238878019066),
                    Some(11.735160277014124),
                ],
            ),
            (
                "trend",
                3,
                &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
                &[
                    None,
                    None,
                    None,
                    Some(4.0),
                    Some(4.444444444444445),
                    Some(5.135802469135803),
                ],
            ),
            (
                "flat",
                3,
                &[7.0; 5],
                &[None, None, None, Some(7.0), Some(7.0)],
            ),
            ("short", 5, &[1.0, 2.0, 3.0], &[None, None, None]),
            // The NaN close has no value; the next efficiency ratio spans the closes around it.
            (
                "NaN close",
                2,
                &[1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0, 7.0],
                &[
                    None,
                    None,
                    None,
                    Some(4.0),
                    Some(4.444444444444445),
                    Some(5.135802469135803),
                    Some(5.964334705075446),
                ],
            ),
            (
                "flat window",
                2,
                &[0.0, 0.0, 2.9103830456733704e-11, 5.820766091346741e-11],
                &[
                    None,
                    None,
                    Some(2.9103830456733704e-11),
                    Some(2.922497022970658e-11),
                ],
            ),
        ];

        for (name, period, closes, expected) in cases {
            let data: Vec<Bar> = closes.iter().map(|&c| make_bar(c)).collect();
            let mut kama = KAMA::new(*period);
            for len in 0..=data.len() {
                kama.update(&data[..len], len.saturating_sub(1));
            }
            assert_eq!(kama.values.len(), expected.len(), "{name}");
            for (i, (got, want)) in kama
                .values
                .to_rows()
                .iter()
                .zip(expected.iter())
                .enumerate()
            {
                match (got, want) {
                    (IndicatorValue::None, None) => {}
                    (IndicatorValue::Single(g), Some(w)) => {
                        assert!(
                            (g - w).abs() <= 1e-12 * w.abs(),
                            "{name}[{i}]: got {g}, want {w}"
                        )
                    }
                    _ => panic!("{name}[{i}]: got {got:?}, want {want:?}"),
                }
            }
        }
    }
}
