//! Frame rendering: the `show` entry points and the per-frame paint and interaction pass.

mod background;
mod sessions;

pub(super) use background::{background_at, paint_background};
#[cfg(feature = "studies")]
pub(super) use sessions::session_ranges;

use super::selection::hit_test_main_chart;
use super::{Chart, PrimitivePass, RightClickTarget, primitives};
use crate::chart::overlays::FootprintConfig;
use crate::chart::rendering::{self, ChartMapping, RenderContext, StyleColors};
use crate::data::{Footprint, FootprintView};
use crate::localization as l10n;
use crate::model::{AutoscaleMargins, ChartType, MarkerZOrder, PriceLine};
use crate::theme::ThemeExt;
use egui::{Pos2, Rect, Response, Sense, Ui, Vec2};

impl Chart {
    /// Prepares the main-series conflation groups for `bar_spacing` in logical points and
    /// `pixels_per_point` (the egui context's display scale), returning the bars per group.
    /// Call after supplying data and configuring
    /// [`conflation_threshold`](crate::config::ChartConfig::conflation_threshold), before showing
    /// a dense view at that spacing. Rendering also prepares lazily, using the same cache.
    ///
    /// Pan and hover reuse the groups. A changed grouping factor, price source or historical
    /// revision rebuilds them; appends and tail updates rebuild only the last existing group
    /// and any new groups. Only one factor is retained at a time. This reads the currently
    /// applied bars, including a replay cutoff; it does not poll a connected feed.
    /// Disabled conflation, numeric scales and price-based chart types return 1 and clear the groups.
    pub fn prepare_conflation(&mut self, bar_spacing: f32, pixels_per_point: f32) -> usize {
        let factor = if self.chart_type.is_time_independent()
            || self.state.time_scale().numeric_positions().is_some()
        {
            1
        } else {
            super::merge::factor(
                bar_spacing,
                pixels_per_point,
                self.config.conflation_threshold,
            )
        };
        let source = self.main_price_source();
        self.merge_groups.update(
            &self.state.data().bars,
            self.state.revision(),
            factor,
            source,
        );
        factor
    }

    /// Renders the chart with its studies and drawings, and handles pan, zoom,
    /// crosshair, keyboard shortcuts, the drawing tools and all visual elements
    /// configured in [`ChartConfig`](crate::config::ChartConfig).
    ///
    /// Overlay studies (moving averages, Bollinger Bands) are drawn on the main
    /// pane, any other visible study (RSI, MACD) in a pane below it with its
    /// x-axis aligned to the main pane; [`Chart::get_rendered_indicator_panes`]
    /// returns their layout. A chart built with a feed first asks it for what it needs and
    /// applies what it sent. Footprint readers and incremental studies are then brought up to
    /// date at once, and at most one other study per frame in full, the one that waited longest.
    ///
    /// On price-based types the time scale and reported indices count elements, one OHLC bar
    /// per brick, line, column or range bar. Each carries the last contributing bar's time.
    /// Studies use element OHLC on price-based types; time annotations follow element slots.
    /// Source-bar study results remain available through [`Self::indicators`].
    ///
    /// Reports the series summary and hovered bar values to accessibility clients. Native
    /// applications using `eframe` enable its `accesskit` feature to connect to screen readers.
    ///
    /// Returns an [`egui::Response`] for additional interaction handling.
    pub fn show(&mut self, ui: &mut Ui) -> Response {
        self.show_content(ui, None)
    }

    /// Keeps a cropped distribution's session and central levels readable at its visible edge.
    fn paint_profile_context(
        &self,
        ui: &Ui,
        mapping: &ChartMapping,
        span: std::ops::Range<f32>,
        session: chrono::DateTime<chrono::Utc>,
        levels: &[(&str, f64)],
        top: f32,
    ) {
        let left = span.start.max(mapping.rect.left());
        let right = span.end.min(mapping.rect.right());
        if right <= left {
            return;
        }
        let theme = ui.active_theme();
        let mut text = self.format_time(session);
        for &(name, price) in levels {
            let y = mapping.price_to_y(price);
            let direction = if y < mapping.rect.top() {
                "above"
            } else if y > mapping.rect.bottom() {
                "below"
            } else {
                ""
            };
            let formatter =
                self.series_label_formatter(super::SeriesId::MAIN, mapping.price.transform().mode);
            let value = mapping.price.label(
                mapping.price.transform().to_scale(price),
                rendering::axes::tag_decimals(&mapping.price, y),
                formatter.as_deref(),
            );
            text.push_str(&format!("\n{} {value}", l10n::text(ui.ctx(), name)));
            if !direction.is_empty() {
                text.push_str(&format!(" ({})", l10n::text(ui.ctx(), direction)));
            }
        }
        let target = Rect::from_x_y_ranges(left..=right, top..=mapping.rect.bottom())
            .intersect(mapping.rect);
        // Painted rows can own another tooltip, so use the same hit test as the rows.
        if ui.ctx().pointer_hover_pos().is_some_and(|pos| {
            target.contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        }) {
            egui::Tooltip::always_open(
                ui.ctx().clone(),
                ui.layer_id(),
                ui.scope_id().with(("profile_context", session)),
                target,
            )
            .show(|ui| {
                ui.label(&text);
            });
        }
        let painter = ui.painter().with_clip_rect(mapping.rect);
        if right - left < 40.0 {
            painter.with_clip_rect(target).text(
                Pos2::new((left + right) * 0.5, top),
                egui::Align2::CENTER_TOP,
                "i",
                egui::FontId::proportional(theme.text.label),
                theme.chart.axis_text,
            );
            return;
        }
        let galley = painter.layout(
            text,
            egui::FontId::proportional(theme.text.label),
            theme.chart.axis_text,
            (right - left - 12.0).max(1.0),
        );
        let pos = Pos2::new(right - galley.size().x - 6.0, top);
        painter.rect_filled(
            Rect::from_min_size(pos, galley.size()).expand(3.0),
            2.0,
            theme.chart.bg,
        );
        painter.galley(pos, galley, theme.chart.axis_text);
    }

    /// Draws a footprint in place of the price series, below studies, cursor and legend.
    /// Supply executions aggregated with the same clock as the chart's source bars.
    /// Bars without complete executions are drawn as candles. While cells would be too narrow to
    /// read, every bar is, merged per pixel column when zoomed out.
    /// Price-based chart types keep their normal series because their x-axis is not time.
    /// `config.studies` enables execution annotations with the `studies` feature;
    /// `config.statistics` reserves a per-bar table below the price pane.
    pub fn show_footprint(
        &mut self,
        ui: &mut Ui,
        flow: &Footprint,
        config: &FootprintConfig,
    ) -> Response {
        self.show_content(ui, Some((flow.into(), config)))
    }

    fn show_content(
        &mut self,
        ui: &mut Ui,
        footprint: Option<(FootprintView<'_>, &FootprintConfig)>,
    ) -> Response {
        #[cfg(feature = "drawings")]
        self.layered_drawings.clear();
        let footprint = footprint.filter(|_| self.replay.is_none());
        let theme = self.theme_override.clone();
        let _theme_scope = theme
            .as_ref()
            .map(|theme| crate::theme::ThemeScope::new(ui.ctx(), theme));
        let _font_scope = rendering::axes::AxisFontScope::new(
            ui.ctx(),
            self.config.axis_font_size,
            &self.config.axis_font_family,
        );
        let size = self.size;
        let show = |ui: &mut Ui| {
            if let Some(theme) = &theme {
                crate::theme::apply_to_style(ui.style_mut(), theme);
            }
            self.show_themed_content(ui, footprint)
        };
        // Keep the same UI scope when an override is cleared, preserving focus and widget state.
        match size {
            Some(size) => ui.allocate_ui(size, show).inner,
            None => ui.scope(show).inner,
        }
    }

    /// The statistics rows below a footprint: the host's, or the chart settings' on a volume
    /// footprint chart.
    fn footprint_statistics_rows(
        &self,
        host: Option<&FootprintConfig>,
    ) -> Option<Vec<crate::model::FootprintStatistic>> {
        match host {
            Some(config) => config.statistics.then(|| config.statistics_rows.clone()),
            None => (self.chart_type == ChartType::VolumeFootprint
                && self.chart_type_params.footprint_statistics)
                .then(|| self.chart_type_params.footprint_statistics_rows.clone()),
        }
    }

    fn show_themed_content(
        &mut self,
        ui: &mut Ui,
        footprint: Option<(FootprintView<'_>, &FootprintConfig)>,
    ) -> Response {
        self.follow_chart_theme(&ui.active_theme());
        self.pointer_dot = false;
        self.host_events.volume_map = None;
        self.host_events.touch_position = None;
        self.host_events.target = None;
        self.host_events.primitive_hit = None;
        self.readout_index = None;
        self.cover_annotation_hit();
        self.apply_config_scale_mode();
        #[cfg(feature = "studies")]
        self.sync_volume_study(ui.ctx());
        #[cfg(feature = "studies")]
        self.sync_price_target_studies();
        #[cfg(feature = "drawings")]
        self.sync_stored_drawings(ui.ctx());
        self.frame_clock = Some(super::change_marks::FrameClock::shown_in(ui.ctx()));
        // The pump keeps only requested series, so the open interest rows ask for theirs first.
        self.footprint_open_interest = self
            .footprint_statistics_rows(footprint.as_ref().map(|(_, config)| *config))
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| crate::chart::overlays::OPEN_INTEREST_ROWS.contains(row))
            });
        self.pump(ui.ctx());
        if let Some(wait) = self.refresh_studies(ui.input(|i| i.time)) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        self.show_elements();
        // Use this frame's displayed bars, including newly built price-based elements.
        #[cfg(feature = "drawings")]
        self.map_drawing_bars();
        // A crosshair set by time follows its bar when bars are evicted or loaded in front.
        if let Some(period) = self.synced_crosshair_period {
            self.set_synced_crosshair_for_series(
                self.synced_crosshair_series,
                Some(period),
                self.synced_crosshair_price,
            );
            if self.synced_crosshair_bar_idx.is_none() {
                self.last_crosshair = None;
            }
        }
        if let Some(wait) = self.refresh_element_studies(ui.input(|i| i.time)) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        // Value-format edits, undo and pasted studies can leave a study another formatter.
        self.sync_study_formatters();
        self.sync_primitives(ui.ctx());
        let frame = ui.ctx().cumulative_frame_nr();
        let width = ui.available_width();
        let resized = self
            .last_layout
            .is_none_or(|(previous, changed)| previous != width || changed == frame);
        let previous_axis_width = self.measured_axis_width;
        self.last_rendered_indicator_panes.clear();
        self.sync_panes();
        for pane in &mut self.pane_layout.panes {
            pane.rect = Rect::NOTHING;
        }
        // Panes share the available height and the lowest time axis.
        let has_panes = self.has_panes();
        let footprint_range = self
            .footprint_history_by_view
            .then(|| self.state.visible_range());
        let response = if has_panes {
            self.show_with_panes(ui, footprint)
        } else {
            let response = self.show_internal(ui, None, None, footprint);
            if let Some(main) = self
                .pane_layout
                .panes
                .iter_mut()
                .find(|pane| pane.id == super::PaneId::MAIN)
            {
                main.rect = response.rect;
            }
            response
        };
        // After every pane, so that a mark is one stroke above all of them, with the Magic
        // cursor's emoji and wand above the marks.
        #[cfg(feature = "drawings")]
        {
            self.pointer_dot |= self.cursor_modes.render(ui);
        }
        // The Dot and Magic cursors hide the pointer only where their dot or wand stands in for
        // it: elsewhere on the chart (an axis, an open menu, a held readout, an empty plot) the
        // arrow stays.
        if !self.pointer_dot
            && ui.rect_contains_pointer(response.rect)
            && ui.ctx().output(|o| o.cursor_icon) == egui::CursorIcon::None
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        }
        self.menu_open = false;
        #[cfg(feature = "ui")]
        {
            self.touch_order_armed = false;
        }
        if !self.chart_type.is_time_independent() {
            let source_marks = self.mark_source.as_ref().map(|source| &source.page);
            let mut coords = self.get_chart_mapping();
            coords.start_idx = 0;
            let baseline = if has_panes {
                response.rect.bottom() - self.time_axis_height().min(response.rect.height())
            } else {
                coords.rect.bottom()
            };
            coords.rect.max.y = baseline;
            // Source pages cover the view; host lists are windowed before cloning or formatting.
            // Keys keep each badge's interaction stable as the view moves.
            let (from, to) = super::marks::window(self.state.shown(), &coords, coords.rect);
            let mut events: Vec<_> = self
                .events
                .within(from, to)
                .into_iter()
                .map(|index| (index, self.events[index].clone()))
                .collect();
            let mut key = self.events.len();
            if let Some(source) = source_marks {
                events.extend(
                    source
                        .time_scale_marks
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(index, event)| (key + index, event)),
                );
                key += source.time_scale_marks.len();
            }
            let typed_count = self.time_scale_events.len();
            let typed = self
                .time_scale_events
                .within(from, to)
                .into_iter()
                .map(|index| (key + index, &self.time_scale_events[index]))
                .chain(source_marks.into_iter().flat_map(|page| {
                    page.events
                        .iter()
                        .enumerate()
                        .map(move |(index, event)| (key + typed_count + index, event))
                }));
            let mut breaks = Vec::new();
            for (key, event) in typed {
                if event.kind == crate::model::EventKind::Earnings
                    && self.event_visibility.show_earnings_breaks
                {
                    breaks.push(event.time);
                }
                if self.event_visibility.shows(event.kind) {
                    let mut marker = crate::model::Marker::event(event.time, event.kind.label())
                        .with_shape(crate::model::MarkerShape::Circle)
                        .with_id(&event.id)
                        .with_tooltip(format!("{}\n{}", event.title, event.details));
                    if event.kind == crate::model::EventKind::News {
                        marker = marker
                            .with_shape(crate::model::MarkerShape::Diamond)
                            .with_color(ui.active_theme().ui.accent);
                    }
                    events.push((key, marker));
                }
            }
            rendering::render_event_breaks(ui, &breaks, self.state.shown(), &coords);
            if let Some(id) = rendering::render_event_badges(
                ui,
                events.iter().map(|(key, event)| (*key, event)),
                self.state.shown(),
                &coords,
                baseline,
            ) {
                self.event_click = Some(id);
            }
        }
        if self.last_rendered_price_rect.width() > 1.0
            && self
                .last_layout
                .is_none_or(|(previous, _)| previous != width)
        {
            self.last_layout = Some((width, frame));
        }
        if (self.measured_axis_width - previous_axis_width).abs() > 0.5 {
            let old_width = self.last_rendered_price_rect.width();
            let new_width = self
                .calculate_layout_rects(response.rect)
                .price_rect
                .width();
            // Sizing passes follow the same zoom policy as the viewport resize.
            if (!resized
                || self.desired_visible_bars.is_some_and(|count| count > 0)
                || self
                    .chart_options
                    .time_scale
                    .lock_visible_time_range_on_resize)
                && previous_axis_width > 0.0
                && old_width >= 2.0
                && new_width >= 2.0
            {
                self.state
                    .time_scale_mut()
                    .keep_slots_on_resize(old_width, new_width);
                // The rerun pass must not resize the scale again from the old width.
                self.prev_width = Some(new_width);
            }
            ui.ctx().request_discard("Chart measured its axis labels");
        }
        // The pass that is shown ends the refits of a range set before the first layout.
        if self.prev_width.is_some() && !ui.ctx().will_discard() {
            self.pending_visible_range = None;
        }
        self.restore_history_view(ui.ctx());
        // The pump saw the pre-input range. Page only if the settled view needs different bars.
        if footprint_range.is_some_and(|before| before != self.state.visible_range())
            && !ui.ctx().will_discard()
            && self.can_scroll_prepared_footprints()
        {
            self.scroll_footprints();
        }
        self.record_host_events(ui);
        let needs_info = response.clicked()
            || response.double_clicked()
            || response.triple_clicked()
            || response.gained_focus()
            || response.changed()
            || ui
                .ctx()
                .accesskit_node_builder(response.id, |_| ())
                .is_some();
        #[cfg(debug_assertions)]
        let needs_info = needs_info || ui.ctx().global_style().debug.show_interactive_widgets;
        if needs_info {
            // Translation callbacks must run outside the context locks held by widget_info.
            let info = self.accessibility_info(ui.ctx(), response.enabled());
            response.widget_info(|| info.clone());
        }
        // Within the frame of the edit, in case it is the last.
        #[cfg(feature = "drawings")]
        self.save_stored_drawings();
        #[cfg(feature = "drawings")]
        {
            let mut layers: std::collections::HashMap<_, Vec<_>> = std::collections::HashMap::new();
            for (layer, before, range) in std::mem::take(&mut self.layered_drawings) {
                layers.entry(layer).or_default().push((before, range));
            }
            for (layer, moves) in layers {
                primitives::move_shapes_before(ui.ctx(), layer, &moves);
            }
        }
        response
    }

    /// Pulses at the last price of a line-based chart as its `last_price_animation` asks, and
    /// keeps repainting while a visible pulse runs. `line_gradient` is the span of a Line chart
    /// drawn in a gradient.
    fn paint_last_price_pulse(
        &self,
        painter: &egui::Painter,
        price_rect: Rect,
        coords: &ChartMapping,
        line_gradient: Option<(f32, f32)>,
    ) {
        use crate::model::LastPriceAnimation;
        let styles = &self.chart_type_params.styles;
        let animation = styles.last_price_animation;
        let Some(index) = self
            .state
            .shown()
            .iter()
            .rposition(|bar| !bar.is_whitespace())
        else {
            return;
        };
        let last = &self.state.shown()[index];
        let price = self
            .main_price_source()
            .compute(last.open, last.high, last.low, last.close);
        let share = rendering::candles::gradient_share(
            line_gradient,
            self.state
                .time_scale()
                .idx_to_coord(index, price_rect.min.x, price_rect.width()),
        );
        let Some(color) = rendering::candles::line_color_at(
            self.chart_type,
            styles,
            self.chart_type_params.baseline,
            &coords.price,
            price_rect,
            price,
            last,
            share,
        )
        .filter(|_| animation != LastPriceAnimation::Disabled) else {
            return;
        };
        super::series::paint_last_price_pulse(
            painter,
            price_rect,
            Pos2::new(coords.idx_to_x(index), coords.price.price_to_y(price)),
            color,
            animation,
            (last.time, price),
            &self.last_price_pulse,
        );
    }

    /// Internal rendering method that orchestrates all modules
    pub(crate) fn show_internal(
        &mut self,
        ui: &mut Ui,
        shared_time_axis: Option<Rect>,
        shared_plot: Option<&Response>,
        footprint: Option<(FootprintView<'_>, &FootprintConfig)>,
    ) -> Response {
        let primary_side = self.primary_axis_side();
        let show_left_axis = primary_side == Some(crate::model::AxisSide::Left);
        let show_right_axis = primary_side == Some(crate::model::AxisSide::Right);
        let main_pane = self.main_series_pane();
        let order = self.main_series_order().to_vec();
        #[cfg(feature = "drawings")]
        let layered = self
            .drawings
            .drawings
            .iter()
            .any(|d| d.series_layer.is_some());
        // Register the icon loader once per context, and the general SVG loader for UI images.
        #[cfg(feature = "icons")]
        {
            let ctx = ui.ctx().clone();
            let loaders_installed = egui::Id::unique("egui_charts::image_loaders_installed");
            if !ctx.data(|d| d.get_temp::<bool>(loaders_installed).unwrap_or(false)) {
                #[cfg(feature = "ui")]
                egui_extras::install_image_loaders(&ctx);
                crate::icons::install_loader(&ctx);
                ctx.data_mut(|d| d.insert_temp(loaders_installed, true));
            }
        }

        // Reset zoom_just_applied flag at the start of each frame
        self.zoom_just_applied = false;

        // A right-click result lives for exactly one frame: clear any stale
        // capture so a target that is never drained does not reappear later.
        self.right_click = None;
        #[cfg(feature = "ui")]
        {
            self.touch_order = None;
        }

        let available_size = ui.available_size();
        let (mut response, mut painter) =
            ui.allocate_painter(available_size, Sense::click_and_drag());
        let rect = response.rect;

        if let Some(axis) = shared_time_axis {
            painter.set_clip_rect(ui.clip_rect().intersect(if rect.height() == 0.0 {
                axis
            } else {
                rect.union(axis)
            }));
            response = response.union(ui.interact(
                axis,
                response.id.with("shared_time_axis"),
                Sense::click_and_drag(),
            ));
        }
        let mut layout = self.pane_layout_rects(
            rect,
            self.config.show_time_labels && shared_time_axis.is_none(),
        );
        if rect.height() == 0.0
            && let Some(axis) = shared_time_axis
        {
            layout.price_rect = Rect::from_x_y_ranges(axis.x_range(), rect.y_range());
            layout.volume_rect = Rect::NOTHING;
            layout.legend_rect = Rect::NOTHING;
        }
        let time_axis_top = shared_time_axis.map_or(layout.price_rect.bottom(), |axis| axis.top());
        let statistics_rows =
            self.footprint_statistics_rows(footprint.as_ref().map(|(_, config)| *config));
        let open_interest_rows = crate::chart::overlays::OPEN_INTEREST_ROWS;
        // Rows without open interest are left out, as the table leaves them out.
        let statistics_rows = statistics_rows
            .map(|mut rows| {
                if self.open_interest_points().is_empty() {
                    rows.retain(|row| !open_interest_rows.contains(row));
                }
                rows
            })
            .filter(|rows| !rows.is_empty());
        let statistics_rect = statistics_rows
            .as_deref()
            .filter(|_| !self.chart_type.is_time_independent() && self.main_series_visible)
            .map(|rows| {
                let bottom = layout.price_rect.bottom();
                let height =
                    (rows.len() as f32 * 12.0 + 4.0).min(layout.price_rect.height().max(0.0) * 0.4);
                layout.price_rect.max.y -= height;
                if self.shows_volume() {
                    layout.volume_rect =
                        super::volume::overlay_rect(layout.price_rect, &self.config);
                }
                Rect::from_min_max(
                    Pos2::new(layout.price_rect.left(), layout.price_rect.bottom()),
                    Pos2::new(layout.price_rect.right(), bottom),
                )
            });
        // The TPO statistics strip takes the foot of the price pane, above the time axis.
        let pane_height = layout.price_rect.height();
        let tpo_strip = statistics_rect
            .is_none()
            .then(|| self.tpo_statistics_strip_height(pane_height, footprint.is_some()))
            .flatten()
            .map(|height| {
                let foot = layout
                    .price_rect
                    .with_min_y(layout.price_rect.bottom() - height);
                let id = response.id.with("tpo_statistics_strip");
                let edge = self.tpo_statistics_strip_handle(ui, id, foot, pane_height);
                // A drag this frame moved the edge.
                let height = self
                    .tpo_statistics_strip_height(pane_height, footprint.is_some())
                    .unwrap_or(height);
                layout.price_rect.max.y -= height;
                if self.shows_volume() {
                    layout.volume_rect =
                        super::volume::overlay_rect(layout.price_rect, &self.config);
                }
                (foot.with_min_y(layout.price_rect.bottom()), edge)
            });
        // The strip's edge owns its whole gesture, also once the drag has moved the edge.
        let tpo_strip_interaction = tpo_strip.as_ref().is_some_and(|(_, edge)| {
            edge.is_pointer_button_down_on() || edge.drag_stopped() || edge.clicked()
        });
        let chart_rect = layout.price_rect;

        self.handle_secondary_axes(ui, rect, chart_rect);
        let chart_width = chart_rect.width();

        // CRITICAL: Apply TimeScale width configuration BEFORE any zoom operations
        // This ensures apply_constraints() inside zoom() uses the correct self.width
        // to calculate constraint bounds. Without this, drawings drift during zoom
        // because constraints are calculated with stale width values.
        self.apply_timescale_config(chart_width);
        self.advance_scroll_animation(ui);

        let navigation_rect = self.navigation_rect(ui, chart_rect);
        let navigation = navigation_rect
            .filter(|_| self.navigation_visible(ui, chart_rect))
            .map(|nav| {
                (
                    nav,
                    self.interact_navigation(ui, nav, chart_rect, response.id),
                )
            });
        let at_live_edge = self.state.time_scale().is_at_live_edge();
        let realtime_rect = (self.config.show_realtime_btn
            && !self.state.data().is_empty()
            && !at_live_edge)
            .then(|| {
                rendering::realtime_button_rect(
                    chart_rect,
                    self.config.realtime_button_size,
                    self.config.realtime_button_pos,
                    navigation_rect.filter(|_| {
                        self.config.navigation_buttons != crate::config::NavigationButtons::Never
                    }),
                )
            })
            .flatten();
        let realtime_interaction = realtime_rect.is_some_and(|button| {
            ui.input(|input| {
                (input.pointer.any_down() || input.pointer.any_released())
                    && input
                        .pointer
                        .press_origin()
                        .or_else(|| input.pointer.hover_pos())
                        .is_some_and(|pos| button.contains(pos))
            })
        });
        let navigation_interaction = navigation_rect.is_some_and(|nav| {
            self.config.navigation_buttons != crate::config::NavigationButtons::Never
                && !self.state.data().is_empty()
                && ui
                    .input(|i| {
                        i.pointer
                            .press_origin()
                            .or_else(|| i.pointer.hover_pos())
                            .filter(|_| i.pointer.any_down() || i.pointer.any_released())
                    })
                    .is_some_and(|p| {
                        (0..8).any(|index| self.navigation_button_rect(ui, nav, index).contains(p))
                    })
        });
        // A button owns the whole gesture, including a drag that leaves the row. The chart's
        // own response goes back to the caller; the gesture handlers see a hover-only one.
        // The other panes stand in for a price frame without height in what the caller gets.
        let mut shown = shared_plot
            .filter(|_| rect.height() == 0.0)
            .map_or_else(|| response.clone(), |plot| response.union(plot.clone()));
        if self.pane_collapse_click(ui.ctx()) {
            response.flags.remove(egui::response::Flags::CLICKED);
            shown.flags.remove(egui::response::Flags::CLICKED);
        }
        let axis_corner = Rect::from_min_max(
            Pos2::new(
                if show_right_axis {
                    chart_rect.right()
                } else {
                    rect.left()
                },
                time_axis_top,
            ),
            Pos2::new(
                if show_right_axis {
                    rect.right()
                } else {
                    chart_rect.left()
                },
                time_axis_top + crate::styles::sizing::chart::BOTTOM_PADDING_WITH_TIME,
            ),
        );
        #[cfg(feature = "drawings")]
        let eraser_mode = self.drawings.eraser_mode;
        #[cfg(not(feature = "drawings"))]
        let eraser_mode = false;
        #[cfg(feature = "drawings")]
        let drawing_tool_active = self.drawings.active_tool.is_some();
        #[cfg(not(feature = "drawings"))]
        let drawing_tool_active = false;
        // A drawing tool or the eraser owns the plot's drags, so it ends box-zoom mode.
        if drawing_tool_active || eraser_mode {
            self.zoom_mode_active = false;
        }
        #[cfg(not(feature = "drawings"))]
        let (is_drawing_interaction, drawing_gesture, edit_interaction) = (false, false, false);
        #[cfg(feature = "drawings")]
        if self.drawings.selection_area().is_some_and(|area| {
            area.pane
                .is_some_and(|id| self.pane_index(super::PaneId(id)).is_none())
        }) {
            self.drawings.cancel_curr_drawing();
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drawings.end_selection_area();
            }
        }
        // A Ctrl or Command press on empty space arms a selection area, which only a drag starts.
        #[cfg(feature = "drawings")]
        let box_selection = self.drawings.box_selection_input(ui);
        // The plot column of every pane, where the pointer drives their shared crosshair and marks.
        let hover_rect = Rect::from_min_max(
            Pos2::new(
                chart_rect.left(),
                self.pane_layout
                    .panes
                    .iter()
                    .map(|pane| pane.rect.top())
                    .fold(chart_rect.top(), f32::min),
            ),
            Pos2::new(chart_rect.right(), time_axis_top),
        );
        // A mark owns its gesture, so a drag paints rather than pans or moves a drawing. A press
        // on another pane reaches that pane's plot, which time navigation reads below as well.
        let mark_response =
            shared_plot.map_or_else(|| response.clone(), |plot| response.union(plot.clone()));
        #[cfg(feature = "drawings")]
        let marking = self.cursor_modes.marks(
            ui,
            &mark_response,
            hover_rect,
            !eraser_mode
                && self.chart_options.crosshair.style
                    == crate::config::CrosshairStyle::Demonstration,
            !box_selection
                && !drawing_tool_active
                && self.drawings.dragging_handle.is_none()
                && self.drawings.text_editor.is_none()
                && self.drawings.curr_drawing.is_none()
                && !self.zoom_mode_active
                && !navigation_interaction
                && !realtime_interaction
                && !tpo_strip_interaction,
        );
        // Before the empty-chart return below, so that a trail keeps fading on every frame.
        #[cfg(feature = "drawings")]
        {
            self.cursor_modes.update(ui.input(|input| input.stable_dt));
            self.cursor_modes.follow(
                (!eraser_mode).then_some(self.chart_options.crosshair.style),
                mark_response
                    .interact_pointer_pos()
                    .filter(|pos| marking && hover_rect.contains(*pos)),
                marking && ui.input(|input| input.pointer.primary_down()),
            );
            // The layout changes this chart's rect, so its Alt click must leave no mark there.
            if self.layout_alt_click.is_some()
                && mark_response.clicked_by(egui::PointerButton::Primary)
                && self.cursor_modes.alt_clicked(&mark_response)
            {
                self.layout_alt_click = Some(true);
                self.cursor_modes.move_pointer(None);
            }
        }
        // Without drawing support nothing marks the plot, but an Alt (Option) click on a grid
        // chart's plot still maximizes or restores it and, like a mark, keeps the selection.
        #[cfg(not(feature = "drawings"))]
        let marking = self.layout_alt_click.is_some()
            && !self.zoom_mode_active
            && !navigation_interaction
            && !realtime_interaction
            && !tpo_strip_interaction
            && mark_response.clicked_by(egui::PointerButton::Primary)
            && mark_response
                .interact_pointer_pos()
                .is_some_and(|pos| hover_rect.contains(pos))
            && ui.input(|i| i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.command);
        #[cfg(not(feature = "drawings"))]
        if marking {
            self.layout_alt_click = Some(true);
        }
        // The gestures that own the pointer wherever they began.
        #[cfg(feature = "drawings")]
        let edit_gesture = marking
            || self.drawings.dragging_handle.is_some()
            || self.drawings.text_editor.is_some()
            || self.drawings.curr_drawing.is_some()
            || self.drawings.partial_erase.is_some()
            // A modified eraser press owns the drag even when it starts beside a stroke.
            || (self.drawings.eraser_mode && ui.input(|i| i.modifiers.ctrl || i.modifiers.command))
            || ui
                .input(|i| i.pointer.press_origin().or_else(|| i.pointer.hover_pos()))
                .is_some_and(|origin| {
                    self.drawings
                        .selected_ids()
                        .any(|id| self.drawings.hit_test_handle_by_id(origin, id).is_some())
                        || self.drawings.hit_test(origin).is_some_and(|id| {
                            self.drawings
                                .drawings
                                .iter()
                                .any(|d| d.id == id && self.drawings.accepts_user_edits(d))
                        })
                });
        #[cfg(feature = "drawings")]
        let drawing_gesture = drawing_tool_active || edit_gesture;
        #[cfg(feature = "drawings")]
        let edit_interaction = box_selection || edit_gesture;
        #[cfg(feature = "drawings")]
        let is_drawing_interaction = box_selection || drawing_gesture;
        let show_price_button =
            self.config.show_plus_button && !eraser_mode && !is_drawing_interaction;
        let show_axis_settings =
            !self.settings_hidden && (!self.layout_inactive || ui.rect_contains_pointer(rect));
        let price_button_interaction = cfg!(feature = "icons")
            && (show_right_axis || show_left_axis)
            && show_price_button
            && ui.input(|input| {
                (input.pointer.any_down() || input.pointer.any_released())
                    && input
                        .pointer
                        .press_origin()
                        .or(input.pointer.hover_pos())
                        .is_some_and(|pos| {
                            self.axis_hover.is_some_and(|(_, tag)| {
                                rendering::axes::crosshair_price_button_rect(tag).contains(pos)
                            })
                        })
            });
        let axis_interaction = cfg!(feature = "icons")
            && (show_right_axis || show_left_axis)
            && (price_button_interaction
                || (show_axis_settings
                    && ui.input(|input| {
                        (input.pointer.any_down() || input.pointer.any_released())
                            && input
                                .pointer
                                .press_origin()
                                .or(input.pointer.hover_pos())
                                .is_some_and(|pos| axis_corner.contains(pos))
                    })));
        let touch_readout_interaction = self.handle_touch_crosshair(
            ui,
            shown.id,
            hover_rect,
            price_button_interaction,
            is_drawing_interaction
                || eraser_mode
                || navigation_interaction
                || realtime_interaction
                || tpo_strip_interaction
                || (axis_interaction && !price_button_interaction)
                || self.menu_open
                || egui::Popup::is_any_open(ui.ctx())
                || self.state.data().is_empty(),
        );
        let touch_readout = super::interaction::touch_crosshair(ui, shown.id);
        // A touch that draws or erases follows the finger, as a pointer does.
        let touch_tracking = touch_readout.tracking(&self.chart_options.tooltip)
            && !is_drawing_interaction
            && !eraser_mode;
        if touch_tracking {
            self.host_events.touch_position = Some(None);
        }
        let mut readout_flags = egui::response::Flags::empty();
        if touch_tracking {
            // A contact that activated the readout owns its release as well as its moves.
            readout_flags |= egui::response::Flags::LONG_TOUCHED;
            if touch_readout.owns_gesture {
                readout_flags |= egui::response::Flags::CLICKED
                    | egui::response::Flags::DRAGGED
                    | egui::response::Flags::DRAG_STARTED;
            }
            response.flags.remove(readout_flags);
            shown.flags.remove(readout_flags);
        }
        if navigation_interaction
            || realtime_interaction
            || tpo_strip_interaction
            || axis_interaction
        {
            response = ui.interact(
                Rect::NOTHING,
                response.id.with("navigation_input"),
                Sense::hover(),
            );
            response.rect = rect;
        }

        // The plots of the other panes drive time navigation as the price plot does.
        let mut time_response =
            shared_plot.map_or_else(|| response.clone(), |plot| response.union(plot.clone()));
        time_response.flags.remove(readout_flags);

        // Request focus on hover for keyboard shortcuts
        self.request_focus_if_needed(&mut time_response);

        // Handle keyboard shortcuts
        let presses = |events: &[egui::Event]| {
            use egui::Key::{Enter, Space};
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: Enter | Space,
                            pressed: true,
                            ..
                        }
                    )
                })
                .count()
        };
        // `raw` keeps the presses a host dispatched before showing the chart; only `events` has
        // those it added itself.
        let pressed = ui.input(|i| presses(&i.raw.events).max(presses(&i.events)));
        self.handle_keyboard_shortcuts(ui, &time_response, chart_width, chart_rect.min.x);
        // egui reads Enter or Space on the focused chart as a click. A key a shortcut took, such as
        // Enter finishing a path, is not also a click at the pointer, nor are the repeats of a held
        // key that came with it.
        if ui.input(|i| presses(&i.events)) < pressed {
            for taken in [&mut response, &mut shown, &mut time_response] {
                taken
                    .flags
                    .remove(egui::response::Flags::FAKE_PRIMARY_CLICKED);
            }
        }
        // Handle tracking mode, after the keys: one a shortcut took is not a click that ends it.
        self.handle_tracking_mode(ui, &time_response);
        // The market order keys press the buttons of the frame the user saw; this frame sets
        // the flag again where it draws them.
        self.quote_buttons = false;

        // Taken after the shortcuts: a key can remove a study and shift the ones after it.
        let study_indices: Vec<_> = self
            .study_ids
            .iter()
            .enumerate()
            .filter(|(_, id)| {
                !self.indicators_hidden
                    && !self.hides_editable_study(**id)
                    && self.series_pane(**id) == Some(main_pane)
            })
            .map(|(idx, _)| idx)
            .collect();

        // Calculate visible bars
        let logical_range = self.state.time_scale().visible_logical_range();
        let visible_bars = logical_range.length().ceil() as usize;
        self.last_visible_bars = visible_bars;

        // Show grabbing cursor during panning
        self.set_panning_cursor(ui, &time_response);

        // Define axis rects
        let price_axis_rect = self
            .pane_scale_axes(main_pane, rect, chart_rect)
            .find(|(key, _)| *key == super::PaneScale::Named(self.main_series_scale))
            .map_or(Rect::NOTHING, |(_, axis)| {
                Rect::from_x_y_ranges(axis.x_range(), chart_rect.y_range())
            });
        let time_axis_rect = shared_time_axis.unwrap_or_else(|| {
            Rect::from_min_max(
                Pos2::new(chart_rect.min.x, chart_rect.max.y),
                Pos2::new(chart_rect.max.x, rect.max.y),
            )
        });
        // Below any footprint statistics rows, which the interaction rect above includes.
        self.time_axis_rect = Rect::from_min_size(
            Pos2::new(time_axis_rect.left(), time_axis_top),
            Vec2::new(
                time_axis_rect.width(),
                self.time_axis_height()
                    .min(time_axis_rect.bottom() - time_axis_top),
            ),
        );

        let view_before_input = self.time_scale_view();
        // Handle double-click to reset axes
        self.handle_double_click(&time_response, time_axis_rect);

        // A selected tool places drawings in the plot only, so a press on the main price axis or
        // the time axis zooms that axis, as a study pane's axis does.
        let axis_press = ui
            .input(|i| i.pointer.press_origin().or_else(|| i.pointer.hover_pos()))
            .is_some_and(|pos| price_axis_rect.contains(pos) || time_axis_rect.contains(pos));
        let owns_drag =
            touch_readout_interaction || edit_interaction || (drawing_tool_active && !axis_press);
        // The price axis: a drawing or a touch readout that owns the drag keeps it, as on the plot.
        let mut axis_response = time_response.clone();
        if owns_drag {
            axis_response.flags.remove(egui::response::Flags::DRAGGED);
        }
        let price_axis_gestures = self.price_axis_gestures(ui, &axis_response, price_axis_rect);
        if price_axis_gestures.reset {
            self.state.price_scale_mut().reset();
        }

        // Handle mouse wheel for zoom/scroll
        // Block pan/zoom when drawing tool is active OR when manipulating a drawing
        let time_based = !self.chart_type.is_time_independent();
        let show_volume = self.shows_volume();
        self.handle_mouse_wheel(
            ui,
            &time_response,
            chart_width,
            chart_rect.min.x,
            price_axis_rect,
        );

        // Handle pinch-to-zoom for touch/trackpad gestures
        self.handle_pinch_zoom(ui, &time_response, chart_width, chart_rect.min.x);

        // Handle drag to pan (blocked when interacting with drawings)
        self.handle_drag_pan(
            ui,
            &time_response,
            price_axis_rect,
            time_axis_rect,
            chart_rect.min.x,
            owns_drag,
        );

        // Apply kinetic scrolling
        self.apply_kinetic_scroll(ui);

        // Handle box zoom (only when zoom mode is active from toolbar)
        // Right-click is reserved for context menu, zoom uses left-click when mode is active
        self.zoom_just_applied = self.handle_box_zoom(
            ui,
            &time_response,
            chart_rect,
            chart_width,
            self.zoom_mode_active,
            owns_drag,
        );
        if self.time_scale_view() != view_before_input {
            // Pointer navigation replaces an undo still waiting for its bars or axis width.
            self.history.clear_view_restore();
        }
        // Box zoom applies to one selection.
        if self.zoom_just_applied {
            self.zoom_mode_active = false;
        }

        // The zoom-in cursor over the plots, where a press starts a selection, and while one runs.
        let selection_plot = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|pos| self.box_zoom_plot(pos, chart_rect).is_some());
        if self.zoom_mode_active
            && (self.box_zoom.active || (time_response.hovered() && selection_plot))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
        }
        // Axes that a drag would zoom show its direction, keeping the axis where it began.
        // The drawing manager may override the cursor below. The other panes' plots take the
        // plot's cursor too.
        else if time_response.hovered() {
            let at = ui
                .input(|i| i.pointer.press_origin().or(i.pointer.hover_pos()))
                .filter(|_| !owns_drag);
            let cursor = match at {
                Some(pos) if price_axis_rect.contains(pos) => self.price_axis_cursor(),
                Some(pos) if time_axis_rect.contains(pos) => self.time_axis_cursor(),
                _ => self.plot_cursor(),
            };
            ui.ctx().set_cursor_icon(cursor);
        }

        // Draw background (solid or gradient)
        if rect.height() == 0.0
            && let Some(axis) = shared_time_axis
        {
            self.draw_background(
                ui.painter(),
                Rect::from_min_max(rect.min, Pos2::new(rect.right(), axis.bottom())),
            );
        }
        self.draw_background(&painter, rect);
        if let Some(axis) = shared_time_axis {
            self.draw_background(
                &painter,
                Rect::from_min_max(
                    Pos2::new(rect.left(), axis.top()),
                    Pos2::new(rect.right(), axis.bottom()),
                ),
            );
        }

        self.pump_signals(ui.ctx());
        self.pump_targets(ui.ctx());
        #[cfg(feature = "drawings")]
        self.pump_posts(ui.ctx());

        // Draw watermark overlay (if enabled)
        self.draw_watermark(ui, &painter, chart_rect);
        if let Some(watermark) = self
            .pane_layout
            .panes
            .iter()
            .find(|pane| pane.id == main_pane)
            .and_then(|pane| pane.watermark.as_ref())
        {
            rendering::render_watermark(ui, &painter, chart_rect, watermark);
        }

        if self.state.data().is_empty() && self.state.shown().is_empty() {
            self.last_hover_bar_idx = None;
            self.last_hover_whitespace = None;
            self.last_crosshair = None;
            self.last_rendered_price_rect = layout.price_rect;
            self.last_rendered_volume_rect = Rect::NOTHING;
            self.last_vertical_grid_x.clear();
            self.last_session_break_x.clear();
            let scale = self.state.price_scale();
            self.last_price_map = scale
                .map(scale.transform(), chart_rect.top(), chart_rect.bottom())
                .with_thousands_sep(self.config.thousands_sep);
            self.pump_marks(ui.ctx());
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                l10n::text(ui.ctx(), "No data available"),
                egui::FontId::proportional(ui.active_theme().text.title),
                self.config.text_color,
            );
            self.paint_targets_notice(ui, chart_rect, chart_rect.top() + 4.0);
            self.paint_empty_pane_primitives(ui, &painter);
            self.record_host_click(ui, &response);
            return response;
        }

        let price_rect = layout.price_rect;
        let volume_rect = layout.volume_rect;

        // Get visible range
        let logical = self.state.time_scale().visible_data_range();
        let (start_idx, end_idx) = self.state.visible_range();
        let cutoff = self.replay_time();
        let (registry, bars) = if self.chart_type.is_time_independent() {
            (
                &mut self.element_studies.studies,
                &self.element_studies.bars[..],
            )
        } else {
            (&mut self.studies, self.state.data().bars.as_slice())
        };
        let mut changed: Vec<_> = registry
            .indicators_mut()
            .iter_mut()
            .enumerate()
            .filter_map(|(at, study)| {
                study.set_visible_logical_range(logical);
                study.set_visible_range(start_idx..end_idx).then_some(at)
            })
            .collect();
        if !changed.is_empty() {
            let requests = registry
                .indicators()
                .iter()
                .flat_map(|study| study.data_requests())
                .collect();
            let sources = self
                .study_data
                .data(requests, &self.symbol, self.timeframe, cutoff);
            for at in super::studies::order(registry.indicators(), &self.study_ids) {
                if let Some(crate::studies::StudySource::Study { id, .. }) =
                    registry.indicators()[at].source()
                    && let Some(parent) = self
                        .study_ids
                        .iter()
                        .position(|candidate| candidate.0 == id)
                    && changed.contains(&parent)
                    && !changed.contains(&at)
                {
                    changed.push(at);
                }
                if changed.contains(&at) {
                    super::studies::update(
                        registry.indicators_mut(),
                        &self.study_ids,
                        at,
                        bars,
                        0,
                        &sources,
                    );
                }
            }
            // The data table lists the studies of the source bars, not their copies on elements.
            if !self.chart_type.is_time_independent() {
                self.readout_revision = crate::model::next_revision();
            }
        }
        self.start_idx = start_idx;

        let factor = self.prepare_conflation(
            self.state.time_scale().bar_spacing(),
            ui.ctx().pixels_per_point(),
        );

        let session_flow = self
            .feed_link
            .as_ref()
            .and_then(|link| link.footprint.as_ref())
            .map(|flow| flow.view())
            .filter(|_| {
                cfg!(feature = "studies")
                    && self.main_series_visible
                    && footprint.is_none()
                    && self.replay.is_none()
                    && self.chart_type == ChartType::SessionVolumeProfile
            });
        // A missing join does not invalidate complete profile rows before it.
        let first_profile_bar = session_flow.and_then(|flow| {
            flow.bars(..)
                .find(|bar| flow.complete_at(bar.time) || flow.live_partial_at(bar.time))
                .map(|bar| bar.time)
        });
        #[cfg(feature = "studies")]
        let execution_profiles = session_flow
            .zip(first_profile_bar)
            .and_then(|(flow, first)| {
                let candles = self.state.shown()[..end_idx].partition_point(|bar| bar.time < first);
                let settings = self.trade_profile_settings();
                let extend = settings.extend_poc || settings.extend_vah || settings.extend_val;
                // Sessions left of the view still extend, but only from the first complete bar on.
                let profile_start = if extend {
                    candles
                } else {
                    candles.max(start_idx)
                };
                let ranges = self.execution_profile_ranges(profile_start..end_idx)?;
                let mapping = self.get_chart_mapping().with_rect(price_rect);
                let bars = &self.state.data().bars;
                let mut profiles =
                    crate::studies::trade_profiles_with_live(flow, &ranges, settings.rows, true);
                profiles.retain(|profile| {
                    let first = bars.partition_point(|b| b.time < profile.range.start);
                    let end = bars.partition_point(|b| b.time < profile.range.end);
                    first < end
                        && mapping.idx_to_x(first) - mapping.bar_spacing * 0.45
                            <= price_rect.right()
                });
                // Sessions left of the view only draw their extensions.
                let left_of_view = |profile: &crate::studies::TradeProfile| {
                    let end = bars.partition_point(|b| b.time < profile.range.end);
                    mapping.idx_to_x(end - 1) < price_rect.left()
                };
                profiles.sort_by_key(|p| !left_of_view(p));
                let shown = profiles.iter().take_while(|p| left_of_view(p)).count();
                Some((flow.price_step(), flow.tick_size(), profiles, shown))
            });
        // Rows of the chart type's footprint, from all the bars the chart holds and never from
        // the ones in view.
        let feed_row_ticks = self
            .feed_link
            .as_ref()
            .and_then(|link| link.footprint.as_ref())
            .map(|flow| flow.view())
            .map_or(0, |flow| {
                self.chart_type_params
                    .footprint_row_size(&self.state.data().bars, flow.tick_size())
            });
        // Cells are drawn only while a column is wide enough; narrower bars stay candles.
        let spacing = self.state.time_scale().bar_spacing();
        let drawn_as_cells = move |config: &FootprintConfig| {
            crate::chart::overlays::footprint_column_width(spacing, config).is_some()
        };
        // A Volume Footprint chart draws the feed's executions with its own settings; the cell
        // width and the rows do not depend on the colours.
        let feed_fit_config = (footprint.is_none()
            && self.replay.is_none()
            && self.chart_type == ChartType::VolumeFootprint)
            .then(|| {
                let colors = [egui::Color32::TRANSPARENT; 4];
                let mut config = FootprintConfig::from_chart_params(
                    &self.chart_type_params,
                    colors,
                    feed_row_ticks,
                );
                config.tick_tiers = self
                    .instrument()
                    .map_or_else(Vec::new, |instrument| instrument.tick_tiers.clone());
                config
            });
        // The rows the renderer paints decide the fit, whatever `row_ticks` is: the edges of
        // their minimum group are fitted here, and those of the groups zoom raises above it
        // once the scale is fitted, below. `row_edges` leaves out rows zoom keeps one tick tall.
        let painted_rows = footprint
            .or_else(|| {
                self.feed_link
                    .as_ref()?
                    .footprint
                    .as_ref()
                    .map(|flow| flow.view())
                    .zip(feed_fit_config.as_ref())
            })
            .filter(|&(_, config)| {
                self.main_series_visible && time_based && drawn_as_cells(config)
            });
        let footprint_prices = painted_rows
            .into_iter()
            .flat_map(|(flow, config)| {
                let bars = &self.state.shown()[start_idx..end_idx];
                crate::chart::overlays::row_edges(bars, flow, config, move |bar| {
                    crate::chart::overlays::min_row_group(bar, flow, config)
                })
            })
            .filter(|price| price.is_finite())
            .map(|price| [price, price])
            .reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]);
        let zoomed_rows = painted_rows.map(|(_, config)| config);
        #[cfg(feature = "studies")]
        let profile_prices = execution_profiles
            .iter()
            .flat_map(|(step, tick, profiles, shown)| {
                profiles[*shown..].iter().flat_map(move |profile| {
                    let step = step * profile.group as f64;
                    profile
                        .volume
                        .levels
                        .first_key_value()
                        .zip(profile.volume.levels.last_key_value())
                        .into_iter()
                        .flat_map(move |((&low, _), (&high, _))| {
                            [
                                low as f64 * step - tick * 0.5,
                                (high as f64 + 1.0) * step - tick * 0.5,
                            ]
                        })
                })
            });
        #[cfg(not(feature = "studies"))]
        let profile_prices = std::iter::empty();
        // Fit the price scale, then apply this frame's price zoom
        let (series_values, mut margins) = self.fit_secondary_series();
        let (mut primitive_prices, mut primitive_margins) = self.main_primitive_prices();
        for idx in &study_indices {
            let study = &self.rendered_studies().indicators()[*idx];
            if self.shows_study(study.as_ref())
                && !study.is_overlay()
                && self.study_autoscale[*idx]
                && !self.config.scale_price_chart_only
                && study.scale() == crate::studies::StudyScale::Main
                && !self.is_custom_data(self.study_ids[*idx])
                && let Some(range) = super::IndicatorPane::with_config(
                    super::IndicatorPaneConfig::from_study(study.as_ref()),
                )
                .value_range(study.as_ref(), &(start_idx..end_idx))
            {
                primitive_prices.extend([range.0, range.1]);
            }
        }
        let target_prices = self.target_prices();
        let source_marks = self
            .mark_source
            .as_ref()
            .map(|source| &source.page.bar_marks);
        let marker_prices = self
            .marker_prices(
                &self.marks,
                source_marks.map_or(&[], |marks| &marks[..]),
                self.marker_options,
            )
            .filter(|_| self.main_series_visible && time_based)
            .collect::<Vec<_>>();
        // The newest close of a price-based chart can lie beyond its newest element. While that
        // element is in view, the price its last price line shows is fitted with it, so that the
        // line and its label are drawn. The newest element in view is among the fitted bars, as
        // is the close of that element, which the line shows instead when the type labels it.
        let last_price = (!time_based
            && self.main_series_visible
            && self.main_series_style.price_line_source == crate::model::PriceLineSource::LastBar
            && !self.chart_type_params.labels_element_price(self.chart_type)
            && start_idx < end_idx
            && end_idx == self.state.shown().len())
        .then(|| crate::model::last_with_value(&self.state.data().bars))
        .flatten()
        .map(|bar| bar.close);
        let heikin_ashi = (self.chart_type == crate::model::ChartType::Heikin
            && !self.state.data().is_empty())
        .then(|| {
            self.heikin_ashi
                .bars(&self.state.data().bars, self.state.revision())
        });
        let (transform, fit) = self.state.fit_price_scale_with_series(
            (if self.chart_type.is_time_independent() {
                &self.element_studies.studies
            } else {
                &self.studies
            })
            .indicators()
            .iter()
            .zip(&self.study_autoscale)
            .enumerate()
            .filter(|(idx, (study, autoscale))| {
                let group_hidden = self.indicators_hidden
                    || (self.editable_indicators_hidden && study.user_edit_enabled());
                (study_indices.contains(idx)
                    || (study.plots_on_price() && !study.is_overlay() && !group_hidden))
                    && !self.config.scale_price_chart_only
                    && **autoscale
                    && !study.is_volume()
            })
            .map(|(_, (study, _))| study.as_ref()),
            heikin_ashi.as_ref().map(|bars| &bars[start_idx..end_idx]),
            self.main_series_visible,
            self.main_series_style.autoscale.as_ref(),
            (factor > 1
                && heikin_ashi.is_none()
                && self.state.price_scale().options().mode
                    != crate::scales::PriceScaleMode::Logarithmic)
                .then(|| {
                    self.merge_groups
                        .price_range(self.state.shown(), start_idx..end_idx)
                })
                .flatten(),
            marker_prices
                .into_iter()
                .chain(primitive_prices)
                .chain(target_prices)
                .chain(last_price)
                .chain(footprint_prices.into_iter().flatten())
                .chain(profile_prices),
            series_values,
        );
        drop(heikin_ashi);
        let data_range = fit.price_range;
        primitive_margins.merge(fit.margins);
        if self.main_series_visible && time_based {
            // The summary below the lowest ladder bar is drawn whole or not at all; bars left to
            // candles keep the range candles fit.
            let room = |flow: FootprintView<'_>, config: &FootprintConfig| {
                if flow
                    .bars(..)
                    .any(|bar| flow.complete_at(bar.time) || flow.live_partial_at(bar.time))
                    && drawn_as_cells(config)
                {
                    crate::chart::overlays::summary_room(config)
                } else {
                    0.0
                }
            };
            let bottom = match footprint {
                Some((flow, config)) => room(flow, config),
                None if self.replay.is_none() && self.chart_type == ChartType::VolumeFootprint => {
                    self.feed_link
                        .as_ref()
                        .and_then(|link| link.footprint.as_ref())
                        .map(|flow| flow.view())
                        .map_or(0.0, |flow| {
                            // The room does not depend on the colours.
                            let colors = [egui::Color32::TRANSPARENT; 4];
                            let params = &self.chart_type_params;
                            let config =
                                FootprintConfig::from_chart_params(params, colors, feed_row_ticks);
                            room(flow, &config)
                        })
                }
                None => 0.0,
            };
            primitive_margins.merge(AutoscaleMargins { top: 0.0, bottom });
        }
        if primitive_margins != AutoscaleMargins::default() {
            margins
                .entry(self.main_series_scale)
                .or_default()
                .merge(primitive_margins);
        }
        // With nothing to fit the scale keeps its range, which already holds its margins.
        if !data_range.0.is_finite() {
            margins.remove(&self.main_series_scale);
        }
        // The TPO chart type's calendar and settings, with the hours its settings choose: one
        // pair for the fit, the paint, the scale tags and the labels of cropped profiles.
        let tpo_chart = (self.chart_type == ChartType::TimePriceOpportunity).then(|| {
            (
                self.tpo_chart_division().0,
                self.chart_type_params
                    .tpo_config(self.instrument().and_then(|i| i.tick_size)),
            )
        });
        if self.main_series_visible
            && footprint.is_none()
            && self.chart_type == ChartType::TimePriceOpportunity
            && !self.state.price_scale().is_manual()
            && let Some((_, config)) = &tpo_chart
        {
            let tick = self
                .instrument()
                .and_then(|instrument| instrument.tick_size);
            // Fit the scale to the rows actually drawn, including their outer half-tick edges.
            // Automatic rows come from the bars, so a second pass finds the same rows and stops.
            let initial = self.state.price_scale().range();
            let mut fitted = data_range;
            loop {
                let range = self.state.price_scale().range();
                let (mut low, mut high) = fitted;
                let (mut traded_low, mut traded_high) = data_range;
                let mapping = self.get_chart_mapping().with_rect(price_rect);
                let source = self.tpo_bars(config);
                rendering::candles::tpo::visit_profiles(
                    source.bars,
                    source.visible(start_idx..end_idx),
                    self.tpo_revision(),
                    (&source.config, tick),
                    &source.clock,
                    (price_rect, |i| mapping.index_to_x(source.chart_position(i))),
                    |profile, _, anchor, _, _, _| {
                        if anchor >= price_rect.right() {
                            return;
                        }
                        for value in [profile.profile_low, profile.profile_high]
                            .map(|p| transform.to_scale(p))
                        {
                            if value.is_finite() {
                                traded_low = traded_low.min(value);
                                traded_high = traded_high.max(value);
                            }
                        }
                        for price in [
                            profile.row_span(profile.profile_low).0,
                            profile.row_span(profile.profile_high).1,
                        ] {
                            let value = transform.to_scale(price);
                            if value.is_finite() {
                                low = low.min(value);
                                high = high.max(value);
                            }
                        }
                    },
                );
                if (low, high) == fitted {
                    break;
                }
                self.state.price_scale_mut().autoscale(low, high);
                fitted = (low, high);
                let next = self.state.price_scale().range();
                // A flat session without a tick must keep the scale's minimum span, rather than
                // shrinking to the edges of its own rows.
                if traded_high - traded_low <= 1e-9
                    && next.max - next.min < initial.max - initial.min
                    && initial.contains(low)
                    && initial.contains(high)
                {
                    self.state
                        .price_scale_mut()
                        .autoscale(data_range.0, data_range.1);
                    break;
                }
                if next == range {
                    break;
                }
            }
        }
        self.fit_marker_scales(&painter, price_rect, &margins);
        if let Some(config) = zoomed_rows
            && let Some(height) = crate::chart::overlays::automatic_row_height(config)
            && !self.state.price_scale().is_manual()
        {
            // Zoom raises an automatic group and its rows start at multiples of it, so add the
            // edges of the rows painted at the fitted range until it holds them. Fitted edges
            // stay, so groups that are not multiples of each other cannot alternate ranges.
            let main_margins = margins
                .get(&self.main_series_scale)
                .copied()
                .unwrap_or_default();
            let mut fitted = data_range;
            // shortcut: the rounds are bounded to bound a frame's work; a plot with room for
            // little more than two automatic rows can need more and then leaves the group of
            // the last round unfitted. Raise the bound if such plots must fit.
            for _ in 0..32 {
                let mapping = ChartMapping {
                    price: self.state.price_scale().map(
                        transform,
                        price_rect.top(),
                        price_rect.bottom(),
                    ),
                    ..self.get_chart_mapping()
                };
                // A round adds less than one row at either end, so the rounds are sure to settle
                // only while the fitted prices span more than two automatic rows: a shorter plot
                // keeps the range of the minimum group instead of widening round after round.
                let span = mapping.price.scale_to_y(fitted.0) - mapping.price.scale_to_y(fitted.1);
                if span.abs() <= 2.0 * height {
                    break;
                }
                // A feed's flow is looked up each round, as fitting the scale borrows the chart.
                let Some(flow) = footprint
                    .map(|(flow, _)| flow)
                    .or_else(|| Some(self.feed_link.as_ref()?.footprint.as_ref()?.view()))
                else {
                    break;
                };
                let bars = &self.state.shown()[start_idx..end_idx];
                let edges = crate::chart::overlays::row_edges(bars, flow, config, |bar| {
                    crate::chart::overlays::row_group(&mapping, bar, flow, config)
                })
                .map(|price| transform.to_scale(price))
                .filter(|value| value.is_finite())
                .fold(fitted, |(low, high), value| {
                    (low.min(value), high.max(value))
                });
                if edges == fitted {
                    break;
                }
                fitted = edges;
                self.state.price_scale_mut().autoscale(fitted.0, fitted.1);
                self.fit_main_marker_scale(&painter, price_rect, main_margins);
            }
        }
        // After the fit, so that a scale on automatic is zoomed from this frame's range.
        price_axis_gestures.zoom(
            self.state.price_scale_mut(),
            price_rect.top(),
            price_rect.bottom(),
        );
        let bar_spacing = self.state.time_scale().bar_spacing();
        if self.config.lock_price_to_bar_ratio != self.last_ratio_lock {
            self.state.price_scale_mut().set_bar_ratio_locked(
                self.config.lock_price_to_bar_ratio,
                bar_spacing,
                price_rect.height(),
            );
        }
        self.config.lock_price_to_bar_ratio = self.state.price_scale().bar_ratio_locked();
        self.last_ratio_lock = self.config.lock_price_to_bar_ratio;
        self.state
            .price_scale_mut()
            .update_bar_ratio(bar_spacing, price_rect.height());
        self.update_secondary_bar_ratios(bar_spacing, price_rect.height());
        let price_map = self
            .series_display_map(
                super::SeriesId::MAIN,
                self.state
                    .price_scale()
                    .map(transform, price_rect.min.y, price_rect.max.y),
            )
            .with_thousands_sep(self.config.thousands_sep);

        self.update_shared_study_maps(price_rect);
        let price_formatter = self.series_label_formatter(
            self.series_axis_owner(super::SeriesId::MAIN),
            price_map.transform().mode,
        );

        // Store the final price mapping and rects for external use (selection dots, hit testing)
        self.last_price_map = price_map;
        self.last_rendered_price_rect = price_rect;
        self.last_rendered_volume_rect = volume_rect;

        self.pump_marks(ui.ctx());

        // Get visible data
        let visible_data = self.state.visible_data();

        let groups = (factor > 1).then(|| {
            let covering = self
                .merge_groups
                .covering(start_idx..start_idx + visible_data.len());
            (covering.start, &self.merge_groups.groups[covering])
        });
        // The first bar of each group, at the group's position, for the time axis and sessions.
        let time_bars: Option<Vec<_>> =
            groups.map(|(_, groups)| groups.iter().map(|group| group.bar.clone()).collect());

        // Largest visible volume: the volume pane and volume candles scale by it
        let max_volume = time_bars
            .as_deref()
            .unwrap_or(visible_data)
            .iter()
            .map(|c| c.volume)
            .filter(|v| v.is_finite())
            .max_by(f64::total_cmp)
            .unwrap_or(1.0);

        // Time and price grid lines sharing a style are painted together.
        let horizontal_grid = self.config.show_grid && self.config.show_horizontal_grid;
        let time_grid = time_based && self.config.show_grid && self.config.show_vertical_grid;
        if horizontal_grid && !time_grid {
            rendering::render_grid(
                &painter,
                price_rect,
                &price_map,
                self.config.grid_color,
                self.config.grid_line_style,
            );
        }

        // Create rendering contexts
        let bar_spacing = self.state.time_scale().bar_spacing();
        let bar_width = bar_spacing
            * self.series_slot_gap(self.state.shown()) as f32
            * self.config.candle_width;
        let price_ctx = RenderContext::new(&painter, price_rect);
        let mut coords = ChartMapping::new(
            price_rect,
            bar_spacing,
            start_idx,
            self.state.time_scale().base_idx(),
            self.state.time_scale().right_offset_precise(),
            price_map,
        );
        coords.numeric_positions = self.state.time_scale().numeric_positions().cloned();
        let (time_data, time_coords) = match (&time_bars, groups) {
            (Some(bars), Some((start, _))) => (
                bars.as_slice(),
                super::merge::group_mapping(&coords, factor, start),
            ),
            _ => (visible_data, coords.clone()),
        };
        let (bullish, bearish) = self.main_body_colors();
        let colors = StyleColors {
            bullish,
            bearish,
            text: self.config.text_color,
            bullish_border: self.config.bullish_border_color,
            bearish_border: self.config.bearish_border_color,
            bullish_wick: self.config.bullish_wick_color,
            bearish_wick: self.config.bearish_wick_color,
            candle_border_width: self.config.candle_border_width,
        };

        let timezone = self.display_timezone();
        // Sampled once: inferred spacing sorts the gaps of the bars in view.
        let bar_seconds = self.time_label_seconds();
        let label_timezone = self.label_timezone(|| bar_seconds);
        let time_scale = self.time_formatter_in(label_timezone.clone());
        let host_scale = self.horizontal_scale.clone();
        let scale: &dyn crate::scales::HorizontalScale =
            host_scale.as_deref().unwrap_or(&time_scale);
        // The grid and the labels share one set of marks and the merged bars' mapping.
        let (time_marks, time_points, axis_coords) = if time_grid || self.config.show_time_labels {
            // Resolved once: a fixed-offset zone allocates on every clone.
            let calendar = Self::calendar_zone(label_timezone);
            let numeric = time_coords.numeric_positions.is_some();
            rendering::time_axis_marks(
                &RenderContext::new(&painter, chart_rect),
                time_data,
                &time_coords,
                scale,
                &self.chart_options.time_scale,
                calendar.as_ref(),
                |index| {
                    let index = index * factor as f64;
                    if numeric {
                        crate::model::time_at(self.state.shown(), index)
                    } else {
                        crate::model::time_at_with_timeframe(
                            self.state.shown(),
                            index,
                            self.timeframe(),
                            calendar.as_ref(),
                        )
                    }
                },
            )
        } else {
            (Vec::new(), Vec::new(), time_coords.clone())
        };

        self.last_vertical_grid_x = if self.config.show_grid && self.config.show_vertical_grid {
            let style = self
                .config
                .vertical_grid_line_style
                .unwrap_or(self.config.grid_line_style);
            if time_based {
                rendering::render_time_grid(
                    &RenderContext::new(&painter, chart_rect),
                    &time_marks,
                    &time_points,
                    &axis_coords,
                    self.config
                        .vertical_grid_color
                        .unwrap_or(self.config.grid_color),
                    style,
                    horizontal_grid
                        .then_some((self.config.grid_color, self.config.grid_line_style)),
                )
            } else {
                rendering::render_vertical_grid(
                    &painter,
                    chart_rect,
                    &coords,
                    self.config
                        .vertical_grid_color
                        .unwrap_or(self.config.grid_color),
                    style,
                )
            }
        } else {
            Vec::new()
        };

        let session_tf = self.resolve_session_timeframe(visible_data);
        let exchange_session = rendering::exchange_session(
            self.instrument(),
            self.config.session_config.as_ref(),
            &timezone,
            session_tf,
        );
        let session_painter = painter.with_clip_rect(price_rect);
        let session_ctx = RenderContext::new(&session_painter, price_rect);
        // Sessions and extended hours are periods of time within a day, absent from other
        // horizontal scales and from daily and longer bars.
        let intraday = host_scale.is_none()
            && session_tf.duration_ms() < crate::model::Timeframe::Day1.duration_ms();
        self.last_session_break_x = if self.config.show_session_breaks && intraday {
            let provider = self
                .session_provider
                .as_deref()
                .unwrap_or(&exchange_session);
            self.session_break_renderer().render(
                &session_ctx,
                time_data,
                provider,
                &time_coords,
                time_coords.start_idx,
            )
        } else {
            Vec::new()
        };
        let extended_hours = if time_based && intraday && self.config.show_extended_hours {
            let accent = ui.active_theme().ui.accent;
            let shade = |color: egui::Color32, opacity| {
                if color == egui::Color32::PLACEHOLDER {
                    accent.linear_multiply(opacity)
                } else {
                    color
                }
            };
            let futures = self.instrument().is_some_and(|instrument| {
                instrument.symbol_type == Some(crate::model::SymbolType::Futures)
            });
            // Futures name every hour outside regular hours electronic, on either side of them.
            let fills = if futures {
                let electronic = self
                    .config
                    .shade_electronic_hours
                    .then(|| shade(self.config.electronic_hours_color, 0.08));
                (electronic, electronic, electronic)
            } else {
                let premarket = self
                    .config
                    .premarket_color
                    .unwrap_or(self.config.extended_hours_color);
                let postmarket = self
                    .config
                    .postmarket_color
                    .unwrap_or(self.config.extended_hours_color);
                (
                    self.config.shade_premarket.then(|| shade(premarket, 0.08)),
                    self.config
                        .shade_postmarket
                        .then(|| shade(postmarket, 0.08)),
                    self.config
                        .shade_overnight
                        .then(|| shade(self.config.overnight_hours_color, 0.16)),
                )
            };
            rendering::render_extended_hours(
                &session_ctx,
                time_data,
                &exchange_session,
                &time_coords,
                time_coords.start_idx,
                fills,
            )
        } else {
            Vec::new()
        };

        // Render chart type with clipping to prevent bars from overlapping axes
        // CRITICAL: Use chart_rect.width() for consistency with drawing coordinate system
        let chart_rect_width = chart_rect.width();
        let idx_to_coord = |idx: usize, min_x: f32| -> f32 {
            self.state
                .time_scale()
                .idx_to_coord(idx, min_x, chart_rect_width)
        };

        // Create clipped painter and contexts to prevent bars from rendering on axes
        let clipped_painter = painter.with_clip_rect(chart_rect);
        let clipped_price_ctx = RenderContext::new(&clipped_painter, price_rect);
        let clipped_volume_ctx = RenderContext::new(&clipped_painter, volume_rect);

        let mut bar_clock = self.bar_clock();
        // TPO days follow the instrument's zone, as the session breaks do, also without its hours.
        if let Some(zone) = self
            .instrument()
            .filter(|instrument| instrument.session.is_none())
            .and_then(|instrument| instrument.time_zone.as_ref())
        {
            bar_clock = bar_clock.with_timezone(zone.clone());
        }
        if let Some((clock, _)) = &tpo_chart {
            bar_clock = clock.clone();
        }
        let range_phantoms = if self.chart_type == ChartType::Range
            && self.chart_type_params.styles.range.phantom_bars
            && self.state.shows_elements()
        {
            rendering::candles::price_based::range_phantoms(
                &self.execution_ranges,
                &self.state.data().bars,
                self.state.revision(),
                &self.chart_type_params,
                start_idx,
                visible_data.len(),
            )
        } else {
            Vec::new()
        };
        // The newest element is drawn apart while it is in view and still in progress.
        let range_forming = self.newest_forming()
            && self
                .state
                .shown()
                .get(start_idx + visible_data.len()..)
                .is_some_and(|rest| rest.iter().all(|bar| bar.is_whitespace()));
        let tpo_request = tpo_chart
            .as_ref()
            .and_then(|(_, config)| self.tpo_block_request(config));
        let tpo_history = self
            .study_data
            .data(
                tpo_request.into_iter().collect(),
                &self.symbol,
                self.timeframe,
                self.replay_time(),
            )
            .into_iter()
            .find(|data| !data.bars.is_empty());
        let tpo_division = tpo_chart.as_ref().map(|(_, config)| {
            self.tpo_division_on(
                config,
                tpo_history
                    .as_ref()
                    .map_or(self.timeframe.unwrap_or_default(), |data| data.timeframe),
            )
        });
        let tpo_source = match tpo_division {
            Some((clock, config)) => Some(sessions::TpoBars::from_history(
                &self.state.data().bars,
                self.bar_clock(),
                clock,
                config,
                tpo_history,
            )),
            None => None,
        };
        let tpo_index = |i| {
            tpo_source
                .as_ref()
                .map_or(i as f64, |source| source.chart_position(i))
        };
        let render_ctx = rendering::CandleDataContext {
            price_ctx: &clipped_price_ctx,
            volume_ctx: &clipped_volume_ctx,
            price_scale: &price_map,
            colors: &colors,
            visible_data,
            // Full dataset so window-independent transforms (Heikin-Ashi) can be
            // computed over the complete series, not just the visible slice.
            full_data: &self.state.data().bars,
            shows_elements: self.state.shows_elements(),
            range_phantoms: &range_phantoms,
            range_forming,
            revision: if tpo_chart.is_some() {
                self.tpo_revision()
            } else {
                self.state.revision()
            },
            heikin_ashi: &self.heikin_ashi,
            start_idx,
            clock: &bar_clock,
            tpo: tpo_source.as_ref().map(|source| &source.config),
            tpo_bars: tpo_source.as_ref().map(|source| {
                let visible = source.visible(start_idx..start_idx + visible_data.len());
                (
                    source.bars,
                    &source.clock,
                    (visible.start, visible.end),
                    &tpo_index as &dyn Fn(usize) -> f64,
                )
            }),
            tick_size: self
                .instrument()
                .and_then(|instrument| instrument.tick_size),
            price_formatter: price_formatter.as_deref(),
        };
        // The main Line chart's gradient spans the segments of its line in view.
        let line_gradient = if self.chart_type == ChartType::Line
            && self.chart_type_params.styles.line_gradient
        {
            let (bars, from, _) = render_ctx.with_neighbours();
            rendering::candles::gradient_span(bars, |at| idx_to_coord(from + at, chart_rect.min.x))
        } else {
            None
        };

        let render_params = rendering::ChartTypeParams::new(
            rendering::BarDimensions::new(bar_width, self.config.wick_width),
            rendering::VolumeSettings::new(
                self.config.show_volume && !cfg!(feature = "studies"),
                max_volume,
                coords.volume_bar_width(),
            ),
            &self.chart_type_params,
            rendering::TradingColors::new(colors.bullish, colors.bearish),
            rendering::CoordMapping::new(chart_rect.min.x),
            self.main_price_source(),
        );
        // Draw one merged bar, or a column's line points, for each group.
        let merged = footprint
            .map(|_| false)
            .or_else(|| super::merge::line_style(self.chart_type))
            .filter(|_| factor > 1)
            .map(|line| {
                let merge = |line| {
                    super::merge::Merged::new(
                        self.state.shown(),
                        &self.merge_groups,
                        start_idx..start_idx + visible_data.len(),
                        line,
                        self.main_price_source(),
                    )
                };
                // Volume columns merge as bars beneath a merged line.
                let volume = (line && render_params.show_volume()).then(|| merge(false));
                (merge(line), volume)
            });
        let merged_x = |merged: &super::merge::Merged, index: usize, min_x: f32| {
            self.state.time_scale().idx_to_coord_precise(
                merged.index[index],
                min_x,
                chart_rect_width,
            )
        };
        let merged_params = rendering::ChartTypeParams::new(
            rendering::BarDimensions::new(bar_width * factor as f32, self.config.wick_width),
            rendering::VolumeSettings::new(
                render_params.show_volume() && merged.as_ref().is_some_and(|m| m.1.is_none()),
                max_volume,
                render_params.volume_width() * factor as f32,
            ),
            &self.chart_type_params,
            rendering::TradingColors::new(colors.bullish, colors.bearish),
            rendering::CoordMapping::new(chart_rect.min.x),
            self.main_price_source(),
        );

        // Both paint paths and the summary box mix their shades with what the chart paints.
        let plot_background = self.plot_background(rect, rect.center());
        let volume_decimals = self
            .instrument()
            .and_then(|instrument| instrument.volume_decimals);
        let host_config = footprint
            .filter(|_| time_based)
            .map(|(_, config)| FootprintConfig {
                background: config.background.or(plot_background),
                volume_decimals: config.volume_decimals.or(volume_decimals),
                ..config.clone()
            });
        let host = footprint.map(|(flow, _)| flow).zip(host_config.as_ref());
        let feed = self
            .feed_link
            .as_ref()
            .and_then(|link| link.footprint.as_ref())
            .map(|flow| flow.view())
            .filter(|_| {
                time_based
                    && self.replay.is_none()
                    && (self.chart_type == ChartType::VolumeFootprint
                        || (self.chart_type == ChartType::SessionVolumeProfile
                            && cfg!(feature = "studies")))
            });
        let feed_config = feed.map(|_| FootprintConfig {
            background: plot_background,
            volume_decimals,
            // Session profiles keep rows of the instrument's tick.
            tick_tiers: self
                .instrument()
                .filter(|_| self.chart_type == ChartType::VolumeFootprint)
                .map_or_else(Vec::new, |instrument| instrument.tick_tiers.clone()),
            ..FootprintConfig::from_chart_params(
                &self.chart_type_params,
                [colors.bullish, colors.bearish, colors.text, colors.text],
                feed_row_ticks,
            )
        });
        let session_profiles = host.is_none() && self.chart_type == ChartType::SessionVolumeProfile;
        // Bars from the first execution on are drawn from executions, those before as
        // candles, and all of them as candles while their cells would not be readable.
        let executions = host
            .or_else(|| feed.zip(feed_config.as_ref()))
            .filter(|(_, config)| {
                session_profiles
                    || crate::chart::overlays::footprint_column_width(bar_spacing, config).is_some()
            })
            .map(|(flow, config)| {
                let first = if session_profiles {
                    first_profile_bar
                } else {
                    flow.bars(..)
                        .find(|bar| {
                            flow.complete_at(bar.time)
                                || flow.partial_at(bar.time)
                                || flow.live_partial_at(bar.time)
                        })
                        .map(|bar| bar.time)
                };
                let candles = first.map_or(visible_data.len(), |first| {
                    visible_data.partition_point(|bar| bar.time < first)
                });
                (flow, config, candles)
            });

        let style = &self.main_series_style;
        // Last price line & label, from the newest bar even when it is scrolled out of view, or
        // from the newest bar in view. A price-based chart can label its newest element instead.
        let (last_bars, last_from) = match style.price_line_source {
            crate::model::PriceLineSource::LastBar
                if self.chart_type_params.labels_element_price(self.chart_type) =>
            {
                (self.state.shown(), 0)
            }
            crate::model::PriceLineSource::LastBar => (self.state.data().bars.as_slice(), 0),
            crate::model::PriceLineSource::LastVisible => {
                let (from, to) = self.state.visible_range();
                (&self.state.shown()[..to], from)
            }
        };
        let last_at = last_bars[last_from..]
            .iter()
            .rposition(|bar| !bar.is_whitespace())
            .map(|at| last_from + at);
        let last = last_at.map(|at| &last_bars[at]);
        let last_color = last_at.map(|at| {
            self.forming_value_color(style.price_line_source)
                .unwrap_or_else(|| self.main_value_color(last_bars, at))
        });
        let heikin_style = self.chart_type_params.styles.heikin.clone();
        let heikin_last = (self.chart_type == ChartType::Heikin && !self.state.data().is_empty())
            .then(|| {
                let bars = self
                    .heikin_ashi
                    .bars(&self.state.data().bars, self.state.revision());
                let (from, to) = match style.price_line_source {
                    crate::model::PriceLineSource::LastBar => (0, bars.len()),
                    crate::model::PriceLineSource::LastVisible => (start_idx, end_idx),
                };
                let index = from
                    + bars[from..to]
                        .iter()
                        .rposition(|bar| !bar.is_whitespace())?;
                let by_previous_close = heikin_style.color_by_previous_close;
                Some((
                    bars[index].clone(),
                    rendering::candles::heikin_rising(&bars, index, by_previous_close),
                ))
            })
            .flatten();
        let original_last = last;
        let last = if heikin_style.real_price_only {
            last
        } else {
            heikin_last.as_ref().map(|(bar, _)| bar).or(last)
        };
        let last_price_line = last
            .zip(last_color)
            .filter(|_| self.main_series_visible)
            .map(|(last, color)| {
                PriceLine::new(
                    last.close,
                    if self.chart_type == ChartType::Heikin && !heikin_style.real_price_only {
                        let rising = heikin_last.as_ref().is_none_or(|(_, rising)| *rising);
                        style.price_line_color.unwrap_or(if rising {
                            heikin_style.body_up
                        } else {
                            heikin_style.body_down
                        })
                    } else {
                        color
                    },
                )
                .with_width(if self.config.show_price_line && style.price_line_visible {
                    style.price_line_width
                } else {
                    0.0
                })
                .with_style(style.price_line_style)
                .with_axis_label(
                    (show_right_axis || show_left_axis)
                        && self.config.show_symbol_last_val
                        && style.last_value_visible,
                )
            });
        // Footprint fills and glyphs must cover the current-price stroke.
        let price_line_below = !session_profiles
            && executions.is_some_and(|(flow, _, candles)| {
                visible_data[candles..]
                    .iter()
                    .any(|bar| flow.bar_at(bar.time).is_some())
            });

        self.paint_primitives(&painter, &coords, PrimitivePass::Below);
        let series_backgrounds = primitives::backgrounds(
            &clipped_painter,
            self.main_pass_primitives(&coords),
            PrimitivePass::Series,
            factor,
        );
        let grouped_primitives = !series_backgrounds.is_empty();
        let studies = if self.chart_type.is_time_independent() {
            &self.element_studies.studies
        } else {
            &self.studies
        };
        let volume_map = volume_rect.is_positive().then(|| {
            crate::scales::PriceMap::new(
                crate::scales::PriceTransform::default(),
                crate::scales::PriceRange::new(
                    0.0,
                    studies
                        .indicators()
                        .iter()
                        .find(|study| {
                            study.is_volume()
                                && study.is_overlay()
                                && self.shows_study(study.as_ref())
                                && !matches!(study.scale(), crate::studies::StudyScale::Shared(_))
                        })
                        // The painted columns scale by the largest visible volume, also below 1.
                        .map_or(if max_volume > 0.0 { max_volume } else { 1.0 }, |study| {
                            super::volume::range(
                                study.as_ref(),
                                &(start_idx..end_idx),
                                Some(&self.merge_groups),
                            )
                            .1
                        }),
                ),
                volume_rect.top(),
                volume_rect.bottom(),
                false,
            )
        });
        self.host_events.volume_map = volume_map;
        // The main pane's visual order: overlays listed before the series are drawn under it.
        let series_at = order
            .iter()
            .position(|id| *id == super::SeriesId::MAIN)
            .unwrap_or(0);
        let (behind, front) = order.split_at(series_at);
        let main_visible_range = start_idx..(start_idx + visible_data.len());
        let volume_coords = show_volume.then(|| coords.with_rect(volume_rect));
        // Primitives are hit tested at the pointer, before the chart state is borrowed mutably.
        let pointer = ui
            .input(|input| input.pointer.interact_pos())
            .filter(|pos| chart_rect.contains(*pos));
        let primitive_hit = pointer.and_then(|pos| {
            if grouped_primitives {
                primitives::primitive_at(self.main_pass_primitives(&coords), pos)
            } else {
                primitives::primitive_at(
                    self.main_primitives(&coords)
                        .filter(|(item, _)| !item.replaces),
                    pos,
                )
            }
        });
        let rendered: Vec<_> = self
            .study_ids
            .iter()
            .copied()
            .filter(|id| self.has_renderer(*id))
            .collect();
        let hit_order: Vec<_> = order
            .iter()
            .copied()
            .filter(|id| {
                !rendered.contains(id)
                    && !self.hides_editable_study(*id)
                    && (*id != super::SeriesId::MAIN || self.main_series_visible)
            })
            .collect();
        let last_bar = self.state.shown().len().saturating_sub(1);
        let secondary_hits = [pointer, response.interact_pointer_pos()].map(|pos| {
            pos.map(|pos| {
                (
                    pos,
                    hit_order.iter().rev().find_map(|id| {
                        let item = self.main_pane_series().find(|item| item.id == *id)?;
                        self.hit_price_series(
                            item,
                            pos,
                            price_rect,
                            self.series_map(item, price_rect),
                        )
                        .map(|bar| (super::ChartElementId::Series(item.id), bar))
                    }),
                )
            })
        });
        let builtin_at = |pos: Pos2| {
            let hit = hit_test_main_chart(
                pos,
                studies,
                if self.indicators_hidden {
                    &[]
                } else {
                    &self.study_ids[..]
                },
                &hit_order,
                &coords,
                volume_coords.as_ref(),
                self.state.shown(),
                max_volume,
                main_visible_range.clone(),
                self.main_series_style.hit_tolerance,
                Some(&self.merge_groups),
            )
            .filter(|(id, _)| match id {
                // A renderer hit tests its custom series in place of the study's plots.
                crate::widget::ChartElementId::Indicator(study) => !rendered.contains(study),
                _ => self.main_series_visible,
            });
            let secondary = secondary_hits
                .iter()
                .flatten()
                .find_map(|(at, hit)| (*at == pos).then_some(*hit).flatten());
            hit.into_iter().chain(secondary).max_by_key(|(element, _)| {
                let id = match element {
                    super::ChartElementId::Indicator(id) | super::ChartElementId::Series(id) => id,
                };
                order.iter().position(|member| member == id)
            })
        };
        let renderer_hit = pointer.and_then(|pos| {
            if grouped_primitives {
                primitives::primitive_at(
                    self.main_pass_primitives(&coords)
                        .filter(|(item, _)| item.replaces),
                    pos,
                )
            } else {
                let builtin = builtin_at(pos).and_then(|(element, _)| {
                    let (super::ChartElementId::Indicator(id) | super::ChartElementId::Series(id)) =
                        element;
                    order.iter().position(|member| *member == id)
                });
                order
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(at, _)| builtin.is_none_or(|builtin| *at > builtin))
                    .fold(None, |best, (_, id)| {
                        primitives::best_hit(
                            best,
                            primitives::primitive_at(
                                self.main_pass_primitives(&coords)
                                    .filter(|(item, _)| item.replaces && item.series == *id),
                                pos,
                            ),
                        )
                    })
            }
        });
        let element_at = |pos: Pos2| {
            renderer_hit
                .as_ref()
                .filter(|_| Some(pos) == pointer)
                .and_then(|hit| match hit.target {
                    super::PointerTarget::Element(id) => {
                        Some((id, coords.x_to_idx(pos.x).min(last_bar)))
                    }
                    _ => None,
                })
                .or_else(|| builtin_at(pos))
        };
        #[cfg(feature = "drawings")]
        if layered {
            let (hover, press) =
                ui.input(|input| (input.pointer.hover_pos(), input.pointer.press_origin()));
            let mut probes = Vec::new();
            for point in [pointer, response.interact_pointer_pos(), hover, press]
                .into_iter()
                .flatten()
            {
                if price_rect.contains(point) && !probes.contains(&point) {
                    probes.push(point);
                }
            }
            let covers = probes.into_iter().filter_map(|point| {
                let (element, _) = element_at(point)?;
                let (super::ChartElementId::Indicator(id) | super::ChartElementId::Series(id)) =
                    element;
                order
                    .iter()
                    .position(|member| *member == id)
                    .map(|e| (point, e + 1))
            });
            self.drawings.set_covers(price_rect, covers);
        }
        // The element under the pointer goes last when hovered series are drawn on top.
        let on_top = ui
            .input(|input| input.pointer.hover_pos())
            .filter(|pos| self.chart_options.hovered_series_on_top && chart_rect.contains(*pos))
            .and_then(element_at)
            .map(|(id, _)| id);
        let main_on_top = on_top == Some(super::ChartElementId::Series(super::SeriesId::MAIN));
        let shown_study = |id: &super::SeriesId| {
            self.study_ids
                .iter()
                .position(|study| study == id)
                .map(|idx| &studies.indicators()[idx])
                .filter(|study| self.shows_study(study.as_ref()))
        };
        let paint_overlay = |id: &super::SeriesId| {
            if let Some(item) = self.main_pane_series().find(|item| item.id == *id) {
                self.paint_series(
                    &clipped_painter,
                    price_rect,
                    item,
                    self.series_map(item, price_rect),
                );
                return;
            }
            let Some(study) = shown_study(id) else {
                return;
            };
            if self.host_events.annotation_target.borrow().is_some()
                && pointer
                    .and_then(element_at)
                    .is_some_and(|(element, _)| element == super::ChartElementId::Indicator(*id))
            {
                self.cover_annotation_hit();
            }
            if study.is_volume()
                && !matches!(study.scale(), crate::studies::StudyScale::Shared(_))
                && self.main_series_visible
                && self.chart_type.supports_volume()
                && !self.state.data().is_empty()
            {
                let rect = super::volume::overlay_rect(price_rect, &self.config);
                let (min, max) = super::volume::range(
                    study.as_ref(),
                    &(start_idx..end_idx),
                    Some(&self.merge_groups),
                );
                if let Some(color) = study.background() {
                    painter.rect_filled(rect, 0.0, color);
                }
                // A custom series draws in place of the columns.
                if !self.has_renderer(*id) {
                    super::volume::paint(
                        &painter,
                        rect,
                        study.as_ref(),
                        &(start_idx..end_idx),
                        &coords,
                        min,
                        max,
                        Some(&self.merge_groups),
                    );
                }
            }
            // A chart type that hides volume draws none, wherever the study is pinned.
            if study.is_volume() && !self.chart_type.supports_volume() {
                return;
            }
            // TPO studies draw the chart type's profiles beside the bars, in the hours they keep.
            if let Some(config) = study
                .tpo()
                .filter(|_| !self.chart_type.is_time_independent())
            {
                let source = self.tpo_bars(config);
                rendering::candles::tpo::render_live_tpo(
                    &clipped_painter,
                    price_rect,
                    source.bars,
                    source.visible(start_idx..start_idx + visible_data.len()),
                    self.tpo_revision(),
                    &price_map,
                    &source.config,
                    render_ctx.tick_size,
                    &source.clock,
                    |i, _| coords.index_to_x(source.chart_position(i)),
                    chart_rect.min.x,
                    colors.bullish,
                    colors.bearish,
                );
            }
            if self.has_renderer(*id) {
                if !grouped_primitives {
                    let view = self.primitive_view(
                        *id,
                        crate::chart::rendering::study_mapping(study.as_ref(), &coords),
                    );
                    for item in self.primitives_of(*id).filter(|item| item.replaces) {
                        item.draw(&clipped_painter, &view, PrimitivePass::Series, factor);
                    }
                }
            } else if study.is_overlay() {
                rendering::IndicatorRenderer::render_overlay(
                    &price_ctx,
                    study.as_ref(),
                    visible_data,
                    &price_map,
                    &coords,
                    rendering::PlotLayer::Foreground,
                );
            } else if !study.plots_on_price() {
                let mapping = rendering::study_mapping(study.as_ref(), &coords);
                rendering::IndicatorRenderer::render_study_layer(
                    &price_ctx,
                    study.as_ref(),
                    visible_data,
                    start_idx,
                    &mapping.price,
                    &mapping,
                    rendering::PlotLayer::Foreground,
                );
            }
        };
        // Background colour plots and tints lie beneath every series, study and drawing of the pane.
        let paint_backgrounds = |id: &super::SeriesId| {
            let Some(study) = shown_study(id) else {
                return;
            };
            if self.has_renderer(*id) || (study.is_volume() && !self.chart_type.supports_volume()) {
                return;
            }
            if study.is_overlay() {
                rendering::IndicatorRenderer::render_overlay(
                    &price_ctx,
                    study.as_ref(),
                    visible_data,
                    &price_map,
                    &coords,
                    rendering::PlotLayer::Backgrounds,
                );
            } else if !study.plots_on_price() {
                let mapping = rendering::study_mapping(study.as_ref(), &coords);
                if let Some(color) = study.background() {
                    painter
                        .with_clip_rect(price_rect)
                        .rect_filled(price_rect, 0.0, color);
                }
                rendering::IndicatorRenderer::render_study_layer(
                    &price_ctx,
                    study.as_ref(),
                    visible_data,
                    start_idx,
                    &mapping.price,
                    &mapping,
                    rendering::PlotLayer::Backgrounds,
                );
            }
        };
        let paint_main_series = || {
            if self.main_series_visible {
                if self.host_events.annotation_target.borrow().is_some()
                    && pointer.and_then(element_at).is_some_and(|(element, _)| {
                        element == super::ChartElementId::Series(super::SeriesId::MAIN)
                    })
                {
                    self.cover_annotation_hit();
                }
                if time_based {
                    self.paint_liquidity(&clipped_painter, &self.get_chart_mapping());
                }
                // Share the renderer instantiation between ordinary and merged bars.
                let (mut data, params) = match &merged {
                    Some((merged, _)) => (
                        rendering::CandleDataContext {
                            visible_data: &merged.bars[merged.start..],
                            full_data: &merged.bars,
                            start_idx: merged.start,
                            ..render_ctx
                        },
                        &merged_params,
                    ),
                    None => (
                        rendering::CandleDataContext { ..render_ctx },
                        &render_params,
                    ),
                };
                if let Some((_, _, candles)) = executions {
                    data.visible_data = match &merged {
                        // Merged candles end before the group of the first execution.
                        Some((merged, _)) if candles < visible_data.len() => {
                            let end = merged.count_before(start_idx + candles, factor);
                            &merged.bars[merged.start..end.max(merged.start)]
                        }
                        Some(_) => data.visible_data,
                        None => &visible_data[..candles],
                    };
                    if candles < visible_data.len() {
                        data.range_forming = false;
                    }
                }
                // A host's footprint replaces any chart type, so what it leaves is always candles.
                let series_type = if host.is_some() {
                    ChartType::Candles
                } else {
                    self.chart_type
                };
                // Main hollow and volume candles have a Borders switch and the painter's stroke;
                // the configured border width is for plain candles.
                let without_width = StyleColors {
                    candle_border_width: 0.0,
                    ..colors
                };
                if matches!(
                    series_type,
                    ChartType::HollowCandles | ChartType::VolumeCandles
                ) {
                    data.colors = &without_width;
                }
                let paint_series =
                    |data: &rendering::CandleDataContext,
                     params: &rendering::ChartTypeParams,
                     merged: Option<&super::merge::Merged>| {
                        rendering::render_chart_type(series_type, data, params, |index, min_x| {
                            match merged {
                                Some(merged) => merged_x(merged, index, min_x),
                                None => idx_to_coord(index, min_x),
                            }
                        });
                    };
                paint_series(&data, params, merged.as_ref().map(|(merged, _)| merged));
                if let Some((flow, config, candles)) = executions {
                    let has_cells = |bar: &crate::model::Bar| {
                        flow.bar_at(bar.time).is_some_and(|source| {
                            flow.complete_at(source.time)
                                || (!session_profiles
                                    && (flow.partial_at(source.time)
                                        || flow.live_partial_at(source.time)))
                        })
                    };
                    let mut first = start_idx + candles;
                    // A bar nothing traded in shows its candle among the cells.
                    for run in visible_data[candles..]
                        .chunk_by(|bar, next| has_cells(bar) == has_cells(next))
                    {
                        if !has_cells(&run[0]) {
                            let data = rendering::CandleDataContext {
                                visible_data: run,
                                start_idx: first,
                                range_forming: render_ctx.range_forming
                                    && first + run.len() == start_idx + visible_data.len(),
                                ..render_ctx
                            };
                            paint_series(&data, &render_params, None);
                        } else if params.show_volume() {
                            rendering::candles::volume::render_volume_bars(
                                &clipped_volume_ctx,
                                run,
                                first,
                                max_volume,
                                render_params.volume_width(),
                                &colors,
                                chart_rect.min.x,
                                idx_to_coord,
                            );
                        }
                        first += run.len();
                    }
                    let mapping = self.get_chart_mapping();
                    let bars = self.bars(super::SeriesId::MAIN);
                    if !session_profiles {
                        if price_line_below && let Some(line) = &last_price_line {
                            rendering::render_price_line(
                                &painter,
                                price_rect,
                                &price_map,
                                line,
                                price_rect.left(),
                                false,
                                price_rect.right(),
                            );
                        }
                        crate::chart::overlays::render_footprint_read(
                            &clipped_painter,
                            &mapping,
                            bars,
                            flow,
                            config,
                        );
                        #[cfg(feature = "studies")]
                        crate::chart::overlays::render_footprint_annotations(
                            &clipped_painter,
                            &mapping,
                            bars,
                            flow,
                            config,
                            response.id,
                        );
                    }
                    #[cfg(feature = "studies")]
                    if session_profiles
                        && let (Some((_, _, profiles, _)), Some(flow)) = (&execution_profiles, feed)
                    {
                        crate::chart::overlays::render_session_volume_profiles(
                            &clipped_painter,
                            &mapping,
                            bars,
                            profiles,
                            flow,
                            self.trade_profile_settings(),
                            volume_decimals,
                        );
                    }
                }
                if let Some(table) = statistics_rect
                    && let Some((flow, config)) = host.or_else(|| feed.zip(feed_config.as_ref()))
                {
                    // The trading days the session breaks divide intraday bars into; a bar of a
                    // day or longer holds one of its own.
                    let trading_days = config.session_cumulative_delta.then(|| {
                        exchange_session
                            .clone()
                            .with_timeframe(crate::model::Timeframe::Min1)
                    });
                    let sessions = trading_days
                        .as_ref()
                        .map(|days| self.session_provider.as_deref().unwrap_or(days));
                    crate::chart::overlays::render_footprint_statistics_rows_read(
                        &painter,
                        &self.get_chart_mapping().with_rect(table),
                        self.bars(super::SeriesId::MAIN),
                        flow,
                        config,
                        sessions,
                        self.open_interest_points(),
                    );
                }
                if let Some((_, Some(volume))) = &merged {
                    rendering::candles::volume::render_volume_bars(
                        &clipped_volume_ctx,
                        &volume.bars[volume.start..],
                        volume.start,
                        max_volume,
                        merged_params.volume_width(),
                        &colors,
                        chart_rect.min.x,
                        |index, min_x| merged_x(volume, index, min_x),
                    );
                }
                self.paint_last_price_pulse(&clipped_painter, price_rect, &coords, line_gradient);
            }
        };
        let paint_unhovered = |id: &super::SeriesId| {
            let element = if self.price_series.iter().any(|item| item.id == *id) {
                super::ChartElementId::Series(*id)
            } else {
                super::ChartElementId::Indicator(*id)
            };
            if on_top != Some(element) {
                paint_overlay(id);
            }
        };
        for id in behind.iter().chain(front) {
            paint_backgrounds(id);
        }
        for study in studies.indicators().iter().filter(|study| {
            self.shows_study(study.as_ref()) && study.plots_on_price() && !study.is_overlay()
        }) {
            let mapping = crate::chart::coords::ChartMapping {
                price: price_map,
                ..coords.clone()
            };
            rendering::IndicatorRenderer::render_study_layer(
                &price_ctx,
                study.as_ref(),
                visible_data,
                mapping.start_idx,
                &mapping.price,
                &mapping,
                rendering::PlotLayer::Backgrounds,
            );
        }
        #[cfg(feature = "drawings")]
        let mut marks = Vec::new();
        for id in behind {
            #[cfg(feature = "drawings")]
            if layered {
                marks.push(Some(primitives::next_shape(&clipped_painter)));
            }
            paint_unhovered(id);
        }
        #[cfg(feature = "drawings")]
        if layered {
            marks.push(Some(primitives::next_shape(&clipped_painter)));
        }
        if !main_on_top {
            paint_main_series();
        }

        self.paint_marks(&clipped_price_ctx, &coords, MarkerZOrder::Normal);

        if let Some(bubbles) = self
            .feed_link
            .as_ref()
            .and_then(|link| link.bubbles.as_ref())
            .filter(|_| time_based && self.main_series_visible && self.replay.is_none())
        {
            let x = |i| idx_to_coord(start_idx + i, chart_rect.min.x);
            bubbles.render(&clipped_painter, visible_data, coords.bar_spacing, x, |p| {
                price_map.price_to_y(p)
            });
        }

        if self.main_series_visible
            && time_based
            && host.is_none()
            && self.replay.is_none()
            && (self.chart_type_params.bar_volume_labels || self.chart_type_params.bar_delta_labels)
            && self.chart_type != ChartType::VolumeFootprint
            && self.chart_type != ChartType::SessionVolumeProfile
            && let Some(flow) = self
                .feed_link
                .as_ref()
                .and_then(|link| link.footprint.as_ref())
        {
            let config = FootprintConfig {
                volume_decimals,
                ..FootprintConfig::from_chart_params(
                    &self.chart_type_params,
                    [colors.bullish, colors.bearish, colors.text, colors.text],
                    1,
                )
            };
            crate::chart::overlays::render_bar_labels(
                &clipped_painter,
                &crate::chart::coords::ChartMapping {
                    price: price_map,
                    ..coords.clone()
                },
                &self.state.data().bars,
                flow.view(),
                &config,
                [
                    self.chart_type_params.bar_volume_labels,
                    self.chart_type_params.bar_delta_labels,
                ],
            );
        }

        for id in front.iter().filter(|id| **id != super::SeriesId::MAIN) {
            #[cfg(feature = "drawings")]
            if layered {
                marks.push(Some(primitives::next_shape(&clipped_painter)));
            }
            paint_unhovered(id);
        }
        match on_top {
            Some(super::ChartElementId::Indicator(id)) => paint_overlay(&id),
            _ if main_on_top => paint_main_series(),
            Some(super::ChartElementId::Series(id)) => {
                if let Some(item) = self.main_pane_series().find(|item| item.id == id) {
                    self.paint_series(
                        &clipped_painter,
                        price_rect,
                        item,
                        self.series_map(item, price_rect),
                    );
                }
            }
            _ => {}
        }
        for study in studies
            .indicators()
            .iter()
            .filter(|study| self.shows_study(study.as_ref()))
        {
            // A study that keeps its plots on the price chart from a pane of its own.
            if study.plots_on_price() && !study.is_overlay() {
                let mapping = crate::chart::coords::ChartMapping {
                    price: price_map,
                    ..coords.clone()
                };
                rendering::IndicatorRenderer::render_study_layer(
                    &price_ctx,
                    study.as_ref(),
                    visible_data,
                    mapping.start_idx,
                    &mapping.price,
                    &mapping,
                    rendering::PlotLayer::Foreground,
                );
            }
            if study.segments_on_price() {
                crate::chart::indicators::plots::paint_price_segments(
                    &clipped_painter,
                    study.as_ref(),
                    &price_map,
                    &coords,
                );
            }
            if study.labels_on_price() {
                crate::chart::indicators::plots::paint_labels(
                    &clipped_painter,
                    study.as_ref(),
                    &price_map,
                    &coords,
                );
            }
        }
        self.paint_signals(ui, &coords);
        let target_lines = self
            .show_price_targets
            .then(|| painter.add(egui::Shape::Noop));

        primitives::paint_backgrounds(&clipped_painter, series_backgrounds);
        if grouped_primitives {
            for (item, view) in self.main_pass_primitives(&coords) {
                item.draw(&clipped_painter, &view, PrimitivePass::Series, factor);
            }
        } else {
            for (item, view) in self
                .main_primitives(&coords)
                .filter(|(item, _)| !item.replaces)
            {
                item.draw(&clipped_painter, &view, PrimitivePass::Series, factor);
            }
        }

        // Resolve a click on the main chart area into a selection. A drawing
        // sits on top and takes the click, which selects it alone, as in a
        // study's pane. Otherwise overlay indicators take priority over the
        // series beneath them; an empty-area click clears the selection. Clicks
        // in a study's pane are resolved where the panes are rendered, outside
        // this rect. A mark, or a click with the eraser or a drawing tool, keeps the selection.
        // Under the Magic cursor a click away from every drawing also throws its emoji.
        if response.clicked()
            && !drawing_tool_active
            && !eraser_mode
            && !marking
            && let Some(click_pos) = response.interact_pointer_pos()
        {
            #[cfg(feature = "drawings")]
            let on_drawing = self.drawings.hit_test(click_pos).is_some();
            #[cfg(not(feature = "drawings"))]
            let on_drawing = false;
            match element_at(click_pos) {
                Some((id, bar_idx)) if !on_drawing => self.selection.select(id, Some(bar_idx)),
                _ => self.selection.deselect(),
            }
            // The Magic cursor's burst is decorative: the click above selects as under the cross.
            #[cfg(feature = "drawings")]
            if self.throws_confetti(chart_rect, click_pos) {
                let now = ui.input(|input| input.time);
                self.cursor_modes.throw(chart_rect, click_pos, now);
            }
        }

        // Resolve a right-click into a context-menu target. Mirrors the
        // left-click priority (drawing > overlay indicator > series), and
        // right-clicking an object also selects it so the menu and the
        // selection handles agree. The captured target is
        // drained by the host via `take_right_click`, or consumed by
        // `ChartMenus`.
        if response.secondary_clicked()
            && let Some(click_pos) = response.interact_pointer_pos()
            && chart_rect.contains(click_pos)
        {
            let price = coords.y_to_price(click_pos.y);

            // Drawings sit on top of the series, so they take priority.
            #[cfg(feature = "drawings")]
            let drawing_hit = self.drawings.hit_test(click_pos);
            #[cfg(not(feature = "drawings"))]
            let drawing_hit: Option<usize> = None;

            self.right_click = Some(if let Some(drawing_id) = drawing_hit {
                // Right-clicking a drawing selects it and
                // clears any series/indicator selection so handles don't show
                // on two objects at once.
                self.selection.deselect();
                #[cfg(feature = "drawings")]
                {
                    if self.drawings.is_selected(drawing_id) {
                        let ids: Vec<_> = std::iter::once(drawing_id)
                            .chain(self.drawings.selected_ids())
                            .collect();
                        self.drawings.select_drawings(ids);
                    } else {
                        self.drawings.select(drawing_id);
                    }
                }
                RightClickTarget::Drawing {
                    drawing_id,
                    pos: click_pos,
                }
            } else {
                match element_at(click_pos) {
                    Some((id, bar_idx)) => {
                        self.selection.select(id, Some(bar_idx));
                        // An added series reads the click on its own scale, where it was hit.
                        let price = match id {
                            super::ChartElementId::Series(series) => self
                                .main_pane_series()
                                .find(|item| item.id == series)
                                .map_or(price, |item| {
                                    self.series_map(item, price_rect).y_to_price(click_pos.y)
                                }),
                            super::ChartElementId::Indicator(_) => price,
                        };
                        RightClickTarget::Element {
                            id,
                            bar_idx,
                            pos: click_pos,
                            price,
                        }
                    }
                    None => {
                        self.selection.deselect();
                        RightClickTarget::Background {
                            pos: click_pos,
                            price,
                        }
                    }
                }
            });
        }

        // What the pointer is over, for host pointer events, in the right-click priority.
        if let Some(pos) = pointer {
            #[cfg(feature = "drawings")]
            let drawing = self.drawings.hit_test(pos);
            #[cfg(not(feature = "drawings"))]
            let drawing: Option<usize> = None;
            // These primitives paint after the series layer. A renderer painted in its place in
            // the order has already covered what lies under it there.
            let covers_annotations = primitive_hit
                .as_ref()
                .is_some_and(|hit| hit.result.pass == PrimitivePass::Series);
            let hit = primitives::best_hit(
                primitive_hit,
                renderer_hit
                    .as_ref()
                    .filter(|hit| {
                        element_at(pos).map(|(id, _)| super::PointerTarget::Element(id))
                            == Some(hit.target.clone())
                    })
                    .cloned(),
            );
            if let Some(hit) = hit.as_ref().filter(|_| {
                drawing.is_none()
                    && response.hovered()
                    && !response.dragged()
                    && !self.zoom_mode_active
                    && !eraser_mode
                    && !drawing_tool_active
            }) {
                ui.ctx().set_cursor_icon(hit.result.cursor);
            }
            self.host_events.target = drawing
                .map(super::PointerTarget::Drawing)
                .or(hit.as_ref().map(|hit| hit.target.clone()))
                .or_else(|| element_at(pos).map(|(id, _)| super::PointerTarget::Element(id)));
            if covers_annotations {
                self.cover_annotation_hit();
            }
            self.host_events.primitive_hit =
                hit.filter(|_| drawing.is_none()).map(|hit| hit.result);
        }

        // Draw selection handles for whichever element is currently selected on
        // the main chart (overlay indicator line or series data points).
        self.render_main_chart_selection(&painter, &coords, visible_data, main_visible_range);

        self.paint_marks(&clipped_price_ctx, &coords, MarkerZOrder::AboveSeries);

        if show_right_axis || show_left_axis {
            let axis_painter =
                painter.with_clip_rect(painter.clip_rect().intersect(price_axis_rect));
            for (item, view) in self.axis_primitives(&coords, self.main_series_scale) {
                item.get()
                    .draw_price_axis(&axis_painter, price_axis_rect, &view);
            }
        }

        // The axis labels go at these depths, painted once the crosshair's tags are placed
        let price_labels = painter.add(egui::Shape::Noop);

        let axis_edge = if show_right_axis {
            price_axis_rect.right()
        } else {
            price_rect.left()
        };
        let show_price_axis = show_right_axis || show_left_axis;
        let study_axis = crate::config::PriceAxisOptions {
            show_study_values: self.config.price_axis.show_study_values,
            ..self.config.price_axis
        };
        let currency = self
            .instrument()
            .and_then(|instrument| instrument.currency.as_deref())
            .filter(|code| self.config.show_currency && !code.is_empty());
        let unit = self
            .instrument()
            .and_then(|instrument| instrument.unit.as_deref())
            .filter(|unit| self.config.show_unit && !unit.is_empty());
        let has_currency = currency.is_some() || unit.is_some();
        let mut tags = Vec::new();
        if has_currency {
            tags.push(Some(Rect::from_min_size(
                price_rect.min,
                egui::vec2(price_rect.width(), 24.0),
            )));
        }
        let mut pending_values = Vec::new();
        for (id, line) in self.price_lines.iter().filter(|_| self.main_series_visible) {
            self.paint_annotation_line(
                &painter,
                price_rect,
                &price_map,
                super::SeriesId::MAIN,
                *id,
                line,
            );
            if line.axis_label {
                pending_values.push((line.price, rendering::axes::axis_label_colors(line), false));
            }
        }
        #[cfg(feature = "ui")]
        let trading_outlined = std::mem::take(&mut self.trading_outlined);
        #[cfg(feature = "ui")]
        pending_values.extend(
            std::mem::take(&mut self.trading_tags)
                .into_iter()
                .enumerate()
                .map(|(index, (value, fill))| {
                    let outlined = trading_outlined.contains(&index);
                    let colors = if outlined {
                        (fill, ui.active_theme().chart.bg)
                    } else {
                        (rendering::axes::tag_text_color(fill), fill)
                    };
                    (value, colors, outlined)
                }),
        );

        // The newest TPO profile's captioned levels use their caption colours on the axis.
        if self.main_series_visible
            && footprint.is_none()
            && self.chart_type == ChartType::TimePriceOpportunity
            && self.chart_type_params.tpo_level_tags
            && let Some((_, config)) = &tpo_chart
        {
            let tick = render_ctx.tick_size;
            let source = self.tpo_bars(config);
            pending_values.extend(
                rendering::candles::tpo::latest_level_tags(
                    source.bars,
                    source.visible(start_idx..start_idx + visible_data.len()),
                    self.tpo_revision(),
                    (&source.config, tick),
                    &source.clock,
                    (price_rect, |i| coords.index_to_x(source.chart_position(i))),
                    (&ui.active_theme().chart, colors.bullish, colors.bearish),
                )
                .into_iter()
                .map(|(price, fill)| (price, (rendering::axes::tag_text_color(fill), fill), false)),
            );
        }

        // The close of the last bar with a value before the trading date of `time`.
        let previous_session_close = |time| {
            let bars = &self.state.data().bars;
            let date = exchange_session.trading_date(time);
            let index = bars
                .partition_point(|bar| exchange_session.trading_date(bar.time) < date)
                .checked_sub(1)?;
            crate::model::last_with_value(&bars[..=index]).map(|bar| bar.close)
        };
        // The previous session's close and the last close, for the previous close line and the
        // legend's day change.
        let session_closes = (self.config.show_symbol_prev_close
            || self.config.show_prev_close_line
            || self.config.show_last_day_change)
            .then(|| {
                let last = crate::model::last_with_value(&self.state.data().bars)?;
                previous_session_close(last.time).map(|previous| (previous, last.close))
            })
            .flatten();
        // The previous session's close and the tagged close, for the change on the last price tag.
        let tag_change = original_last
            .filter(|_| self.config.show_symbol_last_val && self.config.show_symbol_last_change)
            .and_then(|bar| Some((previous_session_close(bar.time)?, bar.close)))
            .filter(|(reference, close)| (close - reference).is_finite());
        if self.main_series_visible
            && (self.config.show_symbol_prev_close || self.config.show_prev_close_line)
            && let Some((previous_close, _)) = session_closes
        {
            let line = chart_line(
                &self.config.prev_close_line,
                previous_close,
                crate::config::ChartConfig::prev_close_fallback(&ui.active_theme()),
                self.config.show_prev_close_line,
            );
            rendering::render_price_line(
                &painter,
                price_rect,
                &price_map,
                &line,
                price_rect.left(),
                false,
                axis_edge,
            );
            if self.config.show_symbol_prev_close {
                pending_values.push((
                    previous_close,
                    rendering::axes::axis_label_colors(&line),
                    false,
                ));
            }
        }

        if self.main_series_visible
            && (self.config.show_average_close_line || self.config.show_average_close_label)
            && let Some(average) = average_close(visible_data)
        {
            let line = chart_line(
                &self.config.average_close_line,
                average,
                ui.active_theme().ui.info,
                self.config.show_average_close_line,
            );
            rendering::render_price_line(
                &painter,
                price_rect,
                &price_map,
                &line,
                price_rect.left(),
                false,
                axis_edge,
            );
            if self.config.show_average_close_label {
                pending_values.push((average, rendering::axes::axis_label_colors(&line), false));
            }
        }

        let style = &self.main_series_style;
        if self.main_series_visible
            && let Some(line) = super::series::base_line(&price_map, style)
        {
            rendering::render_price_line(
                &painter,
                price_rect,
                &price_map,
                &line,
                price_rect.left(),
                false,
                axis_edge,
            );
        }

        if self.main_series_visible
            && self.chart_type == ChartType::Heikin
            && !heikin_style.real_price_only
            && let Some((raw, color)) = original_last.zip(last_color)
        {
            let line = PriceLine::new(raw.close, color)
                .with_width(
                    if self.config.show_price_line && self.main_series_style.price_line_visible {
                        self.main_series_style.price_line_width
                    } else {
                        0.0
                    },
                )
                .with_style(self.main_series_style.price_line_style);
            rendering::render_price_line(
                &painter,
                price_rect,
                &price_map,
                &line,
                price_rect.left(),
                false,
                axis_edge,
            );
            if self.config.show_symbol_last_val && self.main_series_style.last_value_visible {
                pending_values.push((raw.close, rendering::axes::axis_label_colors(&line), false));
            }
        }

        let last_price_tag = if let Some((last, line)) = last.zip(last_price_line) {
            let line = if price_line_below {
                line.with_width(0.0)
            } else {
                line
            };
            // Only a countdown drawn on the axis repaints, when its seconds next change on a running
            // clock. A replay's clock moves only with the frames its host already runs.
            let countdown = self.current_bar_countdown().filter(|_| {
                line.axis_label
                    && price_map
                        .range()
                        .contains(price_map.transform().to_scale(last.close))
            });
            if countdown.is_some()
                && self.replay_time().is_none()
                && let Some(now) = self.chart_time()
            {
                let nanos = u64::from(now.timestamp_subsec_nanos() % 1_000_000_000);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_nanos(1_000_000_000 - nanos));
            }
            let change = tag_change.map(|(reference, close)| {
                let precision = self
                    .readout_price_decimals()
                    .map_or_else(|| crate::scales::price_decimals(close), usize::from);
                let formatter = self.series_price_formatter(super::SeriesId::MAIN);
                let (_, absolute, percent) = rendering::price_change_text(
                    &self.value_formatters(formatter.as_deref()),
                    price_map.thousands_sep(),
                    precision,
                    reference,
                    close,
                );
                format!("{absolute} ({percent})")
            });
            let below = [change.as_deref(), countdown.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n");
            let quote_tags = rendering::axes::render_quote_tags_with_countdown(
                &painter,
                price_rect,
                &price_map,
                &line,
                self.session_quote
                    .as_ref()
                    .filter(|_| show_price_axis && self.config.show_extended_session_price)
                    .map(|quote| (quote, self.config.extended_session_price_color)),
                (show_volume && show_price_axis && !cfg!(feature = "studies")).then_some({
                    let tagged = original_last.unwrap_or(last);
                    (
                        tagged.volume,
                        // The tag takes the colour of the bar's direction in the applied theme,
                        // as its volume bar does.
                        if tagged.close >= tagged.open {
                            ui.active_theme().chart.candle_up
                        } else {
                            ui.active_theme().chart.candle_down
                        },
                    )
                }),
                axis_edge,
                (!below.is_empty()).then_some(below.as_str()),
                self.instrument()
                    .and_then(|instrument| instrument.volume_decimals),
                if has_currency { 24.0 } else { 0.0 },
                price_formatter.as_deref(),
                self.volume_formatter.as_deref(),
                self.config.price_axis.allow_label_overlap,
                if self.config.price_axis.show_symbol_name {
                    &self.symbol
                } else {
                    ""
                },
            );
            tags.extend([quote_tags[1], quote_tags[2]]);
            quote_tags[0]
        } else {
            None
        };

        tags.push(last_price_tag);
        if show_price_axis {
            // Labels that sit closer than a tag is high stack in the order of their prices.
            let mut shown: Vec<_> = pending_values
                .iter()
                .filter(|(value, ..)| {
                    price_map
                        .range()
                        .contains(price_map.transform().to_scale(*value))
                })
                .map(|(value, colors, outlined)| {
                    (price_map.price_to_y(*value), *value, *colors, *outlined)
                })
                .collect();
            shown.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut ys: Vec<_> = shown.iter().map(|shown| shown.0).collect();
            if !self.config.price_axis.allow_label_overlap {
                ys = rendering::axes::spread_axis_ys(&painter, &ys);
            }
            for ((_, value, colors, outlined), y) in shown.into_iter().zip(ys) {
                let label = price_map.label(
                    price_map.transform().to_scale(value),
                    rendering::axes::tag_decimals(&price_map, price_map.price_to_y(value)),
                    price_formatter.as_deref(),
                );
                let tag = rendering::axes::render_axis_value(
                    &painter,
                    price_rect,
                    axis_edge,
                    y,
                    label,
                    colors,
                    &tags,
                    self.config.price_axis.allow_label_overlap,
                );
                if outlined && let Some(rect) = tag {
                    painter.rect_stroke(
                        rect,
                        2.0,
                        egui::Stroke::new(1.0, colors.0),
                        egui::StrokeKind::Inside,
                    );
                }
                tags.push(tag);
            }
        }
        if show_price_axis {
            for (value, colors, map, label) in
                self.secondary_axis_values(self.main_series_scale, price_rect)
            {
                tags.push(rendering::axes::render_axis_value(
                    &painter,
                    price_rect,
                    axis_edge,
                    map.price_to_y(value),
                    label,
                    colors,
                    &tags,
                    self.config.price_axis.allow_label_overlap,
                ));
            }
        }
        let mut fixed_price_labels = Vec::new();
        if show_price_axis {
            let (fixed, automatic): (Vec<_>, Vec<_>) = self
                .axis_primitives(&coords, self.main_series_scale)
                .flat_map(|(item, view)| {
                    let map = view.mapping.price;
                    item.get()
                        .price_axis_labels(&view)
                        .into_iter()
                        .map(move |label| (label, map))
                })
                .partition(|(label, _)| label.fixed_coordinate.is_some());
            fixed_price_labels = fixed;
            rendering::axes::render_primitive_price_labels(
                &painter,
                price_rect,
                axis_edge,
                automatic,
                &mut tags,
                self.config.price_axis.allow_label_overlap,
            );
        }
        let mut independent_axis_width =
            self.paint_series_axes(ui, &painter, rect, &coords, &colors);
        for (key, axis) in self.pane_scale_axes(main_pane, rect, price_rect) {
            let super::PaneScale::Study(id) = key else {
                continue;
            };
            let Some(idx) = self.study_ids.iter().position(|study| *study == id) else {
                continue;
            };
            let study = studies.indicators()[idx].as_ref();
            let mapping = crate::chart::rendering::study_mapping(study, &coords);
            independent_axis_width =
                independent_axis_width.max(crate::chart::rendering::render_study_axis(
                    &painter,
                    &[study],
                    &mapping,
                    axis,
                    &study_axis,
                    None,
                    colors.text,
                    &|pos| self.background_at(rect, pos),
                ));
        }
        if show_price_axis && study_axis.show_study_values {
            let last_in_view = rendering::axes::last_bar_in_view(&coords);
            let relative = matches!(
                price_map.transform().mode,
                crate::scales::PriceScaleMode::Percentage
                    | crate::scales::PriceScaleMode::IndexedTo100
            );
            for (idx, study) in studies
                .indicators()
                .iter()
                .enumerate()
                .filter(|(idx, _)| study_indices.contains(idx))
            {
                // A chart type that hides volume tags no volume value.
                if study.is_volume() && !self.chart_type.supports_volume() {
                    continue;
                }
                if study.is_volume()
                    && !matches!(study.scale(), crate::studies::StudyScale::Shared(_))
                {
                    if self.main_series_visible {
                        let rect = super::volume::overlay_rect(price_rect, &self.config);
                        let mapping = super::volume::mapping(
                            &coords,
                            rect,
                            study.as_ref(),
                            &(start_idx..end_idx),
                            Some(&self.merge_groups),
                        );
                        super::volume::tags(
                            &painter,
                            price_rect,
                            &mapping.price,
                            study.as_ref(),
                            last_in_view,
                            axis_edge,
                            &mut tags,
                            &study_axis,
                        );
                    }
                    continue;
                }
                if study.scale() != crate::studies::StudyScale::Main
                    && study.scale() != crate::studies::StudyScale::Shared(self.main_series_scale)
                {
                    continue;
                }
                let formatter = self
                    .study_formatter(self.study_ids[idx], study.value_format())
                    .filter(|_| !relative)
                    .or_else(|| price_formatter.clone());
                rendering::axes::render_study_tags(
                    &painter,
                    price_rect,
                    &price_map,
                    study.as_ref(),
                    last_in_view,
                    axis_edge,
                    &mut tags,
                    formatter.as_deref(),
                    &study_axis,
                );
            }
        }

        let trading_bid_ask = {
            #[cfg(feature = "ui")]
            {
                std::mem::take(&mut self.trading_bid_ask)
            }
            #[cfg(not(feature = "ui"))]
            {
                false
            }
        };
        if self.main_series_visible {
            // Each value, its name, style and colour without one, and whether its line and its
            // tag show.
            let mut values = Vec::new();
            let high_low_lines = self
                .config
                .show_high_low_lines
                .unwrap_or(self.config.show_high_low);
            if self.config.show_high_low || high_low_lines {
                let high = visible_data
                    .iter()
                    .map(|bar| bar.high)
                    .fold(f64::NEG_INFINITY, f64::max);
                let low = visible_data
                    .iter()
                    .map(|bar| bar.low)
                    .fold(f64::INFINITY, f64::min);
                values.extend([
                    (
                        high,
                        "High",
                        self.config.high_line,
                        colors.bullish,
                        high_low_lines,
                        self.config.show_high_low,
                    ),
                    (
                        low,
                        "Low",
                        self.config.low_line,
                        colors.bearish,
                        high_low_lines,
                        self.config.show_high_low,
                    ),
                ]);
            }
            let bid_ask_lines = self
                .config
                .show_bid_ask_lines
                .unwrap_or(self.config.show_bid_ask);
            let bid_ask_tags = self.config.show_bid_ask || trading_bid_ask;
            if (bid_ask_lines || bid_ask_tags)
                && let Some(quote) = self.quote.as_ref().filter(|quote| {
                    quote.bid.is_finite()
                        && quote.ask.is_finite()
                        && quote.bid <= quote.ask
                        && quote.spread().is_finite()
                })
            {
                values.extend([
                    (
                        quote.bid,
                        "Bid",
                        self.config.bid_line,
                        ui.active_theme().ui.accent,
                        bid_ask_lines,
                        bid_ask_tags,
                    ),
                    (
                        quote.ask,
                        "Ask",
                        self.config.ask_line,
                        ui.active_theme().chart.candle_down,
                        bid_ask_lines,
                        bid_ask_tags,
                    ),
                ]);
            }
            for (value, name, style, fallback, line_shown, tag_shown) in values {
                let line = chart_line(&style, value, fallback, line_shown);
                rendering::render_price_line(
                    &painter,
                    price_rect,
                    &price_map,
                    &line,
                    price_rect.left(),
                    false,
                    axis_edge,
                );
                let color = line.color;
                if show_price_axis
                    && tag_shown
                    && price_map
                        .range()
                        .contains(price_map.transform().to_scale(value))
                {
                    let price = price_map.label(
                        price_map.transform().to_scale(value),
                        rendering::axes::tag_decimals(&price_map, price_map.price_to_y(value)),
                        price_formatter.as_deref(),
                    );
                    let quote = name == "Bid" || name == "Ask";
                    let label = if quote {
                        price
                    } else {
                        format!("{} {price}", l10n::text(ui.ctx(), name))
                    };
                    let text_color = rendering::axes::tag_text_color(color);
                    let tag = rendering::axes::render_axis_value(
                        &painter,
                        price_rect,
                        axis_edge,
                        price_map.price_to_y(value),
                        label,
                        (text_color, color),
                        &tags,
                        self.config.price_axis.allow_label_overlap,
                    );
                    if quote && let Some(rect) = tag {
                        let badge = painter.layout_no_wrap(
                            l10n::text(ui.ctx(), name),
                            rendering::axes::axis_font(ui.ctx()),
                            text_color,
                        );
                        let box_rect = Rect::from_min_size(
                            egui::pos2(
                                if axis_edge <= price_rect.left() {
                                    rect.right() + 1.0
                                } else {
                                    rect.left() - badge.size().x - 8.0
                                },
                                rect.top(),
                            ),
                            egui::vec2(badge.size().x + 7.0, rect.height()),
                        );
                        painter.rect_filled(box_rect, 2.0, color);
                        painter.galley(box_rect.center() - badge.size() / 2.0, badge, text_color);
                    }
                    tags.push(tag);
                }
            }
        }

        if self.config.show_time_labels {
            let axis = self.time_axis_rect;
            let axis_painter = painter.with_clip_rect(painter.clip_rect().intersect(axis));
            for (item, view) in self.time_axis_primitives(&coords) {
                item.get().draw_time_axis(&axis_painter, axis, &view);
            }
        }
        let time_labels = painter.add(egui::Shape::Noop);
        // Kept apart from the price tags, which size the price axis.
        let mut time_tags = Vec::new();
        let mut fixed_time_labels = Vec::new();
        if self.config.show_time_labels {
            let axis = self.time_axis_rect;
            let labels: Vec<_> = self
                .time_axis_primitives(&coords)
                .flat_map(|(item, view)| {
                    item.get()
                        .time_axis_labels(&view)
                        .into_iter()
                        .filter_map(move |label| {
                            let x = label
                                .fixed_coordinate
                                .map(|offset| axis.left() + offset)
                                .or_else(|| view.time_to_x(label.time))?;
                            Some((x, label))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            for (x, label) in labels {
                if label.fixed_coordinate.is_some() {
                    fixed_time_labels.push((x, label));
                } else {
                    time_tags.push(rendering::axes::render_primitive_time_label(
                        &painter, axis, x, label,
                    ));
                }
            }
            for (_, study) in self
                .study_ids
                .iter()
                .zip(self.rendered_studies().indicators())
                .filter(|(id, study)| {
                    self.shows_study(study.as_ref()) && self.series_pane(**id) == Some(main_pane)
                })
            {
                for plot in study.volume_profiles(rendering::volume_profile::profile_range(&coords))
                {
                    let Some((date, [r, g, b, a])) = plot.profile.expiry_tag else {
                        continue;
                    };
                    let index = if plot.right_aligned {
                        plot.bars.end.saturating_sub(1)
                    } else {
                        plot.bars.start
                    };
                    let Some(time) = date.and_hms_opt(0, 0, 0).map(|time| time.and_utc()) else {
                        continue;
                    };
                    time_tags.push(rendering::axes::render_primitive_time_label(
                        &painter,
                        axis,
                        coords.idx_to_x(index),
                        super::TimeAxisLabel::new(
                            time,
                            date.to_string(),
                            egui::Color32::from_rgba_unmultiplied(r, g, b, a),
                        ),
                    ));
                }
            }
        }

        // Handle drawing tools
        #[cfg(feature = "drawings")]
        {
            // Clone/extract values before mutable borrow of self
            let timescale = self.state.time_scale().clone();

            let drawing_history = self.history.start_drawing_action(&mut self.drawings);
            // Temporarily take cursor_modes and the drawings to avoid borrow conflict
            let mut cursor_modes = std::mem::take(&mut self.cursor_modes);
            let mut drawings = std::mem::take(&mut self.drawings);

            // A mark owns the primary gesture: the drawings see the hover but no press, click or
            // drag.
            let drawing_response = cursor_modes.drawing_response(&response);
            self.handle_drawings(
                ui,
                &mut drawings,
                &mut cursor_modes,
                &drawing_response,
                price_rect,
                &price_map,
                &painter,
                &timescale,
                (time_scale.as_ref(), bar_seconds),
            );

            // Render eraser highlight if in eraser mode
            self.render_eraser_highlight(&painter, &drawings, &cursor_modes);

            // Put them back
            self.drawings = drawings;
            self.cursor_modes = cursor_modes;
            self.history
                .finish_drawing_action(&mut self.drawings, drawing_history);
            Self::queue_layered_drawings(
                &self.drawings,
                &mut self.layered_drawings,
                painter.layer_id(),
                &marks,
            );
        }
        #[cfg(feature = "drawings")]
        if let Some(id) = pointer.and_then(|pos| self.drawings.hit_test(pos)) {
            self.cover_annotation_hit();
            self.host_events.target = Some(super::PointerTarget::Drawing(id));
            self.host_events.primitive_hit = None;
        }
        self.paint_marks(&clipped_price_ctx, &coords, MarkerZOrder::Top);
        if !self.hide_foreground {
            self.paint_primitives(&painter, &coords, PrimitivePass::Above);
            if self.host_events.annotation_target.borrow().is_some()
                && pointer
                    .and_then(|pos| {
                        primitives::primitive_at(self.main_pass_primitives(&coords), pos)
                    })
                    .is_some_and(|hit| hit.result.pass == PrimitivePass::Above)
            {
                self.cover_annotation_hit();
            }
        }

        // Placed after the drawings handled this frame's input, so a dragged line's tags move
        // with it in the same frame.
        #[cfg(feature = "drawings")]
        {
            let mut prices = Vec::new();
            for tag in self.drawings.axis_tags(
                price_rect,
                ui.active_theme().chart.axis_text_secondary,
                self.state.shown(),
                self.state.revision(),
                self.drawing_executions(),
            ) {
                match tag {
                    crate::drawings::manager::DrawingAxisTag::Price {
                        price,
                        color,
                        decimals,
                    } => {
                        if show_price_axis
                            && price.is_finite()
                            && price_map
                                .range()
                                .contains(price_map.transform().to_scale(price))
                        {
                            prices.push((price_map.price_to_y(price), price, color, decimals));
                        }
                    }
                    crate::drawings::manager::DrawingAxisTag::Time { x, anchor, color } => {
                        if self.config.show_time_labels
                            && let Some(time) = self.drawing_point_time(&anchor)
                        {
                            time_tags.push(Some(rendering::axes::paint_crosshair_tag(
                                &painter,
                                Pos2::new(x, time_axis_top + 1.5),
                                egui::Align2::CENTER_TOP,
                                chart_rect.left()..=chart_rect.right(),
                                scale.format_crosshair(time, bar_seconds),
                                (rendering::axes::tag_text_color(color), color),
                                rendering::axes::axis_font(ui.ctx()),
                                25.0,
                                None,
                            )));
                        }
                    }
                }
            }
            if !prices.is_empty() {
                // As the price lines' tags: tags closer than a tag is high stack in price order.
                prices.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut ys: Vec<_> = prices.iter().map(|price| price.0).collect();
                if !self.config.price_axis.allow_label_overlap {
                    ys = rendering::axes::spread_axis_ys(&painter, &ys);
                }
                for ((_, price, color, decimals), y) in prices.into_iter().zip(ys) {
                    let label = price_map.label(
                        price_map.transform().to_scale(price),
                        decimals.map_or_else(
                            || {
                                rendering::axes::tag_decimals(
                                    &price_map,
                                    price_map.price_to_y(price),
                                )
                            },
                            usize::from,
                        ),
                        price_formatter.as_deref(),
                    );
                    tags.push(rendering::axes::render_axis_value(
                        &painter,
                        price_rect,
                        axis_edge,
                        y,
                        label,
                        (rendering::axes::tag_text_color(color), color),
                        &tags,
                        self.config.price_axis.allow_label_overlap,
                    ));
                }
            }
        }

        // Pinned tags go above every other tag and below the crosshair's, which stay readable.
        for (x, label) in fixed_time_labels {
            time_tags.push(rendering::axes::render_primitive_time_label(
                &painter,
                self.time_axis_rect,
                x,
                label,
            ));
        }

        rendering::axes::render_primitive_price_labels(
            &painter,
            price_rect,
            axis_edge,
            fixed_price_labels,
            &mut tags,
            self.config.price_axis.allow_label_overlap,
        );

        // Draw crosshair with options from chart_options. The pointer still hovers the chart
        // while a context menu is open, so the crosshair, its labels and the tooltip wait until
        // the menu closes.
        #[cfg(feature = "drawings")]
        let eraser_mode = self.drawings.eraser_mode;
        // A handle or body drag runs without an active tool and keeps the readout off the drawing,
        // as a box-zoom selection keeps it off the bars it selects.
        #[cfg(feature = "drawings")]
        let drawing_interaction_active = self.box_zoom.active
            || self.drawings.active_tool.is_some()
            || self.drawings.dragging_handle.is_some();
        #[cfg(not(feature = "drawings"))]
        let drawing_interaction_active = self.box_zoom.active;
        let menu_open = self.menu_open || response.secondary_clicked();
        self.menu_open = menu_open;
        let mut crosshair_tags = [None; 2];
        let mut table_rect = price_rect;
        for (id, study) in self
            .study_ids
            .iter()
            .zip(self.rendered_studies().indicators())
            .filter(|(id, study)| {
                self.shows_study(study.as_ref()) && self.series_pane(**id) == Some(main_pane)
            })
        {
            if let Some(table) = study.table() {
                table_rect.max.y =
                    crate::studies::table::paint(ui, table_rect, table, ui.scope_id().with(id))
                        .top()
                        - 8.0;
            }
        }
        let hover_pos = if touch_tracking {
            touch_readout
                .position
                .filter(|pos| hover_rect.contains(*pos))
        } else {
            self.axis_hover
                .filter(|(_, tag)| {
                    ui.input(|input| {
                        input.pointer.hover_pos().is_some_and(|pos| {
                            cfg!(feature = "icons")
                                && show_price_button
                                && rendering::axes::crosshair_price_button_rect(*tag).contains(pos)
                        })
                    })
                })
                .map(|(pos, _)| pos)
                .or_else(|| {
                    ui.input(|input| input.pointer.hover_pos()).filter(|pos| {
                        hover_rect.contains(*pos) && ui.rect_contains_pointer(hover_rect)
                    })
                })
        };
        if touch_tracking {
            self.host_events.touch_position = Some(hover_pos);
        }
        let hover_pos = hover_pos.and_then(|pos| self.crosshair_position(pos, &coords));
        let crosshair_point = hover_pos.and_then(|pos| self.pointer_time(pos));
        let crosshair_time = crosshair_point.and_then(|(time, _)| time);
        let mut study_action = None;
        let mut series_action = None;
        let mut legend_bottom = price_rect.top() + 8.0;
        {
            // The local pointer takes precedence over a crosshair this chart received from a
            // linked chart or the host, as drawn below.
            let crosshair_x = hover_pos.map(|pos| pos.x).or_else(|| {
                self.synced_crosshair_bar_idx
                    .filter(|_| !menu_open)
                    .and_then(|index| {
                        self.crosshair_position(
                            Pos2::new(coords.index_to_x(index), price_rect.center().y),
                            &coords,
                        )
                    })
                    .map(|pos| pos.x)
                    .filter(|x| coords.is_x_visible(*x))
            });
            let visible_data = self.state.visible_data();
            self.readout_index = crosshair_x
                .and_then(|x| coords.local_idx_at_x(x, visible_data.len()))
                .map(|index| start_idx + index);
            if let Some((strip, edge)) = &tpo_strip {
                self.paint_tpo_statistics_strip(
                    &painter,
                    *strip,
                    price_rect,
                    start_idx..end_idx,
                    edge,
                );
            }
            let selected = self.readout_index.unwrap_or_else(|| {
                // The last bar with a value, before any whitespace bars at the end.
                let shown = self.state.shown();
                shown
                    .iter()
                    .rposition(|bar| !bar.is_whitespace())
                    .unwrap_or(shown.len().saturating_sub(1))
            });
            if let Some((bar, previous_close)) = self.readout_bar_at(selected) {
                let session_close = (self.config.compact_legend
                    && self.config.compact_legend_day_change)
                    .then(|| self.readout_session_close(selected, &exchange_session))
                    .flatten();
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
                    crate::model::last_with_value(self.bars(super::SeriesId::MAIN))
                        .map(|bar| bar.close)
                });
                #[cfg(not(feature = "ui"))]
                let last_price = None;
                let show_quote_boxes = self.config.show_quote_boxes;
                #[cfg(feature = "ui")]
                let show_quote_boxes =
                    !std::mem::take(&mut self.trading_read_only) && show_quote_boxes;
                self.quote_buttons = self.main_series_visible
                    && show_quote_boxes
                    && rendering::quote_prices(self.quote.as_ref(), last_price).is_some();
                let mut legend = super::Legend::new(&self.symbol, &timeframe, &bar);
                let statuses: Vec<_> = self
                    .legend_statuses
                    .iter()
                    .map(|(text, color, background)| super::LegendStatus {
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
                let raw_price_formatter = self.series_price_formatter(super::SeriesId::MAIN);
                legend.formatters = self.value_formatters(raw_price_formatter.as_deref());
                legend.study_formatters = &study_formatters;
                legend.study_ids = &self.study_ids;
                legend.thousands_sep = price_map.thousands_sep();
                legend.price_decimals = self.readout_price_decimals();
                legend.instrument = self.instrument();
                legend.badge = self.legend_badge.clone();
                legend.show_logo = self.config.show_legend_badge;
                legend.statuses = &statuses;
                legend.quote = self.quote.as_ref().filter(|_| {
                    self.main_series_visible && show_quote_boxes && !self.config.quote_panel
                });
                legend.last_price = last_price.filter(|_| {
                    self.main_series_visible && show_quote_boxes && !self.config.quote_panel
                });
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
                legend.day_change =
                    session_closes.filter(|_| values && self.config.show_last_day_change);
                legend.study_backdrop = self.config.indicator_backdrop();
                legend.extended_hours = &extended_hours;
                let background = |pos: Pos2| self.background_at(rect, pos);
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
                legend.show_volume =
                    values && self.chart_type.supports_volume() && self.config.show_legend_volume;
                #[cfg(feature = "ui")]
                {
                    legend.quantity =
                        order_quantity.map(|quantity| (quantity, order_quantity_text));
                    legend.presets = order_presets;
                }
                let ((quote_action, study_settings, bottom, quantity, main_action, preset), panel) =
                    ui.push_id(shown.id, |ui| {
                        let result = legend.show_with_colors(
                            ui,
                            Rect::from_min_max(
                                price_rect.min,
                                egui::pos2(
                                    (price_rect.right() - 48.0).min(rect.right() - 100.0),
                                    price_rect.bottom(),
                                ),
                            ),
                            &colors,
                            Some(&study_indices),
                            if self.layout_link_controls {
                                rect.right() - super::layout::LINK_CONTROLS_INSET
                            } else {
                                f32::INFINITY
                            },
                        );
                        let panel = (self.config.quote_panel
                            && self.main_series_visible
                            && show_quote_boxes)
                            .then(|| rendering::quote_prices(self.quote.as_ref(), last_price))
                            .flatten()
                            .map(|prices| {
                                legend.show_quote_panel(
                                    ui,
                                    &colors,
                                    price_rect.shrink(8.0),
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
                study_action = study_settings;
                series_action = main_action;
                legend_bottom = bottom;
            }
        }
        let (legend_bottom, overlay_remove) = self.paint_secondary_legend(
            ui,
            shown.id,
            &painter,
            price_rect,
            legend_bottom + 4.0,
            self.main_pane_series(),
        );
        #[cfg(feature = "studies")]
        if let Some((step, tick, profiles, shown)) = &execution_profiles {
            for profile in &profiles[*shown..] {
                let step = step * profile.group as f64;
                let levels = &profile.volume.levels;
                let Some(((&low, _), (&high, _))) =
                    levels.first_key_value().zip(levels.last_key_value())
                else {
                    continue;
                };
                if [
                    low as f64 * step - tick * 0.5,
                    (high as f64 + 1.0) * step - tick * 0.5,
                ]
                .into_iter()
                .all(|p| price_map.range().contains(transform.to_scale(p)))
                {
                    continue;
                }
                let mut labels = Vec::new();
                if self.trade_profile_settings().poc
                    && let Some(poc) = profile.volume.poc()
                {
                    labels.push(("POC", (poc as f64 + 0.5) * step - tick * 0.5));
                }
                if let Some((low, high)) = self
                    .trade_profile_settings()
                    .value_area
                    .and_then(|s| profile.volume.value_area(s))
                {
                    labels.extend([
                        ("VAH", (high as f64 + 1.0) * step - tick * 0.5),
                        ("VAL", low as f64 * step - tick * 0.5),
                    ]);
                }
                let bars = &self.state.data().bars;
                let first = bars.partition_point(|b| b.time < profile.range.start);
                let end = bars.partition_point(|b| b.time < profile.range.end);
                self.paint_profile_context(
                    ui,
                    &coords,
                    (coords.idx_to_x(first) - coords.bar_spacing * 0.45)
                        ..(coords.idx_to_x(end.saturating_sub(1)) + coords.bar_spacing * 0.5),
                    profile.range.start,
                    &labels,
                    legend_bottom + 6.0,
                );
            }
        }
        if self.main_series_visible
            && footprint.is_none()
            && self.chart_type == ChartType::TimePriceOpportunity
            && self.state.price_scale().is_manual()
            && let Some((_, config)) = &tpo_chart
        {
            let source = self.tpo_bars(config);
            rendering::candles::tpo::visit_profiles(
                source.bars,
                source.visible(start_idx..end_idx),
                self.tpo_revision(),
                (&source.config, render_ctx.tick_size),
                &source.clock,
                (price_rect, |i| coords.index_to_x(source.chart_position(i))),
                |profile, config, anchor, column, _, _| {
                    let cropped = [
                        profile.row_span(profile.profile_low).0,
                        profile.row_span(profile.profile_high).1,
                    ]
                    .into_iter()
                    .any(|p| !price_map.range().contains(transform.to_scale(p)));
                    if !cropped {
                        return;
                    }
                    let mut labels = Vec::new();
                    if config.show_poc {
                        labels.push(("POC", profile.poc_price));
                    }
                    if config.show_value_area && config.show_value_area_high {
                        labels.push(("VAH", profile.value_area_high));
                    }
                    if config.show_value_area && config.show_value_area_low {
                        labels.push(("VAL", profile.value_area_low));
                    }
                    let widest = rendering::candles::tpo::profile_columns(profile, config);
                    self.paint_profile_context(
                        ui,
                        &coords,
                        anchor..anchor + column * widest as f32,
                        profile.session_date,
                        &labels,
                        legend_bottom + 6.0,
                    );
                },
            );
        }
        if let Some(lines) = target_lines {
            self.paint_targets(ui, &coords, legend_bottom + 4.0, lines);
        }

        if self.chart_options.time_scale.ignore_whitespace_indices
            || self.chart_options.time_scale.ignore_hidden_indices
        {
            self.last_crosshair = None;
        }
        if let Some(hover_pos) = hover_pos {
            // After the last bar the time continues into whitespace, for the label and linked charts.
            let whitespace_time = crosshair_point
                .filter(|(time, _)| time.is_none())
                .and_then(|(_, index)| self.whitespace_time(index));
            // Cache the hover bar index for multi-chart sync
            self.last_hover_bar_idx = crosshair_point
                .filter(|(time, _)| time.is_some())
                .map(|(_, index)| index);
            self.last_hover_whitespace = whitespace_time;

            if !menu_open {
                let mut tooltip_options = self.chart_options.tooltip.clone();
                tooltip_options.enabled &= self.main_series_visible;
                tooltip_options.show_volume &= self.chart_type.supports_volume();
                // A touch readout is a held readout, whatever the mouse uses.
                tooltip_options.on_long_press |= touch_tracking;
                let held = touch_readout.position.is_some()
                    || (!touch_tracking && ui.input(|input| input.pointer.primary_down()));
                let held_values = tooltip_options.enabled
                    && tooltip_options.on_long_press
                    && held
                    && !eraser_mode
                    && !drawing_interaction_active;
                let mut crosshair_options = self.chart_options.crosshair;
                // Arrow keeps the axis labels, which a hidden crosshair never shows.
                if (held_values || eraser_mode)
                    && crosshair_options.style != crate::config::CrosshairStyle::Hidden
                {
                    crosshair_options.style = crate::config::CrosshairStyle::Arrow;
                }
                let index = coords
                    .local_idx_at_x(hover_pos.x, visible_data.len())
                    .map(|local| start_idx + local)
                    .filter(|index| Some(self.state.shown()[*index].time) == crosshair_time);
                let snapped = if price_rect.contains(hover_pos) {
                    match self.anchor_crosshair_y(ui.ctx(), hover_pos.y) {
                        Some(y) => Pos2::new(hover_pos.x, y),
                        None => index.map_or(hover_pos, |index| {
                            self.snap_crosshair(hover_pos, &price_map, index)
                        }),
                    }
                } else {
                    hover_pos
                };
                self.last_crosshair = crosshair_time.or(whitespace_time).map(|time| {
                    let main = price_rect.contains(hover_pos) && !volume_rect.contains(hover_pos);
                    (time, main.then(|| price_map.y_to_price(snapped.y)))
                });
                self.last_crosshair_series = None;
                crosshair_options.mode = crate::config::CrosshairMode::Normal;
                let mut main_options = crosshair_options;
                if volume_rect.contains(hover_pos) {
                    main_options.horz_line_visible = false;
                    main_options.horz_label_visible = false;
                    // No price for the dot: the time line alone, as Full draws it.
                    if main_options.style == crate::config::CrosshairStyle::Dot {
                        main_options.style = crate::config::CrosshairStyle::Full;
                    }
                }
                self.pointer_dot |= rendering::paints_dot(&main_options, price_rect, snapped)
                    && ui.rect_contains_pointer(price_rect);
                crosshair_tags = rendering::render_crosshair_at_time(
                    &price_ctx,
                    snapped,
                    crosshair_time.or(whitespace_time),
                    &price_map,
                    &main_options,
                    time_axis_top,
                    axis_edge,
                    last_price_tag,
                    scale,
                    bar_seconds,
                    price_formatter.as_deref(),
                );
                if let Some(index) = index
                    .filter(|_| crosshair_options.style != crate::config::CrosshairStyle::Hidden)
                {
                    if self.main_series_visible {
                        let bar = &self.state.shown()[index];
                        let value = self
                            .main_price_source()
                            .compute(bar.open, bar.high, bar.low, bar.close);
                        let share = rendering::candles::gradient_share(
                            line_gradient,
                            self.state.time_scale().idx_to_coord(
                                index,
                                price_rect.min.x,
                                price_rect.width(),
                            ),
                        );
                        if let Some(color) = rendering::candles::line_color_at(
                            self.chart_type,
                            &self.chart_type_params.styles,
                            self.chart_type_params.baseline,
                            &price_map,
                            price_rect,
                            value,
                            bar,
                            share,
                        ) {
                            let point =
                                Pos2::new(coords.idx_to_x(index), price_map.price_to_y(value));
                            rendering::candles::render_crosshair_marker(
                                &painter.with_clip_rect(price_rect),
                                point,
                                &self.chart_type_params.styles,
                                color,
                                self.background_at(rect, point),
                            );
                        }
                    }
                    for item in self.main_pane_series() {
                        self.paint_series_crosshair_marker(
                            &painter,
                            price_rect,
                            item,
                            self.series_map(item, price_rect),
                            index,
                            |point| self.background_at(rect, point),
                        );
                    }
                }

                if volume_rect.contains(hover_pos)
                    && let Some(map) = volume_map
                {
                    let mut pos = hover_pos;
                    if let Some(index) = index {
                        pos.x = coords.idx_to_x(index);
                        if self.chart_options.crosshair.mode.snaps() {
                            pos.y = map.price_to_y(self.state.shown()[index].volume);
                        }
                    }
                    let mut options = crosshair_options.resolved(ui.ctx());
                    options.vert_line_visible = false;
                    let context = RenderContext::new(&painter, volume_rect);
                    self.pointer_dot |= rendering::paints_dot(&options, volume_rect, pos)
                        && ui.rect_contains_pointer(volume_rect);
                    rendering::render_crosshair_lines(
                        &context,
                        pos,
                        &options,
                        volume_rect.bottom(),
                    );
                    crosshair_tags[0] = rendering::render_crosshair_price_tag(
                        &context,
                        pos,
                        &map,
                        &options,
                        price_axis_rect.x_range(),
                        None,
                        Some(rendering::axes::volume_text(
                            map.y_to_price(pos.y),
                            self.instrument()
                                .and_then(|instrument| instrument.volume_decimals),
                            self.volume_formatter.as_deref(),
                        )),
                    );
                }

                if tooltip_options.enabled
                    && (!tooltip_options.on_long_press || held)
                    && !eraser_mode
                    && !drawing_interaction_active
                    && let Some(local_idx) = coords.local_idx_at_x(hover_pos.x, visible_data.len())
                    && Some(visible_data[local_idx].time) == crosshair_time
                    && !visible_data[local_idx].is_whitespace()
                    && let Some((candle, previous_close)) =
                        self.readout_bar_at(start_idx + local_idx)
                {
                    if tooltip_options.on_long_press {
                        let x = coords.idx_to_x(start_idx + local_idx);
                        rendering::draw_dashed_line(
                            &clipped_painter,
                            Pos2::new(x, price_rect.top()),
                            Pos2::new(x, price_rect.bottom()),
                            egui::Stroke::new(
                                1.0,
                                self.chart_options
                                    .crosshair
                                    .resolved(ui.ctx())
                                    .vert_line_color,
                            ),
                            5.0,
                            5.0,
                        );
                        for (index, bar) in visible_data
                            .iter()
                            .enumerate()
                            .step_by(25)
                            .filter(|(_, bar)| !bar.is_whitespace())
                        {
                            let pos = Pos2::new(
                                coords.idx_to_x(start_idx + index),
                                price_map.price_to_y(bar.close),
                            );
                            clipped_painter.circle(
                                pos,
                                3.5,
                                ui.active_theme().chart.bg,
                                egui::Stroke::new(1.5, ui.active_theme().ui.accent),
                            );
                        }
                    }
                    // A symbol without metadata still heads the readout.
                    let heading = (self.instrument().is_none() && !self.symbol.is_empty())
                        .then(|| crate::model::Instrument::new(self.symbol.as_str()));
                    rendering::render_tooltip_with_options(
                        &price_ctx,
                        hover_pos,
                        &candle,
                        previous_close,
                        &tooltip_options,
                        &colors,
                        &price_map,
                        &coords,
                        visible_data,
                        scale,
                        bar_seconds,
                        &self
                            .study_rows_at(start_idx + local_idx)
                            .into_iter()
                            .filter(|(id, _)| {
                                !tooltip_options.on_long_press
                                    || tooltip_options.show_volume_details
                                    || self
                                        .study_ids
                                        .iter()
                                        .zip(self.rendered_studies().indicators())
                                        .any(|(study_id, study)| {
                                            study_id == id && !study.is_volume()
                                        })
                            })
                            .map(|(_, row)| row)
                            .collect::<Vec<_>>(),
                        self.instrument().or(heading.as_ref()),
                        rendering::ValueFormatters {
                            price_decimals: self.readout_price_decimals(),
                            thousands_sep: price_map.thousands_sep(),
                            ..self.value_formatters(
                                self.series_price_formatter(super::SeriesId::MAIN)
                                    .as_deref(),
                            )
                        },
                    );
                }
            }
        } else {
            // Clear hover bar index when not hovering locally
            self.last_hover_bar_idx = None;
            self.last_hover_whitespace = None;
            if touch_readout.touch_input {
                self.last_crosshair = None;
            }

            // Render synced crosshair from other charts (if available)
            {
                if !menu_open
                    && let Some(bar_idx) = self.synced_crosshair_bar_idx.and_then(|index| {
                        self.crosshair_position(
                            Pos2::new(coords.index_to_x(index), price_rect.center().y),
                            &coords,
                        )
                        .map(|pos| coords.x_to_idx_f64(pos.x))
                    })
                {
                    // Convert bar index to screen x coordinate
                    let x = coords.index_to_x(bar_idx);
                    if coords.is_x_visible(x) {
                        // At the sent price; a time alone has no horizontal guide or price label
                        let target = self.synced_crosshair_series;
                        let main_target = target.is_none_or(|id| {
                            self.series_pane(id) == Some(main_pane) && self.is_series_visible(id)
                        });
                        let map = target
                            .filter(|_| main_target)
                            .and_then(|id| self.series_price_map(id))
                            .unwrap_or(price_map);
                        let mut options = self.chart_options.crosshair;
                        if !main_target || self.synced_crosshair_price.is_none() {
                            options.horz_line_visible = false;
                            options.horz_label_visible = false;
                            // No price for the dot: the time line alone, as Full draws it.
                            if options.style == crate::config::CrosshairStyle::Dot {
                                options.style = crate::config::CrosshairStyle::Full;
                            }
                        }
                        let y = match self.synced_crosshair_price {
                            Some(price) => {
                                options.mode = crate::config::CrosshairMode::Normal;
                                map.price_to_y(price)
                            }
                            None => price_rect.center().y,
                        };
                        // A whitespace slot by its whole index: `bar_idx` went through screen
                        // points and can fall short of the slot's start.
                        let time = self
                            .pointer_time(Pos2::new(x, y))
                            .and_then(|(time, index)| time.or_else(|| self.whitespace_time(index)));
                        self.last_crosshair = time.map(|time| (time, self.synced_crosshair_price));
                        self.last_crosshair_series = target;
                        let target_axis = target.and_then(|id| {
                            let key = self.series_scale(id)?;
                            if key == self.main_series_scale {
                                show_price_axis.then_some(price_axis_rect)
                            } else {
                                self.secondary_axes(rect, price_rect)
                                    .into_iter()
                                    .find(|(scale, _)| *scale == key)
                                    .map(|(_, axis)| axis)
                            }
                        });
                        let formatter = target
                            .and_then(|id| self.series_label_formatter(id, map.transform().mode));
                        let mut main_options = options;
                        // A targeted price label is painted in its own axis column below.
                        if target.is_some() {
                            main_options.horz_label_visible = false;
                        }
                        crosshair_tags = rendering::render_crosshair_at_time(
                            &price_ctx,
                            Pos2::new(x, y),
                            time,
                            &map,
                            &main_options,
                            time_axis_top,
                            target_axis.map_or(axis_edge, |axis| axis.right()),
                            last_price_tag,
                            scale,
                            bar_seconds,
                            if target.is_none() {
                                price_formatter.as_deref()
                            } else {
                                None
                            },
                        );
                        if let Some(axis) = target_axis {
                            crosshair_tags[0] = rendering::render_crosshair_price_tag(
                                &price_ctx,
                                Pos2::new(x, y),
                                &map,
                                &options.resolved(ui.ctx()),
                                axis.x_range(),
                                last_price_tag,
                                formatter.as_deref().map(|formatter| {
                                    map.transform().label(map.y_to_scale(y), 2, Some(formatter))
                                }),
                            );
                        }
                    }
                }
            }
        }

        self.axis_hover = hover_pos.zip(crosshair_tags[0]);
        #[cfg(feature = "icons")]
        if show_price_axis {
            if let Some((pos, tag)) = self.axis_hover.filter(|(pos, _)| {
                show_price_button && price_rect.contains(*pos) && !volume_rect.contains(*pos)
            }) {
                let price = if let Some(y) = self.anchor_crosshair_y(ui.ctx(), pos.y) {
                    price_map.y_to_price(y)
                } else if self.chart_options.crosshair.mode.snaps()
                    && let Some(index) = coords
                        .local_idx_at_x(pos.x, visible_data.len())
                        .filter(|index| Some(visible_data[*index].time) == crosshair_time)
                {
                    price_map.y_to_price(self.snap_crosshair(pos, &price_map, start_idx + index).y)
                } else {
                    price_map.y_to_price(pos.y)
                };
                let options = self.chart_options.crosshair.resolved(ui.ctx());
                if let Some(price) = rendering::axes::crosshair_price_action_with_colors(
                    ui,
                    tag,
                    price,
                    (
                        options.label_text_color,
                        options.horz_label_background_color,
                    ),
                ) {
                    self.right_click = Some(RightClickTarget::Background {
                        pos: Pos2::new(tag.left(), tag.bottom().min(price_rect.bottom())),
                        price,
                    });
                }
            }
            if show_axis_settings
                && rendering::axes::axis_settings_button(ui, axis_corner).clicked()
            {
                self.scale_settings_requested = true;
            }
        }

        let current_price = crate::model::last_with_value(&self.state.data().bars)
            .filter(|_| self.main_series_visible && self.config.show_symbol_last_val)
            .map(|bar| {
                price_map.label(
                    price_map.transform().to_scale(bar.close),
                    rendering::axes::tag_decimals(&price_map, price_map.price_to_y(bar.close)),
                    price_formatter.as_deref(),
                )
            });
        self.measured_axis_width = rendering::axes::price_axis_width_with_edges(
            &painter,
            &price_map,
            &current_price.as_deref().into_iter().collect::<Vec<_>>(),
            price_formatter.as_deref(),
            self.config
                .price_axis
                .edge_ticks_visible
                .then_some(price_rect),
        );
        if cfg!(feature = "icons")
            && show_left_axis
            && !show_right_axis
            && self.config.show_plus_button
        {
            // Reserve the button before hover so entering the plot does not resize its panes.
            self.measured_axis_width += 26.0;
        }
        self.measured_axis_width = self.measured_axis_width.max(independent_axis_width);
        self.measured_axis_width = self
            .measured_axis_width
            .max(rendering::axes::axis_tags_width(
                tags.iter().skip(usize::from(has_currency)),
            ));

        if show_price_axis && has_currency {
            let currency = self
                .instrument()
                .and_then(|instrument| instrument.currency.as_deref())
                .filter(|_| self.config.show_currency)
                .unwrap_or("");
            let unit = self
                .instrument()
                .and_then(|instrument| instrument.unit.as_deref())
                .filter(|_| self.config.show_unit);
            let unit_choices: &[String] = if self.config.show_unit {
                &self.unit_choices
            } else {
                &[]
            };

            let header = match (currency.is_empty(), unit.filter(|unit| !unit.is_empty())) {
                (false, Some(unit)) => format!("{currency} · {unit}"),
                (true, Some(unit)) => unit.to_owned(),
                _ => currency.to_owned(),
            };
            let header_width = painter
                .layout_no_wrap(header, rendering::axes::axis_font(ui.ctx()), colors.text)
                .size()
                .x
                + if rendering::axes::opens_menu(currency, unit_choices) {
                    26.0
                } else {
                    16.0
                };
            let axis = if show_left_axis
                && self.pane_scale_count(main_pane, crate::model::AxisSide::Left) == 1
            {
                Rect::from_min_max(
                    Pos2::new(rect.left(), price_rect.top()),
                    price_axis_rect.max,
                )
            } else {
                price_axis_rect
            };
            // A label shown on hover keeps the axis width and the value tags' places, so nothing
            // moves under the pointer; while hidden, the price ticks under it show.
            if !self.config.currency_unit_on_hover
                || ui.rect_contains_pointer(axis)
                || egui::Popup::is_id_open(ui.ctx(), rendering::axes::currency_menu_id(ui, axis))
            {
                let (button, choice, unit_choice) = rendering::render_axis_currency(
                    ui,
                    axis,
                    currency,
                    unit,
                    &self.currency_choices,
                    unit_choices,
                );
                if choice.is_some() {
                    self.currency_choice = choice;
                }
                if unit_choice.is_some() {
                    self.unit_choice = unit_choice;
                }
                tags.push(Some(button.rect));
            } else {
                tags[0] = None;
            }
            self.measured_axis_width = self.measured_axis_width.max(header_width);
        }

        // Draw the axis labels, leaving out those the tags overlap
        tags.extend(crosshair_tags);
        let time_tags = if time_tags.is_empty() {
            &tags
        } else {
            time_tags.extend_from_slice(&tags);
            &time_tags
        };
        if show_right_axis {
            rendering::render_price_labels(
                &price_ctx,
                &price_map,
                &colors,
                &self.config.price_axis,
                &tags,
                price_labels,
                price_formatter.as_deref(),
            );
        } else if show_left_axis {
            rendering::render_price_labels_at_pos(
                &price_ctx,
                &price_map,
                &colors,
                &self.config.price_axis,
                crate::scales::PriceScaleId::Left,
                &tags,
                price_labels,
                price_formatter.as_deref(),
            );
        }
        if self.config.show_time_labels {
            let axis_context_rect =
                Rect::from_min_max(chart_rect.min, Pos2::new(chart_rect.right(), time_axis_top));
            let chart_ctx = RenderContext::new(&painter, axis_context_rect);
            rendering::render_time_labels(
                &chart_ctx,
                time_marks,
                &time_points,
                &axis_coords,
                &colors,
                time_tags,
                &self.chart_options.time_scale,
                time_labels,
            );
        }

        // Over the other panes, which are painted after this frame, the panes draw it.
        if shared_time_axis.is_none() {
            crate::widget::pan_zoom::render_box_zoom(&painter, &self.box_zoom);
        }

        if let Some((nav, buttons)) = navigation {
            self.paint_navigation(ui, nav, buttons);
        }

        self.show_realtime_button(ui, realtime_rect, shown.id);

        // Focus ring for keyboard accessibility
        crate::styles::focus::draw_focus_ring(ui, &shown, 0.0);

        self.show_signal_menu(ui, price_rect);
        if let Some(action) = study_action {
            self.apply_study_action(action);
        }
        if let Some(action) = series_action {
            self.apply_main_series_action(action);
        }
        if let Some(id) = overlay_remove {
            self.user_action(|chart| chart.remove_series(id));
        }
        // The pane layout reads it to maximize or restore the price pane.
        self.price_plot_double_click = response.double_clicked()
            && !drawing_gesture
            && !marking
            && !eraser_mode
            && self.host_events.target.is_none()
            && response
                .interact_pointer_pos()
                .is_some_and(|pos| chart_rect.contains(pos) && pos.y > legend_bottom);
        self.main_pane_actions(ui, rect, chart_rect);
        self.record_host_click(ui, &response);
        shown
    }
}

/// `style` as a price line at `price`, in `fallback` while it sets no colour. The line shows
/// only while `shown`, at a positive and finite width; callers draw its tag.
fn chart_line(
    style: &crate::config::ChartLineStyle,
    price: f64,
    fallback: egui::Color32,
    shown: bool,
) -> PriceLine {
    let width = if shown && style.width.is_finite() && style.width > 0.0 {
        style.width
    } else {
        0.0
    };
    PriceLine::new(price, style.color.unwrap_or(fallback))
        .with_width(width)
        .with_style(style.style)
        .with_axis_label(false)
}

/// The mean close of the bars with a finite close, `None` without one. A running mean, so that
/// large closes do not overflow a sum.
fn average_close(bars: &[crate::model::Bar]) -> Option<f64> {
    let mut mean = None;
    let mut count = 0.0;
    for close in bars
        .iter()
        .map(|bar| bar.close)
        .filter(|close| close.is_finite())
    {
        count += 1.0;
        let previous: f64 = mean.unwrap_or(0.0);
        let delta = close - previous;
        mean = Some(if delta.is_finite() {
            previous + delta / count
        } else {
            previous * ((count - 1.0) / count) + close / count
        });
    }
    mean
}

#[cfg(test)]
mod tests;
