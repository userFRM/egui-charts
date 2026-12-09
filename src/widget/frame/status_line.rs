//! The main pane's status line: the symbol's title and marks, its quotes, the values of the
//! bar the readout selects and the rows of the studies, added series and anchored VWAP drawings
//! on the price pane.

use super::Chart;
use crate::chart::rendering::{self, SeriesAction, StudyAction};
use crate::model::Bar;
use crate::widget::SeriesId;
use egui::{Pos2, Rect, Ui};

/// The frame values the main pane's status line paints with.
pub(super) struct StatusLineFrame<'a> {
    /// The chart widget's rect: the status line ends short of its right edge, beside the link
    /// controls, and its backdrops take the background painted in it.
    pub(super) rect: Rect,
    /// The price pane's plot, whose top left corner the status line starts at.
    pub(super) price_rect: Rect,
    /// The chart response's id, which keys the status line's controls.
    pub(super) id: egui::Id,
    /// Indices of the studies drawn on the price pane.
    pub(super) study_indices: &'a [usize],
    /// The session that dates a compact readout's change; `None` without bars.
    pub(super) exchange_session: Option<&'a crate::model::ExchangeSessionProvider>,
    /// The previous session's close and the last close, for Last day change.
    pub(super) session_closes: Option<(f64, f64)>,
    /// The extended and overnight hours shaded under the status line.
    pub(super) extended_hours: &'a [(Rect, egui::Color32)],
}

/// What a click in the status line asks for, which the frame applies after painting, and the
/// status line's bottom.
pub(super) struct StatusLine {
    /// A study row's control.
    pub(super) study: Option<StudyAction>,
    /// A title or added series row control, with the series it acts on.
    pub(super) series: Option<(SeriesId, SeriesAction)>,
    /// The bottom of the status line's last row.
    pub(super) bottom: f32,
}

impl Chart {
    /// Paints the main pane's status line: the symbol, its status and quotes, the bar the
    /// readout selects with its studies' values, and the added series' and anchored VWAP
    /// drawings' rows. Without bars it shows every field that needs none.
    pub(super) fn show_status_line(
        &mut self,
        ui: &mut Ui,
        frame: &StatusLineFrame<'_>,
    ) -> StatusLine {
        let selected = self.readout_index.unwrap_or_else(|| {
            // The last bar with a value, before any whitespace bars at the end.
            let shown = self.state.shown();
            shown
                .iter()
                .rposition(|bar| !bar.is_whitespace())
                .unwrap_or(shown.len().saturating_sub(1))
        });
        // Before the first bar a whitespace bar stands in, which hides the fields that need one.
        let (bar, previous_close) = self
            .readout_bar_at(selected)
            .unwrap_or_else(|| (Bar::whitespace(chrono::DateTime::UNIX_EPOCH), None));
        let session_close = frame
            .exchange_session
            .filter(|_| self.config.compact_legend && self.config.compact_legend_day_change)
            .and_then(|session| self.readout_session_close(selected, session));
        let colors = self.main_style_colors();
        let timeframe = self.timeframe.map(|tf| tf.as_str()).unwrap_or_default();
        #[cfg(feature = "ui")]
        let order_quantity = self.order_quantity.take();
        #[cfg(feature = "ui")]
        let order_quantity_text = self.order_quantity_text.take();
        #[cfg(feature = "ui")]
        let order_presets = self.order_presets.take();
        // Trading prices market orders at the last price, so Buy and Sell need no quote.
        #[cfg(feature = "ui")]
        let last_price = order_quantity.and_then(|_| {
            crate::model::last_with_value(self.bars(SeriesId::MAIN)).map(|bar| bar.close)
        });
        #[cfg(not(feature = "ui"))]
        let last_price = None;
        let show_quote_boxes = self.config.show_quote_boxes;
        #[cfg(feature = "ui")]
        let show_quote_boxes = !std::mem::take(&mut self.trading_read_only) && show_quote_boxes;
        self.quote_buttons = self.main_series_visible
            && show_quote_boxes
            && rendering::quote_prices(self.quote.as_ref(), last_price).is_some();
        let mut legend = crate::widget::Legend::new(&self.symbol, &timeframe, &bar);
        let statuses: Vec<_> = self
            .legend_statuses
            .iter()
            .map(|(text, color, background)| crate::widget::LegendStatus {
                text,
                color: *color,
                background: *background,
            })
            .collect();
        let study_formatters: Vec<_> = self
            .study_ids
            .iter()
            .zip(self.rendered_studies().indicators())
            .map(|(id, study)| self.study_formatter(*id, study.value_format()))
            .collect();
        let raw_price_formatter = self.series_price_formatter(SeriesId::MAIN);
        legend.formatters = self.value_formatters(raw_price_formatter.as_deref());
        legend.study_formatters = &study_formatters;
        legend.study_ids = &self.study_ids;
        // The price map's separator, which leaves out one that reads as a decimal point.
        legend.thousands_sep = self.last_price_map.thousands_sep();
        legend.price_decimals = self.readout_price_decimals();
        legend.instrument = self.instrument();
        legend.badge = self.legend_badge.clone();
        legend.show_logo = self.config.show_legend_badge;
        legend.statuses = &statuses;
        legend.quote = self
            .quote
            .as_ref()
            .filter(|_| self.main_series_visible && show_quote_boxes && !self.config.quote_panel);
        legend.last_price = last_price
            .filter(|_| self.main_series_visible && show_quote_boxes && !self.config.quote_panel);
        legend.show_title = self.main_series_present && self.config.show_symbol_labels;
        legend.show_market_status = self.config.show_market_status;
        legend.replaying = self.replay_time().is_some();
        if legend.show_title && legend.show_market_status {
            // The quote's time is not a clock: it stops when quotes stop.
            let now = self.chart_time().unwrap_or_else(chrono::Utc::now);
            legend.session = rendering::exchange_session(
                self.instrument(),
                self.config.session_config.as_ref(),
                &self.display_timezone(),
                crate::model::Timeframe::Min1,
            )
            .market_session(now);
            if legend.session.is_some() && self.replay_time().is_none() {
                // Sessions change state on whole minutes.
                let seconds = now.timestamp().rem_euclid(60) as u64;
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(60 - seconds));
            }
        }
        legend.series_visible = self.main_series_visible;
        legend.show_settings = !self.settings_hidden;
        legend.title_as_description = self.config.title_as_description;
        // A whitespace bar has no values to show.
        let values = self.main_series_visible && !bar.is_whitespace();
        legend.show_ohlc = values && self.config.show_ohlc_info;
        legend.show_change = values && self.config.show_ohlc_change;
        legend.show_change_percent = values && self.config.show_ohlc_change_percent;
        legend.show_indicator_titles = self.config.show_indicator_labels;
        legend.show_indicator_inputs = self.config.show_indicator_inputs;
        legend.show_indicator_values = self.config.show_indicator_last_val;
        legend.day_change = frame
            .session_closes
            .filter(|_| values && self.config.show_last_day_change);
        legend.study_backdrop = self.config.indicator_backdrop();
        legend.extended_hours = frame.extended_hours;
        let background = |pos: Pos2| self.background_at(frame.rect, pos);
        legend.background = Some(&background);
        let inputs: Vec<_> = (0..self.study_ids.len())
            .map(|at| self.study_caption(at))
            .collect();
        legend.study_inputs = &inputs;
        legend.previous_close = previous_close;
        legend.compact = self.config.compact_legend;
        legend.session_close = session_close;
        legend.bar_index = selected;
        legend.studies = self.rendered_studies().indicators();
        // The added series in the price pane, hidden ones included so they can be shown again.
        let main_pane = self.main_series_pane();
        let series_rows: Vec<_> = self
            .price_series
            .iter()
            .filter(|item| self.series_pane(item.id) == Some(main_pane))
            .map(|item| {
                let row: Box<dyn crate::studies::Indicator> =
                    Box::new(self.series_legend(item, frame.price_rect));
                (item.id, row)
            })
            .collect();
        legend.series_rows = &series_rows;
        #[cfg(feature = "drawings")]
        let drawing_rows = self.drawing_rows_at(selected, |line| line.status_line);
        #[cfg(feature = "drawings")]
        {
            legend.drawing_rows = &drawing_rows;
        }
        legend.show_volume =
            values && self.chart_type.supports_volume() && self.config.show_legend_volume;
        #[cfg(feature = "ui")]
        {
            legend.quantity = order_quantity.map(|quantity| (quantity, order_quantity_text));
            legend.presets = order_presets;
        }
        let (
            (quote_action, study_settings, bottom, quantity, main_action, preset, series_row),
            panel,
        ) = ui
            .push_id(frame.id, |ui| {
                let result = legend.show_with_colors(
                    ui,
                    Rect::from_min_max(
                        frame.price_rect.min,
                        egui::pos2(
                            (frame.price_rect.right() - 48.0).min(frame.rect.right() - 100.0),
                            frame.price_rect.bottom(),
                        ),
                    ),
                    &colors,
                    Some(frame.study_indices),
                    if self.layout_link_controls {
                        frame.rect.right() - crate::widget::layout::LINK_CONTROLS_INSET
                    } else {
                        f32::INFINITY
                    },
                );
                let panel =
                    (self.config.quote_panel && self.main_series_visible && show_quote_boxes)
                        .then(|| rendering::quote_prices(self.quote.as_ref(), last_price))
                        .flatten()
                        .map(|prices| {
                            legend.show_quote_panel(
                                ui,
                                &colors,
                                frame.price_rect.shrink(8.0),
                                self.quote_panel_at.unwrap_or([0.5, 0.0]),
                                prices,
                                ui.scope_id().with("quote_panel"),
                            )
                        });
                (result, panel)
            })
            .inner;
        let quote_action = panel
            .as_ref()
            .and_then(|panel| panel.action)
            .or(quote_action);
        let quantity = panel.as_ref().and_then(|panel| panel.quantity).or(quantity);
        let preset = panel
            .as_ref()
            .and_then(|panel| panel.preset.clone())
            .or(preset);
        if let Some(panel) = panel {
            if let Some(place) = panel.moved {
                self.quote_panel_at = Some(place);
            }
            if panel.released {
                // Moving the panel is not undone, but its layout is saved again.
                self.history.edits += 1;
            }
        }
        if let Some(action) = quote_action {
            self.quote_action = Some(action);
        }
        #[cfg(feature = "ui")]
        if quantity.is_some() {
            self.quantity_clicked = quantity;
        }
        #[cfg(not(feature = "ui"))]
        let _ = quantity;
        #[cfg(feature = "ui")]
        if preset.is_some() {
            self.preset_chosen = preset;
        }
        #[cfg(not(feature = "ui"))]
        let _ = preset;
        StatusLine {
            study: study_settings,
            series: main_action
                .map(|action| (SeriesId::MAIN, action))
                .or(series_row),
            bottom,
        }
    }
}
