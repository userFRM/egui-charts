use super::{clamp_param, over_finite_bars};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Percent B (%B): where the close sits within its Bollinger Bands, 0 at the lower band and
/// 1 at the upper band. Half-opacity dashed guides mark 1 in red, 0 in teal and 0.5 in blue.
/// The whole zones above 1 and below 0 are shaded red and teal at 90 % transparency, whatever
/// the line does. A window whose closes are all equal has no deviation, so the ratio divides
/// zero by zero and the bar has no value. A bar without a finite close, such as a missing
/// value of the study it reads, has no value and is left out of every window, so each window
/// holds the last `period` usable closes.
#[derive(Clone, Debug)]
pub struct PercentB {
    /// Period for Bollinger Bands (typically 20)
    period: usize,
    /// Standard deviation multiplier (typically 2.0)
    multiplier: f64,
    values: IndicatorValues,
    color: Color32,
    visible: bool,
}

impl PercentB {
    /// `multiplier` is clamped into 0.001 to 50, NaN to 0.001.
    pub fn new(period: usize, multiplier: f64) -> Self {
        Self {
            period: period.max(1),
            multiplier: clamp_param(multiplier, 0.001, 50.0),
            values: IndicatorValues::new(),
            color: palette::BLUE,
            visible: true,
        }
    }

    /// Set the plot color.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

impl Default for PercentB {
    fn default() -> Self {
        Self::new(20, 2.0)
    }
}

impl PercentB {
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::new();

        if data.len() < self.period {
            for _ in 0..data.len() {
                values.push(IndicatorValue::None);
            }
            return values;
        }

        for i in 0..data.len() {
            if i < self.period - 1 {
                values.push(IndicatorValue::None);
            } else {
                let window = &data[i + 1 - self.period..=i];
                // Compare closes directly: rounding in the mean can leave a flat window
                // a few ulps wide, which would give a spurious ratio of 0.25 or 0.75.
                let close = data[i].close;
                if window.iter().all(|b| b.close == close) {
                    values.push(IndicatorValue::None);
                    continue;
                }

                // Calculate SMA
                let sma: f64 = window.iter().map(|b| b.close).sum::<f64>() / self.period as f64;

                // Calculate standard deviation
                let variance: f64 = window.iter().map(|b| (b.close - sma).powi(2)).sum::<f64>()
                    / self.period as f64;
                let std_dev = variance.sqrt();

                // Calculate bands
                let upper = sma + self.multiplier * std_dev;
                let lower = sma - self.multiplier * std_dev;

                // Calculate %B
                let band_width = upper - lower;
                if band_width == 0.0 {
                    values.push(IndicatorValue::None);
                } else {
                    let percent_b = (close - lower) / band_width;
                    values.push(IndicatorValue::Single(percent_b));
                }
            }
        }
        values
    }
}

impl Indicator for PercentB {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Length", 1, usize::MAX),
        multiplier: number("StdDev", 0.001, 50.0)
    ; {});

    fn name(&self) -> &str {
        "%B"
    }

    fn desc(&self) -> &str {
        "Percent B - Price position within Bollinger Bands"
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
            usable_behind(self.period - 1, |b| b.close.is_finite()),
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
        vec![self.color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.color = colors[0];
        }
    }

    /// The band between the outer band guides, whatever the middle guide's value.
    fn level_fill_indices(&self) -> Option<[usize; 2]> {
        Some([0, 1])
    }

    fn level_fill_color(&self) -> Color32 {
        Color32::from_rgba_unmultiplied(self.color.r(), self.color.g(), self.color.b(), 26)
    }

    /// The whole zones above 1 and below 0, at a tenth of full opacity, whatever the line does.
    fn fills(&self) -> Vec<crate::studies::StudyFill> {
        use crate::studies::{FillBoundary, StudyFill};
        vec![
            StudyFill {
                first: FillBoundary::Level(f64::INFINITY),
                second: FillBoundary::Level(1.0),
                color: palette::RED.gamma_multiply_u8(26),
                inverted_color: None,
            },
            // The edge comes first, below its level, so a band saved with its teal as the colour
            // below still draws in it.
            StudyFill {
                first: FillBoundary::Level(f64::NEG_INFINITY),
                second: FillBoundary::Level(0.0),
                color: palette::TEAL.gamma_multiply_u8(26),
                inverted_color: None,
            },
        ]
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![
                (1.0, palette::RED.gamma_multiply_u8(128), "Overbought"),
                (0.0, palette::TEAL.gamma_multiply_u8(128), "Oversold"),
                (0.5, palette::BLUE.gamma_multiply_u8(128), "Middle Band"),
            ],
            fill_between_levels: true,
            ..Default::default()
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
        vec![format!("%B({},{})", self.period, self.multiplier)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::test_support::make_bar;

    /// Both the input editor and constructors enforce the supported deviation range.
    #[test]
    fn inputs_read_length_and_stddev_within_their_range() {
        use crate::studies::InputValue::Number;
        let mut study = PercentB::default();
        assert_eq!(
            study
                .inputs()
                .iter()
                .map(|input| input.label.as_str())
                .collect::<Vec<_>>(),
            ["Length", "StdDev"]
        );
        for (value, accepted) in [(0.0, false), (50.5, false), (0.001, true), (50.0, true)] {
            assert_eq!(
                study.set_input("multiplier", Number(value)).is_ok(),
                accepted
            );
        }
        for (value, want) in [(0.0, 0.001), (f64::NAN, 0.001), (1e9, 50.0)] {
            assert_eq!(PercentB::new(20, value).inputs()[1].value, Number(want));
        }
    }

    #[test]
    fn a_window_without_deviation_has_no_value() {
        for (period, closes, defined) in [
            (5, vec![100.0; 10], 0..0),
            (20, vec![0.1; 22], 0..0),
            (5, [vec![100.0; 6], vec![105.0; 5]].concat(), 6..10),
            (1, vec![100.0, 105.0], 0..0),
            (2, vec![0.0, -0.0], 0..0),
            (2, vec![1e-200, 2e-200], 0..0),
        ] {
            let data: Vec<_> = closes.into_iter().map(make_bar).collect();
            let mut pb = PercentB::new(period, 2.0);
            pb.calculate(&data);
            for bar in 0..data.len() {
                assert_eq!(
                    pb.values.value(0, bar).is_some(),
                    defined.contains(&bar),
                    "Length {period}, bar {bar}: {:?}",
                    pb.values.to_rows()[bar]
                );
            }
            if !defined.is_empty() {
                // [100, 100, 100, 100, 105]: mean 101, variance 4, bands 97 and 105.
                assert_eq!(pb.values.value(0, 6), Some(1.0));
            }
            let mut live = PercentB::new(period, 2.0);
            for bar in 0..data.len() {
                live.update(&data[..=bar], bar);
            }
            assert_eq!(live.values.len(), pb.values.len());
            for bar in 0..data.len() {
                assert_eq!(live.values.value(0, bar), pb.values.value(0, bar));
            }
        }
    }

    /// Missing or non-finite source values are left out of every window, both in full and bar by bar.
    #[test]
    fn missing_source_values_leave_each_window_the_last_usable_values() {
        for (source, want) in [
            (
                vec![1.0, 2.0, f64::NAN, 3.0],
                vec![None, Some(0.75), None, Some(0.75)],
            ),
            (
                vec![f64::NAN, 1.0, f64::INFINITY, 2.0],
                vec![None, None, None, Some(0.75)],
            ),
            (vec![f64::NAN, f64::NAN], vec![None, None]),
        ] {
            let bars: Vec<_> = (0..source.len()).map(|_| make_bar(0.0)).collect();
            let mut full = PercentB::new(2, 2.0);
            full.update_source(&bars, 0, &source);
            let mut live = PercentB::new(2, 2.0);
            for bar in 0..bars.len() {
                live.update_source(&bars[..=bar], bar, &source[..=bar]);
            }
            for (bar, &expected) in want.iter().enumerate() {
                assert_eq!(full.values.value(0, bar), expected, "full bar {bar}");
                assert_eq!(live.values.value(0, bar), expected, "live bar {bar}");
            }
        }
    }

    #[cfg(feature = "widget")]
    #[test]
    fn percent_b_shades_its_whole_outer_zones_and_restores_saved_styles() {
        use crate::chart::rendering::{ChartMapping, IndicatorRenderer, RenderContext};
        use crate::model::LineStyle;
        use crate::scales::{PriceMap, PriceRange, PriceTransform};
        use crate::studies::plots::fill_prices;
        use crate::studies::{ConfiguredStudy, StudyTemplate};
        use std::collections::BTreeSet;

        // Saved on origin/main febd7e8b6, with the line-bounded bands and a solid middle guide.
        const SAVED_ON_MAIN: &str = r#"{"name":"%B","inputs":[["period",{"Length":2}],["multiplier",{"Number":2.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.PercentB.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[121,27,35,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[4,77,65,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[21,49,128,128],"pattern":"Solid","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[4,10,26,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[{"color":[25,6,7,26],"inverted_color":[0,0,0,0],"visible":true,"independent":true},{"color":[0,0,0,0],"inverted_color":[1,16,13,26],"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Independent"}"#;

        let bars: Vec<_> = [1.0, 2.0, 1.0, 2.0, 1.0, 2.0]
            .into_iter()
            .map(make_bar)
            .collect();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 200.0));
        let red = palette::RED.gamma_multiply_u8(26);
        let teal = palette::TEAL.gamma_multiply_u8(26);

        let mut fresh = ConfiguredStudy::new(Box::new(PercentB::new(2, 2.0)));
        fresh.calculate(&bars);
        let bounds = fill_prices(&fresh, 0..bars.len())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p), hi.max(p))
            });
        assert_eq!(bounds, (0.0, 1.0));
        assert_eq!(fill_prices(&fresh, bars.len()..bars.len() + 6).next(), None);

        for inverted in [false, true] {
            let price = PriceMap::new(
                PriceTransform::default(),
                PriceRange::new(-0.5, 1.5),
                0.0,
                200.0,
                inverted,
            );
            let coords = ChartMapping::new(rect, 40.0, 0, 0, 0.0, price);
            for saved in [false, true] {
                let mut study: Box<dyn Indicator> = if saved {
                    let template: StudyTemplate = serde_json::from_str(SAVED_ON_MAIN).unwrap();
                    let restored = template.create().unwrap();
                    assert_eq!(restored.settings(), template.settings);
                    assert_eq!(restored.level_stroke(2, 0.5).0, LineStyle::Solid);
                    restored
                } else {
                    Box::new(ConfiguredStudy::new(Box::new(PercentB::new(2, 2.0))))
                };
                study.calculate(&bars);
                let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                    IndicatorRenderer::render_study(
                        &RenderContext::new(ui.painter(), rect),
                        study.as_ref(),
                        &bars,
                        0,
                        &price,
                        &coords,
                    );
                });
                let vertices = |target: Color32| {
                    let (mut xs, mut ys) = (BTreeSet::new(), BTreeSet::new());
                    for shape in &output.shapes {
                        if let egui::Shape::Mesh(mesh) = &shape.shape {
                            for vertex in &mesh.vertices {
                                if vertex.color == target {
                                    xs.insert(vertex.pos.x.round() as i32);
                                    ys.insert(vertex.pos.y.round() as i32);
                                }
                            }
                        }
                    }
                    (xs, ys)
                };
                let (red_x, red_y) = vertices(red);
                let (teal_x, teal_y) = vertices(teal);
                output.drop_without_applying_deltas();
                let want_x = BTreeSet::from([0, 240]);
                let (want_red_y, want_teal_y) = if inverted {
                    (BTreeSet::from([150, 200]), BTreeSet::from([0, 50]))
                } else {
                    (BTreeSet::from([0, 50]), BTreeSet::from([150, 200]))
                };
                assert_eq!(red_x, want_x, "red x (inverted={inverted}, saved={saved})");
                assert_eq!(
                    red_y, want_red_y,
                    "red y (inverted={inverted}, saved={saved})"
                );
                assert_eq!(
                    teal_x, want_x,
                    "teal x (inverted={inverted}, saved={saved})"
                );
                assert_eq!(
                    teal_y, want_teal_y,
                    "teal y (inverted={inverted}, saved={saved})"
                );
            }
        }
    }
}
