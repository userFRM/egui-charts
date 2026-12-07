//! Chart data table dialog.
//!
//! Lists the loaded bars, with the main series' prices and volume while it is shown, the visible
//! added series and the visible study plots, aligned by chart time.
//! Prices read as the status line and the data window write them, in the chart's price format,
//! while Export CSV writes the shown columns, with the table's time and price choices, as plain
//! numbers, as [`Chart::export_csv`] does. Source times read as RFC 3339 or UNIX seconds, as
//! chosen, in the table, Copy and Export CSV alike.
//! It follows the chart it is shown with, including its replay cutoff, and loads nothing: only
//! bars already loaded appear. The host opens it from
//! [`ContextMenuAction::OpenDataTable`](crate::ui::context_menu::ContextMenuAction::OpenDataTable)
//! and saves the text of [`DataTableAction::Export`]. Symbol search requests go to the host;
//! the table stays open while a watchlist or search changes the chart's symbol.

use crate::localization as l10n;
use crate::model::Timeframe;
use crate::ui_kit::buttons::Button;
use crate::ui_kit::dialog::{DialogFrame, dialog_header, is_top_dialog};
use crate::widget::{
    Chart, ColumnId, DataColumn, DataExportOptions, DataTable, DataValues, SeriesId,
};
use chrono::{DateTime, Utc};
use egui::{Align2, Context, FontId, Rect, ScrollArea, Sense, Ui, vec2};
use std::collections::{BTreeSet, HashMap};

/// Width of a time column in logical points.
const TIME_WIDTH: f32 = 210.0;
/// Width of every other column in logical points.
const COLUMN_WIDTH: f32 = 96.0;
const ROW_HEIGHT: f32 = 22.0;

/// What the dialog asks of the host.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DataTableAction {
    /// Nothing happened.
    None,
    /// The dialog was closed.
    Close,
    /// CSV text of the shown columns, with the table's time and price choices, as plain numbers,
    /// as [`Chart::export_csv`](crate::widget::Chart::export_csv) writes them, for the host to
    /// save.
    Export(String),
    /// Open symbol search. An empty query requests the current symbol selected for replacement.
    /// Apply the chosen symbol to the chart passed to `show`, retaining its study ids.
    SearchSymbol(String),
}

/// Inputs to the table, without copying bars, study settings or the instrument, whose changes
/// move the chart's table revision, and the added series, which it reads by their own revisions.
#[derive(Debug, PartialEq)]
struct Source {
    revision: (u64, u64, Option<u8>),
    series: Vec<crate::widget::SeriesFingerprint>,
    symbol: String,
    timeframe: Option<Timeframe>,
    len: usize,
    replay: Option<DateTime<Utc>>,
    timezone: crate::scales::TimezoneMode,
    format: crate::widget::TableFormat,
    /// Whether the main series is present and shown, which lists its columns.
    main_shown: bool,
    options: DataExportOptions,
}

impl Source {
    fn of(chart: &Chart, options: DataExportOptions) -> Self {
        Self {
            revision: chart.data_table_revision(),
            series: chart.data_table_series(),
            symbol: chart.symbol().to_owned(),
            timeframe: chart.timeframe(),
            len: chart.bars(SeriesId::MAIN).len(),
            replay: chart.replay_time(),
            timezone: chart.chart_options().time_scale.timezone.clone(),
            format: chart.data_table_format(),
            main_shown: chart.is_series_visible(SeriesId::MAIN),
            options,
        }
    }
}

/// Chart data table dialog.
#[derive(Debug)]
pub struct DataTableDialog {
    /// Whether the dialog is currently visible.
    pub is_open: bool,
    window_id: Option<egui::Id>,
    fixed_symbol: bool,
    /// The columns turned off on each chart, identified across study removal and restores.
    hidden: HashMap<u64, BTreeSet<ColumnId>>,
    /// The time and price columns asked for on each chart, with displayed values.
    options: HashMap<u64, DataExportOptions>,
    /// The table with the row of the longest cell of each column.
    cached: Option<(Source, DataTable, Vec<usize>)>,
    column_ids: Vec<ColumnId>,
}

impl Default for DataTableDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl DataTableDialog {
    /// Create a closed [`DataTableDialog`] showing every column.
    pub fn new() -> Self {
        Self {
            is_open: false,
            window_id: None,
            fixed_symbol: false,
            hidden: HashMap::new(),
            options: HashMap::new(),
            cached: None,
            column_ids: Vec::new(),
        }
    }

    /// Give this table its own movable window. Use a stable ID per table, not per symbol.
    pub fn with_id(mut self, id: egui::Id) -> Self {
        self.window_id = Some(id);
        self
    }

    /// Show the chart's symbol as a label. Neither clicking it nor typing requests symbol search.
    pub fn with_fixed_symbol(mut self) -> Self {
        self.fixed_symbol = true;
        self
    }

    /// Open the dialog.
    pub fn open(&mut self) {
        self.is_open = true;
    }

    /// Close the dialog and release its table.
    pub fn close(&mut self) {
        self.is_open = false;
        self.cached = None;
    }

    /// Show the dialog over `chart`, the chart the user is looking at, and return the host's
    /// request. Copying puts the displayed columns on the clipboard as tab-separated text,
    /// as the dialog writes them.
    pub fn show(&mut self, ctx: &Context, chart: &Chart) -> DataTableAction {
        if !self.is_open {
            return DataTableAction::None;
        }
        let identity = chart.data_table_identity();
        let options = self
            .options
            .entry(identity)
            .or_insert_with(|| DataExportOptions {
                values: DataValues::Displayed,
                ..Default::default()
            });
        let source = Source::of(chart, options.clone());
        if self
            .cached
            .as_ref()
            .is_none_or(|(cached, ..)| *cached != source)
        {
            let (mut table, columns) = chart.data_table_with_columns(&source.options);
            self.column_ids = columns;
            table.rows.reverse();
            // shortcut: counts characters, which monospace digits share; measure every cell if
            // hosts' formatters write wide glyphs.
            let longest = (0..table.headers.len())
                .map(|column| {
                    (0..table.rows.len())
                        .max_by_key(|&row| table.rows[row][column].chars().count())
                        .unwrap_or_default()
                })
                .collect();
            self.cached = Some((source, table, longest));
        }
        let (built, table, longest) = self.cached.as_ref().expect("table was just built");
        let hidden = self.hidden.entry(identity).or_default();
        let mut action = DataTableAction::None;
        let mut open = true;
        let mut layer = None;
        let frame = DialogFrame::new("Chart data", vec2(804.0, 472.0));
        frame.show_with_id(ctx, self.window_id, |ui| {
            layer = Some(ui.layer_id());
            open = !dialog_header(ui, &l10n::text(ctx, "Chart data"));
            ui.horizontal(|ui| {
                let symbol = if chart.symbol().is_empty() {
                    l10n::text(ctx, "Symbol")
                } else {
                    chart.symbol().to_owned()
                };
                if self.fixed_symbol {
                    ui.label(symbol);
                } else if Button::new(symbol)
                    .show(ui)
                    .on_hover_text(l10n::text(ctx, "Change symbol"))
                    .clicked()
                {
                    action = DataTableAction::SearchSymbol(String::new());
                }
                if let Some(feed) = chart.feed_state(SeriesId::MAIN) {
                    if feed.loading_history {
                        ui.spinner();
                        ui.label(l10n::text(ctx, "Loading data"));
                    }
                    if let Some(error) = &feed.last_error {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(error.to_string())
                                    .color(ui.visuals().error_fg_color),
                            )
                            .truncate(),
                        );
                    }
                }
            });
            let contents = Self::contents(
                ui,
                chart,
                (table, &built.options),
                longest,
                (hidden, options),
                &self.column_ids,
            );
            if contents != DataTableAction::None {
                action = contents;
            }
        });
        if !open {
            self.close();
            return DataTableAction::Close;
        }
        if !self.fixed_symbol
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx)
            && let Some(at) = ctx.input(|input| {
                if input.modifiers.command || input.modifiers.ctrl || input.modifiers.alt {
                    return None;
                }
                input.events.iter().position(|event| {
                    matches!(event, egui::Event::Text(text)
                        if text.starts_with(|c: char| !c.is_control() && !c.is_whitespace()))
                })
            })
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && layer.is_some_and(|layer| is_top_dialog(ctx, layer))
            && let egui::Event::Text(query) = ctx.input_mut(|input| input.events.remove(at))
        {
            action = DataTableAction::SearchSymbol(query);
        }
        action
    }

    /// The menu, buttons and rows of `table`, built from `built`. The menu edits the columns
    /// turned off on the chart and the `options` its next table is built from.
    fn contents(
        ui: &mut Ui,
        chart: &Chart,
        (table, built): (&DataTable, &DataExportOptions),
        longest: &[usize],
        (hidden, options): (&mut BTreeSet<ColumnId>, &mut DataExportOptions),
        columns: &[ColumnId],
    ) -> DataTableAction {
        let mut action = DataTableAction::None;
        let is_time = |column: usize| {
            matches!(
                table.columns[column],
                DataColumn::Time | DataColumn::DisplayTime
            )
        };
        let shown: Vec<usize> = (0..table.headers.len())
            .filter(|&column| !hidden.contains(&columns[column]))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.menu_button(l10n::text(ui.ctx(), "Columns"), |ui| {
                ui.checkbox(
                    &mut options.include_time,
                    l10n::text(ui.ctx(), "Source time"),
                );
                ui.checkbox(
                    &mut options.include_display_time,
                    l10n::text(ui.ctx(), "Display time"),
                );
                for (format, name) in [
                    (crate::widget::DataTimeFormat::Rfc3339, "ISO time"),
                    (crate::widget::DataTimeFormat::UnixSeconds, "UNIX timestamp"),
                ] {
                    ui.radio_value(&mut options.time_format, format, l10n::text(ui.ctx(), name));
                }
                ui.separator();
                for (index, (header, column)) in table.headers.iter().zip(columns).enumerate() {
                    if is_time(index) {
                        continue;
                    }
                    let mut visible = !hidden.contains(column);
                    if ui.checkbox(&mut visible, header).changed() {
                        if visible {
                            hidden.remove(column);
                        } else {
                            hidden.insert(column.clone());
                        }
                    }
                }
                ui.separator();
                ui.checkbox(
                    &mut options.include_added_series_ohlc,
                    l10n::text(ui.ctx(), "Added series OHLC"),
                );
            });
            if Button::new("Copy").show(ui).clicked() {
                ui.ctx().copy_text(table.tsv(&shown));
            }
            if Button::new("Export CSV").show(ui).clicked() {
                // The file keeps plain numbers, as `Chart::export_csv` writes them, of the same
                // columns in the same order as the shown table.
                let mut plain = chart.data_table_with(&DataExportOptions {
                    values: DataValues::Plain,
                    ..built.clone()
                });
                plain.rows.reverse();
                if let Ok(csv) = plain.csv(&shown) {
                    action = DataTableAction::Export(csv);
                }
            }
            ui.label(
                egui::RichText::new(l10n::format_text(
                    ui.ctx(),
                    "{count} loaded bars",
                    &[("count", table.rows.len().to_string())],
                ))
                .color(ui.visuals().weak_text_color()),
            );
        });
        ui.add_space(6.0);
        // A column widens to its header and its longest cell, so no text is cut.
        let font = FontId::monospace(12.0);
        let width = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        };
        let widths: Vec<f32> = shown
            .iter()
            .map(|&column| {
                let cell = table
                    .rows
                    .get(longest[column])
                    .map_or("", |row| row[column].as_str());
                let least = if is_time(column) {
                    TIME_WIDTH
                } else {
                    COLUMN_WIDTH
                };
                least.max(width(cell).max(width(&table.headers[column])) + 12.0)
            })
            .collect();
        let total = widths.iter().sum::<f32>();
        // Time columns come first.
        let times = shown.iter().take_while(|&&column| is_time(column)).count();
        ScrollArea::horizontal()
            .id_salt("chart_data_table_columns")
            .show(ui, |ui| {
                Self::paint_row(
                    ui,
                    &widths,
                    total,
                    true,
                    times,
                    shown.iter().map(|&c| table.headers[c].as_str()),
                );
                ScrollArea::vertical()
                    .id_salt("chart_data_table_rows")
                    .auto_shrink([false; 2])
                    .show_rows(ui, ROW_HEIGHT, table.rows.len(), |ui, range| {
                        for index in range {
                            let row = &table.rows[index];
                            Self::paint_row(
                                ui,
                                &widths,
                                total,
                                false,
                                times,
                                shown.iter().map(|&c| row[c].as_str()),
                            );
                        }
                    });
            });
        action
    }

    /// One row of cells, an en dash for each missing value; the first `times` are times.
    fn paint_row<'a>(
        ui: &mut Ui,
        widths: &[f32],
        total: f32,
        header: bool,
        times: usize,
        cells: impl Iterator<Item = &'a str>,
    ) {
        let (rect, _) = ui.allocate_exact_size(vec2(total, ROW_HEIGHT), Sense::hover());
        let font = FontId::monospace(12.0);
        let weak = ui.visuals().weak_text_color();
        let color = ui.visuals().text_color();
        let mut x = rect.left();
        for (index, (cell, width)) in cells.zip(widths).enumerate() {
            let (text, color) = match (cell.is_empty(), header) {
                (true, _) => ("\u{2013}", weak),
                (false, true) => (cell, weak),
                (false, false) => (cell, color),
            };
            // Times read left to right; numbers align on the right.
            let (pos, align) = if index < times {
                (egui::pos2(x + 4.0, rect.center().y), Align2::LEFT_CENTER)
            } else {
                (
                    egui::pos2(x + width - 8.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                )
            };
            ui.painter()
                .with_clip_rect(Rect::from_min_size(
                    egui::pos2(x, rect.top()),
                    vec2(*width, ROW_HEIGHT),
                ))
                .text(pos, align, text, font.clone(), color);
            x += width;
        }
    }
}

#[cfg(test)]
mod independent_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bar, BarData, PriceSource};
    use chrono::DateTime;

    #[test]
    fn long_histories_paint_only_visible_rows_and_follow_the_replay_cutoff() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..5000)
            .map(|i| {
                let time = start + chrono::Duration::days(i);
                Bar::new(time, 10.0, 12.0, 9.0, 11.0, 100.0)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        let ctx = Context::default();
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let show = |dialog: &mut DataTableDialog, chart: &Chart| {
            let output = ctx.run_ui(Default::default(), |ui| {
                dialog.show(ui.ctx(), chart);
            });
            let texts: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            texts
        };
        show(&mut dialog, &chart);
        let live = show(&mut dialog, &chart);
        assert!(
            live.iter().any(|text| text == "5000 loaded bars"),
            "{live:?}"
        );
        assert!(live.len() < 400, "{} text shapes for 5000 rows", live.len());
        let study = chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
        show(&mut dialog, &chart);
        let mut corrected = chart.bars(crate::widget::SeriesId::MAIN).to_vec();
        corrected[2500].high = 22.0;
        corrected[2500].close = 21.0;
        chart.set_data(crate::widget::SeriesId::MAIN, corrected);
        show(&mut dialog, &chart);
        let cached_value = |dialog: &DataTableDialog, index: usize, study: &str| {
            let time = (start + chrono::Duration::days(index as i64)).to_rfc3339();
            let table = &dialog.cached.as_ref().unwrap().1;
            let column = table
                .headers
                .iter()
                .position(|header| header.starts_with(&format!("{study}: ")))
                .unwrap();
            table.rows.iter().find(|row| row[0] == time).unwrap()[column].clone()
        };
        // The corrected close and its neighbour average to (21 + 11) / 2.
        assert_eq!(cached_value(&dialog, 2501, "SMA"), "16.00");
        chart
            .indicator_mut(study)
            .unwrap()
            .set_input("period", crate::studies::InputValue::Length(3))
            .unwrap();
        show(&mut dialog, &chart);
        // The same three-bar window is (11 + 21 + 11) / 3.
        assert_eq!(cached_value(&dialog, 2501, "SMA"), "14.33");
        chart.update(
            SeriesId::MAIN,
            Bar::new(
                start + chrono::Duration::days(4999),
                11.0,
                32.0,
                9.0,
                31.0,
                100.0,
            ),
        );
        show(&mut dialog, &chart);
        assert_eq!(cached_value(&dialog, 4999, "SMA"), "17.67"); // (11 + 11 + 31) / 3
        chart.update(
            SeriesId::MAIN,
            Bar::new(
                start + chrono::Duration::days(5000),
                31.0,
                42.0,
                30.0,
                41.0,
                100.0,
            ),
        );
        show(&mut dialog, &chart);
        assert_eq!(cached_value(&dialog, 5000, "SMA"), "27.67"); // (11 + 31 + 41) / 3
        assert_eq!(
            dialog.cached.as_ref().unwrap().1.rows.first().unwrap()[0],
            (start + chrono::Duration::days(5000)).to_rfc3339()
        );
        chart.set_replay_time(Some(start + chrono::Duration::days(1000)));
        show(&mut dialog, &chart);
        let replay = show(&mut dialog, &chart);
        assert!(
            replay.iter().any(|text| text == "1000 loaded bars"),
            "{replay:?}"
        );

        chart.set_replay_time(None);
        let ratio = chart.add_indicator(Box::new(crate::studies::Ratio::default()));
        chart
            .indicator_mut(ratio)
            .unwrap()
            .set_input(
                "symbol_1",
                crate::studies::InputValue::Symbol("DENOM".into()),
            )
            .unwrap();
        let request = chart
            .study_data_requests()
            .into_iter()
            .find(|request| request.symbol == "DENOM")
            .unwrap();
        for (denominator, expected) in [(41.0, "1.00"), (82.0, "0.50")] {
            let history = chart
                .bars(SeriesId::MAIN)
                .iter()
                .map(|bar| Bar::from_value(bar.time, denominator))
                .collect();
            chart.set_study_data(request.clone(), history, None);
            show(&mut dialog, &chart);
            // A host-fed denominator changes with no edit to the chart bars or study settings.
            assert_eq!(cached_value(&dialog, 5000, "Ratio"), expected);
        }
        chart.set_instrument(Some(
            crate::model::Instrument::new("A").with_tick_size(0.001),
        ));
        show(&mut dialog, &chart);
        assert_eq!(dialog.cached.as_ref().unwrap().1.rows[0][1], "31.000");
        chart
            .set_indicator_source(study, crate::studies::StudySource::Price(PriceSource::High))
            .unwrap();
        show(&mut dialog, &chart);
        assert_eq!(cached_value(&dialog, 5000, "SMA"), "28.667"); // (12 + 32 + 42) / 3
        let headers = |dialog: &DataTableDialog| dialog.cached.as_ref().unwrap().1.headers.clone();
        chart.set_indicator_visible(ratio, false);
        show(&mut dialog, &chart);
        assert!(
            !headers(&dialog)
                .iter()
                .any(|name| name.starts_with("Ratio"))
        );
        chart.remove_series(study);
        show(&mut dialog, &chart);
        assert!(!headers(&dialog).iter().any(|name| name.starts_with("SMA")));
        chart.set_horizontal_scale(Some(std::sync::Arc::new(
            crate::scales::PriceHorizontalScale::new(1),
        )));
        show(&mut dialog, &chart);
        let times = |dialog: &DataTableDialog| {
            let rows = &dialog.cached.as_ref().unwrap().1.rows;
            (
                rows.first().unwrap()[0].clone(),
                rows.last().unwrap()[0].clone(),
            )
        };
        // Keys are seconds since the epoch: 1_700_000_000 + 5000 days of 86_400 s.
        assert_eq!(
            times(&dialog),
            ("2132000000.0".to_owned(), "1700000000.0".to_owned())
        );
        chart.set_horizontal_scale(None);
        show(&mut dialog, &chart);
        assert_eq!(
            times(&dialog),
            (
                (start + chrono::Duration::days(5000)).to_rfc3339(),
                start.to_rfc3339()
            )
        );
    }

    /// Watchlist picks and symbol search remain usable while the table keeps column choices.
    #[test]
    fn symbol_navigation_keeps_columns_and_exposes_feed_status() {
        use crate::data::FeedError;
        use egui::{Event, Modifiers, PointerButton, Pos2};

        let ctx = Context::default();
        let mut chart = Chart::new(BarData::from_bars(vec![Bar::from_value(
            DateTime::UNIX_EPOCH,
            10.0,
        )]));
        chart.set_symbol("AAA");
        let study = chart.add_indicator(Box::new(crate::studies::SMA::new(1)));
        let duplicate = chart.add_indicator(Box::new(crate::studies::SMA::new(1)));
        let header = chart.data_table().headers.last().unwrap().clone();
        assert_eq!(
            chart
                .data_table()
                .headers
                .iter()
                .filter(|name| **name == header)
                .count(),
            2
        );
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let frame = |dialog: &mut DataTableDialog, chart: &mut Chart, events| {
            let mut action = DataTableAction::None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if ui.button("Watchlist BBB").clicked() {
                        chart.set_symbol("BBB");
                    }
                    action = dialog.show(ui.ctx(), chart);
                },
            );
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() / 2.0,
                    )),
                    _ => None,
                })
                .collect();
            let commands = output.platform_output.commands.clone();
            output.drop_without_applying_deltas();
            (action, texts, commands)
        };
        let click = |dialog: &mut DataTableDialog, chart: &mut Chart, at| {
            frame(dialog, chart, vec![Event::PointerMoved(at)]);
            frame(
                dialog,
                chart,
                [true, false]
                    .map(|pressed| Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    })
                    .to_vec(),
            )
        };
        let find = |texts: &[(String, Pos2)], label: &str| {
            texts.iter().find(|(text, _)| text == label).unwrap().1
        };
        frame(&mut dialog, &mut chart, vec![]);
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        click(&mut dialog, &mut chart, find(&texts, "Columns"));
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        // The last two matching labels are the two independent study checkboxes.
        let at = texts
            .iter()
            .filter(|(text, _)| *text == header)
            .rev()
            .nth(1)
            .unwrap()
            .1;
        click(&mut dialog, &mut chart, at);
        egui::Popup::close_all(&ctx);
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        let (_, _, commands) = click(&mut dialog, &mut chart, find(&texts, "Copy"));
        let copied = |commands: Vec<egui::OutputCommand>| {
            commands
                .into_iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
                .unwrap()
        };
        let before = copied(commands);
        assert_eq!(before.lines().next().unwrap().matches(&header).count(), 1);
        click(&mut dialog, &mut chart, find(&texts, "Watchlist BBB"));
        assert_eq!(chart.symbol(), "BBB");
        assert!(dialog.is_open);
        assert!(chart.indicators().any(|(id, _)| id == study));
        assert!(chart.indicators().any(|(id, _)| id == duplicate));
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        let (_, _, commands) = click(&mut dialog, &mut chart, find(&texts, "Copy"));
        assert_eq!(copied(commands), before);
        chart.set_indicator_visible(study, false);
        frame(&mut dialog, &mut chart, vec![]);
        chart.set_indicator_visible(study, true);
        chart
            .indicator_mut(study)
            .unwrap()
            .set_input("period", crate::studies::InputValue::Length(3))
            .unwrap();
        dialog.close();
        dialog.open();
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        let (_, _, commands) = click(&mut dialog, &mut chart, find(&texts, "Copy"));
        assert_eq!(copied(commands), before);
        let (action, _, _) = click(&mut dialog, &mut chart, find(&texts, "BBB"));
        assert_eq!(format!("{action:?}"), "SearchSymbol(\"\")");
        chart.feed.loading_history = true;
        chart.feed.last_error = Some(FeedError::SymbolNotFound("BBB".into()));
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        assert!(texts.iter().any(|(text, _)| text == "Loading data"));
        assert!(
            texts
                .iter()
                .any(|(text, _)| text == "symbol not found: BBB")
        );
        chart.set_symbol("");
        let (_, texts, _) = frame(&mut dialog, &mut chart, vec![]);
        let (action, _, _) = click(&mut dialog, &mut chart, find(&texts, "Symbol"));
        assert_eq!(format!("{action:?}"), "SearchSymbol(\"\")");
    }

    /// One frame of `dialog` over `chart`: the address of its rows, which move when the table is
    /// rebuilt, as the new rows are allocated while the old ones are alive.
    fn shown_rows(
        ctx: &Context,
        dialog: &mut DataTableDialog,
        chart: &Chart,
    ) -> *const Vec<String> {
        ctx.run_ui(Default::default(), |ui| {
            dialog.show(ui.ctx(), chart);
        })
        .drop_without_applying_deltas();
        dialog.cached.as_ref().unwrap().1.rows.as_ptr()
    }

    /// A column turned off on one chart stays off on that chart, also after it restores its saved
    /// state, and leaves the columns of another chart the dialog follows.
    #[test]
    fn column_choice_on_one_chart_hides_no_column_of_another() {
        use egui::{Event, Modifiers, PointerButton, Pos2};

        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..30)
            .map(|i| Bar::from_value(start + chrono::Duration::days(i), 10.0 + i as f64))
            .collect();
        let mut first = Chart::new(BarData::from_bars(bars.clone()));
        let mut second = Chart::new(BarData::from_bars(bars));
        first.add_indicator(Box::new(crate::studies::SMA::new(3)));
        second.add_indicator(Box::new(crate::studies::RSI::new(14)));
        let ctx = Context::default();
        let size = std::cell::Cell::new(vec2(1440.0, 900.0));
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let frame = |dialog: &mut DataTableDialog, chart: &Chart, events| {
            let mut action = DataTableAction::None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size.get())),
                    events,
                    ..Default::default()
                },
                |ui| action = dialog.show(ui.ctx(), chart),
            );
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() / 2.0,
                    )),
                    _ => None,
                })
                .collect();
            let commands = output.platform_output.commands.clone();
            output.drop_without_applying_deltas();
            (action, texts, commands)
        };
        let click = |dialog: &mut DataTableDialog, chart: &Chart, at| {
            frame(dialog, chart, vec![Event::PointerMoved(at)]);
            frame(
                dialog,
                chart,
                [true, false]
                    .map(|pressed| Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    })
                    .to_vec(),
            )
        };
        let find = |texts: &[(String, Pos2)], label: &str| {
            texts.iter().rfind(|(text, _)| text == label).unwrap().1
        };
        let headers = |dialog: &mut DataTableDialog, chart: &Chart| {
            let names = chart.data_table().headers;
            let (_, texts, _) = frame(dialog, chart, vec![]);
            let painted: Vec<_> = texts
                .into_iter()
                .map(|(text, _)| text)
                .filter(|text| names.contains(text))
                .collect();
            painted
        };
        frame(&mut dialog, &first, vec![]);
        let (_, texts, _) = frame(&mut dialog, &first, vec![]);
        click(&mut dialog, &first, find(&texts, "Columns"));
        let (_, texts, _) = frame(&mut dialog, &first, vec![]);
        // The last label of that name is the box in the Columns menu.
        click(&mut dialog, &first, find(&texts, "SMA: SMA(3)"));
        egui::Popup::close_all(&ctx);
        let without_sma = ["time", "open", "high", "low", "close", "volume"];
        assert_eq!(headers(&mut dialog, &first), without_sma);

        assert_eq!(
            headers(&mut dialog, &second),
            second.data_table().headers,
            "the other chart keeps its first study's column"
        );
        let (_, texts, _) = frame(&mut dialog, &second, vec![]);
        let (_, _, commands) = click(&mut dialog, &second, find(&texts, "Copy"));
        assert!(commands.iter().any(|command| matches!(
            command,
            egui::OutputCommand::CopyText(text) if text.contains("RSI: RSI(14)")
        )));
        let (action, _, _) = click(&mut dialog, &second, find(&texts, "Export CSV"));
        assert!(matches!(action, DataTableAction::Export(csv) if csv.contains("RSI: RSI(14)")));

        assert_eq!(headers(&mut dialog, &first), without_sma);
        // Read back as storage would, which must keep the chart that took it.
        let saved =
            serde_json::from_str(&serde_json::to_string(&first.snapshot().unwrap()).unwrap())
                .unwrap();
        for _ in 0..2 {
            first.restore(&saved).unwrap();
            assert_eq!(first.data_table().headers.len(), 7);
            assert_eq!(headers(&mut dialog, &first), without_sma);
        }
        dialog.close();
        for _ in 0..2 {
            first.restore(&first.snapshot().unwrap()).unwrap();
        }
        dialog.open();
        assert_eq!(headers(&mut dialog, &first), without_sma);
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            first.set_theme(&ctx, &theme);
            for dimensions in [vec2(320.0, 450.0), vec2(1440.0, 900.0)] {
                size.set(dimensions);
                for _ in 0..3 {
                    frame(&mut dialog, &first, vec![]);
                }
                let rect = ctx.memory(|m| {
                    let layer = m.areas().top_layer_id(egui::Order::Middle).unwrap();
                    m.area_rect(layer.id).unwrap()
                });
                assert!(
                    rect.left() >= 23.0 && rect.right() <= dimensions.x - 23.0,
                    "{rect:?}"
                );
                assert!(
                    rect.top() >= 23.0 && rect.bottom() <= dimensions.y - 23.0,
                    "{rect:?}"
                );
            }
        }
    }

    /// Frames over an unchanged chart reuse its table while an edge bar is whitespace, whose NaN
    /// fields differ from themselves, until a bar of values replaces it.
    #[test]
    fn unchanged_chart_with_a_whitespace_edge_reuses_its_table() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        for edge in [49, 0] {
            let mut bars: Vec<_> = (0..50)
                .map(|i| {
                    let time = start + chrono::Duration::days(i);
                    Bar::new(time, 10.0, 12.0, 9.0, 11.0, 100.0)
                })
                .collect();
            let time = bars[edge].time;
            bars[edge] = Bar::whitespace(time);
            let mut chart = Chart::new(BarData::from_bars(bars));
            let ctx = Context::default();
            let mut dialog = DataTableDialog::new();
            dialog.open();
            let built = shown_rows(&ctx, &mut dialog, &chart);
            assert_eq!(shown_rows(&ctx, &mut dialog, &chart), built, "bar {edge}");

            chart.update(SeriesId::MAIN, Bar::new(time, 10.0, 99.0, 9.0, 99.0, 100.0));
            assert_ne!(shown_rows(&ctx, &mut dialog, &chart), built, "bar {edge}");
            let table = &dialog.cached.as_ref().unwrap().1;
            let row = table.rows.iter().find(|row| row[0] == time.to_rfc3339());
            assert_eq!(row.unwrap()[4], "99.00", "bar {edge}");
        }
    }

    /// Older bars in front change the table once, so it is built once with its final values, not
    /// once for each study the chart then recalculates on its own frames.
    #[test]
    fn history_load_builds_the_table_once() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..2000)
            .map(|i| {
                let close = 10.0 + (i % 7) as f64;
                let time = start + chrono::Duration::days(i);
                Bar::new(time, close, close + 1.0, close - 1.0, close, 100.0)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars[1000..].to_vec()));
        for period in [2, 3, 5, 8, 13] {
            chart.add_indicator(Box::new(crate::studies::SMA::new(period)));
        }
        let chart_ctx = Context::default();
        let ctx = Context::default();
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let mut time = 0.0;
        // One host frame: the chart, then the dialog over it.
        let mut step = |chart: &mut Chart, dialog: &mut DataTableDialog| {
            time += 1.0;
            crate::widget::test_frames::frame(&chart_ctx, chart, time, vec![]);
            shown_rows(&ctx, dialog, chart)
        };
        let mut previous = std::ptr::null();
        for _ in 0..12 {
            previous = step(&mut chart, &mut dialog);
        }
        // A scroll-back page: the same bars with 1000 older ones in front.
        chart.set_data(SeriesId::MAIN, bars);
        let mut builds = 0;
        for _ in 0..12 {
            let rows = step(&mut chart, &mut dialog);
            builds += usize::from(rows != previous);
            previous = rows;
        }
        assert_eq!(builds, 1);
        let mut expected = chart.data_table().rows;
        expected.reverse();
        assert!(dialog.cached.as_ref().unwrap().1.rows == expected);
    }

    /// A study of the bars in view changes in the table as the chart pans; other studies leave the
    /// table as it is.
    #[test]
    fn view_dependent_study_column_follows_a_pan() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        // Closes of 10 for the first 200 days and of 30 for the last 200.
        let bars: Vec<_> = (0..400)
            .map(|i| {
                let close = if i < 200 { 10.0 } else { 30.0 };
                let time = start + chrono::Duration::days(i);
                Bar::new(time, close, close, close, close, 1.0)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars.clone()));
        chart.add_indicator(Box::new(crate::studies::VisibleAveragePrice::new()));
        let mut other = Chart::new(BarData::from_bars(bars));
        other.add_indicator(Box::new(crate::studies::SMA::new(3)));
        let chart_ctx = Context::default();
        let ctx = Context::default();
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let newest = |dialog: &DataTableDialog| {
            let table = &dialog.cached.as_ref().unwrap().1;
            let column = table
                .headers
                .iter()
                .position(|header| header.starts_with("Visible Average Price"))
                .unwrap();
            table.rows[0][column].clone()
        };
        let frames = |chart: &mut Chart, frames: std::ops::Range<i32>| {
            for frame in frames {
                crate::widget::test_frames::frame(&chart_ctx, chart, f64::from(frame), vec![]);
            }
        };
        frames(&mut chart, 0..3);
        shown_rows(&ctx, &mut dialog, &chart);
        assert_eq!(newest(&dialog), "30.00");
        // Show bars 0 to 50, all closing at 10.
        assert!(chart.set_visible_logical_range(crate::model::LogicalRange::new(0.0, 50.0)));
        frames(&mut chart, 3..6);
        shown_rows(&ctx, &mut dialog, &chart);
        assert_eq!(newest(&dialog), "10.00");

        frames(&mut other, 0..3);
        let built = shown_rows(&ctx, &mut dialog, &other);
        assert!(other.set_visible_logical_range(crate::model::LogicalRange::new(0.0, 50.0)));
        frames(&mut other, 3..6);
        assert_eq!(shown_rows(&ctx, &mut dialog, &other), built);
    }

    /// A column turned off for one study stays with that study when a study of its title before
    /// it is removed, and moves to no study of another title that a restored layout adds under
    /// the id it was made for.
    #[test]
    fn column_choice_follows_its_study_after_an_earlier_one_is_removed() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..300)
            .map(|i| Bar::from_value(start + chrono::Duration::days(i), 10.0 + i as f64))
            .collect();
        // The layout of another chart whose second study, with the id of the SMA(50) below, is
        // an RSI.
        let mut other = Chart::new(BarData::from_bars(bars.clone()));
        other.add_indicator(Box::new(crate::studies::SMA::new(5)));
        let rsi = other.add_indicator(Box::new(crate::studies::RSI::new(14)));
        let layout = other.snapshot().unwrap();
        let cases = [
            (
                "the first SMA removed and another added",
                false,
                &["SMA: SMA(200)"][..],
            ),
            (
                "the layout of another chart restored",
                true,
                &["SMA: SMA(5)", "RSI: RSI(14)"][..],
            ),
        ];
        let ctx = Context::default();
        let shown = |dialog: &mut DataTableDialog, chart: &Chart| {
            shown_rows(&ctx, dialog, chart);
            let headers = &dialog.cached.as_ref().unwrap().1.headers;
            let hidden = &dialog.hidden[&chart.data_table_identity()];
            headers
                .iter()
                .zip(&dialog.column_ids)
                .skip(6)
                .filter(|(_, column)| !hidden.contains(*column))
                .map(|(header, _)| header.clone())
                .collect::<Vec<_>>()
        };
        for (case, restore, expected) in cases {
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            let first = chart.add_indicator(Box::new(crate::studies::SMA::new(10)));
            let second = chart.add_indicator(Box::new(crate::studies::SMA::new(50)));
            assert_eq!(
                second, rsi,
                "{case}: the layout's RSI has the id of the SMA(50)"
            );
            let mut dialog = DataTableDialog::new();
            dialog.open();
            assert_eq!(
                shown(&mut dialog, &chart),
                ["SMA: SMA(10)", "SMA: SMA(50)"],
                "{case}"
            );
            // Turn off the SMA(50) column, as its box in the Columns menu does.
            let headers = &dialog.cached.as_ref().unwrap().1.headers;
            let at = headers.iter().position(|h| h == "SMA: SMA(50)").unwrap();
            let column = dialog.column_ids[at].clone();
            let hidden = dialog.hidden.get_mut(&chart.data_table_identity()).unwrap();
            hidden.insert(column);
            assert_eq!(shown(&mut dialog, &chart), ["SMA: SMA(10)"], "{case}");

            if restore {
                chart.restore(&layout).unwrap();
            } else {
                chart.remove_series(first);
                chart.add_indicator(Box::new(crate::studies::SMA::new(200)));
            }
            assert_eq!(shown(&mut dialog, &chart), expected, "{case}");
        }
    }

    /// After a chart restores its own layout, a study of another chart's layout starts with its
    /// column shown, also when it was saved under the id of a study whose column is off here, and
    /// turning off the column of one study hides that study only, also when the studies share a
    /// title. Another chart's layout restored again starts with every column shown.
    #[test]
    fn restored_studies_of_one_title_keep_separate_column_choices() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..300)
            .map(|i| Bar::from_value(start + chrono::Duration::days(i), 10.0 + i as f64))
            .collect();
        let mut other = Chart::new(BarData::from_bars(bars.clone()));
        let five = other.add_indicator(Box::new(crate::studies::SMA::new(5)));
        other.add_indicator(Box::new(crate::studies::SMA::new(20)));
        let layout = other.snapshot().unwrap();
        // The same chart's layout once its SMA(5) is removed: the SMA(20) alone, saved with id 3.
        other.remove_series(five);
        let lone = other.snapshot().unwrap();
        // The layout of a third chart, with an EMA under the saved id of the SMA(5).
        let mut third = Chart::new(BarData::from_bars(bars.clone()));
        third.add_indicator(Box::new(crate::studies::EMA::new(9)));
        third.add_indicator(Box::new(crate::studies::SMA::new(20)));
        let mixed = third.snapshot().unwrap();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.add_indicator(Box::new(crate::studies::SMA::new(10)));
        chart.restore(&chart.snapshot().unwrap()).unwrap();
        let ctx = Context::default();
        let mut dialog = DataTableDialog::new();
        dialog.open();
        // The study columns shown after turning off the column of `off`, if any, as its box in
        // the Columns menu does.
        let mut shown = |chart: &Chart, off: Option<&str>| {
            shown_rows(&ctx, &mut dialog, chart);
            let headers = &dialog.cached.as_ref().unwrap().1.headers;
            let hidden = dialog.hidden.get_mut(&chart.data_table_identity()).unwrap();
            if let Some(at) = headers.iter().position(|h| Some(h.as_str()) == off) {
                hidden.insert(dialog.column_ids[at].clone());
            }
            headers
                .iter()
                .zip(&dialog.column_ids)
                .skip(6)
                .filter(|(_, column)| !hidden.contains(*column))
                .map(|(header, _)| header.clone())
                .collect::<Vec<_>>()
        };
        // `lone` saved its SMA(20) with id 3, the id of the SMA(10) turned off here.
        assert!(shown(&chart, Some("SMA: SMA(10)")).is_empty());
        chart.restore(&lone).unwrap();
        assert_eq!(shown(&chart, None), ["SMA: SMA(20)"]);
        chart.restore(&layout).unwrap();
        assert_eq!(shown(&chart, Some("SMA: SMA(5)")), ["SMA: SMA(20)"]);
        chart.restore(&mixed).unwrap();
        assert_eq!(shown(&chart, Some("EMA: EMA(9)")), ["SMA: SMA(20)"]);
        chart.restore(&mixed).unwrap();
        assert_eq!(shown(&chart, None), ["EMA: EMA(9)", "SMA: SMA(20)"]);
    }

    /// The open table shows a new last bar of an added series, which leaves the chart's revisions
    /// as they are. Switched to candles, a series lists its open, high, low and close, and the
    /// open table follows the switch and a last bar that moves only its high; the Columns menu
    /// turns each of the four off on its own. A column turned off for an added series stays off
    /// when the chart restores its own layout, which adds the series again under a new id.
    #[test]
    fn added_series_columns_follow_their_bars_and_keep_their_choices_through_a_restore() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bars: Vec<_> = (0..5)
            .map(|i| Bar::from_value(start + chrono::Duration::days(i), 10.0 + i as f64))
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        let [_, other] = ["Peer", "Other"].map(|name| {
            chart.add_series(crate::widget::SeriesOptions {
                name: name.into(),
                ..Default::default()
            })
        });
        let layout = chart.snapshot().unwrap();
        let ctx = Context::default();
        let mut dialog = DataTableDialog::new();
        dialog.open();
        shown_rows(&ctx, &mut dialog, &chart);
        chart.update(
            other,
            Bar::from_value(start + chrono::Duration::days(4), 42.0),
        );
        shown_rows(&ctx, &mut dialog, &chart);
        // Newest row first: time, the five main columns, Peer, Other.
        assert_eq!(dialog.cached.as_ref().unwrap().1.rows[0][7], "42.00");
        let hide = |dialog: &mut DataTableDialog, chart: &Chart, header: &str| {
            let headers = &dialog.cached.as_ref().unwrap().1.headers;
            let at = headers.iter().position(|h| h == header).unwrap();
            let column = dialog.column_ids[at].clone();
            dialog
                .hidden
                .get_mut(&chart.data_table_identity())
                .unwrap()
                .insert(column);
        };
        let shown = |dialog: &DataTableDialog, chart: &Chart| {
            let hidden = &dialog.hidden[&chart.data_table_identity()];
            dialog.cached.as_ref().unwrap().1.headers[6..]
                .iter()
                .zip(&dialog.column_ids[6..])
                .filter(|(_, column)| !hidden.contains(*column))
                .map(|(header, _)| header.clone())
                .collect::<Vec<_>>()
        };
        hide(&mut dialog, &chart, "Peer");
        // Drawn as candles, Other lists its four prices after the same columns.
        chart.set_series_options(
            other,
            crate::widget::SeriesOptions {
                name: "Other".into(),
                chart_type: crate::model::ChartType::Candles,
                ..Default::default()
            },
        );
        shown_rows(&ctx, &mut dialog, &chart);
        let table = &dialog.cached.as_ref().unwrap().1;
        assert_eq!(
            table.headers[6..],
            [
                "Peer",
                "Other: open",
                "Other: high",
                "Other: low",
                "Other: close"
            ]
        );
        assert_eq!(table.rows[0][7..11], ["42.00", "42.00", "42.00", "42.00"]);
        chart.update(
            other,
            Bar::new(
                start + chrono::Duration::days(4),
                42.0,
                43.5,
                42.0,
                42.0,
                0.0,
            ),
        );
        shown_rows(&ctx, &mut dialog, &chart);
        let table = &dialog.cached.as_ref().unwrap().1;
        assert_eq!(table.rows[0][7..11], ["42.00", "43.50", "42.00", "42.00"]);
        hide(&mut dialog, &chart, "Other: high");
        assert_eq!(
            shown(&dialog, &chart),
            ["Other: open", "Other: low", "Other: close"]
        );
        chart.restore(&layout).unwrap();
        shown_rows(&ctx, &mut dialog, &chart);
        assert_eq!(shown(&dialog, &chart), ["Other"]);
    }

    /// The chart's table and an open table list the main series only while it is shown, list
    /// the rows of a visible added series on a chart without main bars, and write the price
    /// cells again when a formatter moves to another series or a new one replaces a dropped one.
    #[test]
    fn tables_follow_the_shown_main_series_and_price_formatters() {
        use crate::scales::{CustomPriceFormatter, PriceFormatter};
        use std::sync::Arc;
        let t0 = DateTime::parse_from_rfc3339("2024-01-02T00:00:00Z")
            .unwrap()
            .to_utc();
        let t1 = t0 + chrono::Duration::days(1);
        let newest = "2024-01-03T00:00:00+00:00";
        let main = vec![
            Bar::new(t0, 10.0, 12.0, 9.0, 11.0, 100.0),
            Bar::new(t1, 11.0, 13.0, 10.0, 12.5, 200.0),
        ];
        let added = vec![Bar::from_value(t0, 20.5), Bar::from_value(t1, 21.25)];
        let dollars: Arc<dyn PriceFormatter> =
            Arc::new(CustomPriceFormatter::new(|price| format!("${price}")));
        // (case, the newest row of the open table after the change; two cells list no main
        // series columns)
        for (case, expected) in [
            ("hidden", vec![newest, "21.25"]),
            ("removed", vec![newest, "21.25"]),
            ("no main bars", vec![newest, "", "", "", "", "", "21.25"]),
            (
                "moved formatter",
                vec![newest, "$11", "$13", "$10", "$12.5", "200", "21.25"],
            ),
            (
                "replaced formatter",
                vec![newest, "€11", "€13", "€10", "€12.5", "200", "21.25"],
            ),
        ] {
            let mut chart = Chart::new(BarData::from_bars(if case == "no main bars" {
                Vec::new()
            } else {
                main.clone()
            }));
            let b = chart.add_series(crate::widget::SeriesOptions {
                name: "B".into(),
                ..Default::default()
            });
            if case != "no main bars" {
                assert!(chart.set_data(b, added.clone()));
            }
            match case {
                "moved formatter" => assert!(chart.set_series_formatter(b, Some(dollars.clone()))),
                // Held by the chart alone, so replacing it frees it.
                "replaced formatter" => assert!(chart.set_series_formatter(
                    SeriesId::MAIN,
                    Some(Arc::new(CustomPriceFormatter::new(|price| format!(
                        "${price}"
                    )))),
                )),
                _ => {}
            }
            let ctx = Context::default();
            let mut dialog = DataTableDialog::new();
            dialog.open();
            shown_rows(&ctx, &mut dialog, &chart);
            match case {
                "hidden" => chart.set_main_series_visible(false),
                "removed" => assert!(chart.remove_series(SeriesId::MAIN)),
                "no main bars" => assert!(chart.set_data(b, added.clone())),
                "moved formatter" => {
                    assert!(chart.set_series_formatter(b, None));
                    assert!(chart.set_series_formatter(SeriesId::MAIN, Some(dollars.clone())));
                }
                _ => {
                    // A new formatter can take the address the dropped one had.
                    assert!(chart.set_series_formatter(SeriesId::MAIN, None));
                    assert!(chart.set_series_formatter(
                        SeriesId::MAIN,
                        Some(Arc::new(CustomPriceFormatter::new(|price| format!(
                            "€{price}"
                        )))),
                    ));
                }
            }
            shown_rows(&ctx, &mut dialog, &chart);
            let headers: &[&str] = if expected.len() == 2 {
                &["time", "B"]
            } else {
                &["time", "open", "high", "low", "close", "volume", "B"]
            };
            let table = &dialog.cached.as_ref().unwrap().1;
            assert_eq!(table.headers, headers, "{case}");
            assert_eq!(table.rows.len(), 2, "{case}");
            assert_eq!(table.rows[0], expected, "{case}");
            let listed = chart.data_table();
            assert_eq!(listed.headers, headers, "{case}");
            assert_eq!(listed.rows.len(), 2, "{case}");
        }
    }

    /// The Columns menu chooses the source and display time columns, the source time format and
    /// the open, high and low of an added line, and the shown table, Copy and Export CSV follow
    /// the same choices and column identities: a close turned off stays off when the other prices
    /// are added.
    #[test]
    fn time_and_price_choices_reach_copy_and_export_alike() {
        use egui::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        let t0 = DateTime::parse_from_rfc3339("2024-01-02T00:00:00Z")
            .unwrap()
            .to_utc();
        let t1 = t0 + chrono::Duration::hours(1);
        let mut chart = Chart::new(BarData::from_bars(
            [t0, t1]
                .map(|time| Bar::new(time, 10.0, 10.0, 10.0, 10.0, 1.0))
                .to_vec(),
        ));
        chart.set_timeframe(Timeframe::Hour1);
        chart.chart_options.time_scale.timezone =
            crate::scales::TimezoneMode::Timezone("+01:00".parse().unwrap());
        let b = chart.add_series(crate::widget::SeriesOptions {
            name: "B".into(),
            chart_type: crate::model::ChartType::Line,
            ..Default::default()
        });
        chart.set_data(
            b,
            vec![
                Bar::new(t0, 9.0, 12.0, 8.0, 10.0, 1.0),
                Bar::new(t1, 109.5, 111.125, 109.0, 110.0, 1.0),
            ],
        );
        let mut dialog = DataTableDialog::new();
        dialog.open();
        let mut h = Harness::builder()
            .with_size(vec2(1440.0, 900.0))
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, (dialog, actions): &mut (DataTableDialog, Vec<DataTableAction>)| {
                    let action = dialog.show(ui.ctx(), &chart);
                    if action != DataTableAction::None {
                        actions.push(action);
                    }
                },
                (dialog, Vec::new()),
            );
        h.run();
        let copy = |h: &mut Harness<'_, (DataTableDialog, Vec<DataTableAction>)>| {
            egui::Popup::close_all(&h.ctx);
            h.run();
            h.get_by_label("Copy").click();
            h.step();
            let [egui::OutputCommand::CopyText(tsv)] =
                h.output().platform_output.commands.as_slice()
            else {
                panic!("expected the table's clipboard output");
            };
            // Header and newest row.
            tsv.lines().take(2).collect::<Vec<_>>().join("\n")
        };
        assert_eq!(
            copy(&mut h),
            "time\topen\thigh\tlow\tclose\tvolume\tB\n\
             2024-01-02T01:00:00+00:00\t10.00\t10.00\t10.00\t10.00\t1\t110.00"
        );
        let choose = |h: &mut Harness<'_, (DataTableDialog, Vec<DataTableAction>)>,
                      role: Role,
                      label: &str| {
            if h.query_by_role_and_label(Role::CheckBox, "Source time")
                .is_none()
            {
                h.get_by_label("Columns").click();
                h.run();
            }
            h.get_by_role_and_label(role, label).click();
            h.run();
        };
        for label in ["B", "Display time", "Added series OHLC", "Source time"] {
            choose(&mut h, Role::CheckBox, label);
        }
        let export = |h: &mut Harness<'_, (DataTableDialog, Vec<DataTableAction>)>| {
            h.get_by_label("Export CSV").click();
            h.step();
            let Some(DataTableAction::Export(csv)) = h.state_mut().1.pop() else {
                panic!("expected a CSV export");
            };
            csv.lines().take(2).collect::<Vec<_>>().join("\n")
        };
        let expected = "display time\topen\thigh\tlow\tclose\tvolume\tB: open\tB: high\tB: low\n\
                        2024-01-02T02:00:00+01:00\t10.00\t10.00\t10.00\t10.00\t1\t109.500\t111.125\t109.000";
        assert_eq!(copy(&mut h), expected);
        assert_eq!(export(&mut h), expected.replace('\t', ","));
        // UNIX seconds reach the source time column of the table, Copy and Export CSV alike.
        choose(&mut h, Role::CheckBox, "Source time");
        choose(&mut h, Role::RadioButton, "UNIX timestamp");
        let expected = "time\tdisplay time\topen\thigh\tlow\tclose\tvolume\tB: open\tB: high\tB: low\n\
                        1704157200\t2024-01-02T02:00:00+01:00\t10.00\t10.00\t10.00\t10.00\t1\t109.500\t111.125\t109.000";
        assert_eq!(copy(&mut h), expected);
        assert_eq!(export(&mut h), expected.replace('\t', ","));
    }

    /// The dialog and Copy write prices as the data window writes them, for the main series, an
    /// added series on its scale and a price study: in thirty-seconds for an instrument quoted in
    /// them, with the thousands separator and in a host formatter. The chart's table and the
    /// dialog's CSV keep plain numbers.
    #[test]
    fn price_cells_read_as_the_data_window_and_exports_keep_plain_numbers() {
        use crate::model::{Instrument, PriceFraction};
        use egui::{Event, Modifiers, PointerButton, Pos2};
        #[derive(Clone)]
        struct Dollars;
        impl crate::scales::PriceFormatter for Dollars {
            fn format(&self, price: f64) -> String {
                format!("${price}")
            }
            fn clone_box(&self) -> Box<dyn crate::scales::PriceFormatter> {
                Box::new(self.clone())
            }
        }
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let bond = Instrument::new("ZB")
            .with_tick_size(1.0 / 32.0)
            .with_price_fraction(PriceFraction::ThirtySeconds);
        let coin = Instrument::new("BTC").with_tick_size(0.01);
        let coin_prices = [41_234_567.5, 41_300_000.25, 41_200_000.0, 41_250_000.75];
        let coin_plain = ["41234567.50", "41300000.25", "41200000.00", "41250000.75"];
        // (instrument, host formatter, open high low close, plain cells, cells as the chart
        // writes them, then Peer and the study, which repeat the close; a study takes no fraction)
        for (instrument, dollars, prices, plain, written) in [
            (
                bond,
                false,
                [117.5, 117.75, 117.25, 117.5],
                ["117.50000", "117.75000", "117.25000", "117.50000"],
                [
                    "117'16",
                    "117'24",
                    "117'08",
                    "117'16",
                    "117'16",
                    "117.50000",
                ],
            ),
            (
                coin.clone(),
                false,
                coin_prices,
                coin_plain,
                [
                    "41,234,567.50",
                    "41,300,000.25",
                    "41,200,000.00",
                    "41,250,000.75",
                    "41,250,000.75",
                    "41,250,000.75",
                ],
            ),
            (
                coin,
                true,
                coin_prices,
                coin_plain,
                [
                    "$41234567.5",
                    "$41300000.25",
                    "$41200000",
                    "$41250000.75",
                    "$41250000.75",
                    "$41250000.75",
                ],
            ),
        ] {
            let [open, high, low, close] = prices;
            let bar = |i| {
                Bar::new(
                    start + chrono::Duration::days(i),
                    open,
                    high,
                    low,
                    close,
                    7.0,
                )
            };
            let mut chart = Chart::new(BarData::from_bars((0..3).map(bar).collect()));
            chart.set_instrument(Some(instrument));
            let peer = chart.add_series(crate::widget::SeriesOptions {
                name: "Peer".into(),
                ..Default::default()
            });
            chart.set_data(peer, (0..3).map(bar).collect());
            chart.add_indicator(Box::new(crate::studies::ConfiguredStudy::new(Box::new(
                crate::studies::SMA::new(1),
            ))));
            crate::widget::test_frames::frame(&Context::default(), &mut chart, 1.0, vec![]);
            // The cells of a row: open, high, low, close, then Peer and the study at the close.
            let cells = |[open, high, low, close]: [&'static str; 4]| {
                [open, high, low, close, close, close]
            };
            let ctx = Context::default();
            let mut dialog = DataTableDialog::new();
            dialog.open();
            let mut frame = |chart: &Chart, events| {
                let mut action = DataTableAction::None;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
                        events,
                        ..Default::default()
                    },
                    |ui| action = dialog.show(ui.ctx(), chart),
                );
                let texts: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                            shape
                                .clip_rect
                                .contains_rect(Rect::from_min_size(text.pos, text.galley.size())),
                        )),
                        _ => None,
                    })
                    .collect();
                let commands = output.platform_output.commands.clone();
                output.drop_without_applying_deltas();
                (action, texts, commands)
            };
            frame(&chart, vec![]);
            // A formatter set while the dialog is open replaces the cells it shows.
            if dollars {
                chart.set_price_formatter(Some(std::sync::Arc::new(Dollars)));
            }
            let info = crate::ui::widget_bar::DataWindowInfo::from_chart(&chart);
            let mut expected = info.formatted_prices.clone().unwrap().to_vec();
            expected.push(info.series[0].value.clone().unwrap());
            expected.push(info.studies[0].formatted.clone().unwrap());
            assert_eq!(expected, written);
            frame(&chart, vec![]);
            let (_, texts, _) = frame(&chart, vec![]);
            let mut click = |label: &str| {
                let at = texts.iter().find(|(text, ..)| text == label).unwrap().1;
                frame(&chart, vec![Event::PointerMoved(at)]);
                frame(
                    &chart,
                    [true, false]
                        .map(|pressed| Event::PointerButton {
                            pos: at,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        })
                        .to_vec(),
                )
            };
            // Newest row first: time, open, high, low, close, volume, Peer, the SMA, then the
            // chart's volume study.
            let row = |text: &str| {
                let cells: Vec<String> = text
                    .lines()
                    .nth(1)
                    .unwrap()
                    .split('\t')
                    .map(str::to_owned)
                    .collect();
                [&cells[1..5], &cells[6..8]].concat()
            };
            for cell in &expected {
                assert!(
                    texts.iter().any(|(text, ..)| text == cell),
                    "{cell} in {texts:?}"
                );
            }
            // Open, high and low sit in view, each whole in its column.
            for cell in &expected[..3] {
                assert!(
                    texts.iter().all(|(text, _, whole)| text != cell || *whole),
                    "{cell} is cut"
                );
            }
            let (_, _, commands) = click("Copy");
            let [egui::OutputCommand::CopyText(tsv)] = commands.as_slice() else {
                panic!("expected the table's clipboard output: {commands:?}");
            };
            assert_eq!(row(tsv), expected);
            let (action, _, _) = click("Export CSV");
            let DataTableAction::Export(csv) = action else {
                panic!("expected a CSV export: {action:?}");
            };
            assert_eq!(row(&csv.replace(',', "\t")), cells(plain));
            assert_eq!(
                row(&chart.data_table().tsv(&(0..8).collect::<Vec<_>>())),
                cells(plain)
            );
        }
    }
}
