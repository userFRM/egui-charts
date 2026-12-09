//! Chart construction, configuration, and data management methods.
//!
//! This module contains [`ChartBuilder`], the builder-pattern constructors and
//! the mutable configuration API for [`Chart`]. Use these methods to create a
//! chart, set its initial state, and update it across frames.
//!
//! # Builder Pattern
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..100).map(|i| { let p = 100.0 + (i as f64 * 0.2).sin() * 5.0; egui_charts::model::Bar::new(chrono::DateTime::from_timestamp(1_700_000_000 + i * 60, 0).unwrap(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! # let bar_data = egui_charts::model::BarData::from_bars(bars.clone());
//! use egui_charts::config::ChartOptions;
//! use egui_charts::widget::Chart;
//!
//! # let options = ChartOptions::default();
//! let chart = Chart::new(bar_data)
//!     .visible_bars(120)
//!     .start_idx(0)
//!     .with_chart_options(options);
//! ```
//!
//! # Persistent Chart (Recommended for Real-Time)
//!
//! ```rust
//! # use egui_charts::{ChartType, model::Bar, widget::{Chart, SeriesId}};
//! # struct App { chart: Chart }
//! # impl App {
//! # fn on_frame(&mut self, bar: Bar) {
//! // Store in your app struct, update each frame:
//! self.chart.update(SeriesId::MAIN, bar);
//! self.chart.set_chart_type(ChartType::Candles);
//! self.chart.enable_tracking_mode();
//! # }
//! # }
//! ```

use crate::chart::selection::SelectionState;
use crate::config::{ChartConfig, ChartOptions, RealtimeButtonPos};
use crate::data::{Datafeed, FeedState};
#[cfg(feature = "drawings")]
use crate::drawings::DrawingManager;
use crate::model::{BarClock, BarData, Timeframe};
use crate::model::{ChartType, ChartTypeParams};
use crate::scales::{PriceMap, PriceRange, PriceTransform};
use crate::studies::ChartState;
use crate::studies::IndicatorRegistry;
use crate::theme::Theme;
#[cfg(feature = "drawings")]
use crate::widget::tool_interaction::cursor_modes::CursorModeState;

use super::Chart;
use super::state::{BoxZoomState, KineticScrollState};
use std::collections::BTreeMap;
use std::sync::Arc;

impl Chart {
    /// Creates a new chart with default configuration.
    ///
    /// Initializes the chart with the provided OHLCV data and sensible defaults:
    /// candlestick chart type, default bar spacing, tracking mode off, and 10% of the pane
    /// free above the prices and 8% below. The bars are cleaned as by [`Chart::set_data`].
    ///
    /// # Arguments
    ///
    /// * `data` -- The OHLCV bar data to display
    pub fn new(data: BarData) -> Self {
        let chart_options = ChartOptions::default();
        let (bars, rejected_bars) = super::series::clean(data.bars, &BarClock::exact());
        let mut state = ChartState::new(BarData::from_bars(bars));
        state.price_scale_mut().options_mut().scale_margins =
            crate::scales::PriceScaleMargins::CHART;

        // Initialize TimeScale with defaults (apply all constraints)
        {
            let ts_opt = &chart_options.time_scale;
            state.time_scale_mut().apply_options(
                ts_opt.bar_spacing,
                ts_opt.min_bar_spacing,
                ts_opt.max_bar_spacing,
                ts_opt.fix_left_edge,
                ts_opt.fix_right_edge,
                ts_opt.right_offset,
                ts_opt.right_offset_pixels,
            );
        }

        Self {
            state,
            replay: None,
            market_replay: None,
            config: ChartConfig::default(),
            applied_config_scale_mode: Default::default(),
            start_idx: 0,
            chart_options,
            keyboard: super::keyboard::KeyboardState::default(),
            kinetic_scroll: KineticScrollState::new(),
            scroll_start_pos: None,
            scroll_start_offset: None,
            prev_width: None,
            desired_visible_bars: None,
            last_visible_bars: 0,
            apply_visible_bars_once: false,
            scroll_start_spacing: None,
            pending_start_idx: None,
            pending_scroll_time: None,
            pending_scroll_next: false,
            pending_left_edge: None,
            pending_visible_range: None,
            scroll_animation: None,
            time_axis_rect: egui::Rect::NOTHING,
            price_plot_double_click: false,
            chart_type: ChartType::Candles,
            chart_type_params: ChartTypeParams::default(),
            #[cfg(feature = "studies")]
            trade_profiles: Default::default(),
            pending_box_sizes: [false; 4],
            box_sizes_read: None,
            older_bars_drawn: true,
            tracking_mode_active: false,
            mouse_in_chart: false,
            feed: FeedState {
                rejected_bars,
                ..FeedState::default()
            },
            from_ticks: BTreeMap::new(),
            bar_limits: Default::default(),
            studies: IndicatorRegistry::new(),
            readout_revision: crate::model::next_revision(),
            tpo_history_revision: crate::model::next_revision(),
            // Unique also among the charts of other runs, whose snapshots and drawings documents a
            // host may keep.
            #[cfg(feature = "drawings")]
            data_table_identity: std::hash::BuildHasher::hash_one(
                &std::hash::RandomState::new(),
                (chrono::Utc::now(), crate::model::next_revision()),
            ),
            study_data: Default::default(),
            footprint_open_interest: false,
            element_studies: Default::default(),
            execution_ranges: Default::default(),
            #[cfg(feature = "studies")]
            volume_setting: false,
            #[cfg(feature = "studies")]
            volume_study: None,
            #[cfg(feature = "studies")]
            price_target_colors: None,
            main_series_visible: true,
            indicators_hidden: false,
            editable_indicators_hidden: false,
            main_series_present: true,
            main_series_scale: Default::default(),
            price_series: Vec::new(),
            heikin_ashi: Default::default(),
            series_scales: Default::default(),
            study_ids: Vec::new(),
            study_limit: None,
            chained_study_limit: None,
            study_inputs: Vec::new(),
            study_captions: Vec::new(),
            study_autoscale: Vec::new(),
            pending_from: Vec::new(),
            stale: Vec::new(),
            next_refresh: Vec::new(),
            // 0 and 1 are the main and volume series.
            next_series: 2,
            primitives: Vec::new(),
            next_primitive: 0,
            hide_foreground: false,
            #[cfg(feature = "drawings")]
            drawings: DrawingManager::new(),
            #[cfg(feature = "drawings")]
            symbol_drawings: Default::default(),
            #[cfg(feature = "drawings")]
            drawing_resets: 0,
            #[cfg(not(feature = "drawings"))]
            symbol_markers: Default::default(),
            #[cfg(feature = "drawings")]
            drawing_store: None,
            #[cfg(feature = "drawings")]
            restored_studies: Default::default(),
            #[cfg(feature = "drawings")]
            restored_from: None,
            #[cfg(feature = "drawings")]
            study_column_ids: Default::default(),
            history: super::history::ChartHistory::default(),
            pane_layout: super::pane::PaneLayout::default(),
            pane_options: Default::default(),
            box_zoom: BoxZoomState::new(),
            zoom_mode_active: false,
            zoom_just_applied: false,
            zoom_scales: Vec::new(),
            symbol: String::new(),
            legend_instrument: None,
            currency_choices: Vec::new(),
            currency_choice: None,
            unit_choices: Vec::new(),
            unit_choice: None,
            legend_badge: None,
            legend_statuses: Vec::new(),
            quote: None,
            quote_action: None,
            quote_buttons: false,
            quote_panel_at: None,
            server_time_offset: None,
            bar_close_time: None,
            indicator_settings_request: None,
            session_quote: None,
            session_provider: None,
            horizontal_scale: None,
            locale: None,
            date_format: None,
            time_formatter: None,
            price_formatter: None,
            percentage_formatter: None,
            volume_formatter: None,
            series_formatters: Default::default(),
            study_formatters: Default::default(),
            extended_hours: false,
            overnight_hours: false,
            back_adjust_futures: false,
            settlement_as_close: true,
            conversion: None,
            measured_axis_width: 0.0,
            last_layout: None,
            last_ratio_lock: false,
            axis_hover: None,
            scale_settings_requested: false,
            theme_override: None,
            inherited_theme: None,
            restored_palettes: Vec::new(),
            host_events: Default::default(),
            indicator_source_request: None,
            events: Default::default(),
            time_scale_events: Default::default(),
            frozen_source_events: 0,
            event_visibility: Default::default(),
            mark_source: None,
            #[cfg(feature = "drawings")]
            post_source: None,
            signal_sources: Vec::new(),
            targets: Default::default(),
            show_price_targets: false,
            hidden_signal_categories: Default::default(),
            event_click: None,
            timeframe: None,
            feed_link: None,
            trade_history_on_demand: false,
            footprint_history_by_view: false,
            #[cfg(feature = "drawings")]
            cursor_modes: CursorModeState::new(),
            #[cfg(feature = "drawings")]
            layered_drawings: Vec::new(),
            main_series_style: crate::model::SeriesStyle::default(),
            last_price_pulse: std::cell::Cell::new(None),
            last_price_map: PriceMap::new(
                PriceTransform::default(),
                PriceRange::new(0.0, 100.0),
                0.0,
                0.0,
                false,
            ),
            last_rendered_price_rect: egui::Rect::NOTHING,
            last_rendered_volume_rect: egui::Rect::NOTHING,
            last_vertical_grid_x: Vec::new(),
            last_session_break_x: Vec::new(),
            last_rendered_indicator_panes: Vec::new(),
            // Multi-chart sync
            layout_inactive: false,
            layout_link_controls: false,
            layout_alt_click: None,
            settings_hidden: false,
            layout_identity: crate::model::next_revision(),
            host_crosshair: None,
            synced_crosshair_bar_idx: None,
            synced_crosshair_period: None,
            synced_crosshair_price: None,
            synced_crosshair_series: None,
            last_crosshair: None,
            last_crosshair_series: None,
            last_hover_bar_idx: None,
            last_hover_whitespace: None,
            readout_index: None,
            // Marks (Widget API)
            marks: Default::default(),
            marker_options: Default::default(),
            change_marks: None,
            frame_clock: None,
            price_lines: Vec::new(),
            next_price_line: 0,
            #[cfg(feature = "ui")]
            trading_tags: Vec::new(),
            #[cfg(feature = "ui")]
            trading_outlined: Vec::new(),
            #[cfg(feature = "ui")]
            trading_bid_ask: false,
            #[cfg(feature = "ui")]
            trading_read_only: false,
            #[cfg(feature = "ui")]
            order_quantity: None,
            #[cfg(feature = "ui")]
            order_quantity_text: None,
            #[cfg(feature = "ui")]
            quantity_clicked: None,
            #[cfg(feature = "ui")]
            order_presets: None,
            #[cfg(feature = "ui")]
            preset_chosen: None,
            // Selection (Widget API)
            selection: SelectionState::new(),
            right_click: None,
            menu_open: false,
            pointer_dot: false,
            #[cfg(feature = "ui")]
            touch_order_armed: false,
            #[cfg(feature = "ui")]
            touch_order: None,
            size: None,
            merge_groups: Default::default(),
        }
    }

    /// Creates a new chart with a custom visual configuration.
    ///
    /// Use this when you need to control colors, padding, grid visibility,
    /// volume display, and other visual aspects from the start.
    ///
    /// # Arguments
    ///
    /// * `data` -- The OHLCV bar data to display
    /// * `config` -- Custom visual configuration (colors, padding, feature flags)
    pub fn with_config(data: BarData, config: ChartConfig) -> Self {
        let mut chart = Self::new(data);
        chart.update_config(config);
        chart
    }

    /// Sets chart behavior options (builder pattern).
    ///
    /// Controls bar spacing, scroll/zoom constraints, right offset, and
    /// time scale behavior. Applies the time scale options immediately. A non-finite
    /// `bar_spacing`, `right_offset` or `right_offset_pixels` keeps its previous value, and a
    /// `kinetic_scroll.damping_coeff` outside `0.0..1.0`, a `min_scroll_speed` that is not a
    /// finite number above zero and a `max_scroll_speed` that is NaN or negative are replaced
    /// by their defaults.
    pub fn with_chart_options(mut self, options: ChartOptions) -> Self {
        let options = self.normalize_chart_options(options);
        {
            let ts_opt = &options.time_scale;
            self.state.time_scale_mut().apply_options(
                ts_opt.bar_spacing,
                ts_opt.min_bar_spacing,
                ts_opt.max_bar_spacing,
                ts_opt.fix_left_edge,
                ts_opt.fix_right_edge,
                ts_opt.right_offset,
                ts_opt.right_offset_pixels,
            );
        }
        self.chart_options = options;
        self
    }

    /// Sets the desired number of visible bars (builder pattern).
    ///
    /// The actual bar spacing is computed during rendering to fit `count` bars
    /// in the available width. Also sets the start index to show the latest
    /// `count` bars by default.
    pub fn visible_bars(mut self, count: usize) -> Self {
        // Store the desired number so that we can compute the proper
        // bar spacing during `show_internal` when we know the widget width.
        self.desired_visible_bars = Some(count);
        self.apply_visible_bars_once = true;
        // Default to showing the latest `count` bars unless caller overrides later
        self.start_idx = self.state.data().len().saturating_sub(count);
        self
    }

    /// Sets the starting bar index for the visible range (builder pattern).
    ///
    /// On price-based types indices count elements; index `0` is the oldest kept element.
    /// Otherwise index `0` is the oldest bar in the data. Use this to start the chart
    /// at a specific point in history rather than at the latest data.
    pub fn start_idx(mut self, index: usize) -> Self {
        self.start_idx = index;
        self
    }

    /// Returns the number of visible slots, counting elements on price-based types.
    ///
    /// This value is computed from the bar spacing and widget width during
    /// rendering. Returns 100 as a fallback if the chart has not been rendered yet.
    pub fn get_visible_bars(&self) -> usize {
        // Return the last computed value (updated during `show_internal`).
        // Falls back to width/bar_spacing semantics if `show_internal` has
        // not been called yet.
        if self.last_visible_bars == 0 {
            100
        } else {
            self.last_visible_bars
        }
    }

    /// Returns the current starting index of the visible range, counting elements on price-based types.
    ///
    /// Useful for syncing chart position with external app state or persisting
    /// the user's scroll position across sessions.
    pub fn get_start_idx(&self) -> usize {
        self.start_idx
    }

    /// The configured mode of the axis the main price scale is drawn on.
    pub(super) fn config_scale_mode(&self) -> crate::scales::PriceScaleMode {
        if self.config.show_left_axis && !self.config.show_right_axis {
            self.config.left_axis_scale_mode
        } else {
            self.config.right_axis_scale_mode
        }
    }

    /// Applies a changed configuration mode without overriding direct scale controls.
    pub(super) fn apply_config_scale_mode(&mut self) {
        let mode = self.config_scale_mode();
        if self.applied_config_scale_mode != mode {
            if self.state.price_scale().options().mode != mode {
                self.state.price_scale_mut().reset();
                self.state.clear_zoom_history();
                self.state.price_scale_mut().options_mut().mode = mode;
            }
            self.applied_config_scale_mode = mode;
        }
    }

    /// Replaces the visual configuration on a persistent chart instance.
    ///
    /// Use this when reconfiguring a long-lived chart (e.g., after the user
    /// changes settings). For initial construction prefer [`Chart::with_config`].
    /// The configured mode of the main scale's axis replaces the scale's mode only when it
    /// changes, so a mode chosen on the chart survives an update that keeps it.
    pub fn update_config(&mut self, config: ChartConfig) {
        self.config = config;
        self.apply_config_scale_mode();
    }

    /// Updates the desired number of visible bars on a persistent chart instance.
    ///
    /// Only triggers a recalculation if `count` differs from the current value.
    /// The new bar spacing is applied on the next frame.
    pub fn set_visible_bars(&mut self, count: usize) {
        // Only reapply if requested value differs from last computed
        if self.last_visible_bars == 0 || count != self.last_visible_bars {
            self.history.clear_view_restore();
            self.desired_visible_bars = Some(count);
            self.apply_visible_bars_once = true;
        }
    }

    /// Updates the starting bar index on a persistent chart instance.
    ///
    /// Only triggers an update if `index` differs from the current value.
    /// The viewport shift is applied on the next frame. On price-based types `index` counts
    /// elements, with zero the oldest kept element.
    pub fn set_start_idx(&mut self, index: usize) {
        if index != self.start_idx {
            self.history.clear_view_restore();
            self.start_idx = index;
            self.pending_start_idx = Some(index);
            self.pending_scroll_time = None;
        }
    }

    /// Scrolls the bar nearest `time` to the centre of the chart, keeping the zoom.
    ///
    /// Applied on the next frame. A time outside the data shows the nearest end; with a feed,
    /// older history is requested until the time is reached or history ends. Panning, zooming,
    /// [`Chart::set_start_idx`] or tracking cancel it.
    pub fn scroll_to_time(&mut self, time: chrono::DateTime<chrono::Utc>) {
        self.history.clear_view_restore();
        self.pending_scroll_time = Some(time);
        self.pending_scroll_next = false;
        self.pending_left_edge = None;
        self.pending_start_idx = None;
        self.disable_tracking_mode();
        self.kinetic_scroll = KineticScrollState::new();
    }

    /// Centres the first bar at or after `time` on `date`, or after the start of `date` without
    /// a time, keeping the zoom. Dates read on the chart's calendar: the
    /// [zone it shows](Self::display_timezone), or UTC where supplied bars of a day or longer
    /// carry their trading date at 00:00 UTC. A wall time the clocks skip goes to the jump and a
    /// repeated one to its first occurrence. A time after the last bar shows the last bar, and
    /// with a feed a time before the loaded bars requests older history until it is reached, as
    /// [`Chart::scroll_to_time`] does; panning, zooming or tracking cancel it. Applied on the
    /// next frame. A date beyond the range chrono represents is ignored.
    pub fn go_to_local_time(&mut self, date: chrono::NaiveDate, time: Option<chrono::NaiveTime>) {
        if let Some(instant) = self.local_date_instant(date, time) {
            self.scroll_to_time(instant);
            self.pending_scroll_next = true;
        }
    }

    /// Sets the chart type (Candles, Bars, Line, Area, Renko, Kagi).
    ///
    /// Takes effect on the next rendered frame. Price-based chart types take their
    /// sizes from [`Chart::set_chart_type_params`]. A change clears the zoom history and the
    /// series and drawing selection, keeping bar spacing and the time at the right edge.
    /// A view near the live edge stays there. On Renko, Kagi, Line Break, Point and Figure and
    /// range bar charts, indices count elements instead of bars.
    pub fn set_chart_type(&mut self, chart_type: ChartType) {
        if self.chart_type != chart_type {
            self.state.clear_zoom_history();
            self.selection.deselect();
            #[cfg(feature = "drawings")]
            self.drawings.deselect();
            self.chart_type = chart_type;
        }
    }

    /// Enables tracking mode, which automatically scrolls to keep the latest bar visible.
    ///
    /// When enabled, the chart immediately scrolls to the live edge and stays
    /// there as new data arrives. Disable with [`Chart::disable_tracking_mode`].
    pub fn enable_tracking_mode(&mut self) {
        self.history.clear_view_restore();
        self.tracking_mode_active = true;
        self.pending_scroll_time = None;
        // Immediately scroll to latest when enabling
        self.state.time_scale_mut().scroll_to_realtime();
    }

    /// Disables tracking mode, allowing the user to scroll freely through history.
    pub fn disable_tracking_mode(&mut self) {
        self.tracking_mode_active = false;
    }

    /// Toggles tracking mode on or off.
    pub fn toggle_tracking_mode(&mut self) {
        if self.tracking_mode_active {
            self.disable_tracking_mode();
        } else {
            self.enable_tracking_mode();
        }
    }

    /// Returns whether tracking mode is currently active
    pub fn is_tracking_mode_active(&self) -> bool {
        self.tracking_mode_active
    }

    /// Returns the current chart type (Candles, Bars, Line, Area, Renko, or Kagi).
    pub fn chart_type(&self) -> ChartType {
        self.chart_type
    }

    /// What a Range chart's bars are built from, or `None` for another chart type. The chart
    /// builds them from the trades the feed supplied, including during replay up to its cutoff,
    /// after the OHLC approximation of the bars before the one holding the first trade, and
    /// falls back to the approximation alone while it holds none.
    pub fn range_bar_source(&self) -> Option<crate::model::RangeBarSource> {
        (self.chart_type == ChartType::Range).then(|| self.execution_ranges.source())
    }

    /// Sets the parameters of the price-based chart types (Renko, Kagi, Range, Point and Figure,
    /// Line Break) and of the baseline.
    ///
    /// Fixed sizes are in price units. ATR and percentage methods resolve from the loaded history
    /// when this is called, or once the loaded bars give a positive size. They then stay
    /// fixed through ticks, appends, corrections and prepends. A percentage size rounds to the
    /// nearest multiple of the instrument's tick size, at least one tick, when the chart has the
    /// instrument as the size resolves; supply the instrument before the bars. Calling this again
    /// or replacing the dataset with [`Chart::set_data`] recalculates them. A size the chart
    /// cannot use is reported on the chart. On price-based types a change clears the zoom
    /// history and selection and keeps the right-edge item by time and rank.
    /// A volume candles style read from a document saved before that style existed takes the
    /// defaults; applying the document's chart settings builds it from their body colours.
    pub fn set_chart_type_params(&mut self, params: ChartTypeParams) {
        self.replace_chart_type_params(params, [true; 4]);
    }

    /// Sets `params` as settings, undo and redo apply them: a size whose method is unchanged keeps
    /// its resolved value, or keeps waiting for history, and only a changed method resolves again.
    pub(crate) fn apply_chart_type_params(&mut self, mut params: ChartTypeParams) {
        let (methods, current) = (params.size_methods(), self.chart_type_params.size_methods());
        let changed: [bool; 4] = std::array::from_fn(|i| methods[i] != current[i]);
        let sizes = params
            .sizes_mut()
            .into_iter()
            .zip(self.chart_type_params.sizes_mut());
        for (((size, kept), method), changed) in sizes.zip(methods).zip(changed) {
            if !changed && method != crate::model::BoxSizeMethod::Fixed {
                *size = *kept;
            }
        }
        self.replace_chart_type_params(params, changed);
    }

    /// Sets `params`; the sizes in `armed` resolve again from the loaded bars, the others keep
    /// their value or keep waiting for history. When a replay session ends, an armed size
    /// resolves from the restored history instead of taking back its value from before it.
    fn replace_chart_type_params(&mut self, mut params: ChartTypeParams, armed: [bool; 4]) {
        if params.styles.volume_candles.is_saved_without_style() {
            params.styles.volume_candles = Default::default();
        }
        if self.chart_type.is_time_independent() && self.chart_type_params != params {
            self.state.clear_zoom_history();
            self.selection.deselect();
            #[cfg(feature = "drawings")]
            self.drawings.deselect();
        }
        let methods = params.size_methods();
        self.chart_type_params = params;
        let pending = self.pending_box_sizes.iter_mut().zip(methods);
        for ((pending, method), armed) in pending.zip(armed) {
            if armed {
                *pending = method != crate::model::BoxSizeMethod::Fixed;
            }
        }
        if let Some(replay) = self.replay_window_mut() {
            for (live, armed) in replay.live_sizes.iter_mut().zip(armed) {
                if armed {
                    *live = None;
                }
            }
        }
        // A changed method reads the bars again, also those it was last resolved from.
        self.box_sizes_read = None;
        self.resolve_box_sizes();
    }

    /// Resolves the pending sizes from the main bars. A size they give no positive value stays
    /// pending, and since an ATR reads the whole history, it is read again only once the bars
    /// or the pending sizes change.
    pub(super) fn resolve_box_sizes(&mut self) {
        let tick = self
            .instrument()
            .and_then(|instrument| instrument.tick_size);
        let bars = &self.state.data().bars;
        let last = bars
            .last()
            .map(|bar| [bar.high, bar.low, bar.close].map(f64::to_bits));
        let (revision, len) = (self.state.revision(), bars.len());
        if self.box_sizes_read != Some((revision, len, last, self.pending_box_sizes)) {
            self.chart_type_params
                .resolve_sizes(bars, &mut self.pending_box_sizes, tick);
            self.box_sizes_read = Some((revision, len, last, self.pending_box_sizes));
        }
    }

    /// Returns the parameters of the price-based chart types and of the baseline.
    pub fn chart_type_params(&self) -> &ChartTypeParams {
        &self.chart_type_params
    }

    /// Instrument ticks per row of the footprint this chart draws from its feed's executions on
    /// the Volume Footprint chart type, for its newest bar at the last frame's zoom: the fixed or
    /// average true range row size, raised to cover the instrument's coarser ticks across that
    /// bar and, while rows group by zoom, until a row is as tall as the automatic row height.
    /// Before the first frame, zoom raises nothing. 1 on other chart types, without bars and
    /// while the feed has supplied no executions. Pass it to `FootprintRule::follow_chart` so
    /// that footprint alerts read the rows the chart shows.
    pub fn footprint_row_ticks(&self) -> u32 {
        let bars = &self.state.data().bars;
        let flow = (self.feed_link.as_ref())
            .and_then(|link| link.footprint.as_ref())
            .map(|flow| flow.view())
            .filter(|_| self.chart_type == ChartType::VolumeFootprint);
        let (Some(flow), Some(bar)) = (flow, bars.iter().rev().find(|bar| !bar.is_whitespace()))
        else {
            return 1;
        };
        let mut config = crate::chart::overlays::FootprintConfig::from_chart_params(
            &self.chart_type_params,
            [egui::Color32::TRANSPARENT; 4],
            self.chart_type_params
                .footprint_row_size(bars, flow.tick_size()),
        );
        config.tick_tiers = self
            .instrument()
            .map_or_else(Vec::new, |instrument| instrument.tick_tiers.clone());
        let mapping = self.get_chart_mapping();
        let group = if mapping.rect.height() > 0.0 {
            crate::chart::overlays::row_group(&mapping, bar, flow, &config)
        } else {
            crate::chart::overlays::min_row_group(bar, flow, &config)
        };
        let input_ticks = (flow.price_step() / flow.tick_size()).round().max(1.0);
        (group as f64 * input_ticks).clamp(1.0, 1_000_000.0) as u32
    }

    /// Calculates the bar spacing (pixels per bar) needed to fit the desired
    /// number of bars in the given pixel width.
    pub(crate) fn calculate_bar_spacing(&self, width: f32, visible_bars: usize) -> f32 {
        if visible_bars == 0 {
            self.chart_options.time_scale.bar_spacing
        } else {
            (width - 1.0) / visible_bars as f32
        }
    }

    /// Get the price rect used for actual rendering
    ///
    /// This is the actual screen rect where candles are drawn, useful for
    /// external code that needs to draw overlays (e.g., selection dots).
    pub fn get_rendered_price_rect(&self) -> egui::Rect {
        self.last_rendered_price_rect
    }

    /// Width in points of the main price axis on `side` at the last frame, 0 when that axis is
    /// hidden: the configured minimum width, or wider when the labels need more room.
    pub fn price_axis_width(&self, side: crate::scales::PriceScaleId) -> f32 {
        let (axis_side, minimum) = match side {
            crate::scales::PriceScaleId::Right => {
                (crate::model::AxisSide::Right, self.config.right_axis_width)
            }
            crate::scales::PriceScaleId::Left => {
                (crate::model::AxisSide::Left, self.config.left_axis_width)
            }
        };
        if self.primary_axis_side() == Some(axis_side) {
            minimum.max(self.measured_axis_width)
        } else {
            0.0
        }
    }

    /// Get the volume rect used for actual rendering
    ///
    /// This is the actual screen rect where volume bars are drawn, useful for
    /// external code that needs to draw overlays (e.g., selection dots).
    pub fn get_rendered_volume_rect(&self) -> egui::Rect {
        self.last_rendered_volume_rect
    }

    /// Get the rendered indicator pane info for hit testing
    ///
    /// This returns information about each rendered indicator pane, useful for
    /// external code that needs to do hit testing on indicator lines.
    pub fn get_rendered_indicator_panes(&self) -> &[super::RenderedIndicatorPane] {
        &self.last_rendered_indicator_panes
    }
}

/// Fluent builder for a [`Chart`].
///
/// Use one of the constructor methods ([`new`](Self::new),
/// [`price_chart`](Self::price_chart), [`options_chart`](Self::options_chart)) and chain
/// configuration calls before calling [`build`](Self::build) to produce the chart.
///
/// All setter methods return `Self` and are marked `#[must_use]` to prevent accidental
/// drops of the builder mid-chain.
///
/// # Examples
///
/// ```rust
/// use egui_charts::{ChartBuilder, ChartType};
/// use egui_charts::model::Timeframe;
/// use egui_charts::theme::Theme;
///
/// let chart = ChartBuilder::new()
///     .with_symbol("ETHUSDT")
///     .with_timeframe(Timeframe::Hour1)
///     .with_theme(Theme::dark())
///     .with_chart_type(ChartType::Candles)
///     .with_visible_candles(120)
///     .build();
/// ```
pub struct ChartBuilder {
    feed: Option<Arc<dyn Datafeed>>,
    symbol: Option<String>,
    timeframe: Timeframe,
    theme: Option<Theme>,
    chart_type: ChartType,
    config: ChartConfig,
    chart_options: ChartOptions,
    indicators: Option<IndicatorRegistry>,
    #[cfg(feature = "drawings")]
    drawing_registry: crate::drawings::DrawingToolRegistry,
    visible_candles: usize,
    /// Bars asked for in the first page of history.
    initial_bars: usize,
    locale: Option<String>,
    time_formatter: Option<Arc<dyn crate::scales::TimeFormatter>>,
    price_formatter: Option<Arc<dyn crate::scales::PriceFormatter>>,
    percentage_formatter: Option<Arc<dyn crate::scales::PriceFormatter>>,
    volume_formatter: Option<Arc<dyn crate::scales::PriceFormatter>>,
    #[cfg(feature = "drawings")]
    storage: Option<Arc<dyn crate::services::Storage>>,
    #[cfg(feature = "ui")]
    study_factory: Option<crate::studies::IndicatorFactory>,
}

impl std::fmt::Debug for ChartBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChartBuilder")
            .field("symbol", &self.symbol)
            .field("timeframe", &self.timeframe)
            .field("chart_type", &self.chart_type)
            .finish_non_exhaustive()
    }
}

impl ChartBuilder {
    /// Create a new chart builder with sensible defaults
    ///
    /// With a feed and a symbol, the chart asks for the latest 1000 bars at its
    /// first `show`, and again when the symbol or timeframe changes.
    pub fn new() -> Self {
        Self {
            feed: None,
            symbol: None,
            timeframe: Timeframe::Min1,
            theme: None,
            chart_type: ChartType::Candles,
            config: ChartConfig::default(),
            chart_options: ChartOptions::default(),
            indicators: None,
            #[cfg(feature = "drawings")]
            drawing_registry: Default::default(),
            visible_candles: 100,
            initial_bars: 1000,
            locale: None,
            time_formatter: None,
            price_formatter: None,
            percentage_formatter: None,
            volume_formatter: None,
            #[cfg(feature = "drawings")]
            storage: None,
            #[cfg(feature = "ui")]
            study_factory: None,
        }
    }

    /// Creates a line chart with the time axis labels and ticks hidden.
    ///
    /// The data is still a time series of bars, and pan and zoom work as on any
    /// chart.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use egui_charts::ChartBuilder;
    ///
    /// // Line chart without time axis labels
    /// let chart = ChartBuilder::options_chart()
    ///     .with_symbol("SPY")
    ///     .build();
    /// ```
    ///
    /// # Note
    ///
    /// For traditional OHLC price charts, use [`ChartBuilder::new()`] instead.
    pub fn options_chart() -> Self {
        let mut chart_options = ChartOptions::default();
        // Disable time-based features
        chart_options.time_scale.time_visible = false;
        chart_options.time_scale.seconds_visible = false;
        chart_options.time_scale.ticks_visible = false;

        Self::new()
            .with_config(ChartConfig {
                show_time_labels: false,
                ..Default::default()
            })
            .with_chart_options(chart_options)
            .with_chart_type(ChartType::Line)
    }

    /// Creates a line chart without grid or crosshair, showing 50 bars.
    ///
    /// Drawing tools and studies are not added.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use egui_charts::ChartBuilder;
    ///
    /// // Create minimal price ticker
    /// let chart = ChartBuilder::price_chart()
    ///     .with_symbol("BTCUSDT")
    ///     .with_visible_candles(30)  // Even narrower view
    ///     .build();
    ///
    /// // Clean chart with no grid, crosshair, or tools
    /// ```
    ///
    /// ## Dashboard Example
    ///
    /// ```rust
    /// use egui_charts::ChartBuilder;
    ///
    /// // Multiple mini-charts for dashboard
    /// let btc_chart = ChartBuilder::price_chart()
    ///     .with_symbol("BTCUSDT")
    ///     .build();
    ///
    /// let eth_chart = ChartBuilder::price_chart()
    ///     .with_symbol("ETHUSDT")
    ///     .build();
    /// ```
    ///
    /// # Note
    ///
    /// For drawing tools and studies, use [`ChartBuilder::new()`] instead.
    pub fn price_chart() -> Self {
        use crate::config::CrosshairOptions;

        let config = ChartConfig {
            show_horizontal_grid: false,
            show_vertical_grid: false,
            ..ChartConfig::default()
        };

        let chart_options = ChartOptions {
            crosshair: CrosshairOptions {
                vert_line_visible: false,
                horz_line_visible: false,
                label_visible: false,
                ..CrosshairOptions::default()
            },
            ..ChartOptions::default()
        };

        Self::new()
            .with_config(config)
            .with_chart_options(chart_options)
            .with_chart_type(ChartType::Line)
            .with_visible_candles(50)
    }

    /// Source of instrument, history and live updates. Without one, feed the chart with
    /// [`Chart::set_data`] and [`Chart::update`].
    ///
    /// [`build`](Self::build) calls no feed method: with a symbol, the chart's first
    /// [`show`](Chart::show) asks the feed for the instrument and the latest page of history,
    /// and subscribes once the instrument resolves.
    #[must_use]
    pub fn with_feed(mut self, feed: Arc<dyn Datafeed>) -> Self {
        self.feed = Some(feed);
        self
    }

    /// Set the trading symbol (e.g., `"BTCUSDT"`, `"AAPL"`).
    ///
    /// Without a symbol the chart shows none and requests nothing from the
    /// feed.
    #[must_use]
    pub fn with_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.symbol = Some(symbol.into());
        self
    }

    /// Set the bar aggregation timeframe (default: `Timeframe::Min1`).
    #[must_use]
    pub fn with_timeframe(mut self, timeframe: Timeframe) -> Self {
        self.timeframe = timeframe;
        self
    }

    /// Set a per-chart theme. Without one the chart follows the active egui theme.
    ///
    /// Applies colours to the [`ChartConfig`] and retains a per-chart override for text sizes,
    /// axes, legends and overlays. It leaves egui and sibling charts unchanged.
    /// Use [`Chart::set_theme_override`] to replace or clear it on a persistent chart.
    #[must_use]
    pub fn with_theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Set the chart visualization type (default: `ChartType::Candles`).
    ///
    /// Common types: `Candles`, `Line`, `Area`, `Bar`, `Baseline`, `Histogram`.
    #[must_use]
    pub fn with_chart_type(mut self, chart_type: ChartType) -> Self {
        self.chart_type = chart_type;
        self
    }

    /// Override the entire [`ChartConfig`] (axis visibility, grid, realtime button, etc.).
    #[must_use]
    pub fn with_config(mut self, config: ChartConfig) -> Self {
        self.config = config;
        self
    }

    /// Override the [`ChartOptions`] (crosshair, time scale, scroll/zoom behavior, etc.).
    #[must_use]
    pub fn with_chart_options(mut self, options: ChartOptions) -> Self {
        self.chart_options = options;
        self
    }

    /// Toggle session-break dividers, drawn at each new session on intraday intervals.
    #[must_use]
    pub fn with_session_breaks(mut self, show: bool) -> Self {
        self.config.show_session_breaks = show;
        self
    }

    /// Add the studies of `registry` (SMA, RSI, MACD, etc.) to the chart, which computes,
    /// updates and draws them.
    #[must_use]
    pub fn with_indicators(mut self, registry: IndicatorRegistry) -> Self {
        self.indicators = Some(registry);
        self
    }

    /// Set host drawing tools and built-in availability before the chart is built.
    #[cfg(feature = "drawings")]
    #[cfg_attr(docsrs, doc(cfg(feature = "drawings")))]
    #[must_use]
    pub fn with_drawing_registry(mut self, registry: crate::drawings::DrawingToolRegistry) -> Self {
        self.drawing_registry = registry;
        self
    }

    /// Name months and weekdays in `locale`'s language, as [`Chart::set_locale`] does.
    #[must_use]
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Format time labels, as [`Chart::set_time_formatter`] does.
    ///
    /// ```
    /// use egui_charts::scales::{DefaultTimeFormatter, LocaleTimeFormatter};
    /// use egui_charts::widget::ChartBuilder;
    /// use std::sync::Arc;
    ///
    /// let mut clock = DefaultTimeFormatter::default();
    /// clock.use_24_hour = false;
    /// let english = ChartBuilder::new().with_time_formatter(Arc::new(clock));
    /// let german = LocaleTimeFormatter::new("de-DE");
    /// let german = ChartBuilder::new().with_time_formatter(Arc::new(german));
    /// ```
    #[must_use]
    pub fn with_time_formatter(mut self, formatter: Arc<dyn crate::scales::TimeFormatter>) -> Self {
        self.time_formatter = Some(formatter);
        self
    }

    /// Format price labels, as [`Chart::set_price_formatter`] does.
    #[must_use]
    pub fn with_price_formatter(
        mut self,
        formatter: Arc<dyn crate::scales::PriceFormatter>,
    ) -> Self {
        self.price_formatter = Some(formatter);
        self
    }

    /// Format percentage and indexed price labels, as [`Chart::set_percentage_formatter`] does.
    #[must_use]
    pub fn with_percentage_formatter(
        mut self,
        formatter: Arc<dyn crate::scales::PriceFormatter>,
    ) -> Self {
        self.percentage_formatter = Some(formatter);
        self
    }

    /// Format volumes, as [`Chart::set_volume_formatter`] does.
    #[must_use]
    pub fn with_volume_formatter(
        mut self,
        formatter: Arc<dyn crate::scales::PriceFormatter>,
    ) -> Self {
        self.volume_formatter = Some(formatter);
        self
    }

    /// Keep the drawings of each symbol in `storage`, as [`Chart::set_storage`] does.
    #[cfg(feature = "drawings")]
    #[cfg_attr(docsrs, doc(cfg(feature = "drawings")))]
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn crate::services::Storage>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Build the studies of a saved chart passed to [`build_restored`](Self::build_restored)
    /// through `factory`, so that studies it registers are restored. Without one only the
    /// built-in studies are.
    #[cfg(feature = "ui")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ui")))]
    #[must_use]
    pub fn with_study_factory(mut self, factory: crate::studies::IndicatorFactory) -> Self {
        self.study_factory = Some(factory);
        self
    }

    /// Set the number of bars visible in the initial viewport (default: 100).
    ///
    /// This controls the initial bar spacing so that approximately `count` bars
    /// fit within the chart width. Use zero to keep the configured bar spacing.
    #[must_use]
    pub fn with_visible_candles(mut self, count: usize) -> Self {
        self.visible_candles = count;
        self
    }

    /// Bars asked for in the first page of history (default 1,000); scroll-back pages ask for
    /// at least 600.
    ///
    /// # Examples
    /// ```
    /// use egui_charts::ChartBuilder;
    ///
    /// let chart = ChartBuilder::new().with_initial_bars(500).build();
    /// ```
    #[must_use]
    pub fn with_initial_bars(mut self, bars: usize) -> Self {
        self.initial_bars = bars;
        self
    }

    /// Configure the right price scale
    ///
    /// The right price scale is the primary scale, shown by default. The chart
    /// starts with this visibility and scale mode.
    ///
    /// # Examples
    /// ```
    /// use egui_charts::ChartBuilder;
    /// use egui_charts::scales::PriceScaleMode;
    ///
    /// let chart = ChartBuilder::new()
    ///     .with_right_price_scale(true, PriceScaleMode::Logarithmic)
    ///     .build();
    /// ```
    #[must_use]
    pub fn with_right_price_scale(
        mut self,
        visible: bool,
        mode: crate::scales::PriceScaleMode,
    ) -> Self {
        self.config.show_right_axis = visible;
        self.config.right_axis_scale_mode = mode;
        self
    }

    /// Enable or disable the scroll-to-latest button.
    ///
    /// Default: true (visible)
    #[must_use]
    pub fn with_realtime_btn(mut self, visible: bool) -> Self {
        self.config.show_realtime_btn = visible;
        self
    }

    /// Set the position of the scroll-to-latest button.
    ///
    /// Default: BottomRight
    #[must_use]
    pub fn with_realtime_button_pos(mut self, position: RealtimeButtonPos) -> Self {
        self.config.realtime_button_pos = position;
        self
    }

    /// Set custom text for the scroll-to-latest button. Set its size to fit the text.
    ///
    /// Default: a double right chevron
    #[must_use]
    pub fn with_realtime_button_text(mut self, text: impl Into<String>) -> Self {
        self.config.realtime_button_text = Some(text.into());
        self
    }

    /// Set the size of the scroll-to-latest button (width, height) in points.
    ///
    /// Default: (28.0, 28.0)
    #[must_use]
    pub fn with_realtime_button_size(mut self, width: f32, height: f32) -> Self {
        self.config.realtime_button_size = (width, height);
        self
    }

    /// Consume the builder and produce the chart.
    ///
    /// This applies the theme to the config and sets up the chart. It never
    /// blocks and calls no feed method: with a feed and a symbol, the chart's
    /// first [`show`](Chart::show) asks the feed for the instrument and history.
    pub fn build(mut self) -> Chart {
        if let Some(theme) = &self.theme {
            self.config = self.config.with_theme(theme);
        }

        // Configure in place to avoid stacking full chart values in nested constructors.
        let mut chart = Chart::new(BarData::new());
        chart.update_config(self.config);
        chart.set_chart_options(self.chart_options);

        chart.theme_override = self.theme;
        chart.set_locale(self.locale);
        chart.set_time_formatter(self.time_formatter);
        chart.set_price_formatter(self.price_formatter);
        chart.set_percentage_formatter(self.percentage_formatter);
        chart.set_volume_formatter(self.volume_formatter);
        chart.set_chart_type(self.chart_type);
        chart.set_visible_bars(self.visible_candles);
        chart.set_symbol(self.symbol.unwrap_or_default());
        chart.set_timeframe(self.timeframe);
        #[cfg(feature = "drawings")]
        {
            chart.drawings.registry = self.drawing_registry;
            if let Some(storage) = self.storage {
                chart.set_storage(storage);
            }
        }
        if let Some(feed) = self.feed {
            chart.attach_feed(feed, self.initial_bars);
        }

        let mut studies = self.indicators.unwrap_or_default();
        while let Some(study) = studies.remove_indicator(0) {
            chart.add_indicator(study);
        }
        chart
    }

    /// Consume the builder and show the saved chart `snapshot` on the new chart.
    ///
    /// The chart is built as by [`build`](Self::build) with the locale, formatters, storage,
    /// feed and studies of the builder, and `snapshot` is then restored with
    /// [`with_study_factory`](Self::with_study_factory)'s factory, as
    /// [`Chart::restore_with`] does, before the chart is returned. The host then binds data to
    /// the restored series with [`Chart::restored_series_id`]. Returns the drawings that could
    /// not be read with the chart. A snapshot that cannot be restored is an error and no chart.
    #[cfg(feature = "ui")]
    #[cfg_attr(docsrs, doc(cfg(feature = "ui")))]
    pub fn build_restored(
        mut self,
        snapshot: &super::ChartSnapshot,
    ) -> Result<(Chart, Vec<crate::drawings::persistence::SkippedDrawing>), super::RestoreError>
    {
        let factory = self.study_factory.take().unwrap_or_default();
        let mut chart = self.build();
        let skipped = chart.restore_with(snapshot, &factory)?;
        Ok((chart, skipped))
    }
}

impl Default for ChartBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Bar;
    use chrono::{Duration, TimeZone, Utc};

    /// The host's formatters and studies are in place when the saved chart is restored, and a
    /// saved chart that cannot be restored yields an error and no chart.
    #[test]
    #[cfg(feature = "ui")]
    fn build_restored_applies_bindings_then_state_or_fails_without_a_chart() {
        let saved = ChartBuilder::new()
            .with_symbol("SAVED")
            .with_indicators({
                let mut studies = IndicatorRegistry::default();
                studies.add_indicator(Box::new(crate::studies::SMA::new(5)));
                studies
            })
            .build()
            .snapshot()
            .unwrap();
        let formatter = Arc::new(crate::scales::CustomPriceFormatter::new(|price| {
            format!("host {price:.1}")
        }));
        let (chart, skipped) = ChartBuilder::new()
            .with_symbol("OTHER")
            .with_price_formatter(formatter)
            .build_restored(&saved)
            .unwrap();
        assert!(skipped.is_empty());
        assert_eq!(chart.symbol(), "SAVED");
        assert_eq!(chart.indicators().count(), 1);
        let labelled = chart
            .series_label_formatter(
                crate::widget::SeriesId::MAIN,
                crate::scales::PriceScaleMode::Normal,
            )
            .map(|formatter| formatter.format(1.5));
        assert_eq!(labelled.as_deref(), Some("host 1.5"));

        let mut invalid = saved;
        invalid.bar_spacing = 0.0;
        assert!(ChartBuilder::new().build_restored(&invalid).is_err());
    }

    #[test]
    #[cfg(feature = "drawings")]
    fn drawings_keep_times_through_replacement_streaming_and_symbol_switches() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
        use crate::widget::SeriesId;
        let bars = |times: &[i64]| {
            times
                .iter()
                .map(|&t| Bar::new(Utc.timestamp_opt(t, 0).unwrap(), 10.0, 11.0, 9.0, 10.0, 1.0))
                .collect()
        };
        let mut chart = Chart::new(BarData::from_bars(bars(&[60, 120, 180])));
        chart.set_symbol("A");
        chart.user_action(|chart| {
            let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
            drawing.chart_points = [-0.5, 0.5, 3.5].map(|i| ChartPoint::new(i, 10.0)).to_vec();
            chart.drawings_mut().drawings.push(drawing);
            chart
                .drawings_mut()
                .edit_drawing(7, |d| d.color = [1, 2, 3, 255])
                .unwrap();
        });
        chart.set_markers(
            SeriesId::MAIN,
            vec![crate::model::Marker::new(Utc.timestamp_opt(90, 0).unwrap())],
        );
        // Anchors are at 30, 90, 270 seconds. New bars include an interior gap and
        // a new cadence: their projected indices follow piecewise linear interpolation.
        for (times, expected) in [
            (vec![0, 60, 120, 180], [0.5, 1.5, 4.5]),
            (vec![0, 120, 240, 360], [0.25, 0.75, 2.25]),
            (vec![], [0.25, 0.75, 2.25]),
            (vec![0, 60, 180, 300], [0.5, 1.25, 2.75]),
        ] {
            chart.set_data(SeriesId::MAIN, bars(&times));
            for (point, want) in chart.drawings().drawings[0]
                .chart_points
                .iter()
                .zip(expected)
            {
                assert_eq!(point.bar_idx, want, "times {times:?}");
            }
        }
        assert!(chart.undo());
        assert_eq!(chart.drawings().drawings[0].chart_points[1].bar_idx, 1.25);
        assert!(chart.redo());
        chart.update(SeriesId::MAIN, bars(&[120]).pop().unwrap());
        assert_eq!(chart.drawings().drawings[0].chart_points[1].bar_idx, 1.5);
        // An index edited by the host gets a new time before the next mutation.
        chart.drawings_mut().drawings[0].chart_points[1].bar_idx = 2.5;
        chart.drawings_mut().stay_in_drawing_mode = true;
        chart.drawings_mut().eraser_mode = true;
        chart.drawings_mut().start_drag_body(7, egui::Pos2::ZERO);
        chart.drawings_mut().set_hidden(true);
        chart.drawings_mut().set_locked(true);
        chart.drawings_mut().registry.set_availability(
            DrawingToolType::TrendLine,
            crate::drawings::ToolAvailability {
                visible: false,
                enabled: false,
            },
        );
        chart.set_symbol("B");
        assert!(
            !chart
                .drawings()
                .registry
                .availability(DrawingToolType::TrendLine)
                .enabled
        );
        assert!(chart.drawings().drawings.is_empty());
        assert!(chart.marks.is_empty());
        assert!(chart.drawings().stay_in_drawing_mode);
        assert!(chart.drawings().eraser_mode);
        assert!(chart.drawings().is_hidden());
        assert!(chart.drawings().is_locked());
        chart.set_data(SeriesId::MAIN, bars(&[0, 120, 240]));
        chart.set_symbol("A");
        assert!(chart.drawings().dragging_handle.is_none());
        chart.set_data(SeriesId::MAIN, bars(&[0, 60, 120, 180, 240, 300]));
        assert_eq!(chart.drawings().drawings[0].chart_points[1].bar_idx, 2.5);
        assert_eq!(chart.marks.len(), 1);
    }

    #[test]
    fn configured_price_mode_reaches_constructors_and_mutations() {
        use crate::scales::PriceScaleMode;
        for entry in 0..4 {
            let config = ChartConfig {
                right_axis_scale_mode: PriceScaleMode::Logarithmic,
                ..Default::default()
            };
            let mut chart = match entry {
                0 => Chart::with_config(BarData::new(), config.clone()),
                1 => ChartBuilder::new().with_config(config.clone()).build(),
                _ => Chart::new(BarData::new()),
            };
            if entry == 2 {
                chart.update_config(config);
            } else if entry == 3 {
                chart.config_mut().right_axis_scale_mode = PriceScaleMode::Logarithmic;
            }
            let ctx = egui::Context::default();
            ctx.run_ui(Default::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            assert_eq!(
                chart.state.price_scale().options().mode,
                PriceScaleMode::Logarithmic,
                "entry {entry}"
            );
            chart.state.price_scale_mut().set_range(1.0, 2.0);
            chart.update_config(chart.config().clone());
            assert!(chart.state.price_scale().is_manual());
            chart.config_mut().right_axis_scale_mode = PriceScaleMode::Normal;
            ctx.run_ui(Default::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            assert_eq!(
                chart.state.price_scale().options().mode,
                PriceScaleMode::Normal
            );
            assert!(!chart.state.price_scale().is_manual());
            chart.state.price_scale_mut().set_range(10.0, 20.0);
            let range = chart.state.price_scale().range();
            chart.user_action(|chart| {
                chart.config_mut().right_axis_scale_mode = PriceScaleMode::Logarithmic;
            });
            ctx.run_ui(Default::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            assert!(chart.undo());
            ctx.run_ui(Default::default(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            assert!(
                chart.state.price_scale().is_manual(),
                "undo restores the range"
            );
            assert_eq!(chart.state.price_scale().range(), range);
        }
    }

    /// The mode of the axis the main scale is drawn on sets the scale, whichever side that is.
    #[test]
    fn configured_mode_follows_the_axis_of_the_main_scale() {
        use crate::scales::PriceScaleMode::{Logarithmic, Normal, Percentage};
        use crate::widget::test_frames::{chart, frame};
        for (left, expected) in [(false, Percentage), (true, Logarithmic)] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[100.0], &[110.0]);
            frame(&ctx, &mut chart, 0.0, Vec::new());
            chart.config_mut().show_left_axis = left;
            chart.config_mut().show_right_axis = !left;
            chart.config_mut().left_axis_scale_mode = Logarithmic;
            chart.config_mut().right_axis_scale_mode = Percentage;
            frame(&ctx, &mut chart, 0.1, Vec::new());
            assert_eq!(chart.state.price_scale().options().mode, expected);
            chart.config_mut().left_axis_scale_mode = Normal;
            chart.config_mut().right_axis_scale_mode = Normal;
            frame(&ctx, &mut chart, 0.2, Vec::new());
            assert_eq!(chart.state.price_scale().options().mode, Normal);
        }
    }

    /// Both entry points fit 50 slots once and leave the same view at the latest bar, and the
    /// time scale reads a set count back, also below one point per bar.
    #[test]
    fn visible_bars_matches_the_setter_on_initial_frames_and_reads_back() {
        let start = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).unwrap();
        let data = BarData::from_bars(
            (0..600)
                .map(|i| Bar::new(start + Duration::days(i), 100.0, 200.0, 100.0, 200.0, 1.0))
                .collect(),
        );
        for width in [600.0, 900.0, 1440.0] {
            let mut built = Chart::new(data.clone()).visible_bars(50);
            let mut set = Chart::new(data.clone());
            set.set_visible_bars(50);
            let contexts = [egui::Context::default(), egui::Context::default()];
            built.set_timeframe(Timeframe::Day1);
            set.set_timeframe(Timeframe::Day1);
            for frame in 0..3 {
                for (chart, ctx) in [(&mut built, &contexts[0]), (&mut set, &contexts[1])] {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 500.0),
                        )),
                        time: Some(frame as f64 * 0.1),
                        ..Default::default()
                    };
                    ctx.run_ui(input, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            chart.show(ui);
                        });
                    })
                    .drop_without_applying_deltas();
                }
                assert_eq!(
                    built.state.time_scale().bar_spacing(),
                    set.state.time_scale().bar_spacing(),
                    "width {width}, frame {frame}"
                );
                assert_eq!(
                    built.state.time_scale().bar_spacing(),
                    (built.get_rendered_price_rect().width() - 1.0) / 50.0
                );
                assert_eq!(built.get_visible_bars(), set.get_visible_bars());
                assert_eq!(built.get_visible_bars(), 49);
                assert_eq!(built.get_start_idx(), set.get_start_idx());
                assert!(built.get_start_idx() >= 548);
            }
            // A later zoom survives subsequent frames: the builder's count is applied once.
            built.state.time_scale_mut().set_bar_spacing(20.0);
            built.apply_timescale_config(width - 166.0);
            assert_eq!(built.state.time_scale().bar_spacing(), 20.0);
        }
        // The time scale reads the count back, also at less than a point per bar.
        for (width, count) in [(600.0, 1000), (801.0, 800), (740.0, 50)] {
            let mut chart = Chart::new(data.clone());
            chart.state.time_scale_mut().set_min_bar_spacing(0.01);
            chart.set_visible_bars(count);
            chart.apply_timescale_config(width);
            let candles = chart.state.time_scale().visible_candles();
            assert_eq!(candles, count, "width {width}");
        }
    }

    /// Percentage sizes of all four price-based types round to the instrument's tick, at least
    /// one tick; fixed sizes and charts without a tick keep the raw size.
    #[test]
    fn percentage_box_sizes_round_to_the_instrument_tick() {
        use crate::model::{BarData, BoxSizeMethod, Instrument};
        let start = Utc.with_ymd_and_hms(2024, 1, 2, 0, 0, 0).unwrap();
        for (tick, close, method, expected) in [
            // 103 x 1% = 1.03; 1.03 / 0.25 = 4.12 rounds to 4 ticks.
            (Some(0.25), 103.0, BoxSizeMethod::Percentage(1.0), 1.0),
            // 10 x 1% = 0.1; 0.1 / 0.25 = 0.4 rounds to 0, raised to one tick.
            (Some(0.25), 10.0, BoxSizeMethod::Percentage(1.0), 0.25),
            (None, 103.0, BoxSizeMethod::Percentage(1.0), 1.03),
            (Some(0.25), 103.0, BoxSizeMethod::Fixed, 1.03),
        ] {
            let bar = Bar::new(start, close, close, close, close, 1.0);
            let mut chart = Chart::new(BarData::from_bars(vec![bar]));
            chart.set_instrument(tick.map(|tick| Instrument::new("T").with_tick_size(tick)));
            chart.set_chart_type_params(ChartTypeParams {
                renko_size_method: method,
                kagi_size_method: method,
                range_size_method: method,
                pnf_size_method: method,
                renko_brick_size: 1.03,
                kagi_reversal: 1.03,
                range_size: 1.03,
                pnf_box_size: 1.03,
                ..Default::default()
            });
            let p = chart.chart_type_params();
            for size in [
                p.renko_brick_size,
                p.kagi_reversal,
                p.range_size,
                p.pnf_box_size,
            ] {
                assert!(
                    (size - expected).abs() < 1e-12,
                    "{tick:?} {close} {method:?}: {size}"
                );
            }
        }
    }

    /// A host can move a chart to another thread or share it behind `Arc<Mutex<Chart>>`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn charts_are_send() {
        fn needs_send<T: Send>() {}
        needs_send::<Chart>();
    }
}
