//! Events, trading and alerts tabs of the chart settings dialog.

use super::super::SettingsDialog;
use super::{
    TRADING_INDENT, TRADING_LABEL_WIDTH, pick_color, styled_checkbox, styled_dropdown,
    trading_option,
};
use crate::chart::PnlUnit;
use crate::localization as l10n;
use crate::theme::{Theme, ThemeExt};
use crate::ui_kit::ext::UiExt;
use crate::widget::settings::TradingNotifications;
use egui::{Color32, RichText, Ui};

impl SettingsDialog {
    pub(in super::super) fn draw_events_tab(&mut self, ui: &mut Ui, theme: &Theme) {
        self.draw_section_header(ui, "EVENT VISIBILITY", theme);
        let events = &mut self.settings.events;
        for (value, label) in [
            (&mut events.show_dividends, "Dividends"),
            (&mut events.show_splits, "Splits"),
            (&mut events.show_earnings, "Earnings"),
            (&mut events.show_earnings_breaks, "Earnings breaks"),
            (&mut events.show_economic_events, "Economic events"),
            (&mut events.show_news, "News"),
            (&mut events.show_news_notifications, "News notifications"),
            (&mut events.show_ideas, "Ideas"),
        ] {
            styled_checkbox(ui, value, label, theme.ui.text);
        }
        // Settings that hold no choice keep the chart's until the switch is used.
        let mut session_breaks = self.settings.show_session_breaks.unwrap_or_default();
        if styled_checkbox(ui, &mut session_breaks, "Session breaks", theme.ui.text) {
            self.settings.show_session_breaks = Some(session_breaks);
        }
    }

    pub(in super::super) fn draw_trading_tab(&mut self, ui: &mut Ui, theme: &Theme) {
        let text = theme.ui.text;
        self.draw_section_header(ui, "GENERAL", theme);
        styled_checkbox(
            ui,
            &mut self.settings.status_line.show_quote_boxes,
            "Buy/sell buttons",
            text,
        );
        ui.add_enabled_ui(self.settings.status_line.show_quote_boxes, |ui| {
            trading_option(
                ui,
                TRADING_INDENT,
                &mut self.settings.status_line.quote_panel,
                "Movable panel",
                text,
                |_| {},
            );
        });
        let trading = &mut self.settings.trading;
        styled_checkbox(
            ui,
            &mut trading.instant_orders,
            "Instant orders placement",
            text,
        );
        sound_controls(
            ui,
            "Play sound for executions",
            Some(&mut trading.play_execution_sound),
            &mut trading.execution_sound,
            &mut trading.execution_sound_volume,
            &self.execution_sounds,
            &mut self.sound_preview,
        );
        ui.horizontal(|ui| {
            ui.set_min_height(42.0);
            ui.label(
                RichText::new(l10n::text(ui.ctx(), "Notifications"))
                    .size(ui.active_theme().text.title)
                    .color(text),
            );
            ui.add_space((TRADING_LABEL_WIDTH - ui.min_rect().width()).max(0.0));
            let level = &mut trading.notifications;
            styled_dropdown(
                ui,
                "trading_notifications",
                180.0,
                text,
                level.label(),
                |ui| {
                    for option in TradingNotifications::ALL {
                        ui.selectable_value(level, option, l10n::text(ui.ctx(), option.label()));
                    }
                },
            )
            .accessible_name(l10n::text(ui.ctx(), "Notifications"));
        });
        ui.add_space(ui.active_theme().spacing.sm);

        ui.add_space(theme.spacing.xxxl);
        self.draw_section_header(ui, "APPEARANCE", theme);
        let pips = self.pips_offered;
        let trading = &mut self.settings.trading;
        styled_checkbox(ui, &mut trading.bid_ask_labels, "Bid and ask labels", text);
        styled_checkbox(ui, &mut trading.show_positions, "Positions", text);
        ui.add_enabled_ui(trading.show_positions, |ui| {
            let unit = &mut trading.position_pnl_unit;
            let shown = trading.position_pnl;
            trading_option(
                ui,
                TRADING_INDENT,
                &mut trading.position_pnl,
                "Profit & loss",
                text,
                |ui| {
                    let name = "Profit & loss unit";
                    pnl_unit_dropdown(ui, "position_pnl_unit", name, shown, pips, unit, text)
                },
            );
            trading_option(
                ui,
                TRADING_INDENT,
                &mut trading.reverse_button,
                "Reverse button on hover",
                text,
                |_| {},
            );
        });
        styled_checkbox(ui, &mut trading.show_orders, "Orders", text);
        ui.add_enabled_ui(trading.show_orders, |ui| {
            let unit = &mut trading.bracket_pnl_unit;
            let shown = trading.bracket_pnl;
            trading_option(
                ui,
                0.0,
                &mut trading.bracket_pnl,
                "Brackets profit & loss",
                text,
                |ui| {
                    let name = "Brackets profit & loss unit";
                    pnl_unit_dropdown(ui, "bracket_pnl_unit", name, shown, pips, unit, text)
                },
            );
        });
        styled_checkbox(ui, &mut trading.extend_lines, "Extend lines left", text);
        trading_row(ui, "Line width", text, |ui| {
            ui.add(
                egui::DragValue::new(&mut trading.line_width)
                    .range(1.0..=4.0)
                    .clamp_existing_to_range(false)
                    .speed(0.5)
                    .suffix(l10n::text(ui.ctx(), " px")),
            )
            .accessible_name(l10n::text(ui.ctx(), "Line width"));
        });
        ui.add_enabled_ui(!trading.extend_lines, |ui| {
            trading_row(ui, "Line length", text, |ui| {
                // Edited as a percentage of the chart width, stored as a share.
                let mut percent = trading.line_length * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut percent)
                            .range(0.0..=100.0)
                            .clamp_existing_to_range(false)
                            .speed(1.0)
                            .suffix(" %"),
                    )
                    .accessible_name(l10n::text(ui.ctx(), "Line length"))
                    .on_hover_text(l10n::text(
                        ui.ctx(),
                        "Share of the chart width from the right edge; 0 % starts lines at their labels",
                    ))
                    .changed()
                {
                    trading.line_length = percent / 100.0;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.set_min_height(42.0);
            ui.label(
                RichText::new(l10n::text(ui.ctx(), "Label alignment"))
                    .size(ui.active_theme().text.title)
                    .color(text),
            );
            ui.add_space((TRADING_LABEL_WIDTH - ui.min_rect().width()).max(0.0));
            let alignment = &mut trading.label_alignment;
            use crate::chart::TradingLabelAlignment::{Center, Left, Right};
            let label = match alignment {
                Left => "Left",
                Center => "Center",
                Right => "Right",
            };
            styled_dropdown(ui, "trading_label_alignment", 140.0, text, label, |ui| {
                for (option, label) in [(Left, "Left"), (Center, "Center"), (Right, "Right")] {
                    ui.selectable_value(alignment, option, l10n::text(ui.ctx(), label));
                }
            })
            .accessible_name(l10n::text(ui.ctx(), "Label alignment"));
        });
        ui.add_space(ui.active_theme().spacing.sm);
        styled_checkbox(
            ui,
            &mut trading.include_in_image,
            "Include trading overlays in images",
            text,
        );
        styled_checkbox(ui, &mut trading.show_executions, "Executions", text);
        ui.add_enabled_ui(trading.show_executions, |ui| {
            trading_option(
                ui,
                TRADING_INDENT,
                &mut trading.show_execution_labels,
                "Executions labels",
                text,
                |_| {},
            );
            ui.add_enabled_ui(trading.show_execution_labels, |ui| {
                trading_option(
                    ui,
                    2.0 * TRADING_INDENT,
                    &mut trading.show_execution_prices,
                    "Execution prices",
                    text,
                    |_| {},
                );
            });
        });
    }

    pub(in super::super) fn draw_alerts_tab(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            ui.add_space(0.0);
            ui.vertical(|ui| {
                self.draw_section_header(ui, "ALERT SETTINGS", theme);
                let alerts = &mut self.settings.alerts;
                sound_controls(
                    ui,
                    "Alert sound",
                    None,
                    &mut alerts.sound,
                    &mut alerts.sound_volume,
                    &self.execution_sounds,
                    &mut self.sound_preview,
                );

                self.draw_setting_row_with_controls(ui, "Color", theme, |ui, dialog| {
                    pick_color(
                        ui,
                        &mut dialog.color_picker_states.alert,
                        "alert",
                        &mut dialog.settings.alerts.alert_color,
                    );
                });

                ui.add_space(ui.active_theme().spacing.xxl);
                self.draw_section_header(ui, "VISIBILITY", theme);

                styled_checkbox(
                    ui,
                    &mut self.settings.alerts.show_alerts,
                    "Show alerts",
                    theme.ui.text,
                );
                styled_checkbox(
                    ui,
                    &mut self.settings.alerts.show_alert_labels,
                    "Show alert labels",
                    theme.ui.text,
                );
                styled_checkbox(
                    ui,
                    &mut self.settings.alerts.show_active_only,
                    "Show active alerts only",
                    theme.ui.text,
                );

                ui.add_space(ui.active_theme().spacing.xxl);
                self.draw_section_header(ui, "NOTIFICATIONS", theme);

                styled_checkbox(
                    ui,
                    &mut self.settings.alerts.desktop_notifications,
                    "Also notify on the desktop",
                    theme.ui.text,
                );
                styled_checkbox(
                    ui,
                    &mut self.settings.alerts.close_toasts,
                    "Close toasts after their lifetime",
                    theme.ui.text,
                );
                self.draw_setting_row_with_controls(ui, "Lifetime", theme, |ui, dialog| {
                    let alerts = &mut dialog.settings.alerts;
                    ui.add_enabled(
                        alerts.close_toasts,
                        egui::DragValue::new(&mut alerts.notification_seconds)
                            .range(1..=300)
                            .suffix(l10n::text(ui.ctx(), " s")),
                    );
                });
            });
        });
    }
}

/// A choice of `sounds` with a volume and a Test sound button. With `enabled`, a checkbox
/// labelled `label`, shown even without sounds, turns them on; without it, `label` names the row
/// and they stay enabled.
fn sound_controls(
    ui: &mut Ui,
    label: &str,
    enabled: Option<&mut bool>,
    sound: &mut String,
    volume: &mut f32,
    sounds: &[String],
    preview: &mut Option<(String, f32)>,
) {
    let text = ui.active_theme().ui.text;
    let on = match enabled {
        Some(enabled) => {
            styled_checkbox(ui, enabled, label, text);
            *enabled
        }
        // Without a sound to choose, there is no row to name.
        None if sounds.is_empty() => return,
        None => {
            // The height and spacing of a styled_checkbox row, so both tabs line up.
            ui.horizontal(|ui| {
                ui.set_min_height(42.0);
                ui.label(
                    RichText::new(l10n::text(ui.ctx(), label))
                        .size(ui.active_theme().text.title)
                        .color(text),
                );
            });
            ui.add_space(ui.active_theme().spacing.sm);
            true
        }
    };
    let Some(first) = sounds.first() else { return };
    if sound.is_empty() {
        sound.clone_from(first);
    }
    ui.add_enabled_ui(on, |ui| {
        ui.horizontal(|ui| {
            ui.combo_select(label, sound, sounds.iter().cloned(), Clone::clone);
            ui.visuals_mut().widgets.inactive.bg_fill = ui.active_theme().ui.border_control;
            ui.add(egui::Slider::new(volume, 0.0..=1.0).text(l10n::text(ui.ctx(), "Volume")));
        });
        if ui.button(l10n::text(ui.ctx(), "Test sound")).clicked() {
            *preview = Some((sound.clone(), *volume));
        }
        if cfg!(target_arch = "wasm32") {
            ui.label(l10n::text(
                ui.ctx(),
                "Click Test sound to enable browser audio.",
            ));
        }
    });
}

/// A Trading tab row: `label`, then `add_contents` in the column of the tab's controls.
fn trading_row(ui: &mut Ui, label: &str, text_color: Color32, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(42.0);
        ui.label(
            RichText::new(l10n::text(ui.ctx(), label))
                .size(ui.active_theme().text.title)
                .color(text_color),
        );
        ui.add_space((TRADING_LABEL_WIDTH - ui.min_rect().width()).max(0.0));
        add_contents(ui);
    });
}

/// The profit and loss unit dropdown of a Trading tab row, named `name` for screen readers and
/// enabled while `shown`. Pips is listed with `pips`, for an instrument with a pip size, or
/// while it is the chosen unit.
fn pnl_unit_dropdown(
    ui: &mut Ui,
    id: &str,
    name: &str,
    shown: bool,
    pips: bool,
    unit: &mut PnlUnit,
    text_color: Color32,
) {
    let pips = pips || *unit == PnlUnit::Pips;
    ui.add_enabled_ui(shown, |ui| {
        styled_dropdown(ui, id, 140.0, text_color, unit.label(), |ui| {
            for option in PnlUnit::ALL
                .into_iter()
                .filter(|o| pips || *o != PnlUnit::Pips)
            {
                ui.selectable_value(unit, option, l10n::text(ui.ctx(), option.label()));
            }
        })
        .accessible_name(l10n::text(ui.ctx(), name));
    });
}

#[cfg(test)]
mod tests {
    use crate::chart::PnlUnit;
    use crate::model::Instrument;
    use crate::theme::Theme;
    use crate::ui::dialogs::chart_settings::SettingsDialog;
    use crate::ui::top_toolbar::components::settings_menu::{SettingsAction, SettingsTab};
    use crate::widget::settings::ChartSettingsState;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// Pips is a unit choice only for an instrument with a pip size, whether the host previews on
    /// the chart or passes the instrument, and the line width and length rows reach Ok.
    #[test]
    fn pips_follow_the_instrument_and_line_rows_apply() {
        for (preview, pip) in [
            (true, Some(0.0001)),
            (true, None),
            (false, Some(0.0001)),
            (false, None),
        ] {
            let mut instrument = Instrument::new("EURUSD");
            instrument.pip_size = pip;
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            chart.set_instrument(Some(instrument.clone()));
            let mut settings = ChartSettingsState::from_chart(&chart);
            settings.trading.extend_lines = false;
            let mut dialog = SettingsDialog::new();
            if !preview {
                dialog.set_feed_capabilities(None, Some(&instrument));
            }
            dialog.open(settings);
            dialog.active_tab = SettingsTab::Trading;
            let mut harness = Harness::builder()
                .with_size(egui::Vec2::new(1440.0, 900.0))
                .with_context_setup(|ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &Theme::light());
                })
                .build_ui_state(
                    move |ui, (dialog, chart, action): &mut (SettingsDialog, crate::Chart, _)| {
                        let next = if preview {
                            dialog.show_preview_for_chart(ui.ctx(), &Theme::light(), chart)
                        } else {
                            dialog.show(ui.ctx(), &Theme::light())
                        };
                        if !matches!(next, SettingsAction::None) {
                            *action = next;
                        }
                    },
                    (dialog, chart, SettingsAction::None),
                );
            harness.run();
            harness
                .get_by_role_and_label(Role::ComboBox, "Profit & loss unit")
                .click();
            harness.run();
            let case = format!("preview {preview}, pip {pip:?}");
            assert_eq!(
                harness.query_by_label("Pips").is_some(),
                pip.is_some(),
                "{case}"
            );
            if pip.is_none() {
                continue;
            }
            harness.get_by_label("Pips").click();
            harness.run();
            harness
                .get_by_role_and_label(Role::SpinButton, "Line width")
                .set_value_accesskit(2.0);
            harness.run();
            harness
                .get_by_role_and_label(Role::SpinButton, "Line length")
                .set_value_accesskit(50.0);
            harness.run();
            harness.get_by_label("Ok").click();
            harness.run();
            let SettingsAction::Apply(applied) = &harness.state().2 else {
                panic!("{case}: Ok applies the settings");
            };
            let trading = &applied.trading;
            assert_eq!(
                (
                    trading.position_pnl_unit,
                    trading.line_width,
                    trading.line_length
                ),
                (PnlUnit::Pips, 2.0, 0.5),
                "{case}"
            );
        }
    }
}
