use super::smoothing::Smoothing;
use crate::model::Bar;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Force Index
/// Measures the force behind price movements using price change and volume
/// Developed by Alexander Elder
#[derive(Clone, Debug)]
pub struct ForceIndex {
    /// EMA period for smoothing (typically 13)
    period: usize,
    values: IndicatorValues,
    stepper: Stepper<(Option<f64>, Smoothing)>,
    color: Color32,
    visible: bool,
}

impl ForceIndex {
    /// Create with a lookback of `period` bars, clamped to at least 1.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            color: crate::studies::palette::RED,
            visible: true,
        }
    }

    /// Set the plot color.
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for ForceIndex {
    fn default() -> Self {
        Self::new(13)
    }
}

impl Indicator for ForceIndex {
    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Volume
    }

    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Period", 1, usize::MAX)
    ; {});

    fn name(&self) -> &str {
        "Force Index"
    }

    fn desc(&self) -> &str {
        "Force Index - Measures force behind price movements"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if !bar.close.is_finite() || !bar.volume.is_finite() {
                    return IndicatorValue::None;
                }
                let raw = state
                    .0
                    .map_or(f64::NAN, |previous| (bar.close - previous) * bar.volume);
                state.0 = Some(bar.close);
                IndicatorValue::Single(state.1.next(
                    raw,
                    self.period,
                    2.0 / (self.period as f64 + 1.0),
                ))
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

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![(0.0, crate::studies::palette::GRAY, "Zero")],
            ..Default::default()
        }
    }

    fn is_overlay(&self) -> bool {
        false // Separate pane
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
        vec![format!("Force({})", self.period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{IndicatorFactory, StudyTemplate};

    #[test]
    fn force_index_opens_red_and_keeps_saved_colours() {
        for study in [
            Box::new(ForceIndex::new(13)) as Box<dyn Indicator>,
            Box::new(ForceIndex::default()),
            IndicatorFactory::new().create("Force Index").unwrap(),
        ] {
            assert_eq!(study.colors()[0], Color32::from_rgb(242, 54, 69));
            assert_eq!(study.plot_style(0).color, Color32::from_rgb(242, 54, 69));
        }
        let custom = Color32::from_rgba_premultiplied(12, 34, 56, 100);
        assert_eq!(ForceIndex::new(13).with_color(custom).colors(), [custom]);
        // Captured on origin/main db55164ca, before the opening hue changed.
        let text = r#"{"name":"Force Index","inputs":[["period",{"Length":13}],["source",{"Source":{"Price":"Close"}}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ForceIndex.html","plots":[{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":3,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[15,4,3,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":false,"scale":"Independent"}"#;
        let old: serde_json::Value = serde_json::from_str(text).unwrap();
        for (color, sparse) in [
            (Color32::from_rgb(244, 67, 54), false),
            (custom, false),
            (Color32::from_rgb(244, 67, 54), true),
        ] {
            let mut json = old.clone();
            json["settings"]["plots"][0]["color"] = serde_json::to_value(color).unwrap();
            if sparse {
                let settings = json["settings"].as_object_mut().unwrap();
                settings.remove("levels");
                settings.remove("plot_variants");
            }
            let mut saved: StudyTemplate = serde_json::from_value(json).unwrap();
            for _ in 0..2 {
                let study = saved.create().unwrap();
                assert_eq!(study.plot_style(0).color, color);
                assert_eq!(study.settings().precision, Some(3));
                assert!(!study.is_visible());
                saved = StudyTemplate::from_study(study.as_ref());
            }
        }
        let mut invalid = old;
        invalid["settings"]["plots"][0]
            .as_object_mut()
            .unwrap()
            .remove("color");
        assert!(serde_json::from_value::<StudyTemplate>(invalid).is_err());
    }
}
