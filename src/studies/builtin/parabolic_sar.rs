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
    /// `initial_af` and `af_step` are clamped into 0.001 to 1, NaN to 0.001, and
    /// `max_af` into `initial_af` to 1, NaN to `initial_af`.
    pub fn new(initial_af: f64, af_step: f64, max_af: f64) -> Self {
        let initial_af = clamp_param(initial_af, 0.001, 1.0);
        Self {
            initial_af,
            af_step: clamp_param(af_step, 0.001, 1.0),
            max_af: clamp_param(max_af, initial_af, 1.0),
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

    /// For each bar of `bars`, its SAR, the SAR the next bar is tested against (known at this
    /// bar's close) and whether the trend is up, or `None` where the SAR has no value, replaying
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
    /// was. Unlike [`calculate`](Indicator::calculate), the factors are used as given and
    /// independently of each other; the second bar starts an uptrend only above the first
    /// close; each bar is tested for a reversal against the SAR forecast for it before that SAR
    /// is limited to the two previous bars' lows, or highs in a downtrend; and a reversal starts
    /// from the farther of the previous extreme and the bar's own high or low.
    #[cfg(feature = "strategies")]
    pub(crate) fn forecasts(
        start: f64,
        increment: f64,
        maximum: f64,
        bars: &[Bar],
    ) -> Vec<Option<Forecast>> {
        // The last two bars with finite prices as [high, low, close], latest first.
        let mut previous: [Option<[f64; 3]>; 2] = [None, None];
        let (mut up, mut ep, mut af, mut next) = (false, 0.0, start, 0.0);
        bars.iter()
            .map(|bar| {
                if !bar.high.is_finite() || !bar.low.is_finite() || !bar.close.is_finite() {
                    return None;
                }
                let (high, low) = (bar.high, bar.low);
                let [last, before] = previous;
                previous = [Some([high, low, bar.close]), last];
                let last = last?;
                let mut started = before.is_none();
                let mut sar = next;
                if started {
                    up = bar.close > last[2];
                    ep = if up { high } else { low };
                    let from = if up { last[1] } else { last[0] };
                    sar = from + start * (ep - from);
                    af = start;
                }
                if up && sar > low {
                    (up, sar, ep, af, started) = (false, ep.max(high), low, start, true);
                } else if !up && sar < high {
                    (up, sar, ep, af, started) = (true, ep.min(low), high, start, true);
                }
                if !started && (if up { high > ep } else { low < ep }) {
                    ep = if up { high } else { low };
                    af = (af + increment).min(maximum);
                }
                for prior in [Some(last), before].into_iter().flatten() {
                    sar = if up {
                        sar.min(prior[1])
                    } else {
                        sar.max(prior[0])
                    };
                }
                next = sar + af * (ep - sar);
                Some(Forecast {
                    current: sar,
                    next,
                    up,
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
    /// The SAR the next bar is tested against, known at this bar's close.
    pub next: f64,
    /// Whether the trend is up after this bar.
    pub up: bool,
}

/// The clamped SAR candidate the next bar is tested against.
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
fn step(initial_af: f64, af_step: f64, max_af: f64, state: &mut State, bar: &Bar) -> Option<f64> {
    if !bar.high.is_finite() || !bar.low.is_finite() || !bar.close.is_finite() {
        return None;
    }
    let current = [bar.high, bar.low, bar.close];
    let previous = state.previous.replace(current)?;
    if let Some(before) = state.before_previous {
        let next = next_sar(state, previous, before);
        let reversal = if state.up {
            bar.low < next
        } else {
            bar.high > next
        };
        if reversal {
            state.up = !state.up;
            state.sar = state.ep;
            state.ep = if state.up { bar.high } else { bar.low };
            state.af = initial_af;
        } else {
            state.sar = next;
            if (state.up && bar.high > state.ep) || (!state.up && bar.low < state.ep) {
                state.ep = if state.up { bar.high } else { bar.low };
                state.af = (state.af + af_step).min(max_af);
            }
        }
    } else {
        state.up = bar.close >= previous[2];
        state.sar = if state.up { previous[1] } else { previous[0] };
        state.ep = if state.up {
            bar.high.max(previous[0])
        } else {
            bar.low.min(previous[1])
        };
        state.af = initial_af;
    }
    state.before_previous = Some([previous[0], previous[1]]);
    Some(state.sar)
}

impl Indicator for ParabolicSAR {
    crate::studies::inputs::study_inputs!(self;
        initial_af: number("Start", 0.001, 1.0),
        af_step: number("Increment", 0.001, 1.0),
        max_af: number("Max Value", 0.001, 1.0)
    ; { self.max_af = self.max_af.max(self.initial_af); });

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

#[cfg(all(test, feature = "strategies"))]
mod tests {
    use super::*;

    #[test]
    fn forecasts_follow_hand_worked_bars() {
        struct Row {
            name: &'static str,
            factors: [f64; 3],
            prices: Vec<[f64; 4]>,
            expected: Vec<Option<(f64, bool)>>,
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
        let rows = [
            // 9 + 0.02 * (12 - 9) = 9.06, limited to the low 9, forecasts 9.06 again. Bar 2's
            // low 8.5 turns it down at max(12, 12) = 12, which forecasts 12 + 0.02 * (8.5 - 12).
            Row {
                name: "issue fixture",
                factors: default,
                prices: turn.to_vec(),
                expected: vec![
                    None,
                    Some((9.06, true)),
                    Some((11.93, false)),
                    Some((11.93, false)),
                ],
            },
            // An equal close starts a downtrend: 11 + 0.02 * (9.5 - 11).
            Row {
                name: "equal closes",
                factors: default,
                prices: vec![turn[0], [10., 10.5, 9.5, 10.]],
                expected: vec![None, Some((10.97, false))],
            },
            // A low at the forecast does not reverse; min(9.06, 10, 9) reads the bar before last.
            Row {
                name: "clamp boundary, touch",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 12., 9.06, 11.5]],
                expected: vec![None, Some((9.06, true)), Some((9.06, true))],
            },
            // 9.05 is above the limited SAR 9 but below the forecast 9.06, so the bar reverses.
            Row {
                name: "clamp boundary, inside",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 12., 9.05, 11.5]],
                expected: vec![None, Some((9.06, true)), Some((11.941, false))],
            },
            // The reversal starts at the bar's high 13, above the previous extreme 12.
            Row {
                name: "new reversal extreme",
                factors: default,
                prices: vec![turn[0], turn[1], [11., 13., 8.5, 9.]],
                expected: vec![None, Some((9.06, true)), Some((12.91, false))],
            },
            // The factor goes 0.125, 0.25, then 0.3125 instead of 0.375; bar 4's SAR 11.25 is
            // limited to the low 11 of the bar before last.
            Row {
                name: "acceleration and cap",
                factors: [0.125, 0.125, 0.3125],
                prices: rise.clone(),
                expected: vec![
                    None,
                    Some((9.375, true)),
                    Some((10., true)),
                    Some((11.25, true)),
                    Some((12.25, true)),
                ],
            },
            // The factor drops from 0.25 to the maximum 0.1875 at the first new high.
            Row {
                name: "max below start",
                factors: [0.25, 0.125, 0.1875],
                prices: rise.clone(),
                expected: vec![
                    None,
                    Some((9.75, true)),
                    Some((9.75, true)),
                    Some((10.546875, true)),
                    Some((11.3818359375, true)),
                ],
            },
            // 9 + 1.1 * 3 = 12.3 is above bar 1's low and turns down at 12; bar 2 turns up.
            Row {
                name: "wide start",
                factors: [1.1, 0.02, 0.2],
                prices: rise[..3].to_vec(),
                expected: vec![None, Some((9.8, false)), Some((13.4, true))],
            },
            // Zero factors hold the SAR at bar 0's low.
            Row {
                name: "zeros",
                factors: [0.; 3],
                prices: rise[..3].to_vec(),
                expected: vec![None, Some((9., true)), Some((9., true))],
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
                    Some((9.06, true)),
                    None,
                    Some((11.93, false)),
                    Some((11.93, false)),
                ],
            },
        ];
        for row in rows {
            let bars: Vec<_> = row
                .prices
                .iter()
                .map(|&[open, high, low, close]| {
                    Bar::new(chrono::DateTime::UNIX_EPOCH, open, high, low, close, 1.0)
                })
                .collect();
            let [start, increment, maximum] = row.factors;
            let found: Vec<_> = ParabolicSAR::forecasts(start, increment, maximum, &bars)
                .into_iter()
                .map(|bar| bar.map(|bar| (bar.next, bar.up)))
                .collect();
            assert_eq!(found, row.expected, "{}", row.name);
        }
    }
}
