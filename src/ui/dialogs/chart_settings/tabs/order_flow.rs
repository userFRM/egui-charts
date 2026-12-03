//! Independent heatmap, live book and trade bubble controls.

use super::super::SettingsDialog;
use super::{checkbox, styled_checkbox, styled_dropdown};
use crate::chart::overlays::{BookProfile, BubbleColor, BubbleGrouping, BubbleScalingMode};
use crate::localization as l10n;
use crate::theme::Theme;
use chrono::TimeDelta;
use egui::{RichText, Ui};

/// Retentions shorter than the full sampling history, in minutes.
const RETENTIONS: [(i64, &str); 8] = [
    (15, "15 minutes"),
    (30, "30 minutes"),
    (60, "1 hour"),
    (120, "2 hours"),
    (240, "4 hours"),
    (480, "8 hours"),
    (720, "12 hours"),
    (1440, "24 hours"),
];

impl SettingsDialog {
    pub(in super::super) fn draw_order_flow_tab(&mut self, ui: &mut Ui, theme: &Theme) {
        let [heatmap, book, orders, bubbles] = self.order_flow_layers;
        if heatmap {
            styled_checkbox(
                ui,
                &mut self.settings.order_flow.show_heatmap,
                "Market depth heatmap",
                theme.ui.text,
            );
            ui.add_enabled_ui(self.settings.order_flow.show_heatmap, |ui| {
                self.draw_setting_row_with_controls(ui, "Intensity", theme, |ui, dialog| {
                    let duration = &mut dialog.settings.order_flow.heatmap.persistence_seconds;
                    let selected = if duration.is_some() {
                        "Size and age"
                    } else {
                        "Resting size"
                    };
                    styled_dropdown(
                        ui,
                        "heatmap_intensity",
                        180.0,
                        theme.ui.text,
                        selected,
                        |ui| {
                            if ui
                                .selectable_label(
                                    duration.is_none(),
                                    l10n::text(ui.ctx(), "Resting size"),
                                )
                                .clicked()
                            {
                                *duration = None;
                            }
                            if ui
                                .selectable_label(
                                    duration.is_some(),
                                    l10n::text(ui.ctx(), "Size and age"),
                                )
                                .clicked()
                            {
                                duration.get_or_insert(21_600.0);
                            }
                        },
                    );
                });
                if self
                    .settings
                    .order_flow
                    .heatmap
                    .persistence_seconds
                    .is_some()
                {
                    self.draw_setting_row_with_controls(
                        ui,
                        "Age weight (hours)",
                        theme,
                        |ui, dialog| {
                            if let Some(seconds) =
                                &mut dialog.settings.order_flow.heatmap.persistence_seconds
                            {
                                let mut hours = *seconds / 3600.0;
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut hours)
                                            .speed(0.1)
                                            .range(0.01..=8760.0),
                                    )
                                    .changed()
                                {
                                    *seconds = hours * 3600.0;
                                }
                            }
                        },
                    );
                }
                self.draw_setting_row_with_controls(ui, "Brightness", theme, |ui, dialog| {
                    ui.add(
                        egui::DragValue::new(&mut dialog.settings.order_flow.heatmap.brightness)
                            .speed(0.01)
                            .custom_formatter(|value, _| (value as f32).to_string())
                            .clamp_existing_to_range(false)
                            .range(0.0..=f32::MAX),
                    );
                });
                self.draw_setting_row_with_controls(ui, "Lower cutoff", theme, |ui, dialog| {
                    ui.add(
                        egui::DragValue::new(&mut dialog.settings.order_flow.heatmap.lower_cutoff)
                            .speed(0.1)
                            .custom_formatter(|value, _| value.to_string())
                            .clamp_existing_to_range(false)
                            .range(0.0..=f64::MAX),
                    );
                });
                self.draw_setting_row_with_controls(
                    ui,
                    "Full-intensity size",
                    theme,
                    |ui, dialog| {
                        let size = &mut dialog.settings.order_flow.heatmap.full_intensity_size;
                        let mut automatic = size.is_none();
                        if checkbox(
                            ui,
                            &mut automatic,
                            RichText::new(l10n::text(ui.ctx(), "Automatic"))
                                .size(theme.text.title)
                                .color(theme.ui.text),
                        )
                        .changed()
                        {
                            *size = if automatic { None } else { Some(1.0) };
                        }
                        if let Some(size) = size {
                            ui.add(
                                egui::DragValue::new(size)
                                    .speed(0.1)
                                    .custom_formatter(|value, _| value.to_string())
                                    .clamp_existing_to_range(false)
                                    .range(f64::MIN_POSITIVE..=f64::MAX),
                            );
                        }
                    },
                );
            });
            self.draw_setting_row_with_controls(ui, "History retention", theme, |ui, dialog| {
                let full = dialog.depth_config.clone().with_retention(None).span();
                let retention = &mut dialog.settings.order_flow.heatmap_retention;
                let name = match *retention {
                    None => "Full history".to_owned(),
                    Some(chosen) => RETENTIONS
                        .iter()
                        .find(|(minutes, _)| TimeDelta::minutes(*minutes) == chosen)
                        .map_or_else(
                            || {
                                l10n::format_text(
                                    ui.ctx(),
                                    "{0} min",
                                    &[("0", ((chosen.num_seconds() + 59) / 60).max(1).to_string())],
                                )
                            },
                            |(_, label)| (*label).to_owned(),
                        ),
                };
                styled_dropdown(ui, "heatmap_retention", 180.0, theme.ui.text, &name, |ui| {
                    for (minutes, label) in RETENTIONS {
                        let choice = TimeDelta::minutes(minutes);
                        if choice < full {
                            ui.selectable_value(
                                retention,
                                Some(choice),
                                l10n::text(ui.ctx(), label),
                            );
                        }
                    }
                    ui.selectable_value(retention, None, l10n::text(ui.ctx(), "Full history"));
                });
            });
            self.draw_setting_row_with_controls(ui, "Memory", theme, |ui, dialog| {
                let retention = dialog.settings.order_flow.heatmap_retention;
                let mut config = dialog.depth_config.clone();
                if config.retention != retention {
                    config = config.with_retention(retention);
                }
                let bytes = config.max_memory();
                ui.label(
                    RichText::new(l10n::format_text(
                        ui.ctx(),
                        "Up to {0} MB",
                        &[("0", format!("{:.1}", bytes as f64 / 1e6))],
                    ))
                    .size(theme.text.title)
                    .color(theme.ui.text),
                );
                if ui.button(l10n::text(ui.ctx(), "Release memory")).clicked() {
                    dialog.release_depth_history = true;
                }
            });
        }
        if book {
            styled_checkbox(
                ui,
                &mut self.settings.order_flow.show_order_book,
                "Order book",
                theme.ui.text,
            );
            ui.add_enabled_ui(self.settings.order_flow.show_order_book, |ui| {
                self.draw_setting_row_with_controls(ui, "Size measure", theme, |ui, dialog| {
                    let profile = &mut dialog.settings.order_flow.order_book.profile;
                    let name = match profile {
                        BookProfile::Total => "Total size",
                        BookProfile::LargestOrder => "Largest order",
                    };
                    styled_dropdown(ui, "book_measure", 180.0, theme.ui.text, name, |ui| {
                        ui.selectable_value(
                            profile,
                            BookProfile::Total,
                            l10n::text(ui.ctx(), "Total size"),
                        );
                        if orders {
                            ui.selectable_value(
                                profile,
                                BookProfile::LargestOrder,
                                l10n::text(ui.ctx(), "Largest order"),
                            );
                        }
                    });
                    if !orders && *profile == BookProfile::LargestOrder {
                        ui.label(l10n::text(ui.ctx(), "Order-level depth unavailable"));
                    }
                });
            });
        }
        if bubbles {
            styled_checkbox(
                ui,
                &mut self.settings.order_flow.show_volume_bubbles,
                "Volume bubbles",
                theme.ui.text,
            );
            ui.add_enabled_ui(self.settings.order_flow.show_volume_bubbles, |ui| {
                if ui.button(l10n::text(ui.ctx(), "Outlined bursts")).clicked() {
                    let filter = self.settings.order_flow.volume_bubbles.min_size_filter;
                    self.settings.order_flow.volume_bubbles =
                        crate::chart::overlays::VolumeBubblesConfig::outlined();
                    self.settings.order_flow.volume_bubbles.min_size_filter = filter;
                }
                styled_checkbox(
                    ui,
                    &mut self.settings.order_flow.volume_bubbles.shaded,
                    "Sphere shading",
                    theme.ui.text,
                );
                styled_checkbox(
                    ui,
                    &mut self.settings.order_flow.volume_bubbles.show_border,
                    "Outlines",
                    theme.ui.text,
                );
                styled_checkbox(
                    ui,
                    &mut self.settings.order_flow.volume_bubbles.border_by_side,
                    "Side-coloured outlines",
                    theme.ui.text,
                );
                self.draw_setting_row_with_controls(ui, "Volume labels", theme, |ui, dialog| {
                    let minimum = &mut dialog.settings.order_flow.volume_bubbles.label_min_diameter;
                    let mut enabled = minimum.is_some();
                    if checkbox(
                        ui,
                        &mut enabled,
                        RichText::new(l10n::text(ui.ctx(), "Show")).color(theme.ui.text),
                    )
                    .changed()
                    {
                        *minimum = enabled.then_some(24.0);
                    }
                    if let Some(minimum) = minimum {
                        ui.add(
                            egui::DragValue::new(minimum)
                                .range(12.0..=200.0)
                                .suffix(" pt"),
                        );
                    }
                });
                self.draw_setting_row_with_controls(ui, "Colour mode", theme, |ui, dialog| {
                    let mode = &mut dialog.settings.order_flow.volume_bubbles.color_by;
                    let choices = [
                        (BubbleColor::Side, "Aggressor side"),
                        (BubbleColor::Delta, "Delta"),
                        (BubbleColor::Split, "Split bid/ask"),
                        (BubbleColor::AbsoluteDelta, "Absolute delta"),
                        (BubbleColor::DeltaPercent, "Delta percent"),
                        (BubbleColor::Volume, "Volume"),
                    ];
                    let selected = choices.iter().find(|(value, _)| value == mode).unwrap().1;
                    styled_dropdown(ui, "bubble_colour", 180.0, theme.ui.text, selected, |ui| {
                        for (value, label) in choices {
                            ui.selectable_value(mode, value, l10n::text(ui.ctx(), label));
                        }
                    });
                });
                self.draw_setting_row_with_controls(ui, "Grouping", theme, |ui, dialog| {
                    let grouping = &mut dialog.settings.order_flow.volume_bubbles.grouping;
                    let index = match grouping {
                        BubbleGrouping::Automatic => 0,
                        BubbleGrouping::Ungrouped => 1,
                        BubbleGrouping::TimeWindow(_) => 2,
                        BubbleGrouping::PriceStep(_) => 3,
                        BubbleGrouping::Executions(_) => 4,
                        BubbleGrouping::AggressiveOrder => 5,
                        BubbleGrouping::Burst(_) => 6,
                    };
                    let choices = [
                        (BubbleGrouping::Automatic, "Automatic"),
                        (BubbleGrouping::Ungrouped, "Ungrouped"),
                        (
                            BubbleGrouping::TimeWindow(chrono::TimeDelta::seconds(1)),
                            "Time window",
                        ),
                        (BubbleGrouping::PriceStep(1.0), "Price step"),
                        (BubbleGrouping::Executions(10), "Executions"),
                        (BubbleGrouping::AggressiveOrder, "Aggressive order"),
                        (BubbleGrouping::Burst(TimeDelta::milliseconds(150)), "Burst"),
                    ];
                    styled_dropdown(
                        ui,
                        "bubble_grouping",
                        180.0,
                        theme.ui.text,
                        choices[index].1,
                        |ui| {
                            for (i, (value, label)) in choices.iter().enumerate() {
                                if ui
                                    .selectable_label(i == index, l10n::text(ui.ctx(), *label))
                                    .clicked()
                                    && i != index
                                {
                                    *grouping = *value;
                                }
                            }
                        },
                    );
                });
                match self.settings.order_flow.volume_bubbles.grouping {
                    BubbleGrouping::TimeWindow(_) | BubbleGrouping::Burst(_) => {
                        self.draw_setting_row_with_controls(
                            ui,
                            "Window (ms)",
                            theme,
                            |ui, dialog| {
                                let grouping =
                                    &mut dialog.settings.order_flow.volume_bubbles.grouping;
                                if let BubbleGrouping::TimeWindow(window)
                                | BubbleGrouping::Burst(window) = grouping
                                {
                                    let mut millis = window.num_milliseconds();
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut millis)
                                                .clamp_existing_to_range(false)
                                                .range(1..=i64::MAX),
                                        )
                                        .changed()
                                    {
                                        *window = chrono::TimeDelta::milliseconds(millis);
                                    }
                                }
                            },
                        );
                    }
                    BubbleGrouping::PriceStep(_) => {
                        self.draw_setting_row_with_controls(
                            ui,
                            "Price step",
                            theme,
                            |ui, dialog| {
                                if let BubbleGrouping::PriceStep(step) =
                                    &mut dialog.settings.order_flow.volume_bubbles.grouping
                                {
                                    ui.add(
                                        egui::DragValue::new(step)
                                            .speed(0.01)
                                            .custom_formatter(|value, _| value.to_string())
                                            .clamp_existing_to_range(false)
                                            .range(f64::MIN_POSITIVE..=f64::MAX),
                                    );
                                }
                            },
                        );
                    }
                    BubbleGrouping::Executions(_) => {
                        self.draw_setting_row_with_controls(
                            ui,
                            "Execution count",
                            theme,
                            |ui, dialog| {
                                if let BubbleGrouping::Executions(count) =
                                    &mut dialog.settings.order_flow.volume_bubbles.grouping
                                {
                                    ui.add(
                                        egui::DragValue::new(count)
                                            .clamp_existing_to_range(false)
                                            .range(1..=usize::MAX),
                                    );
                                }
                            },
                        );
                    }
                    _ => {}
                }
                self.draw_setting_row_with_controls(ui, "Size scaling", theme, |ui, dialog| {
                    let mode = &mut dialog.settings.order_flow.volume_bubbles.scaling_mode;
                    let choices = [
                        (BubbleScalingMode::Linear, "Linear"),
                        (BubbleScalingMode::SquareRoot, "Square root"),
                        (BubbleScalingMode::Logarithmic, "Logarithmic"),
                        (BubbleScalingMode::Area, "Area"),
                    ];
                    let selected = choices.iter().find(|(value, _)| value == mode).unwrap().1;
                    styled_dropdown(ui, "bubble_scaling", 180.0, theme.ui.text, selected, |ui| {
                        for (value, label) in choices {
                            ui.selectable_value(mode, value, l10n::text(ui.ctx(), label));
                        }
                    });
                });
                self.draw_setting_row_with_controls(ui, "Minimum size", theme, |ui, dialog| {
                    let filter = &mut dialog.settings.order_flow.volume_bubbles.min_size_filter;
                    let mut automatic = filter.is_none();
                    if checkbox(
                        ui,
                        &mut automatic,
                        RichText::new(l10n::text(ui.ctx(), "Automatic minimum"))
                            .color(theme.ui.text),
                    )
                    .changed()
                    {
                        *filter = if automatic { None } else { Some(0.0) };
                    }
                    if let Some(size) = filter {
                        ui.add(
                            egui::DragValue::new(size)
                                .speed(0.1)
                                .custom_formatter(|value, _| value.to_string())
                                .clamp_existing_to_range(false)
                                .range(0.0..=f64::MAX),
                        );
                    }
                });
            });
        }
    }
}
