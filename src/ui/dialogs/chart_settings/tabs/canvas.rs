//! Canvas tab of the chart settings dialog.

use super::super::SettingsDialog;
use super::{checkbox, pick_color, styled_dropdown, styled_text_input};
use crate::localization as l10n;
use crate::model::LineStyle;
use crate::theme::Theme;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::widget::settings::{
    BackgroundType, ButtonVisibility, Conflation, GridLinesMode, WatermarkMode,
};
use egui::{RichText, Ui};

impl SettingsDialog {
    pub(in super::super) fn draw_canvas_tab(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            ui.add_space(0.0);
            ui.vertical(|ui| {
                // CHART BASIC STYLES
                self.draw_section_header(ui, "CHART BASIC STYLES", theme);

                // Background
                self.draw_setting_row_with_controls(ui, "Background", theme, |ui, dialog| {
                    // Type dropdown
                    styled_dropdown(
                        ui,
                        "bg_type",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        dialog.settings.chart_basic_styles.background_type.name(),
                        |ui| {
                            for bt in BackgroundType::all() {
                                ui.selectable_value(
                                    &mut dialog.settings.chart_basic_styles.background_type,
                                    *bt,
                                    l10n::text(ui.ctx(), bt.name()),
                                );
                            }
                        },
                    );

                    ui.add_space(ui.active_theme().spacing.lg);

                    // Color swatch(es)
                    match dialog.settings.chart_basic_styles.background_type {
                        BackgroundType::Solid => {
                            pick_color(
                                ui,
                                &mut dialog.color_picker_states.background,
                                "bg_color",
                                &mut dialog.settings.chart_basic_styles.background_color,
                            );
                        }
                        _ => {
                            pick_color(
                                ui,
                                &mut dialog.color_picker_states.background_gradient_top,
                                "bg_grad_top",
                                &mut dialog.settings.chart_basic_styles.background_gradient_top,
                            );
                            pick_color(
                                ui,
                                &mut dialog.color_picker_states.background_gradient_bottom,
                                "bg_grad_bot",
                                &mut dialog
                                    .settings
                                    .chart_basic_styles
                                    .background_gradient_bottom,
                            );
                        }
                    }
                });

                // Grid lines
                self.draw_setting_row_with_controls(ui, "Grid lines", theme, |ui, dialog| {
                    styled_dropdown(
                        ui,
                        "grid_mode",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        dialog.settings.grid_lines.mode.name(),
                        |ui| {
                            for mode in GridLinesMode::all() {
                                ui.selectable_value(
                                    &mut dialog.settings.grid_lines.mode,
                                    *mode,
                                    l10n::text(ui.ctx(), mode.name()),
                                );
                            }
                        },
                    );

                    // Color picker(s) based on mode
                    if matches!(
                        dialog.settings.grid_lines.mode,
                        GridLinesMode::Horizontal | GridLinesMode::Both
                    ) {
                        ui.add_space(ui.active_theme().spacing.lg);
                        pick_color(
                            ui,
                            &mut dialog.color_picker_states.grid_h,
                            "grid_h",
                            &mut dialog.settings.grid_lines.horizontal_color,
                        );
                    }
                    if matches!(
                        dialog.settings.grid_lines.mode,
                        GridLinesMode::Vertical | GridLinesMode::Both
                    ) {
                        pick_color(
                            ui,
                            &mut dialog.color_picker_states.grid_v,
                            "grid_v",
                            &mut dialog.settings.grid_lines.vertical_color,
                        );
                    }
                });

                // Pane separators
                self.draw_setting_row_with_controls(ui, "Pane separators", theme, |ui, dialog| {
                    let state = &mut dialog.color_picker_states.pane_separator;
                    let mut color = state.sel_color;
                    if pick_color(ui, state, "pane_separator", &mut color) {
                        dialog.settings.pane_separator_color = Some(color);
                    }
                });

                // Crosshair
                self.draw_setting_row_with_controls(ui, "Crosshair", theme, |ui, dialog| {
                    pick_color(
                        ui,
                        &mut dialog.color_picker_states.crosshair,
                        "crosshair",
                        &mut dialog.settings.crosshair.color,
                    );

                    ui.add_space(ui.active_theme().spacing.lg);

                    // Line style with dashes preview
                    styled_dropdown(
                        ui,
                        "crosshair_style",
                        DESIGN_TOKENS.sizing.settings_dialog.small_dropdown_width,
                        theme.ui.text,
                        line_style_preview(dialog.settings.crosshair.line_style),
                        |ui| {
                            for ls in LineStyle::all() {
                                ui.selectable_value(
                                    &mut dialog.settings.crosshair.line_style,
                                    *ls,
                                    l10n::text(ui.ctx(), line_style_preview(*ls)),
                                );
                            }
                        },
                    );

                    ui.add_space(ui.active_theme().spacing.lg);

                    // Line width slider
                    let mut lw = dialog.settings.crosshair.line_width;
                    ui.add(
                        egui::DragValue::new(&mut lw)
                            .range(1.0..=4.0)
                            .speed(0.5)
                            .suffix(l10n::text(ui.ctx(), " px")),
                    );
                    dialog.settings.crosshair.line_width = lw;
                });

                self.draw_setting_row_with_controls(ui, "Crosshair lines", theme, |ui, dialog| {
                    let mut shown = dialog.settings.crosshair_lines.unwrap_or_default();
                    let text = |label| {
                        RichText::new(l10n::text(ui.ctx(), label))
                            .size(theme.text.title)
                            .color(theme.ui.text)
                    };
                    let vertical = text("Vertical line");
                    let horizontal = text("Horizontal line");
                    let changed = checkbox(ui, &mut shown.vertical_line, vertical).changed()
                        | checkbox(ui, &mut shown.horizontal_line, horizontal).changed();
                    if changed {
                        dialog.settings.crosshair_lines = Some(shown);
                    }
                });
                self.draw_setting_row_with_controls(ui, "Crosshair labels", theme, |ui, dialog| {
                    let mut shown = dialog.settings.crosshair_lines.unwrap_or_default();
                    let text = |label| {
                        RichText::new(l10n::text(ui.ctx(), label))
                            .size(theme.text.title)
                            .color(theme.ui.text)
                    };
                    let time = text("Time label");
                    let price = text("Price label");
                    let changed = checkbox(ui, &mut shown.time_label, time).changed()
                        | checkbox(ui, &mut shown.price_label, price).changed();
                    if changed {
                        dialog.settings.crosshair_lines = Some(shown);
                    }
                });

                self.draw_setting_row_with_controls(ui, "Data conflation", theme, |ui, dialog| {
                    let ctx = ui.ctx().clone();
                    let label = |choice: Conflation| match choice {
                        Conflation::Off => l10n::text(&ctx, "Off"),
                        Conflation::Threshold(pixels) => l10n::format_text(
                            &ctx,
                            "Below {pixels} px",
                            &[("pixels", pixels.to_string())],
                        ),
                    };
                    // What a new chart holds when a host builds settings without the choice.
                    let chosen = dialog
                        .settings
                        .conflation
                        .unwrap_or(Conflation::Threshold(1.0));
                    let mut choices = vec![
                        Conflation::Off,
                        Conflation::Threshold(1.0),
                        Conflation::Threshold(2.0),
                        Conflation::Threshold(4.0),
                    ];
                    // Keep a threshold supplied by the host among the choices.
                    if !choices.contains(&chosen) {
                        choices.push(chosen);
                    }
                    styled_dropdown(
                        ui,
                        "conflation",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        &label(chosen),
                        |ui| {
                            for choice in choices {
                                if ui
                                    .selectable_label(choice == chosen, label(choice))
                                    .clicked()
                                {
                                    dialog.settings.conflation = Some(choice);
                                }
                            }
                        },
                    )
                    .accessible_name(l10n::text(&ctx, "Data conflation"));
                });

                ui.add_space(ui.active_theme().spacing.xxl);

                // WATERMARK
                self.draw_section_header(ui, "WATERMARK", theme);

                self.draw_setting_row_with_controls(ui, "Mode", theme, |ui, dialog| {
                    styled_dropdown(
                        ui,
                        "watermark_mode",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        dialog.settings.watermark.mode.name(),
                        |ui| {
                            for wm in &[
                                WatermarkMode::ReplayMode,
                                WatermarkMode::Symbol,
                                WatermarkMode::SymbolAndDescription,
                            ] {
                                ui.selectable_value(
                                    &mut dialog.settings.watermark.mode,
                                    *wm,
                                    l10n::text(ui.ctx(), wm.name()),
                                );
                            }
                        },
                    );

                    ui.add_space(ui.active_theme().spacing.lg);

                    pick_color(
                        ui,
                        &mut dialog.color_picker_states.watermark,
                        "watermark",
                        &mut dialog.settings.watermark.color,
                    );
                });

                ui.add_space(ui.active_theme().spacing.xxl);

                // SCALES APPEARANCE
                self.draw_section_header(ui, "SCALES APPEARANCE", theme);

                self.draw_setting_row_with_controls(ui, "Text", theme, |ui, dialog| {
                    pick_color(
                        ui,
                        &mut dialog.color_picker_states.scales_text,
                        "scales_text",
                        &mut dialog.settings.scales_appearance.text_color,
                    );
                });

                self.draw_setting_row_with_controls(ui, "Lines", theme, |ui, dialog| {
                    pick_color(
                        ui,
                        &mut dialog.color_picker_states.scales_lines,
                        "scales_lines",
                        &mut dialog.settings.scales_appearance.lines_color,
                    );
                });

                self.draw_setting_row_with_controls(ui, "Font size", theme, |ui, dialog| {
                    styled_dropdown(
                        ui,
                        "scales_font_size",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        &dialog.settings.scales_appearance.font_size.to_string(),
                        |ui| {
                            for size in [10, 11, 12, 14, 16, 20] {
                                ui.selectable_value(
                                    &mut dialog.settings.scales_appearance.font_size,
                                    size,
                                    size.to_string(),
                                );
                            }
                        },
                    );
                    // The families installed in the context, and the chosen one when it is not
                    // among them: the axes draw it proportional until the host installs it.
                    let mut families = ui.ctx().fonts(|fonts| fonts.families());
                    let family = &mut dialog.settings.scales_appearance.font_family;
                    let chosen = family
                        .clone()
                        .or_else(|| dialog.opened_font_family.clone())
                        .unwrap_or_default();
                    if !families.contains(&chosen) {
                        families.push(chosen.clone());
                    }
                    styled_dropdown(
                        ui,
                        "scales_font_family",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        &chosen.to_string(),
                        |ui| {
                            for option in families {
                                let name = l10n::text(ui.ctx(), option.to_string());
                                if ui.selectable_label(option == chosen, name).clicked() {
                                    *family = Some(option);
                                }
                            }
                        },
                    )
                    .accessible_name(l10n::text(ui.ctx(), "Font family"));
                });

                ui.add_space(ui.active_theme().spacing.xxl);

                // MARGINS (Pixel input fields)
                self.draw_section_header(ui, "MARGINS", theme);

                self.draw_setting_row_with_controls(ui, "Top margin (%)", theme, |ui, dialog| {
                    styled_text_input(
                        ui,
                        &mut dialog.margin_top_str,
                        DESIGN_TOKENS.sizing.settings_dialog.input_width_margin,
                    );
                    if let Ok(v) = dialog.margin_top_str.parse::<f32>() {
                        dialog.settings.margins.top_percent = v;
                    }
                });

                self.draw_setting_row_with_controls(
                    ui,
                    "Bottom margin (%)",
                    theme,
                    |ui, dialog| {
                        styled_text_input(
                            ui,
                            &mut dialog.margin_bottom_str,
                            DESIGN_TOKENS.sizing.settings_dialog.input_width_margin,
                        );
                        if let Ok(v) = dialog.margin_bottom_str.parse::<f32>() {
                            dialog.settings.margins.bottom_percent = v;
                        }
                    },
                );

                self.draw_setting_row_with_controls(
                    ui,
                    "Right margin (bars)",
                    theme,
                    |ui, dialog| {
                        styled_text_input(
                            ui,
                            &mut dialog.margin_right_str,
                            DESIGN_TOKENS.sizing.settings_dialog.input_width_margin,
                        );
                        if let Ok(v) = dialog.margin_right_str.parse::<f32>() {
                            // An edited margin is in bars.
                            if v != dialog.settings.margins.right_bars {
                                dialog.settings.margins.right_pixels = None;
                            }
                            dialog.settings.margins.right_bars = v;
                        }
                    },
                );

                ui.add_space(ui.active_theme().spacing.xxl);

                // NAVIGATION BUTTONS
                self.draw_section_header(ui, "NAVIGATION BUTTONS", theme);

                self.draw_setting_row_with_controls(ui, "Visibility", theme, |ui, dialog| {
                    styled_dropdown(
                        ui,
                        "nav_visibility",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        dialog.settings.btns.navigation.name(),
                        |ui| {
                            for vis in ButtonVisibility::all() {
                                ui.selectable_value(
                                    &mut dialog.settings.btns.navigation,
                                    *vis,
                                    l10n::text(ui.ctx(), vis.name()),
                                );
                            }
                        },
                    );
                });

                self.draw_setting_row_with_controls(ui, "Pane buttons", theme, |ui, dialog| {
                    styled_dropdown(
                        ui,
                        "pane_visibility",
                        DESIGN_TOKENS.sizing.settings_dialog.dropdown_width,
                        theme.ui.text,
                        dialog.settings.btns.pane.name(),
                        |ui| {
                            for vis in ButtonVisibility::all() {
                                ui.selectable_value(
                                    &mut dialog.settings.btns.pane,
                                    *vis,
                                    l10n::text(ui.ctx(), vis.name()),
                                );
                            }
                        },
                    );
                });
            });
        });
    }
}

pub(super) fn line_style_preview(ls: LineStyle) -> &'static str {
    match ls {
        LineStyle::Solid => "Solid",
        LineStyle::Dashed => "\u{2013} \u{2013} \u{2013}",
        LineStyle::Dotted => "· · · ·",
        LineStyle::LargeDashed => "\u{2014}  \u{2014}  \u{2014}",
        LineStyle::SparseDotted => "·   ·   ·",
    }
}
