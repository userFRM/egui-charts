//! Named templates stored by the host, without accounts or a storage backend in the library.

mod dialog;
mod store;

pub use dialog::TemplateDialog;
pub use store::TemplateStore;

pub use crate::drawings::DrawingTemplate;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawings::{ChartPoint, Drawing, DrawingToolType, ImageConfig};
    use crate::studies::{ConfiguredStudy, Indicator, StudyTemplate};

    #[test]
    fn templates_round_trip_settings_study_inputs_and_drawing_properties_without_geometry() {
        let mut settings = crate::widget::settings::ChartSettingsState::default();
        settings.margins.top_percent = 12.5;
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<crate::widget::settings::ChartSettingsState>(&json).unwrap(),
            settings
        );
        let mut study = ConfiguredStudy::new(Box::new(crate::studies::SMA::new(7)));
        let mut style = study.settings();
        style.plots[0].color = egui::Color32::YELLOW;
        study.apply_settings(&[], style.clone()).unwrap();
        study.set_visible(false);
        let recipe = StudyTemplate::from_study(&study);
        let recipe: StudyTemplate =
            serde_json::from_str(&serde_json::to_string(&recipe).unwrap()).unwrap();
        let restored = recipe.create().unwrap();
        assert_eq!(restored.inputs()[0].value, study.inputs()[0].value);
        assert_eq!(restored.settings(), style);
        assert!(!restored.is_visible());
        let mut drawing = Drawing::new(17, DrawingToolType::TrendLine);
        drawing.chart_points = vec![ChartPoint::new(3.0, 100.0), ChartPoint::new(5.0, 200.0)];
        drawing.completed = true;
        drawing.stored_id = Some("host-id".into());
        drawing.notes = Some("note".into());
        drawing.label = Some("name".into());
        drawing.post = Some(crate::model::PostLink::new("https://example.invalid/a"));
        drawing.screen_anchor = Some([0.25, 0.75]);
        drawing.text_zoom_spacing = Some(6.5);
        drawing.pane = Some(7);
        drawing.folder = vec!["Analysis".into()];
        let mut template = DrawingTemplate::from_drawing(&drawing);
        template.settings.stroke_width = 4.0;
        template.settings.glyph_angle = 30.0;
        let template: DrawingTemplate =
            serde_json::from_str(&serde_json::to_string(&template).unwrap()).unwrap();
        assert!(template.settings.chart_points.is_empty());
        assert!(template.settings.screen_anchor.is_none());
        assert!(template.settings.text_zoom_spacing.is_none());
        assert!(template.settings.pane.is_none());
        assert!(template.settings.post.is_none());
        assert!(template.settings.folder.is_empty());
        drawing.pane = Some(9);
        drawing.folder.push("Levels".into());
        template.apply_to(&mut drawing).unwrap();
        assert_eq!(drawing.stroke_width, 4.0);
        assert_eq!(drawing.glyph_angle, 30.0);
        assert_eq!(drawing.id, 17);
        assert_eq!(drawing.stored_id.as_deref(), Some("host-id"));
        assert_eq!(drawing.notes.as_deref(), Some("note"));
        assert_eq!(drawing.label.as_deref(), Some("name"));
        assert_eq!(
            drawing.post,
            Some(crate::model::PostLink::new("https://example.invalid/a"))
        );
        assert_eq!(drawing.chart_points.len(), 2);
        assert_eq!(drawing.screen_anchor, Some([0.25, 0.75]));
        assert_eq!(drawing.text_zoom_spacing, Some(6.5));
        assert_eq!(drawing.pane, Some(9));
        assert_eq!(drawing.folder, ["Analysis", "Levels"]);
        assert_eq!(drawing.chart_points[0].bar_idx, 3.0);
        assert!(drawing.completed);
        // A template styles a picture without locking or hiding it, or replacing it or its frame.
        let image = |url: &str, size, opacity, angle| {
            let mut picture = Drawing::new(1, DrawingToolType::Image);
            picture.text = Some(url.into());
            picture.image = Some(ImageConfig {
                size: Some(size),
                opacity,
                angle,
            });
            picture
        };
        let mut source = image("https://example.invalid/a.png", [10.0, 10.0], 128, 30.0);
        (source.locked, source.visible, source.modified_at) = (true, false, Some(5));
        let mut picture = image("https://example.invalid/b.png", [40.0, 30.0], 255, 0.0);
        picture.modified_at = Some(9);
        picture.user_edit_enabled = false;
        DrawingTemplate::from_drawing(&source)
            .apply_to(&mut picture)
            .unwrap();
        assert_eq!(
            (
                picture.locked,
                picture.visible,
                picture.user_edit_enabled,
                picture.modified_at
            ),
            (false, true, false, Some(9))
        );
        assert_eq!(
            picture.text.as_deref(),
            Some("https://example.invalid/b.png")
        );
        assert_eq!(
            picture.image,
            Some(ImageConfig {
                size: Some([40.0, 30.0]),
                opacity: 128,
                angle: 30.0,
            })
        );
    }
}
