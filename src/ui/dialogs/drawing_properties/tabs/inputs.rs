//! Inputs that correspond to the selected tool's saved drawing configuration.

use crate::drawings::domain::{GANN_MAX_ARC, GANN_SQUARE_UNITS};
use crate::drawings::{
    BarsPatternMode, Drawing, DrawingToolType as Tool, ElliottDegree, FibonacciLevel,
    GannFanDirection, GannLevel, PitchforkConfig, PitchforkLevel, PositionSize, ProjectionLevel,
    VwapBand, VwapBandLine, VwapBandMode, VwapFill, VwapPlotType,
};

use crate::data::{ProfileDisplay, ProfilePlacement, VolumeProfileConfig};
use crate::localization as l10n;
use crate::model::{LineStyle, PriceSource};
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui_kit::color_picker::keep_opacity;
use crate::ui_kit::ext::UiExt;
use crate::ui_kit::{ColorPicker, ColorPickerState, FormGrid, buttons::Button};
use egui::Ui;

use super::{CoordinatePoint, CoordinatesState};

pub(crate) struct InputsTab;

impl InputsTab {
    pub(crate) fn available(tool: Tool) -> bool {
        matches!(
            tool,
            Tool::FibonacciRetracement
                | Tool::FibonacciChannel
                | Tool::FibonacciExtension
                | Tool::FibonacciWedge
                | Tool::FibonacciTimeZones
                | Tool::FibonacciSpeedFan
                | Tool::TrendBasedFibTime
                | Tool::FibonacciCircles
                | Tool::FibonacciSpeedResistanceArcs
                | Tool::Pitchfork
                | Tool::SchiffPitchfork
                | Tool::ModifiedSchiffPitchfork
                | Tool::InsidePitchfork
                | Tool::Pitchfan
                | Tool::ProjectionTool
                | Tool::GannBox
                | Tool::GannSquare
                | Tool::GannFixed
                | Tool::GannFan
                | Tool::BarsPattern
                | Tool::Image
                | Tool::GhostFeed
                | Tool::LongPos
                | Tool::ShortPos
                | Tool::FixedRangeVolumeProfile
                | Tool::AnchoredVolumeProfile
                | Tool::AnchoredVWAP
                | Tool::RegressionTrend
                | Tool::ElliottImpulse
                | Tool::ElliottCorrection
                | Tool::ElliottTriangle
                | Tool::ElliottDoubleCombo
                | Tool::ElliottTripleCombo
                | Tool::Table
                | Tool::Brush
        )
    }

    /// The image's name, Change picture, opacity and angle. Returns whether Change picture was
    /// clicked.
    pub(crate) fn image(ui: &mut Ui, drawing: &mut Drawing, name: &mut String) -> bool {
        ui.space_md();
        let mut config = drawing.image.unwrap_or_default();
        let before = config;
        let mut percent = f32::from(config.opacity) * 100.0 / 255.0;
        let mut change_picture = false;
        FormGrid::new("image_inputs").show(ui, |ui| {
            let label = ui.label(l10n::text(ui.ctx(), "Name"));
            ui.add(
                egui::TextEdit::singleline(name)
                    .desired_width(DESIGN_TOKENS.sizing.dialog.input_width),
            )
            .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(l10n::text(ui.ctx(), "Picture"));
            ui.label_inputs_by(label.id, |ui| {
                change_picture = Button::new("Change picture…")
                    .secondary()
                    .show(ui)
                    .clicked();
            });
            ui.end_row();

            let label = ui.label(l10n::text(ui.ctx(), "Opacity"));
            ui.add(
                egui::DragValue::new(&mut percent)
                    .range(0.0..=100.0)
                    .max_decimals(1)
                    .suffix("%"),
            )
            .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(l10n::text(ui.ctx(), "Angle"));
            let mut degrees = config.angle.rem_euclid(360.0);
            if ui
                .add(
                    egui::DragValue::new(&mut degrees)
                        .range(0.0..=360.0)
                        .speed(1.0)
                        .max_decimals(1)
                        .suffix("°"),
                )
                .labelled_by(label.id)
                .changed()
            {
                config.set_angle(degrees);
            }
            ui.end_row();
        });
        config.opacity = (percent * 255.0 / 100.0).round() as u8;
        if config != before {
            drawing.image = Some(config);
        }
        change_picture
    }

    pub(crate) fn show(
        ui: &mut Ui,
        drawing: &mut Drawing,
        pickers: &mut Vec<Vec<ColorPickerState>>,
        coordinates: &mut CoordinatesState,
        tick_size: Option<f64>,
        vwap_estimated: Option<(usize, usize)>,
        fork_color_pick: &mut Option<([u8; 3], Option<u8>)>,
    ) {
        ui.space_md();
        match drawing.tool_type {
            Tool::FibonacciRetracement
            | Tool::FibonacciExtension
            | Tool::FibonacciChannel
            | Tool::FibonacciWedge
            | Tool::FibonacciTimeZones
            | Tool::FibonacciSpeedFan
            | Tool::TrendBasedFibTime
            | Tool::FibonacciCircles
            | Tool::FibonacciSpeedResistanceArcs => fibonacci(ui, drawing, pickers),
            Tool::Pitchfork
            | Tool::SchiffPitchfork
            | Tool::ModifiedSchiffPitchfork
            | Tool::InsidePitchfork
            | Tool::Pitchfan => pitchfork(ui, drawing, pickers, fork_color_pick),
            Tool::ProjectionTool => projection(ui, drawing, grid_pickers(pickers, 0)),
            Tool::GannBox | Tool::GannSquare | Tool::GannFixed | Tool::GannFan => {
                gann(ui, drawing, pickers, coordinates)
            }
            Tool::BarsPattern => {
                let mut config = drawing.bars_pattern.unwrap_or_default();
                let original = config;
                FormGrid::new("bars_pattern_inputs").show(ui, |ui| {
                    let label = ui.label(l10n::text(ui.ctx(), "Draw as"));
                    ui.label_inputs_by(label.id, |ui| {
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "bars_pattern_mode",
                            &mut config.mode,
                            [
                                BarsPatternMode::HighLowBars,
                                BarsPatternMode::OpenCloseBars,
                                BarsPatternMode::Bars,
                                BarsPatternMode::Line,
                                BarsPatternMode::OpenLine,
                                BarsPatternMode::HighLine,
                                BarsPatternMode::LowLine,
                                BarsPatternMode::MidpointLine,
                            ],
                            |mode| {
                                l10n::text(
                                    &ctx,
                                    match mode {
                                        BarsPatternMode::Bars => "OHLC bars",
                                        BarsPatternMode::HighLowBars => "High-low bars",
                                        BarsPatternMode::OpenCloseBars => "Open-close bars",
                                        BarsPatternMode::Line => "Close line",
                                        BarsPatternMode::OpenLine => "Open line",
                                        BarsPatternMode::HighLine => "High line",
                                        BarsPatternMode::LowLine => "Low line",
                                        BarsPatternMode::MidpointLine => "High-low midpoint line",
                                    },
                                )
                            },
                        );
                    });
                    ui.end_row();
                });
                ui.checkbox(&mut config.mirrored, l10n::text(ui.ctx(), "Mirrored"));
                ui.checkbox(&mut config.flipped, l10n::text(ui.ctx(), "Flipped"));
                if config != original {
                    drawing.bars_pattern = Some(config);
                }
            }
            Tool::GhostFeed => {
                let mut config = drawing.ghost_feed.unwrap_or_default();
                let original = config;
                FormGrid::new("ghost_feed_inputs").show(ui, |ui| {
                    number(
                        ui,
                        "Average range (ticks)",
                        &mut config.average_range_ticks,
                        f64::MIN_POSITIVE..=f64::MAX,
                    );
                    number(ui, "Noise (ticks)", &mut config.noise_ticks, 0.0..=f64::MAX);
                });
                if config != original {
                    drawing.ghost_feed = Some(config);
                }
            }
            Tool::LongPos | Tool::ShortPos => {
                position_levels(ui, coordinates, drawing.tool_type, tick_size);
                let colors = drawing.position_colors();
                let pickers = grid_pickers(pickers, 0);
                pickers.resize_with(2, ColorPickerState::default);
                FormGrid::new("position_colors").show(ui, |ui| {
                    let (target_picker, stop_picker) = pickers.split_at_mut(1);
                    for (label, saved, color, picker) in [
                        (
                            "Target colour",
                            &mut drawing.position_target_color,
                            colors[0],
                            &mut target_picker[0],
                        ),
                        (
                            "Stop colour",
                            &mut drawing.position_stop_color,
                            colors[1],
                            &mut stop_picker[0],
                        ),
                    ] {
                        let label = ui.label(l10n::text(ui.ctx(), label));
                        let mut picked = color;
                        if ui
                            .push_id(label.id, |ui| {
                                ui.label_inputs_by(label.id, |ui| {
                                    level_color(ui, &mut picked, picker)
                                })
                            })
                            .inner
                        {
                            // The alpha is the zone's opacity: an opaque palette swatch keeps it.
                            let rgba = |[r, g, b, a]: [u8; 4]| {
                                egui::Color32::from_rgba_unmultiplied(r, g, b, a)
                            };
                            *saved = Some(
                                keep_opacity(rgba(picked), rgba(color), picker.custom_mode)
                                    .to_srgba_unmultiplied(),
                            );
                        }
                        ui.end_row();
                    }
                });
                let mut size = drawing.position_size.unwrap_or_default();
                let original = size;
                let mut mode = match size {
                    PositionSize::Quantity(_) => 0,
                    PositionSize::RiskAmount(_) => 1,
                    PositionSize::RiskPercent { .. } => 2,
                };
                FormGrid::new("position_inputs").show(ui, |ui| {
                    let label = ui.label(l10n::text(ui.ctx(), "Size by"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select("position_size_mode", &mut mode, [0, 1, 2], |v| {
                            ["Quantity", "Risk amount", "Risk percent"][*v].into()
                        });
                    });
                    ui.end_row();
                    if mode
                        != match size {
                            PositionSize::Quantity(_) => 0,
                            PositionSize::RiskAmount(_) => 1,
                            PositionSize::RiskPercent { .. } => 2,
                        }
                    {
                        size = match mode {
                            0 => PositionSize::Quantity(1.0),
                            1 => PositionSize::RiskAmount(100.0),
                            _ => PositionSize::RiskPercent {
                                account_size: 1_000.0,
                                percent: 25.0,
                            },
                        };
                    }
                    match &mut size {
                        PositionSize::Quantity(value) => {
                            number(ui, "Quantity", value, f64::MIN_POSITIVE..=f64::MAX)
                        }
                        PositionSize::RiskAmount(value) => {
                            number(ui, "Risk amount", value, f64::MIN_POSITIVE..=f64::MAX)
                        }
                        PositionSize::RiskPercent {
                            account_size,
                            percent,
                        } => {
                            number(
                                ui,
                                "Account size",
                                account_size,
                                f64::MIN_POSITIVE..=f64::MAX,
                            );
                            number(ui, "Risk (%)", percent, f64::MIN_POSITIVE..=100.0);
                        }
                    }
                    let readout = &mut drawing.position_readout;
                    let label = ui.label(l10n::text(ui.ctx(), "Account currency"));
                    ui.label_inputs_by(label.id, |ui| {
                        let mut choices = vec![None];
                        choices.extend(
                            [
                                "USD", "EUR", "GBP", "JPY", "CHF", "AUD", "CAD", "NZD", "CNY",
                                "HKD", "SGD", "INR", "KRW", "BRL", "MXN", "ZAR", "SEK", "NOK",
                                "DKK", "PLN", "CZK", "HUF", "TRY", "ILS", "AED", "BTC", "ETH",
                                "USDT", "USDC",
                            ]
                            .map(|code| Some(code.to_owned())),
                        );
                        if !choices.contains(&readout.account_currency) {
                            choices.push(readout.account_currency.clone());
                        }
                        let before = readout.account_currency.clone();
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "position_currency",
                            &mut readout.account_currency,
                            choices,
                            |currency| {
                                currency
                                    .clone()
                                    .unwrap_or_else(|| l10n::text(&ctx, "Instrument currency"))
                            },
                        );
                        if before != readout.account_currency {
                            readout.conversion_rate = None;
                        }
                    });
                    ui.end_row();
                    if let Some(currency) = &mut readout.account_currency {
                        let label = ui.label(l10n::text(ui.ctx(), "Currency code"));
                        if ui
                            .add(
                                egui::TextEdit::singleline(currency)
                                    .char_limit(16)
                                    .desired_width(80.0),
                            )
                            .labelled_by(label.id)
                            .changed()
                        {
                            currency.make_ascii_uppercase();
                            readout.conversion_rate = None;
                        }
                        ui.end_row();
                    }
                    if readout.account_currency.is_some() {
                        let label = ui.label(l10n::text(ui.ctx(), "Conversion rate"));
                        let mut rate = readout.conversion_rate.unwrap_or(0.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut rate)
                                    .range(0.0..=f64::MAX)
                                    .speed(0.001)
                                    .custom_formatter(|value, _| value.to_string()),
                            )
                            .labelled_by(label.id)
                            .changed()
                        {
                            readout.conversion_rate = (rate > 0.0).then_some(rate);
                        }
                        ui.end_row();
                    }
                    let label = ui.label(l10n::text(ui.ctx(), "Quantity decimals"));
                    ui.label_inputs_by(label.id, |ui| {
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "position_quantity_decimals",
                            &mut readout.quantity_decimals,
                            std::iter::once(None).chain((0..=8).map(Some)),
                            |places| {
                                places.map_or_else(
                                    || l10n::text(&ctx, "Automatic"),
                                    |p| p.to_string(),
                                )
                            },
                        );
                    });
                    ui.end_row();
                    let sizing = &mut drawing.position_sizing;
                    number(
                        ui,
                        "Point value",
                        &mut sizing.point_value,
                        f64::MIN_POSITIVE..=f64::MAX,
                    );
                    number(
                        ui,
                        "Lot size",
                        &mut sizing.lot_size,
                        f64::MIN_POSITIVE..=f64::MAX,
                    );
                    let label = ui.label(l10n::text(ui.ctx(), "Quantity step"));
                    ui.add(
                        egui::DragValue::new(&mut sizing.quantity_step)
                            .range(0.0..=f64::MAX)
                            .speed(0.001)
                            .custom_formatter(|value, _| value.to_string()),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                    number(
                        ui,
                        "Leverage",
                        &mut sizing.leverage,
                        f64::MIN_POSITIVE..=f64::MAX,
                    );
                });
                if size != original {
                    drawing.position_size = Some(size);
                }
            }
            Tool::FixedRangeVolumeProfile | Tool::AnchoredVolumeProfile => {
                let original = drawing.volume_profile.unwrap_or_default();
                let mut config = original;
                let mut rows = config.rows();
                let mut layout = match (config.row_ticks(), config.row_size()) {
                    (Some(_), _) => RowLayout::Ticks,
                    (None, Some(_)) => RowLayout::Height,
                    (None, None) => RowLayout::Count,
                };
                let mut height = config.row_size().unwrap_or(1.0);
                let mut ticks = config.row_ticks().unwrap_or(rows);
                let mut percent = config.value_area() * 100.0;
                let theme_text = ui.ctx().active_theme().ui.text.to_srgba_unmultiplied();
                // The colour the box and lines take: placeholder bytes follow the theme.
                let [r, g, b, _] =
                    if drawing.color == egui::Color32::PLACEHOLDER.to_srgba_unmultiplied() {
                        theme_text
                    } else {
                        drawing.color
                    };
                FormGrid::new("profile_inputs").show(ui, |ui| {
                    // The up and down colours, the developing POC's and VA's high and low, the VA's
                    // up and down, then the POC's, the VA lines', the values', the box's and the
                    // VA values'.
                    let pickers = grid_pickers(pickers, 0);
                    pickers.resize_with(13, ColorPickerState::default);
                    let label = ui.label(l10n::text(ui.ctx(), "Row layout"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "profile_layout",
                            &mut layout,
                            [RowLayout::Count, RowLayout::Height, RowLayout::Ticks],
                            |layout| match layout {
                                RowLayout::Count => "Number of rows".into(),
                                RowLayout::Height => "Price height".into(),
                                RowLayout::Ticks => "Ticks per row".into(),
                            },
                        );
                    });
                    ui.end_row();
                    let row_count = |ui: &mut Ui, rows: &mut usize| {
                        let label = ui.label(l10n::text(ui.ctx(), "Rows"));
                        ui.add(egui::DragValue::new(rows).range(VolumeProfileConfig::ROWS))
                            .labelled_by(label.id);
                        ui.end_row();
                    };
                    match layout {
                        RowLayout::Count => row_count(ui, &mut rows),
                        RowLayout::Height => number(
                            ui,
                            "Price height",
                            &mut height,
                            f64::MIN_POSITIVE..=f64::MAX,
                        ),
                        RowLayout::Ticks => {
                            let label = ui.label(l10n::text(ui.ctx(), "Ticks per row"));
                            ui.add(
                                egui::DragValue::new(&mut ticks)
                                    .range(VolumeProfileConfig::ROW_TICKS),
                            )
                            .labelled_by(label.id);
                            ui.end_row();
                            // The rule the drawing applies, so the note shows exactly when it
                            // draws the row count.
                            if VolumeProfileConfig::default()
                                .with_row_ticks(Some(ticks))
                                .and_then(|c| c.tick_height(tick_size))
                                .is_none()
                            {
                                ui.label("");
                                ui.label(l10n::text(
                                    ui.ctx(),
                                    "No tick size for this symbol: rows follow the row count",
                                ));
                                ui.end_row();
                                row_count(ui, &mut rows);
                            }
                        }
                    }
                    number(
                        ui,
                        "Value area (%)",
                        &mut percent,
                        f64::MIN_POSITIVE..=100.0,
                    );
                    let label = ui.label(l10n::text(ui.ctx(), "Volume"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "profile_display",
                            &mut config.display,
                            [
                                ProfileDisplay::Total,
                                ProfileDisplay::UpDown,
                                ProfileDisplay::Delta,
                            ],
                            |mode| match mode {
                                ProfileDisplay::Total => "Total".into(),
                                ProfileDisplay::UpDown => "Up / down".into(),
                                ProfileDisplay::Delta => "Delta".into(),
                            },
                        );
                    });
                    ui.end_row();
                    if config.display != ProfileDisplay::Total {
                        ui.label("");
                        // Wrap in narrow dialogs so the checkbox label stays within the dialog width.
                        ui.vertical(|ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                            ui.checkbox(
                                &mut config.candle_sides,
                                l10n::text(ui.ctx(), "Executions by candle direction"),
                            );
                        });
                        ui.end_row();
                    }
                    if drawing.tool_type == Tool::FixedRangeVolumeProfile {
                        ui.label("");
                        ui.checkbox(
                            &mut config.extend_right,
                            l10n::text(ui.ctx(), "Extend right"),
                        );
                        ui.end_row();
                    }
                    ui.label("");
                    ui.checkbox(&mut config.show_rows, l10n::text(ui.ctx(), "Histogram"));
                    ui.end_row();
                    if drawing.tool_type == Tool::FixedRangeVolumeProfile {
                        let label = ui.label(l10n::text(ui.ctx(), "Placement"));
                        ui.label_inputs_by(label.id, |ui| {
                            ui.combo_select(
                                "profile_placement",
                                &mut config.placement,
                                [ProfilePlacement::Left, ProfilePlacement::Right],
                                |placement| match placement {
                                    ProfilePlacement::Left => "Left".into(),
                                    ProfilePlacement::Right => "Right".into(),
                                },
                            );
                        });
                        ui.end_row();
                    }
                    let label = ui.label(l10n::text(ui.ctx(), "Width (%)"));
                    ui.add(egui::DragValue::new(&mut config.histogram_width).range(1..=100))
                        .labelled_by(label.id);
                    ui.end_row();
                    let [
                        up_picker,
                        down_picker,
                        poc_picker,
                        high_picker,
                        low_picker,
                        va_up_picker,
                        va_down_picker,
                        level_picker,
                        vah_picker,
                        val_picker,
                        values_picker,
                        box_picker,
                        va_values_picker,
                    ] = &mut pickers[..]
                    else {
                        unreachable!("resized above")
                    };
                    let mut poc = config.poc_color.unwrap_or(theme_text);
                    if switch_color(ui, "POC", &mut config.show_poc, &mut poc, level_picker) {
                        config.poc_color = Some(poc);
                    }
                    // The drawing shows an edge for either switch; a toggle sets the edges apart.
                    let edges = [
                        config.show_value_area_lines || config.show_value_area_high,
                        config.show_value_area_lines || config.show_value_area_low,
                    ];
                    let mut shown = edges;
                    let line_color = |rgba: [u8; 4]| {
                        if rgba == egui::Color32::PLACEHOLDER.to_srgba_unmultiplied() {
                            [r, g, b, 200]
                        } else {
                            rgba
                        }
                    };
                    let [vah, val] = &mut config.value_area_line_colors;
                    let mut high = line_color(*vah);
                    if switch_color(ui, "VAH", &mut shown[0], &mut high, vah_picker) {
                        *vah = high;
                    }
                    let mut low = line_color(*val);
                    if switch_color(ui, "VAL", &mut shown[1], &mut low, val_picker) {
                        *val = low;
                    }
                    if shown != edges {
                        config.show_value_area_lines = false;
                        [config.show_value_area_high, config.show_value_area_low] = shown;
                    }
                    let mut values = config.values_color.unwrap_or(theme_text);
                    if switch_color(
                        ui,
                        "Values",
                        &mut config.show_values,
                        &mut values,
                        values_picker,
                    ) {
                        config.values_color = Some(values);
                    }
                    // Until one is picked, values inside the value area keep the values colour.
                    let mut va_values = config
                        .value_area_values_color
                        .or(config.values_color)
                        .unwrap_or(theme_text);
                    let label = ui.label(l10n::text(ui.ctx(), "VA values colour"));
                    let picked = ui.label_inputs_by(label.id, |ui| {
                        ui.push_id("va_values", |ui| {
                            level_color(ui, &mut va_values, va_values_picker)
                        })
                        .inner
                    });
                    ui.end_row();
                    if picked {
                        config.value_area_values_color = Some(va_values);
                    }
                    let current = config.box_color.unwrap_or([r, g, b, 15]);
                    let mut picked = current;
                    if switch_color(ui, "Box", &mut config.show_box, &mut picked, box_picker) {
                        // The alpha is the box's opacity: an opaque palette swatch keeps it.
                        let rgba = |[r, g, b, a]: [u8; 4]| {
                            egui::Color32::from_rgba_unmultiplied(r, g, b, a)
                        };
                        config.box_color = Some(
                            keep_opacity(rgba(picked), rgba(current), box_picker.custom_mode)
                                .to_srgba_unmultiplied(),
                        );
                    }
                    // Named in the label column, as the colour rows are, so a narrow dialog keeps
                    // its width.
                    let label = ui.label(l10n::text(ui.ctx(), "Developing POC"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.push_id("developing_poc", |ui| {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut config.show_developing_poc, "");
                                level_color(ui, &mut config.developing_poc_color, poc_picker);
                            });
                        });
                    });
                    ui.end_row();
                    let label = ui.label(l10n::text(ui.ctx(), "Developing VA"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.push_id("developing_va", |ui| {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut config.show_developing_value_area, "");
                                let [high, low] = &mut config.developing_value_area_colors;
                                ui.push_id("high", |ui| level_color(ui, high, high_picker));
                                ui.push_id("low", |ui| level_color(ui, low, low_picker));
                            });
                        });
                    });
                    ui.end_row();
                    if config.display != ProfileDisplay::Total {
                        let label = ui.label(l10n::text(ui.ctx(), "Up colour"));
                        ui.label_inputs_by(label.id, |ui| {
                            level_color(ui, &mut config.up_color, up_picker);
                        });
                        ui.end_row();
                        let label = ui.label(l10n::text(ui.ctx(), "Down colour"));
                        ui.label_inputs_by(label.id, |ui| {
                            level_color(ui, &mut config.down_color, down_picker);
                        });
                        ui.end_row();
                        // Until one is picked, the value area keeps the up and down colours.
                        let [mut va_up, mut va_down] = config
                            .value_area_colors
                            .unwrap_or([config.up_color, config.down_color]);
                        let label = ui.label(l10n::text(ui.ctx(), "VA up colour"));
                        let up_picked = ui.label_inputs_by(label.id, |ui| {
                            ui.push_id("va_up", |ui| level_color(ui, &mut va_up, va_up_picker))
                                .inner
                        });
                        ui.end_row();
                        let label = ui.label(l10n::text(ui.ctx(), "VA down colour"));
                        let down_picked = ui.label_inputs_by(label.id, |ui| {
                            ui.push_id("va_down", |ui| {
                                level_color(ui, &mut va_down, va_down_picker)
                            })
                            .inner
                        });
                        ui.end_row();
                        if up_picked || down_picked {
                            config.value_area_colors = Some([va_up, va_down]);
                        }
                    }
                });
                // A share times 100 over 100 is not always the same share: keep an untouched one.
                let value_area = if percent == original.value_area() * 100.0 {
                    original.value_area()
                } else {
                    percent / 100.0
                };
                if let Some(sized) =
                    VolumeProfileConfig::new(rows, value_area).and_then(|c| match layout {
                        RowLayout::Count => Some(c),
                        RowLayout::Height => c.with_row_size(Some(height)),
                        RowLayout::Ticks => c.with_row_ticks(Some(ticks)),
                    })
                {
                    let updated = config.with_layout(sized);
                    if updated != original {
                        drawing.volume_profile = Some(updated);
                    }
                }
            }
            Tool::AnchoredVWAP => {
                let original = drawing.vwap.unwrap_or_default();
                let mut config = original;
                let pickers = grid_pickers(pickers, 0);
                // Two pickers per band, then the band fill's and the background's.
                pickers.resize_with(config.bands.len() * 2 + 2, ColorPickerState::default);
                let (line_pickers, fill_pickers) = pickers.split_at_mut(config.bands.len() * 2);
                for ((i, band), band_pickers) in config
                    .bands
                    .iter_mut()
                    .enumerate()
                    .zip(line_pickers.chunks_mut(2))
                {
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            let name = |ui: &Ui, property| {
                                l10n::format_text(ui.ctx(), property, &[("0", (i + 1).to_string())])
                            };
                            ui.checkbox(&mut band.enabled, name(ui, "Band {0}"));
                            let mut multiplier = band.multiplier();
                            if ui
                                .add(
                                    egui::DragValue::new(&mut multiplier)
                                        .range(f64::MIN_POSITIVE..=10.0)
                                        .speed(0.1),
                                )
                                .accessible_name(name(ui, "Band {0} multiplier"))
                                .changed()
                                && let Some(mut updated) = VwapBand::new(band.enabled, multiplier)
                            {
                                updated.upper = band.upper;
                                updated.lower = band.lower;
                                *band = updated;
                            }
                        });
                        let [upper_picker, lower_picker] = band_pickers else {
                            unreachable!("two pickers per band")
                        };
                        vwap_band_line(ui, "Upper band", i, &mut band.upper, upper_picker);
                        vwap_band_line(ui, "Lower band", i, &mut band.lower, lower_picker);
                    });
                }
                let (band_color, line_color) = (config.bands[0].upper.color, drawing.color);
                let [band_picker, background_picker] = fill_pickers else {
                    unreachable!("resized above")
                };
                vwap_fill(
                    ui,
                    "Band 1 fill",
                    &mut config.band_fill,
                    band_color,
                    band_picker,
                );
                vwap_fill(
                    ui,
                    "Background",
                    &mut config.background,
                    line_color,
                    background_picker,
                );
                FormGrid::new("vwap_inputs").show(ui, |ui| {
                    let label = ui.label(l10n::text(ui.ctx(), "Source"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "vwap_source",
                            &mut config.source,
                            PriceSource::all(),
                            |s| s.label().into(),
                        );
                    });
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(
                        &mut config.executions,
                        l10n::text(ui.ctx(), "Use executions"),
                    );
                    ui.end_row();
                    if config.executions
                        && let Some((estimated, bars)) =
                            vwap_estimated.filter(|&(estimated, _)| estimated > 0)
                    {
                        ui.label("");
                        ui.label(l10n::format_text(
                            ui.ctx(),
                            "Estimated from bars: {0} of {1}",
                            &[("0", estimated.to_string()), ("1", bars.to_string())],
                        ));
                        ui.end_row();
                    }
                    let label = ui.label(l10n::text(ui.ctx(), "Bands calculation"));
                    ui.label_inputs_by(label.id, |ui| {
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "vwap_band_mode",
                            &mut config.band_mode,
                            [VwapBandMode::Deviation, VwapBandMode::Percentage],
                            |mode| match mode {
                                VwapBandMode::Deviation => l10n::text(&ctx, "Standard deviation"),
                                VwapBandMode::Percentage => l10n::text(&ctx, "Percentage"),
                            },
                        );
                    });
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut config.show_line, l10n::text(ui.ctx(), "VWAP line"));
                    ui.end_row();
                    let label = ui.label(l10n::text(ui.ctx(), "Plot type"));
                    ui.label_inputs_by(label.id, |ui| {
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "vwap_plot_type",
                            &mut config.plot_type,
                            VwapPlotType::ALL,
                            |plot| l10n::text(&ctx, plot.name()),
                        );
                    });
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut config.track_price, l10n::text(ui.ctx(), "Price line"));
                    ui.end_row();
                    for (on, label) in [
                        (&mut config.price_scale, "Price scale"),
                        (&mut config.status_line, "Status line"),
                        (&mut config.data_window, "Data window"),
                    ] {
                        ui.label("");
                        ui.checkbox(on, l10n::text(ui.ctx(), label));
                        ui.end_row();
                    }
                    let label = ui.label(l10n::text(ui.ctx(), "Precision"));
                    ui.label_inputs_by(label.id, |ui| {
                        let ctx = ui.ctx().clone();
                        ui.combo_select(
                            "vwap_precision",
                            &mut config.precision,
                            std::iter::once(None).chain((0..=8).map(Some)),
                            |places| {
                                places
                                    .map_or_else(|| l10n::text(&ctx, "Default"), |p| p.to_string())
                            },
                        );
                    });
                    ui.end_row();
                });
                if config != original {
                    drawing.vwap = Some(config);
                }
            }
            Tool::RegressionTrend => {
                let original = drawing.regression_trend.unwrap_or_default();
                let mut config = original;
                let mut upper = config.upper_deviation();
                let mut lower = config.lower_deviation();
                let mut precision = config.precision();
                for (name, used, deviations) in [
                    ("Upper deviation", &mut config.use_upper, &mut upper),
                    ("Lower deviation", &mut config.use_lower, &mut lower),
                ] {
                    ui.horizontal(|ui| {
                        let name = l10n::text(ui.ctx(), name);
                        ui.checkbox(used, &name);
                        ui.add(
                            egui::DragValue::new(deviations)
                                .range(f64::MIN_POSITIVE..=10.0)
                                .speed(0.1),
                        )
                        .accessible_name(name);
                    });
                }
                FormGrid::new("regression_inputs").show(ui, |ui| {
                    let ctx = ui.ctx().clone();
                    let label = ui.label(l10n::text(&ctx, "Source"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "regression_source",
                            &mut config.source,
                            PriceSource::all(),
                            |s| s.label().into(),
                        );
                    });
                    ui.end_row();
                    let label = ui.label(l10n::text(&ctx, "Precision"));
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "regression_precision",
                            &mut precision,
                            std::iter::once(None).chain((0..=8).map(Some)),
                            |places| {
                                places
                                    .map_or_else(|| l10n::text(&ctx, "Default"), |p| p.to_string())
                            },
                        );
                    });
                    ui.end_row();
                });
                if let Some(updated) = config
                    .with_deviations(upper, lower)
                    .and_then(|config| config.with_precision(precision))
                    && updated != original
                {
                    drawing.regression_trend = Some(updated);
                }
            }
            Tool::ElliottImpulse
            | Tool::ElliottCorrection
            | Tool::ElliottTriangle
            | Tool::ElliottDoubleCombo
            | Tool::ElliottTripleCombo => {
                FormGrid::new("elliott_inputs").show(ui, |ui| {
                    let label = ui.label(l10n::text(ui.ctx(), "Degree"));
                    let ctx = ui.ctx().clone();
                    ui.label_inputs_by(label.id, |ui| {
                        ui.combo_select(
                            "elliott_degree",
                            &mut drawing.elliott_degree,
                            ElliottDegree::ALL,
                            |degree| {
                                format!(
                                    "{}: {}, {}",
                                    l10n::text(&ctx, degree.name()),
                                    degree.label('1'),
                                    degree.label('A')
                                )
                            },
                        );
                    });
                    ui.end_row();
                    let label = ui.label(l10n::text(ui.ctx(), "Wave"));
                    ui.checkbox(
                        &mut drawing.elliott_show_wave,
                        l10n::text(ui.ctx(), "Show wave"),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                });
            }
            Tool::Table => table(ui, drawing),
            Tool::Brush => {
                ui.checkbox(&mut drawing.brush_smooth, l10n::text(ui.ctx(), "Smooth"));
            }
            _ => {}
        }
    }
}

/// The Anchor to screen switch of a table, its size, and the width of each column and the
/// height of each row, as the chart paints them. A new table size scales every column or every
/// row.
fn table(ui: &mut Ui, drawing: &mut Drawing) {
    /// A size of `cells` columns or rows, from 1 point each, so that a size a host set below
    /// what a drag sets shows unchanged.
    fn size(value: &mut f32, cells: usize) -> egui::DragValue<'_> {
        let cells = cells as f32;
        egui::DragValue::new(value)
            .range(cells..=cells * crate::drawings::validation::MAX_TABLE_CELL)
            .max_decimals(1)
            .suffix(" px")
    }
    let mut config = drawing.table_config().into_owned();
    let layout = drawing.table_layout(ui.painter(), egui::Pos2::ZERO);
    let sizes =
        |edges: &[f32]| -> Vec<f32> { edges.windows(2).map(|pair| pair[1] - pair[0]).collect() };
    let (widths, heights) = (sizes(&layout.xs), sizes(&layout.ys));
    FormGrid::new("table_inputs").show(ui, |ui| {
        let label = ui.label(l10n::text(ui.ctx(), "Position"));
        ui.checkbox(
            &mut config.screen_anchored,
            l10n::text(ui.ctx(), "Anchor to screen"),
        )
        .labelled_by(label.id);
        ui.end_row();
        let (width, height) = (widths.iter().sum::<f32>(), heights.iter().sum::<f32>());
        let (mut new_width, mut new_height) = (width, height);
        let label = ui.label(l10n::text(ui.ctx(), "Table size"));
        ui.label_inputs_by(label.id, |ui| {
            ui.add(size(&mut new_width, widths.len()));
            ui.add(size(&mut new_height, heights.len()));
        });
        ui.end_row();
        if new_width != width {
            config.scale(&widths, &heights, egui::vec2(new_width / width, 1.0));
        }
        if new_height != height {
            config.scale(&widths, &heights, egui::vec2(1.0, new_height / height));
        }
        for (name, painted, rows) in [
            ("Column widths", &widths, false),
            ("Row heights", &heights, true),
        ] {
            let label = ui.label(l10n::text(ui.ctx(), name));
            ui.label_inputs_by(label.id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (index, &painted) in painted.iter().enumerate() {
                        let mut value = painted;
                        if ui.add(size(&mut value, 1)).changed() {
                            if rows {
                                config.set_row_height(index, value);
                            } else {
                                config.set_column_width(index, value);
                            }
                        }
                    }
                });
            });
            ui.end_row();
        }
    });
    if config != *drawing.table_config() {
        drawing.table = Some(Box::new(config));
    }
}

/// Edit staged prices, leaving the anchors' times and bar indices intact.
fn position_levels(
    ui: &mut Ui,
    coordinates: &mut CoordinatesState,
    tool: Tool,
    tick_size: Option<f64>,
) {
    let [entry, target, ..] = coordinates.points.as_slice() else {
        return;
    };
    let mirrored = entry
        .price
        .parse::<f64>()
        .ok()
        .zip(target.price.parse::<f64>().ok())
        .map(|(entry, target)| (2.0 * entry - target).to_string())
        .unwrap_or_default();
    let stop = coordinates
        .points
        .get(2)
        .map_or(mirrored.as_str(), |stop| stop.price.as_str());
    let prices = [entry.price.as_str(), target.price.as_str(), stop]
        .map(|price| price.parse::<f64>().ok().filter(|price| price.is_finite()));
    let [
        Some(mut entry_price),
        Some(mut target_price),
        Some(mut stop_price),
    ] = prices
    else {
        ui.label(l10n::text(ui.ctx(), "Enter finite prices in Coordinates"));
        return;
    };
    let original = [entry_price, target_price, stop_price];
    let tick = tick_size.filter(|tick| tick.is_finite() && *tick > 0.0);
    let side = if tool == Tool::LongPos { 1.0 } else { -1.0 };
    FormGrid::new("position_levels").show(ui, |ui| {
        if position_number(
            ui,
            "Entry price",
            &mut entry_price,
            tick.unwrap_or(0.1),
            false,
            true,
        ) {
            let delta = entry_price - original[0];
            target_price += delta;
            stop_price += delta;
        }
        for (price_label, ticks_label, price, direction) in [
            ("Target price", "Target (ticks)", &mut target_price, side),
            ("Stop price", "Stop (ticks)", &mut stop_price, -side),
        ] {
            position_number(ui, price_label, price, tick.unwrap_or(0.1), false, true);
            let mut ticks = tick.map_or(0.0, |tick| direction * (*price - entry_price) / tick);
            let enabled = tick.is_some() && ticks.is_finite();
            let changed = position_number(ui, ticks_label, &mut ticks, 1.0, true, enabled);
            if changed && let Some(tick) = tick {
                *price = entry_price + direction * ticks * tick;
            }
        }
    });
    let updated = [entry_price, target_price, stop_price];
    if updated != original && updated.iter().all(|price| price.is_finite()) {
        if coordinates.points.len() == 2 {
            let target = &coordinates.points[1];
            let mut stop = CoordinatePoint::default();
            stop.date.clone_from(&target.date);
            stop.time.clone_from(&target.time);
            stop.bar_index.clone_from(&target.bar_index);
            coordinates.points.push(stop);
        }
        for (point, price) in coordinates.points.iter_mut().zip(updated) {
            point.price = price.to_string();
        }
    }
    if tick.is_none() {
        ui.label(l10n::text(ui.ctx(), "Tick size unavailable"));
    }
}

fn position_number(
    ui: &mut Ui,
    label: &str,
    value: &mut f64,
    speed: f64,
    ticks: bool,
    enabled: bool,
) -> bool {
    let label = ui.label(l10n::text(ui.ctx(), label));
    let changed = ui
        .add_enabled(
            enabled,
            egui::DragValue::new(value)
                .range(if ticks { 0.0 } else { -f64::MAX }..=f64::MAX)
                .clamp_existing_to_range(false)
                .speed(speed)
                .custom_formatter(move |value, _| {
                    if ticks {
                        egui::emath::format_with_decimals_in_range(value, 0..=8)
                    } else {
                        value.to_string()
                    }
                }),
        )
        .labelled_by(label.id)
        .changed();
    ui.end_row();
    changed
}

/// How the Inputs tab of a volume profile drawing lays out its rows.
#[derive(Clone, Copy, PartialEq)]
enum RowLayout {
    Count,
    Height,
    Ticks,
}

fn number(ui: &mut Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    let label = ui.label(l10n::text(ui.ctx(), label));
    ui.add(egui::DragValue::new(value).range(range).speed(0.1))
        .labelled_by(label.id);
    ui.end_row();
}

/// The switch, colour, pattern, width, plot, price line, price scale, status line and data window
/// values and opacity of one line of an anchored VWAP's band `index`, its controls named after
/// `item`, the English noun of the line.
fn vwap_band_line(
    ui: &mut Ui,
    item: &str,
    index: usize,
    line: &mut VwapBandLine,
    picker: &mut ColorPickerState,
) {
    ui.push_id(item, |ui| {
        ui.horizontal_wrapped(|ui| {
            let ctx = ui.ctx().clone();
            let name = |property: &str| {
                l10n::format_text(
                    &ctx,
                    &format!("{item} {{0}}{property}"),
                    &[("0", (index + 1).to_string())],
                )
            };
            ui.add_space(ui.spacing().indent);
            ui.checkbox(&mut line.visible, name(""));
            level_color(ui, &mut line.color, picker);
            egui::ComboBox::from_id_salt("line_style")
                .icon(crate::ui_kit::buttons::combo_chevron)
                .selected_text(l10n::text(&ctx, line.line_style.name()))
                .show_ui(ui, |ui| {
                    for &style in LineStyle::all() {
                        ui.selectable_value(
                            &mut line.line_style,
                            style,
                            l10n::text(&ctx, style.name()),
                        );
                    }
                })
                .response
                .accessible_name(name(" line style"));
            let mut width = line.width();
            if ui
                .add(
                    egui::DragValue::new(&mut width)
                        .range(f32::MIN_POSITIVE..=crate::drawings::validation::MAX_STROKE_WIDTH)
                        .speed(0.1)
                        .suffix(" px"),
                )
                .accessible_name(name(" width"))
                .changed()
                && let Some(updated) = line.with_width(width)
            {
                *line = updated;
            }
            egui::ComboBox::from_id_salt("plot_type")
                .icon(crate::ui_kit::buttons::combo_chevron)
                .selected_text(l10n::text(&ctx, line.plot_type.name()))
                .show_ui(ui, |ui| {
                    for plot in VwapPlotType::ALL {
                        ui.selectable_value(
                            &mut line.plot_type,
                            plot,
                            l10n::text(&ctx, plot.name()),
                        );
                    }
                })
                .response
                .accessible_name(name(" plot type"));
            ui.checkbox(&mut line.track_price, l10n::text(&ctx, "Price line"))
                .accessible_name(name(" price line"));
            for (on, label, property) in [
                (&mut line.price_scale, "Price scale", " price scale"),
                (&mut line.status_line, "Status line", " status line"),
                (&mut line.data_window, "Data window", " data window"),
            ] {
                ui.checkbox(on, l10n::text(&ctx, label))
                    .accessible_name(name(property));
            }
            let mut percent = line.opacity() * 100.0;
            if ui
                .add(
                    egui::DragValue::new(&mut percent)
                        .range(0.0..=100.0)
                        .max_decimals(1)
                        .suffix("%")
                        .prefix(l10n::text(&ctx, "Opacity ")),
                )
                .accessible_name(name(" opacity"))
                .changed()
                && let Some(updated) = line.with_opacity(percent / 100.0)
            {
                *line = updated;
            }
        });
    });
}

/// A checkbox, colour and opacity row for an anchored VWAP fill whose colour follows `fallback`
/// until one is picked.
fn vwap_fill(
    ui: &mut Ui,
    name: &str,
    fill: &mut VwapFill,
    fallback: [u8; 4],
    picker: &mut ColorPickerState,
) {
    ui.push_id(name, |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut fill.visible, l10n::text(ui.ctx(), name));
            let mut color = fill.color.unwrap_or(fallback);
            if level_color(ui, &mut color, picker) {
                fill.color = Some(color);
            }
            let mut percent = fill.opacity() * 100.0;
            if ui
                .add_enabled(
                    fill.visible,
                    egui::DragValue::new(&mut percent)
                        .range(0.0..=100.0)
                        .max_decimals(1)
                        .suffix("%")
                        .prefix(l10n::text(ui.ctx(), "Opacity ")),
                )
                .changed()
                && let Some(updated) = VwapFill::new(fill.visible, fill.color, percent / 100.0)
            {
                *fill = updated;
            }
        });
    });
}

fn background(ui: &mut Ui, label: &str, show: &mut bool, opacity: &mut u8) {
    ui.horizontal(|ui| {
        ui.checkbox(show, l10n::text(ui.ctx(), label));
        let mut percent = f32::from(*opacity) * 100.0 / 255.0;
        if ui
            .add_enabled(
                *show,
                egui::DragValue::new(&mut percent)
                    .range(0.0..=100.0)
                    .max_decimals(1)
                    .suffix("%")
                    .prefix(l10n::text(ui.ctx(), "Opacity ")),
            )
            .changed()
        {
            *opacity = (percent * 255.0 / 100.0).round() as u8;
        }
    });
}

/// Borrowed row fields let each tool keep its own saved level model.
struct LevelRow<'a> {
    visible: &'a mut bool,
    value: &'a mut f32,
    legacy_label: Option<&'a mut String>,
    text: Option<&'a mut String>,
    color: &'a mut [u8; 4],
    line_style: Option<&'a mut LineStyle>,
    style_override: Option<(&'a mut Option<LineStyle>, LineStyle)>,
    width: Option<(&'a mut Option<f32>, f32)>,
    range: std::ops::RangeInclusive<f32>,
}

/// The colour pickers of the tab's `index`th level grid.
fn grid_pickers(
    pickers: &mut Vec<Vec<ColorPickerState>>,
    index: usize,
) -> &mut Vec<ColorPickerState> {
    if pickers.len() <= index {
        pickers.resize_with(index + 1, Vec::new);
    }
    &mut pickers[index]
}

/// `item` is the English noun of one row, which names its controls and scopes their ids.
fn level_grid<T>(
    ui: &mut Ui,
    item: &str,
    levels: &mut Vec<T>,
    pickers: &mut Vec<ColorPickerState>,
    new_level: T,
    row: impl Fn(&mut T) -> LevelRow<'_>,
) {
    level_grid_rows(ui, item, levels, pickers, new_level, true, row);
}

fn level_grid_rows<T>(
    ui: &mut Ui,
    item: &str,
    levels: &mut Vec<T>,
    pickers: &mut Vec<ColorPickerState>,
    new_level: T,
    show_all_color: bool,
    row: impl Fn(&mut T) -> LevelRow<'_>,
) {
    ui.push_id(item, |ui| {
        pickers.resize_with(levels.len() + 1, ColorPickerState::default);
        if show_all_color {
            ui.horizontal(|ui| {
                ui.label(l10n::text(ui.ctx(), "One colour for all levels"));
                let mut color = levels
                    .first_mut()
                    .map_or([128, 128, 128, 255], |l| *row(l).color);
                if level_color(ui, &mut color, &mut pickers[0]) {
                    for level in levels.iter_mut() {
                        *row(level).color = color;
                    }
                }
            });
        }
        let mut remove = None;
        for (i, level) in levels.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let fields = row(level);
                    let name = |ui: &Ui, property: &str| {
                        l10n::format_text(
                            ui.ctx(),
                            &format!("{item} {{0}} {property}"),
                            &[("0", (i + 1).to_string())],
                        )
                    };
                    ui.checkbox(fields.visible, "")
                        .accessible_name(name(ui, "visible"));
                    if ui
                        .add(
                            egui::DragValue::new(fields.value)
                                .range(fields.range)
                                .speed(0.001)
                                .max_decimals(6),
                        )
                        .accessible_name(name(ui, "ratio"))
                        .changed()
                        && let Some(label) = fields.legacy_label
                    {
                        label.clear();
                    }
                    level_color(ui, fields.color, &mut pickers[i + 1]);
                    let mut inherited_style = fields
                        .style_override
                        .as_ref()
                        .map(|(value, inherited)| value.unwrap_or(*inherited));
                    if let Some(style) = fields.line_style.or(inherited_style.as_mut()) {
                        let mut changed = false;
                        egui::ComboBox::from_id_salt("level_style")
                            .icon(crate::ui_kit::buttons::combo_chevron)
                            .selected_text(l10n::text(ui.ctx(), style.name()))
                            .show_ui(ui, |ui| {
                                for choice in LineStyle::all() {
                                    changed |= ui
                                        .selectable_value(
                                            style,
                                            *choice,
                                            l10n::text(ui.ctx(), choice.name()),
                                        )
                                        .changed();
                                }
                            })
                            .response
                            .accessible_name(name(ui, "line style"));
                        if changed && let Some((target, _)) = fields.style_override {
                            *target = inherited_style;
                        }
                    }
                    if let Some((width, inherited)) = fields.width {
                        let mut value = width.unwrap_or(inherited);
                        if ui
                            .add(
                                egui::DragValue::new(&mut value)
                                    .range(
                                        f32::MIN_POSITIVE
                                            ..=crate::drawings::validation::MAX_STROKE_WIDTH,
                                    )
                                    .speed(0.1)
                                    .suffix(" px"),
                            )
                            .accessible_name(name(ui, "width"))
                            .changed()
                        {
                            *width = Some(value);
                        }
                    }
                    if let Some(text) = fields.text {
                        ui.add(
                            egui::TextEdit::singleline(text)
                                .desired_width(100.0)
                                .hint_text(l10n::text(ui.ctx(), "Text")),
                        )
                        .accessible_name(name(ui, "text"));
                    }
                    if Button::new("Remove").ghost().show(ui).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            levels.remove(i);
            pickers.remove(i + 1);
        }
        if Button::new("Add level").secondary().show(ui).clicked() {
            levels.push(new_level);
        }
    });
}

fn fibonacci(ui: &mut Ui, drawing: &mut Drawing, pickers: &mut Vec<Vec<ColorPickerState>>) {
    let mut config = drawing.fibonacci_config().into_owned();
    let original = config.clone();
    let fan = drawing.tool_type == Tool::FibonacciSpeedFan;
    ui.strong(l10n::text(ui.ctx(), "Fibonacci levels"));
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(l10n::text(ui.ctx(), "Level width"));
        ui.add(
            egui::DragValue::new(&mut config.level_width)
                .range(0.1..=crate::drawings::validation::MAX_STROKE_WIDTH)
                .speed(0.1)
                .suffix(" px"),
        )
        .labelled_by(label.id);
        let label = ui.label(l10n::text(ui.ctx(), "Level style"));
        let ctx = ui.ctx().clone();
        ui.label_inputs_by(label.id, |ui| {
            ui.combo_select(
                "fib_level_style",
                &mut config.level_style,
                LineStyle::all().iter().copied(),
                |style| l10n::text(&ctx, style.name()),
            );
        });
    });
    let round = matches!(
        drawing.tool_type,
        Tool::FibonacciCircles | Tool::FibonacciSpeedResistanceArcs
    );
    if round {
        ui.horizontal(|ui| {
            let label = ui.label(l10n::text(ui.ctx(), "Font size"));
            ui.add(
                egui::DragValue::new(&mut config.label_size)
                    .range(1.0..=256.0)
                    .suffix(" px"),
            )
            .labelled_by(label.id);
        });
    }
    if drawing.tool_type == Tool::FibonacciSpeedResistanceArcs {
        ui.checkbox(&mut config.close_arcs, l10n::text(ui.ctx(), "Full circles"));
    }
    let inherited_width = config.level_width;
    let inherited_style = config.level_style;
    if fan {
        ui.label(l10n::text(ui.ctx(), "Price levels"));
    }
    let tool = drawing.tool_type;
    let new_level = FibonacciLevel::new(1.0, "", drawing.color);
    let time = matches!(
        drawing.tool_type,
        Tool::FibonacciTimeZones | Tool::TrendBasedFibTime
    );
    level_grid(
        ui,
        if fan { "Price level" } else { "Level" },
        &mut config.levels,
        grid_pickers(pickers, 0),
        new_level.clone(),
        |level| fib_row(level, tool, inherited_width, inherited_style),
    );
    if fan {
        // A fan saved with shared levels gets its own time levels only once either list changes.
        let mut time = original.fan_time_levels().to_vec();
        ui.label(l10n::text(ui.ctx(), "Time levels"));
        level_grid(
            ui,
            "Time level",
            &mut time,
            grid_pickers(pickers, 1),
            new_level,
            |level| fib_row(level, tool, inherited_width, inherited_style),
        );
        if config.time_levels.is_some()
            || time != original.levels
            || config.levels != original.levels
        {
            config.time_levels = Some(time);
        }
    }
    background(
        ui,
        "Background",
        &mut config.show_background,
        &mut config.background_opacity,
    );
    ui.horizontal_wrapped(|ui| {
        if matches!(
            drawing.tool_type,
            Tool::FibonacciRetracement | Tool::FibonacciExtension | Tool::FibonacciChannel
        ) {
            let mut prices = config.show_prices.unwrap_or(true);
            if ui
                .checkbox(&mut prices, l10n::text(ui.ctx(), "Prices"))
                .changed()
            {
                config.show_prices = Some(prices);
            }
        }
        let mut levels = config.show_levels.unwrap_or(true);
        if ui
            .checkbox(&mut levels, l10n::text(ui.ctx(), "Levels"))
            .changed()
        {
            config.show_levels = Some(levels);
        }
        ui.checkbox(
            &mut config.levels_as_percent,
            l10n::text(ui.ctx(), "Percent"),
        );
        if fan {
            for (shown, label) in [
                (&mut config.left_labels, "Left labels"),
                (&mut config.right_labels, "Right labels"),
                (&mut config.top_labels, "Top labels"),
                (&mut config.bottom_labels, "Bottom labels"),
            ] {
                ui.checkbox(shown, l10n::text(ui.ctx(), label));
            }
        } else if !round
            && !time
            && !matches!(
                drawing.tool_type,
                Tool::FibonacciRetracement | Tool::FibonacciExtension | Tool::FibonacciChannel
            )
        {
            ui.checkbox(
                &mut config.labels_on_left,
                l10n::text(ui.ctx(), "Labels on left"),
            );
        }
    });
    if fan {
        ui.horizontal_wrapped(|ui| {
            let grid = ui.checkbox(&mut config.grid_visible, l10n::text(ui.ctx(), "Grid"));
            ui.add_enabled_ui(config.grid_visible, |ui| {
                let picker = grid_pickers(pickers, 2);
                picker.resize_with(1, ColorPickerState::default);
                level_color(ui, &mut config.grid_color, &mut picker[0]);
                ui.add(
                    egui::DragValue::new(&mut config.grid_width)
                        .range(0.1..=crate::drawings::validation::MAX_STROKE_WIDTH)
                        .speed(0.1)
                        .suffix(" px"),
                )
                .accessible_name(l10n::text(ui.ctx(), "Grid width"));
                let ctx = ui.ctx().clone();
                ui.label_inputs_by(grid.id, |ui| {
                    ui.combo_select(
                        "fib_grid_style",
                        &mut config.grid_style,
                        LineStyle::all().iter().copied(),
                        |style| l10n::text(&ctx, style.name()),
                    );
                });
            });
        });
        ui.checkbox(&mut config.reverse, l10n::text(ui.ctx(), "Reverse"));
    }
    if matches!(
        drawing.tool_type,
        Tool::FibonacciRetracement | Tool::FibonacciExtension | Tool::FibonacciChannel
    ) {
        ui.horizontal_wrapped(|ui| {
            if matches!(
                drawing.tool_type,
                Tool::FibonacciRetracement | Tool::FibonacciExtension
            ) {
                ui.checkbox(&mut config.reverse, l10n::text(ui.ctx(), "Reverse"));
            }
            ui.checkbox(&mut config.extend_left, l10n::text(ui.ctx(), "Extend left"));
            ui.checkbox(
                &mut config.extend_right,
                l10n::text(ui.ctx(), "Extend right"),
            );
        });
    }
    if matches!(
        drawing.tool_type,
        Tool::FibonacciRetracement | Tool::FibonacciExtension
    ) {
        ui.checkbox(
            &mut config.logarithmic,
            l10n::text(ui.ctx(), "Logarithmic levels"),
        );
    }
    if config != original {
        drawing.fib_config = Some(config);
    }
}

fn fib_row(
    level: &mut FibonacciLevel,
    tool: Tool,
    inherited_width: f32,
    inherited_style: LineStyle,
) -> LevelRow<'_> {
    let round = matches!(
        tool,
        Tool::FibonacciCircles | Tool::FibonacciSpeedResistanceArcs
    );
    let time = matches!(tool, Tool::FibonacciTimeZones | Tool::TrendBasedFibTime);
    LevelRow {
        visible: &mut level.visible,
        value: &mut level.value,
        legacy_label: Some(&mut level.label),
        text: matches!(tool, Tool::FibonacciRetracement | Tool::FibonacciExtension)
            .then_some(&mut level.text),
        color: &mut level.color,
        line_style: None,
        style_override: (tool == Tool::FibonacciWedge || round || time)
            .then_some((&mut level.line_style, inherited_style)),
        width: (matches!(
            tool,
            Tool::FibonacciRetracement | Tool::FibonacciExtension | Tool::FibonacciWedge
        ) || round
            || time)
            .then_some((&mut level.width, inherited_width)),
        range: if matches!(
            tool,
            Tool::FibonacciCircles | Tool::FibonacciSpeedResistanceArcs | Tool::FibonacciWedge
        ) {
            0.0
        } else {
            -f32::MAX
        }..=f32::MAX,
    }
}

/// The levels a pitchfork is drawn with: its own, or for a fork saved without them the legacy
/// levels in its colour and width.
pub(crate) fn pitchfork_shown(drawing: &Drawing) -> PitchforkConfig {
    drawing.pitchfork.clone().unwrap_or_else(|| {
        let mut config = PitchforkConfig::legacy();
        for level in &mut config.levels {
            level.color = drawing.color;
            level.line_style = drawing.line_style;
            level.width = Some(if level.value == 1.0 {
                crate::styles::stroke::HAIRLINE
            } else {
                drawing.stroke_width
            });
        }
        config
    })
}

fn pitchfork(
    ui: &mut Ui,
    drawing: &mut Drawing,
    pickers: &mut Vec<Vec<ColorPickerState>>,
    fork_color_pick: &mut Option<([u8; 3], Option<u8>)>,
) {
    ui.strong(l10n::text(ui.ctx(), "Pitchfork levels"));
    ui.label(l10n::text(
        ui.ctx(),
        "Multiples of the median-to-tine distance",
    ));
    if drawing.tool_type.has_shared_level_color() {
        // One pick recolours every level, leg and band; each level keeps its own well below.
        ui.horizontal(|ui| {
            let label = ui.label(l10n::text(ui.ctx(), "Color"));
            let picker = grid_pickers(pickers, 1);
            picker.resize_with(1, ColorPickerState::default);
            picker[0].sel_color = drawing.color32();
            let custom = picker[0].custom_mode;
            let picked = ui
                .push_id(label.id, |ui| {
                    ui.label_inputs_by(label.id, |ui| {
                        ColorPicker::new(&mut picker[0], ui.scope_id().with("fork_color"))
                            .show_unmultiplied(ui, drawing.color)
                            .inner
                    })
                })
                .inner;
            if let Some([r, g, b, a]) = picked {
                // A palette swatch keeps the fork's opacity; the custom editor sets it.
                let a = keep_opacity(
                    egui::Color32::from_rgba_unmultiplied(r, g, b, a),
                    drawing.color32(),
                    custom || picker[0].custom_mode,
                )
                .a();
                let opacity = (a != drawing.color[3]).then_some(a);
                drawing.recolor_fork(Some([r, g, b]), opacity);
                let shared_opacity = opacity.or(fork_color_pick.and_then(|(_, opacity)| opacity));
                *fork_color_pick = Some(([r, g, b], shared_opacity));
            }
        });
    }
    let mut config = pitchfork_shown(drawing);
    let original = config.clone();
    level_grid_rows(
        ui,
        "Level",
        &mut config.levels,
        grid_pickers(pickers, 0),
        PitchforkLevel {
            value: 2.0,
            visible: true,
            color: drawing.color,
            line_style: LineStyle::Solid,
            width: Some(drawing.stroke_width),
        },
        !drawing.tool_type.has_shared_level_color(),
        |level| LevelRow {
            visible: &mut level.visible,
            value: &mut level.value,
            legacy_label: None,
            text: None,
            color: &mut level.color,
            line_style: Some(&mut level.line_style),
            style_override: None,
            width: Some((&mut level.width, drawing.stroke_width)),
            range: 0.0..=crate::drawings::validation::MAX_PITCHFORK_LEVEL,
        },
    );
    background(
        ui,
        "Background",
        &mut config.show_background,
        &mut config.background_opacity,
    );
    if config != original {
        drawing.pitchfork = Some(config);
    }
}

fn projection(ui: &mut Ui, drawing: &mut Drawing, pickers: &mut Vec<ColorPickerState>) {
    // A projection saved without settings shows the ones it is drawn with.
    let mut config = drawing.projection_config().into_owned();
    let original = config.clone();
    ui.strong(l10n::text(ui.ctx(), "Projection levels"));
    ui.label(l10n::text(ui.ctx(), "Multiples of the sector's radius"));
    level_grid(
        ui,
        "Level",
        &mut config.levels,
        pickers,
        ProjectionLevel {
            coefficient: 2.0,
            visible: true,
            color: drawing.color,
            line_style: LineStyle::Solid,
            width: None,
        },
        |level| LevelRow {
            visible: &mut level.visible,
            value: &mut level.coefficient,
            legacy_label: None,
            text: None,
            color: &mut level.color,
            line_style: Some(&mut level.line_style),
            style_override: None,
            width: Some((&mut level.width, drawing.stroke_width)),
            range: 0.0..=crate::drawings::validation::MAX_PROJECTION_LEVEL,
        },
    );
    ui.checkbox(
        &mut config.show_coefficients,
        l10n::text(ui.ctx(), "Show coefficients"),
    );
    if config != original {
        drawing.projection = Some(config);
    }
}

fn gann_row(
    level: &mut GannLevel,
    range: std::ops::RangeInclusive<f32>,
    inherited_width: f32,
    inherited_style: Option<LineStyle>,
) -> LevelRow<'_> {
    LevelRow {
        visible: &mut level.visible,
        value: &mut level.value,
        legacy_label: None,
        text: None,
        color: &mut level.color,
        line_style: None,
        style_override: inherited_style.map(|style| (&mut level.line_style, style)),
        width: Some((&mut level.width, inherited_width)),
        range,
    }
}

fn gann(
    ui: &mut Ui,
    drawing: &mut Drawing,
    pickers: &mut Vec<Vec<ColorPickerState>>,
    coordinates: &mut CoordinatesState,
) {
    let tool = drawing.tool_type;
    let mut config = drawing.gann_config().clone();
    let original = config.clone();
    let square = matches!(tool, Tool::GannSquare | Tool::GannFixed);
    let max = if square { GANN_SQUARE_UNITS } else { 1.0 };
    let (width, color, style) = (drawing.stroke_width, drawing.color, drawing.line_style);
    let new = |value| GannLevel::new(value, color);
    if tool == Tool::GannFan {
        ui.strong(l10n::text(ui.ctx(), "Fan lines"));
        level_grid(
            ui,
            "Fan line",
            &mut config.fan_ratios,
            grid_pickers(pickers, 0),
            new(1.0),
            |level| gann_row(level, 0.01..=100.0, width, Some(style)),
        );
    } else {
        if square {
            ui.checkbox(&mut config.show_grid, l10n::text(ui.ctx(), "Show grid"));
        }
        if !square || config.show_grid {
            ui.strong(l10n::text(ui.ctx(), "Price levels"));
            level_grid(
                ui,
                "Price level",
                &mut config.price_levels,
                grid_pickers(pickers, 0),
                new(max / 2.0),
                |level| gann_row(level, 0.0..=max, width, None),
            );
            ui.strong(l10n::text(ui.ctx(), "Time levels"));
            level_grid(
                ui,
                "Time level",
                &mut config.time_levels,
                grid_pickers(pickers, 1),
                new(max / 2.0),
                |level| gann_row(level, 0.0..=max, width, None),
            );
        }
        if square {
            ui.checkbox(&mut config.show_fan, l10n::text(ui.ctx(), "Show fan"));
            if config.show_fan {
                let ctx = ui.ctx().clone();
                ui.combo_select(
                    "gann_fan_direction",
                    &mut config.fan_direction,
                    [
                        GannFanDirection::Forward,
                        GannFanDirection::Reverse,
                        GannFanDirection::Both,
                    ],
                    |v| {
                        l10n::text(
                            &ctx,
                            match v {
                                GannFanDirection::Forward => "Forward",
                                GannFanDirection::Reverse => "Reverse",
                                GannFanDirection::Both => "Both",
                            },
                        )
                    },
                );
                ui.strong(l10n::text(ui.ctx(), "Fan lines"));
                level_grid(
                    ui,
                    "Fan line",
                    &mut config.fan_ratios,
                    grid_pickers(pickers, 2),
                    new(1.0),
                    |level| gann_row(level, 0.01..=100.0, width, None),
                );
            }
            ui.checkbox(&mut config.show_arcs, l10n::text(ui.ctx(), "Show arcs"));
            if config.show_arcs {
                ui.strong(l10n::text(ui.ctx(), "Arcs"));
                level_grid(
                    ui,
                    "Arc",
                    &mut config.arc_ratios,
                    grid_pickers(pickers, 3),
                    new(1.0),
                    |level| gann_row(level, 0.01..=GANN_MAX_ARC, width, None),
                );
            }
        } else {
            ui.checkbox(&mut config.show_angles, l10n::text(ui.ctx(), "Angles"));
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut config.show_labels, l10n::text(ui.ctx(), "Labels"));
        if tool != Tool::GannFan {
            ui.checkbox(&mut config.reverse, l10n::text(ui.ctx(), "Reverse"));
        }
        let mut one = config.one_color.is_some();
        if ui
            .checkbox(&mut one, l10n::text(ui.ctx(), "Use one colour"))
            .changed()
        {
            // The one colour starts from the drawing's line colour.
            config.one_color = one.then_some(color);
        }
        if let Some(one_color) = &mut config.one_color {
            let picker = grid_pickers(pickers, 4);
            picker.resize_with(1, ColorPickerState::default);
            level_color(ui, one_color, &mut picker[0]);
        }
    });
    if config.show_labels {
        if tool == Tool::GannBox {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut config.labels_left, l10n::text(ui.ctx(), "Left labels"));
                ui.checkbox(
                    &mut config.labels_right,
                    l10n::text(ui.ctx(), "Right labels"),
                );
                ui.checkbox(&mut config.labels_top, l10n::text(ui.ctx(), "Top labels"));
                ui.checkbox(
                    &mut config.labels_bottom,
                    l10n::text(ui.ctx(), "Bottom labels"),
                );
            });
        } else if square {
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(l10n::text(ui.ctx(), "Font size"));
                ui.add(
                    egui::DragValue::new(&mut config.label_size)
                        .range(1.0..=256.0)
                        .suffix(" px"),
                )
                .labelled_by(label.id);
                ui.checkbox(&mut config.label_bold, l10n::text(ui.ctx(), "Bold"));
                ui.checkbox(&mut config.label_italic, l10n::text(ui.ctx(), "Italic"));
            });
        }
    }
    if tool == Tool::GannBox {
        let price_before = (config.show_background, config.background_opacity);
        let mut time = (
            config
                .show_time_background
                .unwrap_or(config.show_background),
            config
                .time_background_opacity
                .unwrap_or(config.background_opacity),
        );
        let time_before = time;
        background(
            ui,
            "Price background",
            &mut config.show_background,
            &mut config.background_opacity,
        );
        background(ui, "Time background", &mut time.0, &mut time.1);
        // Editing either row pins the time bands so the other row keeps what it showed.
        if time != time_before
            || (config.show_background, config.background_opacity) != price_before
        {
            config.show_time_background = Some(time.0);
            config.time_background_opacity = Some(time.1);
        }
    } else {
        background(
            ui,
            "Background",
            &mut config.show_background,
            &mut config.background_opacity,
        );
    }
    if square {
        price_per_bar(ui, coordinates);
    }
    if config != original {
        drawing.gann = Some(config);
    }
}

/// The price per bar between the first two staged anchors; typing one moves the second anchor's
/// price, on its side of the first (above when they are equal). The anchors of a fixed square are
/// its first unit, whose ratio is the whole square's.
fn price_per_bar(ui: &mut Ui, coordinates: &mut CoordinatesState) {
    let [first, second, ..] = coordinates.points.as_slice() else {
        return;
    };
    let number = |text: &str| text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let (Some(from), Some(to), Some(start), Some(end)) = (
        number(&first.price),
        number(&second.price),
        number(&first.bar_index),
        number(&second.bar_index),
    ) else {
        return;
    };
    let bars = (end - start).abs();
    if bars == 0.0 {
        return;
    }
    let mut ratio = (to - from).abs() / bars;
    let (exact, shown) = (ratio, significant(ratio));
    // Dragging steps in proportion to the ratio; a level square has no ratio to scale by.
    let speed = if ratio > 0.0 { ratio * 0.01 } else { 1e-6 };
    FormGrid::new("gann_price_per_bar").show(ui, |ui| {
        let label = ui.label(l10n::text(ui.ctx(), "Price per bar"));
        let changed = ui
            .add(
                egui::DragValue::new(&mut ratio)
                    .range(0.0..=f64::MAX)
                    .speed(speed)
                    .custom_formatter(|value, _| significant(value))
                    // The shown text stands for the exact ratio, so leaving the field without
                    // typing keeps the anchor where it is.
                    .custom_parser(|text| {
                        if text.trim() == shown {
                            Some(exact)
                        } else {
                            number(text)
                        }
                    }),
            )
            .labelled_by(label.id)
            .changed();
        ui.end_row();
        if changed {
            let side = if to < from { -1.0 } else { 1.0 };
            coordinates.points[1].price = (from + side * ratio * bars).to_string();
        }
    });
}

/// `value` with eight significant digits and no trailing zeros, so a ratio of a low-priced
/// instrument reads in full: 5, 0.0000012, 0.000000003.
fn significant(value: f64) -> String {
    let decimals = if value != 0.0 && value.is_finite() {
        (7.0 - value.abs().log10().floor()).max(0.0) as usize
    } else {
        0
    };
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// A row named `label` in the label column: a switch, then a colour well. True when a colour was
/// picked.
fn switch_color(
    ui: &mut Ui,
    label: &str,
    shown: &mut bool,
    color: &mut [u8; 4],
    picker: &mut ColorPickerState,
) -> bool {
    let name = ui.label(l10n::text(ui.ctx(), label));
    let picked = ui.label_inputs_by(name.id, |ui| {
        ui.push_id(label, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(shown, "");
                level_color(ui, color, picker)
            })
            .inner
        })
        .inner
    });
    ui.end_row();
    picked
}

fn level_color(ui: &mut Ui, color: &mut [u8; 4], state: &mut ColorPickerState) -> bool {
    state.sel_color = egui::Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
    if let Some(picked) = ColorPicker::new(state, ui.scope_id().with("level_color"))
        .show(ui)
        .inner
    {
        *color = picked.to_srgba_unmultiplied();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Chart;
    use crate::drawings::{ChartPoint, GannConfig};
    use crate::model::{BarData, Instrument};
    use crate::ui::dialogs::{DrawingId, DrawingPropertiesDialog, PropertiesTab};
    use egui::{Context, Event, Key, Modifiers, Pos2, Rect, Shape};

    fn frame(
        dialog: &mut DrawingPropertiesDialog,
        chart: &mut Chart,
        ctx: &Context,
        events: Vec<Event>,
    ) -> Vec<(String, Rect)> {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1440.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| {
                dialog.show_and_apply(ui.ctx(), chart);
            },
        );
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) => {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        texts
    }

    fn click(dialog: &mut DrawingPropertiesDialog, chart: &mut Chart, ctx: &Context, pos: Pos2) {
        frame(dialog, chart, ctx, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                dialog,
                chart,
                ctx,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    }

    fn field(texts: &[(String, Rect)], label: &str) -> (String, Pos2) {
        let label = texts.iter().find(|(text, _)| text == label).expect(label).1;
        texts
            .iter()
            .find(|(text, rect)| {
                rect.left() > label.right()
                    && (rect.center().y - label.center().y).abs() < 4.0
                    && text.parse::<f64>().is_ok()
            })
            .map(|(text, rect)| (text.clone(), rect.center()))
            .expect("numeric field")
    }

    fn enter(
        dialog: &mut DrawingPropertiesDialog,
        chart: &mut Chart,
        ctx: &Context,
        label: &str,
        value: &str,
    ) {
        let texts = frame(dialog, chart, ctx, vec![]);
        click(dialog, chart, ctx, field(&texts, label).1);
        frame(dialog, chart, ctx, vec![Event::Text(value.into())]);
        for pressed in [true, false] {
            frame(
                dialog,
                chart,
                ctx,
                vec![Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    }

    /// Table widths scale from painted sizes, while editing one column leaves its peers and
    /// fitted rows alone.
    #[test]
    fn table_inputs_anchor_and_size_columns_without_setting_row_heights() {
        use egui::Role;
        use egui_kittest::{
            Harness,
            kittest::{By, Queryable},
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(800.0, 600.0))
            .build_ui_state(
                |ui, drawing| {
                    super::InputsTab::show(
                        ui,
                        drawing,
                        &mut Vec::new(),
                        &mut Default::default(),
                        None,
                        None,
                        &mut None,
                    );
                },
                Drawing::new(7, Tool::Table),
            );
        harness.run();
        assert_eq!(
            harness.state().table,
            None,
            "opening keeps fitted sizes unset"
        );
        harness.get(By::new().role(Role::CheckBox)).click();
        harness.run();
        harness
            .get(By::new().role(Role::SpinButton).value("210 px"))
            .set_value_accesskit(315.0);
        harness.run();
        assert_eq!(
            harness.state().table.as_ref().unwrap().column_widths,
            [Some(105.0); 3]
        );
        harness
            .get_all(By::new().role(Role::SpinButton).value("105 px"))
            .nth(1)
            .unwrap()
            .set_value_accesskit(90.0);
        harness.run();
        let config = harness.state().table.as_ref().unwrap();
        assert!(config.screen_anchored);
        assert_eq!(config.column_widths, [Some(105.0), Some(90.0), Some(105.0)]);
        assert!(config.row_heights.is_empty());
    }

    /// Over 10 bars a ratio of 1.5 is 15 price units from the first anchor's 100: above it for a
    /// second anchor above or level, below it for one below. A ratio of 0 is level. Entering the
    /// field without typing keeps a ratio of 0.000000003, which the field shows.
    #[test]
    fn typing_a_price_per_bar_moves_the_second_anchor_on_its_side() {
        for tool in [Tool::GannSquare, Tool::GannFixed] {
            for (first, second, typed, want) in [
                (100.0, 120.0, "1.5", 115.0),
                (100.0, 80.0, "1.5", 85.0),
                (100.0, 100.0, "1.5", 115.0),
                (100.0, 80.0, "0", 100.0),
                (0.0000120, 0.00001203, "", 0.00001203),
            ] {
                let ctx = Context::default();
                let mut chart = Chart::new(BarData::new());
                let mut drawing = Drawing::new(7, tool);
                drawing.chart_points =
                    vec![ChartPoint::new(0.0, first), ChartPoint::new(10.0, second)];
                drawing.completed = true;
                // Collapsed grids keep the field inside the dialog's scroll area.
                drawing.gann = Some(GannConfig {
                    show_grid: false,
                    show_fan: false,
                    show_arcs: false,
                    ..GannConfig::for_tool(tool)
                });
                chart.drawings_mut().drawings.push(drawing);
                let mut dialog = DrawingPropertiesDialog::new();
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                frame(&mut dialog, &mut chart, &ctx, vec![]);
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                if typed.is_empty() {
                    assert_eq!(field(&texts, "Price per bar").0, "0.000000003", "{tool:?}");
                }
                enter(&mut dialog, &mut chart, &ctx, "Price per bar", typed);
                let points = &chart.drawings().drawings[0].chart_points;
                assert_eq!(
                    [
                        points[0].price,
                        points[1].price,
                        f64::from(points[1].bar_idx)
                    ],
                    [first, want, 10.0],
                    "{tool:?}, second anchor at {second}, typed {typed}"
                );
                dialog.close();
                frame(&mut dialog, &mut chart, &ctx, vec![]);
            }
        }
    }

    /// Family controls preview without history; cancellation restores independent levels, and
    /// confirmation stores one edit through templates, history and saved drawings.
    #[test]
    fn fibonacci_controls_preview_cancel_and_restore() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        for tool in [
            Tool::FibonacciRetracement,
            Tool::FibonacciExtension,
            Tool::FibonacciChannel,
            Tool::FibonacciWedge,
        ] {
            let mut chart = crate::widget::test_frames::chart(&[90.0; 20], &[210.0; 20]);
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.chart_points = vec![ChartPoint::new(2.0, 100.0), ChartPoint::new(8.0, 200.0)];
            if tool != Tool::FibonacciRetracement {
                drawing.chart_points.push(ChartPoint::new(2.0, 150.0));
            }
            let mut saved = serde_json::to_value(drawing.fib_config.as_ref().unwrap()).unwrap();
            saved["levels"][3]["text"] = "Halfway".into();
            saved["levels"][3]["width"] = 4.0.into();
            if tool == Tool::FibonacciWedge {
                saved["levels"][3]["line_style"] = "Dotted".into();
            }
            drawing.fib_config = Some(serde_json::from_value(saved.clone()).unwrap());
            let mut peer = drawing.clone();
            peer.id = 8;
            let mut peer_config = saved.clone();
            peer_config["levels"][3]["text"] = "Peer".into();
            peer_config["levels"][3]["width"] = 6.0.into();
            peer.fib_config = Some(serde_json::from_value(peer_config.clone()).unwrap());
            chart
                .drawings_mut()
                .drawings
                .extend([drawing.clone(), peer]);
            chart.drawings_mut().select_drawings([7, 8]);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.config.height = 650.0;
            let mut older = chart.drawings().drawings[0].clone();
            older.fib_config = None;
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_accessibility_check(false)
                .allow_missing_glyphs()
                .build_ui_state(
                    |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                        dialog.show_and_apply(ui.ctx(), chart);
                    },
                    (chart, dialog),
                );
            // Merely inspecting an older drawing must not materialise its effective config.
            if matches!(tool, Tool::FibonacciRetracement | Tool::FibonacciExtension) {
                let current =
                    std::mem::replace(&mut h.state_mut().0.drawings_mut().drawings[0], older);
                for tab in [PropertiesTab::Style, PropertiesTab::Text] {
                    let (chart, dialog) = h.state_mut();
                    dialog.open_for_chart(chart, DrawingId(7));
                    dialog.active_tab = tab;
                    h.run();
                    assert!(h.state().0.drawings().drawings[0].fib_config.is_none());
                    h.get_by_role_and_label(Role::Button, "Ok").click();
                    h.run();
                    let chart = &mut h.state_mut().0;
                    assert!(chart.drawings().drawings[0].fib_config.is_none());
                    assert!(chart.undo());
                    assert!(chart.drawings().drawings[0].fib_config.is_none());
                    assert!(!chart.can_undo());
                }
                h.state_mut().0.drawings_mut().drawings[0] = current;
            }
            for confirm in [false, true] {
                let (chart, dialog) = h.state_mut();
                dialog.open_for_chart(chart, DrawingId(7));
                if tool != Tool::FibonacciWedge {
                    dialog.active_tab = PropertiesTab::Text;
                }
                h.run();
                if tool != Tool::FibonacciWedge {
                    h.get_by_role_and_label(Role::SpinButton, "Font size")
                        .set_value_accesskit(20.0);
                    h.run();
                    for label in ["Label position", "Label height"] {
                        h.get_by_role_and_label(Role::ComboBox, label);
                    }
                    if matches!(tool, Tool::FibonacciRetracement | Tool::FibonacciExtension) {
                        h.get_by_role_and_label(Role::CheckBox, "Show level text");
                        for label in ["Text position", "Text height"] {
                            h.get_by_role_and_label(Role::ComboBox, label);
                        }
                    }
                }
                h.state_mut().1.active_tab = PropertiesTab::Style;
                h.run();
                h.get_all_by_role_and_label(Role::Button, "3 px")
                    .last()
                    .unwrap()
                    .click();
                h.run();
                if tool != Tool::FibonacciChannel {
                    h.get_by_role_and_label(Role::CheckBox, "Show construction line")
                        .click();
                    h.run();
                }
                if tool == Tool::FibonacciWedge {
                    h.state_mut().1.active_tab = PropertiesTab::Inputs;
                    h.run();
                    h.get_by_role_and_label(Role::ComboBox, "Level 1 line style")
                        .click();
                    h.run();
                    h.get_by_label("Dashed").click();
                    h.run();
                    h.get_by_role_and_label(Role::SpinButton, "Level 1 width")
                        .set_value_accesskit(7.0);
                    h.run();
                }
                let chart = &h.state().0;
                assert!(!chart.can_undo());
                let current =
                    serde_json::to_value(chart.drawings().drawings[0].fib_config.as_ref().unwrap())
                        .unwrap();
                assert_eq!(
                    current["label_size"],
                    if tool == Tool::FibonacciWedge {
                        12.0
                    } else {
                        20.0
                    }
                );
                assert_eq!(current["level_width"], 3.0);
                assert_eq!(current["trend_visible"], tool == Tool::FibonacciChannel);
                let mut expected_levels = saved["levels"].clone();
                let mut peer_levels = peer_config["levels"].clone();
                if tool == Tool::FibonacciWedge {
                    for levels in [&mut expected_levels, &mut peer_levels] {
                        levels[0]["line_style"] = "Dashed".into();
                        levels[0]["width"] = 7.0.into();
                    }
                }
                assert_eq!(current["levels"], expected_levels);
                assert_eq!(
                    serde_json::to_value(
                        &chart.drawings().drawings[1]
                            .fib_config
                            .as_ref()
                            .unwrap()
                            .levels
                    )
                    .unwrap(),
                    peer_levels
                );
                if confirm {
                    h.get_by_role_and_label(Role::Button, "Ok").click();
                    h.run();
                    let chart = &mut h.state_mut().0;
                    assert!(chart.undo());
                    assert_eq!(chart.drawings().drawings[0].fib_config, drawing.fib_config);
                    assert!(!chart.can_undo());
                    assert!(chart.redo());
                    let json = chart.save_drawings().unwrap().to_json().unwrap();
                    chart.load_drawings(&json).unwrap();
                    assert_eq!(
                        serde_json::to_value(
                            chart.drawings().drawings[0].fib_config.as_ref().unwrap()
                        )
                        .unwrap(),
                        current
                    );
                    let template = crate::drawings::DrawingTemplate::from_drawing(
                        &chart.drawings().drawings[0],
                    );
                    let mut peer = Drawing::new(8, tool);
                    template.apply_to(&mut peer).unwrap();
                    assert_eq!(peer.fib_config, chart.drawings().drawings[0].fib_config);
                } else {
                    h.state_mut().1.close();
                    h.run();
                    assert_eq!(
                        h.state().0.drawings().drawings[0].fib_config,
                        drawing.fib_config
                    );
                }
            }
        }
    }

    /// A fan saved with shared levels keeps them until edited; hiding one time level, the grid and
    /// the left labels and reversing the fan previews on it and a selected peer without touching
    /// either's price levels, Cancel restores both, and Ok records one undoable edit.
    #[test]
    fn speed_fan_controls_preview_cancel_and_commit() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let mut chart = crate::widget::test_frames::chart(&[90.0; 20], &[210.0; 20]);
        let mut drawing = Drawing::new(7, Tool::FibonacciSpeedFan);
        drawing.completed = true;
        drawing.chart_points = vec![ChartPoint::new(2.0, 100.0), ChartPoint::new(8.0, 200.0)];
        let mut peer = drawing.clone();
        peer.id = 8;
        peer.fib_config.as_mut().unwrap().levels[1].color = [1, 2, 3, 255];
        drawing.fib_config.as_mut().unwrap().time_levels = None;
        chart
            .drawings_mut()
            .drawings
            .extend([drawing.clone(), peer.clone()]);
        chart.drawings_mut().select_drawings([7, 8]);
        // Tall enough to show both level tables and the grid controls without scrolling.
        let mut dialog = DrawingPropertiesDialog::new();
        dialog.config.height = 1300.0;
        let mut h = Harness::builder()
            .with_size(egui::vec2(1440.0, 1400.0))
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .build_ui_state(
                |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                    dialog.show_and_apply(ui.ctx(), chart);
                },
                (chart, dialog),
            );
        let config = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>, i: usize| {
            h.state().0.drawings().drawings[i]
                .fib_config
                .clone()
                .unwrap()
        };
        for confirm in [false, true] {
            let (chart, dialog) = h.state_mut();
            dialog.open_for_chart(chart, DrawingId(7));
            dialog.active_tab = PropertiesTab::Inputs;
            h.run();
            assert_eq!(
                config(&h, 0).time_levels,
                None,
                "inspection keeps shared levels"
            );
            for label in ["Time level 2 visible", "Grid", "Left labels", "Reverse"] {
                h.get_by_role_and_label(Role::CheckBox, label).click();
                h.run();
            }
            assert!(!h.state().0.can_undo());
            for (i, original) in [&drawing, &peer].into_iter().enumerate() {
                let current = config(&h, i);
                let original = original.fib_config.as_ref().unwrap();
                assert_eq!(current.levels, original.levels);
                let mut time = original.fan_time_levels().to_vec();
                time[1].visible = false;
                assert_eq!(current.time_levels, Some(time));
                assert!(!current.grid_visible && !current.left_labels && current.reverse);
                assert!(current.right_labels && current.top_labels && current.bottom_labels);
            }
            if confirm {
                h.get_by_role_and_label(Role::Button, "Ok").click();
                h.run();
                let chart = &mut h.state_mut().0;
                assert!(chart.undo());
                assert!(!chart.can_undo());
            } else {
                h.state_mut().1.close();
                h.run();
            }
            assert_eq!(config(&h, 0), drawing.fib_config.clone().unwrap());
            assert_eq!(config(&h, 1), peer.fib_config.clone().unwrap());
        }
    }

    /// New and legacy projections preview without history, Cancel restores the stored field
    /// exactly, and Ok records all changed settings in one undo step.
    #[test]
    fn projection_controls_preview_cancel_and_commit() {
        use crate::drawings::ProjectionConfig;
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        for original in [Some(ProjectionConfig::default()), None] {
            for confirm in [false, true] {
                let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
                let mut drawing = Drawing::new(7, Tool::ProjectionTool);
                drawing.projection = original.clone();
                drawing.completed = true;
                drawing.chart_points = vec![
                    ChartPoint::new(10.0, 100.0),
                    ChartPoint::new(20.0, 150.0),
                    ChartPoint::new(40.0, 120.0),
                ];
                let mut expected = drawing.projection_config().into_owned();
                expected.levels[0].visible = false;
                expected.show_coefficients = !expected.show_coefficients;
                expected.trend_visible = false;
                expected.show_background = false;
                chart.drawings_mut().drawings.push(drawing);
                let mut dialog = DrawingPropertiesDialog::new();
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                let mut h = Harness::builder()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_accessibility_check(false)
                    .allow_missing_glyphs()
                    .build_ui_state(
                        |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                            dialog.show_and_apply(ui.ctx(), chart);
                        },
                        (chart, dialog),
                    );
                h.run();
                assert_eq!(
                    h.state().0.drawings().drawings[0].projection,
                    original,
                    "inspection preserves legacy settings"
                );
                for label in ["Level 1 visible", "Show coefficients"] {
                    h.get_by_role_and_label(Role::CheckBox, label).click();
                    h.run();
                }
                h.state_mut().1.active_tab = PropertiesTab::Style;
                h.run();
                for label in ["Trend line", "Background"] {
                    h.get_by_role_and_label(Role::CheckBox, label).click();
                    h.run();
                }
                assert_eq!(
                    h.state().0.drawings().drawings[0].projection,
                    Some(expected.clone())
                );
                assert!(!h.state().0.can_undo());
                if confirm {
                    h.get_by_role_and_label(Role::Button, "Ok").click();
                    h.run();
                    assert_eq!(
                        h.state().0.drawings().drawings[0].projection,
                        Some(expected)
                    );
                    assert!(h.state_mut().0.undo());
                    assert!(!h.state().0.can_undo());
                } else {
                    h.state_mut().1.close();
                    h.run();
                }
                assert_eq!(h.state().0.drawings().drawings[0].projection, original);
            }
        }
    }

    /// A brush's Smooth switch previews on the stroke without history, Cancel restores it and Ok
    /// records it as one undo step.
    #[test]
    fn brush_smooth_previews_cancels_and_commits() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        for confirm in [false, true] {
            let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
            let mut drawing = Drawing::new(7, Tool::Brush);
            drawing.completed = true;
            drawing.chart_points = vec![
                ChartPoint::new(10.0, 100.0),
                ChartPoint::new(20.0, 150.0),
                ChartPoint::new(40.0, 120.0),
            ];
            chart.drawings_mut().drawings.push(drawing);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.open_for_chart(&chart, DrawingId(7));
            dialog.active_tab = PropertiesTab::Inputs;
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_accessibility_check(false)
                .allow_missing_glyphs()
                .build_ui_state(
                    |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                        dialog.show_and_apply(ui.ctx(), chart);
                    },
                    (chart, dialog),
                );
            let smooth = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>| {
                h.state().0.drawings().drawings[0].brush_smooth
            };
            h.run();
            // A tool without the tab would have fallen back to Style.
            assert_eq!(h.state().1.active_tab, PropertiesTab::Inputs);
            assert!(smooth(&h));
            h.get_by_role_and_label(Role::CheckBox, "Smooth").click();
            h.run();
            assert!(!smooth(&h), "preview");
            assert!(!h.state().0.can_undo());
            if confirm {
                h.get_by_role_and_label(Role::Button, "Ok").click();
                h.run();
                assert!(!smooth(&h));
                assert!(h.state_mut().0.undo());
                assert!(!h.state().0.can_undo());
            } else {
                h.state_mut().1.close();
                h.run();
            }
            assert!(smooth(&h), "confirm {confirm}");
        }
    }

    /// A new anchored VWAP shows every line's value on the price scale, in the status line and in
    /// the data window. Each line's switches preview on the drawing without history, Cancel
    /// restores them and Ok records them as one undo step; the price line stays as it was.
    #[test]
    fn anchored_vwap_value_switches_preview_cancel_and_commit() {
        use crate::drawings::VwapConfig;
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let placed = VwapConfig::drawing_default();
        let mut expected = placed;
        expected.bands[0].upper.status_line = false;
        expected.bands[0].lower.data_window = false;
        expected.bands[0].upper.price_scale = false;
        expected.price_scale = false;
        for confirm in [false, true] {
            let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
            let mut drawing = Drawing::new(7, Tool::AnchoredVWAP);
            drawing.completed = true;
            drawing.chart_points = vec![ChartPoint::new(10.0, 100.0)];
            chart.drawings_mut().drawings.push(drawing);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.open_for_chart(&chart, DrawingId(7));
            dialog.active_tab = PropertiesTab::Inputs;
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_accessibility_check(false)
                .allow_missing_glyphs()
                .build_ui_state(
                    |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                        dialog.show_and_apply(ui.ctx(), chart);
                    },
                    (chart, dialog),
                );
            let vwap = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>| {
                h.state().0.drawings().drawings[0].vwap
            };
            h.run();
            assert_eq!(vwap(&h), Some(placed));
            // Clicked through accessibility, which also reaches rows past the opening view.
            for label in [
                "Upper band 1 status line",
                "Lower band 1 data window",
                "Upper band 1 price scale",
                "Price scale",
            ] {
                h.get_by_role_and_label(Role::CheckBox, label)
                    .click_accesskit();
                h.run();
            }
            assert_eq!(vwap(&h), Some(expected), "preview");
            assert!(!h.state().0.can_undo());
            if confirm {
                h.get_by_role_and_label(Role::Button, "Ok").click();
                h.run();
                assert_eq!(vwap(&h), Some(expected));
                assert!(h.state_mut().0.undo());
                assert!(!h.state().0.can_undo());
            } else {
                h.state_mut().1.close();
                h.run();
            }
            assert_eq!(vwap(&h), Some(placed), "confirm {confirm}");
        }
    }

    /// A fork's shared Color row recolours every line, leg and band with live preview, template
    /// persistence, Cancel and one undo step, reaches other selected forks and leaves non-forks
    /// alone; the pitchfan keeps per-level colours only.
    #[test]
    fn fork_colour_recolours_every_line_with_preview_cancel_and_commit() {
        use crate::drawings::DrawingTemplate;
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let build = |chart: Chart, dialog: DrawingPropertiesDialog| {
            Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_accessibility_check(false)
                .allow_missing_glyphs()
                .build_ui_state(
                    |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                        dialog.show_and_apply(ui.ctx(), chart);
                    },
                    (chart, dialog),
                )
        };
        let click_first =
            |h: &mut Harness<'_, (Chart, DrawingPropertiesDialog)>, role: Role, label: &str| {
                h.get_all_by_role_and_label(role, label)
                    .next()
                    .unwrap_or_else(|| panic!("missing {role:?} {label:?}"))
                    .scroll_to_me();
                h.run();
                h.get_all_by_role_and_label(role, label)
                    .next()
                    .unwrap_or_else(|| panic!("missing {role:?} {label:?}"))
                    .click();
                h.run();
            };

        for tool in [
            Tool::Pitchfork,
            Tool::SchiffPitchfork,
            Tool::ModifiedSchiffPitchfork,
            Tool::InsidePitchfork,
            Tool::Pitchfan,
        ] {
            let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
            let mut drawing = Drawing::new(7, tool);
            drawing.color = [1, 2, 3, 255];
            drawing.completed = true;
            drawing.chart_points = vec![
                ChartPoint::new(10.0, 100.0),
                ChartPoint::new(20.0, 150.0),
                ChartPoint::new(40.0, 120.0),
            ];
            chart.drawings_mut().drawings.push(drawing);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.open_for_chart(&chart, DrawingId(7));
            dialog.active_tab = PropertiesTab::Inputs;
            let mut h = build(chart, dialog);
            h.run();
            assert_eq!(
                h.query_all_by_role_and_label(Role::ColorWell, "#010203")
                    .next()
                    .is_some(),
                tool != Tool::Pitchfan,
                "{tool:?}"
            );
            assert_eq!(
                h.query_by_label("One colour for all levels").is_none(),
                tool != Tool::Pitchfan,
                "{tool:?}: avoid duplicating the shared colour row"
            );
        }

        let mut configured = PitchforkConfig::default();
        configured.levels[3].color[3] = 128;
        let picked = [128, 25, 34, 255];
        for original in [Some(configured.clone()), None] {
            let expected_pitchfork = original.clone().map(|mut config| {
                for level in &mut config.levels {
                    level.color[..3].copy_from_slice(&picked[..3]);
                }
                config
            });
            for confirm in [false, true] {
                let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
                let mut drawing = Drawing::new(7, Tool::Pitchfork);
                drawing.color = [1, 2, 3, 255];
                drawing.pitchfork = original.clone();
                drawing.completed = true;
                drawing.chart_points = vec![
                    ChartPoint::new(10.0, 100.0),
                    ChartPoint::new(20.0, 150.0),
                    ChartPoint::new(40.0, 120.0),
                ];
                let mut peer_fork = Drawing::new(8, Tool::InsidePitchfork);
                peer_fork.pitchfork = Some(PitchforkConfig::legacy());
                peer_fork.completed = true;
                peer_fork.chart_points = vec![
                    ChartPoint::new(5.0, 90.0),
                    ChartPoint::new(15.0, 140.0),
                    ChartPoint::new(25.0, 110.0),
                ];
                let peer_fork_original = (peer_fork.color, peer_fork.pitchfork.clone());
                let mut peer_line = Drawing::new(9, Tool::TrendLine);
                peer_line.color = [41, 98, 255, 255];
                peer_line.completed = true;
                peer_line.chart_points =
                    vec![ChartPoint::new(5.0, 95.0), ChartPoint::new(25.0, 130.0)];
                chart.drawings_mut().drawings = vec![drawing, peer_fork, peer_line];
                chart.drawings_mut().select_drawings([7, 8, 9]);
                let mut dialog = DrawingPropertiesDialog::new();
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                let mut h = build(chart, dialog);
                h.run();
                assert_eq!(h.state().0.drawings().drawings[0].color, [1, 2, 3, 255]);
                assert_eq!(h.state().0.drawings().drawings[0].pitchfork, original);

                click_first(&mut h, Role::ColorWell, "#010203");
                click_first(&mut h, Role::ColorWell, "#801922");
                // A second frame must keep the picked colour instead of reverting from props.color.
                h.run();

                let check_applied = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>| {
                    let drawings = &h.state().0.drawings().drawings;
                    assert_eq!(drawings[0].color, picked);
                    assert_eq!(drawings[0].pitchfork, expected_pitchfork);
                    assert_eq!(drawings[1].color, picked);
                    let peer_levels: Vec<_> = drawings[1]
                        .pitchfork
                        .as_ref()
                        .unwrap()
                        .levels
                        .iter()
                        .map(|level| level.color)
                        .collect();
                    assert_eq!(peer_levels, vec![picked; 4]);
                    assert_eq!(drawings[2].color, [41, 98, 255, 255]);
                };
                check_applied(&h);
                assert!(!h.state().0.can_undo());

                let template = DrawingTemplate::from_drawing(&h.state().0.drawings().drawings[0]);
                let template: DrawingTemplate =
                    serde_json::from_str(&serde_json::to_string(&template).unwrap()).unwrap();
                let mut fresh = Drawing::new(10, Tool::Pitchfork);
                template.apply_to(&mut fresh).unwrap();
                assert_eq!(fresh.color, picked);
                assert_eq!(fresh.pitchfork, expected_pitchfork);

                if confirm {
                    click_first(&mut h, Role::Button, "Template");
                    click_first(&mut h, Role::Button, "Save as default for this tool");
                    let fresh_default = h.state().0.drawings().new_drawing(11, Tool::Pitchfork);
                    assert_eq!(fresh_default.color, picked);
                    assert_eq!(fresh_default.pitchfork, expected_pitchfork);

                    click_first(&mut h, Role::Button, "Ok");
                    check_applied(&h);
                    assert!(h.state_mut().0.undo());
                    assert!(!h.state().0.can_undo());
                } else {
                    h.state_mut().1.close();
                    h.run();
                }
                let drawings = &h.state().0.drawings().drawings;
                assert_eq!(drawings[0].color, [1, 2, 3, 255]);
                assert_eq!(drawings[0].pitchfork, original);
                assert_eq!(
                    (drawings[1].color, drawings[1].pitchfork.clone()),
                    peer_fork_original
                );
                assert_eq!(drawings[2].color, [41, 98, 255, 255]);
            }
        }

        // Picking the opened fork's initial colour (#F23645) still recolours the opened fork,
        // cross-variant peers, same-variant peers whose median differed and legacy peers (keeping
        // `pitchfork: None`), while Reset to defaults clears that pick.
        let red = [242, 54, 69, 255];
        let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
        let mut opened_red = Drawing::new(7, Tool::Pitchfork);
        opened_red.pitchfork.as_mut().unwrap().levels[3].color[3] = 128;
        opened_red.completed = true;
        opened_red.chart_points = vec![
            ChartPoint::new(10.0, 100.0),
            ChartPoint::new(20.0, 150.0),
            ChartPoint::new(40.0, 120.0),
        ];
        let mut inside_peer = Drawing::new(8, Tool::InsidePitchfork);
        inside_peer.pitchfork = Some(PitchforkConfig::legacy());
        inside_peer.completed = true;
        inside_peer.chart_points = vec![
            ChartPoint::new(5.0, 90.0),
            ChartPoint::new(15.0, 140.0),
            ChartPoint::new(25.0, 110.0),
        ];
        let inside_peer_original = (inside_peer.color, inside_peer.pitchfork.clone());
        let mut legacy_peer = Drawing::new(9, Tool::Pitchfork);
        legacy_peer.pitchfork = None;
        legacy_peer.color = [41, 98, 255, 255];
        legacy_peer.completed = true;
        legacy_peer.chart_points = vec![
            ChartPoint::new(8.0, 95.0),
            ChartPoint::new(18.0, 145.0),
            ChartPoint::new(28.0, 115.0),
        ];
        let mut same_peer = Drawing::new(10, Tool::Pitchfork);
        same_peer.color = [0, 128, 0, 255];
        same_peer.pitchfork.as_mut().unwrap().levels[0].color = [0, 128, 0, 255];
        same_peer.completed = true;
        same_peer.chart_points = vec![
            ChartPoint::new(6.0, 92.0),
            ChartPoint::new(16.0, 142.0),
            ChartPoint::new(26.0, 112.0),
        ];
        chart.drawings_mut().drawings = vec![opened_red, inside_peer, legacy_peer, same_peer];
        chart.drawings_mut().select_drawings([7, 8, 9, 10]);
        let mut dialog = DrawingPropertiesDialog::new();
        dialog.open_for_chart(&chart, DrawingId(7));
        dialog.active_tab = PropertiesTab::Inputs;
        let mut h = build(chart, dialog);
        h.run();

        click_first(&mut h, Role::ColorWell, "#F23645");
        let red_wells: Vec<_> = h
            .get_all_by_role_and_label(Role::ColorWell, "#F23645")
            .collect();
        assert!(
            red_wells.len() >= 3,
            "shared well, median level well and palette swatch should all appear"
        );
        red_wells.last().unwrap().click();
        h.run();
        h.run();

        let drawings = &h.state().0.drawings().drawings;
        assert_eq!(drawings[0].color, red);
        let expected_opened_levels: Vec<_> = (0..10)
            .map(|i| [red[0], red[1], red[2], if i == 3 { 128 } else { 255 }])
            .collect();
        let opened_levels: Vec<_> = drawings[0]
            .pitchfork
            .as_ref()
            .unwrap()
            .levels
            .iter()
            .map(|level| level.color)
            .collect();
        assert_eq!(opened_levels, expected_opened_levels);
        assert_eq!(drawings[1].color, red);
        let inside_levels: Vec<_> = drawings[1]
            .pitchfork
            .as_ref()
            .unwrap()
            .levels
            .iter()
            .map(|level| level.color)
            .collect();
        assert_eq!(inside_levels, vec![red; 4]);
        assert_eq!(drawings[2].color, red);
        assert_eq!(
            drawings[2].pitchfork, None,
            "legacy peer keeps pitchfork: None"
        );
        assert_eq!(drawings[3].color, red);
        let same_levels: Vec<_> = drawings[3]
            .pitchfork
            .as_ref()
            .unwrap()
            .levels
            .iter()
            .map(|level| level.color)
            .collect();
        assert_eq!(same_levels, vec![red; 10]);

        // Reset to defaults clears the recorded shared colour pick so peers restore cleanly.
        click_first(&mut h, Role::Button, "Template");
        click_first(&mut h, Role::Button, "Reset to defaults");
        h.run();
        let drawings = &h.state().0.drawings().drawings;
        assert_eq!(
            (drawings[1].color, drawings[1].pitchfork.clone()),
            inside_peer_original
        );
        assert_eq!(drawings[0].pitchfork, Some(PitchforkConfig::default()));

        // Dragging custom opacity away from target.color[3] and back to target.color[3] applies
        // the edited opacity identically across opened, cross-variant and legacy peers.
        {
            use crate::ui_kit::color_picker::tests::{click, drag_alpha, open_custom_editor};
            use egui::{Color32, Pos2, Rect, Shape};
            let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
            let mut opened = Drawing::new(7, Tool::Pitchfork);
            opened.pitchfork.as_mut().unwrap().levels[3].color[3] = 128;
            opened.completed = true;
            opened.chart_points = vec![
                ChartPoint::new(10.0, 100.0),
                ChartPoint::new(20.0, 150.0),
                ChartPoint::new(40.0, 120.0),
            ];
            let mut peer_inside = Drawing::new(8, Tool::InsidePitchfork);
            peer_inside.pitchfork.as_mut().unwrap().levels[3].color[3] = 128;
            peer_inside.completed = true;
            peer_inside.chart_points = vec![
                ChartPoint::new(5.0, 90.0),
                ChartPoint::new(15.0, 140.0),
                ChartPoint::new(25.0, 110.0),
            ];
            let mut peer_legacy = Drawing::new(9, Tool::Pitchfork);
            peer_legacy.pitchfork = None;
            peer_legacy.color = [41, 98, 255, 255];
            peer_legacy.completed = true;
            peer_legacy.chart_points = vec![
                ChartPoint::new(8.0, 95.0),
                ChartPoint::new(18.0, 145.0),
                ChartPoint::new(28.0, 115.0),
            ];
            chart.drawings_mut().drawings = vec![opened, peer_inside, peer_legacy];
            chart.drawings_mut().select_drawings([7, 8, 9]);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.open_for_chart(&chart, DrawingId(7));
            dialog.active_tab = PropertiesTab::Inputs;
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            fn collect(shape: &Shape, out: &mut Vec<Shape>) {
                match shape {
                    Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                    _ => out.push(shape.clone()),
                }
            }
            let mut frame = |events| {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            egui::vec2(1440.0, 900.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        dialog.show_and_apply(ui.ctx(), &mut chart);
                    },
                );
                let mut shapes = Vec::new();
                for clipped in &output.shapes {
                    collect(&clipped.shape, &mut shapes);
                }
                output.drop_without_applying_deltas();
                shapes
            };
            let paint = Color32::from_rgb(242, 54, 69);
            frame(vec![]);
            let shapes = frame(vec![]);
            let well = shapes
                .iter()
                .find_map(|s| match s {
                    Shape::Rect(r) if r.fill == paint => Some(r.rect.center()),
                    _ => None,
                })
                .expect("shared red colour well");
            frame(click(well));
            let shapes = open_custom_editor(&mut frame, paint);
            drag_alpha(&mut frame, &shapes, &[200, 128, 255]);
            frame(vec![]);

            let drawings = &chart.drawings().drawings;
            assert_eq!(drawings[0].color, red);
            let levels_0: Vec<_> = drawings[0]
                .pitchfork
                .as_ref()
                .unwrap()
                .levels
                .iter()
                .map(|l| l.color)
                .collect();
            let levels_1: Vec<_> = drawings[1]
                .pitchfork
                .as_ref()
                .unwrap()
                .levels
                .iter()
                .map(|l| l.color)
                .collect();
            assert_eq!(levels_0, vec![red; 10]);
            assert_eq!(levels_1, vec![red; 10]);
            assert_eq!(drawings[2].color, red);
            assert_eq!(drawings[2].pitchfork, None);
        }
    }

    /// Gann line widths and patterns, label sides and typography, independent bands, Reverse and
    /// Use one colour preview without history; Cancel restores them and Ok records one undo step.
    #[test]
    fn gann_controls_preview_cancel_and_commit() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        for tool in [
            Tool::GannBox,
            Tool::GannFan,
            Tool::GannSquare,
            Tool::GannFixed,
        ] {
            for confirm in [false, true] {
                let mut chart = crate::widget::test_frames::chart(&[80.0], &[200.0]);
                let mut drawing = Drawing::new(7, tool);
                drawing.completed = true;
                drawing.chart_points =
                    vec![ChartPoint::new(10.0, 100.0), ChartPoint::new(20.0, 150.0)];
                let one = vec![GannLevel::new(1.0, [128, 128, 128, 255])];
                let original = GannConfig {
                    price_levels: one.clone(),
                    time_levels: one.clone(),
                    fan_ratios: one.clone(),
                    arc_ratios: one,
                    ..drawing.gann.clone().unwrap()
                };
                drawing.gann = Some(original.clone());
                let mut expected = original.clone();
                let mut widths = Vec::new();
                if tool != Tool::GannFan {
                    expected.price_levels[0].width = Some(5.0);
                    expected.time_levels[0].width = Some(5.0);
                    widths.extend(["Price level 1 width", "Time level 1 width"]);
                }
                if tool != Tool::GannBox {
                    expected.fan_ratios[0].width = Some(5.0);
                    widths.push("Fan line 1 width");
                }
                if matches!(tool, Tool::GannSquare | Tool::GannFixed) {
                    expected.arc_ratios[0].width = Some(5.0);
                    widths.push("Arc 1 width");
                }
                let mut switches = vec!["Use one colour"];
                expected.one_color = Some(drawing.color);
                expected.show_labels = !original.show_labels;
                switches.push("Labels");
                if tool != Tool::GannFan {
                    expected.reverse = true;
                    switches.push("Reverse");
                }
                chart.drawings_mut().drawings.push(drawing);
                let mut dialog = DrawingPropertiesDialog::new();
                dialog.config.height = 1300.0;
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                let mut h = Harness::builder()
                    .with_size(egui::vec2(1440.0, 1400.0))
                    .with_accessibility_check(false)
                    .allow_missing_glyphs()
                    .build_ui_state(
                        |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                            dialog.show_and_apply(ui.ctx(), chart);
                        },
                        (chart, dialog),
                    );
                h.run();
                for label in widths {
                    h.get_by_role_and_label(Role::SpinButton, label)
                        .set_value_accesskit(5.0);
                    h.run();
                }
                if tool == Tool::GannBox {
                    h.get_by_role_and_label(Role::CheckBox, "Price background")
                        .click();
                    h.run();
                    let preview = h.state().0.drawings().drawings[0].gann.as_ref().unwrap();
                    assert!(!preview.show_background);
                    assert_eq!(preview.show_time_background, Some(true));
                    expected.show_background = false;
                    for label in [
                        "Right labels",
                        "Top labels",
                        "Left labels",
                        "Bottom labels",
                        "Time background",
                    ] {
                        h.get_by_role_and_label(Role::CheckBox, label).click();
                        h.run();
                    }
                    expected.labels_left = false;
                    expected.labels_right = false;
                    expected.labels_top = false;
                    expected.labels_bottom = false;
                    expected.show_time_background = Some(false);
                    expected.time_background_opacity = Some(original.background_opacity);
                } else if tool == Tool::GannFan {
                    h.get_by_role_and_label(Role::ComboBox, "Fan line 1 line style")
                        .click();
                    h.run();
                    h.get_by_label("Dashed").click();
                    h.run();
                    expected.fan_ratios[0].line_style = Some(LineStyle::Dashed);
                } else {
                    if tool == Tool::GannFixed {
                        h.get_by_role_and_label(Role::CheckBox, "Labels").click();
                        h.run();
                        switches.retain(|label| *label != "Labels");
                    }
                    h.get_by_role_and_label(Role::SpinButton, "Font size")
                        .set_value_accesskit(20.0);
                    h.run();
                    for label in ["Bold", "Italic"] {
                        h.get_by_role_and_label(Role::CheckBox, label).click();
                        h.run();
                    }
                    expected.label_size = 20.0;
                    expected.label_bold = true;
                    expected.label_italic = true;
                }
                for label in switches {
                    h.get_by_role_and_label(Role::CheckBox, label).click();
                    h.run();
                }
                let gann = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>| {
                    h.state().0.drawings().drawings[0].gann.clone()
                };
                assert_eq!(gann(&h), Some(expected.clone()), "{tool:?}");
                assert!(!h.state().0.can_undo(), "{tool:?}");
                if confirm {
                    h.get_by_role_and_label(Role::Button, "Ok").click();
                    h.run();
                    assert_eq!(gann(&h), Some(expected), "{tool:?}");
                    assert!(h.state_mut().0.undo(), "{tool:?}");
                    assert!(!h.state().0.can_undo(), "{tool:?}");
                } else {
                    h.state_mut().1.close();
                    h.run();
                }
                assert_eq!(gann(&h), Some(original), "{tool:?}");
            }
        }
    }

    /// Fibonacci typography and construction controls preview without history; Cancel restores
    /// them and confirmation stores one edit, including independent text and hidden levels.
    #[test]
    fn round_fibonacci_controls_preview_cancel_and_restore() {
        for tool in [
            Tool::FibonacciRetracement,
            Tool::FibonacciCircles,
            Tool::FibonacciSpeedResistanceArcs,
            Tool::FibonacciSpiral,
        ] {
            let ctx = Context::default();
            let mut chart = crate::widget::test_frames::chart(&[90.0; 20], &[210.0; 20]);
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.chart_points = vec![ChartPoint::new(2.0, 100.0), ChartPoint::new(8.0, 200.0)];
            let mut saved = serde_json::to_value(drawing.fib_config.as_ref().unwrap()).unwrap();
            if tool != Tool::FibonacciSpiral {
                saved["levels"][3]["text"] = "Halfway".into();
                saved["levels"][3]["width"] = 4.0.into();
                saved["levels"][3]["line_style"] = "Dotted".into();
                saved["levels"][3]["visible"] = false.into();
            }
            drawing.fib_config = Some(serde_json::from_value(saved.clone()).unwrap());
            let mut peer = drawing.clone();
            peer.id = 8;
            let mut peer_config = saved.clone();
            if tool != Tool::FibonacciSpiral {
                peer_config["levels"][3]["text"] = "Peer".into();
                peer_config["levels"][3]["width"] = 6.0.into();
            }
            peer.fib_config = Some(serde_json::from_value(peer_config).unwrap());
            chart
                .drawings_mut()
                .drawings
                .extend([drawing.clone(), peer.clone()]);
            chart.drawings_mut().select_drawings([7, 8]);
            let mut dialog = DrawingPropertiesDialog::new();
            for confirm in [false, true] {
                dialog.open_for_chart(&chart, DrawingId(7));
                if tool == Tool::FibonacciSpiral {
                    dialog.active_tab = PropertiesTab::Style;
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let pos = texts
                        .iter()
                        .find(|(text, _)| text == "Counterclockwise")
                        .unwrap()
                        .1
                        .center();
                    click(&mut dialog, &mut chart, &ctx, pos);
                } else {
                    dialog.active_tab = if tool == Tool::FibonacciRetracement {
                        PropertiesTab::Text
                    } else {
                        PropertiesTab::Inputs
                    };
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    enter(&mut dialog, &mut chart, &ctx, "Font size", "20");
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    if tool == Tool::FibonacciRetracement {
                        for label in [
                            "Label position",
                            "Label height",
                            "Text position",
                            "Text height",
                            "Show level text",
                        ] {
                            assert!(texts.iter().any(|(text, _)| text == label), "{label}");
                        }
                    }
                    if tool == Tool::FibonacciSpeedResistanceArcs {
                        let pos = texts
                            .iter()
                            .find(|(text, _)| text == "Full circles")
                            .unwrap()
                            .1
                            .center();
                        click(&mut dialog, &mut chart, &ctx, pos);
                    }
                    dialog.active_tab = PropertiesTab::Style;
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let pos = texts
                        .iter()
                        .find(|(text, _)| text == "Visible")
                        .unwrap()
                        .1
                        .center();
                    click(&mut dialog, &mut chart, &ctx, pos);
                }
                assert!(!chart.can_undo());
                let current =
                    serde_json::to_value(chart.drawings().drawings[0].fib_config.as_ref().unwrap())
                        .unwrap();
                assert_eq!(
                    current["label_size"],
                    if tool == Tool::FibonacciSpiral {
                        12.0
                    } else {
                        20.0
                    }
                );
                assert_eq!(
                    current["spiral_counterclockwise"],
                    tool == Tool::FibonacciSpiral
                );
                assert_eq!(
                    chart.drawings().drawings[0].stroke_width,
                    drawing.stroke_width
                );
                assert_eq!(current["trend_visible"], tool == Tool::FibonacciSpiral);
                assert_eq!(
                    current["close_arcs"],
                    tool == Tool::FibonacciSpeedResistanceArcs
                );
                assert_eq!(current["levels"], saved["levels"]);
                assert_eq!(
                    chart.drawings().drawings[1]
                        .fib_config
                        .as_ref()
                        .unwrap()
                        .levels,
                    peer.fib_config.as_ref().unwrap().levels
                );
                if confirm {
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let pos = texts
                        .iter()
                        .find(|(text, _)| text == "Ok")
                        .unwrap()
                        .1
                        .center();
                    click(&mut dialog, &mut chart, &ctx, pos);
                    assert!(chart.undo());
                    assert_eq!(chart.drawings().drawings[0].fib_config, drawing.fib_config);
                    assert!(!chart.can_undo());
                    assert!(chart.redo());
                    let json = chart.save_drawings().unwrap().to_json().unwrap();
                    chart.load_drawings(&json).unwrap();
                    assert_eq!(
                        serde_json::to_value(
                            chart.drawings().drawings[0].fib_config.as_ref().unwrap()
                        )
                        .unwrap(),
                        current
                    );
                    let template = crate::drawings::DrawingTemplate::from_drawing(
                        &chart.drawings().drawings[0],
                    );
                    let mut peer = Drawing::new(8, tool);
                    template.apply_to(&mut peer).unwrap();
                    assert_eq!(peer.fib_config, chart.drawings().drawings[0].fib_config);
                } else {
                    dialog.close();
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert_eq!(chart.drawings().drawings[0].fib_config, drawing.fib_config);
                }
            }
        }
    }

    /// Time projection typography, pattern and construction controls preview without history; Cancel restores
    /// them and confirmation stores one edit, including independent text and hidden levels.
    #[test]
    fn fibonacci_time_controls_preview_cancel_and_restore() {
        for tool in [Tool::FibonacciTimeZones, Tool::TrendBasedFibTime] {
            let ctx = Context::default();
            let mut chart = crate::widget::test_frames::chart(&[90.0; 20], &[210.0; 20]);
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.chart_points = vec![ChartPoint::new(2.0, 100.0), ChartPoint::new(8.0, 200.0)];
            if tool == Tool::TrendBasedFibTime {
                drawing.chart_points.push(ChartPoint::new(10.0, 150.0));
            }
            let mut saved = serde_json::to_value(drawing.fib_config.as_ref().unwrap()).unwrap();
            saved["levels"][3]["text"] = "Halfway".into();
            saved["levels"][3]["width"] = 4.0.into();
            saved["levels"][3]["line_style"] = "Dotted".into();

            drawing.fib_config = Some(serde_json::from_value(saved.clone()).unwrap());
            let mut peer = drawing.clone();
            peer.id = 8;
            let mut peer_config = saved.clone();
            peer_config["levels"][3]["text"] = "Peer".into();
            peer_config["levels"][3]["width"] = 6.0.into();
            peer.fib_config = Some(serde_json::from_value(peer_config).unwrap());
            chart
                .drawings_mut()
                .drawings
                .extend([drawing.clone(), peer.clone()]);
            chart.drawings_mut().select_drawings([7, 8]);
            let mut dialog = DrawingPropertiesDialog::new();
            for confirm in [false, true] {
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Text;
                frame(&mut dialog, &mut chart, &ctx, vec![]);
                enter(&mut dialog, &mut chart, &ctx, "Font size", "20");
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let labels = ["Label position", "Label height"];
                for label in labels {
                    assert!(texts.iter().any(|(text, _)| text == label), "{label}");
                }
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let bottom = texts
                    .iter()
                    .find(|(text, _)| text == "Bottom")
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, bottom);
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let top = texts
                    .iter()
                    .find(|(text, _)| text == "Top")
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, top);
                assert_eq!(
                    serde_json::to_value(chart.drawings().drawings[0].fib_config.as_ref().unwrap())
                        .unwrap()["time_label_vertical"],
                    "Top"
                );

                let mut edited_levels = saved["levels"].clone();
                let mut peer_levels =
                    serde_json::to_value(&peer.fib_config.as_ref().unwrap().levels).unwrap();
                dialog.active_tab = PropertiesTab::Inputs;
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let styles: Vec<_> = texts.iter().filter(|(text, _)| text == "Solid").collect();
                assert!(styles.len() > 1, "each time level offers a pattern");
                click(&mut dialog, &mut chart, &ctx, styles[1].1.center());
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let dashed = texts
                    .iter()
                    .find(|(text, _)| text == "Dashed")
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, dashed);
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let width = field(&texts, "Dashed").1;
                click(&mut dialog, &mut chart, &ctx, width);
                frame(&mut dialog, &mut chart, &ctx, vec![Event::Text("6".into())]);
                for pressed in [true, false] {
                    frame(
                        &mut dialog,
                        &mut chart,
                        &ctx,
                        vec![Event::Key {
                            key: Key::Enter,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                        }],
                    );
                }
                for levels in [&mut edited_levels, &mut peer_levels] {
                    levels[0]["line_style"] = "Dashed".into();
                    levels[0]["width"] = 6.0.into();
                }

                dialog.active_tab = PropertiesTab::Style;
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let pos = texts
                    .iter()
                    .find(|(text, _)| text == "Visible")
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, pos);
                assert!(!chart.can_undo());
                let current =
                    serde_json::to_value(chart.drawings().drawings[0].fib_config.as_ref().unwrap())
                        .unwrap();
                assert_eq!(current["label_size"], 20.0);
                assert_eq!(current["trend_visible"], false);
                assert_eq!(current["levels"], edited_levels);
                assert_eq!(
                    serde_json::to_value(
                        &chart.drawings().drawings[1]
                            .fib_config
                            .as_ref()
                            .unwrap()
                            .levels
                    )
                    .unwrap(),
                    peer_levels
                );
                if confirm {
                    dialog.props.save_as_default = true;
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let pos = texts
                        .iter()
                        .find(|(text, _)| text == "Ok")
                        .unwrap()
                        .1
                        .center();
                    click(&mut dialog, &mut chart, &ctx, pos);
                    assert_eq!(
                        chart.drawings().new_drawing(9, tool).fib_config,
                        chart.drawings().drawings[0].fib_config
                    );
                    assert!(chart.undo());
                    assert_eq!(chart.drawings().drawings[0].fib_config, drawing.fib_config);
                    assert!(!chart.can_undo());
                    assert!(chart.redo());
                    let json = chart.save_drawings().unwrap().to_json().unwrap();
                    chart.load_drawings(&json).unwrap();
                    assert_eq!(
                        serde_json::to_value(
                            chart.drawings().drawings[0].fib_config.as_ref().unwrap()
                        )
                        .unwrap(),
                        current
                    );
                    let template = crate::drawings::DrawingTemplate::from_drawing(
                        &chart.drawings().drawings[0],
                    );
                    let mut peer = Drawing::new(8, tool);
                    template.apply_to(&mut peer).unwrap();
                    assert_eq!(peer.fib_config, chart.drawings().drawings[0].fib_config);
                } else {
                    dialog.close();
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert_eq!(chart.drawings().drawings[0].fib_config, drawing.fib_config);
                }
            }
            let id = chart.drawings().drawings[0].id;
            let restored = chart.drawings().drawings[0].fib_config.clone();
            dialog
                .templates
                .save(
                    "Time preset",
                    crate::drawings::DrawingTemplate::from_drawing(&peer),
                )
                .unwrap();
            dialog.open_for_chart(&chart, DrawingId(id));
            let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
            let menu = texts
                .iter()
                .find(|(text, _)| text == "Template")
                .unwrap()
                .1
                .center();
            click(&mut dialog, &mut chart, &ctx, menu);
            let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
            let preset = texts
                .iter()
                .find(|(text, _)| text == "Time preset")
                .unwrap()
                .1
                .center();
            click(&mut dialog, &mut chart, &ctx, preset);
            assert_eq!(chart.drawings().drawings[0].fib_config, peer.fib_config);
            dialog.close();
            frame(&mut dialog, &mut chart, &ctx, vec![]);
            assert_eq!(chart.drawings().drawings[0].fib_config, restored);
            let mut config = drawing.fib_config.clone().unwrap();
            config.label_size = 18.0;
            chart.set_fibonacci_config(id, config.clone()).unwrap();
            chart.set_fibonacci_config(id, config.clone()).unwrap();
            assert_eq!(
                chart.drawings().drawings[0].fib_config,
                Some(config.clone())
            );
            assert!(chart.undo());
            assert_eq!(chart.drawings().drawings[0].fib_config, restored);
            assert!(!chart.can_undo());
            config.levels[0].width = Some(f32::NAN);
            assert!(chart.set_fibonacci_config(id, config).is_err());
            chart.drawings_mut().drawings[0].locked = true;
            assert!(
                chart
                    .set_fibonacci_config(id, drawing.fib_config.unwrap())
                    .is_err()
            );
        }
    }

    /// The position's currency, precision and statistics controls preview together, Cancel
    /// restores them, and confirming records one undoable edit retained in the saved drawing.
    #[test]
    fn position_readout_controls_preview_cancel_and_commit() {
        for tool in [Tool::LongPos, Tool::ShortPos] {
            let ctx = Context::default();
            let bars = (0..20)
                .map(|i| {
                    crate::model::Bar::new(
                        chrono::DateTime::from_timestamp(1_700_000_000 + i * 60, 0).unwrap(),
                        100.0,
                        106.0,
                        95.0,
                        100.0,
                        1.0,
                    )
                })
                .collect();
            let mut chart = Chart::new(BarData::from_bars(bars));
            chart.set_instrument(Some(
                Instrument::new("TEST")
                    .with_tick_size(0.25)
                    .with_currency("USD"),
            ));
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.chart_points = vec![
                ChartPoint::new(2.0, 100.0),
                ChartPoint::new(8.0, 105.0),
                ChartPoint::new(8.0, 97.5),
            ];
            let mut peer = drawing.clone();
            peer.id = 8;
            peer.position_readout.account_currency = Some("GBP".into());
            peer.position_readout.conversion_rate = Some(0.6);
            chart.drawings_mut().drawings.extend([drawing, peer]);
            chart.drawings_mut().select_drawings([7, 8]);
            let mut dialog = DrawingPropertiesDialog::new();
            dialog.config.height = 650.0;
            let press = |dialog: &mut DrawingPropertiesDialog, chart: &mut Chart, label: &str| {
                let texts = frame(dialog, chart, &ctx, vec![]);
                let pos = texts
                    .iter()
                    .find(|(text, _)| text == label)
                    .unwrap_or_else(|| panic!("missing {label}: {texts:?}"))
                    .1
                    .center();
                click(dialog, chart, &ctx, pos);
            };
            for confirm in [false, true] {
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Style;
                frame(&mut dialog, &mut chart, &ctx, vec![]);
                press(&mut dialog, &mut chart, "Keep position statistics visible");
                press(&mut dialog, &mut chart, "Condensed statistics");
                let peer = &chart.drawings().drawings[1].position_readout;
                assert_eq!(peer.account_currency.as_deref(), Some("GBP"));
                assert_eq!(peer.conversion_rate, Some(0.6));
                dialog.active_tab = PropertiesTab::Inputs;
                press(&mut dialog, &mut chart, "Instrument currency");
                press(&mut dialog, &mut chart, "EUR");
                assert_eq!(
                    chart.drawings().drawings[1]
                        .position_readout
                        .conversion_rate,
                    None
                );
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                let label = texts
                    .iter()
                    .find(|(text, _)| text == "Currency code")
                    .unwrap()
                    .1;
                let code = texts
                    .iter()
                    .find(|(text, rect)| {
                        text == "EUR" && (rect.center().y - label.center().y).abs() < 4.0
                    })
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, code);
                frame(
                    &mut dialog,
                    &mut chart,
                    &ctx,
                    vec![
                        Event::Key {
                            key: Key::A,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::COMMAND,
                        },
                        Event::Text("sar".into()),
                    ],
                );
                enter(&mut dialog, &mut chart, &ctx, "Conversion rate", "0.8");
                press(&mut dialog, &mut chart, "Automatic");
                press(&mut dialog, &mut chart, "2");
                let expected = crate::drawings::PositionReadout {
                    persistent: true,
                    condensed: true,
                    account_currency: Some("SAR".into()),
                    conversion_rate: Some(0.8),
                    quantity_decimals: Some(2),
                };
                assert_eq!(chart.drawings().drawings[0].position_readout, expected);
                assert!(!chart.can_undo(), "preview has no history");
                if confirm {
                    press(&mut dialog, &mut chart, "Ok");
                    assert!(chart.undo());
                    assert_eq!(
                        chart.drawings().drawings[0].position_readout,
                        Default::default()
                    );
                    assert!(!chart.can_undo());
                    assert!(chart.redo());
                    let json = chart.save_drawings().unwrap().to_json().unwrap();
                    chart.load_drawings(&json).unwrap();
                    assert_eq!(chart.drawings().drawings[0].position_readout, expected);
                } else {
                    dialog.close();
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert_eq!(
                        chart.drawings().drawings[0].position_readout,
                        Default::default()
                    );
                    assert!(!chart.can_undo());
                }
            }
        }
    }

    /// At a quarter-point tick, 12 target ticks are three points and six stop ticks are
    /// 1.5 points. Moving entry from 100 to 110 keeps those distances in either direction.
    #[test]
    fn position_inputs_keep_prices_ticks_and_staged_anchors_in_sync() {
        for (tool, side) in [(Tool::LongPos, 1.0), (Tool::ShortPos, -1.0)] {
            for anchors in [2, 3] {
                let ctx = Context::default();
                let mut chart = Chart::new(BarData::new());
                chart.set_instrument(Some(Instrument::new("TEST").with_tick_size(0.25)));
                let mut drawing = Drawing::new(7, tool);
                drawing.chart_points = vec![
                    ChartPoint::new(2.0, 100.0),
                    ChartPoint::new(8.0, 100.0 + side * 5.0),
                    ChartPoint::new(8.0, 100.0 - side * 5.0),
                ];
                drawing.chart_points.truncate(anchors);
                drawing.completed = true;
                chart.drawings_mut().drawings.push(drawing);
                let mut dialog = DrawingPropertiesDialog::new();
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                frame(&mut dialog, &mut chart, &ctx, vec![]);
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                assert_eq!(field(&texts, "Target (ticks)").0, "20");
                assert_eq!(chart.drawings().drawings[0].chart_points.len(), anchors);
                if anchors == 2 {
                    // Even a stop at the target's price is a new anchor, not an unchanged target.
                    enter(
                        &mut dialog,
                        &mut chart,
                        &ctx,
                        "Stop price",
                        &(100.0 + side * 5.0).to_string(),
                    );
                    assert_eq!(chart.drawings().drawings[0].chart_points.len(), 3);
                    dialog.close();
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert_eq!(chart.drawings().drawings[0].chart_points.len(), 2);
                    dialog.open_for_chart(&chart, DrawingId(7));
                    dialog.active_tab = PropertiesTab::Inputs;
                }
                enter(&mut dialog, &mut chart, &ctx, "Target (ticks)", "12");
                enter(&mut dialog, &mut chart, &ctx, "Stop (ticks)", "6");
                enter(&mut dialog, &mut chart, &ctx, "Entry price", "110");
                let points = &chart.drawings().drawings[0].chart_points;
                assert_eq!(
                    points.iter().map(|p| p.price).collect::<Vec<_>>(),
                    [110.0, 110.0 + side * 3.0, 110.0 - side * 1.5]
                );
                assert_eq!(
                    points.iter().map(|p| p.bar_idx).collect::<Vec<_>>(),
                    [2.0, 8.0, 8.0]
                );
                assert!(!chart.can_undo(), "preview retains history");
                enter(
                    &mut dialog,
                    &mut chart,
                    &ctx,
                    "Target price",
                    &(110.0 + side).to_string(),
                );
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                assert_eq!(field(&texts, "Target (ticks)").0, "4");
                assert_eq!(field(&texts, "Stop (ticks)").0, "6");
                // A Coordinates edit is reflected when returning to Inputs.
                dialog.coordinates.points[2].price = (110.0 - side * 1.25).to_string();
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                assert_eq!(field(&texts, "Stop (ticks)").0, "5");
                let ok = texts
                    .iter()
                    .find(|(text, _)| text == "Ok")
                    .unwrap()
                    .1
                    .center();
                click(&mut dialog, &mut chart, &ctx, ok);
                assert!(!dialog.is_open);
                assert!(chart.undo());
                assert_eq!(chart.drawings().drawings[0].chart_points[0].price, 100.0);
                assert_eq!(chart.drawings().drawings[0].chart_points.len(), anchors);
                assert!(chart.redo());
                assert_eq!(
                    chart.drawings().drawings[0].chart_points[1].price,
                    110.0 + side
                );
                assert!(chart.undo());
                assert!(!chart.can_undo());
                for tick in [None, Some(0.0), Some(-0.25), Some(f64::NAN)] {
                    let mut instrument = Instrument::new("TEST");
                    instrument.tick_size = tick;
                    chart.set_instrument(Some(instrument));
                    dialog.open_for_chart(&chart, DrawingId(7));
                    dialog.active_tab = PropertiesTab::Inputs;
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert!(
                        texts
                            .iter()
                            .any(|(text, _)| text == "Tick size unavailable")
                    );
                    enter(&mut dialog, &mut chart, &ctx, "Entry price", "105");
                    assert_eq!(chart.drawings().drawings[0].chart_points[0].price, 105.0);
                    dialog.close();
                    frame(&mut dialog, &mut chart, &ctx, vec![]);
                    assert_eq!(chart.drawings().drawings[0].chart_points[0].price, 100.0);
                }
                chart.set_instrument(Some(Instrument::new("TEST").with_tick_size(0.1)));
                dialog.open_for_chart(&chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                enter(
                    &mut dialog,
                    &mut chart,
                    &ctx,
                    "Target price",
                    &(100.0 + side * 0.3).to_string(),
                );
                let texts = frame(&mut dialog, &mut chart, &ctx, vec![]);
                assert_eq!(
                    field(&texts, "Target (ticks)").0,
                    "3",
                    "decimal tick rounding"
                );
                dialog.close();
                frame(&mut dialog, &mut chart, &ctx, vec![]);
            }
        }
    }

    /// Opening the Inputs tab of either volume profile drawing keeps the display settings the tab
    /// does not show, the switches and colours it does, and a value area of 64.06%, which times
    /// 100 over 100 is not the same share. Ticks per row, every switch and every colour well
    /// preview on the drawing, a palette swatch keeps the box's opacity, Cancel restores the
    /// drawing, and Ok records one undoable edit.
    #[test]
    fn volume_profile_inputs_preview_cancel_and_commit_every_control() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let mut config = VolumeProfileConfig::new(24, 0.6406).unwrap();
        config.display = ProfileDisplay::UpDown;
        config.show_poc = false;
        config.show_rows = false;
        config.show_value_area_high = true;
        config.value_area_line_colors = [[1, 2, 3, 255], [3, 2, 1, 255]];
        config.value_area_colors = Some([[11, 12, 13, 255], [14, 15, 16, 255]]);
        config.poc_color = Some([21, 22, 23, 255]);
        config.values_color = Some([31, 32, 33, 255]);
        config.value_area_values_color = Some([51, 52, 53, 255]);
        config.box_color = Some([41, 42, 43, 15]);
        config.show_developing_value_area = true;
        config.developing_poc_color = [9, 8, 7, 255];
        config.developing_value_area_colors = [[4, 5, 6, 255], [6, 5, 4, 255]];
        let mut edited = config.with_row_ticks(Some(24)).unwrap();
        edited.candle_sides = true;
        edited.show_rows = true;
        edited.histogram_width = 45;
        edited.show_developing_poc = true;
        edited.show_poc = true;
        edited.show_value_area_high = false;
        edited.show_value_area_low = true;
        edited.show_values = true;
        edited.show_box = false;
        edited.value_area_colors = Some([[128, 25, 34, 255], [230, 81, 0, 255]]);
        edited.poc_color = Some([245, 127, 23, 255]);
        edited.value_area_line_colors = [[27, 94, 32, 255], [0, 51, 42, 255]];
        edited.values_color = Some([0, 96, 100, 255]);
        edited.value_area_values_color = Some([49, 27, 146, 255]);
        // A translucent colour is stored premultiplied, so its well and value round to it.
        let translucent = |r, g, b| egui::Color32::from_rgba_unmultiplied(r, g, b, 15);
        let [r, g, b, _] = translucent(41, 42, 43).to_srgba_unmultiplied();
        let box_well = format!("#{r:02X}{g:02X}{b:02X}");
        // A palette swatch keeps the box's opacity.
        edited.box_color = Some(translucent(12, 50, 153).to_srgba_unmultiplied());
        for tool in [Tool::FixedRangeVolumeProfile, Tool::AnchoredVolumeProfile] {
            let mut edited = edited;
            if tool == Tool::FixedRangeVolumeProfile {
                edited.placement = ProfilePlacement::Right;
            }
            let mut chart = crate::widget::test_frames::chart(&[90.0; 20], &[210.0; 20]);
            chart.set_instrument(Some(Instrument::new("TEST").with_tick_size(0.25)));
            let mut drawing = Drawing::new(7, tool);
            drawing.completed = true;
            drawing.chart_points = if tool == Tool::AnchoredVolumeProfile {
                vec![ChartPoint::new(2.0, 100.0)]
            } else {
                vec![ChartPoint::new(2.0, 100.0), ChartPoint::new(8.0, 200.0)]
            };
            drawing.volume_profile = Some(config);
            chart.drawings_mut().drawings.push(drawing);
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_accessibility_check(false)
                .allow_missing_glyphs()
                .build_ui_state(
                    |ui, (chart, dialog): &mut (Chart, DrawingPropertiesDialog)| {
                        dialog.show_and_apply(ui.ctx(), chart);
                    },
                    (chart, DrawingPropertiesDialog::new()),
                );
            let saved = |h: &Harness<'_, (Chart, DrawingPropertiesDialog)>| {
                h.state().0.drawings().drawings[0].volume_profile
            };
            // The grid can reach past the dialog's fold.
            let click =
                |h: &mut Harness<'_, (Chart, DrawingPropertiesDialog)>, role: Role, label: &str| {
                    h.get_by_role_and_label(role, label).scroll_to_me();
                    h.run();
                    h.get_by_role_and_label(role, label).click();
                    h.run();
                };
            for confirm in [false, true] {
                let (chart, dialog) = h.state_mut();
                dialog.open_for_chart(chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
                h.run();
                assert_eq!(saved(&h), Some(config), "{tool:?} opened");
                click(&mut h, Role::ComboBox, "Row layout");
                h.get_by_label("Ticks per row").click();
                h.run();
                for switch in [
                    "Executions by candle direction",
                    "Histogram",
                    "Developing POC",
                    "POC",
                    "VAH",
                    "VAL",
                    "Values",
                    "Box",
                ] {
                    click(&mut h, Role::CheckBox, switch);
                }
                if tool == Tool::FixedRangeVolumeProfile {
                    click(&mut h, Role::ComboBox, "Placement");
                    h.get_by_label("Right").click();
                    h.run();
                } else {
                    assert!(
                        h.query_by_role_and_label(Role::ComboBox, "Placement")
                            .is_none()
                    );
                }
                h.get_by_role_and_label(Role::SpinButton, "Width (%)")
                    .scroll_to_me();
                h.run();
                h.get_by_role_and_label(Role::SpinButton, "Width (%)")
                    .set_value_accesskit(45.0);
                h.run();
                for (well, swatch) in [
                    ("#0B0C0D", "#801922"),
                    ("#0E0F10", "#E65100"),
                    ("#151617", "#F57F17"),
                    ("#010203", "#1B5E20"),
                    ("#030201", "#00332A"),
                    ("#1F2021", "#006064"),
                    ("#333435", "#311B92"),
                    (box_well.as_str(), "#0C3299"),
                ] {
                    click(&mut h, Role::ColorWell, well);
                    click(&mut h, Role::ColorWell, swatch);
                }
                assert_eq!(saved(&h), Some(edited), "{tool:?} previewed");
                assert!(!h.state().0.can_undo());
                if confirm {
                    click(&mut h, Role::Button, "Ok");
                    assert_eq!(saved(&h), Some(edited), "{tool:?} applied");
                    assert!(h.state_mut().0.undo());
                } else {
                    h.state_mut().1.close();
                    h.run();
                }
                assert_eq!(saved(&h), Some(config), "{tool:?} restored");
                assert!(!h.state().0.can_undo());
            }
            // Volume Total hides Executions by candle direction while keeping its value; Delta shows it.
            {
                let (chart, dialog) = h.state_mut();
                chart.drawings_mut().drawings[0]
                    .volume_profile
                    .as_mut()
                    .unwrap()
                    .candle_sides = true;
                dialog.open_for_chart(chart, DrawingId(7));
                dialog.active_tab = PropertiesTab::Inputs;
            }
            h.run();
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Executions by candle direction")
                    .is_some()
            );
            click(&mut h, Role::ComboBox, "Volume");
            h.get_by_label("Total").click();
            h.run();
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Executions by candle direction")
                    .is_none()
            );
            assert!(saved(&h).unwrap().candle_sides);
            click(&mut h, Role::ComboBox, "Volume");
            h.get_by_label("Delta").click();
            h.run();
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Executions by candle direction")
                    .is_some()
            );
            assert!(saved(&h).unwrap().candle_sides);
            h.state_mut().1.close();
            h.run();
        }
    }
}
