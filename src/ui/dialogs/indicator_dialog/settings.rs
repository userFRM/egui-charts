//! Settings for an existing study, staged until Apply.

use crate::icons::icons;
use crate::localization as l10n;
use crate::model::Instrument;
use crate::model::LineStyle;
use crate::model::Timeframe;
use crate::studies::settings::CHART_INPUT_IDS;
use crate::studies::{
    Indicator, InputKind, InputValue, PlotType, StudyError, StudyInput, StudyScale, StudySettings,
};
use crate::theme::Theme;
use crate::ui::dialogs::symbol_search::SymbolSearchDialog;
use crate::ui_kit::buttons::{ButtonSize, IconButton};
use crate::ui_kit::{FormGrid, dialog::DialogFooter, modal::Modal};
use crate::widget::SeriesId;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Inputs,
    Style,
    Visibility,
}

/// A complete edit for the host to apply to the original study id.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StudyEdit {
    /// Stable id of the applied study.
    pub id: SeriesId,
    /// Calculation input ids and their new values.
    pub inputs: Vec<(String, InputValue)>,
    /// Per-plot styles and value tags, levels, precision and interval visibility.
    pub settings: StudySettings,
}

impl StudyEdit {
    /// Creates an edit for study `id`.
    pub fn new(id: SeriesId, inputs: Vec<(String, InputValue)>, settings: StudySettings) -> Self {
        Self {
            id,
            inputs,
            settings,
        }
    }
}

/// Inputs, Style and Visibility editor for an applied study. Closing or cancelling discards
/// staged values. Chart-aware previews retain an opening settings snapshot for restoration.
#[derive(Debug, Default)]
pub struct IndicatorSettingsDialog {
    edit: Option<StudyEdit>,
    inputs: Vec<StudyInput>,
    text_errors: BTreeMap<String, String>,
    /// Inputs as staged that the previewed study no longer lists, for when it lists them again.
    withdrawn: Vec<StudyInput>,
    /// Ids of the inputs the study has listed right after a preview, before it ran again.
    listed: std::collections::BTreeSet<String>,
    /// For each preview that offered inputs the study had not listed, the staged inputs and
    /// then those inputs with the values they held. The opening settings do not hold them.
    offered: Vec<Vec<(String, InputValue)>>,
    /// The edited study's name, for the title.
    study: String,
    line_names: Vec<String>,
    /// The order the Style tab lists the plots in, from [`Indicator::style_lines`].
    plot_order: Vec<usize>,
    /// The plots that hold no values, offered without a plot type, scale tag or latest value
    /// line.
    valueless_plots: Vec<usize>,
    /// Plot and variant pairs that only fill zones or candle bodies, offered only a colour.
    fill_variants: Vec<(usize, usize)>,
    /// The plots offered only a visibility and a colour, which their study draws in a look of
    /// its own.
    color_only_plots: Vec<usize>,
    /// The character each plot's study declares for a character plot.
    plot_characters: Vec<Option<char>>,
    levels: Vec<(f64, &'static str)>,
    gradient_names: Vec<&'static str>,
    tab: Tab,
    current_interval: Option<Timeframe>,
    /// Exact intervals the opened settings hide in addition to their interval ranges, listed
    /// with a checkbox each until the dialog closes.
    exact_hidden: Vec<Timeframe>,
    sources: Vec<(crate::studies::StudySource, String)>,
    /// The zones time zone inputs list; `None` lists `default_time_zones`.
    time_zones: Option<Vec<crate::model::TimezoneId>>,
    /// The search Symbol inputs open; `None` edits them as typed text.
    symbol_search: Option<SymbolSearchDialog>,
    /// The instruments `symbol_search` lists without a search service.
    symbols: Vec<Instrument>,
    /// The id of the input the open search fills.
    symbol_target: Option<String>,
    /// Where the dialog sat when last shown, after the modal kept it inside the window.
    rect: Option<egui::Rect>,
    overlay: bool,
    price_scale: bool,
    original: Option<crate::studies::StudySettingsSnapshot>,
    previewed: Option<StudyEdit>,
}

impl crate::ui_kit::tab_bar::TabLabel for Tab {
    fn tab_label(&self) -> &str {
        match self {
            Self::Inputs => "Inputs",
            Self::Style => "Style",
            Self::Visibility => "Visibility",
        }
    }
}

/// Applies `edit` to `study` without the inputs that others of the edit remove, which the study
/// then no longer knows.
fn preview(study: &mut dyn Indicator, edit: &StudyEdit) -> Result<(), StudyError> {
    let mut inputs = edit.inputs.clone();
    loop {
        match study.apply_settings(&inputs, edit.settings.clone()) {
            Err(StudyError::UnknownInput(id)) if inputs.iter().any(|(known, _)| *known == id) => {
                inputs.retain(|(known, _)| *known != id);
            }
            applied => return applied,
        }
    }
}

fn text_errors(inputs: &[StudyInput]) -> BTreeMap<String, String> {
    inputs
        .iter()
        .filter_map(|input| {
            input
                .text_error(inputs)
                .map(|reason| (input.id.clone(), reason))
        })
        .collect()
}

fn row_shown(input: &StudyInput, rows: &[StudyInput], errors: &BTreeMap<String, String>) -> bool {
    // A changed choice must not hide the only way to correct a draft. Never expose a storage-only row.
    input.is_shown(rows)
        || (errors.contains_key(&input.id)
            && input
                .shown_when
                .as_ref()
                .is_some_and(|(_, choices)| !choices.is_empty()))
}

/// A line pattern picker named for screen readers.
fn pattern_combo(ui: &mut egui::Ui, pattern: &mut LineStyle) {
    egui::ComboBox::from_id_salt("pattern")
        .selected_text(l10n::text(ui.ctx(), pattern.name()))
        .show_ui(ui, |ui| {
            for choice in LineStyle::all() {
                ui.selectable_value(pattern, *choice, l10n::text(ui.ctx(), choice.name()));
            }
        })
        .response
        .accessible_name(l10n::text(ui.ctx(), "Line pattern"));
}

/// The Style tab's name for `kind`, with the character of a character plot.
fn plot_type_label(ctx: &egui::Context, kind: PlotType) -> String {
    let name = l10n::text(ctx, kind.name());
    match kind {
        PlotType::Character(character) => format!("{name} {character}"),
        _ => name,
    }
}

/// A Symbol input as a button showing its symbol, or the chart symbol while empty, beside a
/// button that empties a set symbol. Returns the symbol to search from once the first is clicked.
fn symbol_search_row(ui: &mut egui::Ui, label: &str, value: &mut String) -> Option<String> {
    let name = l10n::text(ui.ctx(), label);
    ui.label(name.as_str());
    let shown = if value.is_empty() {
        l10n::text(ui.ctx(), "Chart symbol")
    } else {
        value.clone()
    };
    let search = ui
        .horizontal(|ui| {
            // As tall as the clear button, so the rows below stay put when it shows.
            ui.set_min_height(ButtonSize::SM.pixels());
            // Named for the input, as the other rows are; the symbol it shows is its value.
            let open = ui.button(shown.as_str()).accessible_name(name);
            ui.ctx()
                .accesskit_node_builder(open.id, |node| node.set_value(shown.as_str()));
            if !value.is_empty()
                && IconButton::new(&icons::CLOSE)
                    .size(ButtonSize::SM)
                    .tooltip("Use chart symbol")
                    .show(ui)
                    .clicked()
            {
                value.clear();
            }
            open.clicked().then(|| value.clone())
        })
        .inner;
    ui.end_row();
    search
}

fn width_picker(ui: &mut egui::Ui, width: &mut f32) {
    ui.add(
        egui::DragValue::new(width)
            .range(0.5..=10.0)
            .suffix(l10n::text(ui.ctx(), " px")),
    )
    .accessible_name(l10n::text(ui.ctx(), "Line width"));
}

impl IndicatorSettingsDialog {
    /// Offers `zones` in the lists of time zone inputs, after Exchange time where an input offers
    /// it and after the zone an input holds when `zones` lacks it, in place of
    /// [`default_time_zones`](crate::ui::timeframe_toolbar::default_time_zones). Pass the zones
    /// given to [`SettingsDialog::set_time_zones`](crate::ui::dialogs::chart_settings::SettingsDialog::set_time_zones)
    /// to list the chart's.
    pub fn set_time_zones(&mut self, zones: Vec<crate::model::TimezoneId>) {
        self.time_zones = Some(zones);
    }

    /// Edits the Symbol inputs of the opened study through `search` in place of a typed field.
    /// Each shows its symbol, or the chart symbol while empty, and opens `search` when clicked;
    /// the chosen result sets the input, and a button beside a set symbol returns it to the chart
    /// symbol. `search` keeps the service, filters and menus it was given and lists `symbols`
    /// while it has no service. Given the storage of another search dialog, each would replace
    /// the recent symbols the other saved. `None`, the default, keeps the typed field.
    pub fn set_symbol_search(
        &mut self,
        search: Option<SymbolSearchDialog>,
        symbols: Vec<Instrument>,
    ) {
        self.symbol_search = search;
        self.symbols = symbols;
        self.symbol_target = None;
    }

    /// Open on the current values of the study identified by `id`.
    /// The edit leaves out exact hidden intervals that the study's interval ranges already hide.
    pub fn open(&mut self, id: SeriesId, study: &dyn Indicator, interval: Option<Timeframe>) {
        if !study.user_edit_enabled() {
            self.edit = None;
            return;
        }
        // A search left open by an edit that ended does not fill the inputs of this one.
        if let Some(search) = &mut self.symbol_search {
            search.close();
        }
        self.symbol_target = None;
        self.original = Some(study.snapshot_settings());
        self.previewed = None;
        let mut settings = study.settings();
        // Exact intervals the ranges already hide would hide part of a range widened later.
        let ranges = &settings.timeframe_visibility;
        settings
            .hidden_intervals
            .retain(|interval| ranges.is_visible_on(&interval.as_str()));
        self.exact_hidden = settings.hidden_intervals.clone();
        self.edit = Some(StudyEdit {
            id,
            inputs: Vec::new(),
            settings,
        });
        self.inputs = study.inputs();
        self.text_errors = text_errors(&self.inputs);
        self.withdrawn.clear();
        self.listed.clear();
        self.offered.clear();
        self.study = study.name().to_owned();
        self.read_plots(study);
        self.gradient_names = study.gradients().iter().map(|fill| fill.name).collect();
        self.overlay = study.is_overlay();
        self.price_scale = study.scale() == StudyScale::Main;
        self.current_interval = interval;
        self.tab = Tab::Inputs;
        self.sources.clear();
    }

    /// Reads the plot names and order, the plots without values, the plots offered only a
    /// colour, the fill states, the characters declared for the plots and the guide levels of
    /// `study`.
    fn read_plots(&mut self, study: &dyn Indicator) {
        self.line_names = study.line_names();
        self.plot_order = study.style_lines();
        self.valueless_plots = (0..study.line_count())
            .filter(|&line| !study.plot_holds_values(line))
            .collect();
        self.color_only_plots = (0..study.line_count())
            .filter(|&line| study.plot_color_only(line))
            .collect();
        self.fill_variants = (0..study.line_count())
            .filter_map(|line| {
                study
                    .zone_fill_variant(line)
                    .or_else(|| study.candle_fill_variant(line))
                    .map(|variant| (line, variant))
            })
            .collect();
        self.plot_characters = (0..study.line_count())
            .map(|line| study.plot_character(line))
            .collect();
        self.levels = study
            .pane()
            .levels
            .into_iter()
            .map(|(value, _, caption)| (value, caption))
            .collect();
    }

    /// Offers the inputs the last edit of `staged` adds to the list of the previewed `study`, such
    /// as the multipliers of a band count, and withdraws those it removes. Inputs offered before
    /// stay as staged, with the defaults they opened with. The study has not run since the edit
    /// and can list other inputs once it has, so only what differs from the lists read after
    /// earlier previews changes the rows.
    fn read_inputs(&mut self, study: &dyn Indicator, staged: &[(String, InputValue)]) {
        let listed = study.inputs();
        if let Some(before) = &self.previewed {
            let lists = |id: &str| listed.iter().any(|input| input.id == id);
            let mut edited = staged.iter().filter(|input| !before.inputs.contains(input));
            // A row whose own value ends its listing stays while it is edited.
            if !edited.any(|(id, _)| lists(id)) {
                return;
            }
            let gone =
                |input: &mut StudyInput| self.listed.contains(&input.id) && !lists(&input.id);
            let withdrawn = self.withdrawn.len();
            self.withdrawn.extend(self.inputs.extract_if(.., gone));
            let mut rows_changed = self.withdrawn.len() != withdrawn;
            let mut offered = staged.to_vec();
            let mut at = 0;
            for input in &listed {
                let same = |row: &StudyInput| row.id == input.id;
                if let Some(row) = self.inputs.iter().position(same) {
                    at = row;
                } else if let Some(row) = self.withdrawn.iter().position(same) {
                    self.inputs.insert(at, self.withdrawn.remove(row));
                    rows_changed = true;
                } else if !self.listed.contains(&input.id)
                    // Apply would refuse a calculation input added here once a later edit
                    // withdraws it. Offset is 0 by then, which always applies.
                    && !CHART_INPUT_IDS[1..].contains(&input.id.as_str())
                {
                    offered.push((input.id.clone(), input.value.clone()));
                    self.inputs.insert(at, input.clone());
                    rows_changed = true;
                } else {
                    continue;
                }
                at += 1;
            }
            if offered.len() > staged.len() {
                self.offered.push(offered);
            }
            if rows_changed {
                self.text_errors = text_errors(&self.inputs);
            }
        }
        self.listed.extend(listed.into_iter().map(|input| input.id));
    }

    /// Open on a chart study and offer other studies' outputs, excluding cycles, to the input
    /// `source` of a study that names a source, unless the study reads none and the chart holds
    /// as many studies on studies as its
    /// [chained study cap](crate::widget::Chart::set_chained_study_limit) allows.
    pub fn open_for_chart(&mut self, chart: &crate::widget::Chart, id: SeriesId) -> bool {
        let Some((_, study)) = chart.indicators().find(|(candidate, _)| *candidate == id) else {
            return false;
        };
        self.open(id, study, chart.timeframe());
        if !self.is_open() {
            return false;
        }
        if study.source().is_none() {
            return true;
        }
        // A chart at its chained study cap takes no further study on a study.
        if !matches!(
            study.source(),
            Some(crate::studies::StudySource::Study { .. })
        ) && chart.chained_study_limit_reached()
        {
            return true;
        }
        let studies: Vec<_> = chart.indicators().collect();
        for (candidate, study) in &studies {
            let mut next = Some(candidate.0);
            for _ in 0..=studies.len() {
                let Some(current) = next else {
                    break;
                };
                if current == id.0 {
                    break;
                }
                next = studies
                    .iter()
                    .find(|(id, _)| id.0 == current)
                    .and_then(|(_, study)| match study.source() {
                        Some(crate::studies::StudySource::Study { id, .. }) => Some(id),
                        _ => None,
                    });
            }
            if next.is_some() {
                continue;
            }
            for (plot, name) in study.line_names().into_iter().enumerate() {
                self.sources.push((
                    crate::studies::StudySource::Study {
                        id: candidate.0,
                        plot,
                    },
                    format!("{}: {name}", study.name()),
                ));
            }
        }
        true
    }

    /// The screen rectangle of the dialog as last shown, for a host window that must not cover
    /// it. The modal moves the dialog to fit small windows, so this is not where it was asked
    /// to open. `None` while no edit is open.
    pub fn rect(&self) -> Option<egui::Rect> {
        self.edit.as_ref().and(self.rect)
    }

    /// Whether a picker opened from the dialog, such as the symbol search, is showing above it.
    /// A host window beside the dialog must stay out of its way.
    pub fn nested_dialog_open(&self) -> bool {
        self.edit.is_some()
            && self
                .symbol_search
                .as_ref()
                .is_some_and(|search| search.is_open())
    }

    /// Whether an edit is open.
    pub fn is_open(&self) -> bool {
        self.edit.is_some()
    }

    /// Show an edit while its study still exists and permits editing. Revoking permission
    /// discards an already open edit. The host must recheck permission before applying it.
    pub fn show_for_chart(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        chart: &crate::widget::Chart,
    ) -> Option<StudyEdit> {
        if let Some(edit) = &self.edit
            && !chart.indicator_user_edit_enabled(edit.id)
        {
            self.edit = None;
        }
        self.show(ctx, theme)
    }

    /// Preview staged values on the chart without recording history. Closing or cancelling
    /// restores the opening settings on the current bars. Apply restores them too, then returns
    /// the final edit for the host to commit in one [`Chart::user_action`](crate::widget::Chart::user_action).
    /// Inputs that add or remove other inputs, such as a band count, update the rows at once, and
    /// the restore sets the inputs only the preview listed back to the values they held.
    /// Call this every frame from opening until the dialog closes, using the same chart.
    pub fn show_preview_for_chart(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        chart: &mut crate::widget::Chart,
    ) -> Option<StudyEdit> {
        let id = self.edit.as_ref()?.id;
        self.current_interval = chart.timeframe();
        let result = self.show_for_chart(ctx, theme, chart);
        if self.edit.is_none() {
            if self.previewed.take().is_some()
                && let Some(original) = self.original.take()
                && let Some(study) = chart.preview_indicator_mut(id)
            {
                // The host can revoke editing while a preview is open.
                let enabled = study.user_edit_enabled();
                // Inputs listed only in the preview are set back while the edits that offered
                // them list them, last first.
                for inputs in self.offered.drain(..).rev() {
                    let settings = study.settings();
                    preview(study, &StudyEdit::new(id, inputs, settings)).ok();
                }
                study.restore_settings(&original).ok()?;
                if let Some(interval) = self.current_interval {
                    study.set_timeframe(interval);
                }
                if !enabled {
                    let mut settings = study.settings();
                    settings.user_edit_enabled = Some(false);
                    study.apply_settings(&[], settings).ok()?;
                }
                ctx.request_repaint();
            }
            return result;
        }
        let mut pending = self.edit.as_ref()?.clone();
        pending.inputs = self
            .inputs
            .iter()
            .filter_map(|input| {
                if self.text_errors.contains_key(&input.id) {
                    // Keep previewing the last accepted text while other edits take effect.
                    return self
                        .previewed
                        .as_ref()?
                        .inputs
                        .iter()
                        .find(|(id, _)| id == &input.id)
                        .cloned();
                }
                Some((input.id.clone(), input.value.clone()))
            })
            .collect();
        // The study holds the last preview. An input the edit unlists keeps what it held there.
        let mut changed = pending.clone();
        if let Some(before) = &self.previewed {
            changed
                .inputs
                .retain(|input| !before.inputs.contains(input));
        }
        if self.previewed.as_ref() != Some(&pending)
            && let Some(study) = chart.preview_indicator_mut(id)
        {
            match preview(study, &changed) {
                Ok(()) => {}
                Err(StudyError::InvalidInput { id, reason })
                    if self
                        .inputs
                        .iter()
                        .any(|row| row.id == id && matches!(row.kind, InputKind::Text)) =>
                {
                    // A host can also reject text only in its setter.
                    self.text_errors.insert(id, reason);
                    ctx.request_repaint();
                    return None;
                }
                Err(_) => return None,
            }
            // Inputs can change the number of plots and the declared guide values.
            pending.settings = study.settings();
            self.edit.as_mut()?.settings = pending.settings.clone();
            self.read_plots(study);
            self.read_inputs(study, &pending.inputs);
            self.previewed = Some(pending);
            ctx.request_repaint();
        }
        None
    }

    /// Show the staged edit. Apply returns it once; the host calls
    /// [`Indicator::apply_settings`] on the original study, then lets the chart recalculate.
    pub fn show(&mut self, ctx: &egui::Context, _theme: &Theme) -> Option<StudyEdit> {
        let edit = self.edit.as_mut()?;
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let mut inputs_changed = false;
        let title = l10n::format_text(ctx, "{name} settings", &[("name", self.study.as_str())]);
        // The input whose row asked for the symbol search, and the symbol to search from.
        let mut search_for = None;
        let mut shown = None;
        Modal::new("indicator_settings", title)
            .width(620.0)
            .height(560.0)
            .top(120.0)
            .show(ctx, &mut open, |ui| {
                crate::ui_kit::tab_bar::TabBar::new(
                    &[Tab::Inputs, Tab::Style, Tab::Visibility],
                    &mut self.tab,
                )
                .show(ui);
                ui.separator();
                let default_zones;
                let zones = match &self.time_zones {
                    Some(zones) => zones.as_slice(),
                    None => {
                        default_zones = crate::ui::timeframe_toolbar::default_time_zones();
                        default_zones.as_slice()
                    }
                };
                egui::ScrollArea::both()
                    .max_height((ui.available_height() - 72.0).max(0.0))
                    .show(ui, |ui| match self.tab {
                        Tab::Inputs => {
                            let mut choice_labels = Vec::new();
                            if !self.inputs.iter().any(|input| !input.style) {
                                ui.label(l10n::text(
                                    ui.ctx(),
                                    "This study has no editable inputs.",
                                ));
                            }
                            if self.inputs.iter().any(|input| !input.style)
                                && ui
                                    .small_button(l10n::text(ui.ctx(), "Reset inputs"))
                                    .clicked()
                            {
                                let inputs = self.inputs.iter_mut().chain(&mut self.withdrawn);
                                inputs_changed = true;
                                for input in inputs.filter(|input| !input.style) {
                                    input.value = input.default.clone();
                                }
                            }
                            let study_source = self.inputs.iter().any(|input| {
                                matches!(
                                    input.value,
                                    InputValue::Source(crate::studies::StudySource::Study { .. })
                                )
                            });
                            let shown: Vec<_> = self
                                .inputs
                                .iter()
                                .map(|input| row_shown(input, &self.inputs, &self.text_errors))
                                .collect();
                            FormGrid::new("study_inputs").show(ui, |ui| {
                                for (input, shown) in self.inputs.iter_mut().zip(shown) {
                                    if study_source
                                        && matches!(
                                            input.id.as_str(),
                                            "calculation_symbol"
                                                | "calculation_timeframe"
                                                | "wait_for_close"
                                        )
                                    {
                                        // The chart's symbol and interval, which the host's
                                        // defaults need not follow.
                                        input.value = match input.id.as_str() {
                                            "calculation_symbol" => {
                                                InputValue::Symbol(String::new())
                                            }
                                            "calculation_timeframe" => InputValue::Timeframe(None),
                                            _ => input.default.clone(),
                                        };
                                        continue;
                                    }
                                    if !shown || input.style {
                                        continue;
                                    }
                                    if self.symbol_search.is_some()
                                        && let (InputKind::Symbol, InputValue::Symbol(value)) =
                                            (&input.kind, &mut input.value)
                                    {
                                        if let Some(query) =
                                            symbol_search_row(ui, &input.label, value)
                                        {
                                            search_for = Some((input.id.clone(), query));
                                        }
                                        continue;
                                    }
                                    let error = self.text_errors.get(&input.id).map(String::as_str);
                                    let changed = crate::ui::strategy_report::inputs::show_input(
                                        ui,
                                        input,
                                        if input.id == "source" {
                                            self.sources.as_slice()
                                        } else {
                                            &[]
                                        },
                                        zones,
                                        error,
                                    );
                                    inputs_changed |= changed;
                                    if changed
                                        && let (
                                            InputKind::Choice(choices),
                                            InputValue::Choice(choice),
                                        ) = (&input.kind, &input.value)
                                        && let Some(label) = choices.get(*choice)
                                    {
                                        choice_labels.push((input.id.clone(), label.clone()));
                                    }
                                }
                            });
                            // A stale saved label would otherwise override the user's choice on Apply.
                            for (id, label) in choice_labels {
                                let label_id = format!("{id}_label");
                                if let Some(input) = self.inputs.iter_mut().find(|input| {
                                    input.id == label_id
                                        && matches!(input.kind, InputKind::Text)
                                        && input.shown_when.as_ref().is_some_and(
                                            |(choice, choices)| choice == &id && choices.is_empty(),
                                        )
                                }) {
                                    input.value = InputValue::Text(label);
                                }
                            }
                        }
                        Tab::Style => {
                            ui.checkbox(
                                &mut edit.settings.show_legend_values,
                                l10n::text(ui.ctx(), "Show values in status line"),
                            );
                            ui.checkbox(
                                &mut edit.settings.show_legend_inputs,
                                l10n::text(ui.ctx(), "Show inputs in status line"),
                            );
                            let shown: Vec<_> = self
                                .inputs
                                .iter()
                                .map(|input| {
                                    input.style && row_shown(input, &self.inputs, &self.text_errors)
                                })
                                .collect();
                            if shown.contains(&true) {
                                FormGrid::new("study_style_inputs").show(ui, |ui| {
                                    for (input, shown) in self.inputs.iter_mut().zip(shown) {
                                        if !shown {
                                            continue;
                                        }
                                        if let (InputKind::Color, InputValue::Color(color)) =
                                            (&input.kind, &mut input.value)
                                            && *color == egui::Color32::PLACEHOLDER
                                        {
                                            let label =
                                                ui.label(l10n::text(ui.ctx(), &input.label));
                                            let mut shown = ui.visuals().text_color();
                                            if ui
                                                .color_edit_button_srgba(&mut shown)
                                                .labelled_by(label.id)
                                                .changed()
                                            {
                                                *color = shown;
                                            }
                                            ui.end_row();
                                        } else if self.symbol_search.is_some()
                                            && let (InputKind::Symbol, InputValue::Symbol(value)) =
                                                (&input.kind, &mut input.value)
                                        {
                                            if let Some(query) =
                                                symbol_search_row(ui, &input.label, value)
                                            {
                                                search_for = Some((input.id.clone(), query));
                                            }
                                        } else {
                                            let error =
                                                self.text_errors.get(&input.id).map(String::as_str);
                                            inputs_changed |=
                                                crate::ui::strategy_report::inputs::show_input(
                                                    ui,
                                                    input,
                                                    if input.id == "source" {
                                                        self.sources.as_slice()
                                                    } else {
                                                        &[]
                                                    },
                                                    zones,
                                                    error,
                                                );
                                        }
                                    }
                                });
                                ui.separator();
                            }
                            // Each plot once, in the study's order; plots it leaves out follow.
                            let plots = edit.settings.plots.len();
                            let mut order = Vec::with_capacity(plots);
                            for line in self.plot_order.iter().copied().chain(0..plots) {
                                if line < plots && !order.contains(&line) {
                                    order.push(line);
                                }
                            }
                            for line in order {
                                let plot = &mut edit.settings.plots[line];
                                let color_only = self.color_only_plots.contains(&line);
                                ui.push_id(line, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(
                                            &mut plot.visible,
                                            l10n::text(
                                                ui.ctx(),
                                                self.line_names
                                                    .get(line)
                                                    .map_or("Plot", String::as_str),
                                            ),
                                        );
                                        let before = plot.color;
                                        if ui.color_edit_button_srgba(&mut plot.color).changed() {
                                            // A state drawn in the plot's colour keeps the
                                            // plot one colour.
                                            for variant in edit
                                                .settings
                                                .plot_variants
                                                .get_mut(line)
                                                .into_iter()
                                                .flatten()
                                            {
                                                if variant.color == before {
                                                    variant.color = plot.color;
                                                }
                                            }
                                        }
                                        if !color_only {
                                            width_picker(ui, &mut plot.width);
                                        }
                                    });
                                    // A plot drawn in a look of its own takes only its
                                    // visibility and colour.
                                    if !color_only {
                                        ui.horizontal_wrapped(|ui| {
                                            pattern_combo(ui, &mut plot.pattern);
                                            // Zone edges are lines and a plot without values has no
                                            // last value to tag or extend.
                                            if self.valueless_plots.contains(&line) {
                                                return;
                                            }
                                            // The character the study declares for the
                                            // plot, and the one a saved plot holds.
                                            let declared =
                                                self.plot_characters.get(line).copied().flatten();
                                            let current = match plot.plot_type {
                                                PlotType::Character(character)
                                                    if Some(character) != declared =>
                                                {
                                                    Some(character)
                                                }
                                                _ => None,
                                            };
                                            let kinds = PlotType::ALL.into_iter().chain(
                                                declared
                                                    .into_iter()
                                                    .chain(current)
                                                    .map(PlotType::Character),
                                            );
                                            egui::ComboBox::from_id_salt("plot_type")
                                                .selected_text(plot_type_label(
                                                    ui.ctx(),
                                                    plot.plot_type,
                                                ))
                                                .show_ui(ui, |ui| {
                                                    for kind in kinds {
                                                        let label = plot_type_label(ui.ctx(), kind);
                                                        // A saved choice stays listed and selected.
                                                        match kind
                                                            .incompatibility(
                                                                self.overlay,
                                                                self.price_scale,
                                                            )
                                                            .filter(|_| kind != plot.plot_type)
                                                        {
                                                            Some(reason) => {
                                                                ui.add_enabled(
                                                                    false,
                                                                    egui::Button::selectable(
                                                                        false, label,
                                                                    ),
                                                                )
                                                                .on_disabled_hover_text(l10n::text(
                                                                    ui.ctx(),
                                                                    reason,
                                                                ));
                                                            }
                                                            None => {
                                                                ui.selectable_value(
                                                                    &mut plot.plot_type,
                                                                    kind,
                                                                    label,
                                                                );
                                                            }
                                                        }
                                                    }
                                                })
                                                .response
                                                .accessible_name(l10n::text(ui.ctx(), "Plot type"));
                                            let mut tagged =
                                                !edit.settings.untagged_plots.contains(&line);
                                            if ui
                                                .checkbox(
                                                    &mut tagged,
                                                    l10n::text(ui.ctx(), "Value on scale"),
                                                )
                                                .changed()
                                            {
                                                edit.settings
                                                    .untagged_plots
                                                    .retain(|&other| other != line);
                                                if !tagged {
                                                    edit.settings.untagged_plots.push(line);
                                                }
                                            }
                                            let mut price_line =
                                                edit.settings.price_line_plots.contains(&line);
                                            if ui
                                                .checkbox(
                                                    &mut price_line,
                                                    l10n::text(ui.ctx(), "Latest value line"),
                                                )
                                                .changed()
                                            {
                                                edit.settings
                                                    .price_line_plots
                                                    .retain(|&other| other != line);
                                                if price_line {
                                                    edit.settings.price_line_plots.push(line);
                                                }
                                            }
                                        });
                                        if let Some(variants) =
                                            edit.settings.plot_variants.get_mut(line)
                                        {
                                            for (index, variant) in variants.iter_mut().enumerate()
                                            {
                                                ui.push_id(("variant", index), |ui| {
                                                    ui.horizontal_wrapped(|ui| {
                                                        ui.label(l10n::text(
                                                            ui.ctx(),
                                                            &variant.name,
                                                        ));
                                                        ui.color_edit_button_srgba(
                                                            &mut variant.color,
                                                        );
                                                        if !self
                                                            .fill_variants
                                                            .contains(&(line, index))
                                                        {
                                                            width_picker(ui, &mut variant.width);
                                                        }
                                                    });
                                                });
                                            }
                                        }
                                    }
                                    ui.separator();
                                });
                            }
                            for (index, level) in edit.settings.levels.iter_mut().enumerate() {
                                let (drawn, caption) = self
                                    .levels
                                    .get(index)
                                    .copied()
                                    .unwrap_or((f64::NAN, "Level"));
                                ui.push_id(("level", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(
                                            &mut level.visible,
                                            l10n::text(ui.ctx(), caption),
                                        );
                                        let mut value = level.value.unwrap_or(drawn);
                                        if ui
                                            .add(egui::DragValue::new(&mut value).speed(0.1))
                                            .accessible_name(l10n::text(ui.ctx(), "Level value"))
                                            .changed()
                                        {
                                            level.value = Some(value);
                                        }
                                        ui.color_edit_button_srgba(&mut level.color)
                                            .accessible_name(l10n::text(ui.ctx(), "Level colour"));
                                        pattern_combo(ui, &mut level.pattern);
                                        width_picker(ui, &mut level.width);
                                        ui.checkbox(
                                            &mut level.price_line,
                                            l10n::text(ui.ctx(), "Latest value line"),
                                        );
                                    });
                                });
                            }
                            if edit.settings.levels.len() >= 2 {
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(
                                        &mut edit.settings.fill_between_levels,
                                        l10n::text(ui.ctx(), "Fill between levels"),
                                    );
                                    ui.color_edit_button_srgba(&mut edit.settings.level_fill_color)
                                        .accessible_name(l10n::text(ui.ctx(), "Fill colour"));
                                });
                            }
                            if !edit.settings.levels.is_empty() {
                                ui.separator();
                            }
                            ui.horizontal_wrapped(|ui| {
                                let mut enabled = edit.settings.background.is_some()
                                    && edit.settings.background_visible;
                                if ui
                                    .checkbox(&mut enabled, l10n::text(ui.ctx(), "Pane tint"))
                                    .changed()
                                {
                                    edit.settings.background_visible = enabled;
                                    if enabled && edit.settings.background.is_none() {
                                        edit.settings.background =
                                            Some(egui::Color32::from_rgba_unmultiplied(
                                                120, 123, 134, 16,
                                            ));
                                    }
                                }
                                if let Some(color) = &mut edit.settings.background {
                                    ui.color_edit_button_srgba(color)
                                        .accessible_name(l10n::text(ui.ctx(), "Pane tint colour"));
                                }
                            });
                            for (index, fill) in edit.settings.fills.iter_mut().enumerate() {
                                ui.push_id(("fill", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(
                                            &mut fill.visible,
                                            l10n::format_text(
                                                ui.ctx(),
                                                "Band {number}",
                                                &[("number", (index + 1).to_string())],
                                            ),
                                        );
                                        ui.color_edit_button_srgba(&mut fill.color)
                                            .accessible_name(l10n::text(ui.ctx(), "Band colour"));
                                        let mut separate = fill.inverted_color.is_some();
                                        if ui
                                            .checkbox(
                                                &mut separate,
                                                l10n::text(ui.ctx(), "Alternate below"),
                                            )
                                            .changed()
                                        {
                                            fill.inverted_color = separate.then_some(fill.color);
                                        }
                                        if let Some(color) = &mut fill.inverted_color {
                                            ui.color_edit_button_srgba(color).accessible_name(
                                                l10n::text(ui.ctx(), "Band colour below"),
                                            );
                                        }
                                    });
                                });
                            }
                            for (index, fill) in edit.settings.gradients.iter_mut().enumerate() {
                                ui.push_id(("gradient", index), |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(
                                            &mut fill.visible,
                                            l10n::text(
                                                ui.ctx(),
                                                self.gradient_names
                                                    .get(index)
                                                    .copied()
                                                    .unwrap_or("Gradient"),
                                            ),
                                        );
                                        for (end, color) in fill.colors.iter_mut().enumerate() {
                                            ui.color_edit_button_srgba(color).accessible_name(
                                                l10n::text(
                                                    ui.ctx(),
                                                    if end == 0 {
                                                        "First colour"
                                                    } else {
                                                        "Second colour"
                                                    },
                                                ),
                                            );
                                        }
                                    });
                                });
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(l10n::text(ui.ctx(), "Precision"));
                                let mut automatic = edit.settings.precision.is_none();
                                if ui
                                    .checkbox(&mut automatic, l10n::text(ui.ctx(), "Automatic"))
                                    .changed()
                                {
                                    edit.settings.precision =
                                        if automatic { None } else { Some(2) };
                                }
                                if let Some(precision) = &mut edit.settings.precision {
                                    ui.add(
                                        egui::DragValue::new(precision)
                                            .range(0..=12)
                                            .suffix(l10n::text(ui.ctx(), " decimals")),
                                    )
                                    .accessible_name(l10n::text(ui.ctx(), "Precision"));
                                }
                            });
                        }
                        Tab::Visibility => {
                            let settings = &mut edit.settings;
                            crate::ui::dialogs::drawing_properties::VisibilityTab::show(
                                ui,
                                &mut settings.timeframe_visibility,
                            );
                            // Exact intervals hidden by settings saved before ranges or by the host.
                            if !self.exact_hidden.is_empty() {
                                ui.separator();
                                ui.label(l10n::text(
                                    ui.ctx(),
                                    "Show this study on these intervals:",
                                ));
                                ui.horizontal_wrapped(|ui| {
                                    for interval in &self.exact_hidden {
                                        let mut visible =
                                            !settings.hidden_intervals.contains(interval);
                                        if ui
                                            .checkbox(
                                                &mut visible,
                                                l10n::text(ui.ctx(), interval.to_string()),
                                            )
                                            .changed()
                                        {
                                            settings.hidden_intervals.retain(|tf| tf != interval);
                                            if !visible {
                                                settings.hidden_intervals.push(*interval);
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    });
                if inputs_changed {
                    self.text_errors = text_errors(&self.inputs);
                    ctx.request_repaint();
                }
                let valid = self.text_errors.is_empty()
                    && self.inputs.iter().all(|input| input.accepts(&input.value))
                    && edit
                        .settings
                        .levels
                        .iter()
                        .all(|level| level.value.is_none_or(f64::is_finite));
                (apply, cancel) = DialogFooter::new("Apply")
                    .primary_enabled(valid)
                    .secondary("Cancel")
                    .show(ui);
                let margin = crate::ui_kit::dialog::dialog_frame(ui.ctx()).total_margin();
                let content = ui.min_rect();
                shown = Some(egui::Rect::from_min_max(
                    content.min - egui::vec2(margin.left, margin.top),
                    content.max + egui::vec2(margin.right, margin.bottom),
                ));
            });
        self.rect = shown;
        // Shown after the settings, so it opens above them and takes their input until it closes.
        if let Some(search) = &mut self.symbol_search {
            if let Some((id, query)) = search_for {
                search.open_with_selected_query(query);
                self.symbol_target = Some(id);
            }
            if let Some(picked) = search.show(ctx, &self.symbols)
                && let Some(input) = self.inputs.iter_mut().find(|input| {
                    self.symbol_target.as_ref() == Some(&input.id)
                        && matches!(input.kind, InputKind::Symbol)
                })
            {
                let value = InputValue::Symbol(picked.symbol.trim().to_owned());
                // A symbol the input refuses would disable Apply.
                if input.accepts(&value) {
                    input.value = value;
                    self.text_errors = text_errors(&self.inputs);
                }
            }
        }
        if !open || cancel {
            self.edit = None;
            return None;
        }
        if apply {
            let mut edit = self.edit.take()?;
            // The study opened with the chart's inputs it withdrew, and can need one cleared,
            // such as its offset, before it takes the edit that withdrew it.
            let withdrawn = (self.withdrawn.iter())
                .filter(|input| CHART_INPUT_IDS.contains(&input.id.as_str()));
            edit.inputs = (self.inputs.iter().chain(withdrawn))
                .map(|input| (input.id.clone(), input.value.clone()))
                .collect();
            return Some(edit);
        }
        None
    }
}

#[cfg(test)]
mod text_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{ConfiguredStudy, SMA};

    /// Shows the previewing dialog, stages `inputs` after its first frame and clicks `press`, if
    /// given, once it has settled. Returns how many of the Band 1 to 3 multipliers it offered
    /// and the applied edit.
    fn show_preview(
        dialog: &mut IndicatorSettingsDialog,
        chart: &mut crate::widget::Chart,
        inputs: &[(&str, InputValue)],
        press: Option<&str>,
    ) -> (usize, Option<StudyEdit>) {
        use egui_kittest::{Harness, kittest::Queryable};

        let mut applied = None;
        let mut edits = inputs.iter();
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui(|ui| {
                if let Some(edit) = dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), chart) {
                    applied = Some(edit);
                }
                for (id, value) in edits.by_ref() {
                    let input = dialog.inputs.iter_mut().find(|input| input.id == *id);
                    input.unwrap().value = value.clone();
                }
            });
        harness.run();
        let offered = (1..=3)
            .filter(|band| {
                let label = format!("Band {band} multiplier");
                harness.query_all_by_label(&label).next().is_some()
            })
            .count();
        if let Some(press) = press {
            harness.get_by_label(press).click();
            harness.run();
        }
        drop(harness);
        (offered, applied)
    }

    /// A band count raised in the open dialog offers the new bands' multipliers at once. Their
    /// edits preview and apply, Cancel restores the opening study, and fewer bands drop them
    /// until the count is raised again.
    #[test]
    fn band_count_offers_and_drops_band_multipliers() {
        use crate::studies::IndicatorFactory;
        use InputValue::{Length, Number};

        let study = |chart: &crate::widget::Chart| {
            let (_, study) = chart.indicators().next().unwrap();
            let band = study
                .inputs()
                .into_iter()
                .find(|input| input.id == "band_2");
            (
                study.line_count(),
                band.map(|input| input.value),
                study.snapshot_settings(),
            )
        };
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(IndicatorFactory::new().create("VWAP").unwrap());
        let (_, _, opened) = study(&chart);
        let mut dialog = IndicatorSettingsDialog::default();

        for press in ["Cancel", "Apply"] {
            assert!(dialog.open_for_chart(&chart, id));
            let shown = show_preview(&mut dialog, &mut chart, &[("band_count", Length(3))], None);
            assert_eq!(shown.0, 3, "{press}");
            show_preview(&mut dialog, &mut chart, &[("band_2", Number(4.0))], None);
            let (lines, band, _) = study(&chart);
            assert_eq!((lines, band), (7, Some(Number(4.0))), "{press}: previewed");
            let (_, applied) = show_preview(&mut dialog, &mut chart, &[], Some(press));
            assert!(
                study(&chart).2 == opened,
                "{press}: the preview is restored"
            );
            assert_eq!(applied.is_some(), press == "Apply");
            if let Some(edit) = applied {
                assert!(edit.inputs.contains(&("band_2".into(), Number(4.0))));
                chart.user_action(|chart| {
                    let study = chart.indicator_mut(id).unwrap();
                    study.apply_settings(&edit.inputs, edit.settings).unwrap();
                });
            }
        }
        let (lines, band, _) = study(&chart);
        assert_eq!((lines, band), (7, Some(Number(4.0))));
        assert_eq!(
            chart.indicators().next().unwrap().1.settings().plots.len(),
            7
        );

        assert!(dialog.open_for_chart(&chart, id));
        let shown = show_preview(&mut dialog, &mut chart, &[("band_count", Length(1))], None);
        assert_eq!(shown.0, 1);
        assert!(!dialog.inputs.iter().any(|input| input.id == "band_1"));
        // A typed count passes lower ones, so the rows come back as staged, or as reset.
        show_preview(&mut dialog, &mut chart, &[("band_count", Length(3))], None);
        assert_eq!(study(&chart).1, Some(Number(4.0)));
        let one = [("band_count", Length(1))];
        show_preview(&mut dialog, &mut chart, &one, Some("Reset inputs"));
        show_preview(&mut dialog, &mut chart, &[("band_count", Length(3))], None);
        assert_eq!(study(&chart).1, Some(Number(3.0)));
    }

    /// The Time Price Opportunity study offers Hours and the session inputs that depend on it
    /// only while each profile covers one trading day, so the open dialog hides them once an
    /// edit joins days and shows them again with their staged values once profiles cover one
    /// day. Apply keeps them in either state (#4869).
    #[test]
    fn tpo_hours_follow_the_profile_period_in_the_open_dialog() {
        use crate::studies::TimePriceOpportunity;
        use InputValue::{Choice, Length};

        let mut study = TimePriceOpportunity::default();
        study.set_input("hours", Choice(2)).unwrap();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(study));
        let rows = |inputs: &[StudyInput]| {
            ["hours", "session_start"].map(|id| {
                let input = inputs.iter().find(|input| input.id == id).unwrap();
                (input.is_shown(inputs), input.value.clone())
            })
        };
        let custom = |shown| {
            [
                (shown, Choice(2)),
                (shown, InputValue::TimeOfDay(chrono::NaiveTime::MIN)),
            ]
        };
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        for (edit, one_day) in [
            ([("profile_period", Choice(1))], false),
            ([("profile_period", Choice(0))], true),
            ([("profile_periods", Length(2))], false),
        ] {
            show_preview(&mut dialog, &mut chart, &edit, None);
            assert_eq!(rows(&dialog.inputs), custom(one_day), "{edit:?}");
        }
        // Applied with two-day profiles, then with one-day profiles from a reopened dialog.
        for (edit, one_day) in [(None, false), (Some(("profile_periods", Length(1))), true)] {
            let edits: Vec<_> = edit.into_iter().collect();
            let (_, applied) = show_preview(&mut dialog, &mut chart, &edits, Some("Apply"));
            let applied = applied.unwrap();
            chart.user_action(|chart| {
                let study = chart.indicator_mut(id).unwrap();
                study
                    .apply_settings(&applied.inputs, applied.settings)
                    .unwrap();
            });
            let inputs = chart.indicators().next().unwrap().1.inputs();
            assert_eq!(rows(&inputs), custom(one_day), "applied {one_day}");
            assert!(dialog.open_for_chart(&chart, id));
            assert_eq!(rows(&dialog.inputs), custom(one_day), "reopened {one_day}");
        }
    }

    /// Edits add and withdraw the inputs they change in the study's list, even for a study that
    /// refuses those it does not list. A row being edited stays, as do inputs listed only once
    /// the study has run, and those listed only until then are not offered. Apply keeps the edit
    /// of a chart input withdrawn since, and the inputs an edit adds before the input that adds
    /// them. Cancel restores what the study holds for an input it listed only in the preview.
    #[test]
    fn previews_change_only_the_inputs_an_edit_adds_or_removes() {
        use crate::data::{
            Datafeed, HistoryPage, HistoryRequest, OptionChain, OptionChainQuery, OptionChainSink,
            OptionKind, OptionQuote,
        };
        use crate::studies::{
            IndicatorFactory, IndicatorValues, OptionsVolumeProfile, StochasticMomentumIndex,
        };
        use InputValue::{Choice, Integer, Length, Text, Toggle};

        /// A host's study with a slot per count, listed after or before the count, and an input
        /// to set up or, once it has run, for what it found.
        #[derive(Default)]
        struct Slots {
            count: usize,
            count_last: bool,
            ran: bool,
            values: IndicatorValues,
        }
        impl Indicator for Slots {
            fn name(&self) -> &str {
                "Slots"
            }
            fn calculate(&mut self, data: &[crate::model::Bar]) {
                self.ran = true;
                self.values = IndicatorValues::missing(data.len());
            }
            fn values(&self) -> &IndicatorValues {
                &self.values
            }
            fn colors(&self) -> Vec<egui::Color32> {
                vec![egui::Color32::WHITE]
            }
            fn set_colors(&mut self, _: Vec<egui::Color32>) {}
            fn set_visible(&mut self, _: bool) {}
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(Slots {
                    count: self.count,
                    count_last: self.count_last,
                    ..Slots::default()
                })
            }
            fn draws_on_other_bars(&self) -> bool {
                false
            }
            fn inputs(&self) -> Vec<StudyInput> {
                let length = |id: String, value| {
                    StudyInput::new(id.clone(), id, Length(value), InputKind::Length(0, 10))
                };
                let mut inputs: Vec<_> = (1..=self.count)
                    .map(|slot| length(format!("slot_{slot}"), slot))
                    .collect();
                let count = length("count".into(), self.count);
                inputs.insert(if self.count_last { inputs.len() } else { 0 }, count);
                inputs.push(length(if self.ran { "found" } else { "setup" }.into(), 1));
                inputs
            }
            fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), StudyError> {
                match value {
                    Length(count) if id == "count" => self.count = count,
                    _ if id == "found" || self.inputs().iter().any(|input| input.id == id) => {}
                    _ => return Err(StudyError::UnknownInput(id.into())),
                }
                Ok(())
            }
        }

        let offers = |dialog: &IndicatorSettingsDialog, id: &str| {
            dialog.inputs.iter().any(|input| input.id == id)
        };
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let mut dialog = IndicatorSettingsDialog::default();

        for count_last in [false, true] {
            let slots = Slots {
                count_last,
                ..Slots::default()
            };
            let id = chart.add_indicator(Box::new(slots));
            assert!(dialog.open_for_chart(&chart, id));
            for (count, mut ids) in [(3, vec!["slot_1", "slot_2", "slot_3"]), (1, vec!["slot_1"])] {
                show_preview(&mut dialog, &mut chart, &[("count", Length(count))], None);
                ids.insert(if count_last { ids.len() } else { 0 }, "count");
                ids.push("found");
                let rows = dialog.inputs.iter().map(|input| input.id.as_str());
                assert!(rows.eq(ids), "{count_last} {count}");
            }
            let count = dialog.inputs.iter().find(|input| input.id == "count");
            assert_eq!(count.unwrap().default, Length(0), "as the dialog opened it");
            let raise = [("count", Length(3))];
            let (_, edit) = show_preview(&mut dialog, &mut chart, &raise, Some("Apply"));
            let edit = edit.unwrap();
            let study = chart.indicator_mut(id).unwrap();
            study.apply_settings(&edit.inputs, edit.settings).unwrap();
            let slots = study
                .inputs()
                .into_iter()
                .filter(|input| input.id.starts_with("slot_"));
            assert_eq!(slots.count(), 3, "{count_last}");
        }

        // Equal smoothing lengths are listed as one input.
        let id = chart.add_indicator(Box::new(StochasticMomentumIndex::new(10, 2, 4, 3)));
        assert!(dialog.open_for_chart(&chart, id));
        for length in [2, 25, 2] {
            show_preview(
                &mut dialog,
                &mut chart,
                &[("smooth2", Length(length))],
                None,
            );
            assert!(offers(&dialog, "smooth2"), "{length}");
        }
        show_preview(&mut dialog, &mut chart, &[("period", Length(11))], None);
        assert!(offers(&dialog, "smoothing") && !offers(&dialog, "smooth2"));

        // Crossing markers withdraw Offset, and a study moved by one takes them once it is 0.
        let mut study = ConfiguredStudy::new(IndicatorFactory::new().create("Multi MA").unwrap());
        study.set_input("plot_offset", Integer(2)).unwrap();
        let id = chart.add_indicator(Box::new(study));
        assert!(dialog.open_for_chart(&chart, id));
        let pair = [
            ("plot_offset", Integer(0)),
            ("cross_first", Choice(1)),
            ("cross_second", Choice(2)),
        ];
        show_preview(&mut dialog, &mut chart, &pair, None);
        assert!(!offers(&dialog, "plot_offset"));
        let (_, edit) = show_preview(&mut dialog, &mut chart, &[], Some("Apply"));
        let edit = edit.unwrap();
        let study = chart.indicator_mut(id).unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();
        assert!(!study.inputs().iter().any(|input| input.id == "plot_offset"));
        // Without a pair Offset is offered at once.
        assert!(dialog.open_for_chart(&chart, id));
        show_preview(&mut dialog, &mut chart, &[("cross_first", Choice(0))], None);
        let offset = [("plot_offset", Integer(3))];
        let (_, edit) = show_preview(&mut dialog, &mut chart, &offset, Some("Apply"));
        let edit = edit.unwrap();
        let study = chart.indicator_mut(id).unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();
        let mut inputs = study.inputs().into_iter();
        assert!(inputs.any(|input| input.id == "plot_offset" && input.value == Integer(3)));

        // An empty symbol list makes the chart's Symbol available, and the next one withdraws it.
        let mut study = IndicatorFactory::new().create("Performance").unwrap();
        study.set_input("symbols", Text("AAA".into())).unwrap();
        let id = chart.add_indicator(study);
        assert!(dialog.open_for_chart(&chart, id));
        for symbols in ["", "BBB"] {
            let edit = [("symbols", Text(symbols.into()))];
            show_preview(&mut dialog, &mut chart, &edit, None);
        }
        let (_, edit) = show_preview(&mut dialog, &mut chart, &[], Some("Apply"));
        let edit = edit.unwrap();
        let study = chart.indicator_mut(id).unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();

        // An options profile keeps Max pain while Gamma exposure does not list it.
        #[derive(Default)]
        struct Feed(std::sync::Mutex<Option<OptionChainSink>>);
        impl Datafeed for Feed {
            fn history(&self, _: HistoryRequest, reply: crate::data::Reply<HistoryPage>) {
                reply.send(Ok(HistoryPage::default()));
            }
            fn option_chain(&self, _: OptionChainQuery, sink: OptionChainSink) {
                *self.0.lock().unwrap() = Some(sink);
            }
        }
        let feed = Feed::default();
        let expiry = chrono::Utc::now().date_naive().succ_opt().unwrap();
        let query = OptionChainQuery::new("SAMPLE", expiry..=expiry);
        let chain = OptionChain::new(&feed, query, || {}).unwrap();
        let rows = [OptionKind::Call, OptionKind::Put].map(|kind| {
            let time = chrono::Utc::now();
            let mut row = OptionQuote::new(format!("{kind:?}"), expiry, 100.0, kind, time);
            row.volume = Some(10.0);
            row.open_interest = Some(4.0);
            row.gamma = Some(0.05);
            row.multiplier = Some(100.0);
            row.underlying_price = Some(100.0);
            row
        });
        let sink = feed.0.lock().unwrap().take().unwrap();
        sink.push(rows.into()).unwrap();
        let profile = OptionsVolumeProfile::from_chain(chain, "SAMPLE", vec![expiry]).unwrap();
        let mut study = ConfiguredStudy::new(Box::new(profile));
        study.set_input("measure", Choice(2)).unwrap();
        let id = chart.add_indicator(Box::new(study));
        let opened = chart.indicator_mut(id).unwrap().snapshot_settings();
        let volume = [
            ("measure", Choice(0)),
            ("measure_label", Text("Volume".into())),
        ];
        let gamma = [
            ("measure", Choice(2)),
            ("measure_label", Text("Gamma exposure".into())),
        ];
        let mut cancelled = Vec::new();
        for withdraw in [false, true] {
            assert!(dialog.open_for_chart(&chart, id));
            show_preview(&mut dialog, &mut chart, &volume, None);
            show_preview(&mut dialog, &mut chart, &[("max_pain", Toggle(true))], None);
            if withdraw {
                show_preview(&mut dialog, &mut chart, &gamma, None);
            }
            show_preview(&mut dialog, &mut chart, &[], Some("Cancel"));
            let study = chart.indicator_mut(id).unwrap();
            let restored = study.snapshot_settings() == opened;
            study.set_input("measure", Choice(0)).unwrap();
            let mut inputs = study.inputs().into_iter();
            let max_pain = inputs
                .find(|input| input.id == "max_pain")
                .map(|input| input.value);
            cancelled.push((restored, max_pain));
            study.restore_settings(&opened).unwrap();
        }
        assert_eq!(cancelled, vec![(true, Some(Toggle(false))); 2]);
    }

    /// A source edit must change the basis without flattening Keltner's range bars. All three
    /// band studies preview, cancel and save independent styles as one undoable edit.
    #[test]
    fn channel_sources_bands_preview_cancel_and_stream_restore() {
        use crate::model::{Bar, BarData, PriceSource};
        use crate::studies::{IndicatorFactory, StudySource, StudyTemplate};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bar = |i: i64, open, high, low, close| {
            Bar::new(
                chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                open,
                high,
                low,
                close,
                1.0,
            )
        };
        for name in ["BB", "Envelopes", "Keltner"] {
            let mut bars = vec![
                bar(0, 10.0, 14.0, 8.0, 12.0),
                bar(1, 20.0, 24.0, 18.0, 22.0),
                bar(2, 16.0, 20.0, 14.0, 18.0),
                bar(3, 24.0, 28.0, 22.0, 26.0),
            ];
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min1);
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            if name != "BB" {
                let average = study
                    .inputs()
                    .into_iter()
                    .find(|input| {
                        input.id
                            == if name == "Keltner" {
                                "average"
                            } else {
                                "ma_type"
                            }
                    })
                    .unwrap();
                assert_eq!(average.value, InputValue::Toggle(name == "Keltner"));
            }
            let before = study.snapshot_settings();
            let defaults = study.settings();
            assert!(defaults.price_line_plots.is_empty());
            assert_eq!(defaults.fills.len(), 1);
            assert!(defaults.fills[0].visible);
            let mut edited = defaults.clone();
            edited.price_line_plots = vec![0, 2];
            edited.untagged_plots = vec![0, 1, 2];
            edited.plots[1].visible = false;
            edited.plots[0].width = 3.0;
            edited.plots[0].pattern = LineStyle::Dashed;
            edited.fills[0].color = egui::Color32::from_rgba_unmultiplied(80, 120, 160, 64);
            edited.fills[0].visible = false;
            let mut dialog = IndicatorSettingsDialog::default();
            for (action, theme, size) in [
                ("Cancel", Theme::dark(), egui::vec2(1440.0, 900.0)),
                ("Apply", Theme::light(), egui::vec2(420.0, 640.0)),
            ] {
                assert!(dialog.open_for_chart(&chart, id));
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    input.value = match input.id.as_str() {
                        "period" | "ema_period" | "atr_period" => InputValue::Length(2),
                        "average" => InputValue::Toggle(false),
                        "source" => InputValue::Source(StudySource::Price(PriceSource::Open)),
                        "plot_offset" => InputValue::Integer(1),
                        _ => input.value.clone(),
                    };
                }
                let mut applied = None;
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_context_setup(egui_extras::install_image_loaders)
                    .with_size(size)
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                if name != "BB" {
                    for _ in 0..2 {
                        harness.get_by_label("Exponential basis").click();
                        harness.run();
                    }
                }
                drop(harness);
                let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
                assert_eq!(study.settings(), edited);
                assert_eq!(study.source(), Some(StudySource::Price(PriceSource::Open)));
                assert_eq!(study.plot_offset(0), 1, "{name}");
                assert!(study.fills().is_empty());
                assert!(study.plot_price_line(0));
                assert!(!study.plot_price_line(1));
                assert!(study.plot_price_line(2));
                assert!(!chart.undo(), "preview does not enter history");
                dialog.tab = Tab::Style;
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_context_setup(egui_extras::install_image_loaders)
                    .with_size(size)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                assert_eq!(harness.query_all_by_label("Latest value line").count(), 3);
                harness.get_by_label("Band 1").click();
                harness.run();
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .snapshot_settings()
                        == before
                );
                if action == "Cancel" {
                    assert!(applied.is_none());
                } else {
                    let edit = applied.unwrap();
                    edited.fills[0].visible = true;
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap();
                    });
                }
            }
            assert!(chart.undo());
            assert!(
                chart
                    .indicators()
                    .find(|(i, _)| *i == id)
                    .unwrap()
                    .1
                    .snapshot_settings()
                    == before
            );
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            // Last two opens give means 20, 22, 29 and population deviations 4, 6, 1.
            // True ranges start 6,12,8,10. Correcting the second high gives 6,18,8,10;
            // a last-bar tick changes the final TR to 14, then the appended bar has TR 7.
            for (step, middle, width) in match name {
                "BB" => [
                    (0, 20.0, 8.0),
                    (1, 20.0, 8.0),
                    (2, 22.0, 12.0),
                    (3, 29.0, 2.0),
                ],
                "Envelopes" => [
                    (0, 20.0, 2.0),
                    (1, 20.0, 2.0),
                    (2, 22.0, 2.2),
                    (3, 29.0, 2.9),
                ],
                _ => [
                    (0, 20.0, 18.5),
                    (1, 20.0, 20.0),
                    (2, 22.0, 24.0),
                    (3, 29.0, 19.0),
                ],
            } {
                match step {
                    0 => study.calculate(&bars),
                    1 => {
                        bars[1].high = 30.0;
                        study.update(&bars, 1);
                    }
                    2 => {
                        bars[3] = bar(3, 28.0, 32.0, 22.0, 30.0);
                        study.update(&bars, 3);
                    }
                    _ => {
                        bars.push(bar(4, 30.0, 35.0, 28.0, 32.0));
                        study.update(&bars, 4);
                    }
                }
                let wanted = if name == "Keltner" {
                    [middle, middle + width, middle - width]
                } else {
                    [middle + width, middle, middle - width]
                };
                for (line, want) in wanted.into_iter().enumerate() {
                    let got = study.plot_value(line, bars.len()).unwrap();
                    assert!(
                        (got - want).abs() < 1e-9,
                        "{name} step {step}, line {line}: {got} vs {want}"
                    );
                }
            }
            if name == "Keltner" {
                let mut legacy = StudyTemplate::from_study(study);
                for (id, value) in &mut legacy.inputs {
                    if id == "source" {
                        *value = InputValue::Choice(0);
                    } else if id == "average" {
                        *value = InputValue::Choice(1);
                    }
                }
                let mut legacy = legacy.create().unwrap();
                legacy.calculate(&bars);
                assert_eq!(legacy.source(), Some(StudySource::Price(PriceSource::Open)));
                for line in 0..3 {
                    for i in 0..bars.len() {
                        assert_eq!(
                            legacy.values().value(line, i),
                            study.values().value(line, i)
                        );
                    }
                }
                // RMA(2) of ranges 6,12,6,10,7 ends at 63/8; the last TR is 7.
                for (band, width) in [(1, 14.0), (2, 63.0 / 4.0)] {
                    study.set_input("band", InputValue::Choice(band)).unwrap();
                    study.calculate(&bars);
                    assert!((study.values().value(1, 4).unwrap() - (29.0 + width)).abs() < 1e-9);
                }
            }
            let saved = serde_json::to_value(StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_value::<StudyTemplate>(saved.clone())
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..3 {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            // Older styles inherit a visible band and leave latest-value lines disabled.
            let mut older = saved;
            for key in ["fills", "price_line_plots"] {
                older["settings"].as_object_mut().unwrap().remove(key);
            }
            let older = serde_json::from_value::<StudyTemplate>(older)
                .unwrap()
                .create()
                .unwrap();
            assert!(older.settings().fills[0].visible);
            assert!(older.settings().price_line_plots.is_empty());
            if name != "BB" {
                for enabled in [false, true] {
                    let mut legacy = StudyTemplate::from_study(study);
                    let field = if name == "Keltner" {
                        "average"
                    } else {
                        "ma_type"
                    };
                    for (id, value) in &mut legacy.inputs {
                        if id == field {
                            *value =
                                InputValue::Choice(usize::from(enabled != (name == "Keltner")));
                        }
                    }
                    let mut legacy = legacy.create().unwrap();
                    legacy.calculate(&bars);
                    let basis = if !enabled {
                        29.0
                    } else if name == "Keltner" {
                        755.0 / 27.0
                    } else {
                        2270.0 / 81.0
                    };
                    let line = usize::from(name == "Envelopes");
                    assert!((legacy.values().value(line, 4).unwrap() - basis).abs() < 1e-9);
                }
            }
            if name == "Keltner" {
                study.set_input("band", InputValue::Choice(0)).unwrap();
                study.update_source(&bars, 0, &[10.0, f64::NAN, 16.0, 28.0, 30.0]);
                assert!(study.values().value(0, 1).is_none());
                // A missing source leaves a basis gap; ATR still reads every original bar.
                assert!((study.values().value(1, 4).unwrap() - 48.0).abs() < 1e-9);
            }
        }
    }

    /// Channel fill styles and fork transparency preview, cancel, commit and restore on live bars.
    #[test]
    fn channel_and_fork_backgrounds_survive_preview_and_restore() {
        use crate::model::{Bar, BarData};
        use crate::studies::{IndicatorFactory, StudyTemplate};
        use egui_kittest::{Harness, kittest::Queryable};

        for name in ["Donchian", "Auto Pitchfork"] {
            let channel = name == "Donchian";
            let mut bars: Vec<_> = [
                100.0, 104.0, 107.0, 112.0, 104.0, 100.0, 106.0, 109.0, 113.0, 117.0,
            ]
            .into_iter()
            .enumerate()
            .map(|(i, low)| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    low,
                    low + 1.0,
                    low,
                    low,
                    1.0,
                )
            })
            .collect();
            let mut chart = crate::widget::Chart::new(BarData::from_bars(bars.clone()));
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let before = chart.indicator_mut(id).unwrap().snapshot_settings();
            let defaults = chart.indicator_mut(id).unwrap().settings();
            let mut edited = defaults.clone();
            if channel {
                assert_eq!(edited.fills.len(), 1);
                edited.fills[0].color = egui::Color32::from_rgba_unmultiplied(120, 40, 180, 64);
                edited.price_line_plots = vec![0, 1];
                edited.untagged_plots = vec![0, 1, 2];
            }
            let inputs: Vec<(String, InputValue)> = if channel {
                vec![
                    ("period".into(), InputValue::Length(3)),
                    ("offset".into(), InputValue::Integer(2)),
                ]
            } else {
                vec![
                    ("swing_size".into(), InputValue::Choice(1)),
                    ("depth".into(), InputValue::Length(3)),
                    ("fork_transparency".into(), InputValue::Length(75)),
                ]
            };
            for (action, theme) in [("Cancel", Theme::light()), ("Apply", Theme::dark())] {
                let mut dialog = IndicatorSettingsDialog::default();
                assert!(dialog.open_for_chart(&chart, id));
                dialog.tab = if channel { Tab::Style } else { Tab::Inputs };
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for (id, value) in &inputs {
                    dialog
                        .inputs
                        .iter_mut()
                        .find(|input| input.id == *id)
                        .unwrap()
                        .value = value.clone();
                }
                let mut applied = None;
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                if channel {
                    assert_eq!(harness.query_all_by_label("Latest value line").count(), 3);
                    // The fill switch keeps the chosen colour and opacity while hidden.
                    harness.get_by_label("Band 1").click();
                    harness.run();
                    harness.get_by_label("Band 1").click();
                    harness.run();
                } else {
                    assert!(
                        harness
                            .query_all_by_label("Background transparency")
                            .next()
                            .is_some()
                    );
                }
                drop(harness);
                let study = chart.indicator_mut(id).unwrap();
                assert_eq!(study.settings(), edited);
                if channel {
                    // At bar 9: max(110,114,118)=118, min(109,113,117)=109.
                    assert_eq!(study.plot_value(0, 11), Some(113.5));
                    assert_eq!(study.plot_value(1, 11), Some(118.0));
                    assert_eq!(study.plot_value(2, 11), Some(109.0));
                    assert_eq!(study.fills()[0].color, edited.fills[0].color);
                    assert!(study.plot_price_line(0) && study.plot_price_line(1));
                    assert!(!study.plot_price_line(2));
                } else {
                    assert_eq!(
                        study.drawings()[0]
                            .pitchfork
                            .as_ref()
                            .unwrap()
                            .background_opacity,
                        64
                    );
                }
                assert!(!chart.undo(), "previews stay outside history");
                let mut harness = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_context_setup(egui_extras::install_image_loaders)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(chart.indicator_mut(id).unwrap().snapshot_settings() == before);
                if action == "Apply" {
                    let edit = applied.unwrap();
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap()
                    });
                } else {
                    assert!(applied.is_none());
                }
            }
            assert!(chart.undo());
            assert!(chart.indicator_mut(id).unwrap().snapshot_settings() == before);
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            study.calculate(&bars);
            bars[9].high = 122.0;
            study.update(&bars, 9);
            if channel {
                assert_eq!(study.plot_value(0, 11), Some(115.5));
            }
            for low in [95.0, 94.0, 93.0] {
                bars.push(Bar::new(
                    chrono::DateTime::from_timestamp(bars.len() as i64 * 60, 0).unwrap(),
                    low,
                    100.0,
                    low,
                    low,
                    1.0,
                ));
                study.update(&bars, bars.len() - 1);
            }
            if channel {
                assert_eq!(study.plot_value(0, 14), Some(96.5));
            } else {
                assert_eq!(
                    study.drawings()[0]
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect::<Vec<_>>(),
                    [(5.0, 100.0), (9.0, 122.0), (12.0, 93.0)]
                );
            }
            let saved = serde_json::to_string(&StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..study.line_count() {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            if channel {
                let mut hidden = loaded.settings();
                hidden.fills[0].visible = false;
                loaded.apply_settings(&[], hidden).unwrap();
                assert!(loaded.fills().is_empty());
                assert_eq!(loaded.settings().fills[0].color, edited.fills[0].color);
                // Older templates without band settings restore without the band they did not
                // draw, which keeps the declared colour for when it is shown.
                let mut old =
                    serde_json::to_value(StudyTemplate::from_study(loaded.as_ref())).unwrap();
                old["settings"].as_object_mut().unwrap().remove("fills");
                let restored = serde_json::from_value::<StudyTemplate>(old)
                    .unwrap()
                    .create()
                    .unwrap();
                assert!(restored.fills().is_empty());
                assert_eq!(restored.settings().fills[0].color, defaults.fills[0].color);
            } else {
                assert_eq!(
                    loaded.drawings()[0]
                        .pitchfork
                        .as_ref()
                        .unwrap()
                        .background_opacity,
                    64
                );
                for (transparency, alpha) in [(0, 255), (50, 128), (85, 38), (100, 0)] {
                    loaded
                        .set_input("fork_transparency", InputValue::Length(transparency))
                        .unwrap();
                    loaded.calculate(&bars);
                    assert_eq!(
                        loaded.drawings()[0]
                            .pitchfork
                            .as_ref()
                            .unwrap()
                            .background_opacity,
                        alpha
                    );
                }
                let mut old =
                    serde_json::to_value(StudyTemplate::from_study(loaded.as_ref())).unwrap();
                old["inputs"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|input| input[0] != "fork_transparency");
                let mut restored = serde_json::from_value::<StudyTemplate>(old)
                    .unwrap()
                    .create()
                    .unwrap();
                restored.calculate(&bars);
                assert_eq!(
                    restored.drawings()[0]
                        .pitchfork
                        .as_ref()
                        .unwrap()
                        .background_opacity,
                    38
                );
            }
        }
    }

    #[test]
    fn smi_value_lines_apply_cancel_save_and_restore_independently() {
        use crate::scales::{PriceMap, PriceRange, PriceTransform};
        use crate::studies::{StochasticMomentumIndex, StudyTemplate};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study = ConfiguredStudy::new(Box::new(StochasticMomentumIndex::new(5, 2, 2, 3)));
        let mut bars: Vec<_> = (0..9)
            .map(|i| {
                crate::model::Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    100.0 + i as f64,
                    102.0 + i as f64,
                    98.0 + i as f64,
                    101.0 + i as f64,
                    1000.0,
                )
            })
            .collect();
        bars[5].close = 104.0;
        bars[6].close = 108.0;
        bars[7].close = 105.0;
        bars[8].close = 108.0;
        study.calculate(&bars);
        let defaults = study.settings();
        let before = study.snapshot_settings();
        assert!(defaults.price_line_plots.is_empty());
        assert!(defaults.levels.iter().all(|level| {
            !serde_json::to_value(level).unwrap()["price_line"]
                .as_bool()
                .unwrap_or(false)
        }));
        assert_eq!(
            study
                .pane()
                .levels
                .iter()
                .map(|level| level.0)
                .collect::<Vec<_>>(),
            [40.0, -40.0, 0.0]
        );
        assert_eq!(study.level_fill_indices(), Some([0, 1]));
        let mut dialog = IndicatorSettingsDialog::default();
        for (action, theme, size) in [
            ("Cancel", Theme::dark(), egui::vec2(360.0, 640.0)),
            ("Cancel", Theme::light(), egui::vec2(360.0, 640.0)),
            ("Apply", Theme::light(), egui::vec2(1440.0, 900.0)),
        ] {
            dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
            dialog.tab = Tab::Style;
            let mut applied = None;
            let setup_theme = theme.clone();
            let mut harness = Harness::builder()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &setup_theme);
                })
                .with_size(size)
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &theme) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            assert_eq!(harness.query_all_by_label("Latest value line").count(), 5);
            // Main, signal, upper and lower. The middle guide keeps its default.
            for index in [0, 1, 2, 3] {
                harness
                    .query_all_by_label("Latest value line")
                    .nth(index)
                    .unwrap()
                    .click();
                harness.run();
            }
            assert!(
                egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                    .contains_rect(harness.get_by_label(action).rect())
            );
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            assert!(study.snapshot_settings() == before);
            if action == "Apply" {
                let edit = applied.unwrap();
                study.apply_settings(&edit.inputs, edit.settings).unwrap();
            } else {
                assert!(applied.is_none());
            }
        }
        study.calculate(&bars);
        let edited = study.settings();
        let json = serde_json::to_value(&edited).unwrap();
        assert_eq!(json["price_line_plots"], serde_json::json!([0, 1]));
        for (index, enabled) in [(0, true), (1, true), (2, false)] {
            assert_eq!(json["levels"][index]["price_line"], enabled);
            assert_eq!(edited.levels[index].visible, defaults.levels[index].visible);
        }
        assert_eq!(edited.untagged_plots, defaults.untagged_plots);
        let after = study.snapshot_settings();
        let saved = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        let mut loaded = serde_json::from_value::<StudyTemplate>(saved.clone())
            .unwrap()
            .create()
            .unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), edited);
        study.restore_settings(&before).unwrap();
        assert_eq!(study.settings(), defaults);
        study.restore_settings(&after).unwrap();
        assert_eq!(study.settings(), edited);
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(study.clone_box());
        chart.user_action(|chart| {
            chart
                .indicator_mut(id)
                .unwrap()
                .apply_settings(&[], defaults.clone())
                .unwrap();
        });
        assert!(chart.undo());
        assert_eq!(
            chart
                .indicators()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
                .settings(),
            edited
        );
        assert!(chart.redo());
        assert_eq!(
            chart
                .indicators()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
                .settings(),
            defaults
        );

        // Independent hand values at bar 8: SMI=3400/81, signal=12100/243.
        // A 200 px pane from -100 to 100 maps a value v to y=100-v.
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 200.0));
        for (plots, guides, expected) in [
            (vec![], vec![], vec![]),
            (vec![0], vec![], vec![3400.0 / 81.0]),
            (vec![1], vec![], vec![12100.0 / 243.0]),
            (vec![], vec![0], vec![40.0]),
            (vec![], vec![1], vec![-40.0]),
            (
                vec![0, 1],
                vec![0, 1],
                vec![3400.0 / 81.0, 12100.0 / 243.0, 40.0, -40.0],
            ),
        ] {
            for (inverted, visible) in [(false, true), (true, true), (false, false), (true, false)]
            {
                let mut settings = edited.clone();
                settings.price_line_plots = plots.clone();
                settings.untagged_plots = vec![0, 1];
                for (index, level) in settings.levels.iter_mut().enumerate() {
                    level.price_line = guides.contains(&index);
                    level.visible = visible;
                }
                study.apply_settings(&[], settings).unwrap();
                let price = PriceMap::new(
                    PriceTransform::default(),
                    PriceRange::new(-100.0, 100.0),
                    0.0,
                    200.0,
                    inverted,
                );
                let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                    crate::chart::indicators::plots::paint_price_lines(
                        &ui.painter().with_clip_rect(rect),
                        &study,
                        &price,
                    );
                });
                let mut rows: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Mesh(mesh) if !mesh.vertices.is_empty() => {
                            let bounds = mesh.calc_bounds();
                            (bounds.width() >= 200.0 && bounds.height() <= 1.0)
                                .then_some(bounds.center().y)
                        }
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                let mut wanted: Vec<_> = expected
                    .iter()
                    .map(|value| {
                        if inverted {
                            100.0 + value
                        } else {
                            100.0 - value
                        }
                    })
                    .collect();
                rows.sort_by(f32::total_cmp);
                wanted.sort_by(f64::total_cmp);
                assert_eq!(
                    rows.len(),
                    wanted.len(),
                    "plots={plots:?}, guides={guides:?}, visible={visible}"
                );
                for (got, want) in rows.iter().zip(wanted) {
                    assert!(
                        (f64::from(*got) - want).abs() <= 0.5,
                        "{rows:?} vs {expected:?}"
                    );
                }
            }
        }
        // Settings predating these switches keep every new guide line disabled.
        let mut older = saved;
        for level in older["settings"]["levels"].as_array_mut().unwrap() {
            level.as_object_mut().unwrap().remove("price_line");
        }
        let older = serde_json::from_value::<StudyTemplate>(older)
            .unwrap()
            .create()
            .unwrap();
        let json = serde_json::to_value(older.settings()).unwrap();
        assert!(
            json["levels"]
                .as_array()
                .unwrap()
                .iter()
                .all(|level| level["price_line"] == false)
        );
    }

    /// Profile style inputs preview and apply with the style settings; cancellation restores them.
    #[test]
    fn profile_styles_preview_cancel_and_apply() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut chart = crate::widget::test_frames::chart(&[10.0, 11.0], &[12.0, 13.0]);
        let id = chart.add_indicator(Box::new(crate::studies::VolProfileSession::default()));
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        let mut applied = None;
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui(|ui| {
                if let Some(edit) =
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                {
                    applied = Some(edit);
                }
            });
        harness.run();
        assert!(harness.query_by_label("Histogram").is_none());
        harness.get_by_label("Style").click();
        harness.run();
        for label in ["Histogram", "Up", "POC colour"] {
            assert!(harness.query_by_label(label).is_some(), "{label}");
        }
        harness.get_by_label("Histogram").click();
        harness.run();
        harness.get_by_label("Apply").click();
        harness.run();
        drop(harness);
        let edit = applied.unwrap();
        chart
            .indicator_mut(id)
            .unwrap()
            .apply_settings(&edit.inputs, edit.settings)
            .unwrap();
        let value = |chart: &crate::widget::Chart| {
            chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .inputs()
                .into_iter()
                .find(|input| input.id == "show_rows")
                .unwrap()
                .value
        };
        assert_eq!(value(&chart), InputValue::Toggle(false));
        assert!(dialog.open_for_chart(&chart, id));
        dialog.tab = Tab::Style;
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui(|ui| {
                let _ = dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
            });
        harness.run();
        harness.get_by_label("Histogram").click();
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
        drop(harness);
        assert_eq!(value(&chart), InputValue::Toggle(false));
    }

    /// Studies preview real inputs and independent guide styles, then cancel or commit
    /// as one undoable edit. Reference values use rational EMA, SMA and Wilder calculations.
    #[test]
    fn study_preview_cancel_apply_and_stream_restore() {
        use crate::model::{Bar, BarData, PriceSource};
        use crate::studies::{IndicatorFactory, StudySource, StudyTemplate};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        // Volume cases use highs of 20, lows of zero and volumes 1..=9. At bar 7 the
        // three-bar CMF is (3 + 1.4 + 4.8)/21 = 46/105; ADL sums to 13.
        // EFI(3) seeds from forces 4, -3, 12 (mean 13/3), then uses alpha 1/2.
        // SMI(3, 2, 2, 2) seeds each EMA from two inputs, then uses alpha 2/3. Its first
        // SMI is 100/17 on bar 4 and its first signal is (100/17 + 800/73)/2 = 10450/1241.
        let cases: [(&str, [&[f64]; 3]); 8] = [
            (
                "SMI",
                [
                    &[650.0 / 127.0, -89624350.0 / 72026399.0],
                    &[-1025.0 / 59.0, -543351800.0 / 33461083.0],
                    &[91900.0 / 4967.0, 3451318664800.0 / 498603597783.0],
                ],
            ),
            (
                "Stochastic",
                [
                    &[925.0 / 21.0, 865.0 / 21.0],
                    &[100.0 / 3.0, 215.0 / 6.0],
                    &[125.0 / 2.0, 575.0 / 12.0],
                ],
            ),
            (
                "StochRSI",
                [
                    &[15370.0 / 369.0, 860855.0 / 21402.0],
                    &[38425.0 / 1269.0, 1270975.0 / 36801.0],
                    &[101875.0 / 1269.0, 70150.0 / 1269.0],
                ],
            ),
            ("A/D", [&[13.0], &[57.0 / 5.0], &[177.0 / 10.0]]),
            ("CMF", [&[46.0 / 105.0], &[38.0 / 105.0], &[109.0 / 240.0]]),
            (
                "Chaikin Oscillator",
                [
                    &[387487.0 / 279936.0],
                    &[1564187.0 / 1399680.0],
                    &[15412753.0 / 8398080.0],
                ],
            ),
            (
                "Force Index",
                [&[293.0 / 24.0], &[101.0 / 24.0], &[749.0 / 48.0]],
            ),
            (
                "PVT",
                [
                    &[36919.0 / 12012.0],
                    &[20903.0 / 12012.0],
                    &[44069.0 / 12012.0],
                ],
            ),
        ];
        for (name, expected) in cases {
            let oscillator = matches!(name, "SMI" | "Stochastic" | "StochRSI");
            let zero_guide = matches!(name, "CMF" | "Chaikin Oscillator" | "Force Index");
            let bar = |i, p| {
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    p + if i % 2 == 0 { 1.0 } else { -0.5 },
                    if oscillator { p + 2.0 } else { 20.0 },
                    if oscillator { p - 1.0 } else { 0.0 },
                    p,
                    if oscillator { 1.0 } else { (i + 1) as f64 },
                )
            };
            let mut bars: Vec<_> = [10.0, 12.0, 11.0, 14.0, 13.0, 15.0, 12.0, 16.0]
                .into_iter()
                .enumerate()
                .map(|(i, p)| bar(i as i64, p))
                .collect();
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min1);
            let id = chart.add_indicator(IndicatorFactory::new().create(name).unwrap());
            let before = chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .snapshot_settings();
            let defaults = chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .settings();
            assert_eq!(
                defaults.levels.len(),
                if oscillator {
                    3
                } else {
                    usize::from(zero_guide)
                },
                "{name}"
            );
            assert_eq!(defaults.fill_between_levels, oscillator);
            if oscillator {
                assert_eq!(defaults.precision, (name != "SMI").then_some(2));
            }
            if !oscillator {
                assert_eq!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .value_format(),
                    if name == "CMF" {
                        crate::scales::StudyFormat::Fixed(2)
                    } else {
                        crate::scales::StudyFormat::Volume
                    },
                    "{name} units"
                );
            }
            if zero_guide {
                let guide = defaults.levels[0];
                assert_eq!(guide.value, None);
                assert_eq!(guide.color, crate::studies::palette::GRAY);
                assert_eq!(guide.pattern, LineStyle::Dashed);
                assert_eq!(guide.width, 1.0);
                assert!(guide.visible);
            }
            assert!(defaults.price_line_plots.is_empty());
            let mut edited = defaults.clone();
            if oscillator {
                edited.levels[0].value = Some(85.0);
                edited.levels[0].pattern = LineStyle::Solid;
                edited.levels[0].width = 3.0;
                edited.levels[0].color = egui::Color32::RED;
                edited.levels[1].value = Some(15.0);
                edited.levels[1].pattern = LineStyle::Dotted;
                edited.levels[1].width = 2.0;
                edited.levels[1].visible = false;
                edited.levels[2].value = Some(120.0);
                edited.level_fill_color = egui::Color32::from_rgba_unmultiplied(20, 120, 80, 60);
            } else if zero_guide {
                edited.levels[0].value = Some(0.25);
                edited.levels[0].pattern = LineStyle::Dotted;
                edited.levels[0].width = 3.0;
                edited.levels[0].color = egui::Color32::RED;
                edited.levels[0].visible = false;
            }
            edited.plots[0].plot_type = PlotType::StepLine;
            if name == "SMI" {
                let mut json = serde_json::to_value(&edited).unwrap();
                assert_eq!(json["gradients"].as_array().map(Vec::len), Some(2));
                assert_eq!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .inputs()
                        .iter()
                        .filter(|i| matches!(i.value, InputValue::Length(_)))
                        .count(),
                    3
                );
                json["gradients"][0]["colors"] =
                    serde_json::json!([[20, 40, 80, 100], [10, 20, 30, 50]]);
                json["gradients"][1]["colors"] =
                    serde_json::json!([[80, 20, 40, 120], [0, 0, 0, 0]]);
                json["gradients"][1]["visible"] = false.into();
                edited = serde_json::from_value(json).unwrap();
            }
            let value_line = usize::from(oscillator);
            edited.price_line_plots = vec![value_line];
            if !oscillator {
                edited.untagged_plots = vec![0];
                edited.plots[0].width = 2.0;
                edited.plots[0].color = egui::Color32::BLUE;
                edited.precision = Some(3);
            }
            let mut dialog = IndicatorSettingsDialog::default();
            for (action, theme, size) in [
                ("Cancel", Theme::light(), egui::vec2(320.0, 450.0)),
                ("Cancel", Theme::dark(), egui::vec2(320.0, 450.0)),
                ("Apply", Theme::dark(), egui::vec2(1440.0, 900.0)),
            ] {
                assert!(dialog.open_for_chart(&chart, id));
                dialog.tab = Tab::Style;
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    if matches!(input.value, InputValue::Length(_)) {
                        input.value = InputValue::Length(
                            if matches!(
                                input.id.as_str(),
                                "k_period" | "stoch_period" | "period" | "slow_length"
                            ) {
                                3
                            } else {
                                2
                            },
                        );
                    }
                }
                chart.drain_events().for_each(drop);
                let mut applied = None;
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .with_size(size)
                    .build_ui(|ui| {
                        chart.show(ui);
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                drop(harness);
                let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
                assert_eq!(study.settings(), edited);
                if oscillator {
                    assert_eq!(study.level_fill_indices(), Some([0, 1]));
                    assert!(!study.plot_price_line(0));
                } else {
                    assert!(!study.plot_tagged(0));
                }
                assert!(study.plot_price_line(value_line));
                if zero_guide {
                    assert_eq!(study.level_stroke(0, 0.25), (LineStyle::Dotted, 3.0));
                    assert_eq!(study.pane().levels[0].0, 0.25);
                    assert_eq!(study.pane().levels[0].1, egui::Color32::TRANSPARENT);
                }
                for (line, value) in expected[0].iter().enumerate() {
                    assert!(
                        (study.values().value(line, 7).unwrap() - value).abs() < 1e-9,
                        "{name} line {line}"
                    );
                }
                assert!(!chart.undo(), "preview must not enter history");
                assert!(
                    !chart.drain_events().any(|event| matches!(event,
                        crate::widget::ChartEvent::Study { id: study, .. } if study == id)),
                    "{name}: preview reported a study change"
                );
                let setup_theme = theme.clone();
                let mut harness = Harness::builder()
                    .with_context_setup(move |ctx| {
                        egui_extras::install_image_loaders(ctx);
                        crate::theme::apply_to_egui(ctx, &setup_theme);
                    })
                    .with_size(size)
                    .build_ui(|ui| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &theme, &mut chart)
                        {
                            applied = Some(edit);
                        }
                    });
                harness.run();
                let guide_captions: &[&str] = if !oscillator {
                    if zero_guide {
                        &[
                            "Zero",
                            "Level value",
                            "Level colour",
                            "Line pattern",
                            "Line width",
                        ]
                    } else {
                        &[]
                    }
                } else {
                    &[
                        if name == "SMI" {
                            "Upper guide"
                        } else {
                            "Overbought"
                        },
                        if name == "SMI" {
                            "Lower guide"
                        } else {
                            "Oversold"
                        },
                        "Middle guide",
                        "Fill colour",
                    ]
                };
                for caption in guide_captions
                    .iter()
                    .copied()
                    .chain(["Latest value line"])
                    .chain(
                        (name == "SMI")
                            .then_some([
                                "Upper shading",
                                "Lower shading",
                                "First colour",
                                "Second colour",
                            ])
                            .into_iter()
                            .flatten(),
                    )
                {
                    assert!(
                        harness.query_all_by_label(caption).next().is_some(),
                        "{name}: {caption}"
                    );
                }
                assert!(
                    egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                        .contains_rect(harness.get_by_label(action).rect())
                );
                harness.get_by_label(action).click();
                harness.run();
                drop(harness);
                assert!(
                    chart
                        .indicators()
                        .find(|(i, _)| *i == id)
                        .unwrap()
                        .1
                        .snapshot_settings()
                        == before
                );

                assert!(
                    !chart.drain_events().any(|event| matches!(event,
                        crate::widget::ChartEvent::Study { id: study, .. } if study == id)),
                    "{name}: {action} reported the preview"
                );
                if action == "Cancel" {
                    assert!(applied.is_none());
                } else {
                    let edit = applied.unwrap();
                    chart.user_action(|chart| {
                        chart
                            .indicator_mut(id)
                            .unwrap()
                            .apply_settings(&edit.inputs, edit.settings)
                            .unwrap()
                    });
                }
            }
            assert!(chart.undo());
            assert!(
                chart
                    .indicators()
                    .find(|(i, _)| *i == id)
                    .unwrap()
                    .1
                    .snapshot_settings()
                    == before
            );
            assert!(chart.redo());
            let study = chart.indicator_mut(id).unwrap();
            study.calculate(&bars);
            bars[7] = bar(7, 14.0);
            study.update(&bars, 7);
            for (line, value) in expected[1].iter().enumerate() {
                assert!((study.values().value(line, 7).unwrap() - value).abs() < 1e-9);
            }
            bars.push(bar(8, 17.0));
            study.update(&bars, 8);
            for (line, value) in expected[2].iter().enumerate() {
                assert!((study.values().value(line, 8).unwrap() - value).abs() < 1e-9);
            }
            let saved = serde_json::to_string(&StudyTemplate::from_study(study)).unwrap();
            let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
                .unwrap()
                .create()
                .unwrap();
            loaded.calculate(&bars);
            assert_eq!(loaded.settings(), edited);
            for line in 0..expected[2].len() {
                for i in 0..bars.len() {
                    assert_eq!(
                        loaded.values().value(line, i),
                        study.values().value(line, i)
                    );
                }
            }
            if matches!(name, "CMF" | "Force Index") {
                // Saved before the zero guide, with no levels: it stays hidden until shown.
                let mut older = serde_json::to_value(StudyTemplate::from_study(study)).unwrap();
                older["settings"]["levels"] = serde_json::json!([]);
                let older = serde_json::from_value::<StudyTemplate>(older)
                    .unwrap()
                    .create()
                    .unwrap();
                let mut hidden = defaults.levels.clone();
                hidden[0].visible = false;
                assert_eq!(older.settings().levels, hidden, "{name}");
                assert_eq!(older.pane().levels[0].1, egui::Color32::TRANSPARENT);
                assert_eq!(older.settings().plots, edited.plots);
            }
            if name == "StochRSI" {
                loaded
                    .set_input(
                        "source",
                        InputValue::Source(StudySource::Price(PriceSource::Open)),
                    )
                    .unwrap();
                loaded
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                loaded.calculate(&bars);
                // Alternating open/close changes give this independent Wilder/SMA result.
                assert!((loaded.plot_value(0, 10).unwrap() - 66.0).abs() < 1e-9);
            }
            if matches!(name, "Force Index" | "PVT") {
                loaded
                    .set_input(
                        "source",
                        InputValue::Source(StudySource::Price(PriceSource::Open)),
                    )
                    .unwrap();
                loaded
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                loaded.calculate(&bars);
                let want = if name == "Force Index" {
                    487.0 / 24.0
                } else {
                    66778696.0 / 18027009.0
                };
                assert!((loaded.plot_value(0, 10).unwrap() - want).abs() < 1e-9);
            }
            let mut hidden = loaded.settings();
            hidden.fill_between_levels = false;
            loaded.apply_settings(&[], hidden).unwrap();
            assert!(!loaded.pane().fill_between_levels);
            assert_eq!(loaded.level_fill_color(), edited.level_fill_color);
        }
    }

    /// Recolouring a CMF line in the Style tab recolours its Below zero state while that
    /// state still shows the line colour, and keeps a Below zero colour of its own.
    #[test]
    fn style_tab_line_colour_carries_matching_variant() {
        use crate::studies::IndicatorFactory;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};

        let own = egui::Color32::from_rgb(200, 10, 10);
        for preset in [None, Some(own)] {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            let id = chart.add_indicator(IndicatorFactory::new().create("CMF").unwrap());
            if let Some(color) = preset {
                let study = chart.indicator_mut(id).unwrap();
                let mut settings = study.settings();
                settings.plot_variants[0][0].color = color;
                study.apply_settings(&[], settings).unwrap();
            }
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            dialog.tab = Tab::Style;
            let mut edit = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                // egui's colour popup labels its copy button with an emoji.
                .allow_missing_glyphs()
                .build_ui(|ui| {
                    if let Some(applied) = dialog.show(ui.ctx(), &Theme::dark()) {
                        edit = Some(applied);
                    }
                });
            harness.run();
            // The line's well comes first; its Below zero well follows.
            harness
                .query_all_by_role(Role::ColorWell)
                .next()
                .unwrap()
                .click();
            harness.run();
            harness.get_by_label("R").set_value_accesskit(10.0);
            harness.run();
            harness.get_by_label("Apply").click();
            harness.run();
            drop(harness);
            let edit = edit.unwrap();
            let line = edit.settings.plots[0].color;
            assert_eq!(line.r(), 10, "{preset:?}");
            let study = chart.indicator_mut(id).unwrap();
            study.apply_settings(&edit.inputs, edit.settings).unwrap();
            assert_eq!(
                study.settings().plot_variants[0][0].color,
                preset.unwrap_or(line),
                "{preset:?}"
            );
        }
    }

    /// CRSI declares its guides so the shared editor can stage, cancel, save and undo them.
    #[test]
    fn crsi_bands_and_calculation_survive_edits_and_restore() {
        use crate::studies::{IndicatorFactory, StudyTemplate, palette};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study =
            ConfiguredStudy::new(IndicatorFactory::new().create("Connors RSI").unwrap());
        let defaults = study.settings();
        assert_eq!(
            study.pane().levels,
            [
                (70.0, palette::MUTED, "Upper guide"),
                (30.0, palette::MUTED, "Lower guide"),
            ]
        );
        assert!(defaults.fill_between_levels);
        assert_eq!(
            defaults.level_fill_color,
            palette::LIGHT_BLUE.gamma_multiply_u8(26)
        );
        assert!(defaults.price_line_plots.is_empty());
        assert_eq!(
            (defaults.plots[0].width, defaults.plots[0].plot_type),
            (1.0, PlotType::Line)
        );
        for level in &defaults.levels {
            assert_eq!(
                (level.width, level.pattern, level.visible),
                (1.0, LineStyle::Dashed, true)
            );
        }
        let before = study.snapshot_settings();
        let mut edited = defaults.clone();
        for (level, (value, color, pattern, width, visible)) in edited.levels.iter_mut().zip([
            (80.0, egui::Color32::RED, LineStyle::Solid, 3.0, false),
            (20.0, egui::Color32::GREEN, LineStyle::Dotted, 2.0, true),
        ]) {
            level.value = Some(value);
            level.color = color;
            level.pattern = pattern;
            level.width = width;
            level.visible = visible;
        }
        edited.level_fill_color = egui::Color32::from_rgba_unmultiplied(80, 120, 160, 64);
        edited.price_line_plots = vec![0];
        edited.precision = Some(4);
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.tab = Tab::Style;
        dialog.edit.as_mut().unwrap().settings = edited.clone();
        let mut applied = None;
        for (action, theme, size) in [
            ("Cancel", Theme::dark(), egui::vec2(360.0, 640.0)),
            ("Cancel", Theme::light(), egui::vec2(360.0, 640.0)),
            ("Apply", Theme::light(), egui::vec2(1440.0, 900.0)),
        ] {
            let setup_theme = theme.clone();
            let mut harness = Harness::builder()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &setup_theme);
                })
                .with_size(size)
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &theme) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            for caption in [
                "Upper guide",
                "Lower guide",
                "Fill between levels",
                "Latest value line",
                "Fill colour",
            ] {
                assert!(
                    harness.query_all_by_label(caption).next().is_some(),
                    "{caption}"
                );
            }
            assert!(harness.query_all_by_label("Middle guide").next().is_none());
            assert!(
                egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                    .contains_rect(harness.get_by_label(action).rect())
            );
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            assert!(!dialog.is_open());
            assert!(study.snapshot_settings() == before);
            if action == "Cancel" {
                assert!(applied.is_none());
                dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
                dialog.tab = Tab::Style;
                dialog.edit.as_mut().unwrap().settings = edited.clone();
                for input in &mut dialog.inputs {
                    if matches!(
                        input.id.as_str(),
                        "rsi_period" | "streak_period" | "rank_period"
                    ) {
                        input.value = InputValue::Length(2);
                    }
                }
            }
        }
        let applied = applied.unwrap();
        study
            .apply_settings(&applied.inputs, applied.settings)
            .unwrap();
        assert_eq!(study.settings(), edited);
        assert_eq!(study.pane().levels[0].1, egui::Color32::TRANSPARENT);
        assert_eq!(study.level_style(20.0), LineStyle::Dotted);
        assert_eq!(study.level_width(20.0), 2.0);
        assert!(study.plot_price_line(0));
        let mut bars: Vec<_> = [100.0, 101.0, 102.0, 101.0, 100.0, 100.0]
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                crate::model::Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    p,
                    p,
                    p,
                    p,
                    1.0,
                )
            })
            .collect();
        study.calculate(&bars);
        // Wilder RSI(2) price 25, streak 1900/29, and return rank 100 give 5525/87.
        assert!((study.values().value(0, 5).unwrap() - 5525.0 / 87.0).abs() < 1e-9);
        bars[5].close = 101.0;
        study.update(&bars, 5);
        assert!((study.values().value(0, 5).unwrap() - 17425.0 / 222.0).abs() < 1e-9);
        bars.push(crate::model::Bar::new(
            chrono::DateTime::from_timestamp(360, 0).unwrap(),
            102.0,
            102.0,
            102.0,
            102.0,
            1.0,
        ));
        study.update(&bars, 6);
        assert!((study.values().value(0, 6).unwrap() - 45025.0 / 636.0).abs() < 1e-9);
        let saved = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
        let mut loaded = serde_json::from_str::<StudyTemplate>(&saved)
            .unwrap()
            .create()
            .unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), edited);
        for bar in 2..bars.len() {
            assert_eq!(study.values().value(0, bar), loaded.values().value(0, bar));
        }
        let after = study.snapshot_settings();
        study
            .set_input(
                "source",
                InputValue::Source(crate::studies::StudySource::Price(
                    crate::model::PriceSource::Open,
                )),
            )
            .unwrap();
        study
            .set_input("plot_offset", InputValue::Integer(2))
            .unwrap();
        study.calculate(&bars);
        assert!((study.plot_value(0, 7).unwrap() - 5525.0 / 87.0).abs() < 1e-9);
        study.restore_settings(&after).unwrap();
        let mut hidden = edited.clone();
        hidden.fill_between_levels = false;
        study.apply_settings(&[], hidden).unwrap();
        assert!(!study.pane().fill_between_levels);
        assert_eq!(study.level_fill_color(), edited.level_fill_color);
        study.restore_settings(&before).unwrap();
        assert_eq!(study.settings(), defaults);
        study.restore_settings(&after).unwrap();
        assert_eq!(study.settings(), edited);
        // A saved study without level fields restores without the guides and band it did not
        // draw; shown, they are the declared ones.
        let mut older = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        for key in ["levels", "fill_between_levels", "level_fill_color"] {
            older["settings"].as_object_mut().unwrap().remove(key);
        }
        let older = serde_json::from_value::<StudyTemplate>(older)
            .unwrap()
            .create()
            .unwrap();
        let pane = older.pane();
        assert!(
            pane.levels
                .iter()
                .all(|level| level.1 == egui::Color32::TRANSPARENT)
        );
        assert!(!pane.fill_between_levels);
        let mut shown = older.settings();
        for level in &mut shown.levels {
            level.visible = true;
        }
        shown.fill_between_levels = true;
        assert_eq!(
            (shown.levels, shown.level_fill_color),
            (defaults.levels, defaults.level_fill_color)
        );
    }

    #[test]
    fn ao_presentation_saves_cancels_and_restores_across_gaps() {
        use crate::studies::{AwesomeOscillator, StudyTemplate};
        let bars: Vec<_> = [1.0, 2.0, 4.0, f64::NAN, 3.0, 1.0, 4.0, 2.0]
            .into_iter()
            .map(|p| {
                crate::model::Bar::new("2026-01-01T00:00:00Z".parse().unwrap(), p, p, p, p, 1.0)
            })
            .collect();
        let mut study = ConfiguredStudy::new(Box::new(AwesomeOscillator::new(2, 3)));
        study.calculate(&bars);
        let before = study.snapshot_settings();
        let mut edited = serde_json::to_value(study.settings()).unwrap();
        edited["price_line_plots"] = serde_json::json!([0, 99, 0]);
        edited["untagged_plots"] = serde_json::json!([0]);
        edited["plot_variants"] = serde_json::json!([[{
            "name": "Decreasing bars", "color": [191, 71, 17, 255], "width": 5.0
        }]]);
        edited["background"] = serde_json::json!([20, 40, 60, 16]);
        edited["background_visible"] = false.into();
        edited["plots"][0]["color"] = serde_json::json!([17, 71, 191, 255]);
        edited["plots"][0]["width"] = 2.0.into();
        edited["plots"][0]["visible"] = false.into();
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.tab = Tab::Style;
        dialog.edit.as_mut().unwrap().settings = serde_json::from_value(edited.clone()).unwrap();
        let ctx = egui::Context::default();
        let mut cancel_at = None;
        for pressed in [None, None, Some(true), Some(false)] {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    events: pressed.map_or_else(Vec::new, |pressed| {
                        let pos = cancel_at.expect("Cancel button is visible");
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    }),
                    ..Default::default()
                },
                |ui| {
                    assert!(dialog.show(ui.ctx(), &Theme::dark()).is_none());
                },
            );
            cancel_at = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Cancel" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
        }
        assert!(!dialog.is_open());
        assert!(study.snapshot_settings() == before);
        study
            .apply_settings(&[], serde_json::from_value(edited).unwrap())
            .unwrap();
        study.calculate(&bars);
        let applied = study.snapshot_settings();
        let saved = serde_json::to_value(StudyTemplate::from_study(&study)).unwrap();
        assert_eq!(
            saved["settings"]["price_line_plots"],
            serde_json::json!([0])
        );
        assert_eq!(saved["settings"]["plot_variants"][0][0]["width"], 5.0);
        assert_eq!(saved["settings"]["background_visible"], false);
        let template: StudyTemplate = serde_json::from_value(saved).unwrap();
        let mut loaded = template.create().unwrap();
        loaded.calculate(&bars);
        assert_eq!(loaded.settings(), study.settings());
        assert!(loaded.values().value(0, 3).is_none());
        assert!(loaded.values().value(0, 5).is_none());
        // At bar 7: (4 + 2)/2 - (1 + 4 + 2)/3 = 2/3, recovering after the gap.
        assert!((loaded.values().value(0, 7).unwrap() - 2.0 / 3.0).abs() < 1e-12);
        study.restore_settings(&before).unwrap();
        study.calculate(&bars);
        assert!(study.snapshot_settings() == before);
        study.restore_settings(&applied).unwrap();
        study.calculate(&bars);
        assert_eq!(study.settings(), loaded.settings());
        // Saved presentation predating these controls keeps the old widths and no new tint or line.
        let mut older = serde_json::to_value(template).unwrap();
        for key in [
            "price_line_plots",
            "plot_variants",
            "background",
            "background_visible",
            "fills",
        ] {
            older["settings"].as_object_mut().unwrap().remove(key);
        }
        let older: StudyTemplate = serde_json::from_value(older).unwrap();
        let older = older.create().unwrap();
        let older = serde_json::to_value(older.settings()).unwrap();
        assert_eq!(older["price_line_plots"], serde_json::json!([]));
        assert!(older["background"].is_null());
        assert_eq!(older["plots"][0]["width"], 2.0);
    }

    #[test]
    fn dialog_follows_the_window_when_it_shrinks() {
        for theme in [Theme::light(), Theme::dark()] {
            for (name, tab) in [
                ("MA Ribbon", None),
                ("MA Ribbon", Some(Tab::Inputs)),
                ("MA Ribbon", Some(Tab::Style)),
                ("MA Ribbon", Some(Tab::Visibility)),
                ("Vol Profile FR", Some(Tab::Inputs)),
            ] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                let study = crate::studies::IndicatorFactory::new()
                    .create(name)
                    .unwrap();
                let mut dialog = IndicatorSettingsDialog::default();
                dialog.open(SeriesId(2), study.as_ref(), Some(Timeframe::Min1));
                let mut browser = super::super::IndicatorDialog::new();
                browser.open();
                if let Some(tab) = tab {
                    dialog.tab = tab;
                }
                for size in [
                    egui::vec2(1440.0, 900.0),
                    egui::vec2(320.0, 360.0),
                    egui::vec2(600.0, 300.0),
                ] {
                    let size = if tab.is_none() {
                        egui::vec2(size.x.max(600.0), size.y.max(500.0))
                    } else {
                        size
                    };
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    for _ in 0..4 {
                        ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ui| {
                                if tab.is_some() {
                                    dialog.show(ui.ctx(), &theme);
                                } else {
                                    browser.show(ui.ctx(), &theme);
                                }
                            },
                        )
                        .drop_without_applying_deltas();
                    }
                    let shown = ctx
                        .memory(|m| {
                            m.area_rect(egui::Id::unique(if tab.is_some() {
                                "indicator_settings"
                            } else {
                                "indicator_dialog"
                            }))
                        })
                        .unwrap();
                    assert!(
                        screen.contains_rect(shown),
                        "{name} tab {}: {shown:?} outside {screen:?}",
                        tab.map(|tab| tab as u8).unwrap_or(3)
                    );
                }
            }
        }
    }

    /// Previewed smoothing keeps hidden inputs and follows the plots its type adds or removes.
    #[test]
    fn smoothing_preview_keeps_inputs_and_updates_plot_styles() {
        use crate::studies::RSI;
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study = RSI::default();
        study
            .set_input("smoothing_deviation", InputValue::Number(3.0))
            .unwrap();
        let mut dialog = IndicatorSettingsDialog::default();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(study));
        let before = chart
            .indicators()
            .find(|(i, _)| *i == id)
            .unwrap()
            .1
            .snapshot_settings();
        assert!(dialog.open_for_chart(&chart, id));
        let at = |id| {
            dialog
                .inputs
                .iter()
                .position(|input| input.id == id)
                .unwrap()
        };
        let (smoothing, deviation) = (at("smoothing"), at("smoothing_deviation"));
        for (choice, length_shown, deviation_shown, plots) in [
            (0, false, false, 1),
            (1, true, false, 2),
            (2, true, true, 4),
            (6, true, false, 2),
            (2, true, true, 4),
        ] {
            dialog.inputs[smoothing].value = InputValue::Choice(choice);
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::Vec2::new(1440.0, 900.0))
                .build_ui(|ui| {
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
                });
            harness.run();
            for (label, shown) in [
                ("Smoothing length", length_shown),
                ("BB StdDev", deviation_shown),
            ] {
                let found = harness.query_all_by_label(label).next().is_some();
                assert_eq!(found, shown, "{label} under choice {choice}");
            }
            drop(harness);
            assert_eq!(dialog.inputs[deviation].value, InputValue::Number(3.0));
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            assert_eq!(study.line_count(), plots);
            assert_eq!(dialog.edit.as_ref().unwrap().settings, study.settings());
            assert_eq!(dialog.line_names.len(), plots);
        }
        let mut applied = None;
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui(|ui| {
                if let Some(edit) =
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                {
                    applied = Some(edit);
                }
            });
        harness.run();
        harness.get_by_label("Apply").click();
        harness.run();
        drop(harness);
        let study = chart.indicator_mut(id).unwrap();
        assert!(study.snapshot_settings() == before);
        let edit = applied.unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();
        assert_eq!(study.line_count(), 4);

        let id = chart.add_indicator(Box::new(crate::studies::AdxBreakout::default()));
        assert!(dialog.open_for_chart(&chart, id));
        dialog
            .inputs
            .iter_mut()
            .find(|input| input.id == "threshold")
            .unwrap()
            .value = InputValue::Length(25);
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
        })
        .drop_without_applying_deltas();
        assert_eq!(dialog.levels[0].0, 25.0);
    }

    #[test]
    fn escape_discards_staged_inputs_and_presentation() {
        let study = ConfiguredStudy::new(Box::new(SMA::new(20)));
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(SeriesId(2), &study, Some(Timeframe::Min1));
        dialog.inputs[0].value = InputValue::Length(2);
        dialog.edit.as_mut().unwrap().settings.plots[0].visible = false;
        let ctx = egui::Context::default();
        for escape in [false, true] {
            let events = if escape {
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]
            } else {
                Vec::new()
            };
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(dialog.show(ui.ctx(), &Theme::dark()).is_none());
                },
            )
            .drop_without_applying_deltas();
        }
        assert!(!dialog.is_open());
        assert_eq!(study.inputs()[0].value, InputValue::Length(20));
        assert!(study.plot_style(0).visible);

        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(SMA::new(20)));
        chart.set_timeframe(Timeframe::Min1);
        let study = chart.indicator_mut(id).unwrap();
        let mut settings = study.settings();
        settings.hidden_intervals = vec![Timeframe::Hour1];
        study.apply_settings(&[], settings).unwrap();
        assert!(dialog.open_for_chart(&chart, id));
        dialog.edit.as_mut().unwrap().settings.plots[0].visible = false;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(
                dialog
                    .show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    .is_none()
            );
        })
        .drop_without_applying_deltas();
        assert!(
            !chart
                .indicators()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .plot_style(0)
                .visible
        );
        chart.set_timeframe(Timeframe::Hour1);
        assert!(chart.set_indicator_user_edit_enabled(id, false));
        assert!(
            dialog
                .show_preview_for_chart(&ctx, &Theme::dark(), &mut chart)
                .is_none()
        );
        assert!(!dialog.is_open());
        let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
        assert!(study.plot_style(0).visible);
        assert!(!study.user_edit_enabled());
        assert!(
            !study.is_visible(),
            "restore keeps the chart's current interval"
        );
        assert!(!dialog.open_for_chart(&chart, id));
        assert!(chart.set_indicator_user_edit_enabled(id, true));
        assert!(dialog.open_for_chart(&chart, id));
    }

    /// The Visibility tab shows a study menu choice as unit rows and edits them, custom
    /// intervals included: after Current interval only on 1h, ticking the minutes shows the
    /// study on 5min, also when settings saved before ranges hid 5min exactly; after Current
    /// interval and below, unticking the minutes hides it on a custom 7min. An interval saved
    /// hidden exactly is listed and shown again when ticked.
    #[test]
    fn visibility_tab_shows_menu_choices_and_edits_unit_ranges() {
        use crate::ui::context_menu::study::{IntervalRange, StudyContextMenuAction, apply};
        use egui::accesskit::Toggled;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let custom_7min = Timeframe::Custom(std::num::NonZeroU64::new(420).unwrap());
        for (range, saved_hidden, control, ticked, interval, shown) in [
            (
                IntervalRange::Only,
                &[Timeframe::Min5][..],
                "Minutes",
                false,
                Timeframe::Min5,
                true,
            ),
            (
                IntervalRange::AndBelow,
                &[][..],
                "Minutes",
                true,
                custom_7min,
                false,
            ),
            (
                IntervalRange::All,
                &[Timeframe::Min5][..],
                "5min",
                false,
                Timeframe::Min5,
                true,
            ),
        ] {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            chart.set_timeframe(Timeframe::Hour1);
            let id = chart.add_indicator(Box::new(SMA::new(2)));
            apply(&mut chart, id, &StudyContextMenuAction::Intervals(range));
            // Exact intervals as settings saved before interval ranges restore them.
            let study = chart.indicator_mut(id).unwrap();
            let mut settings = study.settings();
            settings.hidden_intervals = saved_hidden.to_vec();
            study.apply_settings(&[], settings).unwrap();

            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            dialog.tab = Tab::Visibility;
            let mut applied = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::Vec2::new(1440.0, 900.0))
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &Theme::dark()) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            let state = harness
                .get_by_label(control)
                .accesskit_node()
                .data()
                .toggled();
            let want = if ticked {
                Toggled::True
            } else {
                Toggled::False
            };
            assert_eq!(state, Some(want), "{range:?}: {control}");
            harness.get_by_label(control).click();
            harness.run();
            harness.get_by_label("Apply").click();
            harness.run();
            drop(harness);

            let edit = applied.unwrap();
            let study = chart.indicator_mut(id).unwrap();
            study.apply_settings(&edit.inputs, edit.settings).unwrap();
            for (at, visible) in [(Timeframe::Hour1, true), (interval, shown)] {
                chart.set_timeframe(at);
                let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
                assert_eq!(study.is_visible(), visible, "{range:?} on {at}");
            }
        }
    }

    /// Number fields use the declared arrow and drag increment, with 0.1 as the fallback.
    #[test]
    fn catalogue_number_fields_step_as_their_inputs_declare() {
        use crate::studies::IndicatorFactory;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let factory = IndicatorFactory::new();
        for (name, label, step) in [
            ("SuperTrend", "Factor", 0.01),
            ("RCI", "BB StdDev", 0.5),
            ("Volatility Stop", "Multiplier", 0.25),
            ("GK Vol", "Trading days per year", 0.1),
        ] {
            let mut study = factory.create(name).unwrap();
            if name == "RCI" {
                study.set_input("smoothing", InputValue::Choice(2)).unwrap();
            }
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            let id = chart.add_indicator(study);
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    dialog.show(ui.ctx(), &Theme::dark());
                });
            harness.run();
            assert_eq!(
                harness
                    .get_by_role_and_label(egui::accesskit::Role::SpinButton, label)
                    .accesskit_node()
                    .numeric_value_step(),
                Some(step),
                "{name} {label}"
            );
        }
    }

    /// A session start saved as 570 minutes shows as 09:30 in two fields that edit it, and the
    /// session's zone is picked from the zones the host set in place of the default list.
    #[test]
    fn session_start_and_zone_are_edited_as_a_time_and_a_listed_zone() {
        use crate::model::TimezoneId;
        use crate::studies::TradingSessions;
        use chrono::NaiveTime;
        use egui_kittest::{Harness, kittest::Queryable};

        let mut study = TradingSessions::new();
        study
            .set_input("start [0]", InputValue::Length(570))
            .unwrap();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let id = chart.add_indicator(Box::new(study));
        let mut dialog = IndicatorSettingsDialog::default();
        // Available without the `timezones` feature, where UTC also starts the default list.
        dialog.set_time_zones(vec![TimezoneId::fixed_offset(19_800).unwrap()]);
        assert!(dialog.open_for_chart(&chart, id));
        let mut edit = None;
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui(|ui| {
                if let Some(applied) = dialog.show(ui.ctx(), &Theme::dark()) {
                    edit = Some(applied);
                }
            });
        harness.run();
        let field = |harness: &Harness<'_>, label: &str| harness.get_by_label(label).value();
        assert_eq!(
            [
                field(&harness, "First session start hours"),
                field(&harness, "First session start minutes"),
            ],
            [Some("09".to_owned()), Some("30".to_owned())]
        );
        harness
            .get_by_label("First session start hours")
            .set_value_accesskit(10.0);
        harness.run();
        assert_eq!(
            field(&harness, "First session start hours").as_deref(),
            Some("10")
        );
        harness.get_by_label("First session time zone").click();
        harness.run();
        assert!(harness.query_by_label("UTC").is_none());
        harness.get_by_label("+05:30").click();
        harness.run();
        harness.get_by_label("Apply").click();
        harness.run();
        drop(harness);
        let edit = edit.unwrap();
        let expected = [
            (
                "start [0]",
                InputValue::TimeOfDay(NaiveTime::from_hms_opt(10, 30, 0).unwrap()),
            ),
            ("zone [0]", InputValue::TimeZone("+05:30".to_owned())),
        ];
        let study = chart.indicator_mut(id).unwrap();
        study.apply_settings(&edit.inputs, edit.settings).unwrap();
        let inputs = study.inputs();
        for (id, value) in expected {
            let edited = edit.inputs.iter().find(|(input, _)| input == id);
            assert_eq!(edited.map(|(_, value)| value), Some(&value), "{id}");
            let applied = inputs.iter().find(|input| input.id == id);
            assert_eq!(applied.map(|input| &input.value), Some(&value), "{id}");
        }
    }

    /// Other studies' outputs are offered only to the source the chart supplies: not to a custom
    /// study's other Source inputs, nor to the source of a study that declares histories.
    #[test]
    fn study_outputs_are_offered_only_to_a_supplied_source() {
        use crate::model::PriceSource;
        use crate::studies::{
            CustomIndicator, IndicatorValue, InputKind, RSI, StudyDataRequest, StudyInput,
            StudySource,
        };
        use egui_kittest::{Harness, kittest::Queryable};
        let price = |source| InputValue::Source(StudySource::Price(source));
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        chart.add_indicator(Box::new(RSI::new(14)));
        for (histories, combo, offered) in [
            (false, "Source", true),
            (false, "Basis", false),
            (true, "Source", false),
        ] {
            let study = CustomIndicator::new("Custom", |_| Vec::new())
                .with_inputs(
                    vec![
                        StudyInput::new(
                            "source",
                            "Source",
                            price(PriceSource::HL2),
                            InputKind::Source,
                        ),
                        StudyInput::new(
                            "basis",
                            "Basis",
                            price(PriceSource::OHLC4),
                            InputKind::Source,
                        ),
                    ],
                    |bars, _, _, _| vec![IndicatorValue::None; bars.len()],
                )
                .unwrap();
            let study = if histories {
                study.with_data_requests(|_| {
                    vec![StudyDataRequest {
                        symbol: "OTHER".into(),
                        timeframe: None,
                        metric: None,
                    }]
                })
            } else {
                study
            };
            let id = chart.add_indicator(Box::new(study));
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                });
            harness.run();
            harness.get_by_label(combo).click();
            harness.run();
            assert_eq!(
                harness.query_by_label("RSI: RSI(14)").is_some(),
                offered,
                "{combo}, histories {histories}"
            );
        }
    }

    /// A wrapped source keeps its tab and condition, retains its hidden value and applies to
    /// the calculation. Both tabs offer the chart's other study outputs.
    #[test]
    fn custom_source_keeps_its_tab_and_condition() {
        use crate::model::{Bar, BarData, PriceSource};
        use crate::studies::{CustomIndicator, IndicatorValue, RSI, StudySource};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = vec![Bar::new(
            chrono::DateTime::from_timestamp(0, 0).unwrap(),
            10.0,
            14.0,
            8.0,
            12.0,
            1.0,
        )];
        let price = |source| InputValue::Source(StudySource::Price(source));
        for style in [false, true] {
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min1);
            chart.add_indicator(Box::new(RSI::new(14)));
            let mut source = StudyInput::new(
                "source",
                "Source",
                price(PriceSource::HL2),
                InputKind::Source,
            )
            .shown_when("enabled", vec![1]);
            if style {
                source = source.in_style_tab();
            }
            let study = CustomIndicator::new("Custom", |_| Vec::new())
                .with_inputs(
                    vec![
                        StudyInput::new(
                            "enabled",
                            "Enabled",
                            InputValue::Toggle(false),
                            InputKind::Toggle,
                        ),
                        source,
                    ],
                    |_, _, source, _| source.iter().map(|v| IndicatorValue::Single(*v)).collect(),
                )
                .unwrap();
            let id = chart.add_indicator(Box::new(study));
            let study = chart.indicator_mut(id).unwrap();
            study.calculate(&bars);
            // HL2 = (14 + 8) / 2 = 11; Open below will read 10.
            assert_eq!(study.values().value(0, 0), Some(11.0));
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            for tab in [Tab::Inputs, Tab::Style] {
                dialog.tab = tab;
                let mut harness = Harness::builder()
                    .with_context_setup(egui_extras::install_image_loaders)
                    .with_size(egui::vec2(1440.0, 900.0))
                    .build_ui(|ui| {
                        let _ = dialog.show(ui.ctx(), &Theme::dark());
                    });
                harness.run();
                assert!(
                    harness.query_by_label("Source").is_none(),
                    "{style} {tab:?}"
                );
            }
            dialog.tab = Tab::Inputs;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                });
            harness.run();
            harness.get_by_label("Enabled").click();
            harness.run();
            drop(harness);
            assert_eq!(
                dialog
                    .inputs
                    .iter()
                    .find(|input| input.id == "source")
                    .unwrap()
                    .value,
                price(PriceSource::HL2)
            );
            dialog.tab = if style { Tab::Inputs } else { Tab::Style };
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                });
            harness.run();
            assert!(harness.query_by_label("Source").is_none());
            drop(harness);
            dialog.tab = if style { Tab::Style } else { Tab::Inputs };
            let mut applied = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    if let Some(edit) = dialog.show(ui.ctx(), &Theme::dark()) {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness.get_by_label("Source").click();
            harness.run();
            assert!(harness.query_by_label("RSI: RSI(14)").is_some());
            harness.get_by_label("Open").click();
            harness.run();
            harness.get_by_label("Apply").click();
            harness.run();
            drop(harness);
            let edit = applied.unwrap();
            for (id, value) in [
                ("enabled", InputValue::Toggle(true)),
                ("source", price(PriceSource::Open)),
            ] {
                assert_eq!(
                    edit.inputs
                        .iter()
                        .find(|(input, _)| input == id)
                        .map(|(_, value)| value),
                    Some(&value)
                );
            }
            chart.user_action(|chart| {
                chart
                    .indicator_mut(id)
                    .unwrap()
                    .apply_settings(&edit.inputs, edit.settings)
                    .unwrap();
            });
            let study = chart.indicator_mut(id).unwrap();
            assert_eq!(study.source(), Some(StudySource::Price(PriceSource::Open)));
            study.calculate(&bars);
            assert_eq!(study.values().value(0, 0), Some(10.0));
        }
    }

    /// Style time zones use the same host list as Inputs and preview, cancel and apply like
    /// calculation inputs.
    #[cfg(feature = "timezones")]
    #[test]
    fn style_time_zone_offers_the_configured_zones() {
        use crate::model::{Bar, BarData, TimezoneId};
        use crate::studies::{CustomIndicator, IndicatorValue};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = vec![Bar::new(
            chrono::DateTime::from_timestamp(0, 0).unwrap(),
            10.0,
            14.0,
            8.0,
            12.0,
            1.0,
        )];
        let mut chart = Chart::new(BarData::from_bars(bars.clone()));
        chart.set_timeframe(Timeframe::Min1);
        let study = CustomIndicator::new("Custom", |_| Vec::new())
            .with_inputs(
                vec![
                    StudyInput::new(
                        "zone",
                        "Session time zone",
                        InputValue::TimeZone("UTC".into()),
                        InputKind::TimeZone { exchange: true },
                    ),
                    StudyInput::new(
                        "label_zone",
                        "Label time zone",
                        InputValue::TimeZone("UTC".into()),
                        InputKind::TimeZone { exchange: true },
                    )
                    .in_style_tab(),
                ],
                |bars, inputs, _, _| {
                    let zurich = inputs.iter().any(|input| {
                        input.id == "label_zone"
                            && input.value == InputValue::TimeZone("Europe/Zurich".into())
                    });
                    vec![IndicatorValue::Single(if zurich { 1.0 } else { 0.0 }); bars.len()]
                },
            )
            .unwrap();
        let id = chart.add_indicator(Box::new(study));
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.set_time_zones(vec![
            TimezoneId::utc(),
            TimezoneId::named("Europe/Zurich").unwrap(),
        ]);
        for action in ["Cancel", "Apply"] {
            assert!(dialog.open_for_chart(&chart, id));
            let mut applied = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    chart.show(ui);
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness.get_by_label("Session time zone").click();
            harness.run();
            assert!(harness.query_by_label("Europe/Zurich").is_some());
            assert!(harness.query_by_label("Exchange time").is_some());
            harness.get_by_label("UTC").click();
            harness.run();
            drop(harness);
            dialog.tab = Tab::Style;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    chart.show(ui);
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness.get_by_label("Label time zone").click();
            harness.run();
            assert!(harness.query_by_label("Exchange time").is_some());
            harness.get_by_label("Europe/Zurich").click();
            harness.run();
            drop(harness);
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            assert_eq!(study.values().value(0, 0), Some(1.0));
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    chart.show(ui);
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            let (zone, value) = if action == "Apply" {
                let edit = applied.unwrap();
                chart.user_action(|chart| {
                    chart
                        .indicator_mut(id)
                        .unwrap()
                        .apply_settings(&edit.inputs, edit.settings)
                        .unwrap();
                });
                ("Europe/Zurich", 1.0)
            } else {
                assert!(applied.is_none());
                ("UTC", 0.0)
            };
            let study = chart.indicator_mut(id).unwrap();
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|input| input.id == "label_zone")
                    .unwrap()
                    .value,
                InputValue::TimeZone(zone.into())
            );
            study.calculate(&bars);
            assert_eq!(study.values().value(0, 0), Some(value));
        }
    }

    /// A text input previews and applies the spaces typed around it, or spaces alone, and
    /// Cancel restores the text it opened with.
    #[test]
    fn text_inputs_preview_apply_and_cancel_as_typed() {
        use crate::model::{Bar, BarData};
        use crate::studies::{CustomIndicator, IndicatorValue};
        use crate::widget::Chart;
        use egui_kittest::{Harness, kittest::Queryable};

        let bars = vec![Bar::new(
            chrono::DateTime::from_timestamp(0, 0).unwrap(),
            10.0,
            14.0,
            8.0,
            12.0,
            1.0,
        )];
        let mut chart = Chart::new(BarData::from_bars(bars.clone()));
        chart.set_timeframe(Timeframe::Min1);
        let study = CustomIndicator::new("Text study", |_| Vec::new())
            .with_inputs(
                vec![StudyInput::new(
                    "caption",
                    "Caption",
                    InputValue::Text("base".into()),
                    InputKind::Text,
                )],
                |bars, inputs, _, _| {
                    let InputValue::Text(text) = &inputs[0].value else {
                        unreachable!()
                    };
                    vec![IndicatorValue::Single(text.len() as f64); bars.len()]
                },
            )
            .unwrap();
        let id = chart.add_indicator(Box::new(study));
        let mut dialog = IndicatorSettingsDialog::default();
        for (action, typed) in [("Cancel", "   "), ("Apply", " padded ")] {
            assert!(dialog.open_for_chart(&chart, id));
            let mut applied = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    chart.show(ui);
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness
                .get_by_role_and_label(egui::Role::TextInput, "Caption")
                .click();
            harness.run();
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            harness
                .get_by_role_and_label(egui::Role::TextInput, "Caption")
                .type_text(typed);
            harness.run();
            assert_eq!(
                harness
                    .get_by_role_and_label(egui::Role::TextInput, "Caption")
                    .value()
                    .as_deref(),
                Some(typed)
            );
            drop(harness);
            let study = chart.indicators().find(|(i, _)| *i == id).unwrap().1;
            assert_eq!(study.values().value(0, 0), Some(typed.len() as f64));
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    chart.show(ui);
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart)
                    {
                        applied = Some(edit);
                    }
                });
            harness.run();
            harness.get_by_label(action).click();
            harness.run();
            drop(harness);
            let expected = if action == "Apply" {
                let edit = applied.unwrap();
                assert_eq!(
                    edit.inputs
                        .iter()
                        .find(|(input, _)| input == "caption")
                        .map(|(_, value)| value),
                    Some(&InputValue::Text(typed.into()))
                );
                chart.user_action(|chart| {
                    chart
                        .indicator_mut(id)
                        .unwrap()
                        .apply_settings(&edit.inputs, edit.settings)
                        .unwrap();
                });
                typed
            } else {
                assert!(applied.is_none());
                "base"
            };
            let study = chart.indicator_mut(id).unwrap();
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|input| input.id == "caption")
                    .unwrap()
                    .value,
                InputValue::Text(expected.into())
            );
            study.calculate(&bars);
            assert_eq!(study.values().value(0, 0), Some(expected.len() as f64));
        }
    }

    #[test]
    fn study_outputs_are_withheld_at_the_chained_study_cap() {
        use crate::studies::{RSI, StudySource};
        use egui_kittest::{Harness, kittest::Queryable};

        for (linked, offered) in [(false, false), (true, true)] {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            let rsi = chart.add_indicator(Box::new(RSI::new(14)));
            let sma7 = chart.add_indicator(Box::new(SMA::new(7)));
            let edited = chart.add_indicator(Box::new(SMA::new(3)));
            chart
                .set_indicator_source(
                    if linked { edited } else { sma7 },
                    StudySource::Study {
                        id: if linked { sma7.0 } else { rsi.0 },
                        plot: 0,
                    },
                )
                .unwrap();
            chart.set_chained_study_limit(Some(1));
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, edited));
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    let _ = dialog.show(ui.ctx(), &Theme::dark());
                });
            harness.run();
            harness.get_by_label("Source").click();
            harness.run();
            assert_eq!(
                harness.query_by_label("RSI: RSI(14)").is_some(),
                offered,
                "linked {linked}"
            );
        }
    }

    /// Reset inputs restores what a new study starts with: the host's default inputs for a study
    /// that the factory created or restored under them, the constructor's otherwise, also once
    /// the study's edited inputs were applied. A study output chosen as the source still makes
    /// the study follow the chart's interval when the host's defaults calculate it on another one.
    #[test]
    fn reset_inputs_restores_the_host_defaults() {
        use crate::studies::{IndicatorFactory, RSI, StudySource, StudyTemplate};
        use egui_kittest::{Harness, kittest::Queryable};

        let apply = |dialog: &mut IndicatorSettingsDialog, reset: bool| {
            let mut edit = None;
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(|ui| {
                    if let Some(next) = dialog.show(ui.ctx(), &Theme::dark()) {
                        edit = Some(next);
                    }
                });
            harness.run();
            if reset {
                harness.get_by_label("Reset inputs").click();
                harness.run();
            }
            harness.get_by_label("Apply").click();
            harness.run();
            drop(harness);
            edit.expect("an applied edit")
        };
        let input = |edit: &StudyEdit, id: &str| {
            edit.inputs
                .iter()
                .find(|(input, _)| input == id)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        let mut host = IndicatorFactory::new();
        let mut defaults = StudyTemplate::from_study(host.create("SMA").unwrap().as_ref());
        defaults.inputs = vec![("period".into(), InputValue::Length(5))];
        host.set_defaults(std::slice::from_ref(&defaults)).unwrap();
        let mut edited = host.create("SMA").unwrap();
        edited.set_input("period", InputValue::Length(20)).unwrap();
        let saved = StudyTemplate::from_study(edited.as_ref());
        let mut rate = IndicatorFactory::new().create("Trade Rate").unwrap();
        // Applied earlier, then reopened: the dialog reads the study as edited.
        rate.set_input("seconds", InputValue::Length(30)).unwrap();
        for (case, study, input_id, expected) in [
            (
                "constructor",
                IndicatorFactory::new().create("SMA").unwrap(),
                "period",
                9,
            ),
            ("host defaults", host.create("SMA").unwrap(), "period", 5),
            ("restored", saved.create_with(&host).unwrap(), "period", 5),
            ("edited order flow", rate, "seconds", 60),
        ] {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            let id = chart.add_indicator(study);
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            dialog
                .inputs
                .iter_mut()
                .find(|input| input.id == input_id)
                .unwrap()
                .value = InputValue::Length(20);
            let edit = apply(&mut dialog, true);
            assert_eq!(
                input(&edit, input_id),
                InputValue::Length(expected),
                "{case}"
            );
        }

        defaults.inputs.push((
            "calculation_timeframe".into(),
            InputValue::Timeframe(Some(Timeframe::Hour1)),
        ));
        host.set_defaults(&[defaults]).unwrap();
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        let rsi = chart.add_indicator(Box::new(RSI::new(14)));
        let id = chart.add_indicator(host.create("SMA").unwrap());
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        dialog
            .inputs
            .iter_mut()
            .find(|input| input.id == "source")
            .unwrap()
            .value = InputValue::Source(StudySource::Study { id: rsi.0, plot: 0 });
        let edit = apply(&mut dialog, false);
        assert_eq!(
            input(&edit, "calculation_timeframe"),
            InputValue::Timeframe(None)
        );
        let study = chart.indicator_mut(id).unwrap();
        assert!(study.apply_settings(&edit.inputs, edit.settings).is_ok());
    }

    /// The Timeframe of a volume study saved with Auto on a five-minute chart reads Auto with
    /// the interval it picks, one minute, rather than the chart interval it does not read.
    #[test]
    fn unset_lower_interval_names_the_interval_it_reads() {
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
        chart.set_timeframe(Timeframe::Min5);
        let id = chart.add_indicator(Box::new(crate::studies::VolumeDelta::new()));
        // A study saved with Auto.
        chart
            .indicator_mut(id)
            .unwrap()
            .set_input("lower_interval", InputValue::Timeframe(None))
            .unwrap();
        let mut dialog = IndicatorSettingsDialog::default();
        assert!(dialog.open_for_chart(&chart, id));
        let mut harness = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui(|ui| {
                dialog.show(ui.ctx(), &Theme::dark());
            });
        harness.run();
        harness.get_by_label("Use custom timeframe").click();
        harness.run();
        let combo = harness.get_by_role_and_label(Role::ComboBox, "Timeframe");
        assert_eq!(
            combo.accesskit_node().value().as_deref(),
            Some("Auto (1min)")
        );
        combo.click();
        harness.run();
        assert!(harness.query_by_label("Auto (1min)").is_some());
        assert!(harness.query_by_label("Chart interval").is_none());
    }

    /// A study's Symbol input opens the host's symbol search: after Apply the chart asks the host
    /// for the chosen symbol, and Use chart symbol returns it to the chart symbol. Without a
    /// search the input is typed.
    #[test]
    fn symbol_inputs_choose_a_search_result_or_typed_text_and_clear_to_the_chart() {
        use crate::data::StudyDataRequest;
        use crate::widget::Chart;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};

        /// The dialog over `chart`, which applies the edit as a host does.
        fn shown<'a>(dialog: &'a mut IndicatorSettingsDialog, chart: &'a mut Chart) -> Harness<'a> {
            Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 900.0))
                .build_ui(move |ui| {
                    if let Some(edit) =
                        dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), chart)
                    {
                        let study = chart.indicator_mut(edit.id).unwrap();
                        study.apply_settings(&edit.inputs, edit.settings).unwrap();
                    }
                })
        }
        let request = |symbol: &str| StudyDataRequest {
            metric: None,
            symbol: symbol.into(),
            timeframe: Some(Timeframe::Week1),
        };
        for search in [true, false] {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            chart.set_symbol("CHART");
            chart.set_timeframe(Timeframe::Day1);
            let id = chart.add_indicator(Box::new(SMA::new(2)));
            chart
                .indicator_mut(id)
                .unwrap()
                .set_input(
                    "calculation_timeframe",
                    InputValue::Timeframe(Some(Timeframe::Week1)),
                )
                .unwrap();
            assert_eq!(chart.study_data_requests(), [request("CHART")]);
            let mut dialog = IndicatorSettingsDialog::default();
            if search {
                let mut search = SymbolSearchDialog::new();
                search.set_search_service(Some(std::sync::Arc::new(vec![
                    Instrument::new("ETHUSD").with_description("Ethereum"),
                ])));
                dialog.set_symbol_search(Some(search), Vec::new());
            }
            assert!(dialog.open_for_chart(&chart, id));
            let mut harness = shown(&mut dialog, &mut chart);
            harness.run();
            let field = if search {
                harness
                    .get_by_role_and_label(Role::Button, "Symbol")
                    .click();
                harness.run();
                "Search symbols"
            } else {
                "Symbol"
            };
            harness
                .get_by_role_and_label(Role::TextInput, field)
                .focus();
            harness.run();
            harness
                .get_by_role_and_label(Role::TextInput, field)
                .type_text(if search { "ETH" } else { "ETHUSD" });
            harness.run();
            if search {
                harness
                    .get_by_role_and_label(Role::ListBoxOption, "ETHUSD")
                    .click();
                harness.run();
            }
            harness.get_by_label("Apply").click();
            harness.run();
            drop(harness);
            assert_eq!(chart.study_data_requests(), [request("ETHUSD")], "{search}");
            if search {
                assert!(dialog.open_for_chart(&chart, id));
                let mut harness = shown(&mut dialog, &mut chart);
                harness.run();
                harness
                    .get_by_role_and_label(Role::Button, "Use chart symbol")
                    .click();
                harness.run();
                harness.get_by_label("Apply").click();
                harness.run();
                drop(harness);
                assert_eq!(chart.study_data_requests(), [request("CHART")]);
            }
        }
    }

    /// A plot that only styles zones offers visibility, colour, width and line pattern on the
    /// Style tab, and no plot type, scale tag or latest value line, which would change nothing.
    /// Plots that hold values keep all three. Missed Pivot Levels switched from swings to the
    /// three periods offers its new third plot the same way. The call and put walls of an options
    /// profile offer only their visibility, unticked on a new profile, and their colour.
    /// Developing of a chart pattern study, which only styles the boundaries of unconfirmed
    /// formations, is offered as a zone plot is, and each Analyst price forecast output only its
    /// visibility and colour. Gaps also offers a Fill colour, and no width, for each zone plot.
    /// Each study lists its plots in the order it sets for the Style tab:
    /// Directional Movement lists the ADX before +DI and -DI.
    #[test]
    fn plots_offer_only_the_styles_they_use() {
        use crate::data::{Datafeed, HistoryPage, HistoryRequest, OptionChain, OptionChainQuery};
        use crate::studies::{
            AnalystPriceForecast, AutoKeyLevels, ChartPatterns, DirectionalMovement, Gaps,
            MissedPivots, OptionsVolumeProfile,
        };
        use egui::accesskit::{Role, Toggled};
        use egui_kittest::Harness;
        use egui_kittest::kittest::{NodeT, Queryable};

        struct Feed;
        impl Datafeed for Feed {
            fn history(&self, _: HistoryRequest, reply: crate::data::Reply<HistoryPage>) {
                reply.send(Ok(HistoryPage::default()));
            }
        }
        let expiry = chrono::Utc::now().date_naive();
        let query = OptionChainQuery::new("SAMPLE", expiry..=expiry);
        let chain = OptionChain::new(&Feed, query, || {}).unwrap();
        let profile = OptionsVolumeProfile::from_chain(chain, "SAMPLE", vec![expiry]).unwrap();
        const COMBINED: &[&str] = &["Daily pivots", "Weekly pivots", "Monthly pivots"];
        // The study, its Missed Pivot Levels period, its plot names, how many plots offer a
        // width and a line pattern, how many a plot type, scale tag and latest value line, the
        // colour wells, and the plots whose checkbox starts unticked.
        type Row = (
            Box<dyn Indicator>,
            Option<usize>,
            &'static [&'static str],
            usize,
            usize,
            usize,
            &'static [&'static str],
        );
        let rows: [Row; 9] = [
            (
                Box::new(MissedPivots::default()),
                None,
                COMBINED,
                3,
                0,
                3,
                &[],
            ),
            (
                Box::new(MissedPivots::new(10, 10, 0.0, 500)),
                Some(4),
                COMBINED,
                3,
                0,
                3,
                &[],
            ),
            (
                Box::new(Gaps::default()),
                None,
                &["Up gaps", "Down gaps"],
                2,
                0,
                4,
                &[],
            ),
            (
                Box::new(AutoKeyLevels::new()),
                None,
                &[
                    "Day",
                    "Week",
                    "Month",
                    "Prev Day",
                    "Prev Week",
                    "Prev Month",
                    "Custom",
                ],
                7,
                0,
                7,
                &[],
            ),
            (Box::new(SMA::new(2)), None, &["SMA(2)"], 1, 1, 1, &[]),
            (
                Box::new(DirectionalMovement::default()),
                None,
                &["ADX(14)", "+DI(14)", "-DI(14)"],
                3,
                3,
                3,
                &[],
            ),
            // Nine plot colours, six bar colours and the figure colour.
            (
                Box::new(profile),
                None,
                &[
                    "Put/call",
                    "Max pain",
                    "Gamma exposure",
                    "Call wall",
                    "Put wall",
                    "Zero gamma",
                    "Expected low",
                    "Expected high",
                    "Current price",
                ],
                7,
                7,
                16,
                &["Call wall", "Put wall"],
            ),
            // Developing, Target and Price line only style drawings.
            (
                Box::new(ChartPatterns::all()),
                None,
                &[
                    "Bullish",
                    "Bearish",
                    "Developing",
                    "Target",
                    "Price line",
                    "In Progress leg",
                ],
                6,
                2,
                6,
                &[],
            ),
            // The chart draws the targets dotted at a fixed width.
            (
                Box::new(AnalystPriceForecast::default()),
                None,
                &["Positive", "Negative"],
                0,
                0,
                2,
                &[],
            ),
        ];
        for (study, period, names, styled, valued, wells, off) in rows {
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0]);
            let id = chart.add_indicator(study);
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            dialog.tab = Tab::Style;
            if let Some(choice) = period {
                let input = dialog
                    .inputs
                    .iter_mut()
                    .find(|input| input.id == "period")
                    .unwrap();
                input.value = InputValue::Choice(choice);
            }
            let mut harness = Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(egui::vec2(1440.0, 1600.0))
                .build_ui(|ui| {
                    let _ = dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
                });
            harness.run();
            for name in names {
                assert!(harness.query_all_by_label(name).next().is_some(), "{name}");
            }
            let count = |label| harness.query_all_by_label(label).count();
            assert_eq!(
                harness.query_all_by_role(Role::ColorWell).count(),
                wells,
                "{names:?}"
            );
            assert_eq!(count("Line width"), styled, "{names:?}");
            assert_eq!(count("Line pattern"), styled, "{names:?}");
            for label in ["Plot type", "Value on scale", "Latest value line"] {
                assert_eq!(count(label), valued, "{names:?}: {label}");
            }
            let unticked: Vec<_> = names
                .iter()
                .copied()
                .filter(|name| {
                    harness
                        .query_all_by_role_and_label(Role::CheckBox, name)
                        .any(|node| node.accesskit_node().toggled() == Some(Toggled::False))
                })
                .collect();
            assert_eq!(unticked, off, "{names:?}");
            let listed: Vec<String> = harness
                .query_all_by_role(Role::CheckBox)
                .filter_map(|node| node.accesskit_node().label())
                .filter(|label| names.contains(&label.as_str()))
                .collect();
            assert_eq!(
                listed, names,
                "the Style tab lists the plots in their order"
            );
        }
    }
}
