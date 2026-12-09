//! Series settings dialog with sidebar navigation.

use crate::chart::series::{SeriesId, SeriesSettings};
use crate::config::ChartConfig;
use crate::localization as l10n;
use egui::{Context, Ui, Vec2};

use super::actions::SeriesSettingsAction;
use super::config::SeriesSettingsConfig;
use super::tabs::{AlertsTab, CanvasTab, ScalesTab, SeriesSettingsTab, StatusLineTab, SymbolTab};
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui_kit::dialog::DialogFooter;
use crate::ui_kit::ext::UiExt;
use crate::ui_kit::modal::Modal;
use crate::ui_kit::sidebar_layout::{SidebarLayout, SidebarTab};

/// Series settings dialog with sidebar layout
#[derive(Debug)]
pub struct SeriesSettingsDialog {
    /// Display and layout options for this component.
    pub config: SeriesSettingsConfig,
    /// Whether the dialog is currently visible.
    pub is_open: bool,
    /// Identifier of the series being edited, when open.
    pub series_id: Option<SeriesId>,
    /// Currently selected tab.
    pub active_tab: SeriesSettingsTab,
    /// Editable settings currently shown by the dialog.
    pub settings: SeriesSettings,
    /// Settings captured when the dialog opened.
    pub original_settings: SeriesSettings,
}

impl Default for SeriesSettingsDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl SeriesSettingsDialog {
    /// Create a [`SeriesSettingsDialog`] with default settings.
    pub fn new() -> Self {
        Self {
            config: SeriesSettingsConfig::default(),
            is_open: false,
            series_id: None,
            active_tab: SeriesSettingsTab::default(),
            settings: SeriesSettings::default(),
            original_settings: SeriesSettings::default(),
        }
    }

    /// Open the dialog with the supplied state.
    pub fn open(&mut self, id: SeriesId, settings: SeriesSettings) {
        self.is_open = true;
        self.series_id = Some(id);
        self.settings = settings.clone();
        self.original_settings = settings;
        self.active_tab = SeriesSettingsTab::default();
    }

    /// Close the dialog.
    pub fn close(&mut self) {
        self.is_open = false;
        self.series_id = None;
    }

    /// Show the dialog and return the requested action.
    pub fn show(&mut self, ctx: &Context) -> SeriesSettingsAction {
        if !self.is_open {
            return SeriesSettingsAction::None;
        }

        let mut action = SeriesSettingsAction::None;

        let object = match self.series_id {
            Some(SeriesId::MAIN) => l10n::text(ctx, "Main series"),
            Some(id) => l10n::format_text(ctx, "Series {number}", &[("number", id.0.to_string())]),
            None => l10n::text(ctx, "Series"),
        };
        let title = format!(
            "{object} · {}",
            l10n::text(ctx, self.settings.chart_type.name())
        );
        let mut open = true;
        Modal::new("series_settings", title)
            .width(self.config.width + 32.0)
            .height(self.config.height + 32.0)
            .show(ctx, &mut open, |ui| {
                action = self.render_contents(ui);
            });
        if !open {
            self.is_open = false;
            action = SeriesSettingsAction::Cancel;
        }

        action
    }

    fn render_contents(&mut self, ui: &mut Ui) -> SeriesSettingsAction {
        let mut action = SeriesSettingsAction::None;

        // Main content: sidebar + content area
        let sidebar_width = DESIGN_TOKENS.sizing.dialog.series_sidebar_width;
        let active_tab = self.active_tab;
        let active_tab_mut = &mut self.active_tab;
        let settings = &mut self.settings;

        // Reserve the footer before the sidebar layout consumes the remaining height.
        let body_height = (ui.available_height() - 64.0).max(0.0);
        ui.allocate_ui(Vec2::new(ui.available_width(), body_height), |ui| {
            SidebarLayout::new(sidebar_width.min(ui.available_width() * 0.4)).show(
                ui,
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("series_tabs")
                        .show(ui, |ui| {
                            ui.space_sm();
                            for tab in [
                                SeriesSettingsTab::Symbol,
                                SeriesSettingsTab::ScalesAndLines,
                                SeriesSettingsTab::Alerts,
                            ] {
                                if SidebarTab::new(tab.label(), *active_tab_mut == tab)
                                    .icon(tab.icon())
                                    .show(ui)
                                {
                                    *active_tab_mut = tab;
                                }
                            }
                        });
                },
                |ui| {
                    egui::ScrollArea::both()
                        .id_salt("series_content")
                        .show(ui, |ui| {
                            ui.space_md();
                            match active_tab {
                                SeriesSettingsTab::Symbol => SymbolTab::show(ui, settings),
                                SeriesSettingsTab::StatusLine => StatusLineTab::show(ui, settings),
                                SeriesSettingsTab::ScalesAndLines => ScalesTab::show(ui, settings),
                                SeriesSettingsTab::Canvas => CanvasTab::show(ui, settings),
                                SeriesSettingsTab::Alerts => AlertsTab::show(ui, settings),
                            }
                        });
                },
            );
        });

        // Footer
        let (ok, cancel) = DialogFooter::new("Ok")
            .secondary("Cancel")
            .show_with_left(ui, |ui| {
                if ui
                    .button(l10n::text(ui.ctx(), "Reset to defaults"))
                    .clicked()
                {
                    let theme = ui.active_theme();
                    self.settings = SeriesSettings {
                        chart_type: self.settings.chart_type,
                        bullish_color: theme.chart.candle_up,
                        bearish_color: theme.chart.candle_down,
                        chart_alert_color: self.settings.chart_alert_color,
                        price_line_source: Some(crate::model::PriceLineSource::default()),
                        ..Default::default()
                    };
                    // The theme does not change on Ok, so the chart will not follow it afterwards.
                    crate::widget::palette::follow_candle_colors(
                        &mut self.settings.chart_type_params.styles,
                        &[ChartConfig::default()],
                        &ChartConfig::default().with_theme(&theme),
                    );
                }
            });
        if ok && let Some(id) = self.series_id {
            action = SeriesSettingsAction::Apply(id, Box::new(self.settings.clone()));
            self.is_open = false;
        }
        if cancel {
            action = SeriesSettingsAction::Cancel;
            self.is_open = false;
        }

        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChartType;

    #[test]
    fn the_sidebar_paints_the_full_scales_and_lines_label() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};

        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            let mut dialog = SeriesSettingsDialog::new();
            dialog.open(SeriesId::MAIN, SeriesSettings::default());
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &theme);
                })
                .with_size(Vec2::new(1440.0, 900.0))
                .build_ui_state(
                    |ui, dialog: &mut SeriesSettingsDialog| {
                        dialog.show(ui.ctx());
                    },
                    dialog,
                );
            h.run();
            for selected in [false, true] {
                if selected {
                    h.get_by_role_and_label(Role::Tab, "Scales and lines")
                        .click();
                    h.run();
                }
                let label = h
                    .output()
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "Scales and lines" => {
                            Some((shape.clip_rect, text))
                        }
                        _ => None,
                    })
                    .expect("tab label is painted");
                assert!(!label.1.galley.elided, "selected: {selected}");
                assert!(label.0.contains_rect(egui::Rect::from_min_size(
                    label.1.pos,
                    label.1.galley.size()
                )));
            }
        }
    }

    #[test]
    fn accepting_preserves_candle_colours_and_reset_uses_the_active_theme() {
        for (_, theme) in crate::theme::presets() {
            for chart_type in [ChartType::Candles, ChartType::HlcArea] {
                for reset in [false, true] {
                    let ctx = Context::default();
                    crate::theme::apply_to_egui(&ctx, &theme);
                    let mut chart = crate::ChartBuilder::new().with_theme(theme.clone()).build();
                    chart.set_chart_type(chart_type);
                    chart.config_mut().bullish_color = egui::Color32::YELLOW;
                    chart.config_mut().bearish_wick_color = Some(egui::Color32::BLUE);
                    let original = chart.series_settings();
                    let mut dialog = SeriesSettingsDialog::new();
                    dialog.open(SeriesId::MAIN, original.clone());
                    let mut frame = |events, label: &str| {
                        let mut action = SeriesSettingsAction::None;
                        let output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    Vec2::new(1440.0, 900.0),
                                )),
                                events,
                                ..Default::default()
                            },
                            |ui| action = dialog.show(ui.ctx()),
                        );
                        let pos = output.shapes.iter().find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.pos + text.galley.size() / 2.0)
                            }
                            _ => None,
                        });
                        output.drop_without_applying_deltas();
                        (action, pos)
                    };
                    let mut click = |label: &str| {
                        frame(vec![], label);
                        let pos = frame(vec![], label).1.expect("footer control is visible");
                        frame(vec![egui::Event::PointerMoved(pos)], label);
                        let button = |pressed| egui::Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: Default::default(),
                        };
                        frame(vec![button(true)], label);
                        frame(vec![button(false)], label).0
                    };
                    if reset {
                        click("Reset to defaults");
                    }
                    let SeriesSettingsAction::Apply(_, settings) = click("Ok") else {
                        panic!("expected Apply")
                    };
                    chart.apply_series_settings(&settings);
                    let applied = chart.series_settings();
                    assert_eq!(
                        applied.bullish_color,
                        if reset {
                            theme.chart.candle_up
                        } else {
                            original.bullish_color
                        }
                    );
                    assert_eq!(
                        applied.bearish_color,
                        if reset {
                            theme.chart.candle_down
                        } else {
                            original.bearish_color
                        }
                    );
                    for (actual, expected) in [
                        (applied.bullish_border_color, original.bullish_border_color),
                        (applied.bearish_border_color, original.bearish_border_color),
                        (applied.bullish_wick_color, original.bullish_wick_color),
                        (applied.bearish_wick_color, original.bearish_wick_color),
                    ] {
                        assert_eq!(actual, if reset { None } else { expected });
                    }
                    let styles = &applied.chart_type_params.styles;
                    let [high_line, low_line, high_to_close_fill, close_to_low_fill] = if reset {
                        let (up, down) = (theme.chart.candle_up, theme.chart.candle_down);
                        let [r, g, b, _] = up.to_srgba_unmultiplied();
                        let [dr, dg, db, _] = down.to_srgba_unmultiplied();
                        [
                            up,
                            down,
                            egui::Color32::from_rgba_unmultiplied(r, g, b, 51),
                            egui::Color32::from_rgba_unmultiplied(dr, dg, db, 51),
                        ]
                    } else {
                        let style = &original.chart_type_params.styles.hlc_area;
                        [
                            style.high_line.color,
                            style.low_line.color,
                            style.high_to_close_fill,
                            style.close_to_low_fill,
                        ]
                    };
                    assert_eq!(styles.hlc_area.high_line.color, high_line);
                    assert_eq!(styles.hlc_area.low_line.color, low_line);
                    assert_eq!(styles.hlc_area.high_to_close_fill, high_to_close_fill);
                    assert_eq!(styles.hlc_area.close_to_low_fill, close_to_low_fill);
                    // Unedited column colours follow the theme at their 50% opacity.
                    let columns = if reset {
                        let [r, g, b, _] = theme.chart.candle_up.to_srgba_unmultiplied();
                        let [dr, dg, db, _] = theme.chart.candle_down.to_srgba_unmultiplied();
                        [
                            egui::Color32::from_rgba_unmultiplied(r, g, b, 128),
                            egui::Color32::from_rgba_unmultiplied(dr, dg, db, 128),
                        ]
                    } else {
                        let style = &original.chart_type_params.styles.columns;
                        [style.up_color, style.down_color]
                    };
                    assert_eq!(
                        [styles.columns.up_color, styles.columns.down_color],
                        columns
                    );
                    let volume = &original.chart_type_params.styles.volume_candles;
                    let (ups, downs) = if reset {
                        ([theme.chart.candle_up; 3], [theme.chart.candle_down; 3])
                    } else {
                        (
                            [volume.body_up, volume.border_up, volume.wick_up],
                            [volume.body_down, volume.border_down, volume.wick_down],
                        )
                    };
                    let volume = &styles.volume_candles;
                    assert_eq!([volume.body_up, volume.border_up, volume.wick_up], ups);
                    assert_eq!(
                        [volume.body_down, volume.border_down, volume.wick_down],
                        downs
                    );
                }
            }
        }
    }

    /// The candle bodies as (fill, border) and the wick colours of `chart` in painting order. Fills
    /// and strokes outside `known` belong to other shapes in the plot.
    fn painted_candles(
        chart: &mut crate::Chart,
        known: &[egui::Color32],
    ) -> (Vec<(egui::Color32, egui::Color32)>, Vec<egui::Color32>) {
        use crate::widget::test_frames::{frame, shapes};
        let ctx = Context::default();
        frame(&ctx, chart, 0.0, vec![]);
        let painted = shapes(&ctx, chart, 0.1, vec![]);
        let plot = chart.get_rendered_price_rect();
        let (mut bodies, mut wicks) = (Vec::new(), Vec::new());
        for shape in painted {
            match shape {
                egui::Shape::Rect(r)
                    if plot.contains(r.rect.center())
                        && (known.contains(&r.fill) || known.contains(&r.stroke.color)) =>
                {
                    bodies.push((r.fill, r.stroke.color));
                }
                egui::Shape::LineSegment { points, stroke }
                    if points[0].x == points[1].x && known.contains(&stroke.color) =>
                {
                    wicks.push(stroke.color);
                }
                _ => {}
            }
        }
        (bodies, wicks)
    }

    /// The accepted colours of a Heikin-Ashi series reach its candles and come back from
    /// `series_settings`; the chart keeps its candle colours for the other chart types. The bar
    /// (10, 18, 8, 14) has the transformed open (10 + 14) / 2 = 12 and close 50 / 4 = 12.5, so it
    /// rises and takes the rising colours.
    #[test]
    fn series_settings_colours_reach_heikin_candles() {
        use crate::model::{Bar, BarData};
        let mut chart = crate::Chart::new(BarData::from_bars(vec![Bar::new(
            chrono::DateTime::UNIX_EPOCH,
            10.0,
            18.0,
            8.0,
            14.0,
            0.0,
        )]));
        chart.config_mut().show_volume = false;
        chart.set_chart_type(ChartType::Heikin);
        let candle = chart.config().bullish_color;
        let body = egui::Color32::from_rgb(1, 100, 2);
        let border = egui::Color32::from_rgb(3, 4, 102);
        let wick = egui::Color32::from_rgb(105, 106, 6);
        let mut settings = chart.series_settings();
        settings.bullish_color = body;
        settings.bullish_border_color = Some(border);
        settings.bullish_wick_color = Some(wick);
        chart.apply_series_settings(&settings);
        assert_eq!(
            painted_candles(&mut chart, &[body, border, wick]),
            (vec![(body, border)], vec![wick, wick])
        );
        let read = chart.series_settings();
        assert_eq!(read.bullish_color, body);
        assert_eq!(read.bullish_border_color, Some(border));
        assert_eq!(read.bullish_wick_color, Some(wick));
        chart.set_chart_type(ChartType::Candles);
        assert_eq!(chart.series_settings().bullish_color, candle);
    }

    /// The accepted colours of a hollow or volume candles series reach its candles, a border or
    /// wick colour of `None` meaning the body colour. The first bar closes above its open and is
    /// outlined as a hollow candle and filled as a volume candle; the second closes below its open
    /// and is filled. An opaque border in the colour of its fill paints as the fill alone.
    #[test]
    fn series_settings_colours_reach_hollow_and_volume_candles() {
        use crate::model::{Bar, BarData};
        let time = chrono::DateTime::UNIX_EPOCH;
        let up = egui::Color32::from_rgb(1, 100, 2);
        let down = egui::Color32::from_rgb(101, 2, 3);
        let none = egui::Color32::TRANSPARENT;
        for (kind, bodies_expected) in [
            (ChartType::HollowCandles, [(none, up), (down, none)]),
            (ChartType::VolumeCandles, [(up, none), (down, none)]),
        ] {
            let mut chart = crate::Chart::new(BarData::from_bars(vec![
                Bar::new(time, 10.0, 18.0, 8.0, 14.0, 100.0),
                Bar::new(
                    time + chrono::Duration::days(1),
                    13.0,
                    17.0,
                    8.5,
                    11.0,
                    100.0,
                ),
            ]));
            chart.config_mut().show_volume = false;
            chart.set_chart_type(kind);
            let candle = chart.config().bullish_color;
            let mut settings = chart.series_settings();
            assert_eq!(settings.bullish_border_color, None);
            assert_eq!(settings.bearish_wick_color, None);
            settings.bullish_color = up;
            settings.bearish_color = down;
            chart.apply_series_settings(&settings);
            let (bodies, wicks) = painted_candles(&mut chart, &[up, down]);
            assert_eq!(bodies, bodies_expected, "{kind:?}");
            assert_eq!(wicks, [up, up, down, down], "{kind:?}");
            assert_eq!(chart.series_settings().bullish_color, up, "{kind:?}");
            chart.set_chart_type(ChartType::Candles);
            assert_eq!(chart.series_settings().bullish_color, candle, "{kind:?}");
        }
    }

    /// A chart of the closes 100, 102 and 101.5 with the colours `up` and `down` as its candle
    /// body colours and no last price line: one thin Kagi line from 100 to 102, or one column of
    /// Xs from 100 to 102. The second bar trades from 100 to 102, so Range colours do not rely
    /// on filling a price gap.
    fn price_based_chart(kind: ChartType, [up, down]: [egui::Color32; 2]) -> crate::Chart {
        use crate::model::{Bar, BarData};
        let time = chrono::DateTime::UNIX_EPOCH;
        let bars = [100.0, 102.0, 101.5]
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let open = if i == 1 { 100.0_f64 } else { c };
                Bar::new(
                    time + chrono::Duration::days(i as i64),
                    open,
                    c,
                    open.min(c),
                    c,
                    0.0,
                )
            })
            .collect();
        let mut chart = crate::Chart::new(BarData::from_bars(bars));
        chart.config_mut().show_volume = false;
        chart.config_mut().bullish_color = up;
        chart.config_mut().bearish_color = down;
        chart.set_chart_type(kind);
        // The last price line takes the colours too; only the elements are read.
        let style = chart
            .series_style_mut(crate::widget::SeriesId::MAIN)
            .unwrap();
        style.price_line_visible = false;
        chart
    }

    /// The colours of the strokes and filled rectangles `chart` paints in its plot, without
    /// repeats.
    fn painted_colours(chart: &mut crate::Chart) -> Vec<egui::Color32> {
        use crate::widget::test_frames::{frame, shapes};
        let ctx = Context::default();
        frame(&ctx, chart, 0.0, vec![]);
        let painted = shapes(&ctx, chart, 0.1, vec![]);
        let plot = chart.get_rendered_price_rect();
        let mut colors = Vec::new();
        for shape in painted {
            let color = match shape {
                egui::Shape::LineSegment { points, stroke } if plot.contains(points[0]) => {
                    stroke.color
                }
                egui::Shape::Rect(rect) if plot.contains(rect.rect.center()) => rect.fill,
                _ => continue,
            };
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        colors
    }

    /// Bars, Renko, Line Break, Kagi, Point and Figure and Range take their own colours and leave
    /// the candle colours alone, also when their type is chosen again. A layout or template saved
    /// before they had colours, with a former entry, without the entry or without chart type
    /// styles, draws them in its candle body colours, as it was drawn.
    #[test]
    fn series_settings_colours_reach_chart_types_with_own_colours() {
        let candles = [
            egui::Color32::from_rgb(8, 153, 129),
            egui::Color32::from_rgb(242, 54, 69),
        ];
        let own = [
            egui::Color32::from_rgb(1, 2, 3),
            egui::Color32::from_rgb(4, 5, 6),
        ];
        let saved = [
            egui::Color32::from_rgb(1, 100, 2),
            egui::Color32::from_rgb(101, 2, 3),
        ];
        // The thin Kagi line takes the falling colour; every other type's elements rise.
        for (kind, side, key, former) in [
            (
                ChartType::Kagi,
                1,
                "kagi",
                Some(r#"{"thick_width":2.5,"thin_width":1.5}"#),
            ),
            (ChartType::PointAndFigure, 0, "point_figure", None),
            (ChartType::Range, 0, "range", None),
            (
                ChartType::Bars,
                0,
                "bars",
                Some(r#"{"open_visible":true,"thin_bars":true,"color_by_previous_close":false}"#),
            ),
            (
                ChartType::Renko,
                0,
                "renko",
                Some(
                    r#"{"border_visible":true,"border_up":null,"border_down":null,"wick_up":null,"wick_down":null}"#,
                ),
            ),
            (
                ChartType::LineBreak,
                0,
                "line_break",
                Some(r#"{"border_visible":true,"border_up":null,"border_down":null}"#),
            ),
        ] {
            let mut chart = price_based_chart(kind, candles);
            let mut settings = chart.series_settings();
            let styles = &mut settings.chart_type_params.styles;
            [styles.kagi.up_color, styles.kagi.down_color] = own;
            [styles.point_figure.up_color, styles.point_figure.down_color] = own;
            [styles.range.up_color, styles.range.down_color] = own;
            [styles.bars.up_color, styles.bars.down_color] = own;
            [styles.renko.up_color, styles.renko.down_color] = own;
            [styles.line_break.up_color, styles.line_break.down_color] = own;
            chart.apply_series_settings(&settings);
            assert!(painted_colours(&mut chart).contains(&own[side]), "{kind:?}");
            chart.set_chart_type(ChartType::Candles);
            let config = chart.config();
            assert_eq!([config.bullish_color, config.bearish_color], candles);
            let (bodies, _) = painted_candles(&mut chart, &own);
            assert!(bodies.is_empty(), "{kind:?}: {bodies:?}");
            chart.set_chart_type(kind);
            assert!(painted_colours(&mut chart).contains(&own[side]), "{kind:?}");

            if kind == ChartType::Range {
                continue;
            }

            let former = former.map(|raw| serde_json::from_str::<serde_json::Value>(raw).unwrap());
            for variant in ["former_entry", "no_entry", "no_styles"] {
                if variant == "former_entry" && former.is_none() {
                    continue;
                }
                let strip = |params: &mut serde_json::Value| match variant {
                    "former_entry" => params["styles"][key] = former.clone().unwrap(),
                    "no_entry" => {
                        params["styles"].as_object_mut().unwrap().remove(key);
                    }
                    _ => {
                        params.as_object_mut().unwrap().remove("styles");
                    }
                };
                for template in [false, true] {
                    let saved_chart = price_based_chart(kind, saved);
                    let mut restored = price_based_chart(kind, candles);
                    if template {
                        let state =
                            crate::widget::settings::ChartSettingsState::from_chart(&saved_chart);
                        let mut json = serde_json::to_value(state).unwrap();
                        strip(&mut json["chart_type_params"]);
                        let state: crate::widget::settings::ChartSettingsState =
                            serde_json::from_value(json).unwrap();
                        state.apply_to_chart(&mut restored).unwrap();
                    } else {
                        let snapshot = saved_chart.snapshot().unwrap();
                        let mut json = serde_json::to_value(snapshot).unwrap();
                        for pointer in ["/chart_type_params", "/settings/chart_type_params"] {
                            strip(json.pointer_mut(pointer).unwrap());
                        }
                        let snapshot: crate::widget::ChartSnapshot =
                            serde_json::from_value(json).unwrap();
                        restored.restore(&snapshot).unwrap();
                    }
                    let painted = painted_colours(&mut restored);
                    assert!(
                        painted.contains(&saved[side]),
                        "{kind:?} {variant} template={template}: {painted:?}"
                    );
                }
            }
        }
    }

    /// With the default range of 1, a bar trading from 100 to 102 completes the rising bars 100 to
    /// 101 and 101 to 102, and 101.5 reaches neither 103 nor 101: the bar from 102 falling to
    /// 101.5 is in progress and takes the light red forming colour of new charts. New charts
    /// draw thin OHLC bars; older styles keep their blocks and candle colours. A layout or
    /// template saved before the forming bar colours, with its Range entry as then saved, without
    /// one, or without chart type styles, draws it in its falling body colour, as it was drawn.
    /// A gap from 100 to 103.5 keeps all four filled elements and their study inputs on restore;
    /// a new chart with Phantom bars off omits the two elements inside the gap.
    #[test]
    fn range_bar_in_progress_keeps_the_look_of_layouts_saved_before_its_colours() {
        let candles = [
            egui::Color32::from_rgb(8, 153, 129),
            egui::Color32::from_rgb(242, 54, 69),
        ];
        let saved = [
            egui::Color32::from_rgb(1, 100, 2),
            egui::Color32::from_rgb(101, 2, 3),
        ];
        let fills = |chart: &mut crate::Chart, known: &[egui::Color32]| {
            let (bodies, _) = painted_candles(chart, known);
            bodies.into_iter().map(|(fill, _)| fill).collect::<Vec<_>>()
        };
        let make_chart = |gapped, colors| {
            let mut chart = price_based_chart(ChartType::Range, colors);
            if gapped {
                chart.set_data(
                    SeriesId::MAIN,
                    [100.0, 103.5]
                        .into_iter()
                        .enumerate()
                        .map(|(i, price)| {
                            crate::model::Bar::new(
                                chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(i as i64),
                                price,
                                price,
                                price,
                                price,
                                0.0,
                            )
                        })
                        .collect(),
                );
            }
            chart
        };
        let elements = |chart: &crate::Chart| {
            chart
                .state
                .shown()
                .iter()
                .map(|bar| (bar.open, bar.high, bar.low, bar.close))
                .collect::<Vec<_>>()
        };
        let forming_down = egui::Color32::from_rgb(245, 166, 174);
        let mut chart = price_based_chart(ChartType::Range, candles);
        let known = [candles[0], candles[1], forming_down];
        assert!(
            fills(&mut chart, &known).is_empty(),
            "new charts draw thin OHLC bars"
        );
        let strokes = painted_colours(&mut chart);
        assert!(strokes.contains(&crate::model::RangeStyle::default().up_color));
        assert!(strokes.contains(&forming_down));

        let mut new_gap = make_chart(true, candles);
        fills(&mut new_gap, &known);
        assert_eq!(
            elements(&new_gap),
            [(100.0, 101.0, 100.0, 101.0), (103.5, 103.5, 103.5, 103.5)]
        );
        let snapshot = serde_json::to_string(&new_gap.snapshot().unwrap()).unwrap();
        new_gap
            .restore(&serde_json::from_str(&snapshot).unwrap())
            .unwrap();
        fills(&mut new_gap, &known);
        assert_eq!(
            elements(&new_gap).len(),
            2,
            "new off setting survives a save"
        );

        let former: serde_json::Value =
            serde_json::from_str(r#"{"thin_bars":false,"phantom_bars":false}"#).unwrap();
        for (gapped, what) in [false, true]
            .into_iter()
            .flat_map(|gapped| ["range", "no range", "no styles"].map(|what| (gapped, what)))
        {
            // The chart type parameters as such a document holds them.
            let strip = |params: &mut serde_json::Value| {
                let params = params.as_object_mut().unwrap();
                if what == "no styles" {
                    params.remove("styles").unwrap();
                    return;
                }
                let styles = params["styles"].as_object_mut().unwrap();
                if what == "range" {
                    styles.insert("range".to_owned(), former.clone());
                } else {
                    styles.remove("range").unwrap();
                }
            };
            for template in [false, true] {
                #[allow(unused_mut)]
                let mut saved_chart = make_chart(gapped, saved);
                let mut restored = make_chart(gapped, candles);
                #[cfg(feature = "studies")]
                {
                    saved_chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
                    if template {
                        restored.add_indicator(Box::new(crate::studies::SMA::new(2)));
                    }
                }
                if template {
                    let state =
                        crate::widget::settings::ChartSettingsState::from_chart(&saved_chart);
                    let mut json = serde_json::to_value(state).unwrap();
                    strip(&mut json["chart_type_params"]);
                    let state: crate::widget::settings::ChartSettingsState =
                        serde_json::from_value(json).unwrap();
                    let state: crate::widget::settings::ChartSettingsState =
                        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
                    state.apply_to_chart(&mut restored).unwrap();
                } else {
                    let snapshot = saved_chart.snapshot().unwrap();
                    let mut json = serde_json::to_value(snapshot).unwrap();
                    for params in ["/chart_type_params", "/settings/chart_type_params"] {
                        strip(json.pointer_mut(params).unwrap());
                    }
                    let snapshot: crate::widget::ChartSnapshot =
                        serde_json::from_value(json).unwrap();
                    let snapshot: crate::widget::ChartSnapshot =
                        serde_json::from_value(serde_json::to_value(snapshot).unwrap()).unwrap();
                    restored.restore(&snapshot).unwrap();
                }
                let painted = fills(&mut restored, &saved);
                let expected = if gapped {
                    vec![
                        (100.0, 101.0, 100.0, 101.0),
                        (101.0, 102.0, 101.0, 102.0),
                        (102.0, 103.0, 102.0, 103.0),
                        (103.0, 103.5, 103.0, 103.5),
                    ]
                } else {
                    vec![
                        (100.0, 101.0, 100.0, 101.0),
                        (101.0, 102.0, 101.0, 102.0),
                        (102.0, 102.0, 101.5, 101.5),
                    ]
                };
                assert_eq!(elements(&restored), expected, "{what}, template {template}");
                assert_eq!(
                    painted,
                    if gapped {
                        vec![saved[0]; 4]
                    } else {
                        vec![saved[0], saved[0], saved[1]]
                    },
                    "{what}, template {template}"
                );
                #[cfg(feature = "studies")]
                {
                    let ctx = Context::default();
                    for time in [0.0, 0.1, 0.15] {
                        crate::widget::test_frames::frame(&ctx, &mut restored, time, vec![]);
                    }
                    let values: Vec<_> = (0..expected.len())
                        .map(|at| {
                            restored
                                .study_values_at(at)
                                .into_iter()
                                .find(|row| row.study == "SMA")
                                .unwrap()
                                .value
                        })
                        .collect();
                    assert_eq!(
                        values,
                        if gapped {
                            vec![None, Some(101.5), Some(102.5), Some(103.25)]
                        } else {
                            vec![None, Some(101.5), Some(101.75)]
                        },
                        "{what}, template {template}"
                    );
                }
            }
        }
    }

    /// The Symbol tab of Range, Bars, Renko, Line Break and Candles charts edits each type's own
    /// and forming colours in the draft, and of Kagi and Point and Figure charts their forming
    /// colours. Ok applies each colour, paints with it where the fixture
    /// shows that element and leaves the candle and completed colours alone.
    #[test]
    fn own_colour_wells_apply_on_ok_and_leave_the_candles() {
        use crate::model::ChartTypeStyles;
        use egui::Color32;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let picked = Color32::from_rgb(49, 27, 146);
        let four_seeded = vec![
            Color32::from_rgb(10, 20, 30),
            Color32::from_rgb(40, 50, 60),
            Color32::from_rgb(70, 80, 90),
            Color32::from_rgb(100, 110, 120),
        ];
        let pair_seeded = vec![Color32::from_rgb(10, 20, 30), Color32::from_rgb(40, 50, 60)];
        type Row = (
            ChartType,
            Vec<Color32>,
            &'static [&'static str],
            fn(&ChartTypeStyles) -> Vec<Color32>,
            fn(&mut ChartTypeStyles, &[Color32]),
            &'static [usize],
        );
        let rows: [Row; 8] = [
            (
                ChartType::Kagi,
                pair_seeded.clone(),
                &["#0A141E", "#28323C"],
                |styles| vec![styles.kagi.forming_up, styles.kagi.forming_down],
                |styles, values| {
                    [styles.kagi.forming_up, styles.kagi.forming_down] = [values[0], values[1]];
                },
                &[],
            ),
            (
                ChartType::PointAndFigure,
                pair_seeded.clone(),
                &["#0A141E", "#28323C"],
                |styles| {
                    let style = &styles.point_figure;
                    vec![style.forming_up, style.forming_down]
                },
                |styles, values| {
                    let style = &mut styles.point_figure;
                    [style.forming_up, style.forming_down] = [values[0], values[1]];
                },
                &[],
            ),
            (
                ChartType::Range,
                four_seeded.clone(),
                &["#0A141E", "#28323C", "#46505A", "#646E78"],
                |styles| {
                    let style = &styles.range;
                    vec![
                        style.up_color,
                        style.down_color,
                        style.forming_up,
                        style.forming_down,
                    ]
                },
                |styles, values| {
                    let style = &mut styles.range;
                    [
                        style.up_color,
                        style.down_color,
                        style.forming_up,
                        style.forming_down,
                    ] = [values[0], values[1], values[2], values[3]];
                },
                &[0, 3],
            ),
            (
                ChartType::Bars,
                pair_seeded.clone(),
                &["#0A141E", "#28323C"],
                |styles| vec![styles.bars.up_color, styles.bars.down_color],
                |styles, values| {
                    [styles.bars.up_color, styles.bars.down_color] = [values[0], values[1]];
                },
                &[0],
            ),
            (
                ChartType::Renko,
                pair_seeded.clone(),
                &["#0A141E", "#28323C"],
                |styles| vec![styles.renko.up_color, styles.renko.down_color],
                |styles, values| {
                    [styles.renko.up_color, styles.renko.down_color] = [values[0], values[1]];
                },
                &[0],
            ),
            (
                ChartType::LineBreak,
                pair_seeded,
                &["#0A141E", "#28323C"],
                |styles| vec![styles.line_break.up_color, styles.line_break.down_color],
                |styles, values| {
                    [styles.line_break.up_color, styles.line_break.down_color] =
                        [values[0], values[1]];
                },
                &[0],
            ),
            (
                ChartType::LineBreak,
                four_seeded.clone(),
                &["#0A141E", "#28323C", "#46505A", "#646E78"],
                |styles| {
                    let style = &styles.line_break;
                    vec![
                        style.forming_up,
                        style.forming_down,
                        style.forming_border_up,
                        style.forming_border_down,
                    ]
                },
                |styles, values| {
                    let style = &mut styles.line_break;
                    [
                        style.forming_up,
                        style.forming_down,
                        style.forming_border_up,
                        style.forming_border_down,
                    ] = [values[0], values[1], values[2], values[3]];
                },
                &[],
            ),
            (
                ChartType::Candles,
                four_seeded,
                &["#0A141E", "#28323C", "#46505A", "#646E78"],
                |styles| {
                    let style = &styles.candles;
                    vec![
                        style.forming_up,
                        style.forming_down,
                        style.forming_border_up,
                        style.forming_border_down,
                    ]
                },
                |styles, values| {
                    let style = &mut styles.candles;
                    [
                        style.forming_up,
                        style.forming_down,
                        style.forming_border_up,
                        style.forming_border_down,
                    ] = [values[0], values[1], values[2], values[3]];
                },
                &[],
            ),
        ];
        for (kind, seeded, wells, read, write, painted_indices) in rows {
            for (index, &well) in wells.iter().enumerate() {
                let mut expected = seeded.clone();
                expected[index] = picked;
                let mut chart = price_based_chart(kind, [Color32::GREEN, Color32::RED]);
                let mut params = chart.chart_type_params().clone();
                write(&mut params.styles, &seeded);
                chart.set_chart_type_params(params);
                let mut dialog = SeriesSettingsDialog::new();
                dialog.open(SeriesId::MAIN, chart.series_settings());
                let mut harness = Harness::builder()
                    .with_context_setup(|ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &crate::theme::Theme::dark());
                    })
                    .with_size(Vec2::new(1440.0, 900.0))
                    .build_ui_state(
                        |ui, (dialog, chart): &mut (SeriesSettingsDialog, crate::Chart)| {
                            if let SeriesSettingsAction::Apply(_, settings) = dialog.show(ui.ctx())
                            {
                                chart.apply_series_settings(&settings);
                            }
                        },
                        (dialog, chart),
                    );
                harness.run();
                if kind == ChartType::Bars {
                    assert!(harness.query_by_label("Border").is_none());
                    assert!(harness.query_by_label("Wick").is_none());
                }
                // Renko and Line Break Border/Wick wells repeat the rising hex; the own well comes first.
                harness
                    .get_all_by_role_and_label(Role::ColorWell, well)
                    .next()
                    .unwrap_or_else(|| panic!("{kind:?}: seeded well {well} not found"))
                    .scroll_to_me();
                harness.run();
                harness
                    .get_all_by_role_and_label(Role::ColorWell, well)
                    .next()
                    .unwrap()
                    .click();
                harness.run();
                harness
                    .get_by_role_and_label(Role::ColorWell, "#311B92")
                    .click();
                harness.run();
                assert_eq!(
                    read(&harness.state().1.chart_type_params().styles),
                    seeded,
                    "{kind:?} {well}: draft only"
                );
                harness.get_by_label("Ok").click();
                harness.run();
                let chart = &mut harness.state_mut().1;
                assert_eq!(
                    read(&chart.chart_type_params().styles),
                    expected,
                    "{kind:?} {well}"
                );
                assert_eq!(
                    [chart.config().bullish_color, chart.config().bearish_color],
                    [Color32::GREEN, Color32::RED],
                    "{kind:?} {well}: candles unchanged"
                );
                if kind == ChartType::LineBreak {
                    let style = &chart.chart_type_params().styles.line_break;
                    assert_eq!(
                        [style.border_up, style.border_down],
                        [None, None],
                        "{kind:?} {well}: borders unchanged"
                    );
                }
                let painted = painted_colours(chart);
                for &painted_index in painted_indices {
                    assert!(
                        painted.contains(&expected[painted_index]),
                        "{kind:?} {well}: painted {painted_index}"
                    );
                }
            }
        }
    }

    /// A saved block style stays until Thin bars changes: once draws thin OHLC bars, twice bold.
    /// Only a Phantom bars edit ends the saved gap construction, including an on then off edit.
    #[test]
    fn range_thin_bars_switch_ends_the_saved_block_look() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        for (label, clicks, expected) in [
            ("Thin bars", 0, (false, true, false, true)),
            ("Thin bars", 1, (true, false, false, true)),
            ("Thin bars", 2, (false, false, false, true)),
            ("Phantom bars", 1, (false, true, true, false)),
            ("Phantom bars", 2, (false, true, false, false)),
        ] {
            let mut chart =
                price_based_chart(ChartType::Range, [egui::Color32::GREEN, egui::Color32::RED]);
            let mut params = chart.chart_type_params().clone();
            params.styles.range =
                serde_json::from_str(r#"{"thin_bars":false,"phantom_bars":false}"#).unwrap();
            chart.set_chart_type_params(params);
            let mut dialog = SeriesSettingsDialog::new();
            dialog.open(SeriesId::MAIN, chart.series_settings());
            let mut h = Harness::builder()
                .with_size(Vec2::new(1440.0, 900.0))
                .with_context_setup(|ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &crate::theme::Theme::dark());
                })
                .build_ui_state(
                    |ui, (dialog, chart): &mut (SeriesSettingsDialog, crate::Chart)| {
                        if let SeriesSettingsAction::Apply(_, settings) = dialog.show(ui.ctx()) {
                            chart.apply_series_settings(&settings);
                        }
                    },
                    (dialog, chart),
                );
            h.run();
            for _ in 0..clicks {
                h.get_by_role_and_label(Role::CheckBox, label).click();
                h.run();
            }
            h.get_by_label("Ok").click();
            h.run();
            let style = &h.state().1.chart_type_params().styles.range;
            assert_eq!(
                (
                    style.thin_bars,
                    style.blocks,
                    style.phantom_bars,
                    style.legacy_gap_bars
                ),
                expected,
                "{label}, {clicks} changes"
            );
            let read: crate::model::RangeStyle =
                serde_json::from_value(serde_json::to_value(style).unwrap()).unwrap();
            assert_eq!(&read, style, "the accepted choice survives a save");
        }
    }

    /// Every setting of the price-based chart types accepted in the dialog comes back from a
    /// saved layout.
    #[test]
    fn price_based_settings_survive_a_layout() {
        let color = |v: u8| Some(egui::Color32::from_rgb(v, 2 * v, 3 * v));
        let mut chart = price_based_chart(ChartType::Renko, [egui::Color32::GREEN; 2]);
        let mut settings = chart.series_settings();
        let params = &mut settings.chart_type_params;
        params.pnf_one_step_back = true;
        params.renko_real_price = false;
        params.kagi_real_price = false;
        params.line_break_real_price = false;
        params.pnf_real_price = false;
        let styles = &mut params.styles;
        [styles.kagi.up_color, styles.kagi.down_color] = [color(10), color(11)].map(Option::unwrap);
        let point_figure = [color(12), color(13)].map(Option::unwrap);
        [styles.point_figure.up_color, styles.point_figure.down_color] = point_figure;
        styles.range.thin_bars = false;
        styles.range.blocks = false;
        [styles.range.up_color, styles.range.down_color] =
            [color(22), color(23)].map(Option::unwrap);
        styles.range.phantom_bars = true;
        [styles.range.forming_up, styles.range.forming_down] =
            [color(20), color(21)].map(Option::unwrap);
        [styles.bars.up_color, styles.bars.down_color] = [color(28), color(29)].map(Option::unwrap);
        styles.renko = crate::model::RenkoStyle {
            up_color: color(24).unwrap(),
            down_color: color(25).unwrap(),
            border_visible: false,
            border_up: color(14),
            border_down: color(15),
            wick_up: color(16),
            wick_down: color(17),
        };
        styles.line_break = crate::model::LineBreakStyle {
            up_color: color(26).unwrap(),
            down_color: color(27).unwrap(),
            border_visible: false,
            border_up: color(18),
            border_down: color(19),
            forming_up: color(30).unwrap(),
            forming_down: color(31).unwrap(),
            forming_border_up: color(32).unwrap(),
            forming_border_down: color(33).unwrap(),
        };
        [
            styles.candles.forming_up,
            styles.candles.forming_down,
            styles.candles.forming_border_up,
            styles.candles.forming_border_down,
        ] = [color(34), color(35), color(36), color(37)].map(Option::unwrap);
        chart.apply_series_settings(&settings);
        let json = serde_json::to_string(&chart.snapshot().unwrap()).unwrap();
        let mut restored = price_based_chart(ChartType::Candles, [egui::Color32::RED; 2]);
        restored
            .restore(&serde_json::from_str(&json).unwrap())
            .unwrap();
        assert_eq!(restored.chart_type_params(), &settings.chart_type_params);
    }

    /// Each placement, width, values and box control of the session profile edits only the draft:
    /// Cancel drops the edit, and Ok applies it as one undoable step.
    #[test]
    fn session_profile_layout_controls_apply_on_ok_only_and_undo() {
        use egui::Color32;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        let picked =
            serde_json::to_value(Color32::from_rgba_unmultiplied(49, 27, 146, 128)).unwrap();
        // Colour wells are found by their seeded colour, so their label is unused.
        let cases = [
            ("Placement", Role::ComboBox, "right_aligned", json!(true)),
            ("Width", Role::SpinButton, "width", json!(0.99)),
            ("Volume values", Role::CheckBox, "values", json!(true)),
            ("", Role::ColorWell, "values_color", picked.clone()),
            ("Session box", Role::CheckBox, "session_box", json!(false)),
            ("", Role::ColorWell, "session_box_color", picked),
        ];
        for (label, role, field, value) in cases {
            for accept in [false, true] {
                let mut chart = crate::ChartBuilder::new().build();
                chart.set_chart_type(ChartType::SessionVolumeProfile);
                // Theme colours can repeat across rows; seeded ones label each well apart.
                let mut params = chart.chart_type_params().clone();
                params.profile.values_color =
                    Some(Color32::from_rgba_unmultiplied(10, 20, 30, 128));
                params.profile.session_box_color =
                    Some(Color32::from_rgba_unmultiplied(40, 50, 60, 128));
                chart.set_chart_type_params(params);
                let seeded = chart.trade_profile_settings().clone();
                let saved = serde_json::to_value(&seeded).unwrap();
                let mut expected = saved.clone();
                expected[field] = value.clone();
                let label = if role == Role::ColorWell {
                    let color: Color32 = serde_json::from_value(saved[field].clone()).unwrap();
                    let [r, g, b, _] = color.to_srgba_unmultiplied();
                    format!("#{r:02X}{g:02X}{b:02X}")
                } else {
                    label.to_owned()
                };
                let mut dialog = SeriesSettingsDialog::new();
                dialog.open(SeriesId::MAIN, chart.series_settings());
                let mut harness = Harness::builder()
                    .with_context_setup(|ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &crate::theme::Theme::dark());
                    })
                    .with_size(Vec2::new(1440.0, 900.0))
                    .build_ui_state(
                        |ui, (dialog, chart): &mut (SeriesSettingsDialog, crate::Chart)| {
                            if let SeriesSettingsAction::Apply(_, settings) = dialog.show(ui.ctx())
                            {
                                chart.user_action(|c| c.apply_series_settings(&settings));
                            }
                        },
                        (dialog, chart),
                    );
                harness.run();
                // The profile section is taller than the dialog.
                harness.get_by_role_and_label(role, &label).scroll_to_me();
                harness.run();
                let control = harness.get_by_role_and_label(role, &label);
                match role {
                    Role::SpinButton => control.decrement_accesskit(),
                    _ => control.click(),
                }
                harness.run();
                match role {
                    Role::ComboBox => harness.get_by_label("Right").click(),
                    Role::ColorWell => harness
                        .get_by_role_and_label(Role::ColorWell, "#311B92")
                        .click(),
                    _ => {}
                }
                harness.run();
                assert_eq!(
                    harness.state().1.trade_profile_settings(),
                    &seeded,
                    "{field}: draft only"
                );
                harness
                    .get_by_label(if accept { "Ok" } else { "Cancel" })
                    .click();
                harness.run();
                let chart = &mut harness.state_mut().1;
                let current = |chart: &crate::Chart| {
                    serde_json::to_value(chart.trade_profile_settings()).unwrap()
                };
                if accept {
                    assert_eq!(current(chart), expected, "{field}");
                    assert!(chart.undo(), "{field}");
                    assert_eq!(current(chart), saved, "{field}");
                    assert!(chart.redo(), "{field}");
                    assert_eq!(current(chart), expected, "{field}");
                } else {
                    assert_eq!(current(chart), saved, "{field}");
                }
            }
        }
    }

    /// Custom windows use host labels, edit a draft, cap the list at five and apply as one history step.
    #[test]
    fn session_profile_custom_sessions_apply_on_ok_only_and_undo() {
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        for accept in [false, true] {
            let mut chart = crate::ChartBuilder::new().build();
            chart.set_chart_type(ChartType::SessionVolumeProfile);
            let seeded = chart.trade_profile_settings().clone();
            let mut dialog = SeriesSettingsDialog::new();
            dialog.open(SeriesId::MAIN, chart.series_settings());
            let mut h = Harness::builder()
                .with_size(Vec2::new(1440.0, 900.0))
                .with_context_setup(|ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &crate::theme::Theme::dark());
                    crate::localization::set_translator(ctx, |english| {
                        matches!(
                            english,
                            "Session start"
                                | "Session end"
                                | "Session zone"
                                | "Session {0} start"
                                | "Session {0} end"
                                | "Session {0} zone"
                                | "Remove session {0}"
                                | "Add session"
                                | "Overlapping hours"
                                | "Own profile"
                                | "In both sessions"
                                | "Clip to trading hours"
                        )
                        .then(|| format!("Translated: {english}"))
                    });
                })
                .build_ui_state(
                    |ui, (dialog, chart): &mut (SeriesSettingsDialog, crate::Chart)| {
                        if let SeriesSettingsAction::Apply(_, settings) = dialog.show(ui.ctx()) {
                            chart.user_action(|c| c.apply_series_settings(&settings));
                        }
                    },
                    (dialog, chart),
                );
            h.run();
            h.get_by_role_and_label(Role::ComboBox, "Session")
                .scroll_to_me();
            h.run();
            h.get_by_role_and_label(Role::ComboBox, "Session").click();
            h.run();
            h.get_by_label("Custom").click();
            h.run();
            for label in ["Translated: Session start", "Translated: Session end"] {
                assert!(
                    h.get_all_by_role_and_label(Role::SpinButton, label)
                        .next()
                        .is_some()
                );
            }
            h.get_by_role_and_label(Role::ComboBox, "Translated: Session zone");
            h.get_by_label("Translated: Add session").scroll_to_me();
            h.run();
            h.get_by_label("Translated: Add session").click();
            h.run();
            assert!(
                h.get_all_by_role_and_label(Role::SpinButton, "Translated: Session 2 end")
                    .next()
                    .is_some()
            );
            h.get_by_role_and_label(Role::ComboBox, "Translated: Session 2 zone");
            h.get_all_by_role_and_label(Role::SpinButton, "Translated: Session 2 start")
                .next()
                .unwrap()
                .scroll_to_me();
            h.run();
            for _ in 0..12 {
                h.get_all_by_role_and_label(Role::SpinButton, "Translated: Session 2 start")
                    .next()
                    .unwrap()
                    .increment_accesskit();
                h.run();
            }
            h.get_by_role_and_label(Role::ComboBox, "Translated: Overlapping hours")
                .scroll_to_me();
            h.run();
            h.get_by_role_and_label(Role::ComboBox, "Translated: Overlapping hours")
                .click();
            h.run();
            h.get_by_label("Translated: Own profile");
            h.get_by_label("Translated: In both sessions").click();
            h.run();
            h.get_by_label("Translated: Clip to trading hours")
                .scroll_to_me();
            h.run();
            h.get_by_label("Translated: Clip to trading hours").click();
            h.run();
            h.get_by_label("Translated: Remove session 2")
                .scroll_to_me();
            h.run();
            h.get_by_label("Translated: Remove session 2").click();
            h.run();
            h.get_by_label("Translated: Add session").click();
            h.run();
            assert_eq!(h.state().1.trade_profile_settings(), &seeded);
            // Adding reaches five, then stops. Removing the extra three returns to two.
            for _ in 0..3 {
                h.get_by_label("Translated: Add session").scroll_to_me();
                h.run();
                h.get_by_label("Translated: Add session").click();
                h.run();
            }
            h.get_by_label("Translated: Add session").scroll_to_me();
            h.run();
            assert!(
                h.get_by_label("Translated: Add session")
                    .accesskit_node()
                    .is_disabled()
            );
            for n in (3..=5).rev() {
                let label = format!("Translated: Remove session {n}");
                h.get_by_label(&label).scroll_to_me();
                h.run();
                h.get_by_label(&label).click();
                h.run();
            }
            h.get_by_label(if accept { "Ok" } else { "Cancel" }).click();
            h.run();
            let chart = &mut h.state_mut().1;
            if accept {
                let applied = chart.trade_profile_settings().clone();
                let saved = serde_json::to_value(&applied.session).unwrap();
                assert_eq!(
                    saved,
                    serde_json::json!({"Custom": {
                        "sessions": [
                            {"start":"00:00:00", "end":"00:00:00", "zone":null},
                            {"start":"00:00:00", "end":"00:00:00", "zone":null}
                        ], "overlap":"InBoth", "trading_hours_only":true
                    }})
                );
                assert!(chart.undo());
                assert_eq!(chart.trade_profile_settings(), &seeded);
                assert!(chart.redo());
                assert_eq!(chart.trade_profile_settings(), &applied);
            } else {
                assert_eq!(chart.trade_profile_settings(), &seeded);
            }
        }
    }

    /// The TPO chart type's Hours row edits a draft of its one-day profiles' hours: Ok applies
    /// it as one undoable step, writing the choice and turning the legacy Split extended hours
    /// off, Cancel drops it, a chart saved with that flag opens on Each segment of the day, and
    /// week or two-day profiles, which keep the chart's hours, offer no Hours row.
    #[test]
    fn tpo_hours_apply_on_ok_only_and_undo() {
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let none = serde_json::json!({});
        // (settings before the dialog opens, choices picked, `tpo_session` after Ok)
        let rows = [
            (
                none.clone(),
                &["Pre-market only"][..],
                serde_json::json!("PreMarket"),
            ),
            (
                serde_json::json!({"tpo_split_sessions": true}),
                &["Regular hours"][..],
                serde_json::json!("Regular"),
            ),
            (
                none.clone(),
                &["Custom", "Add session"][..],
                serde_json::json!({"Custom": {"sessions": [
                    {"start": "00:00:00", "end": "00:00:00", "zone": null},
                    {"start": "00:00:00", "end": "00:00:00", "zone": null}
                ], "overlap": "OwnProfile", "trading_hours_only": false}}),
            ),
            (
                serde_json::json!({"tpo_profile_period": "Week"}),
                &[][..],
                serde_json::Value::Null,
            ),
            (
                serde_json::json!({"tpo_profile_periods": 2}),
                &[][..],
                serde_json::Value::Null,
            ),
        ];
        for (seed, picks, expected) in rows {
            for accept in [false, true] {
                let mut chart = crate::ChartBuilder::new().build();
                chart.set_chart_type(ChartType::TimePriceOpportunity);
                let mut seeded = serde_json::to_value(chart.chart_type_params()).unwrap();
                for (name, value) in seed.as_object().unwrap() {
                    seeded[name] = value.clone();
                }
                let seeded: crate::model::ChartTypeParams = serde_json::from_value(seeded).unwrap();
                chart.set_chart_type_params(seeded.clone());
                let mut dialog = SeriesSettingsDialog::new();
                dialog.open(SeriesId::MAIN, chart.series_settings());
                let mut h = Harness::builder()
                    .with_size(Vec2::new(1440.0, 900.0))
                    .with_context_setup(|ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &crate::theme::Theme::dark());
                    })
                    .build_ui_state(
                        |ui, (dialog, chart): &mut (SeriesSettingsDialog, crate::Chart)| {
                            if let SeriesSettingsAction::Apply(_, settings) = dialog.show(ui.ctx())
                            {
                                chart.user_action(|c| c.apply_series_settings(&settings));
                            }
                        },
                        (dialog, chart),
                    );
                h.run();
                if picks.is_empty() {
                    assert!(h.query_by_role_and_label(Role::ComboBox, "Hours").is_none());
                } else {
                    h.get_by_role_and_label(Role::ComboBox, "Hours")
                        .scroll_to_me();
                    h.run();
                    if seeded.tpo_split_sessions {
                        let node = h.get_by_role_and_label(Role::ComboBox, "Hours");
                        assert_eq!(
                            node.accesskit_node().value().as_deref(),
                            Some("Each segment of the day")
                        );
                    }
                    h.get_by_role_and_label(Role::ComboBox, "Hours").click();
                    h.run();
                    for pick in picks {
                        h.get_by_label(pick).scroll_to_me();
                        h.run();
                        h.get_by_label(pick).click();
                        h.run();
                    }
                    assert_eq!(h.state().1.chart_type_params(), &seeded, "draft only");
                }
                h.get_by_label(if accept { "Ok" } else { "Cancel" }).click();
                h.run();
                let chart = &mut h.state_mut().1;
                if !accept || picks.is_empty() {
                    assert_eq!(
                        chart.chart_type_params(),
                        &seeded,
                        "{seed}, accept {accept}"
                    );
                    continue;
                }
                let applied = chart.chart_type_params().clone();
                assert_eq!(
                    serde_json::to_value(&applied.tpo_session).unwrap(),
                    expected
                );
                assert!(!applied.tpo_split_sessions);
                assert_eq!(
                    crate::model::ChartTypeParams {
                        tpo_session: seeded.tpo_session.clone(),
                        tpo_split_sessions: seeded.tpo_split_sessions,
                        ..applied.clone()
                    },
                    seeded,
                    "only the hours change"
                );
                assert!(chart.undo());
                assert_eq!(chart.chart_type_params(), &seeded);
                assert!(chart.redo());
                assert_eq!(chart.chart_type_params(), &applied);
            }
        }
    }

    #[test]
    fn type_controls_leave_the_footer_inside_short_and_narrow_windows() {
        for dark in [false, true] {
            for size in [
                Vec2::new(1440.0, 868.0),
                Vec2::new(770.0, 520.0),
                Vec2::new(420.0, 360.0),
            ] {
                for kind in [ChartType::Area, ChartType::Baseline, ChartType::Renko] {
                    let ctx = Context::default();
                    let theme = if dark {
                        crate::theme::Theme::dark()
                    } else {
                        crate::theme::Theme::light()
                    };
                    crate::theme::apply_to_egui(&ctx, &theme);
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    let mut dialog = SeriesSettingsDialog::new();
                    dialog.open(
                        SeriesId::MAIN,
                        SeriesSettings {
                            chart_type: kind,
                            ..Default::default()
                        },
                    );
                    for frame in 0..3 {
                        let output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ui| {
                                dialog.show(ui.ctx());
                            },
                        );
                        let ok = output.shapes.iter().find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == "Ok" => Some((
                                shape.clip_rect,
                                egui::Rect::from_min_size(text.pos, text.galley.size()),
                            )),
                            _ => None,
                        });
                        let inactive = output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if matches!(text.galley.text(), "Trading" | "Events" | "Coming soon")));
                        output.drop_without_applying_deltas();
                        assert!(!inactive, "placeholder settings must not be offered");
                        if frame > 0 {
                            let ok = ok.expect("apply button is painted");
                            assert!(
                                screen.contains_rect(ok.1) && ok.0.contains_rect(ok.1),
                                "{kind:?} {size:?}: footer {ok:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// On the Alerts tab, the Alert colour swatch shows the chart-wide colour until the series has
    /// its own. Ticking Custom makes the shown colour the series' own; unticking it or Reset to
    /// defaults returns the series to the chart-wide colour.
    #[test]
    fn alert_colour_swatch_shows_the_colour_that_applies() {
        use egui::Color32;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};

        let orange = Color32::from_rgb(255, 152, 0);
        let blue = Color32::from_rgb(0, 0, 255);
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            let settings = SeriesSettings {
                chart_alert_color: blue,
                ..Default::default()
            };
            let mut dialog = SeriesSettingsDialog::new();
            dialog.open(SeriesId::MAIN, settings);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &theme);
                })
                .with_size(Vec2::new(1440.0, 900.0))
                .build_ui_state(
                    |ui, dialog: &mut SeriesSettingsDialog| {
                        dialog.show(ui.ctx());
                    },
                    dialog,
                );
            let filled = |h: &Harness<'_, SeriesSettingsDialog>, color| {
                h.output().shapes.iter().any(
                    |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == color),
                )
            };
            h.run();
            h.get_by_role_and_label(Role::Tab, "Scales and lines")
                .click();
            h.run();
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Show alerts")
                    .is_none()
            );
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Custom")
                    .is_none()
            );
            h.get_by_role_and_label(Role::Tab, "Alerts").click();
            h.run();
            assert_eq!(h.state().active_tab, SeriesSettingsTab::Alerts);
            assert!(filled(&h, blue) && !filled(&h, orange));
            assert_eq!(h.state().settings.alerts.color, None);
            h.get_by_role_and_label(Role::CheckBox, "Custom").click();
            h.run();
            assert_eq!(h.state().settings.alerts.color, Some(blue));
            h.state_mut().settings.alerts.color = Some(orange);
            h.run();
            assert!(filled(&h, orange) && !filled(&h, blue));
            h.get_by_role_and_label(Role::CheckBox, "Custom").click();
            h.run();
            assert_eq!(h.state().settings.alerts.color, None);
            assert!(filled(&h, blue) && !filled(&h, orange));
            // Resetting drops the series' own colour, not the chart-wide one.
            h.state_mut().settings.alerts.color = Some(orange);
            h.get_by_role_and_label(Role::Button, "Reset to defaults")
                .click();
            h.run();
            assert_eq!(h.state().settings.alerts.color, None);
            assert!(filled(&h, blue) && !filled(&h, orange));
        }
    }
}
