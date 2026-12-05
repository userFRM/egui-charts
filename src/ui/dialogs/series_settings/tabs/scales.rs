//! Scales and lines and Alerts tabs of the series settings dialog.

use super::SymbolTab;
use crate::chart::series::SeriesSettings;
use crate::localization as l10n;
use crate::scales::PriceScaleMode;
use crate::ui_kit::FormGrid;
use crate::ui_kit::ext::UiExt;
use egui::Ui;

/// Scales and lines tab renderer
#[derive(Debug)]
pub struct ScalesTab;

impl ScalesTab {
    /// Show the scales and lines tab content
    pub fn show(ui: &mut Ui, settings: &mut SeriesSettings) {
        ui.space_md();

        ui.label(l10n::text(ui.ctx(), "Price scale"));
        ui.space_sm();

        FormGrid::new("scales_price_grid").show(ui, |ui| {
            // Scale mode
            let label = ui.label(l10n::text(ui.ctx(), "Scale mode"));
            ui.label_inputs_by(label.id, |ui| {
                ui.combo_select(
                    "scale_mode",
                    &mut settings.price_scale_mode,
                    [
                        PriceScaleMode::Normal,
                        PriceScaleMode::Logarithmic,
                        PriceScaleMode::Percentage,
                        PriceScaleMode::IndexedTo100,
                    ],
                    |v| Self::scale_mode_label(*v).to_string(),
                );
            });
            ui.end_row();

            // Invert scale
            let label = ui.label(l10n::text(ui.ctx(), "Invert scale"));
            ui.checkbox(&mut settings.invert_scale, "")
                .labelled_by(label.id);
            ui.end_row();
        });

        ui.space_xl();
        ui.separator();
        ui.space_xl();

        ui.label(l10n::text(ui.ctx(), "Lines"));
        ui.space_sm();

        FormGrid::new("scales_lines_grid").show(ui, |ui| {
            // Show price line
            let label = ui.label(l10n::text(ui.ctx(), "Show last price line"));
            ui.checkbox(&mut settings.show_price_line, "")
                .labelled_by(label.id);
            ui.end_row();

            // Show previous close line
            let label = ui.label(l10n::text(ui.ctx(), "Show previous close line"));
            ui.checkbox(&mut settings.show_prev_close_line, "")
                .labelled_by(label.id);
            ui.end_row();
        });
    }

    fn scale_mode_label(mode: PriceScaleMode) -> &'static str {
        match mode {
            PriceScaleMode::Normal => "Regular",
            PriceScaleMode::Logarithmic => "Logarithmic",
            PriceScaleMode::Percentage => "Percentage",
            PriceScaleMode::IndexedTo100 => "Indexed to 100",
        }
    }
}

/// Alerts tab renderer: how the series draws its alert levels.
#[derive(Debug)]
pub struct AlertsTab;

impl AlertsTab {
    /// Show the alerts tab content
    pub fn show(ui: &mut Ui, settings: &mut SeriesSettings) {
        ui.space_md();

        ui.label(l10n::text(ui.ctx(), "Alert levels"));
        ui.space_sm();

        FormGrid::new("series_alerts_grid").show(ui, |ui| {
            let label = ui.label(l10n::text(ui.ctx(), "Show alerts"));
            ui.checkbox(&mut settings.alerts.visible, "")
                .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(l10n::text(ui.ctx(), "Show alert labels"));
            ui.checkbox(&mut settings.alerts.labels, "")
                .labelled_by(label.id);
            ui.end_row();

            ui.label(l10n::text(ui.ctx(), "Alert colour"));
            let mut shown = settings.alerts.color.unwrap_or(settings.chart_alert_color);
            if SymbolTab::color_picker(ui, &mut shown) {
                settings.alerts.color = Some(shown);
            }
            let mut custom = settings.alerts.color.is_some();
            if ui
                .checkbox(&mut custom, l10n::text(ui.ctx(), "Custom"))
                .changed()
            {
                settings.alerts.color = custom.then_some(shown);
            }
            ui.end_row();
        });
    }
}
