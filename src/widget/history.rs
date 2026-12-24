//! Chart history records UI actions, not ordinary host API calls.

use super::series::{PriceSeries, SeriesOptions};
use super::{Chart, ChartElementId, ChartEvent, SeriesId};
use crate::config::{ChartConfig, ChartOptions};
#[cfg(feature = "drawings")]
use crate::drawings::DrawingManager;
#[cfg(feature = "drawings")]
use crate::drawings::services::HistoryService;
use crate::model::{ChartType, ChartTypeParams, SeriesAlerts, SeriesScale, Timeframe};
use crate::scales::PriceScale;
use crate::studies::{Indicator, StudySettingsSnapshot};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct ChartHistory {
    undo: Vec<Action>,
    redo: Vec<Action>,
    pending: Option<Pending>,
    /// The way back from a settings preview, held outside both stacks.
    preview: Option<Box<Action>>,
    view_restore: Option<ViewRestore>,
    /// Expires when the press on a divider or its drag ends, or its layout is dropped.
    pub(super) resizing: std::sync::Weak<()>,
    /// Split size and link membership steps undone or redone since a layout last showed the
    /// chart, for that layout to apply in the order of their process-wide numbers.
    pub(super) size_steps: Vec<(u64, Arc<Mutex<super::layout::SizeChange>>)>,
    pub(super) link_steps: Vec<(u64, Arc<Mutex<super::layout::LinkChange>>)>,
    changed: bool,
    /// User edits recorded, undone or redone, kept when the history is cleared.
    pub(super) edits: u64,
    /// The edits among them that changed drawings.
    pub(super) drawing_edits: u64,
}

/// An undo keeps its view through axis sizing and, for a changed interval, its history reload.
struct ViewRestore {
    symbol: String,
    interval: Option<Timeframe>,
    view: (f32, f32),
    loaded: bool,
    applied_frame: Option<u64>,
}

struct Pending {
    depth: usize,
    before: Action,
    #[cfg(feature = "drawings")]
    standalone_drawings: HistoryService,
    study_order: Vec<SeriesId>,
    /// Added series removed during the action, with their bars, price formatters and bar limits.
    removed_series: Vec<HeldSeries>,
    /// The palette the chart's unedited colours followed when the action began.
    palette: ChartConfig,
}

#[derive(Default)]
struct Action {
    layout_sizes: Option<Arc<Mutex<super::layout::SizeChange>>>,
    layout_links: Option<Arc<Mutex<super::layout::LinkChange>>>,
    /// The cross-chart edit this action is one chart's part of.
    layout_edit: Option<super::layout::LayoutEditLink>,
    symbol: Option<String>,
    series: Option<SeriesSet>,
    config: Option<ChartConfig>,
    /// The palette that the unedited colours of `config` and `chart_type` follow.
    palette: Option<ChartConfig>,
    /// The main series of the other state, when the action removed it.
    main_series: Option<MainSeries>,
    main_series_visible: Option<bool>,
    price_targets_visible: Option<bool>,
    indicators_hidden: Option<bool>,
    editable_indicators_hidden: Option<bool>,
    #[cfg(feature = "drawings")]
    drawings_hidden: Option<bool>,
    #[cfg(feature = "drawings")]
    shared_drawings_hidden: Option<bool>,
    /// Unlike the undoable toggle above, this is the context of the edit, in both directions.
    #[cfg(feature = "drawings")]
    recorded_while_filtered: bool,
    #[cfg(feature = "drawings")]
    drawings_locked: Option<bool>,
    event_visibility: Option<crate::model::EventVisibility>,
    options: Option<ChartOptions>,
    date_format: Option<Option<String>>,
    order_flow: Option<FeedDisplay>,
    view: Option<(f32, f32)>,
    scale: Option<PriceScale>,
    /// Scales that differ from the chart's, by assignment; `None` where the chart has none.
    series_scales: std::collections::HashMap<crate::model::SeriesScale, Option<PriceScale>>,
    panes: Option<super::pane::PaneLayout>,
    chart_type: Option<(ChartType, ChartTypeParams)>,
    interval: Option<Option<Timeframe>>,
    hours: Option<(bool, bool)>,
    /// Back adjustment and settlement as close, the futures data choices of the chart settings.
    futures_data: Option<(bool, bool)>,
    /// The pane separator colour, `None` inside while the separators follow the theme.
    pane_separator_color: Option<Option<egui::Color32>>,
    /// Execution profile merges and splits, including the symbol and calendar they belong to.
    #[cfg(feature = "studies")]
    trade_profiles: Option<super::trade_profile::TradeProfiles>,
    studies: Vec<StudyChange>,
    #[cfg(feature = "drawings")]
    drawings: HistoryService,
    /// The drawings removed from a symbol the chart did not show, whose undo reaches them there.
    #[cfg(feature = "drawings")]
    unshown: Option<super::layout::UnshownDeletion>,
}

impl Action {
    fn is_empty(&self) -> bool {
        self.view.is_none() && self.keeps_all_but_the_view()
    }

    /// Whether the action is a navigation step: it only moved the view.
    fn is_navigation(&self) -> bool {
        self.view.is_some() && self.keeps_all_but_the_view()
    }

    fn keeps_all_but_the_view(&self) -> bool {
        #[cfg(feature = "drawings")]
        let drawings_changed = self.drawings.can_undo()
            || self.unshown.is_some()
            || self.drawings_hidden.is_some()
            || self.shared_drawings_hidden.is_some()
            || self.drawings_locked.is_some();
        #[cfg(not(feature = "drawings"))]
        let drawings_changed = false;
        #[cfg(feature = "studies")]
        let profiles_changed = self.trade_profiles.is_some();
        #[cfg(not(feature = "studies"))]
        let profiles_changed = false;
        self.layout_sizes.is_none()
            && self.layout_links.is_none()
            && self.layout_edit.is_none()
            && self.symbol.is_none()
            && self.series.is_none()
            && self.config.is_none()
            && self.main_series.is_none()
            && self.main_series_visible.is_none()
            && self.indicators_hidden.is_none()
            && self.editable_indicators_hidden.is_none()
            && self.price_targets_visible.is_none()
            && self.event_visibility.is_none()
            && self.options.is_none()
            && self.date_format.is_none()
            && self.order_flow.is_none()
            && self.scale.is_none()
            && self.series_scales.is_empty()
            && self.panes.is_none()
            && self.chart_type.is_none()
            && self.interval.is_none()
            && self.hours.is_none()
            && self.futures_data.is_none()
            && self.pane_separator_color.is_none()
            && self.studies.is_empty()
            && !drawings_changed
            && !profiles_changed
    }
}

#[derive(PartialEq)]
struct FeedDisplay {
    settings: super::settings::OrderFlowSettings,
    // Preserve whether the book follows the heatmap or has an explicit visibility setting.
    book_visible: Option<bool>,
}

impl FeedDisplay {
    fn capture(chart: &Chart) -> Option<Self> {
        Some(Self {
            book_visible: chart.feed_link.as_ref()?.book_visible,
            settings: super::settings::ChartSettingsState::from_chart(chart).order_flow,
        })
    }

    fn swap(&mut self, chart: &mut Chart) {
        let Some(current) = Self::capture(chart) else {
            return;
        };
        chart.set_liquidity_heatmap_config(self.settings.heatmap);
        chart.set_depth_retention(self.settings.heatmap_retention);
        chart.set_liquidity_heatmap(self.settings.show_heatmap);
        chart.set_order_book_view(self.settings.order_book.clone());
        chart.set_volume_bubbles(
            self.settings
                .show_volume_bubbles
                .then(|| self.settings.volume_bubbles.clone()),
        );
        if let Some(link) = &mut chart.feed_link {
            link.book_visible = self.book_visible;
            link.bubbles_config = self.settings.volume_bubbles.clone();
        }
        *self = current;
    }
}

/// The added series of one state of the chart: their draw order, display settings and
/// visibility, the scale, alerts and price line colour of the main series, and the series the
/// other state lacks, whole, with their price formatters and bar limits. A series in neither
/// state was added outside history, and an exchange leaves it alone.
struct SeriesSet {
    props: Vec<(SeriesId, SeriesOptions, bool)>,
    /// The added series of the other state.
    other: Vec<SeriesId>,
    main_scale: SeriesScale,
    main_alerts: SeriesAlerts,
    /// The colour of the main series' price line and the bar it follows.
    main_price_line: (Option<egui::Color32>, crate::model::PriceLineSource),
    held: Vec<HeldSeries>,
}

impl SeriesSet {
    fn capture(chart: &Chart) -> Self {
        Self {
            props: chart
                .price_series
                .iter()
                .map(|item| (item.id, item.options.clone(), item.visible))
                .collect(),
            other: Vec::new(),
            main_scale: chart.main_series_scale,
            main_alerts: chart.main_series_style.alerts,
            main_price_line: (
                chart.main_series_style.price_line_color,
                chart.main_series_style.price_line_source,
            ),
            held: Vec::new(),
        }
    }

    fn ids(&self) -> Vec<SeriesId> {
        self.props.iter().map(|(id, ..)| *id).collect()
    }

    fn same(&self, other: &Self) -> bool {
        self.main_scale == other.main_scale
            && self.main_alerts == other.main_alerts
            && self.main_price_line == other.main_price_line
            && self.props == other.props
    }
}

/// An added series that one state of the chart lacks, with all its bars, whatever the replay
/// cutoff, and the price formatter and bar limit that the chart keeps apart from it.
struct HeldSeries {
    series: PriceSeries,
    formatter: Option<std::sync::Arc<dyn crate::scales::PriceFormatter>>,
    bar_limit: Option<std::num::NonZeroUsize>,
}

/// Whether the main series is present in one state of the chart, with the price lines and price
/// formatter that the state without it lacks. Its bars, bar limit and markers stay in the chart,
/// which reads the markers only while the series is present and the limit while its bars take
/// data; the bars also give the remaining series their time axis while it is absent.
#[derive(Default)]
struct MainSeries {
    present: bool,
    price_lines: Vec<(super::PriceLineId, crate::model::PriceLine)>,
    formatter: Option<std::sync::Arc<dyn crate::scales::PriceFormatter>>,
    /// The time axis the absent state kept, for the redo of a removal whose undo reloads the feed.
    bars: Vec<crate::model::Bar>,
}

struct StudyChange {
    id: SeriesId,
    before: Option<Study>,
    replaced: bool,
}

impl StudyChange {
    fn retain_implementation(&mut self, indicator: Box<dyn Indicator>, replaced: bool) {
        if let Some(study) = &mut self.before {
            self.replaced = replaced;
            study.indicator = Some(indicator);
        }
    }
}

struct Study {
    index: usize,
    settings: StudySettingsSnapshot,
    indicator: Option<Box<dyn Indicator>>,
    inputs: String,
    autoscale: bool,
}

impl ChartHistory {
    pub(super) fn clear_view_restore(&mut self) {
        self.view_restore = None;
    }

    pub(super) fn data_loaded(&mut self, bars: usize) {
        if let Some(restore) = &mut self.view_restore {
            restore.loaded = bars > 0;
        }
    }

    fn blocked(&self) -> bool {
        self.pending.is_some() || self.resizing.strong_count() > 0
    }

    /// Whether either stack holds this chart's part of cross-chart edit `id`.
    pub(super) fn holds_layout_edit(&self, id: u64) -> bool {
        self.undo.iter().chain(&self.redo).any(|action| {
            action
                .layout_edit
                .as_ref()
                .is_some_and(|edit| edit.id == id)
        })
    }

    pub(super) fn record_links(&mut self, change: Arc<Mutex<super::layout::LinkChange>>) {
        self.push(Action {
            layout_links: Some(change),
            ..Action::default()
        });
    }

    /// Records in the action in progress the drawings it removed from an unshown symbol.
    #[cfg(feature = "drawings")]
    pub(super) fn record_unshown_deletion(&mut self, deletion: super::layout::UnshownDeletion) {
        if let Some(pending) = &mut self.pending {
            pending.before.unshown = Some(deletion);
        }
    }

    /// Makes the action in progress this chart's part of a cross-chart edit.
    #[cfg(any(feature = "studies", feature = "drawings"))]
    pub(super) fn join_layout_edit(&mut self, edit: super::layout::LayoutEditLink) {
        if let Some(pending) = &mut self.pending {
            pending.before.layout_edit = Some(edit);
        }
    }

    /// Makes the last recorded action this chart's part of a cross-chart edit.
    #[cfg(feature = "studies")]
    pub(super) fn join_last_to_layout_edit(&mut self, edit: super::layout::LayoutEditLink) {
        if let Some(action) = self.undo.last_mut() {
            action.layout_edit = Some(edit);
        }
    }

    /// Makes every state of drawing `id` that an undo or redo of the shown symbol's actions can
    /// bring back saveable, once the drawing is stored on this chart, so that neither leaves it
    /// stored nowhere.
    #[cfg(feature = "drawings")]
    pub(super) fn keep_saveable(&mut self, id: usize) {
        // An action's drawings belong to the symbol shown while it is on top of its stack; those
        // past a symbol change are another symbol's, whose ids are their own.
        for stack in [&mut self.undo, &mut self.redo] {
            for action in stack.iter_mut().rev().take_while(|a| a.symbol.is_none()) {
                action.drawings.keep_saveable(id);
            }
        }
    }

    pub(super) fn record_sizes(&mut self, change: super::layout::SizeChange) {
        self.push(Action {
            layout_sizes: Some(Arc::new(Mutex::new(change))),
            ..Action::default()
        });
    }

    #[cfg(feature = "drawings")]
    pub(super) fn visit_chart_points(
        &mut self,
        visit: &mut impl FnMut(&mut crate::drawings::ChartPoint),
    ) {
        for action in self.undo.iter_mut().chain(&mut self.redo) {
            action.drawings.visit_chart_points(visit);
        }
        if let Some(pending) = &mut self.pending {
            pending.standalone_drawings.visit_chart_points(visit);
            pending.before.drawings.visit_chart_points(visit);
        }
    }

    /// Whether a user action is in progress.
    pub(super) fn recording(&self) -> bool {
        self.pending.is_some()
    }

    /// Forgets every action, keeping the edit counts.
    pub(super) fn clear(&mut self) {
        *self = Self {
            edits: self.edits,
            drawing_edits: self.drawing_edits,
            preview: self.preview.take(),
            // Already undone or redone; the layout still has to apply them.
            size_steps: std::mem::take(&mut self.size_steps),
            link_steps: std::mem::take(&mut self.link_steps),
            ..Self::default()
        };
    }

    fn push(&mut self, action: Action) {
        if action.view.is_some() {
            self.view_restore = None;
        }
        self.edits += 1;
        #[cfg(feature = "drawings")]
        if action.drawings.can_undo() {
            self.drawing_edits += 1;
        }
        // Moving the view costs the user neither the edits they could undo nor those they could
        // redo: a navigation step keeps redo, and the one under it already restores the view
        // from before both.
        if !action.is_navigation() {
            self.redo.clear();
        } else if self.undo.last().is_some_and(Action::is_navigation) {
            return;
        }
        if self.undo.len() == 100 {
            self.undo.remove(0);
        }
        self.undo.push(action);
    }

    #[cfg(feature = "drawings")]
    pub(super) fn start_drawing_action(
        &self,
        drawings: &mut DrawingManager,
    ) -> Option<HistoryService> {
        if self.pending.is_some() {
            return None;
        }
        let mut history = HistoryService::with_max_size(0);
        drawings.swap_history(&mut history);
        Some(history)
    }

    #[cfg(feature = "drawings")]
    pub(super) fn finish_drawing_action(
        &mut self,
        drawings: &mut DrawingManager,
        history: Option<HistoryService>,
    ) {
        let placement = drawings.finished_text_placement.take();
        if let Some(mut history) = history {
            drawings.swap_history(&mut history);
            if let Some(id) = placement
                && let Some(index) = self.undo.iter().rposition(|action| action.drawings.can_undo())
                && let drawing = drawings.drawings.iter().find(|drawing| drawing.id == id)
                // Cancelling empty text must not undo unrelated chart settings first.
                && (drawing.is_none() || index + 1 == self.undo.len())
                && self.undo[index].drawings.merge_text_placement(id, &mut history, drawing)
            {
                if self.undo[index].is_empty() {
                    self.undo.remove(index);
                }
                self.edits += 1;
                self.drawing_edits += 1;
                self.redo.clear();
            } else if history.can_undo() {
                self.push(Action {
                    drawings: history,
                    recorded_while_filtered: drawings.shared_drawings_hidden(),
                    ..Action::default()
                });
            }
        }
    }
}

impl Study {
    fn capture(chart: &Chart, id: SeriesId) -> Option<Self> {
        let index = chart
            .study_ids
            .iter()
            .position(|candidate| *candidate == id)?;
        Some(Self {
            index,
            settings: chart.studies.indicators()[index].snapshot_settings(),
            indicator: None,
            inputs: chart.study_inputs[index].clone(),
            autoscale: chart.study_autoscale[index],
        })
    }

    fn same(&self, other: &Self) -> bool {
        self.index == other.index
            && self.inputs == other.inputs
            && self.autoscale == other.autoscale
            && self.settings == other.settings
    }
}

/// Whether a scale keeps the options, precision, manual range and ratio lock it was captured
/// with. A fitted range follows the data rather than the action, so it does not count.
fn same_scale(a: &crate::scales::PriceScale, b: &crate::scales::PriceScale) -> bool {
    a.options() == b.options()
        && a.price_precision() == b.price_precision()
        && a.chosen_precision() == b.chosen_precision()
        && a.chosen_fraction() == b.chosen_fraction()
        && a.bar_ratio() == b.bar_ratio()
        && a.is_manual() == b.is_manual()
        && (!a.is_manual() || a.range() == b.range())
}

impl Chart {
    /// Finishes a history view after its bars and price-axis width have settled.
    pub(super) fn restore_history_view(&mut self, ctx: &egui::Context) {
        let Some(mut restore) = self.history.view_restore.take() else {
            return;
        };
        if restore.symbol != self.symbol || restore.interval != self.timeframe {
            return;
        }
        if !restore.loaded
            || self.feed.loading_history
            || self
                .feed_link
                .as_ref()
                .is_some_and(|link| link.clock.timeframe() != self.timeframe)
            || ctx.will_discard()
        {
            self.history.view_restore = Some(restore);
            return;
        }
        let before = self.get_time_scale_state();
        self.apply_synced_time_scale(restore.view.0, restore.view.1);
        let frame = ctx.cumulative_frame_nr();
        if restore
            .applied_frame
            .is_none_or(|previous| previous == frame)
            || before != self.get_time_scale_state()
        {
            restore.applied_frame = Some(frame);
            self.history.view_restore = Some(restore);
            ctx.request_repaint();
        }
    }

    /// Apply one user action from a host toolbar, menu, dialog or intent as one undo step.
    /// Nested actions belong to the outer action. Unchanged chart/study settings add no history.
    ///
    /// An action that only moves the view, such as an arrow-key pan or a navigation button, is a
    /// navigation step. Consecutive navigation steps are one undo step, which restores the view
    /// from before the first of them, and a navigation step leaves redo available. Any other
    /// action is a step of its own and clears redo.
    /// A step that changes the symbol or the interval also restores the view from before it.
    ///
    /// Chart-owned drawing interactions and shortcuts record themselves. Ordinary host calls
    /// (including data/feed updates, setters and `drawings_mut`) do not enter chart history;
    /// wrap only edits originating from a user action in this method. Drawing commands and
    /// bulk snapshots are transferred from the drawing manager, retaining its sync events.
    /// History restores the edited study or settings snapshot, not market data or host state.
    /// Hosts without a chart-owned feed should use [`Self::take_history_changed`] to reload
    /// bars and synchronize their interval/style/settings controls after undo or redo.
    pub fn user_action<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> R {
        self.begin_user_action();
        let result = edit(self);
        self.end_user_action();
        result
    }

    /// Begin a user action spanning a host handler that also borrows non-chart state.
    /// Pair with [`Self::end_user_action`]; prefer [`Self::user_action`] when possible.
    pub fn begin_user_action(&mut self) {
        self.apply_config_scale_mode();
        if let Some(pending) = &mut self.history.pending {
            pending.depth += 1;
            return;
        }
        #[cfg(feature = "drawings")]
        let mut standalone_drawings = HistoryService::with_max_size(0);
        self.sync_panes();
        #[cfg(feature = "drawings")]
        self.drawings.swap_history(&mut standalone_drawings);
        self.history.pending = Some(Pending {
            depth: 1,
            before: Action {
                symbol: Some(self.symbol.clone()),
                series: Some(SeriesSet::capture(self)),
                config: Some(self.config.clone()),
                main_series_visible: Some(self.main_series_visible),
                price_targets_visible: Some(self.show_price_targets),
                indicators_hidden: Some(self.indicators_hidden),
                editable_indicators_hidden: Some(self.editable_indicators_hidden),
                #[cfg(feature = "drawings")]
                drawings_hidden: Some(self.drawings.is_hidden()),
                #[cfg(feature = "drawings")]
                shared_drawings_hidden: Some(self.drawings.shared_drawings_hidden()),
                #[cfg(feature = "drawings")]
                recorded_while_filtered: self.drawings.shared_drawings_hidden(),
                #[cfg(feature = "drawings")]
                drawings_locked: Some(self.drawings.is_locked()),
                event_visibility: Some(self.event_visibility.clone()),
                options: Some(self.chart_options.clone()),
                date_format: Some(self.date_format.clone()),
                order_flow: FeedDisplay::capture(self),
                view: Some(self.get_time_scale_state()),
                scale: Some(self.state.price_scale().clone()),
                series_scales: self
                    .series_scales
                    .iter()
                    .map(|(id, scale)| (*id, Some(scale.clone())))
                    .collect(),
                panes: Some(self.pane_layout.clone()),
                chart_type: Some((self.chart_type, self.chart_type_params.clone())),
                interval: Some(self.timeframe),
                hours: Some((self.extended_hours, self.overnight_hours)),
                futures_data: Some((self.back_adjust_futures, self.settlement_as_close)),
                pane_separator_color: Some(self.pane_options.separator_color),
                #[cfg(feature = "studies")]
                trade_profiles: Some(self.trade_profiles.clone()),
                ..Action::default()
            },
            #[cfg(feature = "drawings")]
            standalone_drawings,
            study_order: self.study_ids.clone(),
            removed_series: Vec::new(),
            palette: self.followed_palette(),
        });
    }

    /// Finish the matching [`Self::begin_user_action`], recording only changed components.
    pub fn end_user_action(&mut self) {
        #[cfg(feature = "studies")]
        if !self.config.show_volume
            && let Some(id) = self.volume_study
        {
            // Capture the removed study before the volume setting's action closes.
            self.remove_series(id);
        }
        #[cfg(feature = "studies")]
        self.pull_price_target_colors();
        // Turning the volume setting on adds its study on the next frame, so at the study cap the
        // action leaves the setting off, unless a volume study already on the chart serves it.
        #[cfg(feature = "studies")]
        if self.config.show_volume
            && self
                .history
                .pending
                .as_ref()
                .and_then(|pending| pending.before.config.as_ref())
                .is_some_and(|before| !before.show_volume)
            && self.study_limit_reached()
            && !self.indicators().any(|(_, study)| study.is_volume())
        {
            self.config.show_volume = false;
        }
        let Some(mut pending) = self.history.pending.take() else {
            return;
        };
        if pending.depth > 1 {
            pending.depth -= 1;
            self.history.pending = Some(pending);
            return;
        }
        self.apply_config_scale_mode();
        #[cfg(feature = "drawings")]
        self.drawings.swap_history(&mut pending.standalone_drawings);
        self.sync_panes();
        let mut action = pending.before;
        #[cfg(feature = "drawings")]
        {
            action.drawings = pending.standalone_drawings;
        }
        if action.symbol.as_ref() == Some(&self.symbol) {
            action.symbol = None;
        }
        if let Some(before) = &mut action.series {
            let after = SeriesSet::capture(self);
            if before.same(&after) {
                action.series = None;
            } else {
                before.other = after.ids();
                before.held = pending
                    .removed_series
                    .into_iter()
                    .filter(|item| before.props.iter().any(|(id, ..)| *id == item.series.id))
                    .collect();
            }
        }
        // A new symbol or interval can load and change its view after this action ends.
        if action.symbol.is_none()
            && action.interval == Some(self.timeframe)
            && action.view == Some(self.get_time_scale_state())
        {
            action.view = None;
        }
        // A theme change during the action is not an edit: the colours recorded before it
        // follow it, as the chart's did.
        let palette = self.followed_palette();
        if pending.palette != palette {
            let old = std::slice::from_ref(&pending.palette);
            if let Some(config) = &mut action.config {
                super::palette::follow_palette(config, old, &palette);
            }
            if let Some((_, params)) = &mut action.chart_type {
                super::palette::follow_candle_colors(&mut params.styles, old, &palette);
            }
        }
        if action.config.as_ref() == Some(&self.config) {
            action.config = None;
        }
        if action.price_targets_visible == Some(self.show_price_targets) {
            action.price_targets_visible = None;
        }
        if action.event_visibility.as_ref() == Some(&self.event_visibility) {
            action.event_visibility = None;
        }
        if action.indicators_hidden == Some(self.indicators_hidden) {
            action.indicators_hidden = None;
        }
        if action.editable_indicators_hidden == Some(self.editable_indicators_hidden) {
            action.editable_indicators_hidden = None;
        }
        #[cfg(feature = "drawings")]
        if action.drawings_hidden == Some(self.drawings.is_hidden()) {
            action.drawings_hidden = None;
        }
        #[cfg(feature = "drawings")]
        if action.shared_drawings_hidden == Some(self.drawings.shared_drawings_hidden()) {
            action.shared_drawings_hidden = None;
        }
        #[cfg(feature = "drawings")]
        if action.drawings_locked == Some(self.drawings.is_locked()) {
            action.drawings_locked = None;
        }
        if action.main_series_visible == Some(self.main_series_visible) {
            action.main_series_visible = None;
        }
        if action.options.as_ref() == Some(&self.chart_options) {
            action.options = None;
        }
        if action.date_format.as_ref() == Some(&self.date_format) {
            action.date_format = None;
        }
        if action.order_flow == FeedDisplay::capture(self) {
            action.order_flow = None;
        }
        if action.chart_type.as_ref() == Some(&(self.chart_type, self.chart_type_params.clone())) {
            action.chart_type = None;
        }
        if action.interval == Some(self.timeframe) {
            action.interval = None;
        }
        if action.hours == Some((self.extended_hours, self.overnight_hours)) {
            action.hours = None;
        }
        if action.futures_data == Some((self.back_adjust_futures, self.settlement_as_close)) {
            action.futures_data = None;
        }
        if action.pane_separator_color == Some(self.pane_options.separator_color) {
            action.pane_separator_color = None;
        }
        #[cfg(feature = "studies")]
        if action.trade_profiles.as_ref() == Some(&self.trade_profiles) {
            action.trade_profiles = None;
        }
        if action.config.is_some() || action.chart_type.is_some() {
            action.palette = Some(palette);
        }
        if let Some(scale) = &action.scale
            && same_scale(scale, self.state.price_scale())
        {
            action.scale = None;
        }
        let known: Vec<_> = action.series_scales.keys().copied().collect();
        action.series_scales.retain(|id, scale| {
            let (Some(scale), Some(current)) = (scale, self.series_scales.get(id)) else {
                return true;
            };
            !same_scale(scale, current)
        });
        for id in self.series_scales.keys().filter(|id| !known.contains(id)) {
            action.series_scales.insert(*id, None);
        }
        if let Some(panes) = &action.panes
            && panes.maximized == self.pane_layout.maximized
            && panes.main == self.pane_layout.main
            && panes.panes.len() == self.pane_layout.panes.len()
            && panes
                .panes
                .iter()
                .zip(&self.pane_layout.panes)
                .all(|(a, b)| {
                    a.id == b.id
                        && a.members == b.members
                        && a.stretch == b.stretch
                        && a.height == b.height
                        && a.preserve == b.preserve
                        && a.collapsed == b.collapsed
                        && a.axes == b.axes
                        && same_scale(&a.scale, &b.scale)
                        && a.scales.len() == b.scales.len()
                        && a.scales
                            .iter()
                            .zip(&b.scales)
                            .all(|(a, b)| a.0 == b.0 && same_scale(&a.1, &b.1))
                })
        {
            action.panes = None;
        }
        action.studies.retain(
            |change| match (&change.before, Study::capture(self, change.id)) {
                (None, None) => false,
                (Some(before), Some(after)) => change.replaced || !before.same(&after),
                _ => true,
            },
        );
        if action.is_empty() {
            return;
        }
        // Edits after a symbol change belong to the new symbol, so they are undone first.
        #[cfg(feature = "drawings")]
        let later = action
            .symbol
            .is_some()
            .then(|| Action {
                drawings: std::mem::take(&mut action.drawings),
                recorded_while_filtered: action.recorded_while_filtered,
                ..Action::default()
            })
            .filter(|later| later.drawings.can_undo());
        self.history.push(action);
        #[cfg(feature = "drawings")]
        if let Some(later) = later {
            self.history.push(later);
        }
    }

    /// Runs an edit as a user action but holds its undo step outside history. A previous
    /// preview ends first; the stacks, edit counts and history notification stay unchanged.
    /// Returns `None` without editing while a user action or a drag holds history.
    #[cfg(feature = "ui")]
    pub(crate) fn preview_action<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> Option<R> {
        if self.history_blocked() {
            return None;
        }
        self.end_preview();
        let undo = std::mem::take(&mut self.history.undo);
        let redo = std::mem::take(&mut self.history.redo);
        let edits = (self.history.edits, self.history.drawing_edits);
        let result = self.user_action(edit);
        // A settings edit keeps the symbol, so it records one step at most.
        self.history.preview = self.history.undo.pop().map(Box::new);
        debug_assert!(self.history.undo.is_empty());
        self.history.undo = undo;
        self.history.redo = redo;
        (self.history.edits, self.history.drawing_edits) = edits;
        Some(result)
    }

    /// Restores the state before the held preview without changing history. Undo, redo and
    /// the next preview end it first.
    pub(crate) fn end_preview(&mut self) {
        if let Some(mut action) = self.history.preview.take() {
            self.replay(&mut action, false, true);
        }
    }

    /// Swaps the held preview out for a committed-state read, returning its way back.
    #[cfg(feature = "ui")]
    pub(crate) fn suspend_preview(&mut self) -> impl FnOnce(&mut Self) + use<> {
        let mut preview = self.history.preview.take();
        if let Some(action) = &mut preview {
            self.replay(action, false, false);
        }
        move |chart| {
            if let Some(mut action) = preview {
                chart.replay(&mut action, true, false);
                chart.history.preview = Some(action);
            }
        }
    }

    /// Ends the drawing record of the pending action before another symbol's drawings take
    /// over. What it recorded belongs to the old symbol, so it becomes an action of its own.
    #[cfg(feature = "drawings")]
    pub(super) fn detach_pending_drawings(&mut self) {
        let Some(pending) = &mut self.history.pending else {
            return;
        };
        self.drawings.swap_history(&mut pending.standalone_drawings);
        let recorded = std::mem::replace(
            &mut pending.standalone_drawings,
            HistoryService::with_max_size(0),
        );
        if recorded.can_undo() {
            let recorded_while_filtered = pending.before.recorded_while_filtered;
            self.history.push(Action {
                drawings: recorded,
                recorded_while_filtered,
                ..Action::default()
            });
        }
    }

    /// Starts recording the pending action's drawing edits on the new symbol's drawings.
    #[cfg(feature = "drawings")]
    pub(super) fn attach_pending_drawings(&mut self) {
        if let Some(pending) = &mut self.history.pending {
            let mut recording = HistoryService::with_max_size(0);
            self.drawings.swap_history(&mut recording);
            pending.before.recorded_while_filtered = self.drawings.shared_drawings_hidden();
            pending.standalone_drawings = recording;
        }
    }

    /// Keeps a bar series removed by the pending action, bars, price formatter and bar limit
    /// included, so undo restores it. Outside an action they are dropped.
    pub(super) fn retain_removed_series(&mut self, series: PriceSeries) {
        let held = self.hold_series(series);
        if let Some(pending) = &mut self.history.pending {
            pending.removed_series.push(held);
        }
    }

    /// Takes `series`, which has left the chart, with all its bars, its price formatter and its
    /// bar limit.
    fn hold_series(&mut self, mut series: PriceSeries) -> HeldSeries {
        // Removed during a market replay, a fed series takes the live bars its window keeps for
        // the exit, which its stamp does not describe.
        if self.market_replay.is_some() && series.fed {
            series.filled = None;
        }
        self.replay_release(&mut series);
        let mut held = HeldSeries {
            series,
            formatter: None,
            bar_limit: None,
        };
        self.swap_series_settings(held.series.id, &mut held.formatter, &mut held.bar_limit);
        held
    }

    /// Gives a held series its price formatter and bar limit back as it enters the chart, under
    /// the cutoff of a running replay. The bars of a fed series stand in for its history until the
    /// feed answers it.
    fn restore_series(&mut self, mut held: HeldSeries) -> PriceSeries {
        self.swap_series_settings(held.series.id, &mut held.formatter, &mut held.bar_limit);
        self.replay_admit(&mut held.series);
        held.series.restored = true;
        held.series
    }

    /// Takes the main series out of the chart and pauses its feed unless its bars stay live. The
    /// pending action keeps its price lines and formatter, so undo restores them.
    pub(super) fn remove_main_series(&mut self) {
        let mut removed = MainSeries::default();
        self.swap_main_series(&mut removed);
        if let Some(pending) = &mut self.history.pending {
            pending.before.main_series = Some(removed);
        }
    }

    /// Exchanges the main series' presence, price lines and formatter with `main`, so the
    /// exchange reverses itself, and pauses or resumes the feed to match. Removing the series
    /// again before the resumed feed sent its bars, or after it failed to, restores the bars the
    /// series left behind, so the remaining series keep their time axis.
    fn swap_main_series(&mut self, main: &mut MainSeries) {
        std::mem::swap(&mut self.main_series_present, &mut main.present);
        std::mem::swap(&mut self.price_lines, &mut main.price_lines);
        // The bar limit stays with the bars, which take data again without the original pane.
        self.swap_formatter(SeriesId::MAIN, &mut main.formatter);
        self.follow_feed_pause();
        if self.main_series_present {
            // A resumed feed that reloads empties the bars until its page arrives.
            if self.feed_link.as_ref().is_some_and(|link| !link.paused) {
                main.bars = self.state.data().bars.clone();
            }
        } else {
            let kept = std::mem::take(&mut main.bars);
            if self.state.data().bars.is_empty() && !kept.is_empty() {
                self.replace_main_data(kept);
            }
        }
    }

    /// Exchanges the price formatter and bar limit of the bar series `id` with `formatter` and
    /// `bar_limit`, so the exchange reverses itself.
    fn swap_series_settings(
        &mut self,
        id: SeriesId,
        formatter: &mut Option<std::sync::Arc<dyn crate::scales::PriceFormatter>>,
        bar_limit: &mut Option<std::num::NonZeroUsize>,
    ) {
        self.swap_formatter(id, formatter);
        *bar_limit = match bar_limit.take() {
            Some(limit) => self.bar_limits.insert(id, limit),
            None => self.bar_limits.remove(&id),
        };
    }

    /// Exchanges the price formatter of the bar series `id` with `formatter`.
    fn swap_formatter(
        &mut self,
        id: SeriesId,
        formatter: &mut Option<std::sync::Arc<dyn crate::scales::PriceFormatter>>,
    ) {
        *formatter = match formatter.take() {
            Some(formatter) => self.series_formatters.insert(id, formatter),
            None => self.series_formatters.remove(&id),
        };
    }

    pub(super) fn record_study(&mut self, id: SeriesId) {
        self.watch_studies([id]);
        // Whatever the caller changes next may change the study's caption.
        if let Some(at) = self.study_ids.iter().position(|study| *study == id) {
            self.study_captions[at].take();
        }
        self.element_studies.dirty = true;
        if self
            .history
            .pending
            .as_ref()
            .is_some_and(|pending| !pending.before.studies.iter().any(|change| change.id == id))
        {
            let mut before = Study::capture(self, id);
            if let Some(study) = &mut before {
                study.index = self
                    .history
                    .pending
                    .as_ref()
                    .unwrap()
                    .study_order
                    .iter()
                    .position(|candidate| *candidate == id)
                    .unwrap_or(study.index);
            }
            self.history
                .pending
                .as_mut()
                .unwrap()
                .before
                .studies
                .push(StudyChange {
                    id,
                    before,
                    replaced: false,
                });
        }
    }

    pub(super) fn retain_replaced_study(&mut self, id: SeriesId, indicator: Box<dyn Indicator>) {
        self.retain_study_implementation(id, indicator, true);
    }

    pub(super) fn retain_removed_study(&mut self, id: SeriesId, indicator: Box<dyn Indicator>) {
        self.retain_study_implementation(id, indicator, false);
    }

    fn retain_study_implementation(
        &mut self,
        id: SeriesId,
        indicator: Box<dyn Indicator>,
        replaced: bool,
    ) {
        if let Some(pending) = &mut self.history.pending {
            if let Some(change) = pending
                .before
                .studies
                .iter_mut()
                .find(|change| change.id == id && !change.replaced)
            {
                change.retain_implementation(indicator, replaced);
            }
            return;
        }

        // A host edit creates no action. Either stack can be replayed next, using the
        // implementation of the state nearest the current one. A recorded replacement already
        // owns the other implementation, and must not absorb the current one.
        let undo = Self::nearest_study_edit(&mut self.history.undo, id);
        let redo = Self::nearest_study_edit(&mut self.history.redo, id);
        match (undo, redo) {
            (Some(undo), Some(redo)) => {
                undo.retain_implementation(indicator.clone_box(), replaced);
                redo.retain_implementation(indicator, replaced);
            }
            (Some(change), None) | (None, Some(change)) => {
                change.retain_implementation(indicator, replaced);
            }
            (None, None) => {}
        }
    }

    fn nearest_study_edit(stack: &mut [Action], id: SeriesId) -> Option<&mut StudyChange> {
        stack
            .iter_mut()
            .rev()
            .flat_map(|action| &mut action.studies)
            .find(|change| change.id == id && (change.before.is_some() || change.replaced))
            .filter(|change| !change.replaced)
    }

    /// Exchanges the added series with those of `set`. A series the chart lacks comes from the
    /// set whole, and one that only the set's other state has goes into it, so the exchange
    /// reverses itself. A series in neither state stays, after the others.
    fn swap_series(&mut self, set: &mut SeriesSet) {
        let mut now = SeriesSet::capture(self);
        let restored = set.ids();
        let mut pool = std::mem::take(&mut self.price_series);
        let mut held = std::mem::take(&mut set.held);
        for (id, options, visible) in set.props.drain(..) {
            let mut item = if let Some(at) = pool.iter().position(|item| item.id == id) {
                pool.remove(at)
            } else if let Some(at) = held.iter().position(|item| item.series.id == id) {
                self.restore_series(held.swap_remove(at))
            } else {
                continue;
            };
            item.options = options;
            item.visible = visible;
            item.revision = crate::model::next_revision();
            self.price_series.push(item);
        }
        for item in pool {
            if set.other.contains(&item.id) {
                // They leave the chart with their formatters and limits.
                held.push(self.hold_series(item));
            } else {
                self.price_series.push(item);
            }
        }
        self.main_series_scale = set.main_scale;
        self.main_series_style.alerts = set.main_alerts;
        (
            self.main_series_style.price_line_color,
            self.main_series_style.price_line_source,
        ) = set.main_price_line;
        // `now.props` lists the series shown before the exchange, in draw order.
        for (id, ..) in &now.props {
            if self.price_series.iter().all(|item| item.id != *id) {
                self.push_event(ChartEvent::SeriesRemoved(*id));
            }
        }
        for index in 0..self.price_series.len() {
            let id = self.price_series[index].id;
            if now.props.iter().all(|(current, ..)| *current != id) {
                self.push_event(ChartEvent::SeriesAdded(id));
            }
        }
        now.props
            .retain(|(id, ..)| restored.contains(id) || set.other.contains(id));
        *set = SeriesSet {
            held,
            other: restored,
            ..now
        };
        if let Some(ChartElementId::Series(id)) = self.selection.selected_id()
            && self.price_series.iter().all(|item| item.id != id)
        {
            self.selection.deselect();
        }
        self.fill_fed_series();
    }

    /// Whether a chart user action can be undone (also drives toolbar availability).
    pub fn can_undo(&self) -> bool {
        self.can_step_chart_history(false)
    }

    /// Whether a chart user action can be redone (also drives toolbar availability).
    pub fn can_redo(&self) -> bool {
        self.can_step_chart_history(true)
    }

    fn can_step_chart_history(&self, redo: bool) -> bool {
        let stack = if redo {
            &self.history.redo
        } else {
            &self.history.undo
        };
        #[cfg(feature = "drawings")]
        if self.drawings.shared_drawings_hidden()
            && stack.last().is_some_and(|step| {
                !step.recorded_while_filtered
                    && step.shared_drawings_hidden != Some(false)
                    && step.drawings.touches(redo, &self.drawings.drawings, |d| {
                        self.drawings.shared_filter.hides(d)
                    })
            })
        {
            return false;
        }
        !stack.is_empty()
    }

    /// Undo the most recent chart user action, across drawings, studies and settings.
    /// A chart settings preview a dialog shows ends first.
    /// A drawing being placed is cancelled when the step takes away the pane that draws it.
    /// Returns false while a user action or a drawing drag is in progress, or a layout divider
    /// is pressed or dragged; finish it first.
    /// Steps made with shared drawings filtered remain undoable. An earlier step that would
    /// change a filtered drawing waits until shared drawings are shown again.
    /// A step that changed the interval restores its view once the bars of that interval have
    /// loaded; a view requested before then, by navigation or a call such as
    /// [`Self::scroll_to_time`], replaces it.
    pub fn undo(&mut self) -> bool {
        self.step_chart_history(false)
    }

    /// Redo the most recently undone chart user action.
    /// A drawing being placed is cancelled as [`undo`](Self::undo) cancels it.
    /// Returns false while a user action or a drawing drag is in progress, or a layout divider
    /// is pressed or dragged; finish it first.
    pub fn redo(&mut self) -> bool {
        self.step_chart_history(true)
    }

    /// Drain a notification that undo/redo changed chart state. Hosts that own the data must
    /// reload it if [`Self::timeframe`], [`Self::bar_clock`], [`Self::extended_hours`],
    /// [`Self::overnight_hours`] or a futures data choice changed, and synchronize their UI.
    /// The futures data choices are
    /// [`ChartSettingsState::back_adjust_futures`](crate::widget::settings::ChartSettingsState::back_adjust_futures)
    /// and [`settlement_as_close`](crate::widget::settings::ChartSettingsState::settlement_as_close),
    /// which [`ChartSettingsState::from_chart`](crate::widget::settings::ChartSettingsState::from_chart)
    /// reads from the chart.
    /// Added series that the step removed or brought back are reported by
    /// [`drain_events`](Self::drain_events) as [`ChartEvent::SeriesRemoved`] and
    /// [`ChartEvent::SeriesAdded`]. Studies added, removed, hidden, shown or given other inputs
    /// by the step are reported as [`ChartEvent::Study`].
    pub fn take_history_changed(&mut self) -> bool {
        std::mem::take(&mut self.history.changed)
    }

    /// A count that changes with every user edit of the chart, undo and redo included, and with
    /// every change of symbol. Compare it with the count at the last save to tell whether the
    /// chart changed since, for example to save a layout automatically.
    pub fn edit_count(&self) -> u64 {
        self.history.edits
    }

    /// Takes this chart's part of cross-chart edit `id` through the same step, with any later
    /// edit of this chart first, as the action cannot leave its stack out of order.
    pub(super) fn step_layout_edit(&mut self, id: u64, redo: bool) {
        loop {
            let stack = if redo {
                &self.history.redo
            } else {
                &self.history.undo
            };
            let holds = stack.iter().any(|action| {
                action
                    .layout_edit
                    .as_ref()
                    .is_some_and(|edit| edit.id == id)
            });
            if !holds || !self.step_chart_history(redo) {
                return;
            }
        }
    }

    /// Whether undo and redo wait for a user action, a divider press or drag, or a drawing drag
    /// to end. The end of a drawing drag records the drawing as the drag found it, which a step
    /// taken meanwhile would no longer lead back to.
    pub(super) fn history_blocked(&self) -> bool {
        #[cfg(feature = "drawings")]
        if self.drawings.drag_in_progress() {
            return true;
        }
        self.history.blocked()
    }

    fn step_chart_history(&mut self, redo: bool) -> bool {
        if self.history_blocked() || !self.can_step_chart_history(redo) {
            return false;
        }
        self.end_preview();
        let stack = if redo {
            &mut self.history.redo
        } else {
            &mut self.history.undo
        };
        let Some(mut action) = stack.pop() else {
            return false;
        };
        if !self.replay(&mut action, redo, true) {
            if redo {
                self.history.redo.push(action);
            } else {
                self.history.undo.push(action);
            }
            return false;
        }
        self.history.edits += 1;
        #[cfg(feature = "drawings")]
        if action.drawings.can_undo() || action.drawings.can_redo() {
            self.history.drawing_edits += 1;
        }
        if let Some(edit) = &action.layout_edit {
            edit.request(redo);
        }
        if redo {
            self.history.undo.push(action);
        } else {
            self.history.redo.push(action);
        }
        self.history.changed = true;
        true
    }

    /// Applies a step, swapping its recorded parts with the chart's. A study rejecting its
    /// recorded settings leaves the chart unchanged and returns false. A committed-state read
    /// swaps hours without invalidating feed data that the same preview resumes immediately.
    fn replay(&mut self, action: &mut Action, redo: bool, reload_hours: bool) -> bool {
        #[cfg(not(feature = "drawings"))]
        let _ = redo;
        #[cfg(feature = "drawings")]
        let placed = self.placement_pane();
        // Validate on temporary calculations before changing chart state. A host study may
        // reject a previously accepted input; failed replay leaves both history stacks intact.
        let restore: Option<Vec<_>> = action
            .studies
            .iter()
            .filter_map(|change| change.before.as_ref().map(|study| (change, study)))
            .map(|(change, study)| {
                let id = change.id;
                let current = self
                    .study_ids
                    .iter()
                    .position(|candidate| *candidate == id)
                    .map(|at| self.studies.indicators()[at].as_ref());
                let stored = study.indicator.as_deref();
                let original = if change.replaced {
                    stored
                } else {
                    current.or(stored).or_else(|| {
                        self.history
                            .undo
                            .iter()
                            .chain(&self.history.redo)
                            .flat_map(|action| &action.studies)
                            .filter(|change| change.id == id)
                            .find_map(|change| change.before.as_ref()?.indicator.as_deref())
                    })
                }?;
                let mut indicator = original.clone_box();
                let mut settings = study.settings.clone();
                // Editing permission belongs to the host, independently of user history.
                settings.settings.user_edit_enabled =
                    current.unwrap_or(original).settings().user_edit_enabled;
                indicator.restore_settings(&settings).ok()?;
                Some((
                    id,
                    study.index,
                    study.inputs.clone(),
                    study.autoscale,
                    indicator,
                ))
            })
            .collect();
        let Some(mut restore) = restore else {
            return false;
        };
        let current_view = self
            .history
            .view_restore
            .as_ref()
            .map_or_else(|| self.get_time_scale_state(), |restore| restore.view);
        // Steps of one preset or slot on different charts only restore it in the order taken.
        static ORDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let order = ORDER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(sizes) = &action.layout_sizes {
            self.history.size_steps.push((order, Arc::clone(sizes)));
        }
        if let Some(links) = &action.layout_links {
            self.history.link_steps.push((order, Arc::clone(links)));
        }
        let mut current: Vec<_> = action
            .studies
            .iter()
            .map(|change| Study::capture(self, change.id))
            .collect();
        let symbol_step = action.symbol.is_some();
        let interval_changed = action
            .interval
            .is_some_and(|interval| interval != self.timeframe);
        if let Some(symbol) = &mut action.symbol {
            let target = std::mem::replace(symbol, self.symbol.clone());
            self.change_symbol(target, true);
        }
        if let Some((kind, params)) = &mut action.chart_type {
            let current = (self.chart_type, self.chart_type_params.clone());
            self.set_chart_type(*kind);
            self.apply_chart_type_params(params.clone());
            (*kind, *params) = current;
        }
        #[cfg(feature = "studies")]
        if let Some(profiles) = &mut action.trade_profiles {
            std::mem::swap(&mut self.trade_profiles, profiles);
        }
        if let Some(interval) = &mut action.interval {
            let current = self.timeframe;
            if let Some(timeframe) = *interval {
                self.set_timeframe(timeframe);
            } else {
                self.timeframe = None;
                #[cfg(feature = "drawings")]
                {
                    self.drawings.curr_timeframe.clear();
                    self.drawings.deselect_off_interval();
                }
            }
            *interval = current;
        }
        if let Some(hours) = &mut action.hours {
            let current = (self.extended_hours, self.overnight_hours);
            if reload_hours {
                self.set_extended_hours(hours.0);
                self.set_overnight_hours(hours.1);
            } else {
                (self.extended_hours, self.overnight_hours) = *hours;
            }
            *hours = current;
        }
        // The chart only records these choices: its host reloads the history they ask for.
        if let Some(choices) = &mut action.futures_data {
            let current = (self.back_adjust_futures, self.settlement_as_close);
            (self.back_adjust_futures, self.settlement_as_close) = *choices;
            *choices = current;
        }
        if let Some(color) = &mut action.pane_separator_color {
            std::mem::swap(&mut self.pane_options.separator_color, color);
        }
        if let Some(config) = &mut action.config {
            std::mem::swap(&mut self.config, config);
            // This configured mode was applied when the state was recorded, and the scale is
            // restored on its own, so the next frame must not apply it over the scale again.
            self.applied_config_scale_mode = self.config_scale_mode();
        }
        // The theme is not part of an action: the colours brought back follow the chart's.
        if let Some(palette) = &mut action.palette {
            let recorded = std::mem::replace(palette, self.followed_palette());
            self.follow_recorded_palette(recorded);
        }
        if let Some(visible) = &mut action.price_targets_visible {
            std::mem::swap(&mut self.show_price_targets, visible);
        }
        if let Some(visibility) = &mut action.event_visibility {
            std::mem::swap(&mut self.event_visibility, visibility);
        }
        // Before the visibility, which an absent main series ignores.
        if let Some(main) = &mut action.main_series {
            self.swap_main_series(main);
        }
        if let Some(hidden) = &mut action.indicators_hidden {
            let current = self.indicators_hidden;
            self.set_indicators_hidden(*hidden);
            *hidden = current;
        }
        if let Some(hidden) = &mut action.editable_indicators_hidden {
            let current = self.editable_indicators_hidden;
            self.set_editable_indicators_hidden(*hidden);
            *hidden = current;
        }
        #[cfg(feature = "drawings")]
        if let Some(hidden) = &mut action.drawings_hidden {
            let current = self.drawings.is_hidden();
            self.drawings.set_hidden(*hidden);
            *hidden = current;
        }
        #[cfg(feature = "drawings")]
        if let Some(hidden) = &mut action.shared_drawings_hidden {
            let current = self.drawings.shared_drawings_hidden();
            self.drawings.set_shared_drawings_hidden(*hidden);
            *hidden = current;
        }
        #[cfg(feature = "drawings")]
        if let Some(locked) = &mut action.drawings_locked {
            let current = self.drawings.is_locked();
            self.drawings.set_locked(*locked);
            *locked = current;
        }
        if let Some(visible) = &mut action.main_series_visible {
            let current = self.main_series_visible;
            self.set_main_series_visible(*visible);
            *visible = current;
        }
        if let Some(order_flow) = &mut action.order_flow {
            order_flow.swap(self);
        }
        if let Some(options) = &mut action.options {
            std::mem::swap(&mut self.chart_options, options);
            let (spacing, offset) = self.get_time_scale_state();
            let opt = &self.chart_options.time_scale;
            self.state.time_scale_mut().apply_options(
                spacing,
                opt.min_bar_spacing,
                opt.max_bar_spacing,
                opt.fix_left_edge,
                opt.fix_right_edge,
                offset,
                None,
            );
        }
        if let Some(date_format) = &mut action.date_format {
            std::mem::swap(&mut self.date_format, date_format);
        }
        if let Some(view) = &mut action.view
            && (symbol_step || *view != current_view)
        {
            let waiting_for_bars = self.history.view_restore.as_ref().is_some_and(|restore| {
                !restore.loaded
                    && restore.symbol == self.symbol
                    && restore.interval == self.timeframe
            });
            self.apply_synced_time_scale(view.0, view.1);
            if interval_changed || !symbol_step {
                self.history.view_restore = Some(ViewRestore {
                    symbol: self.symbol.clone(),
                    interval: self.timeframe,
                    view: *view,
                    loaded: !interval_changed && !waiting_for_bars,
                    applied_frame: None,
                });
            }
            *view = current_view;
            self.pending_scroll_time = None;
            self.tracking_mode_active = false;
        }
        if let Some(scale) = &mut action.scale {
            std::mem::swap(self.state.price_scale_mut(), scale);
        }
        for (id, scale) in &mut action.series_scales {
            let current = self.series_scales.remove(id);
            if let Some(scale) = scale.take() {
                self.series_scales.insert(*id, scale);
            }
            *scale = current;
        }
        if let Some(set) = &mut action.series {
            self.swap_series(set);
        }
        // Removing and reinserting a study below is one change of it.
        let outer = self.begin_study_batch();
        self.watch_studies(action.studies.iter().map(|change| change.id));
        self.element_studies.dirty |= !action.studies.is_empty();
        // Restore by original index after removing every touched study, so bulk removal and
        // templates retain order and stable ids while unrelated host studies stay present.
        let show_volume = self.config.show_volume;
        let show_price_targets = self.show_price_targets;
        for (change, current) in action.studies.iter().zip(&mut current) {
            let indicator = self.take_study(change.id);
            if (change.before.is_none() || change.replaced)
                && let Some(current) = current
            {
                current.indicator = indicator;
            }
        }
        restore.sort_by_key(|(_, index, ..)| *index);
        for (id, index, inputs, autoscale, mut indicator) in restore {
            if let Some(timeframe) = self.timeframe {
                indicator.set_timeframe(timeframe);
            }
            indicator.set_instrument(self.instrument());
            indicator.set_chart_symbol(&self.symbol);
            indicator.set_bar_clock(&self.bar_clock());
            let at = index.min(self.study_ids.len());
            // The registry exposes a slice; append then rotate to insert at the saved position.
            self.studies.add(indicator);
            self.studies.indicators_mut()[at..].rotate_right(1);
            self.study_ids.insert(at, id);
            self.study_inputs.insert(at, inputs);
            self.study_captions.insert(at, std::sync::OnceLock::new());
            self.study_autoscale.insert(at, autoscale);
            self.pending_from.insert(at, None);
            self.stale.insert(at, false);
            self.next_refresh.insert(at, f64::NEG_INFINITY);
        }
        self.recalculate_studies();
        // Replacing a study during history replay is not a volume-switch or targets edit.
        self.config.show_volume = show_volume;
        self.show_price_targets = show_price_targets;
        self.end_study_batch(outer);
        for (change, before) in action.studies.iter_mut().zip(current) {
            change.before = before;
        }
        if let Some(panes) = &mut action.panes {
            std::mem::swap(&mut self.pane_layout, panes);
            // Watermarks are host state, not an edit: a surviving pane keeps its current one.
            for pane in &mut self.pane_layout.panes {
                if let Some(current) = panes.panes.iter_mut().find(|other| other.id == pane.id) {
                    std::mem::swap(&mut pane.watermark, &mut current.watermark);
                }
            }
            // The original pane coming or going decides whether a removed main series is fed.
            self.follow_feed_pause();
        }
        self.sync_panes();
        if let Some(ChartElementId::Indicator(id)) = self.selection.selected_id()
            && !self.study_ids.contains(&id)
        {
            self.selection.deselect();
        }
        #[cfg(feature = "drawings")]
        {
            self.drawings.swap_history(&mut action.drawings);
            if redo {
                while self.drawings.redo() {}
            } else {
                while self.drawings.undo() {}
            }
            self.drawings.swap_history(&mut action.drawings);
            if action.panes.is_some() || !action.studies.is_empty() {
                self.remap_unshown_panes();
            }
            if let Some(deletion) = &mut action.unshown {
                self.step_unshown_deletion(deletion, redo);
            }
            self.keep_placement_in(placed);
        }
        // The configuration brought back gives the forecast studies their colours.
        #[cfg(feature = "studies")]
        {
            self.price_target_colors = None;
        }
        true
    }
}

#[cfg(all(test, feature = "studies"))]
mod tests {
    use super::*;
    #[cfg(feature = "drawings")]
    use crate::drawings::manager::DrawingSyncAction;
    #[cfg(feature = "drawings")]
    use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
    use crate::model::BarData;
    use crate::studies::{IndicatorValue, InputValue, RSI, SMA};
    use crate::widget::test_frames::chart;
    use egui::Color32;
    #[cfg(feature = "drawings")]
    use egui::{Context, Event, Key, Modifiers, RawInput};

    /// A valid host trend line for history actions that do not test its geometry.
    #[cfg(feature = "drawings")]
    fn host_line() -> Drawing {
        let mut drawing = Drawing::new(0, DrawingToolType::TrendLine);
        drawing.chart_points = vec![ChartPoint::new(1.0, 15.0), ChartPoint::new(2.0, 16.0)];
        drawing
    }

    #[test]
    fn study_history_records_settings_without_cloning_calculations() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Clone)]
        struct Counted(SMA, Arc<AtomicUsize>);
        impl Indicator for Counted {
            fn name(&self) -> &str {
                self.0.name()
            }
            fn calculate(&mut self, bars: &[crate::model::Bar]) {
                self.0.calculate(bars);
            }
            fn values(&self) -> &crate::studies::IndicatorValues {
                self.0.values()
            }
            fn colors(&self) -> Vec<Color32> {
                self.0.colors()
            }
            fn set_colors(&mut self, colors: Vec<Color32>) {
                self.0.set_colors(colors);
            }
            fn set_visible(&mut self, visible: bool) {
                self.0.set_visible(visible);
            }
            fn inputs(&self) -> Vec<crate::studies::StudyInput> {
                self.0.inputs()
            }
            fn set_input(
                &mut self,
                id: &str,
                value: InputValue,
            ) -> Result<(), crate::studies::StudyError> {
                self.0.set_input(id, value)
            }
            fn clone_box(&self) -> Box<dyn Indicator> {
                self.1.fetch_add(1, Ordering::Relaxed);
                Box::new(self.clone())
            }
        }

        let clones = Arc::new(AtomicUsize::new(0));
        let mut chart = chart(&[10.0; 30], &[20.0; 30]);
        let id = chart.add_indicator(Box::new(Counted(SMA::new(2), clones.clone())));
        let original = chart.indicators().next().unwrap().1.colors();
        for red in 1..=30 {
            chart.user_action(|chart| {
                chart
                    .indicator_mut(id)
                    .unwrap()
                    .set_colors(vec![Color32::from_rgb(red, 0, 0)])
            });
        }
        assert_eq!(
            clones.load(Ordering::Relaxed),
            0,
            "recording settings must not copy calculated histories"
        );
        // History must recalculate from today's closes, not restore the old output column.
        let mut bars = chart.bars(SeriesId::MAIN)[..4].to_vec();
        for (bar, close) in bars.iter_mut().zip([10.0, 14.0, 18.0, 22.0]) {
            bar.close = close;
            bar.high = close + 1.0;
            bar.low = close - 1.0;
            bar.open = close;
        }
        chart.set_data(SeriesId::MAIN, bars);
        for _ in 0..30 {
            assert!(chart.undo());
            assert_eq!(
                chart.indicators().next().unwrap().1.values().value(0, 3),
                Some(20.0)
            );
        }
        assert_eq!(chart.indicators().next().unwrap().1.colors(), original);
        for red in 1..=30 {
            assert!(chart.redo());
            assert_eq!(
                chart.indicators().next().unwrap().1.colors(),
                [Color32::from_rgb(red, 0, 0)]
            );
            assert_eq!(
                chart.indicators().next().unwrap().1.values().value(0, 3),
                Some(20.0)
            );
        }
        let before_removal = clones.load(Ordering::Relaxed);
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .set_input("period", InputValue::Length(3))
                .unwrap();
            chart.remove_series(id);
        });
        assert_eq!(
            clones.load(Ordering::Relaxed),
            before_removal,
            "removal moves the original implementation into history"
        );
        assert!(chart.undo());
        assert_eq!(chart.study_ids, [id]);
        assert_eq!(
            chart.indicators().next().unwrap().1.values().value(0, 3),
            Some(20.0)
        );
        assert!(chart.redo());
        assert!(chart.indicators().next().is_none());
        assert!(chart.undo());
        // An ordinary host removal must not make earlier appearance edits unreplayable.
        assert!(chart.remove_series(id));
        assert!(chart.undo());
        assert_eq!(chart.study_ids, [id]);
        assert_eq!(
            chart.indicators().next().unwrap().1.colors(),
            [Color32::from_rgb(29, 0, 0)]
        );
        assert!(chart.redo());
        assert!(chart.indicators().next().is_none());
    }

    fn constant_replacement(value: f64) -> Box<dyn Indicator> {
        Box::new(crate::studies::CustomIndicator::new(
            "Constant",
            move |bars| vec![IndicatorValue::Single(value); bars.len()],
        ))
    }

    #[test]
    fn study_replacement_keeps_edits_before_a_host_replacement_replayable() {
        let mut chart = chart(&[10.0; 4], &[20.0; 4]);
        let id = chart.add_indicator(Box::new(SMA::new(2)));
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .set_input("period", InputValue::Length(3))
                .unwrap();
        });
        chart
            .try_replace_indicator(id, constant_replacement(11.0))
            .unwrap();

        assert!(chart.undo());
        let study = chart.indicators().next().unwrap().1;
        assert!(
            study
                .inputs()
                .iter()
                .any(|input| { input.id == "period" && input.value == InputValue::Length(2) })
        );
        assert!(chart.redo());
        assert_eq!(
            chart.indicators().next().unwrap().1.values().value(0, 3),
            Some(11.0)
        );
    }

    #[test]
    fn study_replacement_keeps_both_history_directions_at_the_edit_cursor() {
        let mut chart = chart(&[10.0; 6], &[20.0; 6]);
        let id = chart.add_indicator(Box::new(SMA::new(2)));
        for period in [3, 4] {
            chart.user_action(|chart| {
                chart
                    .indicator_mut(id)
                    .unwrap()
                    .set_input("period", InputValue::Length(period))
                    .unwrap();
            });
        }
        assert!(chart.undo());
        chart
            .try_replace_indicator(id, constant_replacement(11.0))
            .unwrap();
        let period = |chart: &Chart| {
            chart
                .indicators()
                .next()
                .unwrap()
                .1
                .inputs()
                .into_iter()
                .find(|input| input.id == "period")
                .map(|input| input.value)
        };
        assert!(chart.redo());
        assert_eq!(period(&chart), Some(InputValue::Length(4)));
        assert!(chart.undo());
        assert_eq!(
            chart.indicators().next().unwrap().1.values().value(0, 5),
            Some(11.0)
        );
        assert!(chart.undo());
        assert_eq!(period(&chart), Some(InputValue::Length(2)));
        assert!(chart.redo());
        assert_eq!(
            chart.indicators().next().unwrap().1.values().value(0, 5),
            Some(11.0)
        );
        assert!(chart.redo());
        assert_eq!(period(&chart), Some(InputValue::Length(4)));
    }

    #[test]
    fn study_replacement_redoes_visibility_of_latest_calculation_after_host_removal() {
        let mut chart = chart(&[10.0; 4], &[20.0; 4]);
        let id = chart.add_indicator(constant_replacement(7.0));
        chart.user_action(|chart| {
            chart
                .try_replace_indicator(id, constant_replacement(11.0))
                .unwrap();
        });
        chart.user_action(|chart| assert!(chart.set_indicator_visible(id, false)));
        assert!(chart.undo());
        assert!(chart.remove_series(id));

        assert!(chart.redo());
        let study = chart.indicators().next().unwrap().1;
        assert!(!study.is_visible());
        assert_eq!(study.values().value(0, 3), Some(11.0));
    }

    #[test]
    fn study_replacement_preserves_global_and_interval_visibility_separately() {
        let mut chart = chart(&[10.0; 4], &[20.0; 4]);
        chart.set_timeframe(Timeframe::Min1);
        let id = chart.add_indicator(constant_replacement(7.0));
        let study = chart.indicator_mut(id).unwrap();
        let mut settings = study.settings();
        settings.hidden_intervals = vec![Timeframe::Min1];
        settings.timeframe_visibility =
            crate::model::TimeframeVisibility::lower_intervals(Timeframe::Min5);
        study.apply_settings(&[], settings).unwrap();
        assert!(!chart.indicators().next().unwrap().1.is_visible());

        chart
            .try_replace_indicator(id, constant_replacement(11.0))
            .unwrap();
        assert!(!chart.indicators().next().unwrap().1.is_visible());

        chart.set_timeframe(Timeframe::Min5);
        assert!(chart.indicators().next().unwrap().1.is_visible());

        chart.set_timeframe(Timeframe::Hour1);
        assert!(!chart.indicators().next().unwrap().1.is_visible());
        chart.set_timeframe(Timeframe::Min5);
        assert!(chart.indicators().next().unwrap().1.is_visible());

        assert!(chart.set_indicator_visible(id, false));
        chart
            .try_replace_indicator(id, constant_replacement(19.0))
            .unwrap();
        assert!(!chart.indicators().next().unwrap().1.is_visible());
    }

    #[test]
    fn study_history_restores_visibility_before_an_interval_is_set() {
        let mut chart = chart(&[10.0; 4], &[20.0; 4]);
        let id = chart.add_indicator(Box::new(SMA::new(2)));
        let study = chart.indicator_mut(id).unwrap();
        let mut settings = study.settings();
        settings.hidden_intervals = vec![Timeframe::Min1];
        study.apply_settings(&[], settings).unwrap();
        assert!(chart.indicators().next().unwrap().1.is_visible());
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .set_colors(vec![Color32::RED]);
            chart.set_timeframe(Timeframe::Min1);
        });
        for redo in [false, true, false] {
            assert!(if redo { chart.redo() } else { chart.undo() });
            assert_eq!(chart.timeframe(), redo.then_some(Timeframe::Min1));
            assert_eq!(chart.indicators().next().unwrap().1.is_visible(), !redo);
        }
    }

    #[test]
    fn study_history_restores_inputs_with_dependent_limits() {
        use crate::studies::{AverageLine, AverageType, MACombination};

        let mut chart = chart(&[10.0, 14.0, 18.0, 22.0], &[10.0, 14.0, 18.0, 22.0]);
        let id = chart.add_indicator(Box::new(
            MACombination::new(vec![
                AverageLine::new(AverageType::Simple, 1, Color32::RED),
                AverageLine::new(AverageType::Simple, 2, Color32::BLUE),
            ])
            .unwrap(),
        ));
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .set_input("kind_0", InputValue::Choice(5))
                .unwrap();
        });
        for redo in [false, true, false, true] {
            assert!(if redo { chart.redo() } else { chart.undo() });
            let study = chart.indicators().next().unwrap().1;
            let input = |id: &str| {
                study
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == id)
                    .unwrap()
                    .value
            };
            assert_eq!(
                input("period_0"),
                InputValue::Length(if redo { 2 } else { 1 })
            );
            assert_eq!(
                input("kind_0"),
                InputValue::Choice(if redo { 5 } else { 0 })
            );
            assert_eq!(
                study.values().value(0, 3),
                Some(if redo { 70.0 / 3.0 } else { 22.0 })
            );
        }
    }

    #[test]
    fn study_edits_and_bulk_removal_restore_ids_order_and_settings() {
        let mut chart = chart(&[10.0; 30], &[20.0; 30]);
        chart.set_timeframe(Timeframe::Min1);
        let rsi = chart.user_action(|chart| {
            let id = chart.add_indicator(Box::new(RSI::new(14)));
            chart.set_indicator_inputs(id, "14");
            id
        });
        let sma = chart.user_action(|chart| chart.add_indicator(Box::new(SMA::new(3))));
        chart.user_action(|chart| {
            let study = chart.indicator_mut(rsi).unwrap();
            let mut settings = study.settings();
            settings.plots[0].color = Color32::RED;
            settings.plots[0].width = 4.0;
            settings.hidden_intervals = vec![Timeframe::Min1];
            study
                .apply_settings(&[("period".into(), InputValue::Length(5))], settings)
                .unwrap();
            chart.set_indicator_inputs(rsi, "5");
            chart.set_indicator_autoscale(rsi, false);
        });
        assert!(chart.undo());
        assert_eq!(chart.indicator_inputs(rsi), Some("14"));
        assert_eq!(
            chart.indicators().next().unwrap().1.inputs()[0].value,
            InputValue::Length(14)
        );
        assert!(chart.study_autoscale[0]);
        assert!(chart.indicators().next().unwrap().1.is_visible());
        assert!(chart.redo());
        assert_eq!(chart.indicator_inputs(rsi), Some("5"));
        assert_eq!(
            chart.indicators().next().unwrap().1.settings().plots[0].color,
            Color32::RED
        );
        assert!(!chart.study_autoscale[0]);
        assert!(!chart.indicators().next().unwrap().1.is_visible());
        chart.set_timeframe(Timeframe::Min15);
        assert!(
            chart.indicators().next().unwrap().1.is_visible(),
            "interval filtering must not overwrite the global visibility toggle"
        );
        chart.user_action(|chart| assert!(chart.move_indicator_to_pane(sma, rsi)));
        assert_eq!(chart.pane_layout.panes[1].members, [rsi, sma]);
        assert!(chart.undo());
        assert!(
            chart
                .indicators()
                .find(|(id, _)| *id == sma)
                .unwrap()
                .1
                .is_overlay()
        );
        assert_eq!(chart.pane_layout.panes[1].members, [rsi]);
        assert!(chart.redo());
        assert_eq!(chart.pane_layout.panes[1].members, [rsi, sma]);
        chart.user_action(|chart| {
            chart.remove_series(rsi);
            chart.remove_series(sma);
        });
        // A host study added after the action is independent of both sides of its history.
        let host = chart.add_indicator(Box::new(SMA::new(7)));
        let bars = chart.bars(SeriesId::MAIN)[..17].to_vec();
        chart.set_data(SeriesId::MAIN, bars);
        for _ in 0..2 {
            assert!(chart.undo());
            assert_eq!(chart.study_ids, [rsi, sma, host]);
            assert_eq!(chart.pane_layout.panes[1].members, [rsi, sma]);
            assert_eq!(chart.indicator_inputs(rsi), Some("5"));
            assert_eq!(chart.indicators().next().unwrap().1.values().len(), 17);
            assert!(chart.redo());
            assert_eq!(chart.study_ids, [host]);
        }
    }

    /// A pane watermark is host state: undoing and redoing a pane edit leaves the watermarks
    /// the host set since, and does not bring back or drop earlier ones.
    #[test]
    fn pane_edits_in_history_leave_host_watermarks_alone() {
        use crate::widget::{Watermark, WatermarkLine};
        let mut chart = chart(&[100.0], &[110.0]);
        let pane = chart.add_pane();
        let text = |chart: &Chart| {
            chart.pane_layout.panes[1]
                .watermark
                .as_ref()
                .map(|watermark| watermark.lines[0].text.clone())
        };
        let mark = |text: &str| {
            Watermark::default().with_line(WatermarkLine::new(text, 10.0, Color32::RED))
        };
        assert!(chart.set_pane_watermark(pane, Some(mark("before"))));
        chart.user_action(|chart| assert!(chart.set_pane_height(pane, 200.0)));
        assert!(chart.set_pane_watermark(pane, Some(mark("after"))));
        assert!(chart.undo());
        assert_eq!(text(&chart).as_deref(), Some("after"));
        assert!(chart.set_pane_watermark(pane, None));
        assert!(chart.redo());
        assert_eq!(text(&chart), None);
    }

    #[test]
    fn interleaved_interval_type_and_settings_follow_action_order() {
        let mut chart = Chart::new(BarData::new());
        chart.set_timeframe(Timeframe::Min1);
        let original = chart.config.clone();
        chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
        chart.user_action(|chart| {
            chart.config_mut().background_color = Color32::RED;
            chart.price_scale_mut().options_mut().invert_scale = true;
            chart.chart_options.time_scale.timezone =
                crate::scales::TimezoneMode::Timezone("+05:45".parse().unwrap());
        });
        chart.user_action(|chart| chart.set_timeframe(Timeframe::Hour1));
        chart.user_action(|chart| chart.set_chart_type(ChartType::Line));
        chart.user_action(|chart| chart.config_mut().show_volume = !original.show_volume);
        for redo in [false, true, false] {
            let expected = [
                (
                    Timeframe::Hour1,
                    ChartType::Line,
                    true,
                    original.show_volume,
                ),
                (
                    Timeframe::Hour1,
                    ChartType::Candles,
                    true,
                    original.show_volume,
                ),
                (
                    Timeframe::Min15,
                    ChartType::Candles,
                    true,
                    original.show_volume,
                ),
                (
                    Timeframe::Min15,
                    ChartType::Candles,
                    false,
                    original.show_volume,
                ),
                (
                    Timeframe::Min1,
                    ChartType::Candles,
                    false,
                    original.show_volume,
                ),
            ];
            if redo {
                for (tf, kind, red, volume) in [
                    (
                        Timeframe::Min15,
                        ChartType::Candles,
                        false,
                        original.show_volume,
                    ),
                    (
                        Timeframe::Min15,
                        ChartType::Candles,
                        true,
                        original.show_volume,
                    ),
                    (
                        Timeframe::Hour1,
                        ChartType::Candles,
                        true,
                        original.show_volume,
                    ),
                    (
                        Timeframe::Hour1,
                        ChartType::Line,
                        true,
                        original.show_volume,
                    ),
                    (
                        Timeframe::Hour1,
                        ChartType::Line,
                        true,
                        !original.show_volume,
                    ),
                ] {
                    assert!(chart.redo());
                    assert_eq!(chart.timeframe(), Some(tf));
                    assert_eq!(chart.chart_type(), kind);
                    assert_eq!(chart.config.background_color == Color32::RED, red);
                    assert_eq!(chart.config.show_volume, volume);
                }
            } else {
                for (tf, kind, red, volume) in expected {
                    assert!(chart.undo());
                    assert_eq!(chart.timeframe(), Some(tf));
                    assert_eq!(chart.chart_type(), kind);
                    assert_eq!(chart.config.background_color == Color32::RED, red);
                    assert_eq!(chart.config.show_volume, volume);
                    assert_eq!(chart.state.price_scale().options().invert_scale, red);
                    assert_eq!(
                        chart.chart_options.time_scale.timezone
                            == crate::scales::TimezoneMode::Timezone("+05:45".parse().unwrap()),
                        red
                    );
                }
                assert!(!chart.can_undo());
            }
        }
    }

    #[test]
    fn display_options_restore_applied_spacing_but_keep_pan_for_timezone_edits() {
        let mut chart = chart(&[10.0], &[20.0]);
        chart.apply_synced_time_scale(9.0, -7.0);
        let edit_options = |chart: &mut Chart, spacing: Option<f32>| {
            let mut options = chart.chart_options().clone();
            if let Some(spacing) = spacing {
                options.time_scale.bar_spacing = spacing;
            }
            options.time_scale.timezone =
                crate::scales::TimezoneMode::Timezone("+05:45".parse().unwrap());
            let before = std::mem::replace(chart, Chart::new(BarData::new()));
            *chart = before.with_chart_options(options);
        };
        chart.user_action(|chart| edit_options(chart, Some(12.0)));
        assert_eq!(chart.get_time_scale_state().0, 12.0);
        assert!(chart.undo());
        assert_eq!(chart.get_time_scale_state().0, 9.0);
        assert!(chart.redo());
        assert_eq!(chart.get_time_scale_state().0, 12.0);
        // A display-only timezone edit uses the same builder but preserves the live view.
        chart.chart_options.time_scale.timezone = crate::scales::TimezoneMode::Utc;
        chart.user_action(|chart| edit_options(chart, None));
        chart.apply_synced_time_scale(15.0, -11.0);
        assert!(chart.undo());
        assert_eq!(chart.get_time_scale_state(), (15.0, -11.0));
        assert!(chart.redo());
        assert_eq!(chart.get_time_scale_state(), (15.0, -11.0));
    }

    /// Undo and redo restore what the user edited and leave the colours that follow the theme on
    /// the active one: the grid hidden under the dark theme comes back under the light theme on
    /// its white background with its light lines, and axis text set to blue before the switch
    /// comes back blue.
    #[test]
    fn undo_after_a_theme_change_keeps_the_active_theme_colours() {
        use crate::theme::{Theme, apply_to_egui};
        use crate::widget::test_frames::frame;
        const LIGHT_GRID: Color32 = Color32::from_rgb(229, 229, 229);
        for edited in [false, true] {
            let ctx = egui::Context::default();
            apply_to_egui(&ctx, &Theme::dark());
            let mut chart = chart(&[10.0], &[20.0]);
            frame(&ctx, &mut chart, 0.0, vec![]);
            assert_eq!(chart.config().background_color, Color32::BLACK);
            if edited {
                chart.user_action(|chart| chart.config_mut().text_color = Color32::BLUE);
            }
            chart.user_action(|chart| chart.config_mut().show_grid = false);
            apply_to_egui(&ctx, &Theme::light());
            frame(&ctx, &mut chart, 1.0, vec![]);
            let text = if edited {
                Color32::BLUE
            } else {
                Color32::BLACK
            };
            for (redo, grid) in [(false, true), (true, false)] {
                assert!(if redo { chart.redo() } else { chart.undo() });
                let config = chart.config();
                assert_eq!(config.show_grid, grid, "edited {edited}, redo {redo}");
                assert_eq!(config.background_color, Color32::WHITE);
                assert_eq!(config.grid_color, LIGHT_GRID);
                assert_eq!(config.text_color, text);
            }
            if edited {
                // The colour edit is undone to the colour the text has under the active theme.
                assert!(chart.undo());
                assert!(chart.undo());
                assert_eq!(chart.config().text_color, Color32::BLACK);
                assert_eq!(chart.config().background_color, Color32::WHITE);
            }
        }
    }

    #[test]
    #[cfg(feature = "drawings")]
    fn host_updates_and_unchanged_actions_do_not_enter_or_clear_history() {
        let mut chart = Chart::new(BarData::new());
        chart.set_timeframe(Timeframe::Min1);
        chart.config_mut().show_grid = false;
        let host = chart.add_indicator(Box::new(SMA::new(3)));
        // As restored from settings saved without an editing permission.
        let study = chart.indicator_mut(host).unwrap();
        let mut legacy = study.settings();
        legacy.user_edit_enabled = None;
        study.apply_settings(&[], legacy).unwrap();
        chart
            .drawings_mut()
            .add_synced_drawing(host_line())
            .unwrap();
        assert!(!chart.can_undo());
        chart.user_action(|chart| {
            chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
            chart.add_indicator(Box::new(RSI::new(14)));
        });
        assert!(chart.undo());
        assert!(!chart.can_undo(), "nested edits are one user action");
        assert_eq!(chart.study_ids, [host]);
        assert!(!chart.config.show_grid);
        chart.user_action(|chart| {
            assert!(
                !chart.undo(),
                "an open action cannot consume completed history"
            );
            chart.set_timeframe(Timeframe::Min1);
            let study = chart.indicator_mut(host).unwrap();
            let unchanged = study.settings();
            study.apply_settings(&[], unchanged).unwrap();
            study.set_overlay(true);
            chart.set_indicator_scale(host, crate::studies::StudyScale::Main);
            chart
                .set_indicator_source(
                    host,
                    crate::studies::StudySource::Price(crate::model::PriceSource::Close),
                )
                .unwrap();
        });
        chart.set_data(SeriesId::MAIN, vec![]);
        chart.set_chart_type(ChartType::Area);
        assert!(!chart.can_undo());
        assert!(chart.can_redo(), "host and unchanged edits retain redo");
        assert!(chart.redo());
        assert_eq!(chart.chart_type(), ChartType::Area);
        assert_eq!(chart.timeframe(), Some(Timeframe::Min15));
        assert!(chart.undo());
        chart.user_action(|chart| chart.config_mut().show_volume = false);
        assert!(
            !chart.can_redo(),
            "a new user edit clears cross-domain redo"
        );
    }

    #[test]
    #[cfg(feature = "drawings")]
    fn drawing_snapshots_keep_host_loads_sync_events_and_prepended_coordinates() {
        let mut chart = chart(&[10.0, 11.0], &[20.0, 21.0]);
        chart.user_action(|chart| {
            let mut drawing = Drawing::new(0, DrawingToolType::HorizontalLine);
            drawing.chart_points = vec![ChartPoint::new(1.0, 15.0)];
            chart.drawings_mut().add_synced_drawing(drawing).unwrap();
        });
        chart.user_action(|chart| chart.drawings_mut().clear_all());
        let mut host = host_line();
        host.stored_id = Some("host".into());
        chart.drawings_mut().add_synced_drawing(host).unwrap();
        chart.drawings.pending_sync.lock().unwrap().clear();
        // Prepending real bars remaps commands on both stacks, as it does live drawings.
        let prepend = |chart: &mut Chart, count| {
            let mut bars = chart.bars(SeriesId::MAIN).to_vec();
            let first = bars[0].clone();
            for days in 1..=count {
                let mut older = first.clone();
                older.time -= chrono::Duration::days(days);
                bars.push(older);
            }
            chart.set_data(SeriesId::MAIN, bars);
        };
        prepend(&mut chart, 3);
        assert!(chart.undo());
        assert_eq!(chart.drawings.drawings.len(), 2);
        assert_eq!(chart.drawings.drawings[0].chart_points[0].bar_idx, 4.0);
        assert!(matches!(
            chart.drawings.pending_sync.lock().unwrap().as_slice(),
            [DrawingSyncAction::SaveDrawing(_)]
        ));
        assert!(chart.undo());
        assert_eq!(chart.drawings.drawings.len(), 1);
        assert_eq!(
            chart.drawings.drawings[0].stored_id.as_deref(),
            Some("host")
        );
        prepend(&mut chart, 2);
        assert!(chart.redo());
        assert_eq!(
            chart.drawings.drawings.last().unwrap().chart_points[0].bar_idx,
            6.0
        );
        assert!(chart.redo());
        assert_eq!(chart.drawings.drawings.len(), 1);
        assert_eq!(
            chart.drawings.drawings[0].stored_id.as_deref(),
            Some("host")
        );
    }

    #[test]
    #[cfg(feature = "drawings")]
    fn command_z_y_and_shift_z_share_the_chart_history_on_both_platforms() {
        for mac in [false, true] {
            let ctx = Context::default();
            ctx.set_os(if mac {
                egui::os::OperatingSystem::Mac
            } else {
                egui::os::OperatingSystem::Nix
            });
            let command = Modifiers {
                command: true,
                mac_cmd: mac,
                ctrl: !mac,
                ..Modifiers::NONE
            };
            let mut chart = Chart::new(BarData::new());
            chart.user_action(|chart| {
                chart
                    .drawings_mut()
                    .add_synced_drawing(host_line())
                    .unwrap()
            });
            let id = chart.user_action(|chart| chart.add_indicator(Box::new(RSI::new(14))));
            for (key, shift, studies, drawings) in [
                (Key::Z, false, 0, 1),
                (Key::Y, false, 1, 1),
                (Key::Z, false, 0, 1),
                (Key::Z, true, 1, 1),
                (Key::Z, false, 0, 1),
                (Key::Z, false, 0, 0),
                (Key::Y, false, 0, 1),
                (Key::Y, false, 1, 1),
            ] {
                let modifiers = Modifiers { shift, ..command };
                ctx.run_ui(
                    RawInput {
                        events: vec![
                            Event::ModifiersChanged(modifiers),
                            Event::Key {
                                key,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers,
                            },
                        ],
                        ..RawInput::default()
                    },
                    |ui| chart.dispatch_shortcuts(ui.ctx()),
                )
                .drop_without_applying_deltas();
                assert_eq!(
                    chart.indicators().count(),
                    studies,
                    "mac {mac}, {key:?}, shift {shift}"
                );
                assert_eq!(chart.drawings().drawings.len(), drawings);
                if studies == 1 {
                    assert_eq!(chart.indicators().next().unwrap().0, id);
                }
            }
        }
    }

    /// Undo and the keys that edit drawings wait for a drawing drag to end, and the release
    /// records the drag as one step: a line added at 15.0 and dragged 20 px down, with a key
    /// pressed before the release, goes back to 15.0 on the first undo and leaves the chart on
    /// the second. A tool chosen before the release, or a release while the chart is not shown,
    /// does not keep the drag open after it.
    #[test]
    #[cfg(feature = "drawings")]
    fn undo_and_drawing_edits_wait_for_a_drawing_drag_to_end() {
        use crate::widget::test_frames::frame;
        let press = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let prices = |chart: &Chart| -> Vec<f64> {
            let drawings = &chart.drawings().drawings;
            drawings
                .iter()
                .flat_map(|drawing| &drawing.chart_points)
                .map(|point| point.price)
                .collect()
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        for (during, shown, after) in [
            (vec![press(Key::Z, command)], true, vec![]),
            (vec![press(Key::Delete, Modifiers::NONE)], true, vec![]),
            (vec![press(Key::ArrowDown, Modifiers::NONE)], true, vec![]),
            (
                vec![press(Key::T, Modifiers::ALT)],
                true,
                vec![press(Key::Escape, Modifiers::NONE)],
            ),
            (vec![], false, vec![]),
        ] {
            let fed = format!("{during:?}, release shown: {shown}");
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart.user_action(|chart| {
                let mut line = host_line();
                line.chart_points = vec![ChartPoint::new(30.0, 15.0), ChartPoint::new(60.0, 15.0)];
                chart.drawings_mut().add_synced_drawing(line).unwrap();
            });
            frame(&ctx, &mut chart, 0.1, vec![]);
            let start = egui::pos2(
                chart.get_chart_mapping().idx_to_x(45),
                chart.last_price_map.price_to_y(15.0),
            );
            let end = start + egui::vec2(0.0, 20.0);
            for (step, events) in [
                vec![Event::PointerMoved(start), button(start, true)],
                vec![Event::PointerMoved(end)],
                during,
            ]
            .into_iter()
            .enumerate()
            {
                frame(&ctx, &mut chart, 0.2 + step as f64 * 0.1, events);
            }
            assert!(
                !chart.undo(),
                "{fed}: a toolbar button follows the same rule"
            );
            if shown {
                frame(&ctx, &mut chart, 0.5, vec![button(end, false)]);
            } else {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        time: Some(0.5),
                        events: vec![button(end, false)],
                        ..Default::default()
                    },
                    |_| {},
                )
                .drop_without_applying_deltas();
            }
            frame(&ctx, &mut chart, 0.6, after);
            assert!(
                chart.drawings().dragging_handle().is_none(),
                "{fed}: the release ended the drag"
            );
            let moved = prices(&chart);
            assert_eq!(moved.len(), 2, "{fed}: the line is still on the chart");
            assert!(moved.iter().all(|price| *price < 15.0), "{fed}: {moved:?}");
            assert!(chart.undo(), "{fed}");
            assert_eq!(prices(&chart), [15.0, 15.0], "{fed}");
            assert!(chart.undo(), "{fed}");
            assert!(prices(&chart).is_empty(), "{fed}: {:?}", prices(&chart));
            assert!(!chart.can_undo(), "{fed}");
            assert!(chart.redo(), "{fed}");
            assert_eq!(prices(&chart), [15.0, 15.0], "{fed}");
            assert!(chart.redo(), "{fed}");
            assert_eq!(prices(&chart), moved, "{fed}");
            assert!(!chart.can_redo(), "{fed}");
        }
    }

    #[test]
    fn consecutive_undos_wait_for_host_supplied_interval_bars() {
        use crate::widget::test_frames::frame;

        let ctx = egui::Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        let last = chart.bars(SeriesId::MAIN).last().unwrap().time;
        let minute_bars: Vec<_> = chart
            .bars(SeriesId::MAIN)
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, mut bar)| {
                bar.time = last - chrono::Duration::minutes((99 - i) as i64);
                bar
            })
            .collect();
        chart.set_timeframe(Timeframe::Min1);
        chart.set_data(SeriesId::MAIN, minute_bars.clone());
        for i in 0..4 {
            frame(&ctx, &mut chart, f64::from(i) * 0.02, vec![]);
        }
        chart.apply_synced_time_scale(8.0, -30.0);
        let before = chart.get_time_scale_state();
        chart.user_action(|chart| chart.apply_synced_time_scale(9.0, -45.0));
        chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
        let mut interval_bars = minute_bars.clone();
        for (i, bar) in interval_bars.iter_mut().enumerate() {
            bar.time = last - chrono::Duration::minutes((99 - i) as i64 * 15);
        }
        chart.set_data(SeriesId::MAIN, interval_bars);
        chart.apply_synced_time_scale(4.0, 0.5);
        for i in 4..8 {
            frame(&ctx, &mut chart, f64::from(i) * 0.02, vec![]);
        }

        assert!(chart.undo());
        assert!(chart.undo());
        // A host without a feed can render several frames before delivering the old interval.
        for i in 8..12 {
            frame(&ctx, &mut chart, f64::from(i) * 0.02, vec![]);
        }
        chart.set_data(SeriesId::MAIN, minute_bars);
        for i in 12..16 {
            frame(&ctx, &mut chart, f64::from(i) * 0.02, vec![]);
        }
        assert_eq!(chart.timeframe(), Some(Timeframe::Min1));
        assert_eq!(chart.get_time_scale_state(), before);
    }

    #[test]
    fn pointer_navigation_ends_a_waiting_view_restoration() {
        use crate::widget::test_frames::frame;
        use egui::{Event, Modifiers, PointerButton};

        for drag in [true, false] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            chart.chart_options.kinetic_scroll.mouse = false;
            chart.set_timeframe(Timeframe::Min1);
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart.apply_synced_time_scale(8.0, -30.0);
            frame(&ctx, &mut chart, 0.02, vec![]);
            frame(&ctx, &mut chart, 0.04, vec![]);
            chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
            chart.apply_synced_time_scale(4.0, 0.5);
            assert!(chart.undo());
            let start = chart.get_rendered_price_rect().center();
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(&ctx, &mut chart, 0.06, vec![Event::PointerMoved(start)]);
            let expected = if drag {
                frame(&ctx, &mut chart, 0.08, vec![button(start, true)]);
                for i in 1..=2 {
                    frame(
                        &ctx,
                        &mut chart,
                        0.08 + f64::from(i) * 0.02,
                        vec![Event::PointerMoved(
                            start + egui::vec2(14.0 * i as f32, 0.0),
                        )],
                    );
                }
                (8.0, -30.0 - 42.0 / 8.0)
            } else {
                frame(
                    &ctx,
                    &mut chart,
                    0.08,
                    vec![Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, 120.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    }],
                );
                let view = chart.get_time_scale_state();
                assert_ne!(view.0, 8.0);
                view
            };
            let bars = chart.bars(SeriesId::MAIN).to_vec();
            chart.set_data(SeriesId::MAIN, bars);
            let end = start + egui::vec2(42.0, 0.0);
            frame(
                &ctx,
                &mut chart,
                0.14,
                if drag {
                    vec![Event::PointerMoved(end)]
                } else {
                    vec![]
                },
            );
            frame(&ctx, &mut chart, 0.16, vec![]);
            frame(
                &ctx,
                &mut chart,
                0.18,
                if drag {
                    vec![button(end, false)]
                } else {
                    vec![]
                },
            );
            frame(&ctx, &mut chart, 0.20, vec![]);
            assert_eq!(chart.get_time_scale_state(), expected, "drag: {drag}");
        }
    }

    /// A view requested after undo wins over the waiting interval view, whichever arrives
    /// first: the request or the restored interval's bars.
    #[test]
    fn view_requests_end_a_waiting_view_restoration() {
        use crate::widget::test_frames::frame;

        type Request = fn(&mut Chart) -> bool;
        enum Expected {
            Centre(f32),
            Left(f32),
            Bars(usize),
            Tracking,
            View((f32, f32)),
            Range(crate::model::LogicalRange),
            Spacing(f32),
        }
        let rows: [(&str, Request); 9] = [
            ("scroll_to_time", |chart| {
                chart.scroll_to_time(chart.bars(SeriesId::MAIN)[50].time);
                true
            }),
            ("go_to_local_time", |chart| {
                chart.go_to_local_time(chrono::NaiveDate::from_ymd_opt(2024, 1, 3).unwrap(), None);
                true
            }),
            ("set_start_idx", |chart| {
                chart.set_start_idx(10);
                true
            }),
            ("set_visible_bars", |chart| {
                chart.set_visible_bars(20);
                true
            }),
            ("enable_tracking_mode", |chart| {
                chart.enable_tracking_mode();
                true
            }),
            ("set_right_margin", |chart| {
                chart.set_right_margin(12.0);
                true
            }),
            ("set_chart_options", |chart| {
                let mut options = chart.chart_options().clone();
                options.time_scale.bar_spacing = 20.0;
                chart.set_chart_options(options);
                true
            }),
            ("zoom_back", Chart::zoom_back),
            ("execute_box_zoom", |chart| {
                let rect = chart.get_rendered_price_rect();
                chart.execute_box_zoom(
                    rect.min + egui::vec2(150.0, 60.0),
                    rect.min + egui::vec2(450.0, 300.0),
                    rect,
                    rect.width(),
                )
            }),
        ];
        let mut failed = Vec::new();
        for (name, request) in rows {
            for bars_first in [false, true] {
                let ctx = egui::Context::default();
                let mut chart = chart(&[10.0], &[20.0]);
                chart.set_timeframe(Timeframe::Min1);
                frame(&ctx, &mut chart, 0.0, vec![]);
                let pre_zoom = chart.get_time_scale_state();
                let rect = chart.get_rendered_price_rect();
                assert!(chart.execute_box_zoom(
                    rect.min + egui::vec2(100.0, 50.0),
                    rect.min + egui::vec2(300.0, 250.0),
                    rect,
                    rect.width(),
                ));
                chart.apply_synced_time_scale(8.0, -30.0);
                frame(&ctx, &mut chart, 0.02, vec![]);
                frame(&ctx, &mut chart, 0.04, vec![]);
                chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
                chart.apply_synced_time_scale(4.0, 0.5);
                assert!(chart.undo());
                assert_ne!(pre_zoom, (8.0, -30.0));
                let bars = chart.bars(SeriesId::MAIN).to_vec();
                if bars_first {
                    chart.set_data(SeriesId::MAIN, bars.clone());
                }
                assert!(request(&mut chart), "{name}, bars first: {bars_first}");
                let expected = match name {
                    // Bar 50 is 2024-01-03 22:13:20 UTC, the first bar of that day.
                    "scroll_to_time" | "go_to_local_time" => Expected::Centre(50.0),
                    "set_start_idx" => Expected::Left(10.0),
                    "set_visible_bars" => Expected::Bars(20),
                    "enable_tracking_mode" => Expected::Tracking,
                    "set_right_margin" => Expected::View((8.0, 12.0)),
                    "set_chart_options" => Expected::Spacing(20.0),
                    "zoom_back" => Expected::View(pre_zoom),
                    "execute_box_zoom" => Expected::Range(chart.visible_logical_range().unwrap()),
                    _ => unreachable!(),
                };
                let matches = |chart: &Chart| {
                    let range = chart.visible_logical_range().unwrap();
                    match expected {
                        Expected::Centre(index) => {
                            ((range.left + range.right) / 2.0 - index).abs() < 0.01
                        }
                        Expected::Left(index) => (range.left - index).abs() < 0.01,
                        Expected::Bars(count) => {
                            chart.state.time_scale().visible_candles() == count
                        }
                        Expected::Tracking => {
                            chart.is_tracking_mode_active()
                                && chart.get_time_scale_state() == (8.0, 2.5)
                        }
                        Expected::View(view) => chart.get_time_scale_state() == view,
                        Expected::Range(expected) => {
                            (range.left - expected.left).abs() < 0.01
                                && (range.right - expected.right).abs() < 0.01
                        }
                        Expected::Spacing(spacing) => chart.get_time_scale_state().0 == spacing,
                    }
                };
                frame(&ctx, &mut chart, 0.06, vec![]);
                frame(&ctx, &mut chart, 0.08, vec![]);
                if !bars_first {
                    if !matches(&chart) {
                        failed.push(format!(
                            "{name}, bars first: {bars_first}: {:?}, before the bars",
                            chart.get_time_scale_state()
                        ));
                    }
                    chart.set_data(SeriesId::MAIN, bars);
                }
                for i in 5..=8 {
                    frame(&ctx, &mut chart, f64::from(i) * 0.02, vec![]);
                }
                if !matches(&chart) {
                    failed.push(format!(
                        "{name}, bars first: {bars_first}: {:?}",
                        chart.get_time_scale_state()
                    ));
                }
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn undoing_an_interval_change_restores_the_view() {
        let mut chart = chart(&[10.0], &[20.0]);
        let bars = chart.bars(SeriesId::MAIN)[..50].to_vec();
        chart.set_data(SeriesId::MAIN, bars);
        chart.set_timeframe(Timeframe::Min1);
        chart.apply_synced_time_scale(8.0, -30.0);
        chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
        // The new interval's history fits after the action has ended.
        chart.apply_synced_time_scale(4.0, 0.5);
        assert!(chart.undo());
        assert_eq!(chart.timeframe(), Some(Timeframe::Min1));
        assert_eq!(chart.get_time_scale_state(), (8.0, -30.0));
        assert!(chart.redo());
        assert_eq!(chart.timeframe(), Some(Timeframe::Min15));
        assert_eq!(chart.get_time_scale_state(), (4.0, 0.5));

        chart.set_timeframe(Timeframe::Min1);
        chart.enable_tracking_mode();
        let view = chart.get_time_scale_state();
        chart.user_action(|chart| chart.set_timeframe(Timeframe::Min15));
        assert!(chart.undo());
        assert_eq!(chart.timeframe(), Some(Timeframe::Min1));
        assert_eq!(chart.get_time_scale_state(), view);
        assert!(chart.is_tracking_mode_active());
        assert!(chart.redo());
        assert!(chart.is_tracking_mode_active());
    }

    #[test]
    fn symbol_navigation_restores_the_view_after_later_feed_updates() {
        let mut chart = chart(&[10.0, 11.0], &[20.0, 21.0]);
        chart.set_symbol("AAA");
        chart.apply_synced_time_scale(8.0, -30.0);
        let before = chart.get_time_scale_state();
        chart.user_action(|chart| chart.set_symbol("BBB"));
        assert_eq!(chart.get_time_scale_state(), before);
        // Feed completion and navigation happen after the symbol action was recorded.
        chart.apply_synced_time_scale(7.0, -100.0);
        let after = chart.get_time_scale_state();
        assert!(chart.undo());
        assert_eq!(chart.symbol(), "AAA");
        assert_eq!(chart.get_time_scale_state(), before);
        assert!(chart.redo());
        assert_eq!(chart.symbol(), "BBB");
        assert_eq!(chart.get_time_scale_state(), after);
    }

    /// A user's symbol navigation and comparison edits undo and redo in order, each step finding
    /// the drawings, series, scales and symbol it was recorded against, and a removed comparison
    /// coming back with its price formatter and bar limit.
    #[test]
    #[cfg(feature = "drawings")]
    fn symbol_navigation_and_comparison_edits_undo_and_redo_in_order() {
        use crate::model::SeriesScale;
        use crate::scales::PriceScaleMode;
        let mut chart = chart(&[10.0, 11.0], &[20.0, 21.0]);
        chart.set_symbol("AAA");
        let draw = |chart: &mut Chart| {
            chart.user_action(|chart| {
                chart
                    .drawings_mut()
                    .add_synced_drawing(host_line())
                    .unwrap()
            })
        };
        draw(&mut chart);
        chart.user_action(|chart| chart.set_symbol("BBB"));
        assert!(chart.drawings().drawings.is_empty());
        let bars = chart.bars(SeriesId::MAIN).to_vec();
        let mode = chart.state.price_scale().options().mode;
        let limit = std::num::NonZeroUsize::new(1000);
        let comparison = chart.user_action(|chart| {
            let id = chart.add_comparison("CCC", Color32::GOLD);
            chart.set_data(id, bars.clone());
            chart.set_bar_limit(id, limit);
            assert!(chart.set_series_formatter(
                id,
                Some(std::sync::Arc::new(crate::scales::CurrencyFormatter::usd())),
            ));
            id
        });
        chart.user_action(|chart| {
            chart.set_series_visible(comparison, false);
            chart.set_series_scale(comparison, SeriesScale::Left);
        });
        chart.user_action(|chart| {
            chart.remove_series(comparison);
        });
        draw(&mut chart);

        let series_events = |chart: &mut Chart| {
            chart
                .drain_events()
                .filter(|event| {
                    matches!(
                        event,
                        ChartEvent::SeriesAdded(_) | ChartEvent::SeriesRemoved(_)
                    )
                })
                .collect::<Vec<_>>()
        };
        // Undo reverses removal then addition; redo follows the original edits.
        let added_then_removed = [
            ChartEvent::SeriesAdded(comparison),
            ChartEvent::SeriesRemoved(comparison),
        ];
        assert_eq!(series_events(&mut chart), added_then_removed);

        let comparison_state = |chart: &Chart| {
            (
                chart.series_scale(comparison),
                chart.is_series_visible(comparison),
                chart.bars(comparison).len(),
                chart.bar_limit(comparison),
                chart
                    .series_label_formatter(comparison, PriceScaleMode::Normal)
                    .is_some(),
            )
        };
        let absent = (None, false, 0, None, false);
        let undo = |chart: &mut Chart| assert!(chart.undo());
        undo(&mut chart);
        assert_eq!(
            (chart.symbol(), chart.drawings().drawings.len()),
            ("BBB", 0)
        );
        undo(&mut chart);
        assert_eq!(
            comparison_state(&chart),
            (Some(SeriesScale::Left), false, bars.len(), limit, true)
        );
        undo(&mut chart);
        assert_eq!(
            comparison_state(&chart),
            (Some(SeriesScale::Right), true, bars.len(), limit, true)
        );
        assert_eq!(
            chart.state.price_scale().options().mode,
            PriceScaleMode::Percentage
        );
        undo(&mut chart);
        assert_eq!(chart.series().count(), 0);
        assert_eq!(comparison_state(&chart), absent);
        assert_eq!(chart.state.price_scale().options().mode, mode);
        undo(&mut chart);
        assert_eq!(
            (chart.symbol(), chart.drawings().drawings.len()),
            ("AAA", 1)
        );
        undo(&mut chart);
        assert!(chart.drawings().drawings.is_empty());
        assert!(!chart.can_undo());

        assert_eq!(series_events(&mut chart), added_then_removed);
        assert!(chart.redo());
        assert_eq!(
            (chart.symbol(), chart.drawings().drawings.len()),
            ("AAA", 1)
        );
        assert!(chart.redo());
        assert_eq!(
            (chart.symbol(), chart.drawings().drawings.len()),
            ("BBB", 0)
        );
        assert!(chart.redo());
        assert_eq!(
            comparison_state(&chart),
            (Some(SeriesScale::Right), true, bars.len(), limit, true)
        );
        assert!(chart.redo());
        assert_eq!(
            comparison_state(&chart),
            (Some(SeriesScale::Left), false, bars.len(), limit, true)
        );
        assert!(chart.redo());
        assert_eq!(chart.series().count(), 0);
        assert_eq!(comparison_state(&chart), absent);
        assert!(chart.redo());
        assert_eq!(
            (chart.symbol(), chart.drawings().drawings.len()),
            ("BBB", 1)
        );
        assert!(!chart.can_redo());
        assert_eq!(series_events(&mut chart), added_then_removed);
    }

    #[test]
    fn series_alert_styles_stay_distinct_through_undo_and_snapshot() {
        let mut chart = chart(&[1.0], &[2.0]);
        let other = chart.add_series(crate::widget::series::SeriesOptions::default());
        let main_alerts = SeriesAlerts {
            visible: false,
            labels: false,
            color: Some(Color32::RED),
        };
        let other_alerts = SeriesAlerts {
            color: Some(Color32::BLUE),
            ..SeriesAlerts::default()
        };
        chart.user_action(|chart| {
            let mut settings = chart.series_settings();
            settings.alerts = main_alerts;
            chart.apply_series_settings(&settings);
            chart.series_style_mut(other).unwrap().alerts = other_alerts;
        });
        assert_eq!(chart.series_settings().alerts, main_alerts);
        assert_eq!(chart.series_style(other).unwrap().alerts, other_alerts);
        #[cfg(feature = "ui")]
        {
            let mut restored = super::super::Chart::new(BarData::default());
            restored
                .restore(&chart.snapshot().unwrap())
                .expect("snapshot restores");
            assert_eq!(restored.series_settings().alerts, main_alerts);
        }
        assert!(chart.undo());
        assert_eq!(chart.series_settings().alerts, SeriesAlerts::default());
        assert_eq!(
            chart.series_style(other).unwrap().alerts,
            SeriesAlerts::default()
        );
        assert!(chart.redo());
        assert_eq!(chart.series_settings().alerts, main_alerts);
        assert_eq!(chart.series_style(other).unwrap().alerts, other_alerts);
    }

    /// Undo and redo take the futures data choices of the chart settings with the hours of the
    /// same edit, and an edit of one futures choice alone is one step that the host is told of.
    /// A new chart holds back adjustment off, settlement as close on and regular hours.
    #[test]
    fn futures_data_choices_undo_and_redo_with_their_settings_edit() {
        use crate::widget::settings::ChartSettingsState;
        /// Back adjustment, settlement as close, extended hours and overnight hours.
        type Choices = (bool, bool, bool, bool);
        let read = |chart: &Chart| -> Choices {
            let settings = ChartSettingsState::from_chart(chart);
            (
                settings.back_adjust_futures,
                settings.settlement_as_close,
                chart.extended_hours(),
                chart.overnight_hours(),
            )
        };
        let new_chart: Choices = (false, true, false, false);
        let rows: [(&str, Choices); 4] = [
            ("back adjustment alone", (true, true, false, false)),
            ("settlement as close alone", (false, false, false, false)),
            ("both with extended hours", (true, false, true, false)),
            (
                "settlement as close with overnight hours",
                (false, false, true, true),
            ),
        ];
        for (name, edited) in rows {
            let mut chart = chart(&[100.0], &[110.0]);
            assert_eq!(read(&chart), new_chart, "{name}: new chart");
            let mut settings = ChartSettingsState::from_chart(&chart);
            settings.back_adjust_futures = edited.0;
            settings.settlement_as_close = edited.1;
            settings.extended_hours = Some(edited.2);
            settings.overnight_hours = Some(edited.3);
            chart.user_action(|chart| settings.apply_to_chart(chart).unwrap());
            assert_eq!(read(&chart), edited, "{name}: applied");
            assert!(chart.undo(), "{name}: undo");
            assert_eq!(read(&chart), new_chart, "{name}: undone");
            assert!(chart.take_history_changed(), "{name}: undo tells the host");
            assert!(!chart.can_undo(), "{name}: one step");
            assert!(chart.redo(), "{name}: redo");
            assert_eq!(read(&chart), edited, "{name}: redone");
            assert!(chart.take_history_changed(), "{name}: redo tells the host");
        }
    }

    /// A series the host adds after an action, outside history, is no part of it: undoing and
    /// redoing that action leave it in the chart after the action's series, with the options the
    /// host gave it and no series events, while the series the action added or removed still
    /// leave and come back.
    #[test]
    fn undo_keeps_series_added_outside_history() {
        use crate::widget::series::SeriesOptions;
        use crate::widget::settings::ChartSettingsState;
        /// Makes the action's change and returns the added series it leaves.
        type Change = fn(&mut Chart, SeriesId) -> Vec<SeriesId>;
        let rows: [(&str, Change); 6] = [
            ("settings with a price line colour", |chart, earlier| {
                let mut settings = ChartSettingsState::from_chart(chart);
                settings.chart_basic_styles.background_color = Color32::from_rgb(1, 2, 3);
                settings.scales_and_lines.symbol_price_color = Some(Color32::GOLD);
                settings.apply_to_chart(chart).unwrap();
                vec![earlier]
            }),
            ("main series alerts", |chart, earlier| {
                let mut settings = chart.series_settings();
                settings.alerts.color = Some(Color32::RED);
                chart.apply_series_settings(&settings);
                vec![earlier]
            }),
            ("main series scale", |chart, earlier| {
                assert!(chart.set_series_scale(SeriesId::MAIN, SeriesScale::Left));
                vec![earlier]
            }),
            ("edit of an added series", |chart, earlier| {
                assert!(chart.set_series_visible(earlier, false));
                vec![earlier]
            }),
            ("an added series", |chart, earlier| {
                vec![earlier, chart.add_series(SeriesOptions::default())]
            }),
            ("a removed series", |chart, earlier| {
                assert!(chart.remove_series(earlier));
                vec![]
            }),
        ];
        for (name, action) in rows {
            let mut chart = chart(&[1.0], &[2.0]);
            let earlier = chart.add_series(SeriesOptions::default());
            let after = chart.user_action(|chart| action(chart, earlier));
            let host = chart.add_series(SeriesOptions::default());
            chart.set_series_visible(host, false);
            chart.drain_events().for_each(drop);
            let order = |chart: &Chart| chart.series().map(|(id, _)| id).collect::<Vec<_>>();
            let events = |chart: &mut Chart| {
                chart
                    .drain_events()
                    .filter(|event| {
                        matches!(
                            event,
                            ChartEvent::SeriesAdded(_) | ChartEvent::SeriesRemoved(_)
                        )
                    })
                    .collect::<Vec<_>>()
            };
            // Undo goes from the series the action left to the one it found, and redo back.
            let added = after.iter().copied().filter(|id| *id != earlier);
            let removed = (!after.contains(&earlier)).then_some(earlier);
            let undone: Vec<_> = added
                .clone()
                .map(ChartEvent::SeriesRemoved)
                .chain(removed.map(ChartEvent::SeriesAdded))
                .collect();
            let redone: Vec<_> = removed
                .map(ChartEvent::SeriesRemoved)
                .into_iter()
                .chain(added.map(ChartEvent::SeriesAdded))
                .collect();

            assert!(chart.undo(), "{name}");
            assert_eq!(order(&chart), [earlier, host], "{name}: order after undo");
            assert_eq!(events(&mut chart), undone, "{name}: events of the undo");
            assert!(!chart.is_series_visible(host), "{name}: options after undo");

            chart.set_series_visible(host, true);
            assert!(chart.redo(), "{name}");
            let mut shown = after.clone();
            shown.push(host);
            assert_eq!(order(&chart), shown, "{name}: order after redo");
            assert_eq!(events(&mut chart), redone, "{name}: events of the redo");
            assert!(chart.is_series_visible(host), "{name}: options after redo");
        }
    }

    /// Feed display edits undo without turning inherited book visibility into an override.
    #[test]
    fn feed_display_changes_preserve_inherited_book_visibility_through_history() {
        use crate::chart::overlays::BookProfile;
        use crate::widget::settings::ChartSettingsState;
        struct Feed;
        impl crate::data::Datafeed for Feed {
            fn history(
                &self,
                _: crate::data::HistoryRequest,
                _: crate::data::Reply<crate::data::HistoryPage>,
            ) {
            }
        }
        for visible in [None, Some(false), Some(true)] {
            let mut chart = chart(&[10.0], &[20.0]);
            chart.attach_feed(std::sync::Arc::new(Feed), 1);
            chart.feed_link.as_mut().unwrap().book_visible = visible;
            chart.user_action(|chart| {
                chart.set_depth_retention(Some(chrono::TimeDelta::hours(1)));
                chart.set_liquidity_heatmap(true);
                let mut view = chart.order_book_view();
                view.profile = BookProfile::LargestOrder;
                chart.set_order_book_view(view);
                chart.set_volume_bubbles(Some(Default::default()));
            });
            assert!(chart.undo());
            let settings = ChartSettingsState::from_chart(&chart).order_flow;
            assert_eq!(settings.heatmap_retention, None);
            assert!(!settings.show_heatmap);
            assert!(!settings.show_volume_bubbles);
            assert_eq!(settings.order_book.profile, BookProfile::Total);
            assert_eq!(chart.feed_link.as_ref().unwrap().book_visible, visible);
            assert!(chart.redo());
            let settings = ChartSettingsState::from_chart(&chart).order_flow;
            assert_eq!(
                settings.heatmap_retention,
                Some(chrono::TimeDelta::hours(1))
            );
            assert!(settings.show_heatmap && settings.show_volume_bubbles);
            assert_eq!(settings.order_book.profile, BookProfile::LargestOrder);
            chart.set_liquidity_heatmap(false);
            assert_eq!(
                ChartSettingsState::from_chart(&chart)
                    .order_flow
                    .show_order_book,
                visible.unwrap_or(false)
            );
        }
    }

    /// Undo of the main series' removal, as its legend row's Remove control records it, brings
    /// back its 100 bars, its visibility, its marker, its price line, its formatter and its bar
    /// limit, and the feed follows the host's pause again: running when the host left it
    /// running, also after a replay that began while the series was removed, and paused when
    /// the host paused it. Redo removes the series again, and a second undo restores it again.
    #[test]
    fn undoing_the_main_series_removal_restores_it_and_its_feed() {
        struct Feed;
        impl crate::data::Datafeed for Feed {
            fn history(
                &self,
                _: crate::data::HistoryRequest,
                _: crate::data::Reply<crate::data::HistoryPage>,
            ) {
            }
        }
        for (host_paused, replay) in [(false, false), (true, false), (false, true)] {
            let mut chart = chart(&[10.0], &[20.0]);
            chart.attach_feed(std::sync::Arc::new(Feed), 1);
            chart.set_feed_paused(host_paused);
            let first = chart.bars(SeriesId::MAIN)[0].time;
            let cutoff = chart.bars(SeriesId::MAIN)[50].time;
            chart.set_markers(SeriesId::MAIN, vec![crate::model::Marker::new(first)]);
            let line = chart
                .add_price_line(
                    SeriesId::MAIN,
                    crate::model::PriceLine::new(15.0, Color32::RED),
                )
                .unwrap();
            let limit = std::num::NonZeroUsize::new(1000);
            chart.set_bar_limit(SeriesId::MAIN, limit);
            assert!(chart.set_series_formatter(
                SeriesId::MAIN,
                Some(std::sync::Arc::new(crate::scales::CurrencyFormatter::usd())),
            ));
            let state = |chart: &Chart| {
                (
                    chart.bars(SeriesId::MAIN).len(),
                    chart.is_main_series_visible(),
                    chart.markers(SeriesId::MAIN).len(),
                    chart.price_line(line).is_some(),
                    chart.bar_limit(SeriesId::MAIN),
                    chart
                        .series_label_formatter(
                            SeriesId::MAIN,
                            crate::scales::PriceScaleMode::Normal,
                        )
                        .is_some(),
                    chart.feed_link.as_ref().unwrap().paused,
                )
            };
            let restored = (100, true, 1, true, limit, true, host_paused);
            let removed = (0, false, 0, false, None, false, true);
            let case = format!("host paused {host_paused}, replay {replay}");
            assert_eq!(state(&chart), restored, "{case}: before");
            assert!(chart.user_action(|chart| chart.remove_series(SeriesId::MAIN)));
            assert_eq!(state(&chart), removed, "{case}: removed");
            if replay {
                chart.set_replay_time(Some(cutoff));
            }
            assert!(chart.undo());
            if replay {
                assert!(
                    chart.feed_link.as_ref().unwrap().paused,
                    "{case}: in replay"
                );
                chart.set_replay_time(None);
            }
            assert_eq!(state(&chart), restored, "{case}: undone");
            assert!(chart.redo());
            assert_eq!(state(&chart), removed, "{case}: redone");
            assert!(chart.undo());
            assert_eq!(state(&chart), restored, "{case}: undone again");
        }
    }

    /// A user action that changes any scale of a pane is one undo step that restores its options,
    /// manual range and lock, whichever axis shows the scale and whichever pane holds it.
    #[test]
    fn secondary_pane_named_scale_edits_are_undoable() {
        use crate::model::SeriesScale::{self, Left, Right, Separate};
        use crate::scales::{PriceScale, PriceScaleMode};
        use crate::widget::{PaneId, PaneScale, SeriesOptions};
        type Edit = fn(&mut PriceScale);
        let edits: [(&str, Edit); 5] = [
            ("mode", |scale| {
                scale.reset();
                scale.options_mut().mode = PriceScaleMode::Logarithmic;
            }),
            ("invert", |scale| scale.options_mut().invert_scale = true),
            ("range", |scale| scale.set_range(3.0, 4.0)),
            ("auto", |scale| scale.reset()),
            ("lock", |scale| {
                scale.set_bar_ratio_locked(true, 10.0, 500.0)
            }),
        ];
        let axes: [(bool, SeriesScale); 5] = [
            (true, Left),
            (true, Separate(1)),
            (true, Right),
            (false, Left),
            (false, Right),
        ];
        for (secondary, key) in axes {
            for (edit, apply) in edits {
                let case = format!("secondary {secondary}, {key:?}, {edit}");
                let mut chart = chart(&[100.0], &[110.0]);
                chart.config.show_volume = false;
                let pane = if secondary {
                    chart.add_pane()
                } else {
                    PaneId::MAIN
                };
                let id = chart.add_series(SeriesOptions {
                    scale: key,
                    ..Default::default()
                });
                assert!(chart.move_series_to_pane(id, pane), "{case}");
                let axis = PaneScale::Named(key);
                chart
                    .pane_scale_mut(pane, axis)
                    .unwrap()
                    .set_range(1.0, 2.0);
                let state = |chart: &Chart| {
                    let scale = chart.pane_scale(pane, axis).unwrap();
                    (
                        *scale.options(),
                        scale.is_manual(),
                        scale.range(),
                        scale.bar_ratio(),
                    )
                };
                let before = state(&chart);
                chart.user_action(|chart| apply(chart.pane_scale_mut(pane, axis).unwrap()));
                let after = state(&chart);
                assert_ne!(before, after, "{case}");
                assert!(chart.undo(), "{case}: undo");
                assert_eq!(state(&chart), before, "{case}: undone");
                assert!(chart.redo(), "{case}: redo");
                assert_eq!(state(&chart), after, "{case}: redone");
            }
        }
    }
}
