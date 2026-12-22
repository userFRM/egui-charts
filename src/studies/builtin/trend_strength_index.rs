use crate::model::math::Moments;
use crate::model::{Bar, PriceSource};
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;
use std::collections::VecDeque;

/// Trend Strength Index: the Pearson correlation of the source price with bar position over
/// the last `period` bars, from -1 for a straight fall to 1 for a straight rise.
///
/// A bar has no value until `period` bars exist, when the window holds a non-finite price, or
/// when the prices of the window are all equal, as the correlation is then undefined. A bar
/// with a non-finite price still takes its place in the window, so the correlation is always
/// taken against true bar positions. The latest value equals
/// [`LinearRegressionChannel::correlation`](super::LinearRegressionChannel::correlation) of
/// the same period.
///
/// Values below zero are drawn in the plot's Below zero colour, the down colour by default, and
/// other values in the plot colour, the up colour by default. The pane draws a zero guide, a
/// guide at 1 in the Bullish colour and a guide at -1 in the Bearish colour, each at full
/// opacity, and shades between the line and zero from transparent at 0 to the Bullish colour at
/// 1 and the Bearish colour at -1, at the opacity of that colour. The two colours are the up and
/// down colours at 10% opacity by default, and editing one recolours its guide and its shading
/// together. Values read to two decimals.
#[derive(Clone, Debug)]
pub struct TrendStrengthIndex {
    period: usize,
    source: PriceSource,
    values: IndicatorValues,
    stepper: Stepper<VecDeque<Bar>>,
    /// Colour of values at or above zero, and of the plot.
    positive_color: Color32,
    /// Colour of values below zero.
    negative_color: Color32,
    /// Colour of the shading above zero, and at full opacity of the guide at 1.
    bullish_color: Color32,
    /// Colour of the shading below zero, and at full opacity of the guide at -1.
    bearish_color: Color32,
    visible: bool,
}

impl TrendStrengthIndex {
    /// Create with a window of `period` bars, clamped to at least 2.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(2),
            source: PriceSource::Close,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            positive_color: palette::UP,
            negative_color: palette::DOWN,
            bullish_color: palette::UP.gamma_multiply_u8(26),
            bearish_color: palette::DOWN.gamma_multiply_u8(26),
            visible: true,
        }
    }

    /// Select the input price. Defaults to close.
    pub fn with_source(mut self, source: PriceSource) -> Self {
        self.source = source;
        self
    }

    /// Draw every value in `color`.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.positive_color = color;
        self.negative_color = color;
        self
    }
}

impl Default for TrendStrengthIndex {
    fn default() -> Self {
        Self::new(14)
    }
}

impl Indicator for TrendStrengthIndex {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(self.source))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Length", 2, usize::MAX),
        source: choice("Source", PriceSource::all()),
        bullish_color: color("Bullish colour"),
        bearish_color: color("Bearish colour")
    ; {});

    fn name(&self) -> &str {
        "Trend Strength Index"
    }

    fn desc(&self) -> &str {
        "Trend Strength Index - Rolling correlation of price with bar position (-1 to 1)"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let (period, source) = (self.period, self.source);
        self.stepper
            .run(data, from, &mut self.values, |window, bar| {
                let price = source.compute(bar.open, bar.high, bar.low, bar.close);
                window.push_back(Bar::new(bar.time, price, price, price, price, 0.0));
                if window.len() > period {
                    window.pop_front();
                }
                if window.len() < period || window.iter().any(|bar| !bar.close.is_finite()) {
                    return IndicatorValue::None;
                }
                Moments::of(window.make_contiguous(), PriceSource::Close)
                    .fit()
                    .and_then(|fit| fit.correlation)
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
        vec![self.positive_color, self.negative_color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(&color) = colors.first() {
            self.positive_color = color;
        }
        if let Some(&color) = colors.get(1) {
            self.negative_color = color;
        }
    }

    fn plot_variants(&self, _line: usize) -> Vec<crate::studies::PlotVariant> {
        vec![crate::studies::PlotVariant::new(
            "Below zero",
            self.negative_color,
        )]
    }

    fn plot_variant(&self, _line: usize, bar: usize) -> Option<usize> {
        (self.values.value(0, bar)? < 0.0).then_some(0)
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        self.plot_variant(line, bar).map(|_| self.negative_color)
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Fixed(2)
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            // A margin keeps the guides at 1 and -1 inside the pane.
            range: Some((-1.1, 1.1)),
            levels: vec![
                (0.0, palette::GRAY.gamma_multiply_u8(128), "Zero"),
                (1.0, opaque(self.bullish_color), "Bullish Band"),
                (-1.0, opaque(self.bearish_color), "Bearish Band"),
            ],
            ..Default::default()
        }
    }

    fn gradients(&self) -> Vec<crate::studies::StudyGradient> {
        [
            (
                "Bullish shading",
                [1.0, 0.0],
                [self.bullish_color, Color32::TRANSPARENT],
            ),
            (
                "Bearish shading",
                [0.0, -1.0],
                [Color32::TRANSPARENT, self.bearish_color],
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
        vec![format!("Trend Strength({})", self.period)]
    }
}

/// `colour` at full opacity. The up and down colours at 10% opacity, the default Bullish and
/// Bearish colours, give their guides the up and down colours exactly, which their 8-bit
/// premultiplied channels hold only to within a few units.
fn opaque(colour: Color32) -> Color32 {
    let [r, g, b, _] = colour.to_srgba_unmultiplied();
    let full = Color32::from_rgb(r, g, b);
    [palette::UP, palette::DOWN]
        .into_iter()
        .find(|exact| exact.gamma_multiply_u8(26) == colour)
        .unwrap_or(full)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn bars(closes: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                Bar::new(
                    Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                    c,
                    c,
                    c,
                    c,
                    1.0,
                )
            })
            .collect()
    }

    fn rolling(closes: &[f64], period: usize) -> Vec<Option<f64>> {
        let mut tsi = TrendStrengthIndex::new(period);
        tsi.calculate(&bars(closes));
        tsi.values()
            .to_rows()
            .into_iter()
            .map(|v| match v {
                IndicatorValue::Single(v) => Some(v),
                _ => None,
            })
            .collect()
    }

    /// Period 3 over 1, 2, 4, 3, 3, 3 against positions 0, 1, 2, from the centred sums
    /// r = sxy / sqrt(sxx * syy), with sxx = 2: 1, 2, 4 has sxy 3 and syy 14/3; 2, 4, 3 has
    /// sxy 1 and syy 2; 4, 3, 3 has sxy -1 and syy 2/3; 3, 3, 3 is flat. A straight fall is -1.
    #[test]
    fn rolling_correlation_matches_hand_values() {
        let got = rolling(&[1.0, 2.0, 4.0, 3.0, 3.0, 3.0], 3);
        let want = [
            None,
            None,
            Some(3.0 / (2.0 * 14.0 / 3.0_f64).sqrt()),
            Some(1.0 / (2.0 * 2.0_f64).sqrt()),
            Some(-1.0 / (2.0 * 2.0 / 3.0_f64).sqrt()),
            None,
        ];
        for (got, want) in got.iter().zip(want) {
            match (got, want) {
                (Some(got), Some(want)) => assert!((got - want).abs() < 1e-12, "{got} {want}"),
                _ => assert_eq!(*got, want),
            }
        }
        assert_eq!(rolling(&[5.0, 4.0, 3.0, 2.0], 4)[3], Some(-1.0));
    }

    /// Values below zero take the plot's Below zero colour and other values the plot colour,
    /// through an edit, undo of a later change and a template; a template saved with one colour
    /// draws every value in it. Period 3 over 1, 2, 3, 2, 1 gives no value, no value, 1, 0, -1.
    #[test]
    fn values_are_coloured_by_their_sign() {
        use crate::studies::{ConfiguredStudy, StudyTemplate};
        let data = bars(&[1.0, 2.0, 3.0, 2.0, 1.0]);
        let colours = |study: &dyn Indicator| -> Vec<Color32> {
            (0..data.len())
                .map(|bar| {
                    study
                        .plot_color(0, bar)
                        .unwrap_or(study.plot_style(0).color)
                })
                .collect()
        };
        let (up, down) = (palette::UP, palette::DOWN);
        let (gold, blue) = (Color32::GOLD, Color32::BLUE);
        let mut study = ConfiguredStudy::new(Box::new(TrendStrengthIndex::new(3)));
        study.calculate(&data);
        assert_eq!(colours(&study), [up, up, up, up, down]);
        let mut settings = study.settings();
        settings.plots[0].color = gold;
        settings.plot_variants[0][0].color = blue;
        study.apply_settings(&[], settings).unwrap();
        study.calculate(&data);
        let edited = [gold, gold, gold, gold, blue];
        assert_eq!(colours(&study), edited);
        let saved = study.snapshot_settings();
        study.set_colors(vec![up, down]);
        study.restore_settings(&saved).unwrap();
        study.calculate(&data);
        assert_eq!(colours(&study), edited);
        let mut restored = StudyTemplate::from_study(&study).create().unwrap();
        restored.calculate(&data);
        assert_eq!(colours(restored.as_ref()), edited);
        // Saved in gold before the study had a Below zero colour.
        let saved = r#"{"name":"Trend Strength Index","inputs":[["period",{"Length":3}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TrendStrengthIndex.html","plots":[{"color":[255,215,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":3,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[16,13,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let mut restored = serde_json::from_str::<StudyTemplate>(saved)
            .unwrap()
            .create()
            .unwrap();
        restored.calculate(&data);
        assert_eq!(colours(restored.as_ref()), [gold; 5]);
    }

    /// A new study shades both sides of zero; a save from before the band guides and shading keeps
    /// its zero guide and three decimals, with the new guides and shading hidden.
    #[test]
    fn older_saves_keep_their_zero_guide_decimals_and_no_shading() {
        use crate::studies::{ConfiguredStudy, LevelStyle, StudyTemplate};
        let ramps = |study: &dyn Indicator| -> Vec<_> {
            study
                .gradients()
                .iter()
                .map(|fill| (fill.name, fill.plot, fill.baseline, fill.range, fill.colors))
                .collect()
        };
        let (bull, bear) = (
            palette::UP.gamma_multiply_u8(26),
            palette::DOWN.gamma_multiply_u8(26),
        );
        let clear = Color32::TRANSPARENT;
        let study = ConfiguredStudy::new(Box::new(TrendStrengthIndex::default()));
        assert_eq!(
            ramps(&study),
            [
                ("Bullish shading", 0, 0.0, [1.0, 0.0], [bull, clear]),
                ("Bearish shading", 0, 0.0, [0.0, -1.0], [clear, bear]),
            ]
        );
        assert!(study.settings().gradients.iter().all(|fill| fill.visible));
        // Saved in gold before the study had a Below zero colour, band guides or shading.
        let saved = r#"{"name":"Trend Strength Index","inputs":[["period",{"Length":3}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TrendStrengthIndex.html","plots":[{"color":[255,215,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":3,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[16,13,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let template = serde_json::from_str::<StudyTemplate>(saved).unwrap();
        let declared = study.settings().levels;
        let hidden = |level: LevelStyle| LevelStyle {
            visible: false,
            ..level
        };
        let restored = template.create().unwrap();
        assert_eq!(
            restored.settings().levels,
            [
                template.settings.levels[0],
                hidden(declared[1]),
                hidden(declared[2])
            ]
        );
        assert!(
            restored
                .settings()
                .gradients
                .iter()
                .all(|fill| !fill.visible)
        );
        assert!(
            restored
                .gradients()
                .iter()
                .all(|fill| fill.colors == [clear; 2])
        );
        assert_eq!(restored.precision(), Some(3));
        // It keeps its range until a band guide is shown, which then opens a margin around it.
        assert_eq!(study.pane().range, Some((-1.1, 1.1)));
        assert_eq!(restored.pane().range, Some((-1.0, 1.0)));
        let mut restored = StudyTemplate::from_study(restored.as_ref())
            .create()
            .unwrap();
        assert_eq!(restored.pane().range, Some((-1.0, 1.0)));
        let mut shown = restored.settings();
        shown.levels[2].visible = true;
        restored.apply_settings(&[], shown).unwrap();
        assert_eq!(restored.pane().range, Some((-1.1, 1.1)));
        let unset = saved.replace(r#""precision":3"#, r#""precision":null"#);
        let restored = serde_json::from_str::<StudyTemplate>(&unset)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(restored.precision(), Some(3));
    }

    /// The Bullish and Bearish colours start as the up and down colours at 10% opacity. Each
    /// recolours its guide at full opacity and its shading at its own opacity, through
    /// `apply_settings` and `set_input`, while the line keeps its colours; a guide restyled in the
    /// same edit keeps its style. Templates restore their styles as saved, also one saved before
    /// the two colours, which opens with them at their defaults.
    #[test]
    fn bullish_and_bearish_colours_drive_their_guide_and_shading() {
        use crate::studies::{ConfiguredStudy, InputValue::Color, StudyTemplate};
        let styles = |study: &dyn Indicator| {
            let (levels, shading) = (study.pane().levels, study.gradients());
            (
                levels[1].1,
                levels[2].1,
                shading[0].colors,
                shading[1].colors,
            )
        };
        let input = |study: &dyn Indicator, id: &str| {
            study
                .inputs()
                .into_iter()
                .find(|input| input.id == id)
                .map(|input| (input.label, input.value))
        };
        let clear = Color32::TRANSPARENT;
        let (bull, bear) = (
            Color32::from_rgba_premultiplied(1, 16, 13, 26),
            Color32::from_rgba_premultiplied(25, 6, 7, 26),
        );
        let mut study = ConfiguredStudy::new(Box::new(TrendStrengthIndex::default()));
        assert_eq!(
            input(&study, "bullish_color"),
            Some(("Bullish colour".into(), Color(bull)))
        );
        assert_eq!(
            input(&study, "bearish_color"),
            Some(("Bearish colour".into(), Color(bear)))
        );
        assert_eq!(
            styles(&study),
            (palette::UP, palette::DOWN, [bull, clear], [clear, bear])
        );
        // Gold at 10% opacity draws its guide in gold at full opacity, as far as the stored
        // channels tell: 22 * 255 / 26 is 215.8.
        let gold = Color32::from_rgba_premultiplied(26, 22, 0, 26);
        study
            .apply_settings(&[("bullish_color".into(), Color(gold))], study.settings())
            .unwrap();
        assert_eq!(
            styles(&study),
            (
                Color32::from_rgb(255, 216, 0),
                palette::DOWN,
                [gold, clear],
                [clear, bear]
            )
        );
        assert_eq!(study.plot_style(0).color, palette::UP);
        assert_eq!(study.settings().plot_variants[0][0].color, palette::DOWN);
        let blue = Color32::BLUE;
        study.set_input("bearish_color", Color(blue)).unwrap();
        assert_eq!(styles(&study).1, blue);
        assert_eq!(styles(&study).3, [clear, blue]);
        let mut settings = study.settings();
        settings.levels[1].color = Color32::RED;
        study
            .apply_settings(&[("bullish_color".into(), Color(Color32::WHITE))], settings)
            .unwrap();
        let white = [Color32::WHITE, clear];
        assert_eq!(styles(&study), (Color32::RED, blue, white, [clear, blue]));
        // Restyled back to the up colour while the colour stays white.
        let mut settings = study.settings();
        settings.levels[1].color = palette::UP;
        study.apply_settings(&[], settings).unwrap();
        let restored = StudyTemplate::from_study(&study).create().unwrap();
        assert_eq!(
            styles(restored.as_ref()),
            (palette::UP, blue, white, [clear, blue])
        );
        assert_eq!(
            input(restored.as_ref(), "bullish_color").unwrap().1,
            Color(Color32::WHITE)
        );
        // Saved before the two colours, with a gold guide at 1 and gold shading above zero.
        let saved = r#"{"name":"Trend Strength Index","inputs":[["period",{"Length":14}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TrendStrengthIndex.html","plots":[{"color":[8,153,129,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[255,215,0,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[242,54,69,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[1,10,8,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[{"name":"Below zero","color":[242,54,69,255],"width":1.0}]],"background":null,"background_visible":true,"fills":[],"gradients":[{"colors":[[26,22,0,26],[0,0,0,0]],"visible":true},{"colors":[[0,0,0,0],[25,6,7,26]],"visible":true}]},"visible":true,"scale":"Independent"}"#;
        let restored = serde_json::from_str::<StudyTemplate>(saved)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(
            styles(restored.as_ref()),
            (Color32::GOLD, palette::DOWN, [gold, clear], [clear, bear])
        );
        assert_eq!(
            input(restored.as_ref(), "bullish_color").unwrap().1,
            Color(bull)
        );
        assert_eq!(
            input(restored.as_ref(), "bearish_color").unwrap().1,
            Color(bear)
        );
    }

    /// A missing price blanks every window that holds it and keeps later bar positions true.
    #[test]
    fn missing_price_blanks_its_windows() {
        let got = rolling(&[1.0, 2.0, f64::NAN, 4.0, 5.0, 6.0], 3);
        assert_eq!(got[..5], [None; 5]);
        assert!((got[5].unwrap() - 1.0).abs() < 1e-12);
    }

    /// A new study's pane draws its guides at 1 and -1 whole inside the pane, in both themes.
    #[test]
    #[cfg(feature = "widget")]
    fn band_guides_paint_inside_the_pane() {
        use crate::widget::test_frames::{chart, run};
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            let ctx = egui::Context::default();
            // Closes that cycle keep the line near zero, away from the guides.
            let mut chart = chart(&[100.0, 108.0, 104.0], &[110.0, 115.0, 113.0]);
            chart.set_theme(&ctx, &theme);
            chart.add_indicator(Box::new(TrendStrengthIndex::default()));
            run(&ctx, &mut chart, 0.0, Vec::new());
            let (shapes, _) = run(&ctx, &mut chart, 0.1, Vec::new());
            let pane = chart.get_rendered_indicator_panes()[0].clone();
            let rect = pane.chart_rect;
            for (value, color) in [(1.0, palette::UP), (-1.0, palette::DOWN)] {
                let y = rect.bottom()
                    - ((value - pane.y_min) / (pane.y_max - pane.y_min)) as f32 * rect.height();
                let dashes: Vec<_> = shapes
                    .iter()
                    .filter_map(|(clip, shape)| match shape {
                        egui::Shape::LineSegment { points, stroke }
                            if stroke.color == color
                                && points[0].y == points[1].y
                                && (points[0].y - y).abs() < 0.5 =>
                        {
                            Some((*clip, points[0].y, stroke.width))
                        }
                        _ => None,
                    })
                    .collect();
                assert!(!dashes.is_empty(), "{value}");
                for (clip, y, width) in dashes {
                    assert!(
                        y - width / 2.0 >= clip.top() && y + width / 2.0 <= clip.bottom(),
                        "{value}: {y} in {clip:?}"
                    );
                }
            }
        }
    }
}
