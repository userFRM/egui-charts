//! Parabolic SAR (Stop and Reverse) Indicator
//!
//! Developed by J. Welles Wilder Jr., the Parabolic SAR provides potential
//! entry and exit points by plotting a trailing stop-and-reverse point.
//!
//! # Formula
//! SARn+1 = SARn + AF * (EP - SARn)
//! Where:
//! - AF = Acceleration Factor (starts at initial_af, increases by af_step up to max_af)
//! - EP = Extreme Point (highest high in uptrend, lowest low in downtrend)
//!
//! # Interpretation
//! - SAR below price: Uptrend (SAR acts as support/trailing stop)
//! - SAR above price: Downtrend (SAR acts as resistance/trailing stop)
//! - When price crosses SAR: Trend reversal signal
//!
//! The SAR is one line, drawn as crosses: from the second bar with finite prices on, each bar
//! with finite prices has a value, below the price in an uptrend and above it in a downtrend.
//!
//! # Example
//! ```
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{ParabolicSAR, Indicator};
//!
//! let mut psar = ParabolicSAR::new(0.02, 0.02, 0.2);
//! psar.calculate(&bars);
//! ```

use super::clamp_param;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Parabolic SAR indicator
#[derive(Clone, Debug)]
pub struct ParabolicSAR {
    initial_af: f64,
    af_step: f64,
    max_af: f64,
    values: IndicatorValues,
    stepper: Stepper<State>,
    color: Color32,
    visible: bool,
}

impl ParabolicSAR {
    /// Create a new Parabolic SAR indicator
    ///
    /// # Arguments
    /// * `initial_af` - Starting acceleration factor (typically 0.02)
    /// * `af_step` - AF increment (typically 0.02)
    /// * `max_af` - Max AF (typically 0.2)
    ///
    /// Each factor is clamped into 0 to 1 independently of the others, NaN to 0. A
    /// `max_af` below `initial_af` caps the factor from the first new extreme on.
    pub fn new(initial_af: f64, af_step: f64, max_af: f64) -> Self {
        Self {
            initial_af: clamp_param(initial_af, 0.0, 1.0),
            af_step: clamp_param(af_step, 0.0, 1.0),
            max_af: clamp_param(max_af, 0.0, 1.0),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            color: palette::BLUE,
            visible: true,
        }
    }

    /// Set the colour of the SAR crosses.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    /// For each bar of `bars`, its SAR, the SAR the next bar takes unless it reverses (known at
    /// this bar's close) and whether the trend is up, or `None` where the SAR has no value, replaying
    /// the steps [`calculate`](Indicator::calculate) runs on `bars`.
    #[cfg(feature = "strategies")]
    pub(crate) fn steps(&self, bars: &[Bar]) -> Vec<Option<Forecast>> {
        let mut state = State::default();
        bars.iter()
            .map(|bar| {
                let current = step(self.initial_af, self.af_step, self.max_af, &mut state, bar)?;
                let (previous, before) = (state.previous?, state.before_previous?);
                Some(Forecast {
                    current,
                    next: next_sar(&state, previous, before),
                    up: state.up,
                })
            })
            .collect()
    }

    /// The SAR each bar of `bars` forecasts for the next one with forecast stops, `None` on the
    /// first bar with finite prices and on bars without them, which leave the calculation as it
    /// was. Unlike [`calculate`](Indicator::calculate), the factors are used as given, without
    /// the inputs' range; the forecast is the SAR the next bar is tested against.
    #[cfg(feature = "strategies")]
    pub(crate) fn forecasts(
        start: f64,
        increment: f64,
        maximum: f64,
        bars: &[Bar],
    ) -> Vec<Option<Forecast>> {
        let mut state = State::default();
        bars.iter()
            .map(|bar| {
                let current = step(start, increment, maximum, &mut state, bar)?;
                Some(Forecast {
                    current,
                    next: state.sar + state.af * (state.ep - state.sar),
                    up: state.up,
                })
            })
            .collect()
    }
}

/// Construct with the conventional default parameters.
impl Default for ParabolicSAR {
    fn default() -> Self {
        Self::new(0.02, 0.02, 0.2)
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    previous: Option<[f64; 3]>,
    before_previous: Option<[f64; 2]>,
    sar: f64,
    ep: f64,
    af: f64,
    up: bool,
}

/// One bar of [`ParabolicSAR::steps`] or [`ParabolicSAR::forecasts`].
#[cfg(feature = "strategies")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Forecast {
    /// The bar's SAR.
    pub current: f64,
    /// The SAR for the next bar, known at this bar's close: from
    /// [`forecasts`](ParabolicSAR::forecasts) the value it is tested against, from
    /// [`steps`](ParabolicSAR::steps) the value it takes unless it reverses.
    pub next: f64,
    /// Whether the trend is up after this bar.
    pub up: bool,
}

/// The SAR the next bar takes unless it reverses: the forecast limited to the last two bars.
#[cfg(feature = "strategies")]
fn next_sar(state: &State, previous: [f64; 3], before: [f64; 2]) -> f64 {
    let candidate = state.sar + state.af * (state.ep - state.sar);
    if state.up {
        candidate.min(previous[1]).min(before[1])
    } else {
        candidate.max(previous[0]).max(before[0])
    }
}

/// One bar of the SAR: its value, or `None` on the first bar with finite prices and on bars
/// without them. A bar without them leaves `state` as it was.
///
/// The second bar with finite prices starts an uptrend only above the first close, from the
/// first bar's low (high in a downtrend) moved by `start` toward the bar's own high (low).
/// Every bar, that one included, is tested for a reversal against its unlimited SAR; a reversal
/// starts from the farther of the old extreme and the bar's own high (low). The SAR is then
/// limited to the lows (highs) of the two previous bars, one on the first value bar.
fn step(start: f64, increment: f64, maximum: f64, state: &mut State, bar: &Bar) -> Option<f64> {
    if !bar.high.is_finite() || !bar.low.is_finite() || !bar.close.is_finite() {
        return None;
    }
    let (high, low) = (bar.high, bar.low);
    let previous = state.previous.replace([high, low, bar.close])?;
    let before = state.before_previous.replace([previous[0], previous[1]]);
    let mut started = before.is_none();
    if started {
        state.up = bar.close > previous[2];
        state.ep = if state.up { high } else { low };
        state.sar = if state.up { previous[1] } else { previous[0] };
        state.af = start;
    }
    let mut sar = state.sar + state.af * (state.ep - state.sar);
    if state.up && sar > low {
        (state.up, sar, state.ep, state.af, started) =
            (false, state.ep.max(high), low, start, true);
    } else if !state.up && sar < high {
        (state.up, sar, state.ep, state.af, started) = (true, state.ep.min(low), high, start, true);
    }
    if !started
        && (if state.up {
            high > state.ep
        } else {
            low < state.ep
        })
    {
        state.ep = if state.up { high } else { low };
        state.af = (state.af + increment).min(maximum);
    }
    for prior in [Some([previous[0], previous[1]]), before]
        .into_iter()
        .flatten()
    {
        sar = if state.up {
            sar.min(prior[1])
        } else {
            sar.max(prior[0])
        };
    }
    state.sar = sar;
    Some(sar)
}

impl Indicator for ParabolicSAR {
    crate::studies::inputs::study_inputs!(self;
        initial_af: number("Start", 0.0, 1.0),
        af_step: number("Increment", 0.0, 1.0),
        max_af: number("Max Value", 0.0, 1.0)
    ; {});

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors().get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Crosses,
            visible: true,
        }
    }

    fn draws_only_plots(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "PSAR"
    }

    fn desc(&self) -> &str {
        "Parabolic SAR - Trend following stop-and-reverse"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                step(self.initial_af, self.af_step, self.max_af, state, bar)
                    .map_or(IndicatorValue::None, IndicatorValue::Single)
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
        true // PSAR is drawn on main chart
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
        vec!["Parabolic SAR".to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::InputValue;

    /// The study, built through its inputs, and the strategy's forecasts follow the published
    /// stop-and-reverse rules: each row gives every bar's SAR, the SAR the next bar is tested
    /// against and whether the trend is up.
    #[test]
    fn sar_follows_hand_worked_bars() {
        struct Row {
            name: &'static str,
            factors: [f64; 3],
            prices: Vec<[f64; 4]>,
            expected: Vec<Option<(f64, f64, bool)>>,
        }
        let default = [0.02, 0.02, 0.2];
        let turn = [
            [10., 11., 9., 10.],
            [11., 12., 10., 11.],
            [11., 12., 8.5, 11.],
            [11., 11.5, 10., 11.],
        ];
        let rise = vec![
            [10., 11., 9., 10.],
            [11., 12., 10., 11.],
            [12., 13., 11., 12.5],
            [13., 14., 12., 13.5],
            [14., 15., 13., 14.5],
        ];
        let outside = vec![
            [100., 101., 99., 100.],
            [102., 103., 101., 102.],
            [104., 105., 103., 104.],
            [100., 120., 96., 100.],
        ];
        let rows = [
            // 9 + 0.02 * (12 - 9) = 9.06, limited to the low 9, forecasts 9.06 again. Bar 2's
            // low 8.5 turns it down at max(12, 12) = 12, which forecasts 12 + 0.02 * (8.5 - 12).
            Row {
                name: "issue fixture",
                factors: default,
                prices: turn.to_vec(),
                expected: vec![
                    None,
                    Some((9., 9.06, true)),
                    Some((12., 11.93, false)),
                    Some((12., 11.93, false)),
                ],
            },
            // An equal close starts a downtrend at 11 + 0.02 * (9.5 - 11) = 10.97, limited to
            // the high 11.
            Row {
                name: "equal closes",
                factors: default,
                prices: vec![turn[0], [10., 10.5, 9.5, 10.]],
                expected: vec![None, Some((11., 10.97, false))],
            },
            // The first value bar's low 9 is below 9 + 0.02 * (12 - 9) = 9.06: it turns down at
            // max(12, 12) = 12.
            Row {
                name: "first-bar reversal",
                factors: default,
                prices: vec![turn[0], [11., 12., 9., 11.]],
                expected: vec![None, Some((12., 11.94, false))],
            },
            // A low at the forecast does not reverse; min(9.06, 10, 9) reads the bar before last.
            Row {
                name: "clamp boundary, touch",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 12., 9.06, 11.5]],
                expected: vec![None, Some((9., 9.06, true)), Some((9., 9.06, true))],
            },
            // 9.05 is above the limited SAR 9 but below the forecast 9.06, so the bar reverses.
            Row {
                name: "clamp boundary, inside",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 12., 9.05, 11.5]],
                expected: vec![None, Some((9., 9.06, true)), Some((12., 11.941, false))],
            },
            // The reversal starts at the bar's high 13, above the previous extreme 12.
            Row {
                name: "new reversal extreme",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 13., 8.5, 9.]],
                expected: vec![None, Some((9., 9.06, true)), Some((13., 12.91, false))],
            },
            // An outside bar below 99 + 0.04 * (105 - 99) = 99.24 turns down at its high 120.
            Row {
                name: "outside bar, uptrend",
                factors: default,
                prices: outside.clone(),
                expected: vec![
                    None,
                    Some((99., 99.08, true)),
                    Some((99., 99.24, true)),
                    Some((120., 119.52, false)),
                ],
            },
            // The same bars reflected around 100: the outside bar turns up at its low 80.
            Row {
                name: "outside bar, downtrend",
                factors: default,
                prices: outside
                    .iter()
                    .map(|[open, high, low, close]| {
                        [200. - open, 200. - low, 200. - high, 200. - close]
                    })
                    .collect(),
                expected: vec![
                    None,
                    Some((101., 100.92, false)),
                    Some((101., 100.76, false)),
                    Some((80., 80.48, true)),
                ],
            },
            // The factor goes 0.125, 0.25, then 0.3125 instead of 0.375; bar 4's SAR 11.25 is
            // limited to the low 11 of the bar before last.
            Row {
                name: "acceleration and cap",
                factors: [0.125, 0.125, 0.3125],
                prices: rise.clone(),
                expected: vec![
                    None,
                    Some((9., 9.375, true)),
                    Some((9., 10., true)),
                    Some((10., 11.25, true)),
                    Some((11., 12.25, true)),
                ],
            },
            // The factor drops from 0.25 to the maximum 0.1875 at the first new high.
            Row {
                name: "max below start",
                factors: [0.25, 0.125, 0.1875],
                prices: rise.clone(),
                expected: vec![
                    None,
                    Some((9., 9.75, true)),
                    Some((9., 9.75, true)),
                    Some((9.75, 10.546875, true)),
                    Some((10.546875, 11.3818359375, true)),
                ],
            },
            // A zero maximum stops the SAR at the first new high.
            Row {
                name: "zero max",
                factors: [0.125, 0.125, 0.],
                prices: rise.clone(),
                expected: vec![
                    None,
                    Some((9., 9.375, true)),
                    Some((9., 9., true)),
                    Some((9., 9., true)),
                    Some((9., 9., true)),
                ],
            },
            // 9 + 1.1 * 3 = 12.3 is above bar 1's low and turns down at 12; bar 2 turns up.
            // Outside the inputs' range, so only the forecasts take it.
            Row {
                name: "wide start",
                factors: [1.1, 0.02, 0.2],
                prices: rise[..3].to_vec(),
                expected: vec![None, Some((12., 9.8, false)), Some((9., 13.4, true))],
            },
            // Zero factors hold the SAR at bar 0's low.
            Row {
                name: "zeros",
                factors: [0.; 3],
                prices: rise[..3].to_vec(),
                expected: vec![None, Some((9., 9., true)), Some((9., 9., true))],
            },
            // A bar without a finite high has no value and leaves the calculation as it was.
            Row {
                name: "gap",
                factors: default,
                prices: vec![
                    turn[0],
                    turn[1],
                    [11., f64::NAN, 10., 11.],
                    turn[2],
                    turn[3],
                ],
                expected: vec![
                    None,
                    Some((9., 9.06, true)),
                    None,
                    Some((12., 11.93, false)),
                    Some((12., 11.93, false)),
                ],
            },
        ];
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        for row in rows {
            let bars: Vec<_> = row
                .prices
                .iter()
                .map(|&[open, high, low, close]| {
                    Bar::new(chrono::DateTime::UNIX_EPOCH, open, high, low, close, 1.0)
                })
                .collect();
            let ids = ["initial_af", "af_step", "max_af"];
            if row
                .factors
                .iter()
                .all(|factor| (0.0..=1.0).contains(factor))
            {
                let mut study = ParabolicSAR::default();
                for (id, factor) in ids.into_iter().zip(row.factors) {
                    study.set_input(id, InputValue::Number(factor)).unwrap();
                }
                let held: Vec<_> = study.inputs()[..3]
                    .iter()
                    .map(|input| input.value.clone())
                    .collect();
                assert_eq!(held, row.factors.map(InputValue::Number), "{}", row.name);
                study.calculate(&bars);
                for (bar, expected) in row.expected.iter().enumerate() {
                    let found = study.values().value(0, bar);
                    assert!(
                        match (found, expected) {
                            (Some(found), Some((sar, _, _))) => near(found, *sar),
                            (found, expected) => found.is_none() && expected.is_none(),
                        },
                        "{} bar {bar}: {found:?}",
                        row.name
                    );
                }
            }
            #[cfg(feature = "strategies")]
            {
                let [start, increment, maximum] = row.factors;
                let found = ParabolicSAR::forecasts(start, increment, maximum, &bars);
                assert_eq!(found.len(), row.expected.len(), "{}", row.name);
                for (bar, (found, expected)) in found.iter().zip(&row.expected).enumerate() {
                    assert!(
                        match (found, expected) {
                            (Some(found), Some((sar, next, up))) => {
                                near(found.current, *sar)
                                    && near(found.next, *next)
                                    && found.up == *up
                            }
                            (found, expected) => found.is_none() && expected.is_none(),
                        },
                        "{} bar {bar}: {found:?}",
                        row.name
                    );
                }
            }
        }
    }
}
