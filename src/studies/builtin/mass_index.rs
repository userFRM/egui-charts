use super::smoothing::Smoothing;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Mass Index
/// Identifies trend reversals based on range expansion
/// Developed by Donald Dorsey
///
/// The first value is on bar `2 * EMA period + Sum period - 3` (25 with the defaults),
/// whose sum window holds only ratios of seeded averages.
#[derive(Clone, Debug)]
pub struct MassIndex {
    /// EMA period for range smoothing (typically 9)
    ema_period: usize,
    /// Summation period (typically 10)
    sum_period: usize,
    values: IndicatorValues,
    stepper: Stepper<State>,
    color: Color32,
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    ema: [Smoothing; 2],
    ratios: std::collections::VecDeque<f64>,
}

impl MassIndex {
    /// Create with EMA period 9 and rolling-sum period 10.
    pub fn new() -> Self {
        Self {
            ema_period: 9,
            sum_period: 10,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            color: palette::LIGHT_BLUE,
            visible: true,
        }
    }

    /// Set the EMA and rolling-sum periods in bars, each at least one.
    pub fn with_periods(mut self, ema_period: usize, sum_period: usize) -> Self {
        self.ema_period = ema_period.max(1);
        self.sum_period = sum_period.max(1);
        self
    }

    /// Set the plot color.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

impl Default for MassIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for MassIndex {
    crate::studies::inputs::study_inputs!(self;
        ema_period: length("EMA period", 1, usize::MAX),
        sum_period: length("Length", 1, 2000)
    ; {});

    fn name(&self) -> &str {
        "Mass Index"
    }

    fn desc(&self) -> &str {
        "Mass Index - Identifies reversals based on range expansion"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if !bar.high.is_finite() || !bar.low.is_finite() {
                    return IndicatorValue::None;
                }
                let alpha = 2.0 / (self.ema_period as f64 + 1.0);
                let first = state.ema[0].next(bar.high - bar.low, self.ema_period, alpha);
                let second = state.ema[1].next(first, self.ema_period, alpha);
                let ratio = if first.is_nan() || second.is_nan() || second == 0.0 {
                    f64::NAN
                } else {
                    first / second
                };
                state.ratios.push_back(ratio);
                if state.ratios.len() > self.sum_period {
                    state.ratios.pop_front();
                }
                let mut sum = 0.0;
                if state.ratios.len() < self.sum_period {
                    return IndicatorValue::None;
                }
                for &value in &state.ratios {
                    if value.is_nan() {
                        return IndicatorValue::None;
                    }
                    sum += value;
                }
                IndicatorValue::Single(sum)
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
        if !colors.is_empty() {
            self.color = colors[0];
        }
    }

    fn is_overlay(&self) -> bool {
        false // Separate pane
    }

    fn draws_only_plots(&self) -> bool {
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
        vec![format!("Mass({},{})", self.ema_period, self.sum_period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{
        CustomIndicator, IndicatorFactory, InputKind, InputValue, StudyInput, StudyTemplate,
    };

    #[test]
    fn mass_index_opens_at_ten_and_keeps_saved_periods() {
        let input = |study: &dyn Indicator, id: &str| {
            study.inputs().into_iter().find(|i| i.id == id).unwrap()
        };
        let factory = IndicatorFactory::new();
        for mut study in [
            Box::new(MassIndex::new()) as Box<dyn Indicator>,
            Box::new(MassIndex::default()),
            factory.create("Mass Index").unwrap(),
        ] {
            let sum = input(study.as_ref(), "sum_period");
            assert_eq!(
                (sum.label.as_str(), sum.value, sum.default),
                ("Length", InputValue::Length(10), InputValue::Length(10))
            );
            assert_eq!(
                input(study.as_ref(), "ema_period").value,
                InputValue::Length(9)
            );
            for (value, accepted) in [(1, true), (2000, true), (0, false), (2001, false)] {
                assert_eq!(
                    study
                        .set_input("sum_period", InputValue::Length(value))
                        .is_ok(),
                    accepted
                );
            }
        }
        let mut long = MassIndex::new().with_periods(9, 3000);
        long.set_input("sum_period", InputValue::Length(3000))
            .unwrap();
        assert!(
            long.set_input("sum_period", InputValue::Length(3001))
                .is_err()
        );
        // Constant range 2 seeds both EMAs at 2; ten ratios of 1 first fill on bar 25.
        let bars: Vec<_> = (0..42)
            .map(|i| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    10.0,
                    11.0,
                    9.0,
                    10.0,
                    1.0,
                )
            })
            .collect();
        let mut incremental = MassIndex::new();
        for end in [0, 1, 25, 26, 27] {
            let mut fresh = MassIndex::new();
            fresh.calculate(&bars[..end]);
            incremental.update(&bars[..end], end.saturating_sub(1));
            for study in [&fresh, &incremental] {
                assert_eq!(study.values().len(), end);
                for bar in 0..end {
                    assert_eq!(study.values().value(0, bar), (bar >= 25).then_some(10.0));
                }
            }
        }
        let current = StudyTemplate::from_study(&MassIndex::new())
            .create()
            .unwrap();
        assert_eq!(
            input(current.as_ref(), "sum_period").value,
            InputValue::Length(10)
        );
        // Captured on origin/main db55164ca, with saved presentation independent of new defaults.
        let text = r#"{"name":"Mass Index","inputs":[["ema_period",{"Length":9}],["sum_period",{"Length":25}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MassIndex.html","plots":[{"color":[12,34,56,100],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":3,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":false,"scale":"Independent"}"#;
        let old: StudyTemplate = serde_json::from_str(text).unwrap();
        for (ema, sum, expected, first) in [
            (9, Some(25), 25, 40),
            (9, None, 25, 40),
            (3, Some(4), 4, 7),
            (9, Some(10), 10, 25),
            (9, Some(3000), 3000, 3015),
        ] {
            let mut saved = old.clone();
            saved.inputs = vec![("ema_period".into(), InputValue::Length(ema))];
            if let Some(sum) = sum {
                saved
                    .inputs
                    .push(("sum_period".into(), InputValue::Length(sum)));
            }
            for _ in 0..2 {
                let mut study = saved.create().unwrap();
                assert_eq!(
                    input(study.as_ref(), "sum_period").value,
                    InputValue::Length(expected)
                );
                assert_eq!(
                    study.plot_style(0).color,
                    Color32::from_rgba_premultiplied(12, 34, 56, 100)
                );
                assert_eq!(study.settings().precision, Some(3));
                assert!(!study.is_visible());
                study.calculate(&bars);
                for bar in 0..bars.len() {
                    assert_eq!(
                        study.values().value(0, bar),
                        (bar >= first).then_some(expected as f64)
                    );
                }
                saved = StudyTemplate::from_study(study.as_ref());
            }
        }
        for invalid in [InputValue::Length(0), InputValue::Number(25.0)] {
            let mut saved = old.clone();
            saved.inputs[1].1 = invalid;
            assert!(saved.create().is_err());
        }
        let mut omitted = old;
        omitted.inputs.retain(|(id, _)| id != "sum_period");
        let mut defaults = StudyTemplate::from_study(&MassIndex::new().with_periods(9, 17));
        defaults.inputs.retain(|(id, _)| id == "sum_period");
        let mut themed = IndicatorFactory::new();
        themed.set_defaults(&[defaults]).unwrap();
        assert_eq!(
            input(omitted.create_with(&themed).unwrap().as_ref(), "sum_period").value,
            InputValue::Length(25)
        );
        let mut host = IndicatorFactory::new();
        host.register("Mass Index", || {
            Box::new(
                CustomIndicator::new("Mass Index", |_| Vec::new())
                    .with_inputs(
                        vec![
                            StudyInput::new(
                                "ema_period",
                                "EMA period",
                                InputValue::Length(9),
                                InputKind::Length(1, 4000),
                            ),
                            StudyInput::new(
                                "sum_period",
                                "Length",
                                InputValue::Length(17),
                                InputKind::Length(1, 4000),
                            ),
                        ],
                        |_, _, _, _| Vec::new(),
                    )
                    .unwrap(),
            )
        });
        assert_eq!(
            input(omitted.create_with(&host).unwrap().as_ref(), "sum_period").value,
            InputValue::Length(17)
        );

        #[cfg(all(feature = "widget", feature = "drawings"))]
        {
            use crate::{
                drawings::{ChartPoint, Drawing, DrawingToolType},
                model::BarData,
                widget::Chart,
            };
            let chart = || {
                let mut chart = Chart::new(BarData::from_bars(bars.clone()));
                chart.set_symbol("A");
                chart
            };
            let mut source = chart();
            let pane = source.add_indicator(omitted.create().unwrap());
            let mut line = Drawing::new(0, DrawingToolType::HorizontalLine);
            line.chart_points = vec![ChartPoint::new(1.0, 25.0)];
            line.completed = true;
            line.pane = Some(pane.0);
            source.drawings_mut().add_drawing(line).unwrap();
            let mut saved = serde_json::to_value(source.save_drawings().unwrap()).unwrap();
            saved["drawings"][0]["pane"]["studies"][0][1]
                .as_array_mut()
                .unwrap()
                .retain(|input| input[0] != "sum_period");
            // Restored like the saved study, so only the sum period tells the panes apart.
            let summed = |sum| {
                let mut template = omitted.clone();
                template
                    .inputs
                    .push(("sum_period".into(), InputValue::Length(sum)));
                template.create().unwrap()
            };
            for (study, matches) in [
                (omitted.create().unwrap(), true),
                (summed(25), true),
                (summed(10), false),
            ] {
                let mut target = chart();
                let id = target.add_indicator(study);
                target.load_drawings(&saved.to_string()).unwrap();
                assert_eq!(target.drawings().drawings[0].pane, matches.then_some(id.0));
            }
            #[cfg(feature = "ui")]
            {
                let mut layout = serde_json::to_value(source.snapshot().unwrap()).unwrap();
                layout["studies"][0]["study"] = serde_json::to_value(&omitted).unwrap();
                let mut target = chart();
                target
                    .restore(&serde_json::from_value(layout).unwrap())
                    .unwrap();
                assert_eq!(
                    input(target.indicators().next().unwrap().1, "sum_period").value,
                    InputValue::Length(25)
                );
            }
        }
    }
}
