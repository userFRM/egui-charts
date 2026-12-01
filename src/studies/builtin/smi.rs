use super::smoothing::Smoothing;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Stochastic Momentum Index (SMI)
/// Enhanced stochastic that measures close relative to HL range midpoint
/// More responsive than standard stochastic
///
/// Each of its five averages (two of the distance from the range midpoint, two of the range and
/// the signal) is an EMA that starts from the mean of its first `length` defined inputs. The
/// first SMI is on bar `period - 1 + (smooth1 - 1) + (smooth2 - 1)` and the first signal
/// `signal_period - 1` defined SMI values later.
///
/// The pane shades above 40 in green and below -40 in red, from transparent to half opacity at
/// 120 and -120. Values read in the chart symbol's price format.
///
/// Edits take a %K Length (`period`) from 1 to 15000, and a %D Length (`smoothing`, or `smooth1`
/// and `smooth2` when they differ) and an EMA Length (`signal_period`) from 1 to 4999. A study
/// saved with a longer length restores with it.
#[derive(Clone, Debug)]
pub struct StochasticMomentumIndex {
    /// Lookback period (typically 10)
    period: usize,
    /// First EMA smoothing (typically 3)
    smooth1: usize,
    /// Second EMA smoothing (typically 3)
    smooth2: usize,
    /// Signal line period (typically 3)
    signal_period: usize,
    values: IndicatorValues,
    stepper: Stepper<(std::collections::VecDeque<[f64; 2]>, [Smoothing; 5])>,
    /// Colors: [SMI, Signal]
    colors: Vec<Color32>,
    visible: bool,
}

impl StochasticMomentumIndex {
    /// Create with `period`, `smooth1`, `smooth2`, `signal_period` in bars, each clamped to at
    /// least one.
    pub fn new(period: usize, smooth1: usize, smooth2: usize, signal_period: usize) -> Self {
        Self {
            period: period.max(1),
            smooth1: smooth1.max(1),
            smooth2: smooth2.max(1),
            signal_period: signal_period.max(1),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: vec![
                palette::BLUE,        // SMI
                palette::WARM_ORANGE, // Signal
            ],
            visible: true,
        }
    }

    /// Set plot colors in the order returned by [`Indicator::line_names`].
    pub fn with_colors(mut self, colors: Vec<Color32>) -> Self {
        self.colors = colors;
        self
    }

    /// The largest length an edit of input `id` takes, or `None` for an input the study lacks.
    fn max_length(id: &str) -> Option<usize> {
        match id {
            "period" => Some(15000),
            "smoothing" | "smooth1" | "smooth2" | "signal_period" => Some(4999),
            _ => None,
        }
    }
}

impl Default for StochasticMomentumIndex {
    fn default() -> Self {
        Self::new(10, 3, 3, 3)
    }
}

impl Indicator for StochasticMomentumIndex {
    fn inputs(&self) -> Vec<crate::studies::StudyInput> {
        use crate::studies::{InputKind, InputValue, StudyInput};
        let length = |id, label, value, default| {
            let max = Self::max_length(id).expect("a declared SMI length");
            crate::studies::inputs::holding(StudyInput::new(
                id,
                label,
                InputValue::Length(value),
                InputKind::Length(1, max),
            ))
            .with_default(InputValue::Length(default))
        };
        let mut inputs = vec![length("period", "%K Length", self.period, 10)];
        if self.smooth1 == self.smooth2 {
            inputs.push(length("smoothing", "%D Length", self.smooth1, 3));
        } else {
            // Retain independently chosen lengths from constructors and older saved studies.
            inputs.push(length("smooth1", "First smoothing length", self.smooth1, 3));
            inputs.push(length(
                "smooth2",
                "Second smoothing length",
                self.smooth2,
                3,
            ));
        }
        inputs.push(length("signal_period", "EMA Length", self.signal_period, 3));
        inputs
    }

    fn set_input(
        &mut self,
        id: &str,
        value: crate::studies::InputValue,
    ) -> Result<(), crate::studies::StudyError> {
        use crate::studies::{InputValue, StudyError};
        let Some(max) = Self::max_length(id) else {
            return Err(StudyError::UnknownInput(id.into()));
        };
        let InputValue::Length(length) = value else {
            return Err(StudyError::invalid_input(id));
        };
        // The length held, applied unchanged, and a saved one being restored may lie outside the
        // range of an edit.
        let held = match id {
            "period" => Some(self.period),
            "smoothing" => (self.smooth1 == self.smooth2).then_some(self.smooth1),
            "smooth1" => Some(self.smooth1),
            "smooth2" => Some(self.smooth2),
            _ => Some(self.signal_period),
        };
        if Some(length) != held
            && !(1..=max).contains(&length)
            && !crate::studies::inputs::restores(id, &value)
        {
            return Err(StudyError::invalid_input(id));
        }
        match id {
            "period" => self.period = length,
            "smoothing" => {
                self.smooth1 = length;
                self.smooth2 = length;
            }
            "smooth1" => self.smooth1 = length,
            "smooth2" => self.smooth2 = length,
            "signal_period" => self.signal_period = length,
            _ => unreachable!(),
        }
        self.calculate(&[]);
        Ok(())
    }

    fn name(&self) -> &str {
        "SMI"
    }

    fn desc(&self) -> &str {
        "Stochastic Momentum Index - Enhanced stochastic"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if ![bar.high, bar.low, bar.close].iter().all(|x| x.is_finite()) {
                    return IndicatorValue::None;
                }
                state.0.push_back([bar.high, bar.low]);
                if state.0.len() > self.period {
                    state.0.pop_front();
                }
                if state.0.len() < self.period {
                    return IndicatorValue::None;
                }
                let high = state
                    .0
                    .iter()
                    .map(|v| v[0])
                    .fold(f64::NEG_INFINITY, f64::max);
                let low = state.0.iter().map(|v| v[1]).fold(f64::INFINITY, f64::min);
                let distance = bar.close - (high + low) / 2.0;
                let range = high - low;
                let a1 = 2.0 / (self.smooth1 as f64 + 1.0);
                let a2 = 2.0 / (self.smooth2 as f64 + 1.0);
                let d1 = state.1[0].next(distance, self.smooth1, a1);
                let d2 = state.1[1].next(d1, self.smooth2, a2);
                let r1 = state.1[2].next(range, self.smooth1, a1);
                let r2 = state.1[3].next(r1, self.smooth2, a2);
                let smi = if d2.is_nan() || r2.is_nan() || r2 == 0.0 {
                    f64::NAN
                } else {
                    100.0 * d2 / (r2 / 2.0)
                };
                let signal = state.1[4].next(
                    smi,
                    self.signal_period,
                    2.0 / (self.signal_period as f64 + 1.0),
                );
                if smi.is_nan() {
                    IndicatorValue::None
                } else {
                    IndicatorValue::Multiple(vec![smi, signal])
                }
            });
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.clone()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if colors.len() >= 2 {
            self.colors = colors;
        }
    }

    fn is_overlay(&self) -> bool {
        false
    }

    fn draws_only_plots(&self) -> bool {
        true
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            height: None,
            range: None,
            levels: vec![
                (40.0, palette::MUTED, "Upper guide"),
                (-40.0, palette::MUTED, "Lower guide"),
                (0.0, palette::MUTED.gamma_multiply_u8(128), "Middle guide"),
            ],
            fill_between_levels: true,
        }
    }

    fn level_fill_indices(&self) -> Option<[usize; 2]> {
        Some([0, 1])
    }

    fn level_fill_color(&self) -> Color32 {
        palette::BLUE.gamma_multiply_u8(26)
    }

    fn gradients(&self) -> Vec<crate::studies::StudyGradient> {
        [
            (
                "Upper shading",
                [120.0, 40.0],
                [palette::GREEN.gamma_multiply_u8(128), Color32::TRANSPARENT],
            ),
            (
                "Lower shading",
                [-40.0, -120.0],
                [Color32::TRANSPARENT, palette::RED.gamma_multiply_u8(128)],
            ),
        ]
        .into_iter()
        .map(|(name, range, colors)| crate::studies::StudyGradient {
            name,
            plot: 0,
            baseline: 0.0,
            range,
            colors,
        })
        .collect()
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
        vec![
            format!("SMI({},{},{})", self.period, self.smooth1, self.smooth2),
            format!("Signal({})", self.signal_period),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Symbol decimals apply unless the saved style chooses an explicit precision.
    #[test]
    fn readings_follow_the_symbol_price_format() {
        use crate::model::Instrument;
        use crate::studies::ConfiguredStudy;
        let mut study = ConfiguredStudy::new(Box::new(StochasticMomentumIndex::default()));
        for (tick, precision, want) in [
            (None, None, "12.35"),
            (Some(0.0001), None, "12.3457"),
            (Some(0.25), None, "12.35"),
            (Some(0.0001), Some(1), "12.3"),
        ] {
            let instrument = tick.map(|tick| Instrument::new("T").with_tick_size(tick));
            study.set_instrument(instrument.as_ref());
            let mut settings = study.settings();
            settings.precision = precision;
            study.apply_settings(&[], settings).unwrap();
            assert_eq!(
                study.format_value(12.345678),
                want,
                "{tick:?}, {precision:?}"
            );
        }
    }
    use crate::studies::test_support::make_range_bar as make_bar;

    #[test]
    fn test_smi_calculation() {
        // Distances 3, 1, 4, 0, 2 on bars 4 to 8, range 8 throughout. EMA(2), alpha 2/3, seeded
        // with the mean of two: d1 = 2, 10/3, 10/9, 46/27 on bars 5 to 8; d2 = 8/3, 44/27,
        // 136/81 on bars 6 to 8. SMI = 100 * d2 / 4: 200/3, 1100/27, 3400/81. The signal,
        // EMA(3), starts on bar 8 at their mean, 12100/243.
        let mut smi = StochasticMomentumIndex::new(5, 2, 2, 3);
        let mut data: Vec<Bar> = (0..9)
            .map(|i| make_bar(102.0 + i as f64, 98.0 + i as f64, 101.0 + i as f64))
            .collect();
        data[5].close = 104.0;
        data[6].close = 108.0;
        data[7].close = 105.0;
        data[8].close = 108.0;
        smi.calculate(&data);
        assert_eq!(smi.values().len(), 9);
        for bar in 0..6 {
            assert_eq!(smi.values().value(0, bar), None);
        }
        for bar in 0..8 {
            assert_eq!(smi.values().value(1, bar), None);
        }
        for (bar, want) in [(6, 200.0 / 3.0), (7, 1100.0 / 27.0), (8, 3400.0 / 81.0)] {
            let got = smi.values().value(0, bar).unwrap();
            assert!((got - want).abs() < 1e-12, "bar {bar}: {got}");
        }
        assert!((smi.values().value(1, 8).unwrap() - 12100.0 / 243.0).abs() < 1e-12);

        // Each stage seeds over its own length: d2 averages 2, 10/3, 10/9, 46/27 to 55/27.
        let mut unequal = StochasticMomentumIndex::new(5, 2, 4, 3);
        unequal.calculate(&data);
        for bar in 0..8 {
            assert_eq!(unequal.values().value(0, bar), None);
        }
        assert!((unequal.values().value(0, 8).unwrap() - 1375.0 / 27.0).abs() < 1e-12);

        // The shared length sets both EMA stages. A correction gives d2=208/81,
        // then appending gives d2=196/81; the range stays 8 throughout.
        smi.set_input("smoothing", crate::studies::InputValue::Length(2))
            .unwrap();
        smi.calculate(&data);
        data[8].close = 110.0;
        smi.update(&data, 8);
        for (line, expected) in [5200.0 / 81.0, 13900.0 / 243.0].into_iter().enumerate() {
            assert!((smi.values().value(line, 8).unwrap() - expected).abs() < 1e-12);
        }
        data.push(make_bar(111.0, 107.0, 109.0));
        smi.update(&data, 9);
        for (line, expected) in [4900.0 / 81.0, 14300.0 / 243.0].into_iter().enumerate() {
            assert!((smi.values().value(line, 9).unwrap() - expected).abs() < 1e-12);
        }
        // Older saved lengths keep their exact values, even when unequal, and an SMI saved
        // before it declared its shading restores it hidden.
        let study = crate::studies::ConfiguredStudy::new(Box::new(smi.clone()));
        let mut saved = crate::studies::StudyTemplate::from_study(&study);
        saved.inputs.retain(|(id, _)| id != "smoothing");
        saved.inputs.extend([
            ("smooth1".into(), crate::studies::InputValue::Length(2)),
            ("smooth2".into(), crate::studies::InputValue::Length(4)),
        ]);
        let mut older = serde_json::to_value(saved).unwrap();
        older["settings"]
            .as_object_mut()
            .unwrap()
            .remove("gradients");
        let restored = serde_json::from_value::<crate::studies::StudyTemplate>(older)
            .unwrap()
            .create()
            .unwrap();
        let shading = restored.settings().gradients;
        assert_eq!(
            shading.iter().map(|fill| fill.visible).collect::<Vec<_>>(),
            [false; 2]
        );
        for (id, value) in [("smooth1", 2), ("smooth2", 4)] {
            assert_eq!(
                restored.inputs().iter().find(|i| i.id == id).unwrap().value,
                crate::studies::InputValue::Length(value)
            );
        }
        assert_eq!(
            StochasticMomentumIndex::default()
                .inputs()
                .iter()
                .find(|input| input.id == "signal_period")
                .unwrap()
                .value,
            crate::studies::InputValue::Length(3)
        );
        // A zero high-low range has no defined ratio.
        smi.calculate(&vec![make_bar(100.0, 100.0, 100.0); 9]);
        assert_eq!(smi.values().len(), 9);
        assert!(
            smi.values()
                .to_rows()
                .iter()
                .all(|v| matches!(v, IndicatorValue::None))
        );
    }
}
