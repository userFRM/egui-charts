use super::{clamp_param, over_finite_bars};
use crate::model::Bar;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValues};
use crate::studies::{helpers, palette};
use egui::Color32;

/// Bollinger Bands Width - measures how wide the Bollinger Bands are.
/// Formula: (upper_band - lower_band) / middle_band * 100
/// where middle = SMA(close, period), upper = middle + std_dev * stdev,
/// lower = middle - std_dev * stdev.
///
/// Outputs are the width, the highest width of the last `expansion` bars (highest
/// expansion) and the lowest width of the last `contraction` bars (lowest contraction),
/// each window ending at the current bar. The first possible width is at bar `period - 1`.
/// A zero basis or non-finite width has no value and contributes no extremum candidate, but
/// keeps its position in each lookback. Older saves retain zero at a zero basis and percent
/// readouts. Each extremum starts at bar `lookback - 1`, the first bar whose window spans its whole lookback, or with
/// the width when that comes later; bars before the width are in the window but hold no width.
/// A bar with a non-finite close is skipped as if absent: it has no value and is in no window,
/// so later values equal those of the series without it.
#[derive(Clone, Debug)]
pub struct BollingerBandsWidth {
    period: usize,
    std_dev: f64,
    expansion: usize,
    contraction: usize,
    // Older saves retain their values and percent readouts.
    original_values: bool,
    values: IndicatorValues,
    colors: Vec<Color32>,
    visible: bool,
}

impl BollingerBandsWidth {
    /// `std_dev` is clamped to 0.001 through 50, inclusive. NaN and negative infinity map
    /// to 0.001; positive infinity maps to 50.
    ///
    /// ```
    /// use egui_charts::studies::{BollingerBandsWidth, Indicator, InputValue};
    ///
    /// let study = BollingerBandsWidth::new(2, 0.0).with_lookbacks(2, 3);
    /// let deviation = study.inputs().into_iter().find(|input| input.id == "std_dev").unwrap();
    /// assert_eq!(deviation.value, InputValue::Number(0.001));
    /// ```
    pub fn new(period: usize, std_dev: f64) -> Self {
        Self {
            period: period.max(1),
            std_dev: clamp_param(std_dev, 0.001, 50.0),
            expansion: 125,
            contraction: 125,
            original_values: false,
            values: IndicatorValues::new(),
            colors: vec![
                palette::BLUE,
                palette::RED.gamma_multiply_u8(128),
                palette::TEAL.gamma_multiply_u8(128),
            ],
            visible: true,
        }
    }

    /// Set the highest expansion and lowest contraction lookbacks, each at least 1 bar.
    pub fn with_lookbacks(mut self, expansion: usize, contraction: usize) -> Self {
        self.expansion = expansion.max(1);
        self.contraction = contraction.max(1);
        self
    }
}

impl Default for BollingerBandsWidth {
    fn default() -> Self {
        Self::new(20, 2.0)
    }
}

impl BollingerBandsWidth {
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut widths = Vec::with_capacity(data.len());

        for i in 0..data.len() {
            if i + 1 < self.period {
                widths.push(f64::NAN);
                continue;
            }

            let start = i + 1 - self.period;
            let prices: Vec<f64> = data[start..=i].iter().map(|b| b.close).collect();

            let sma = prices.iter().sum::<f64>() / self.period as f64;
            let variance =
                prices.iter().map(|p| (p - sma).powi(2)).sum::<f64>() / self.period as f64;
            let stdev = variance.sqrt();

            let upper = sma + self.std_dev * stdev;
            let lower = sma - self.std_dev * stdev;

            let width = if self.original_values && sma == 0.0 {
                0.0
            } else {
                (upper - lower) / sma * 100.0
            };
            widths.push(if self.original_values || width.is_finite() {
                width
            } else {
                f64::NAN
            });
        }
        let highest = helpers::highest(widths.iter().copied(), self.expansion);
        let lowest = helpers::lowest(widths.iter().copied(), self.contraction);
        let mut values = IndicatorValues::new();
        for (bar, ((width, highest), lowest)) in
            widths.into_iter().zip(highest).zip(lowest).enumerate()
        {
            // An extremum has no value until its window spans the whole lookback.
            let filled = |lookback: usize, extreme: f64| {
                if bar + 1 < lookback {
                    f64::NAN
                } else {
                    extreme
                }
            };
            values.push_lines(&[
                width,
                filled(self.expansion, highest),
                filled(self.contraction, lowest),
            ]);
        }
        values
    }
}

impl Indicator for BollingerBandsWidth {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Period", 1, usize::MAX),
        std_dev: number("Std dev", 0.001, 50.0),
        expansion: length("Highest expansion lookback", 1, usize::MAX),
        contraction: length("Lowest contraction lookback", 1, usize::MAX),
        original_values: toggle("Original values") if original_values in Vec::new()
    ; {});

    fn value_format(&self) -> crate::scales::StudyFormat {
        if self.original_values {
            crate::scales::StudyFormat::Percent
        } else {
            crate::scales::StudyFormat::Fixed(2)
        }
    }

    fn name(&self) -> &str {
        "BBW"
    }

    fn desc(&self) -> &str {
        "Bollinger Bands Width - Band width as percentage of middle band"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let mut values = std::mem::take(&mut self.values);
        update_window(
            &mut values,
            data,
            from,
            usable_behind(
                (self.period - 1).saturating_add(self.expansion.max(self.contraction) - 1),
                |b| b.close.is_finite(),
            ),
            |data| over_finite_bars(data, |b| b.close.is_finite(), |data| self.compute(data)),
        );
        self.values = values;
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
        for (slot, color) in self.colors.iter_mut().zip(colors) {
            *slot = color;
        }
    }

    fn is_overlay(&self) -> bool {
        false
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
            format!("BBW({}, {})", self.period, self.std_dev),
            format!("Highest Expansion({})", self.expansion),
            format!("Lowest Contraction({})", self.contraction),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{ConfiguredStudy, InputKind, InputValue, StudyTemplate};

    // A saved BBW from before bounded edits and plain readouts, with optional fields omitted.
    const OLDER: &str = r#"{"name":"BBW","inputs":[["period",{"Length":2}],["std_dev",{"Number":0.0}],["expansion",{"Length":2}],["contraction",{"Length":3}]],"settings":{"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,128],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[8,153,129,128],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":false}],"precision":3,"hidden_intervals":[]},"visible":true}"#;

    fn bars(closes: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &close)| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    close,
                    close,
                    close,
                    close,
                    1.0,
                )
            })
            .collect()
    }

    fn near(actual: Option<f64>, expected: Option<f64>) {
        match (actual, expected) {
            (Some(actual), Some(expected)) => assert!(
                (actual - expected).abs() <= 1e-10 * expected.abs().max(1.0),
                "{actual} != {expected}"
            ),
            _ => assert_eq!(actual, expected),
        }
    }

    fn table(study: &dyn Indicator, expected: &[[Option<f64>; 3]]) {
        assert_eq!(study.values().len(), expected.len());
        for (bar, row) in expected.iter().enumerate() {
            for (line, &value) in row.iter().enumerate() {
                near(study.values().value(line, bar), value);
            }
        }
    }

    #[test]
    fn bbw_missing_widths_leave_bar_windows_intact() {
        // [2,4]: mean 3, population deviation 1, bands 5 and 1, width 400/3.
        // [-4,6]: mean 1, deviation 5, bands 11 and -9, width 2000.
        let expected = [
            [None, None, None],
            [Some(400.0 / 3.0), Some(400.0 / 3.0), None],
            [None, Some(400.0 / 3.0), Some(400.0 / 3.0)],
            [None, None, Some(400.0 / 3.0)],
            [None, None, None],
            [Some(2000.0), Some(2000.0), Some(2000.0)],
            [Some(0.0), Some(2000.0), Some(0.0)],
        ];
        let data = bars(&[2.0, 4.0, -4.0, 4.0, -4.0, 6.0, 6.0]);
        let mut study = BollingerBandsWidth::new(2, 2.0).with_lookbacks(2, 3);
        study.calculate(&data);
        table(&study, &expected);
        study.calculate(&[]);
        for end in 1..=data.len() {
            study.update(&data[..end], end - 1);
            table(&study, &expected[..end]);
        }
        // Tail replacements, a historical correction and truncation retain bounded-update parity.
        let mut changed = data[..5].to_vec();
        for (at, close) in [(4, 2.0), (4, -4.0), (1, 3.0)] {
            changed[at].close = close;
            study.update(&changed, at);
            let mut fresh = BollingerBandsWidth::new(2, 2.0).with_lookbacks(2, 3);
            fresh.calculate(&changed);
            for bar in 0..changed.len() {
                for line in 0..3 {
                    near(
                        study.values().value(line, bar),
                        fresh.values().value(line, bar),
                    );
                }
            }
        }
        changed.truncate(3);
        study.update(&changed, 3);
        let mut fresh = BollingerBandsWidth::new(2, 2.0).with_lookbacks(2, 3);
        fresh.calculate(&changed);
        for bar in 0..3 {
            for line in 0..3 {
                near(
                    study.values().value(line, bar),
                    fresh.values().value(line, bar),
                );
            }
        }
        for (closes, width) in [
            (vec![], None),
            (vec![2.0], None),
            (vec![-1.0, 1.0], None),
            (vec![0.0, 0.0], None),
            (vec![-0.0, -0.0], None),
            (vec![2.0, 2.0], Some(0.0)),
            (vec![-2.0, -4.0], Some(-400.0 / 3.0)),
            (vec![2e-12, 4e-12], Some(400.0 / 3.0)),
            (vec![2e150, 4e150], Some(400.0 / 3.0)),
        ] {
            let mut study = BollingerBandsWidth::new(2, 2.0).with_lookbacks(0, 0);
            study.calculate(&bars(&closes));
            assert_eq!(study.values().len(), closes.len());
            for line in 0..3 {
                near(
                    study.values().value(line, closes.len().saturating_sub(1)),
                    width,
                );
            }
        }
        let mut one = BollingerBandsWidth::new(1, 2.0).with_lookbacks(1, 1);
        one.calculate(&bars(&[0.0, 2.0]));
        table(&one, &[[None; 3], [Some(0.0); 3]]);
        let mut huge = BollingerBandsWidth::new(2, 2.0).with_lookbacks(usize::MAX, usize::MAX);
        huge.calculate(&data);
        for bar in 0..data.len() {
            assert_eq!(huge.values().value(1, bar), None);
            assert_eq!(huge.values().value(2, bar), None);
        }
        for unavailable in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut skipped = data.clone();
            skipped.insert(1, bars(&[unavailable]).remove(0));
            study.calculate(&skipped);
            let mut rows = expected.to_vec();
            rows.insert(1, [None; 3]);
            table(&study, &rows);
        }
        for sign in [1.0, -1.0] {
            let data = bars(&[1.0, 2.0, 1e200, 2.0, 2.0].map(|v| sign * v));
            let mut overflow = BollingerBandsWidth::new(2, 2.0).with_lookbacks(3, 3);
            overflow.calculate(&data);
            let finite = Some(sign * 400.0 / 3.0);
            table(
                &overflow,
                &[
                    [None; 3],
                    [finite, None, None],
                    [None, finite, finite],
                    [None, finite, finite],
                    [Some(0.0); 3],
                ],
            );
        }
        let saved: StudyTemplate =
            serde_json::from_str(&OLDER.replace("\"Number\":0.0", "\"Number\":2.0")).unwrap();
        let mut legacy = saved.create().unwrap();
        legacy.calculate(&data);
        table(
            legacy.as_ref(),
            &[
                [None; 3],
                [Some(400.0 / 3.0), Some(400.0 / 3.0), None],
                [Some(0.0), Some(400.0 / 3.0), Some(0.0)],
                [Some(0.0); 3],
                [Some(0.0); 3],
                [Some(2000.0), Some(2000.0), Some(0.0)],
                [Some(0.0), Some(2000.0), Some(0.0)],
            ],
        );
    }

    #[test]
    fn bbw_deviation_edits_keep_saved_values() {
        use crate::studies::{CustomIndicator, IndicatorFactory, StudyInput};
        use InputValue::{Length, Number, Toggle};
        let input = |study: &dyn Indicator, id: &str| {
            study
                .inputs()
                .into_iter()
                .find(|input| input.id == id)
                .unwrap()
        };
        for (given, expected) in [
            (f64::NAN, 0.001),
            (f64::NEG_INFINITY, 0.001),
            (-1.0, 0.001),
            (0.0, 0.001),
            (0.0005, 0.001),
            (0.001, 0.001),
            (2.0, 2.0),
            (50.0, 50.0),
            (50.5, 50.0),
            (f64::INFINITY, 50.0),
        ] {
            assert_eq!(
                input(&BollingerBandsWidth::new(2, given), "std_dev").value,
                Number(expected)
            );
        }
        for mut study in [
            Box::new(BollingerBandsWidth::default()) as Box<dyn Indicator>,
            Box::new(ConfiguredStudy::new(Box::new(
                BollingerBandsWidth::default(),
            ))),
        ] {
            for valid in [0.001, 0.0015, 2.0, 50.0] {
                study.set_input("std_dev", Number(valid)).unwrap();
                assert_eq!(input(study.as_ref(), "std_dev").value, Number(valid));
            }
            for invalid in [
                -1.0,
                0.0,
                0.0005,
                50.0001,
                f64::MAX,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ]
            .map(Number)
            .into_iter()
            .chain([Length(2)])
            {
                assert!(study.set_input("std_dev", invalid).is_err());
                assert_eq!(input(study.as_ref(), "std_dev").value, Number(50.0));
            }
        }
        // Literal numeric records from the former range; none pass through the constructor.
        for (record, deviation, width) in [
            ("0.0", 0.0, Some(0.0)),
            ("0.0005", 0.0005, Some(1.0 / 30.0)),
            ("50.5", 50.5, Some(10100.0 / 3.0)),
            ("1.7976931348623157e308", f64::MAX, None),
        ] {
            let saved: StudyTemplate = serde_json::from_str(
                &OLDER.replace("\"Number\":0.0", &format!("\"Number\":{record}")),
            )
            .unwrap();
            let unchanged = saved.clone();
            let mut study = saved.create().unwrap();
            assert_eq!(
                serde_json::to_value(&saved).unwrap(),
                serde_json::to_value(&unchanged).unwrap()
            );
            for _ in 0..2 {
                let held = input(study.as_ref(), "std_dev");
                assert_eq!(held.value, Number(deviation));
                assert_eq!(held.default, Number(2.0));
                let InputKind::Number(min, max) = held.kind else {
                    panic!("Std dev is numeric")
                };
                assert_eq!(
                    (min, max),
                    (0.001_f64.min(deviation), 50.0_f64.max(deviation))
                );
                assert_eq!(input(study.as_ref(), "original_values").value, Toggle(true));
                assert_eq!(study.settings().plots, saved.settings.plots);
                assert_eq!(study.settings().precision, saved.settings.precision);
                assert_eq!(
                    study.source(),
                    Some(crate::studies::StudySource::Price(
                        crate::model::PriceSource::Close
                    ))
                );
                study.calculate(&bars(&[2.0, 4.0]));
                near(study.values().value(0, 1), width);
                if let Some(width) = width {
                    assert_eq!(study.format_value(width), format!("{width:.3}%"));
                }
                study
                    .apply_settings(&[("std_dev".into(), Number(deviation))], study.settings())
                    .unwrap();
                study.set_input("period", Length(3)).unwrap();
                assert_eq!(input(study.as_ref(), "std_dev").value, Number(deviation));
                study.set_input("period", Length(2)).unwrap();
                assert!(study.set_input("std_dev", Number(51.0)).is_err());
                let json =
                    serde_json::to_string(&StudyTemplate::from_study(study.as_ref())).unwrap();
                study = serde_json::from_str::<StudyTemplate>(&json)
                    .unwrap()
                    .create()
                    .unwrap();
            }
            if deviation == 0.0 {
                study.calculate(&bars(&[-1.0, 1.0]));
                assert_eq!(study.values().value(0, 1), Some(0.0));
            }
            study.set_input("std_dev", Number(0.001)).unwrap();
            assert!(matches!(
                input(study.as_ref(), "std_dev").kind,
                InputKind::Number(0.001, 50.0)
            ));
            assert!(study.set_input("std_dev", Number(0.0)).is_err());
        }
        let mut omitted: StudyTemplate = serde_json::from_str(OLDER).unwrap();
        omitted.inputs.retain(|(id, _)| id != "std_dev");
        assert_eq!(
            input(omitted.create().unwrap().as_ref(), "std_dev").value,
            Number(2.0)
        );
        for (record, original) in [("false", false), ("true", true)] {
            let saved: StudyTemplate = serde_json::from_str(&OLDER.replace(
                "\"inputs\":[",
                &format!("\"inputs\":[[\"original_values\",{{\"Toggle\":{record}}}],"),
            ))
            .unwrap();
            let mut study = saved.create().unwrap();
            for _ in 0..2 {
                assert_eq!(
                    input(study.as_ref(), "original_values").value,
                    Toggle(original)
                );
                assert_eq!(
                    study.format_value(400.0 / 3.0),
                    if original { "133.333%" } else { "133.333" }
                );
                study = StudyTemplate::from_study(study.as_ref()).create().unwrap();
            }
        }
        for corrupt in ["{\"Number\":-1.0}", "{\"Toggle\":true}", "{\"Length\":2}"] {
            let saved: StudyTemplate =
                serde_json::from_str(&OLDER.replace("{\"Number\":0.0}", corrupt)).unwrap();
            assert!(saved.create().is_err());
        }
        let mut factory = IndicatorFactory::new();
        let saved: StudyTemplate = serde_json::from_str(OLDER).unwrap();
        factory.set_defaults(std::slice::from_ref(&saved)).unwrap();
        let host_default = factory.create("BBW").unwrap();
        let roundtrip = StudyTemplate::from_study(host_default.as_ref())
            .create()
            .unwrap();
        assert_eq!(input(roundtrip.as_ref(), "std_dev").value, Number(0.0));
        assert_eq!(
            input(roundtrip.as_ref(), "original_values").value,
            Toggle(true)
        );
        let alert: crate::model::AlertStudy = serde_json::from_str(r#"{"id":7,"name":"BBW","inputs":[["period",{"Length":2}],["std_dev",{"Number":0.0}],["expansion",{"Length":2}],["contraction",{"Length":3}]]}"#).unwrap();
        let mut alert_study = StudyTemplate {
            name: alert.name,
            inputs: alert.inputs,
            settings: BollingerBandsWidth::default().settings(),
            visible: true,
            scale: None,
            metric: None,
        }
        .create()
        .unwrap();
        assert_eq!(input(alert_study.as_ref(), "std_dev").value, Number(0.0));
        assert_eq!(
            input(alert_study.as_ref(), "original_values").value,
            Toggle(true)
        );
        alert_study.calculate(&bars(&[-1.0, 1.0]));
        assert_eq!(alert_study.values().value(0, 1), Some(0.0));
        factory.register("BBW", || {
            Box::new(
                CustomIndicator::new("BBW", |_| Vec::new())
                    .with_inputs(
                        vec![StudyInput::new(
                            "std_dev",
                            "Deviation",
                            Number(2.0),
                            InputKind::Number(1.0, 3.0),
                        )],
                        |_, _, _, _| Vec::new(),
                    )
                    .unwrap(),
            )
        });
        assert!(saved.create_with(&factory).is_err());
        let mut host = StudyTemplate::from_study(factory.create("BBW").unwrap().as_ref());
        assert!(
            !host
                .create_with(&factory)
                .unwrap()
                .inputs()
                .iter()
                .any(|i| i.id == "original_values")
        );
        host.inputs
            .iter_mut()
            .find(|(id, _)| id == "std_dev")
            .unwrap()
            .1 = Number(0.0);
        assert!(host.create_with(&factory).is_err());

        #[cfg(feature = "ui")]
        {
            use crate::config::DrawingToolType;
            use crate::drawings::{ChartPoint, Drawing};
            use crate::model::BarData;
            use crate::studies::{SMA, StudySource};
            use crate::widget::Chart;
            for original in [true, false] {
                let mut template = saved.clone();
                if !original {
                    template
                        .inputs
                        .push(("original_values".into(), Toggle(false)));
                }
                let mut chart = Chart::new(BarData::from_bars(bars(&[2.0, 4.0])));
                let id = chart.add_indicator(template.create().unwrap());
                let linked = chart.add_indicator(Box::new(SMA::new(1)));
                chart
                    .set_indicator_source(linked, StudySource::Study { id: id.0, plot: 0 })
                    .unwrap();
                let mut line = Drawing::new(19, DrawingToolType::HorizontalLine);
                line.chart_points.push(ChartPoint::new(1.0, 7.0));
                line.completed = true;
                line.pane = Some(id.0);
                line.color = Color32::GOLD.to_array();
                chart.drawings_mut().drawings.push(line.clone());
                let mut snapshot = chart.snapshot().unwrap();
                snapshot.studies[0].study = template;
                // Old drawing pane identities omit the compatibility input too.
                let mut json = serde_json::to_value(&snapshot).unwrap();
                fn omit_flag(value: &mut serde_json::Value) {
                    match value {
                        serde_json::Value::Array(values) => {
                            values.retain(|v| {
                                v.get(0).and_then(|v| v.as_str()) != Some("original_values")
                            });
                            for value in values {
                                omit_flag(value);
                            }
                        }
                        serde_json::Value::Object(values) => {
                            for value in values.values_mut() {
                                omit_flag(value);
                            }
                        }
                        _ => {}
                    }
                }
                if original {
                    omit_flag(&mut json);
                }
                snapshot = serde_json::from_value(json).unwrap();
                let mut restored = Chart::new(BarData::from_bars(bars(&[2.0, 4.0])));
                restored.restore(&snapshot).unwrap();
                let new_id = restored.restored_series_id(id.0).unwrap();
                let new_link = restored.restored_series_id(linked.0).unwrap();
                let drawing = &restored.drawings().drawings[0];
                assert_eq!(drawing.pane, Some(new_id.0));
                assert_eq!(
                    drawing
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect::<Vec<_>>(),
                    line.chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect::<Vec<_>>()
                );
                assert_eq!(drawing.color, line.color);
                assert_eq!(drawing.stroke_width, line.stroke_width);
                assert_eq!(drawing.line_style, line.line_style);
                assert_eq!(
                    restored
                        .indicators()
                        .find(|(id, _)| *id == new_link)
                        .unwrap()
                        .1
                        .source(),
                    Some(StudySource::Study {
                        id: new_id.0,
                        plot: 0
                    })
                );
                let resaved = restored.snapshot().unwrap();
                assert_eq!(
                    input(
                        resaved.studies[0].study.create().unwrap().as_ref(),
                        "original_values"
                    )
                    .value,
                    Toggle(original)
                );
                assert_eq!(
                    snapshot.studies[0]
                        .study
                        .inputs
                        .iter()
                        .any(|(id, _)| id == "original_values"),
                    !original
                );
            }
        }
    }
}
