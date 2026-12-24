//! Studies: the indicator dialog, chart and series settings, the context menus and symbol search.

use super::core::Direction;
use super::layout::Region;
use super::{Action, Terminal};
use egui_charts::localization as l10n;
use egui_charts::model::{SymbolType, TimezoneId};
use egui_charts::scales::{DefaultPriceFormatter, PriceFormatter, instrument_price_precision};
use egui_charts::services::{ConflictChoice, StoreKind, UserSettings};
use egui_charts::studies::{Indicator, IndicatorFactory, InputKind, StudySource};
use egui_charts::ui::Control;
use egui_charts::ui::context_menu::{ChartContextAction, ContextMenuAction};
use egui_charts::ui::dialogs::templates::TemplateStore;
use egui_charts::ui::dialogs::{
    KeyboardShortcutsDialog, SeriesContextMenuAction, StudyContextMenuAction,
};
use egui_charts::ui::drawing_toolbar::DrawingToolbarAction;
use egui_charts::ui::study_editor::{
    Completion, Diagnostic, Severity, StudyEditor, StudyEditorAction,
};
use egui_charts::ui::top_toolbar::components::indicator_dialog::{
    IndicatorDialog, IndicatorDialogAction, IndicatorPreferences, IndicatorSettingsDialog,
    StudyEdit,
};
use egui_charts::ui::top_toolbar::components::settings_menu::SettingsAction;
use egui_charts::ui::top_toolbar::{SettingsDialog, SymbolSearchDialog, TopToolbarAction};
use egui_charts::ui::widget_bar::{RightBarIcon, WidgetBarAction};
use egui_charts::widget::settings::ChartSettingsState;
use egui_charts::widget::{Chart, ChartElementId, ChartEvent, PointerTarget, SeriesId};
use egui_charts_scripting::{Reference, Script};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

pub(super) struct State {
    pub(super) indicators: IndicatorDialog,
    indicator_settings: IndicatorSettingsDialog,
    settings_dialog: SettingsDialog,
    /// The chart settings as last applied. The groups that apply a part of them to their own
    /// components (alerts, trading display, bottom bar) read it.
    pub(super) settings: ChartSettingsState,
    pub(super) symbol_search: SymbolSearchDialog,
    shortcuts: KeyboardShortcutsDialog,
    script_editor: Option<StudyEditor>,
    script_open: bool,
    scripts: ScriptCatalog,
    /// The symbol last entered in the recent symbols of the search.
    recorded: Option<String>,
    /// The zone offset entry beside the open study's zone choices.
    zone_entry: Option<ZoneEntry>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            indicators: IndicatorDialog::new()
                .with_factory(with_script_definitions(IndicatorFactory::new())),
            indicator_settings: Default::default(),
            settings_dialog: Default::default(),
            settings: Default::default(),
            symbol_search: Default::default(),
            shortcuts: Default::default(),
            script_editor: None,
            script_open: false,
            scripts: Default::default(),
            recorded: None,
            zone_entry: None,
        }
    }
}

/// `factory` rebuilding a script saved with an alert from the source it was saved with, so the
/// alert keeps that version after the Script editor applies another under the same title.
fn with_script_definitions(mut factory: IndicatorFactory) -> IndicatorFactory {
    factory.set_definitions(egui_charts_scripting::defined_study);
    factory
}

/// The offset a user types beside session zone choices.
struct ZoneEntry {
    text: String,
    /// The zone of the last valid text, which stays on offer while the text is invalid.
    typed: Option<TimezoneId>,
}

/// Script documents use the same `source` field as the demo's `StoreKind::Scripts` catalog.
struct ScriptCatalog {
    store: TemplateStore<Value>,
    loaded: bool,
    writing: Option<String>,
    /// These local sources are available to run, but a fresh terminal cannot read them yet.
    unsaved: HashSet<String>,
}

impl Default for ScriptCatalog {
    fn default() -> Self {
        Self {
            store: TemplateStore::new(StoreKind::Scripts),
            loaded: false,
            writing: None,
            unsaved: HashSet::new(),
        }
    }
}

impl Terminal {
    /// Uses `factory` for the study browser and toolbar additions by name. Without this,
    /// the terminal offers the built-in catalogue.
    ///
    /// Studies registered in [`IndicatorFactory::PERSONAL`] appear under My scripts, those
    /// in [`IndicatorFactory::COMMUNITY`] under Community, and other studies under Built-ins.
    /// The terminal passes [`egui_charts_scripting::defined_study`] to
    /// [`IndicatorFactory::set_definitions`] of `factory`, so that alerts on scripts keep the
    /// version they were created with.
    pub fn with_indicator_factory(mut self, factory: IndicatorFactory) -> Self {
        self.studies.indicators = std::mem::take(&mut self.studies.indicators)
            .with_factory(with_script_definitions(factory));
        self
    }

    pub(super) fn studies_init(&mut self) {
        for control in [
            Control::Indicators,
            Control::Settings,
            Control::CopyPrice,
            Control::ResetView,
            Control::Help,
        ] {
            self.set_control_visible(control, true);
        }
        // Without a search service the dialog would list only the symbols already shown.
        let search = self.services.symbol_search.is_some();
        self.set_control_visible(Control::SymbolSearch, search);
        let state = &mut self.studies;
        state.settings_dialog.execution_sounds = self.services.sounds.clone();
        state
            .symbol_search
            .set_search_service(self.services.symbol_search.clone());
        if let Some(service) = &self.services.symbol_search {
            let mut search = SymbolSearchDialog::new();
            search.set_search_service(Some(service.clone()));
            // The toolbar search owns the saved recents.
            state
                .indicator_settings
                .set_symbol_search(Some(search), Vec::new());
        }
        if let Some(storage) = &self.services.storage {
            state.settings_dialog.templates.set_storage(storage.clone());
            state.symbol_search.set_storage(storage.clone());
            state.scripts.store.set_storage(storage.clone());
        }
    }

    pub(super) fn studies_poll(&mut self, ctx: &egui::Context) {
        self.poll_script_storage(ctx);
        self.follow_futures_data();
        // Whichever way the symbol changed, the search lists it among the recent ones.
        let instrument = self.chart().instrument().cloned();
        if let Some(instrument) = instrument
            && self.studies.recorded.as_deref() != Some(instrument.symbol.as_str())
        {
            self.studies.symbol_search.record_symbol(&instrument);
            self.studies.recorded = Some(instrument.symbol);
        }
    }

    pub(super) fn poll_script_storage(&mut self, ctx: &egui::Context) -> bool {
        let state = &mut self.studies;
        let scripts = &mut state.scripts;
        scripts.store.poll(ctx);
        if !scripts.loaded && scripts.store.ready() {
            let factory = IndicatorFactory::new();
            for (title, document) in scripts.store.entries() {
                if let Some(source) = document.get("source").and_then(Value::as_str)
                    && let Ok(script) = Script::compile(title.as_str(), source, &factory)
                    && !script.places_orders()
                {
                    state
                        .indicators
                        .register_personal_study(title, move || Box::new(script.study()));
                }
            }
            scripts.loaded = true;
        }
        if let Some(name) = scripts.writing.as_deref() {
            let error = if scripts.store.storage_conflict() == Some(name) {
                scripts
                    .store
                    .resolve_storage_conflict(name, ConflictChoice::ReloadRemote);
                Some("The script changed in storage. Apply again to save this version.".to_owned())
            } else {
                scripts.store.error.clone()
            };
            if let Some(error) = error {
                scripts.writing = None;
                if let Some(editor) = &mut state.script_editor {
                    editor.apply_result(Err(format!("Script not saved: {error}")));
                }
            } else if scripts.store.ready() {
                scripts.unsaved.remove(name);
                scripts.writing = None;
            }
        }
        scripts.unsaved.is_empty()
    }

    pub(super) fn script_catalog_loaded(&self) -> bool {
        self.studies.scripts.loaded || self.studies.scripts.store.error.is_some()
    }

    pub(super) fn retry_script_catalog(&mut self) {
        let scripts = &mut self.studies.scripts;
        if !scripts.loaded && scripts.store.error.is_some() {
            scripts.store.reload();
        }
    }

    pub(super) fn is_script_unsaved(&self, name: &str) -> bool {
        self.studies.scripts.unsaved.contains(name)
    }

    pub(super) fn studies_show(&mut self, ui: &mut egui::Ui, region: Region) {
        match region {
            Region::Chart => self.take_chart_requests(),
            Region::Windows => self.show_study_dialogs(ui.ctx()),
            _ => {}
        }
    }

    pub(super) fn studies_perform(&mut self, action: Action) -> Option<Action> {
        match action {
            Action::TopToolbar(TopToolbarAction::OpenSymbolSearch) => {
                let symbol = self.chart().symbol().to_owned();
                self.studies.symbol_search.open_with_selected_query(symbol);
            }
            Action::TopToolbar(TopToolbarAction::OpenIndicators) => self.open_indicators(None),
            Action::TopToolbar(TopToolbarAction::AddIndicator(name)) => {
                if let Some(IndicatorDialogAction::AddIndicator(study)) =
                    self.studies.indicators.add(&name)
                {
                    self.add_study(study);
                }
            }
            Action::TopToolbar(TopToolbarAction::OpenSettings) => self.open_chart_settings(),
            Action::DrawingToolbar(
                DrawingToolbarAction::RemoveAllIndicators | DrawingToolbarAction::RemoveAllStudies,
            ) => self.user_action(Self::remove_all_studies),
            Action::DrawingToolbar(DrawingToolbarAction::HideAllIndicators) => {
                // The toolbar belongs to the drawings group, so the toggle follows the chart:
                // The chart's group switches hide without touching each study's own visibility,
                // and showing also lifts a hide of every study, as the action's docs describe.
                let hide =
                    !self.chart().indicators_hidden() && !self.chart().editable_indicators_hidden();
                self.user_action(|terminal| {
                    terminal.chart_mut().set_editable_indicators_hidden(hide);
                    if !hide {
                        terminal.chart_mut().set_indicators_hidden(false);
                    }
                });
            }
            Action::WidgetBar(WidgetBarAction::Clicked(RightBarIcon::Help)) => {
                self.studies.shortcuts.toggle();
            }
            Action::SymbolPicked(instrument) => self.switch_symbol(&instrument.symbol),
            // The dialog keeps its favourites itself and they are saved with the settings.
            Action::Indicators(IndicatorDialogAction::AddIndicator(study)) => self.add_study(study),
            Action::Indicators(_) => {}
            Action::Settings(SettingsAction::Apply(state)) => self.apply_chart_settings(*state),
            Action::Settings(SettingsAction::PreviewSound { name, volume }) => {
                self.play_sound(&name, volume);
            }
            // The settings dialog keeps its templates itself.
            Action::Settings(
                SettingsAction::Cancel
                | SettingsAction::None
                | SettingsAction::SaveTemplate(_)
                | SettingsAction::LoadTemplate(_),
            ) => {}
            Action::ChartMenu(ChartContextAction::Chart(menu)) => {
                return self.perform_chart_menu(menu);
            }
            Action::ChartMenu(ChartContextAction::Series(menu)) => {
                return self.perform_series_menu(menu);
            }
            Action::ChartMenu(ChartContextAction::Study { id, action }) => {
                return self.perform_study_menu(id, action);
            }
            action => return Some(action),
        }
        None
    }

    pub(super) fn studies_settings(&mut self, settings: &mut UserSettings, direction: Direction) {
        let indicators = &mut self.studies.indicators;
        match direction {
            Direction::Load => {
                let mut preferences = IndicatorPreferences::default();
                preferences.favorites = settings.indicator_favorites.iter().cloned().collect();
                indicators.set_preferences(preferences);
            }
            Direction::Save => {
                settings.indicator_favorites =
                    indicators.preferences().favorites.into_iter().collect();
            }
        }
    }

    pub(super) fn studies_modal(&self) -> bool {
        let state = &self.studies;
        state.indicators.is_open()
            || state.indicator_settings.is_open()
            || state.settings_dialog.is_open
            || state.symbol_search.is_open()
            || state.shortcuts.is_open
            || state.script_open
    }

    fn perform_chart_menu(&mut self, menu: ContextMenuAction) -> Option<Action> {
        match menu {
            ContextMenuAction::CopyPrice(price) => self.copy_price(price),
            ContextMenuAction::OpenSettings | ContextMenuAction::OpenSeriesSettings => {
                self.open_chart_settings();
            }
            ContextMenuAction::RemoveAllIndicators => self.user_action(Self::remove_all_studies),
            ContextMenuAction::ResetChart => {
                self.user_action(|terminal| terminal.chart_mut().reset_chart_view());
            }
            // The menus applied these to the chart when they were picked.
            ContextMenuAction::None
            | ContextMenuAction::MergeTpoPrevious
            | ContextMenuAction::MergeTpoNext
            | ContextMenuAction::SplitTpoProfile
            | ContextMenuAction::MergeTradeProfilePrevious
            | ContextMenuAction::MergeTradeProfileNext
            | ContextMenuAction::SplitTradeProfile
            | ContextMenuAction::DrawHorizontalLine(_) => {}
            menu => return Some(Action::ChartMenu(ChartContextAction::Chart(menu))),
        }
        None
    }

    fn perform_series_menu(&mut self, menu: SeriesContextMenuAction) -> Option<Action> {
        match menu {
            SeriesContextMenuAction::OpenSettings => self.open_chart_settings(),
            SeriesContextMenuAction::AddIndicator => self.open_indicators(None),
            SeriesContextMenuAction::CopyPrice => {
                let price = self.menus.series_click_price();
                self.copy_price(price);
            }
            SeriesContextMenuAction::None => {}
            menu => return Some(Action::ChartMenu(ChartContextAction::Series(menu))),
        }
        None
    }

    fn perform_study_menu(&mut self, id: SeriesId, menu: StudyContextMenuAction) -> Option<Action> {
        match menu {
            StudyContextMenuAction::AddIndicator => {
                let source = self
                    .chart_mut()
                    .take_indicator_source_request()
                    .unwrap_or(StudySource::Study { id: id.0, plot: 0 });
                self.open_indicators(Some(source));
            }
            StudyContextMenuAction::AddToFavorites(name) => {
                self.studies.indicators.favorites.insert(name);
            }
            StudyContextMenuAction::Copy => {
                if let Some(text) = self.chart().copy_indicator(id) {
                    self.copy_text(text);
                }
            }
            StudyContextMenuAction::Settings => {
                if let Some(id) = self.chart_mut().take_indicator_settings_request() {
                    self.open_study_settings(id);
                }
            }
            // The menu applied these to the chart when they were picked.
            StudyContextMenuAction::VisualOrder(_)
            | StudyContextMenuAction::Intervals(_)
            | StudyContextMenuAction::MoveTo(_)
            | StudyContextMenuAction::PinTo(_)
            | StudyContextMenuAction::ToggleVisibility
            | StudyContextMenuAction::Remove => {}
            menu => {
                return Some(Action::ChartMenu(ChartContextAction::Study {
                    id,
                    action: menu,
                }));
            }
        }
        None
    }

    /// Opens the indicator dialog, listing the studies that take `source` if there is one.
    fn open_indicators(&mut self, source: Option<StudySource>) {
        let chart = &self.charts[self.active];
        self.studies.indicators.open_for_chart(chart, source);
    }

    /// Adds `study` as one undoable step, captioned with its inputs. A chart at its study cap
    /// refuses it and the user is told.
    fn add_study(&mut self, study: Box<dyn Indicator>) {
        if let Err(error) = self.try_add_study(study) {
            self.toasts.error(format!("Study not added: {error}"));
        }
    }

    fn try_add_study(&mut self, study: Box<dyn Indicator>) -> Result<(), String> {
        self.user_action(|terminal| {
            let chart = terminal.chart_mut();
            chart
                .try_add_indicator(study)
                .inspect(|id| {
                    chart.set_indicator_inputs(*id, "");
                })
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }

    fn replace_applied_study(&mut self, title: &str, script: &Script) -> Result<(), String> {
        let previous = self
            .chart()
            .indicators()
            .find(|(_, study)| study.registered_name() == title)
            .map(|(id, _)| id);
        let Some(id) = previous else {
            return self.try_add_study(Box::new(script.study()));
        };
        self.user_action(|terminal| {
            terminal
                .chart_mut()
                .try_replace_indicator(id, Box::new(script.study()))
        })
    }

    pub(super) fn open_study_script(&mut self) {
        self.retry_script_catalog();
        self.studies.script_open = true;
        self.studies.script_editor.get_or_insert_with(|| {
            let mut editor = StudyEditor::new().with_apply_only();
            // The studies Apply compiles against, so none it would refuse as unknown is offered.
            let reference = Reference::new(&IndicatorFactory::new());
            editor.set_completer(Arc::new(move |text: &str, cursor: usize| {
                let entries = reference.complete(text, cursor).into_iter();
                entries
                    .map(|entry| {
                        let detail = format!("{}: {}", entry.signature, entry.summary);
                        Completion::new(&entry.name, &entry.name, detail)
                    })
                    .collect()
            }));
            editor.open_document(
                "Scripted Volume Delta",
                r#"plot("Delta", study("Volume Delta", lower_interval = "1min"));"#,
            );
            editor
        });
    }

    fn show_study_script(&mut self, ctx: &egui::Context) {
        let state = &mut self.studies;
        if !state.script_open {
            return;
        }
        let Some(editor) = &mut state.script_editor else {
            return;
        };
        let action = egui::Window::new("Script editor")
            .id(egui::Id::unique("terminal_study_script"))
            .open(&mut state.script_open)
            .default_size([600.0, 300.0])
            .show(ctx, |ui| editor.show(ui))
            .and_then(|response| response.inner);
        let Some(StudyEditorAction::Apply { title, text }) = action else {
            return;
        };
        let title = title.trim();
        if title.is_empty() {
            editor.set_diagnostics(Vec::new());
            editor.apply_result(Err("Enter a title for the study.".to_owned()));
            return;
        }
        let mut diagnostics = Vec::new();
        let result = match Script::compile(title, &text, &IndicatorFactory::new()) {
            Ok(script) if script.places_orders() => {
                Err("The script editor applies studies. Order scripts are strategies.".to_owned())
            }
            Ok(script) => self.apply_study_script(script, text),
            Err(error) => {
                let message = error.to_string();
                diagnostics.push(Diagnostic::new(
                    Severity::Error,
                    message.clone(),
                    error.span(&text),
                ));
                Err(message)
            }
        };
        if let Some(editor) = &mut self.studies.script_editor {
            editor.set_diagnostics(diagnostics);
            editor.apply_result(result);
        }
    }

    fn apply_study_script(&mut self, script: Script, source: String) -> Result<(), String> {
        let has_storage = self.services.storage.is_some();
        if has_storage && !self.studies.scripts.store.ready() {
            self.retry_script_catalog();
            return Err("The script catalog is not ready.".to_owned());
        }
        let title = script.name().to_owned();
        let scripts = &self.studies.scripts;
        let saved_source = scripts
            .store
            .entries()
            .get(&title)
            .and_then(|document| document.get("source"))
            .and_then(Value::as_str);
        if let Some(saved_source) = saved_source {
            if Script::compile(&title, saved_source, &IndicatorFactory::new())
                .is_ok_and(|saved| saved.places_orders())
            {
                return Err(format!(
                    "{title} is saved as a strategy. Apply this study under another title."
                ));
            }
        } else if self.studies.indicators.factory().has(&title) {
            return Err(format!(
                "A study is already registered as {title}. Choose another title."
            ));
        }
        let retry = scripts.unsaved.contains(&title)
            && saved_source == Some(&source)
            && self
                .chart()
                .indicators()
                .any(|(_, study)| study.registered_name() == title);
        if !retry {
            self.replace_applied_study(&title, &script)?;
        }
        let state = &mut self.studies;
        state
            .scripts
            .store
            .save(&title, json!({ "source": source }))?;
        if has_storage {
            state.scripts.unsaved.insert(title.clone());
            state.scripts.writing = Some(title.clone());
        }
        state
            .indicators
            .register_personal_study(&title, move || Box::new(script.study()));
        Ok(())
    }

    fn remove_all_studies(&mut self) {
        let chart = self.chart_mut();
        let ids: Vec<SeriesId> = chart.indicators().map(|(id, _)| id).collect();
        for id in ids {
            chart.remove_series(id);
        }
    }

    fn open_chart_settings(&mut self) {
        let last = &self.studies.settings;
        let mut state = ChartSettingsState::from_chart(self.chart());
        state.alerts = last.alerts.clone();
        state.trading = last.trading.clone();
        state.adjust_for_dividends = last.adjust_for_dividends;
        let futures = self.futures_data_offered(self.active);
        self.studies.settings_dialog.offer_futures_data(futures);
        self.studies.settings_dialog.open(state);
    }

    /// Whether chart slot `slot` offers the futures data choices: the host follows them and the
    /// chart shows a futures contract.
    fn futures_data_offered(&self, slot: usize) -> bool {
        self.services.futures_data.is_some() && shows_futures(&self.charts[slot])
    }

    /// Hands the host the symbol and futures data choices of every resolved futures chart in the
    /// slots the arrangement counts (every slot for tabs) for which they differ from what it was
    /// last told for that slot, and reloads every chart showing a symbol whose history that
    /// changed. A slot forgets what it was told when it takes another chart, falls beyond the
    /// arrangement's chart count or shows no resolved futures chart. The host's feed keeps one
    /// state per symbol; within one frame the active slot is told last, so among charts told in
    /// the same frame the feed ends on its choices.
    fn follow_futures_data(&mut self) {
        let Some(set) = &mut self.services.futures_data else {
            return;
        };
        let told = &mut self.services.futures_told;
        told.resize(self.charts.len(), None);
        // Slots beyond the arrangement's chart count are kept, hidden, until it counts them again.
        let shown = self.layout.mode.chart_count().min(self.charts.len());
        told[shown..].fill(None);
        let active = self.active;
        let order = (0..shown)
            .filter(|&slot| slot != active)
            .chain((active < shown).then_some(active));
        for slot in order {
            let chart = &self.charts[slot];
            // A chart off futures, or loading another symbol, is told again once it resolves.
            if !shows_futures(chart) {
                told[slot] = None;
                continue;
            }
            let state = ChartSettingsState::from_chart(chart);
            let choices = (state.back_adjust_futures, state.settlement_as_close);
            if matches!(&told[slot], Some((symbol, back_adjust, settlement))
                if symbol == chart.symbol() && (*back_adjust, *settlement) == choices)
            {
                continue;
            }
            let symbol = chart.symbol().to_owned();
            if set(&symbol, choices.0, choices.1) {
                for chart in &mut self.charts {
                    if chart.symbol() == symbol {
                        chart.reload_feed();
                    }
                }
            }
            told[slot] = Some((symbol, choices.0, choices.1));
        }
    }

    /// Opens the settings of series `id`: the chart's for the main series, the study's for a
    /// study and the compare dialog's for a comparison.
    fn open_study_settings(&mut self, id: SeriesId) {
        if id == SeriesId::MAIN {
            self.open_chart_settings();
        } else if self
            .studies
            .indicator_settings
            .open_for_chart(&self.charts[self.active], id)
        {
            let zoned = self.chart().indicators().any(|(study, indicator)| {
                study == id
                    && indicator
                        .inputs()
                        .iter()
                        .any(|input| matches!(input.kind, InputKind::TimeZone { .. }))
            });
            // Offsets typed for another study leave its list; a zone a study holds keeps a row.
            self.studies
                .indicator_settings
                .set_time_zones(egui_charts::ui::timeframe_toolbar::default_time_zones());
            self.studies.zone_entry = zoned.then(|| ZoneEntry {
                text: String::new(),
                typed: None,
            });
        } else if self.chart().series().any(|(series, _)| series == id) {
            self.emit(Action::TopToolbar(TopToolbarAction::OpenCompare));
        }
    }

    /// Applies the display settings to the chart as one undoable step. Settings the chart
    /// rejects change nothing and are reported.
    fn apply_chart_settings(&mut self, state: ChartSettingsState) {
        let applied = self.user_action(|terminal| state.apply_to_chart(terminal.chart_mut()));
        match applied {
            Ok(()) => self.studies.settings = state,
            Err(error) => self.toasts.error(error.to_string()),
        }
    }

    fn copy_price(&mut self, price: f64) {
        // A picked row copies the text it showed, on the clicked pane's or series' scale.
        if let Some(text) = self.menus.copy_price_text() {
            return self.ctx().copy_text(text.to_owned());
        }
        let decimals = self
            .chart()
            .instrument()
            .and_then(instrument_price_precision)
            .unwrap_or(2);
        self.ctx()
            .copy_text(DefaultPriceFormatter::with_precision(decimals as usize).format(price));
    }

    /// Opens the dialog a click in the chart asked for: a study's settings, the scale settings,
    /// or the chart's settings on a double click of the main series.
    fn take_chart_requests(&mut self) {
        if let Some(id) = self.chart_mut().take_indicator_settings_request() {
            self.open_study_settings(id);
        }
        if self.chart_mut().take_scale_settings_request() {
            self.open_chart_settings();
        }
        let double_clicked = self.chart_events.iter().any(|(slot, event)| {
            *slot == self.active
                && matches!(
                    event,
                    ChartEvent::DoubleClick { position }
                        if matches!(
                            position.target,
                            Some(PointerTarget::Element(ChartElementId::Series(SeriesId::MAIN)))
                        )
                )
        });
        if double_clicked {
            self.open_chart_settings();
        }
        let drawing = self.chart_events.iter().find_map(|(slot, event)| {
            if *slot == self.active
                && let ChartEvent::DoubleClick { position } = event
                && let Some(PointerTarget::Drawing(id)) = position.target
                && self
                    .chart()
                    .drawings()
                    .drawings
                    .iter()
                    .any(|d| d.id == id && (d.locked || !d.tool_type.edits_text_inline()))
            {
                Some(id)
            } else {
                None
            }
        });
        if let Some(id) = drawing {
            self.open_drawing_properties(id);
        }
    }

    fn show_study_dialogs(&mut self, ctx: &egui::Context) {
        let theme = &self.theme;
        let chart = &self.charts[self.active];
        let state = &mut self.studies;
        let mut emitted = Vec::new();

        state
            .indicators
            .set_metric_source(chart.feed().cloned(), chart.symbol());
        state
            .indicators
            .set_feed_capabilities(chart.feed_capabilities(), chart.instrument());
        state.indicators.set_full(
            chart
                .study_limit()
                .is_some_and(|limit| chart.indicators().count() >= limit),
        );
        match state.indicators.show(ctx, theme) {
            IndicatorDialogAction::None | IndicatorDialogAction::Close => {}
            action => emitted.push(Action::Indicators(action)),
        }
        let edit = state.indicator_settings.show(ctx, theme);
        if !state.indicator_settings.is_open() {
            state.zone_entry = None;
        }
        // A nested picker is drawn above the settings dialog and larger than it.
        let dialog = state
            .indicator_settings
            .rect()
            .filter(|_| !state.indicator_settings.nested_dialog_open());
        let placement = dialog.and_then(|dialog| zone_entry_placement(ctx.content_rect(), dialog));
        if let Some((entry, (pos, pivot, layout))) = state.zone_entry.as_mut().zip(placement) {
            let mut typed = false;
            egui::Window::new("Session time zone offset")
                .id(egui::Id::unique("session_zone_offset"))
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Tooltip)
                .pivot(pivot)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    let mut show_field = |ui: &mut egui::Ui, width: f32| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut entry.text)
                                .hint_text(l10n::text(ctx, "GMT-5, GMT+0630 or UTC+11"))
                                .desired_width(width),
                        );
                        field.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::TextInput,
                                true,
                                "Session time zone offset",
                            )
                        });
                        typed = field.changed();
                    };
                    match layout {
                        ZoneEntryLayout::Wide => {
                            ui.horizontal(|ui| {
                                ui.label(l10n::text(ctx, "Time zone offset"));
                                show_field(ui, 180.0);
                            });
                        }
                        ZoneEntryLayout::Compact(width) => {
                            ui.set_max_width(width - ZONE_ENTRY_FRAME);
                            ui.label(l10n::text(ctx, "Time zone offset"));
                            show_field(ui, width - ZONE_ENTRY_FRAME);
                        }
                        // No room for the label: the field keeps its accessible name.
                        ZoneEntryLayout::Tight(width) => {
                            ui.set_max_width(width - ZONE_ENTRY_FRAME);
                            show_field(ui, width - ZONE_ENTRY_FRAME);
                        }
                    }
                });
            // Text that is not an offset leaves the last valid zone on offer.
            if let Some(zone) = typed
                .then(|| TimezoneId::named(entry.text.trim()))
                .flatten()
                && entry.typed.as_ref() != Some(&zone)
            {
                // The typed zone leads the list, ahead of the default zones.
                let defaults = egui_charts::ui::timeframe_toolbar::default_time_zones();
                let mut zones = vec![zone.clone()];
                zones.extend(defaults.into_iter().filter(|listed| *listed != zone));
                state.indicator_settings.set_time_zones(zones);
                entry.typed = Some(zone);
            }
        }
        state
            .settings_dialog
            .set_feed_capabilities(chart.feed_capabilities(), chart.instrument());
        match state.settings_dialog.show(ctx, theme) {
            SettingsAction::None => {}
            action => emitted.push(Action::Settings(action)),
        }
        if let Some(instrument) = state.symbol_search.show(ctx, &[]) {
            emitted.push(Action::SymbolPicked(Box::new(instrument)));
        }
        let _ = state.shortcuts.show_with_shortcuts(ctx, chart.shortcuts());
        self.top_toolbar.favorite_indicators = state
            .indicators
            .indicators()
            .iter()
            .filter(|info| state.indicators.favorites.contains(&info.id))
            .map(|info| (info.id.clone(), info.name.clone()))
            .collect();

        if let Some(edit) = edit {
            self.apply_study_edit(edit);
        }
        for action in emitted {
            self.emit(action);
        }
        self.show_study_script(ctx);
    }

    /// Applies the inputs and styles the study settings dialog returned as one undoable step.
    fn apply_study_edit(&mut self, edit: StudyEdit) {
        let result: Result<(), String> = self.user_action(|terminal| {
            let chart = terminal.chart_mut();
            chart
                .indicator_mut(edit.id)
                .ok_or_else(|| "Study was removed".to_owned())?
                .apply_settings(&edit.inputs, edit.settings)
                .map_err(|error| format!("Study settings not applied: {error}"))?;
            chart.set_indicator_inputs(edit.id, "");
            Ok(())
        });
        if let Err(error) = result {
            self.toasts.error(error);
        }
    }
}

/// Room the offset entry needs, with the gap that keeps it off the dialog.
const ZONE_ENTRY_SIZE: egui::Vec2 = egui::vec2(340.0, 48.0);
const ZONE_ENTRY_GAP: f32 = 8.0;
/// Window frame and field margins around the entry's text, measured in the headless test.
const ZONE_ENTRY_FRAME: f32 = 26.0;
/// Narrowest side column that still holds the label above the field, and the field alone.
const ZONE_ENTRY_COMPACT_MIN: f32 = 150.0;
const ZONE_ENTRY_TIGHT_MIN: f32 = 80.0;

/// How the offset entry lays out. `Compact` and `Tight` carry the window width.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ZoneEntryLayout {
    /// Label and field in one row.
    Wide,
    /// Label above the field, for a side column.
    Compact(f32),
    /// The field alone, for a narrow side column.
    Tight(f32),
}

/// Whether `chart` shows a futures contract, whose data choices the host may follow.
fn shows_futures(chart: &Chart) -> bool {
    chart
        .instrument()
        .is_some_and(|instrument| instrument.symbol_type == Some(SymbolType::Futures))
}

/// Where the offset entry sits so it never covers the settings dialog: above it, clear of the
/// zone lists that open below their rows, else below it, else in the roomier side column that
/// fits it, in a narrower layout when the column is tight. `None` when nothing outside the
/// dialog fits: the entry is then not shown, and the zone list still offers its choices. The
/// modal moves the dialog to fit the window, so this follows the dialog as shown.
fn zone_entry_placement(
    screen: egui::Rect,
    dialog: egui::Rect,
) -> Option<(egui::Pos2, egui::Align2, ZoneEntryLayout)> {
    let need = ZONE_ENTRY_SIZE.y + ZONE_ENTRY_GAP;
    if dialog.top() - screen.top() >= need && screen.width() >= ZONE_ENTRY_SIZE.x {
        let at = egui::pos2(dialog.center().x, dialog.top() - ZONE_ENTRY_GAP);
        return Some((at, egui::Align2::CENTER_BOTTOM, ZoneEntryLayout::Wide));
    }
    if screen.bottom() - dialog.bottom() >= need && screen.width() >= ZONE_ENTRY_SIZE.x {
        let at = egui::pos2(dialog.center().x, dialog.bottom() + ZONE_ENTRY_GAP);
        return Some((at, egui::Align2::CENTER_TOP, ZoneEntryLayout::Wide));
    }
    let left = dialog.left() - screen.left() - ZONE_ENTRY_GAP;
    let right = screen.right() - dialog.right() - ZONE_ENTRY_GAP;
    let (room, side_left) = if left >= right {
        (left, true)
    } else {
        (right, false)
    };
    let layout = if room >= ZONE_ENTRY_SIZE.x {
        ZoneEntryLayout::Wide
    } else if room >= ZONE_ENTRY_COMPACT_MIN {
        ZoneEntryLayout::Compact(room.min(ZONE_ENTRY_SIZE.x))
    } else if room >= ZONE_ENTRY_TIGHT_MIN {
        ZoneEntryLayout::Tight(room)
    } else {
        return None;
    };
    Some(if side_left {
        let at = egui::pos2(dialog.left() - ZONE_ENTRY_GAP, dialog.top());
        (at, egui::Align2::RIGHT_TOP, layout)
    } else {
        let at = egui::pos2(dialog.right() + ZONE_ENTRY_GAP, dialog.top());
        (at, egui::Align2::LEFT_TOP, layout)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, MemoryStorage, PlainFeed, SIZE, TestFeed, click, frame};
    use egui::{Color32, Event, PointerButton, Pos2};
    use egui_charts::config::BackgroundStyle;
    use egui_charts::model::LineStyle;
    use egui_charts::studies::{InputValue, SMA};
    use egui_charts::ui::dialogs::SeriesContextMenuAction;
    use egui_charts::widget::settings::{BackgroundType, PrecisionMode, WatermarkMode};

    #[test]
    fn study_symbol_search_applies_only_to_the_study() {
        use egui_charts::model::{Instrument, Timeframe};

        let mut terminal = Terminal::new(Arc::new(TestFeed))
            .with_symbol("AAPL")
            .with_symbol_search(Arc::new(vec![
                Instrument::new("EURUSD").with_description("Euro"),
                Instrument::new("BTCUSD").with_description("Bitcoin"),
            ]));
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let id = terminal.chart_mut().add_indicator(Box::new(SMA::new(2)));
        terminal
            .chart_mut()
            .indicator_mut(id)
            .unwrap()
            .set_input(
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Week1)),
            )
            .unwrap();
        terminal.open_study_settings(id);

        let symbol = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).painted_text_at("Chart symbol"))
            .expect("study settings show a symbol picker");
        click(&mut terminal, SIZE, symbol);
        for _ in 0..3 {
            frame(&mut terminal, SIZE, vec![]);
        }
        frame(&mut terminal, SIZE, vec![Event::Text("EUR".into())]);
        let euro = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).painted_text_at("EURUSD"))
            .expect("the host symbol service supplies a matching result");
        click(&mut terminal, SIZE, euro);
        assert_eq!(terminal.chart().study_data_requests()[0].symbol, "AAPL");

        let apply = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Apply"))
            .expect("study settings offer Apply");
        click(&mut terminal, SIZE, apply);
        assert_eq!(terminal.chart().symbol(), "AAPL");
        let requests = terminal.chart().study_data_requests();
        assert_eq!(requests.len(), 1, "only the study requests a new symbol");
        assert_eq!(requests[0].symbol, "EURUSD");
        assert_eq!(requests[0].timeframe, Some(Timeframe::Week1));
        assert!(terminal.chart_mut().undo());
        assert_eq!(terminal.chart().study_data_requests()[0].symbol, "AAPL");

        terminal.run(Action::TopToolbar(TopToolbarAction::OpenSymbolSearch));
        for _ in 0..3 {
            frame(&mut terminal, SIZE, vec![]);
        }
        frame(&mut terminal, SIZE, vec![Event::Text("BTC".into())]);
        let bitcoin = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).painted_text_at("BTCUSD"))
            .expect("the toolbar still searches through the host's symbol service");
        click(&mut terminal, SIZE, bitcoin);
        assert_eq!(terminal.chart().symbol(), "BTCUSD");
    }

    #[test]
    fn session_zone_takes_a_typed_gmt_offset_and_keeps_it_through_save_and_restore() {
        use egui_charts::studies::TradingSessions;

        let mut terminal = terminal();
        let id = terminal
            .chart_mut()
            .add_indicator(Box::new(TradingSessions::new()));
        terminal.open_study_settings(id);

        let entry = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Session time zone offset"))
            .expect("session settings offer an offset entry beside the zone choices");
        click(&mut terminal, SIZE, entry);
        // Typed a character at a time, so GMT+06 offers +06:00 until GMT+0630 replaces it.
        for typed in "GMT+0630".chars() {
            frame(&mut terminal, SIZE, vec![Event::Text(typed.into())]);
        }
        // Text that is not an offset leaves the last valid zone on offer.
        frame(&mut terminal, SIZE, vec![Event::Text("x".into())]);
        // The zone list sits in the row of its label, in the column of the session times.
        let shown = frame(&mut terminal, SIZE, vec![]);
        let row = shown
            .painted_text_at("First session time zone")
            .expect("session settings choose the first session's zone");
        let column = shown.text_at("First session start hours").unwrap();
        click(&mut terminal, SIZE, Pos2::new(column.x, row.y));
        let zone = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("+06:30"))
            .expect("the typed offset is offered as +06:30");
        assert!(
            frame(&mut terminal, SIZE, vec![])
                .text_at("+06:00")
                .is_none()
        );
        click(&mut terminal, SIZE, zone);
        let apply = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Apply"))
            .expect("study settings offer Apply");
        click(&mut terminal, SIZE, apply);

        let zone = |terminal: &Terminal| {
            terminal
                .chart()
                .indicators()
                .find(|(_, study)| study.name() == "Trading Sessions")
                .and_then(|(_, study)| {
                    study
                        .inputs()
                        .into_iter()
                        .find(|input| input.id == "zone [0]")
                })
                .map(|input| input.value)
        };
        let expected = Some(InputValue::TimeZone("+06:30".to_owned()));
        assert_eq!(zone(&terminal), expected);

        let factory = terminal.studies.indicators.factory();
        let snapshot = terminal.chart().snapshot_with(factory).unwrap();
        let mut restored = self::terminal();
        restored
            .chart_mut()
            .restore_with(&snapshot, factory)
            .unwrap();
        assert_eq!(zone(&restored), expected);
    }

    #[test]
    fn session_zone_entry_leaves_the_symbol_picker_alone() {
        use egui_charts::model::Instrument;
        use egui_charts::studies::VolumeWeightedAvgPrice;

        let size = egui::vec2(1440.0, 800.0);
        let mut terminal = Terminal::new(Arc::new(TestFeed))
            .with_symbol("AAPL")
            .with_symbol_search(Arc::new(vec![
                Instrument::new("EURUSD").with_description("Euro"),
                Instrument::new("BTCUSD").with_description("Bitcoin"),
            ]));
        for _ in 0..4 {
            frame(&mut terminal, size, vec![]);
        }
        let id = terminal
            .chart_mut()
            .add_indicator(Box::new(VolumeWeightedAvgPrice::new()));
        terminal.open_study_settings(id);
        // Memory keeps the rect of a window no longer shown, so ask whether it was shown.
        let entry_area = |terminal: &Terminal| {
            let id = egui::Id::unique("session_zone_offset");
            let layer = egui::LayerId::new(egui::Order::Tooltip, id);
            terminal.ctx.as_ref().and_then(|ctx| {
                ctx.memory(|memory| {
                    memory
                        .areas()
                        .is_visible(&layer)
                        .then(|| memory.area_rect(id))
                        .flatten()
                })
            })
        };
        let symbol = (0..6)
            .find_map(|_| frame(&mut terminal, size, vec![]).painted_text_at("Chart symbol"))
            .expect("study settings show a symbol picker");
        assert!(
            entry_area(&terminal).is_some(),
            "the entry shows beside the settings"
        );

        click(&mut terminal, size, symbol);
        for _ in 0..4 {
            frame(&mut terminal, size, vec![]);
        }
        assert!(terminal.studies.indicator_settings.nested_dialog_open());
        assert!(
            entry_area(&terminal).is_none(),
            "the entry stays out of the open symbol picker"
        );
        // The search input takes a click at its centre, then the typing.
        let ctx = terminal.ctx.clone().unwrap();
        let input = egui::Id::unique("symbol_search_input");
        let search = ctx
            .read_response(input)
            .expect("the symbol picker shows its search input")
            .rect
            .center();
        ctx.memory_mut(|memory| memory.surrender_focus(input));
        click(&mut terminal, size, search);
        assert!(
            ctx.memory(|memory| memory.has_focus(input)),
            "the search input takes the click"
        );
        frame(&mut terminal, size, vec![Event::Text("EUR".into())]);
        let euro = (0..6)
            .find_map(|_| frame(&mut terminal, size, vec![]).painted_text_at("EURUSD"))
            .expect("the symbol picker lists a match");
        assert!(entry_area(&terminal).is_none());
        click(&mut terminal, size, euro);
        for _ in 0..6 {
            frame(&mut terminal, size, vec![]);
        }
        assert!(!terminal.studies.indicator_settings.nested_dialog_open());
        assert!(
            entry_area(&terminal).is_some(),
            "the entry returns once the picker closes"
        );
    }

    #[test]
    fn session_zone_entry_stays_off_the_settings_dialog_in_short_windows() {
        use egui_charts::studies::TradingSessions;

        for (size, offered) in [
            (SIZE, true),
            (egui::vec2(1440.0, 600.0), true),
            (egui::vec2(1000.0, 600.0), true),
            (egui::vec2(800.0, 600.0), true),
            // No column beside the dialog holds even the bare field.
            (egui::vec2(700.0, 600.0), false),
        ] {
            let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
            for _ in 0..4 {
                frame(&mut terminal, size, vec![]);
            }
            let id = terminal
                .chart_mut()
                .add_indicator(Box::new(TradingSessions::new()));
            terminal.open_study_settings(id);
            for _ in 0..6 {
                frame(&mut terminal, size, vec![]);
            }

            let dialog = terminal
                .studies
                .indicator_settings
                .rect()
                .expect("the settings dialog is open");
            let entry = terminal.ctx.as_ref().and_then(|ctx| {
                ctx.memory(|memory| memory.area_rect(egui::Id::unique("session_zone_offset")))
            });
            assert_eq!(entry.is_some(), offered, "{size:?}: entry {entry:?}");
            if let Some(entry) = entry {
                assert!(
                    !entry.intersects(dialog),
                    "{size:?}: entry {entry:?} covers dialog {dialog:?}"
                );
            }

            // The tabs take clicks: Style replaces the Inputs tab's zone choices.
            let shown = frame(&mut terminal, size, vec![]);
            assert!(shown.painted_text_at("First session time zone").is_some());
            let style = shown.text_at("Style").expect("the dialog lists its tabs");
            assert!(
                !entry.is_some_and(|entry| entry.contains(style)),
                "{size:?}: entry covers the tabs"
            );
            click(&mut terminal, size, style);
            let shown = frame(&mut terminal, size, vec![]);
            assert!(
                shown.painted_text_at("First session time zone").is_none(),
                "{size:?}: the Style tab did not take the click"
            );
        }
    }

    #[test]
    fn study_symbol_remains_editable_without_a_search_service() {
        let mut terminal = terminal();
        let id = terminal.chart_mut().add_indicator(Box::new(SMA::new(2)));
        terminal.open_study_settings(id);
        let input = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_input)
            .expect("study settings show a typed symbol input without host search");
        click(&mut terminal, SIZE, input);
        frame(&mut terminal, SIZE, vec![Event::Text("EURUSD".into())]);
        let apply = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Apply"))
            .expect("study settings offer Apply");
        click(&mut terminal, SIZE, apply);
        assert_eq!(terminal.chart().symbol(), "AAPL");
        assert_eq!(terminal.chart().study_data_requests()[0].symbol, "EURUSD");
    }

    fn apply_editor_script(terminal: &mut Terminal, title: &str, source: &str) {
        terminal.open_study_script();
        terminal
            .studies
            .script_editor
            .as_mut()
            .unwrap()
            .open_document(title, source);
        let apply = (0..6)
            .find_map(|_| frame(terminal, SIZE, vec![]).painted_text_at("Apply"))
            .expect("the editor offers Apply");
        click(terminal, SIZE, apply);
    }

    #[test]
    fn script_editor_completes_keywords_locals_and_plot_options() {
        use egui::{Key, Modifiers};

        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
            test_support::frame_with(&mut terminal, SIZE, vec![], |input| {
                input.system_theme = Some(theme);
            });
            for _ in 0..4 {
                frame(&mut terminal, SIZE, vec![]);
            }
            assert_eq!(terminal.theme.dark, theme == egui::Theme::Dark);
            terminal.run(Action::TopToolbar(TopToolbarAction::OpenQuickSearch));
            let events = vec![Event::Text("Script editor".to_owned())];
            frame(&mut terminal, SIZE, events);
            let enter = test_support::key(Key::Enter, Modifiers::NONE);
            frame(&mut terminal, SIZE, vec![enter]);

            for (typed, label, detail, completed) in [
                ("le", "let", "let: Declare a local variable.", "let"),
                (
                    "let zz_local = close; plot(\"x\", zz_lo",
                    "zz_local",
                    "let zz_local: Local variable declared before the cursor.",
                    "let zz_local = close; plot(\"x\", zz_local",
                ),
                (
                    "plot(\"x\", close, co",
                    "color",
                    "color = COLOR:",
                    "plot(\"x\", close, color",
                ),
            ] {
                let editor = terminal.studies.script_editor.as_mut().unwrap();
                editor.open_document("Completion", "// text");
                let text = (0..6)
                    .find_map(|_| frame(&mut terminal, SIZE, vec![]).painted_text_at("// text"))
                    .expect("the editor shows its document");
                click(&mut terminal, SIZE, text);
                let select_all = test_support::key(Key::A, Modifiers::COMMAND);
                frame(&mut terminal, SIZE, vec![select_all]);
                frame(&mut terminal, SIZE, vec![Event::Text(typed.to_owned())]);
                let screen = frame(&mut terminal, SIZE, vec![]);
                assert!(screen.painted_text_at(label).is_some(), "{typed}");
                assert!(
                    screen.painted_texts().any(|text| text.starts_with(detail)),
                    "{typed}"
                );
                let tab = test_support::key(Key::Tab, Modifiers::NONE);
                frame(&mut terminal, SIZE, vec![tab]);
                let editor = terminal.studies.script_editor.as_ref().unwrap();
                assert_eq!(editor.text(), completed);
            }
        }
    }

    #[test]
    fn script_editor_replaces_the_same_title_as_one_undoable_edit() {
        let title = "Session average";
        let mut terminal = terminal();
        let current = |terminal: &Terminal| {
            terminal
                .chart()
                .indicators()
                .filter(|(_, study)| study.registered_name() == title)
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };
        let wait_for = |terminal: &mut Terminal, id: SeriesId, expected| {
            for _ in 0..100 {
                frame(terminal, SIZE, vec![]);
                if terminal.chart().indicators().any(|(study_id, study)| {
                    study_id == id && study.values().line(0).last() == Some(&expected)
                }) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("study {id:?} did not compute {expected}");
        };

        apply_editor_script(
            &mut terminal,
            title,
            "plot(\"Value\", 7.0); plot(\"Extra\", 70.0);",
        );
        let [id] = current(&terminal).try_into().unwrap();
        let pane = terminal.chart().series_pane(id);
        let chained = terminal.chart_mut().add_indicator(Box::new(SMA::new(1)));
        terminal
            .chart_mut()
            .set_indicator_source(chained, StudySource::Study { id: id.0, plot: 1 })
            .unwrap();
        wait_for(&mut terminal, chained, 70.0);

        apply_editor_script(
            &mut terminal,
            title,
            "plot(\"Value\", 11.0); plot(\"Extra\", 110.0);",
        );
        assert_eq!(current(&terminal), [id]);
        assert_eq!(terminal.chart().series_pane(id), pane);
        wait_for(&mut terminal, id, 11.0);
        wait_for(&mut terminal, chained, 110.0);
        assert!(terminal.chart_mut().undo());
        assert_eq!(current(&terminal), [id]);
        wait_for(&mut terminal, id, 7.0);
        wait_for(&mut terminal, chained, 70.0);
        assert!(terminal.chart_mut().redo());
        wait_for(&mut terminal, id, 11.0);
        wait_for(&mut terminal, chained, 110.0);

        apply_editor_script(&mut terminal, title, "plot(\"Value\", 13.0);");
        wait_for(&mut terminal, id, 11.0);
        wait_for(&mut terminal, chained, 110.0);

        let count = terminal.chart().indicators().count();
        terminal.chart_mut().set_study_limit(Some(count));
        apply_editor_script(
            &mut terminal,
            title,
            "plot(\"Value\", 15.0); plot(\"Extra\", 150.0);",
        );
        wait_for(&mut terminal, id, 15.0);
        wait_for(&mut terminal, chained, 150.0);
        terminal.chart_mut().set_study_limit(Some(count - 1));
        apply_editor_script(
            &mut terminal,
            title,
            "plot(\"Value\", 17.0); plot(\"Extra\", 170.0);",
        );
        wait_for(&mut terminal, id, 15.0);
        wait_for(&mut terminal, chained, 150.0);
        assert!(terminal.chart_mut().undo());
        wait_for(&mut terminal, id, 11.0);
        wait_for(&mut terminal, chained, 110.0);
    }

    #[test]
    fn script_alerts_keep_the_version_they_were_created_with() {
        use egui_charts::model::{Alert, AlertCondition, AlertSource, AlertStatus, Timeframe};
        use egui_charts::services::AlertEngine;
        use egui_charts::ui::dialogs::AlertDialogAction;

        let title = "Alert level";
        let storage = Arc::new(MemoryStorage::default());
        let make = |engine: Arc<AlertEngine>| {
            let mut terminal = Terminal::new(Arc::new(TestFeed))
                .with_symbol("AAPL")
                .with_storage(storage.clone())
                .with_alerts(engine);
            for _ in 0..4 {
                frame(&mut terminal, SIZE, vec![]);
            }
            terminal
        };
        let triggered = |terminal: &mut Terminal, engine: &AlertEngine| {
            (0..20).any(|_| {
                frame(terminal, SIZE, vec![]);
                engine.alerts()[0].status == AlertStatus::Triggered
            })
        };

        let engine = Arc::new(AlertEngine::new());
        let mut terminal = make(engine.clone());
        apply_editor_script(&mut terminal, title, "plot(\"Value\", 10.0);");
        let (id, _) = terminal
            .chart()
            .indicators()
            .find(|(_, study)| study.registered_name() == title)
            .unwrap();
        // Paused until the edit, so that it can only trigger on what the evaluator runs afterwards.
        let mut alert = Alert::new("BTCUSD", AlertCondition::Above(5.0));
        alert.timeframe = Some(Timeframe::Day1);
        alert.source = AlertSource::Study {
            id: id.0.to_string(),
            output: 0,
        };
        alert.status = AlertStatus::Disabled;
        terminal.run(Action::AlertDialog(AlertDialogAction::Create(Box::new(
            alert,
        ))));
        apply_editor_script(&mut terminal, title, "plot(\"Value\", 1.0);");
        assert!(terminal.flush_storage());
        let mut saved = engine.alerts()[0].clone();
        saved.status = AlertStatus::Active;

        terminal.run(Action::AlertDialog(AlertDialogAction::Create(Box::new(
            saved.clone(),
        ))));
        assert!(
            triggered(&mut terminal, &engine),
            "the alert calculates the script it was created with"
        );

        let engine = Arc::new(AlertEngine::new().with_alerts(vec![saved]));
        let mut restarted = make(engine.clone());
        assert!(
            triggered(&mut restarted, &engine),
            "a restarted terminal rebuilds the script the alert was created with"
        );
    }

    #[test]
    fn script_editor_refuses_a_saved_strategy_title() {
        let title = "Stored strategy";
        let source = "if close > close[1] { entry(\"Long\", \"long\"); }";
        assert!(
            Script::compile(title, source, &IndicatorFactory::new())
                .unwrap()
                .places_orders()
        );
        let storage = Arc::new(MemoryStorage::default());
        let mut catalog = TemplateStore::new(StoreKind::Scripts);
        let ctx = egui::Context::default();
        catalog.set_storage(storage.clone());
        catalog.poll(&ctx);
        catalog.save(title, json!({ "source": source })).unwrap();
        catalog.poll(&ctx);
        let original = storage.get(StoreKind::Scripts, title).unwrap();

        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_storage(storage.clone());
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let before = terminal.chart().indicators().count();
        apply_editor_script(&mut terminal, title, "plot(\"Not a strategy\", 3.0);");
        assert_eq!(terminal.chart().indicators().count(), before);
        assert!(terminal.flush_storage());
        assert_eq!(storage.get(StoreKind::Scripts, title).unwrap(), original);
        assert!(!terminal.studies.indicators.factory().has(title));
    }

    #[test]
    fn applied_scripts_reopen_with_terminal_layouts() {
        use egui::{Key, Modifiers};
        use egui_charts::ui::top_toolbar::LayoutAction;

        let title = "Scripted Volume Delta";
        let storage = Arc::new(MemoryStorage::default());
        let make = || Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
        let open_and_apply = |terminal: &mut Terminal| {
            for _ in 0..6 {
                frame(terminal, SIZE, vec![]);
            }
            terminal.run(Action::TopToolbar(TopToolbarAction::OpenQuickSearch));
            frame(
                terminal,
                SIZE,
                vec![Event::Text("Script editor".to_owned())],
            );
            frame(
                terminal,
                SIZE,
                vec![test_support::key(Key::Enter, Modifiers::NONE)],
            );
            let position = (0..6)
                .find_map(|_| frame(terminal, SIZE, vec![]).painted_text_at("Apply"))
                .expect("the editor offers Apply");
            click(terminal, SIZE, position);
            assert!(
                terminal
                    .chart()
                    .indicators()
                    .any(|(_, study)| study.name() == title)
            );
        };
        let mut session = make();
        open_and_apply(&mut session);
        session
            .chart()
            .snapshot_with(session.studies.indicators.factory())
            .unwrap();
        assert!(session.flush_storage());

        let mut terminal = make().with_storage(storage.clone());
        for _ in 0..6 {
            frame(&mut terminal, SIZE, vec![]);
        }
        storage.hold();
        open_and_apply(&mut terminal);
        terminal.run(Action::Layout(LayoutAction::SaveAs("Pending".into())));
        assert!(storage.get(StoreKind::Layouts, "Pending").is_none());
        assert!(!terminal.flush_storage());
        storage.reject_held();
        assert!(!terminal.flush_storage());
        terminal.run(Action::Layout(LayoutAction::SaveAs("Failed".into())));
        assert!(storage.get(StoreKind::Layouts, "Failed").is_none());
        assert!(storage.get(StoreKind::Scripts, title).is_none());

        let position = frame(&mut terminal, SIZE, vec![])
            .painted_text_at("Apply")
            .unwrap();
        click(&mut terminal, SIZE, position);
        assert!(terminal.flush_storage());
        assert_eq!(
            terminal
                .chart()
                .indicators()
                .filter(|(_, study)| study.name() == title)
                .count(),
            1
        );
        let saved = storage
            .get(StoreKind::Scripts, title)
            .expect("saved script source");
        let document: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert!(
            document["template"]["source"]
                .as_str()
                .unwrap()
                .contains("lower_interval")
        );
        terminal.run(Action::Layout(LayoutAction::SaveAs("With volume".into())));
        assert!(storage.get(StoreKind::Layouts, "With volume").is_some());

        for fail_at_startup in [false, true] {
            if fail_at_startup {
                storage.fail_next_script_list();
            }
            let mut fresh = make().with_storage(storage.clone());
            fresh.run(Action::Layout(LayoutAction::Open("With volume".into())));
            for _ in 0..8 {
                frame(&mut fresh, SIZE, vec![]);
            }
            if fail_at_startup {
                assert!(fresh.studies.scripts.store.error.is_some());
                assert!(
                    !fresh
                        .chart()
                        .indicators()
                        .any(|(_, study)| study.name() == title)
                );
                fresh.run(Action::Layout(LayoutAction::Open("With volume".into())));
                for _ in 0..8 {
                    frame(&mut fresh, SIZE, vec![]);
                }
            }
            assert!(
                fresh
                    .chart()
                    .indicators()
                    .any(|(_, study)| study.name() == title)
            );
        }
    }

    #[test]
    fn script_editor_applies_volume_studies_to_live_chart_inputs() {
        use chrono::{DateTime, TimeDelta, Utc};
        use egui::{Key, Modifiers};
        use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply, Sink, Subscription};
        use egui_charts::model::{Bar, OrderSide, Tick, Timeframe};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Feed {
            sinks: Mutex<Vec<(Timeframe, Sink)>>,
        }
        fn at(minute: i64) -> DateTime<Utc> {
            let start: DateTime<Utc> = "2026-01-02T00:00:00Z".parse().unwrap();
            start + TimeDelta::minutes(minute)
        }
        fn bar(minute: i64, open: f64, close: f64, volume: f64) -> Bar {
            Bar::new(
                at(minute),
                open,
                open.max(close),
                open.min(close),
                close,
                volume,
            )
        }
        impl Datafeed for Feed {
            fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
                let bars = match request.timeframe {
                    Timeframe::Min1 => vec![
                        bar(0, 10.0, 11.0, 5.0),
                        bar(1, 11.0, 10.5, 3.0),
                        bar(60, 10.5, 12.0, 6.0),
                    ],
                    Timeframe::Hour1 => vec![bar(0, 10.0, 10.5, 8.0), bar(60, 10.5, 12.0, 6.0)],
                    timeframe => panic!("unexpected history request {timeframe:?}"),
                };
                reply.send(Ok(HistoryPage::new(
                    bars.into_iter()
                        .filter(|bar| request.since.is_none_or(|since| bar.time >= since))
                        .filter(|bar| request.before.is_none_or(|before| bar.time < before))
                        .collect(),
                    true,
                )));
            }

            fn subscribe(&self, sub: Subscription) {
                self.sinks.lock().unwrap().push((sub.timeframe, sub.sink));
            }
        }

        let feed = Arc::new(Feed::default());
        let mut terminal = Terminal::new(feed.clone())
            .with_symbol("VOLUME")
            .with_timeframe(Timeframe::Hour1);
        frame(&mut terminal, SIZE, vec![]);
        terminal.run(Action::TopToolbar(TopToolbarAction::OpenQuickSearch));
        frame(
            &mut terminal,
            SIZE,
            vec![Event::Text("Script editor".to_owned())],
        );
        frame(
            &mut terminal,
            SIZE,
            vec![test_support::key(Key::Enter, Modifiers::NONE)],
        );

        for (name, args, scripted) in [
            (
                "Volume Delta",
                r#"lower_interval = "1min""#,
                "Editor candle delta",
            ),
            (
                "Cumulative Volume Delta",
                r#"aggregation = "Ticks""#,
                "Editor tick delta",
            ),
        ] {
            assert!(
                terminal.studies.script_open,
                "Quick Search opens the editor"
            );
            terminal
                .studies
                .script_editor
                .as_mut()
                .unwrap()
                .open_document(
                    scripted,
                    format!(r#"plot("Delta", study("{name}", {args}));"#),
                );
            let pos = (0..6)
                .find_map(|_| frame(&mut terminal, SIZE, vec![]).painted_text_at("Apply"))
                .expect("the editor offers Apply");
            click(&mut terminal, SIZE, pos);
            assert!(
                terminal
                    .chart()
                    .indicators()
                    .any(|(_, study)| study.name() == scripted)
            );
            let mut native = IndicatorFactory::new().create(name).unwrap();
            if name == "Cumulative Volume Delta" {
                native
                    .set_input("aggregation", InputValue::Choice(1))
                    .unwrap();
            } else {
                native
                    .set_input(
                        "lower_interval",
                        InputValue::Timeframe(Some(Timeframe::Min1)),
                    )
                    .unwrap();
            }
            terminal.chart_mut().add_indicator(native);
        }

        let sink_for = |interval| {
            feed.sinks
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(timeframe, sink)| *timeframe == interval && sink.is_active())
                .map(|(_, sink)| sink.clone())
                .expect("the chart subscribed to the requested interval")
        };
        let wait_for = |terminal: &mut Terminal, candles: &[f64], ticks: &[f64]| {
            let line = |terminal: &Terminal, name| {
                terminal
                    .chart()
                    .indicators()
                    .find(|(_, study)| study.name() == name)
                    .unwrap()
                    .1
                    .values()
                    .line(0)
                    .to_vec()
            };
            for _ in 0..100 {
                frame(terminal, SIZE, vec![]);
                let compares = [
                    (
                        line(terminal, "Editor candle delta"),
                        line(terminal, "Volume Delta"),
                        candles,
                    ),
                    (
                        line(terminal, "Editor tick delta"),
                        line(terminal, "Cumulative Volume Delta"),
                        ticks,
                    ),
                ];
                if compares
                    .iter()
                    .all(|(script, native, expected)| script == native && native == expected)
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(line(terminal, "Volume Delta"), candles, "native candles");
            assert_eq!(
                line(terminal, "Editor candle delta"),
                candles,
                "scripted candles"
            );
            assert_eq!(
                line(terminal, "Cumulative Volume Delta"),
                ticks,
                "native ticks"
            );
            assert_eq!(line(terminal, "Editor tick delta"), ticks, "scripted ticks");
        };

        for _ in 0..10 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let main = sink_for(Timeframe::Hour1);
        main.push_tick(Tick::new(at(10), 10.0, 5.0, Some(OrderSide::Buy)));
        main.push_tick(Tick::new(at(20), 10.0, 3.0, Some(OrderSide::Sell)));
        main.push_tick(Tick::new(at(70), 11.0, 4.0, Some(OrderSide::Buy)));
        wait_for(&mut terminal, &[2.0, 6.0], &[2.0, 6.0]);

        sink_for(Timeframe::Min1).push_bar(bar(61, 12.0, 11.0, 2.0));
        main.push_bar(bar(60, 10.5, 11.0, 8.0));
        main.push_tick(Tick::new(at(80), 11.0, 1.0, Some(OrderSide::Sell)));
        wait_for(&mut terminal, &[2.0, 4.0], &[2.0, 5.0]);
    }

    fn terminal() -> Terminal {
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        terminal
    }

    fn open_profiles_dialog(terminal: &mut Terminal) {
        terminal.run(Action::TopToolbar(TopToolbarAction::OpenIndicators));
        for _ in 0..12 {
            frame(terminal, SIZE, vec![]);
            if terminal
                .studies
                .indicators
                .factory()
                .has("Options Volume Profile")
            {
                break;
            }
        }
        let profiles = frame(terminal, SIZE, vec![])
            .text_at("Profiles")
            .expect("the chooser offers the Profiles page");
        click(terminal, SIZE, profiles);
    }

    /// The terminal's chooser passes the resolved instrument and feed capabilities to the
    /// dialog, so a declared chain registers the existing Options Volume Profile. The profile
    /// keeps its chain defaults and derived status caption, while Expected move method waits
    /// for Expected move to be enabled.
    #[test]
    fn terminal_options_profile_uses_chain_capabilities_and_derived_caption() {
        use egui_charts::data::{
            FeedError, FeedService, OptionChain, OptionChainQuery, OptionKind,
        };

        let dates = TestFeed::option_dates();
        assert!(dates.windows(2).all(|pair| pair[0] < pair[1]));
        let chain = OptionChain::new(
            &TestFeed,
            OptionChainQuery::new("AAPL", dates[0]..=*dates.last().unwrap()),
            || {},
        )
        .unwrap();
        let rows = chain.rows();
        assert!(!rows.is_empty());
        assert!(rows.windows(2).all(|pair| pair[0].symbol != pair[1].symbol));
        assert!(rows.iter().all(|row| {
            row.expiry >= dates[0]
                && row.expiry <= *dates.last().unwrap()
                && row.multiplier == Some(100.0)
                && row.bid.is_some()
                && row.ask.is_some()
                && row.volume.is_some()
                && row.open_interest.is_some()
                && row.implied_volatility.is_some()
                && matches!(row.kind, OptionKind::Call | OptionKind::Put)
        }));
        let unsupported = OptionChain::new(
            &TestFeed,
            OptionChainQuery::new("EURUSD", dates[0]..=*dates.last().unwrap()),
            || {},
        )
        .unwrap();
        assert!(matches!(unsupported.error(), Some(FeedError::NotSupported)));

        let mut terminal = terminal();
        let instrument = terminal
            .chart()
            .instrument()
            .expect("the feed resolves AAPL");
        assert_eq!(instrument.symbol, "AAPL");
        assert!(
            terminal
                .chart()
                .feed_capabilities()
                .is_some_and(|capabilities| {
                    capabilities.declares(FeedService::OptionChain, instrument)
                })
        );

        open_profiles_dialog(&mut terminal);
        let row = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Options Volume Profile"))
            .expect("the registered chain profile is listed");
        click(&mut terminal, SIZE, row);
        let id = terminal
            .chart()
            .indicators()
            .find(|(_, study)| study.name() == "Options Volume Profile")
            .map(|(id, _)| id)
            .expect("the chooser adds the chain profile");

        let study = terminal.chart_mut().indicator_mut(id).unwrap();
        let inputs = study.inputs();
        let input = |id: &str| inputs.iter().find(|input| input.id == id).unwrap();
        assert_eq!(input("layout").value, InputValue::Choice(1));
        assert!(input("values_color").style);
        assert!(matches!(input("values_color").value, InputValue::Color(_)));
        assert!(!input("move_method").is_shown(&inputs));
        assert!(matches!(
            input("expected_move").value,
            InputValue::Toggle(false)
        ));

        let caption = terminal
            .chart()
            .indicator_inputs(id)
            .expect("the chart derives the status caption");
        assert!(caption.starts_with("At expiration"), "{caption}");
        assert!(caption.contains("Volume"), "{caption}");

        let study = terminal.chart_mut().indicator_mut(id).unwrap();
        study
            .set_input("expected_move", InputValue::Toggle(true))
            .unwrap();
        let inputs = study.inputs();
        assert!(
            inputs
                .iter()
                .find(|input| input.id == "move_method")
                .unwrap()
                .is_shown(&inputs)
        );
    }

    /// Rebinding the active chart to a feed with option chains asks that feed for expiries
    /// instead of the terminal's original feed.
    #[test]
    fn terminal_options_profile_follows_rebound_chart_feed() {
        use egui_charts::data::FeedService;

        let mut terminal = Terminal::new(Arc::new(PlainFeed)).with_symbol("AAPL");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let instrument = terminal
            .chart()
            .instrument()
            .expect("the original feed resolves AAPL");
        assert!(
            !terminal
                .chart()
                .feed_capabilities()
                .is_some_and(|capabilities| {
                    capabilities.declares(FeedService::OptionChain, instrument)
                })
        );

        terminal.chart_mut().set_feed(Arc::new(TestFeed));
        for _ in 0..8 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let instrument = terminal
            .chart()
            .instrument()
            .expect("the replacement feed resolves AAPL");
        assert!(
            terminal
                .chart()
                .feed_capabilities()
                .is_some_and(|capabilities| {
                    capabilities.declares(FeedService::OptionChain, instrument)
                })
        );

        open_profiles_dialog(&mut terminal);
        let row = (0..6)
            .find_map(|_| frame(&mut terminal, SIZE, vec![]).text_at("Options Volume Profile"))
            .expect("the chooser follows the rebound chart feed");
        click(&mut terminal, SIZE, row);
        assert!(
            terminal
                .chart()
                .indicators()
                .any(|(_, study)| study.name() == "Options Volume Profile")
        );
    }

    /// Without the chain service there is no profile to add, and the terminal stays on its
    /// existing catalogue.
    #[test]
    fn terminal_options_profile_stays_hidden_without_chain_support() {
        use egui_charts::data::FeedService;

        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("EURUSD");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let instrument = terminal
            .chart()
            .instrument()
            .expect("the feed resolves EURUSD");
        assert_eq!(instrument.symbol, "EURUSD");
        assert!(
            terminal
                .chart()
                .feed_capabilities()
                .is_some_and(|capabilities| {
                    !capabilities.declares(FeedService::OptionChain, instrument)
                })
        );
        terminal.run(Action::TopToolbar(TopToolbarAction::OpenIndicators));
        for _ in 0..8 {
            frame(&mut terminal, SIZE, vec![]);
        }
        assert!(
            !terminal
                .studies
                .indicators
                .factory()
                .has("Options Volume Profile")
        );
        assert!(
            !terminal
                .studies
                .indicators
                .indicators()
                .iter()
                .any(|info| info.id == "Options Volume Profile")
        );
    }

    fn settings(terminal: &mut Terminal, state: ChartSettingsState) {
        terminal.run(Action::Settings(SettingsAction::Apply(Box::new(state))));
    }

    /// The text the terminal asked the host to copy since the last frame.
    fn copied(terminal: &Terminal) -> Vec<String> {
        terminal.ctx().output(|output| {
            output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    fn secondary_click(terminal: &mut Terminal, pos: Pos2) {
        frame(terminal, SIZE, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Default::default(),
            };
            frame(terminal, SIZE, vec![event]);
        }
    }

    /// The point on the main series of the fifth bar from the right.
    fn on_series(terminal: &Terminal) -> Pos2 {
        let chart = terminal.chart();
        let map = chart.get_chart_mapping();
        let index = chart.state().shown().len() - 5;
        Pos2::new(
            map.idx_to_x(index),
            map.price_to_y(chart.state().shown()[index].close),
        )
    }

    /// Guards that the terminal lists and adds the host's constructors through both entry
    /// points, in their categories, while the default terminal keeps the built-in catalogue.
    #[test]
    fn host_factory_reaches_the_browser_and_toolbar() {
        for (category, section) in [
            (None, "Built-ins"),
            (Some(IndicatorFactory::PERSONAL), "My scripts"),
            (Some(IndicatorFactory::COMMUNITY), "Community"),
            (Some(IndicatorFactory::CUSTOM), "Built-ins"),
        ] {
            for browser in [true, false] {
                let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
                let (name, query, period) = if let Some(category) = category {
                    let mut factory = IndicatorFactory::new();
                    factory.register_in(category, "Host average", || Box::new(SMA::new(42)));
                    terminal = terminal.with_indicator_factory(factory);
                    ("Host average", "Host average", 42)
                } else {
                    ("SMA", "Simple Moving Average", 9)
                };
                for _ in 0..4 {
                    frame(&mut terminal, SIZE, vec![]);
                }
                let before = terminal.chart().indicators().count();
                if browser {
                    terminal.run(Action::TopToolbar(TopToolbarAction::OpenIndicators));
                    frame(&mut terminal, SIZE, vec![]);
                    frame(&mut terminal, SIZE, vec![Event::Text(query.into())]);
                    let tab = frame(&mut terminal, SIZE, vec![])
                        .text_at(section)
                        .expect("the browser offers the study's category");
                    click(&mut terminal, SIZE, tab);
                    let row = frame(&mut terminal, SIZE, vec![])
                        .text_at("Simple Moving Average")
                        .expect("the browser lists the study in its category");
                    click(&mut terminal, SIZE, row);
                } else {
                    terminal.run(Action::TopToolbar(TopToolbarAction::AddIndicator(
                        name.into(),
                    )));
                }
                let studies: Vec<_> = terminal.chart().indicators().collect();
                assert_eq!(studies.len(), before + 1, "{category:?}, browser={browser}");
                assert_eq!(
                    studies.last().unwrap().1.inputs()[0].value,
                    InputValue::Length(period)
                );
                if category.is_some() {
                    assert!(terminal.studies.indicators.factory().has("RSI"));
                }
            }
        }
    }

    /// A favourite pair study added from the toolbar asks for its symbols before it reaches
    /// the chart, instead of comparing the chart with itself.
    #[test]
    fn toolbar_pair_study_asks_for_symbols_before_adding() {
        let mut terminal = terminal();
        let before = terminal.chart().indicators().count();
        terminal.run(Action::TopToolbar(TopToolbarAction::AddIndicator(
            "Ratio".into(),
        )));
        assert_eq!(
            terminal.chart().indicators().count(),
            before,
            "the study is not added before its symbols are confirmed"
        );
        assert!(
            terminal.studies.indicators.is_open(),
            "the dialog opens on the symbol prompt"
        );
    }

    /// Guards the study menu's host part: a study added from another study's menu takes that
    /// study as its source, and Copy and Add to favourites reach the clipboard and the dialog.
    #[test]
    fn study_menu_host_actions_keep_sources_and_clipboard_settings() {
        let mut terminal = terminal();
        let parent = terminal.chart_mut().add_indicator(Box::new(SMA::new(7)));
        let menu = |action| Action::ChartMenu(ChartContextAction::Study { id: parent, action });
        assert!(
            terminal
                .run(menu(StudyContextMenuAction::AddToFavorites("SMA".into())))
                .is_none()
        );
        assert!(terminal.studies.indicators.favorites.contains("SMA"));
        assert!(terminal.run(menu(StudyContextMenuAction::Copy)).is_none());
        let [text] = <[String; 1]>::try_from(copied(&terminal)).expect("one copy");
        assert!(text.contains("SMA") && text.contains("7"), "{text}");

        assert!(
            terminal
                .run(menu(StudyContextMenuAction::AddIndicator))
                .is_none()
        );
        for _ in 0..2 {
            frame(&mut terminal, SIZE, vec![]);
        }
        frame(
            &mut terminal,
            SIZE,
            vec![Event::Text("Simple Moving".into())],
        );
        let row = frame(&mut terminal, SIZE, vec![])
            .text_at("Simple Moving Average")
            .expect("the dialog lists the study");
        click(&mut terminal, SIZE, row);
        let child = terminal
            .chart()
            .indicators()
            .find(|(id, study)| *id != parent && study.name() == "SMA")
            .expect("the dialog adds the selected study")
            .1;
        assert_eq!(
            child.source(),
            Some(StudySource::Study {
                id: parent.0,
                plot: 0
            })
        );
    }

    /// Guards the settings mapping and its validation: a valid state reaches the chart and
    /// is read back by the dialog, and an invalid one changes neither the chart nor the state.
    #[test]
    fn display_settings_apply_styles_and_read_back() {
        let mut terminal = terminal();
        let mut state = terminal.studies.settings.clone();
        state.candle_colors = serde_json::from_str("{}").unwrap();
        state.chart_basic_styles.background_type = BackgroundType::VerticalGradient;
        state.chart_basic_styles.background_gradient_top = Color32::RED;
        state.chart_basic_styles.background_gradient_bottom = Color32::BLUE;
        state.crosshair.line_width = 3.0;
        state.crosshair.line_style = LineStyle::Solid;
        state.crosshair.color = Color32::GREEN;
        state.precision = PrecisionMode::Decimals5;
        state.watermark.mode = WatermarkMode::Symbol;
        state.margins.top_percent = 12.5;
        state.margins.bottom_percent = 7.5;
        state.margins.right_bars = 17.0;
        settings(&mut terminal, state.clone());
        let chart = terminal.chart();
        assert_eq!(chart.config().candle_border_width, 0.0);
        assert_eq!(
            chart.config().background_style,
            BackgroundStyle::VerticalGradient {
                top_color: Color32::RED,
                bottom_color: Color32::BLUE,
            }
        );
        let crosshair = &chart.chart_options().crosshair;
        assert_eq!(crosshair.vert_line_style, LineStyle::Solid);
        assert_eq!(crosshair.horz_line_width, 3.0);
        assert_eq!(crosshair.vert_line_color, Color32::GREEN);
        assert!(chart.config().show_watermark);
        let scale = chart.state().price_scale();
        assert_eq!(
            scale.map(Default::default(), 0.0, 1.0).price_precision(),
            Some(5)
        );
        assert_eq!(scale.options().scale_margins.top, 0.125);
        assert_eq!(scale.options().scale_margins.bottom, 0.075);
        terminal.run(Action::TopToolbar(TopToolbarAction::OpenSettings));
        let read = terminal.studies.settings_dialog.settings();
        assert_eq!(read.crosshair, state.crosshair);
        assert_eq!(read.precision, state.precision);
        assert_eq!(read.margins, state.margins);

        let before = terminal.studies.settings.clone();
        for (timezone, top, bottom, width) in [
            ("Unknown", 10.0, 10.0, 1.0),
            ("UTC", f32::NAN, 10.0, 1.0),
            ("UTC", 101.0, 0.0, 1.0),
            ("UTC", -1.0, 10.0, 1.0),
            ("UTC", 10.0, 10.0, 0.0),
        ] {
            let mut invalid = state.clone();
            invalid.timezone = timezone.into();
            invalid.margins.top_percent = top;
            invalid.margins.bottom_percent = bottom;
            invalid.crosshair.line_width = width;
            invalid.candle_colors.body_up = Color32::YELLOW;
            settings(&mut terminal, invalid);
            assert_eq!(terminal.studies.settings, before);
            assert_ne!(terminal.chart().config().bullish_color, Color32::YELLOW);
        }
    }

    /// Guards that the dialog opens on what the chart shows now, not on the last applied state,
    /// and that applying it unchanged leaves the chart as it was.
    #[test]
    fn opening_settings_keeps_the_charts_current_display() {
        for (_, theme) in egui_charts::theme::presets() {
            let mut terminal = terminal();
            let mut config = terminal.chart().config().clone().with_theme(&theme);
            config.show_quote_boxes = false;
            config.show_left_axis = true;
            config.show_right_axis = false;
            config.show_countdown = false;
            let chart = terminal.chart_mut();
            chart.price_scale_mut().options_mut().mode =
                egui_charts::scales::PriceScaleMode::Percentage;
            chart.price_scale_mut().set_range(-5.0, 5.0);
            *chart.config_mut() = config.clone();
            terminal.run(Action::TopToolbar(TopToolbarAction::OpenSettings));
            let state = terminal.studies.settings_dialog.settings().clone();
            assert!(state.scales_and_lines.percentage_scale);
            assert!(!state.scales_and_lines.auto_scale);
            settings(&mut terminal, state);
            let applied = terminal.chart().config();
            assert!(!applied.show_quote_boxes && !applied.show_countdown);
            assert!(applied.show_left_axis && !applied.show_right_axis);
            assert_eq!(applied.grid_color, config.grid_color);
            assert_eq!(applied.background_color, config.background_color);
            assert_eq!(applied.bullish_color, config.bullish_color);
            assert_eq!(applied.bearish_color, config.bearish_color);
        }
    }

    /// Guards that the toolbar, the series menu, a double click on the series and a click on the
    /// price axis open the same dialog, on the chart's current display.
    #[test]
    fn settings_entry_points_open_the_same_chart_dialog() {
        for entry in ["top", "series", "double-click", "axis"] {
            let mut terminal = terminal();
            terminal.chart_mut().config_mut().show_quote_boxes = false;
            terminal.chart_mut().config_mut().show_countdown = false;
            match entry {
                "top" => {
                    terminal.run(Action::TopToolbar(TopToolbarAction::OpenSettings));
                }
                "series" => {
                    terminal.run(Action::ChartMenu(ChartContextAction::Series(
                        SeriesContextMenuAction::OpenSettings,
                    )));
                }
                _ => {
                    let pos = if entry == "axis" {
                        let map = terminal.chart().get_chart_mapping();
                        Pos2::new(
                            map.rect.right() + terminal.chart().config().right_axis_width / 2.0,
                            map.rect.bottom() + 14.0,
                        )
                    } else {
                        on_series(&terminal)
                    };
                    frame(&mut terminal, SIZE, vec![Event::PointerMoved(pos)]);
                    for _ in 0..if entry == "axis" { 1 } else { 2 } {
                        for pressed in [true, false] {
                            let event = Event::PointerButton {
                                pos,
                                pressed,
                                button: PointerButton::Primary,
                                modifiers: Default::default(),
                            };
                            frame(&mut terminal, SIZE, vec![event]);
                        }
                    }
                }
            }
            let dialog = &terminal.studies.settings_dialog;
            assert!(dialog.is_open, "{entry} must open chart settings");
            assert!(!dialog.settings().status_line.show_quote_boxes, "{entry}");
            assert_eq!(dialog.settings().chart_type, terminal.chart().chart_type());
        }
    }

    #[test]
    fn chart_settings_shows_electronic_trading_hours_for_futures() {
        use chrono::{NaiveTime, Weekday::*};
        use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply};
        use egui_charts::model::{Instrument, Session, SessionWindow, SymbolType};

        struct FuturesFeed(Instrument);
        impl Datafeed for FuturesFeed {
            fn resolve(&self, _symbol: &str, reply: Reply<Instrument>) {
                reply.send(Ok(self.0.clone()));
            }
            fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
                TestFeed.history(request, reply);
            }
        }

        let at = |hour, minute| NaiveTime::from_hms_opt(hour, minute, 0).unwrap();
        let weekdays = [Mon, Tue, Wed, Thu, Fri];
        let futures = Instrument::new("ESZ2026")
            .with_symbol_type(SymbolType::Futures)
            .with_session(
                Session::new([SessionWindow::new(weekdays, at(9, 30), at(16, 0))])
                    .with_extended_windows([SessionWindow::new(weekdays, at(16, 0), at(9, 30))]),
            );

        let mut terminal = Terminal::new(Arc::new(FuturesFeed(futures))).with_symbol("ESZ2026");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        terminal.run(Action::TopToolbar(TopToolbarAction::OpenSettings));
        let mut shown = frame(&mut terminal, SIZE, vec![]);
        for _ in 0..4 {
            shown = frame(&mut terminal, SIZE, vec![]);
        }
        let anchor = shown
            .text_at("Precision")
            .or_else(|| shown.text_at("Candles"))
            .or_else(|| shown.text_at("Symbol"))
            .expect("chart settings Symbol tab is visible");
        frame(&mut terminal, SIZE, vec![Event::PointerMoved(anchor)]);
        let mut shown = frame(
            &mut terminal,
            SIZE,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                source: egui::MouseWheelSource::Wheel,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0.0, -400.0),
                modifiers: Default::default(),
            }],
        );
        for _ in 0..2 {
            shown = frame(&mut terminal, SIZE, vec![]);
        }
        assert!(
            shown.text_at("Electronic trading hours").is_some(),
            "futures chart settings must offer the Electronic trading hours row"
        );
    }

    /// Guards that a Copy price action without a picked row follows the instrument's precision,
    /// from the chart menu and from the series menu, which the demo showed but never performed.
    #[test]
    fn copy_price_uses_the_selected_instruments_precision() {
        let mut terminal = terminal();
        for (symbol, price, expected) in [
            ("AAPL", 123.45678, "123.46"),
            ("AAPL", -0.001, "0.00"),
            ("EURUSD", 1.12345678, "1.12346"),
        ] {
            terminal.run(Action::SymbolPicked(Box::new(
                egui_charts::model::Instrument::new(symbol),
            )));
            for _ in 0..4 {
                frame(&mut terminal, SIZE, vec![]);
            }
            terminal.run(Action::ChartMenu(ChartContextAction::Chart(
                ContextMenuAction::CopyPrice(price),
            )));
            assert_eq!(copied(&terminal).last().map(String::as_str), Some(expected));
        }
        terminal.run(Action::SymbolPicked(Box::new(
            egui_charts::model::Instrument::new("AAPL"),
        )));
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let pos = on_series(&terminal);
        secondary_click(&mut terminal, pos);
        let bar = terminal.chart().state().shown().len() - 5;
        let close = terminal.chart().state().shown()[bar].close;
        terminal.run(Action::ChartMenu(ChartContextAction::Series(
            SeriesContextMenuAction::CopyPrice,
        )));
        let text = copied(&terminal).pop().expect("the series menu copies");
        assert_eq!(text, format!("{close:.2}"));
    }

    /// Guards that a picked Copy price row copies the text it showed, from the chart menu and
    /// from the series menu, where the terminal wrote the instrument's precision: #4898.
    #[test]
    fn copy_price_copies_the_text_of_the_picked_row() {
        let mut terminal = terminal();
        terminal
            .chart_mut()
            .price_scale_mut()
            .set_price_precision(Some(4));
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        // One frame, returning the text it asked the host to copy.
        let step = |terminal: &mut Terminal, event| {
            let ctx = terminal.ctx();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, SIZE)),
                    time: Some(ctx.input(|input| input.time) + 0.1),
                    events: vec![event],
                    ..Default::default()
                },
                |ui| drop(terminal.show(ui)),
            );
            let text = output
                .platform_output
                .commands
                .iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                });
            output.drop_without_applying_deltas();
            text
        };
        for menu in ["chart", "series"] {
            let on = on_series(&terminal);
            let rect = terminal.chart().get_chart_mapping().rect;
            // Away from the bar, so the click opens the chart's menu, not the series'.
            let off = if on.y > rect.center().y {
                rect.top() + 20.0
            } else {
                rect.bottom() - 20.0
            };
            let pos = if menu == "chart" {
                Pos2::new(on.x, off)
            } else {
                on
            };
            secondary_click(&mut terminal, pos);
            let shown = frame(&mut terminal, SIZE, vec![]);
            assert_eq!(
                shown.text_at("Add indicator on AAPL…").is_some(),
                menu == "series",
                "{menu}"
            );
            let row = shown
                .text_starting_with("Copy price ")
                .unwrap_or_else(|| panic!("{menu}: no Copy price row"));
            step(&mut terminal, Event::PointerMoved(row));
            let texts: Vec<_> = [true, false]
                .into_iter()
                .filter_map(|pressed| {
                    let event = Event::PointerButton {
                        pos: row,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    step(&mut terminal, event)
                })
                .collect();
            let [text] = <[_; 1]>::try_from(texts).expect("one copy");
            assert!(
                shown.text_at(&format!("Copy price {text}")).is_some(),
                "{menu}: {text} is not the row's text"
            );
            assert_eq!(
                text.split_once('.').map(|(_, decimals)| decimals.len()),
                Some(4),
                "{menu}: {text}"
            );
            // Clicks this soon after the menu's would be a double click on the chart.
            for _ in 0..20 {
                frame(&mut terminal, SIZE, vec![]);
            }
        }
    }

    /// Guards that starred studies are saved with the settings and restored on the next start.
    #[test]
    fn indicator_favourites_survive_a_restart() {
        let storage = Arc::new(MemoryStorage::default());
        let start = || {
            let mut terminal = Terminal::new(Arc::new(TestFeed))
                .with_symbol("AAPL")
                .with_storage(storage.clone());
            test_support::frame(&mut terminal, SIZE, vec![]);
            terminal
        };
        let mut first = start();
        first
            .studies
            .indicators
            .favorites
            .extend(["SMA".to_owned(), "RSI".to_owned()]);
        test_support::frame(&mut first, SIZE, vec![]);
        drop(first);
        let restored = start();
        assert_eq!(
            restored.studies.indicators.preferences().favorites,
            ["RSI".to_owned(), "SMA".to_owned()].into_iter().collect()
        );
    }

    /// Guards that hiding all studies follows what the chart shows: the group switches
    /// alternate, and each study keeps its own visibility (#4797).
    #[test]
    fn hide_all_indicators_alternates() {
        let mut terminal = terminal();
        for period in [3, 5] {
            terminal
                .chart_mut()
                .add_indicator(Box::new(SMA::new(period)));
        }
        let own_visibility = |terminal: &Terminal| {
            terminal
                .chart()
                .indicators()
                .map(|(_, study)| study.is_visible())
                .collect::<Vec<_>>()
        };
        let own = own_visibility(&terminal);
        assert!(own.len() >= 2 && own.iter().all(|v| *v));

        terminal.run(Action::DrawingToolbar(
            DrawingToolbarAction::HideAllIndicators,
        ));
        assert!(terminal.chart().editable_indicators_hidden());
        assert_eq!(own_visibility(&terminal), own);

        terminal.run(Action::DrawingToolbar(
            DrawingToolbarAction::HideAllIndicators,
        ));
        assert!(!terminal.chart().editable_indicators_hidden());
        assert!(!terminal.chart().indicators_hidden());
        assert_eq!(own_visibility(&terminal), own);
    }

    /// Adding a volume study, applying its settings, and loading a template use the library's
    /// derived captions instead of manual summaries (#4470).
    #[test]
    fn derived_study_captions_in_terminal() {
        use egui_charts::model::Timeframe;

        let mut terminal = terminal();
        terminal.run(Action::TopToolbar(TopToolbarAction::AddIndicator(
            "Cumulative Volume Delta".into(),
        )));
        let id = terminal
            .chart()
            .indicators()
            .find(|(_, study)| study.name() == "Cumulative Volume Delta")
            .map(|(id, _)| id)
            .expect("CVD is added");

        // Add: default CVD caption is "Session" (omits false, 60 and Time).
        assert_eq!(terminal.chart().indicator_inputs(id), Some("Session"));

        let settings = terminal
            .chart()
            .indicators()
            .find(|(candidate, _)| *candidate == id)
            .unwrap()
            .1
            .settings();

        // Apply: Time vs Ticks
        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![("aggregation".into(), InputValue::Choice(1))],
            settings.clone(),
        ));
        assert_eq!(terminal.chart().indicator_inputs(id), Some("Session Ticks"));

        // Apply: Session vs Interval
        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![
                ("anchor".into(), InputValue::Choice(7)),
                ("anchor_minutes".into(), InputValue::Length(60)),
            ],
            settings.clone(),
        ));
        assert_eq!(
            terminal.chart().indicator_inputs(id),
            Some("Interval 60 Ticks")
        );

        // Switch back to Time aggregation: default Time is omitted.
        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![("aggregation".into(), InputValue::Choice(0))],
            settings.clone(),
        ));
        assert_eq!(terminal.chart().indicator_inputs(id), Some("Interval 60"));

        // Switch back to Session anchor: unused anchor_minutes 60 is omitted.
        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![("anchor".into(), InputValue::Choice(0))],
            settings.clone(),
        ));
        assert_eq!(terminal.chart().indicator_inputs(id), Some("Session"));

        // Retained custom interval: enabled shows timeframe; disabled omits retained timeframe.
        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![
                ("custom_interval".into(), InputValue::Toggle(true)),
                (
                    "lower_interval".into(),
                    InputValue::Timeframe(Some(Timeframe::Min1)),
                ),
            ],
            settings.clone(),
        ));
        assert_eq!(terminal.chart().indicator_inputs(id), Some("1min Session"));

        terminal.apply_study_edit(StudyEdit::new(
            id,
            vec![("custom_interval".into(), InputValue::Toggle(false))],
            settings.clone(),
        ));
        assert_eq!(terminal.chart().indicator_inputs(id), Some("Session"));

        // Template loading: loading a template derives captions for restored studies.
        let default_template = terminal.chart().study_template_set();
        terminal.remove_all_studies();
        assert_eq!(terminal.chart().indicators().count(), 0);

        terminal.load_study_template(&default_template);
        let restored_id = terminal
            .chart()
            .indicators()
            .find(|(_, study)| study.name() == "Cumulative Volume Delta")
            .map(|(id, _)| id)
            .expect("CVD is restored");
        assert_eq!(
            terminal.chart().indicator_inputs(restored_id),
            Some("Session")
        );

        // Template loading with custom settings (Interval 60 Ticks) also derives correctly.
        terminal.apply_study_edit(StudyEdit::new(
            restored_id,
            vec![
                ("anchor".into(), InputValue::Choice(7)),
                ("anchor_minutes".into(), InputValue::Length(60)),
                ("aggregation".into(), InputValue::Choice(1)),
            ],
            settings,
        ));
        assert_eq!(
            terminal.chart().indicator_inputs(restored_id),
            Some("Interval 60 Ticks")
        );

        let custom_template = terminal.chart().study_template_set();
        terminal.remove_all_studies();
        assert_eq!(terminal.chart().indicators().count(), 0);

        terminal.load_study_template(&custom_template);
        let restored_custom_id = terminal
            .chart()
            .indicators()
            .find(|(_, study)| study.name() == "Cumulative Volume Delta")
            .map(|(id, _)| id)
            .expect("CVD with custom settings is restored");
        assert_eq!(
            terminal.chart().indicator_inputs(restored_custom_id),
            Some("Interval 60 Ticks")
        );
    }

    /// A test feed for #4852 on which `ES1!` and `NQ1!` are futures contracts. It records the
    /// symbol of every initial history load, which a chart also makes when it reloads.
    #[derive(Default)]
    struct FuturesFeed {
        loads: std::sync::Mutex<Vec<String>>,
    }

    impl egui_charts::data::Datafeed for FuturesFeed {
        fn resolve(
            &self,
            symbol: &str,
            reply: egui_charts::data::Reply<egui_charts::model::Instrument>,
        ) {
            let instrument = egui_charts::model::Instrument::new(symbol);
            reply.send(Ok(if symbol.ends_with("1!") {
                instrument.with_symbol_type(SymbolType::Futures)
            } else {
                instrument
            }));
        }
        fn history(
            &self,
            request: egui_charts::data::HistoryRequest,
            reply: egui_charts::data::Reply<egui_charts::data::HistoryPage>,
        ) {
            if request.before.is_none() {
                self.loads.lock().unwrap().push(request.symbol.clone());
            }
            TestFeed.history(request, reply);
        }
    }

    impl FuturesFeed {
        /// The symbols loaded since the last call.
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.loads.lock().unwrap())
        }
    }

    /// What a host's `set` was called with, in order.
    type FuturesCalls = std::rc::Rc<std::cell::RefCell<Vec<(String, bool, bool)>>>;

    /// A terminal on `symbol` whose host, unless `host` is false, records the futures data
    /// choices it is handed and keeps one state per symbol, starting on the chart defaults. It
    /// reports a change of that state unless `refuse` is set, when it reports none and keeps it.
    fn futures_terminal(
        symbol: &str,
        host: bool,
    ) -> (
        Terminal,
        Arc<FuturesFeed>,
        FuturesCalls,
        std::rc::Rc<std::cell::Cell<bool>>,
    ) {
        let feed = Arc::new(FuturesFeed::default());
        let calls = FuturesCalls::default();
        let refuse = std::rc::Rc::new(std::cell::Cell::new(false));
        let mut terminal = Terminal::new(feed.clone())
            .with_symbol(symbol)
            .with_storage(Arc::new(MemoryStorage::default()));
        if host {
            let (calls, refuse) = (calls.clone(), refuse.clone());
            let mut feeds = std::collections::HashMap::new();
            terminal = terminal.with_futures_data(move |symbol, back_adjust, settlement| {
                calls
                    .borrow_mut()
                    .push((symbol.to_owned(), back_adjust, settlement));
                if refuse.get() {
                    return false;
                }
                let current = feeds.entry(symbol.to_owned()).or_insert((false, true));
                let changed = *current != (back_adjust, settlement);
                *current = (back_adjust, settlement);
                changed
            });
        }
        settle_futures(&mut terminal);
        (terminal, feed, calls, refuse)
    }

    fn settle_futures(terminal: &mut Terminal) {
        for _ in 0..6 {
            frame(terminal, SIZE, vec![]);
        }
    }

    /// The futures data choices of chart slot `slot`.
    fn futures_choices(terminal: &Terminal, slot: usize) -> (bool, bool) {
        let state = ChartSettingsState::from_chart(&terminal.charts[slot]);
        (state.back_adjust_futures, state.settlement_as_close)
    }

    /// Gives chart slot `slot` the futures data choices `choices` as a user edit.
    fn set_futures_choices(terminal: &mut Terminal, slot: usize, choices: (bool, bool)) {
        let mut state = ChartSettingsState::from_chart(&terminal.charts[slot]);
        (state.back_adjust_futures, state.settlement_as_close) = choices;
        terminal.charts[slot]
            .user_action(|chart| state.apply_to_chart(chart))
            .unwrap();
    }

    fn told(symbol: &str, back_adjust: bool, settlement: bool) -> Vec<(String, bool, bool)> {
        vec![(symbol.to_owned(), back_adjust, settlement)]
    }

    /// Guards #4852: the chart settings offer the futures data choices only on a futures
    /// contract of a host that follows them. The host hears a futures chart's choices whenever
    /// they or its symbol differ from what it was last told, whether they changed through the
    /// settings, undo, redo, a layout or a symbol switch, and its answer decides the reload.
    #[test]
    fn futures_data_choices_reach_the_host_and_reload_history() {
        use egui_charts::ui::top_toolbar::LayoutAction;

        const ROWS: [&str; 2] = ["Back-adjust continuous futures", "Settlement as close"];

        // The Symbol tab scrolls; search it from the top for a row shown above the footer.
        let find = |terminal: &mut Terminal, label: &str| -> Option<Pos2> {
            let wheel = |dy: f32| {
                vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    source: egui::MouseWheelSource::Wheel,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0.0, dy),
                    modifiers: Default::default(),
                }]
            };
            frame(
                terminal,
                SIZE,
                vec![Event::PointerMoved((SIZE / 2.0).to_pos2())],
            );
            frame(terminal, SIZE, wheel(5000.0));
            for _ in 0..20 {
                // Wheel scrolling animates over several frames.
                for _ in 0..10 {
                    frame(terminal, SIZE, vec![]);
                }
                let screen = frame(terminal, SIZE, vec![]);
                if let (Some(pos), Some(ok)) = (screen.text_at(label), screen.text_at("Ok"))
                    // The tab's viewport ends about 48 points above Ok's centre; a row below it is
                    // still labelled but cannot be clicked.
                    && (label == "Ok" || pos.y < ok.y - 60.0)
                {
                    return Some(pos);
                }
                frame(terminal, SIZE, wheel(-150.0));
            }
            None
        };
        let open = |terminal: &mut Terminal| {
            terminal.run(Action::TopToolbar(TopToolbarAction::OpenSettings));
            frame(terminal, SIZE, vec![]);
        };

        for (symbol, host, offered) in [
            ("AAPL", true, false),
            ("ES1!", false, false),
            ("ES1!", true, true),
        ] {
            let (mut terminal, _, calls, _) = futures_terminal(symbol, host);
            // The host hears a futures chart's choices as soon as its instrument resolves.
            if host {
                let startup = if offered {
                    told(symbol, false, true)
                } else {
                    vec![]
                };
                assert_eq!(calls.take(), startup, "{symbol}");
            }
            open(&mut terminal);
            assert!(
                find(&mut terminal, "Adjust data for dividends").is_some(),
                "{symbol}"
            );
            for row in ROWS {
                assert_eq!(
                    find(&mut terminal, row).is_some(),
                    offered,
                    "{symbol} {host}: {row}"
                );
            }
            terminal.studies.settings_dialog.close();
            // Applying unchanged choices tells the host nothing new.
            open(&mut terminal);
            let state = terminal.studies.settings_dialog.settings().clone();
            settings(&mut terminal, state);
            settle_futures(&mut terminal);
            if host {
                assert_eq!(calls.take(), vec![], "{symbol}");
            }
        }

        let (mut terminal, feed, calls, refuse) = futures_terminal("ES1!", true);
        assert_eq!(calls.take(), told("ES1!", false, true));
        feed.take();

        open(&mut terminal);
        let at = find(&mut terminal, ROWS[0]).expect(ROWS[0]);
        click(&mut terminal, SIZE, at);
        let ok = find(&mut terminal, "Ok").expect("Ok");
        click(&mut terminal, SIZE, ok);
        settle_futures(&mut terminal);
        assert_eq!(futures_choices(&terminal, 0), (true, true));
        assert_eq!(calls.take(), told("ES1!", true, true));
        assert_eq!(feed.take(), ["ES1!"], "a changed choice reloads history");

        for (step, expected) in [
            (TopToolbarAction::Undo, (false, true)),
            (TopToolbarAction::Redo, (true, true)),
        ] {
            terminal.run(Action::TopToolbar(step.clone()));
            settle_futures(&mut terminal);
            assert_eq!(futures_choices(&terminal, 0), expected, "{step:?}");
            assert_eq!(
                calls.take(),
                told("ES1!", expected.0, expected.1),
                "{step:?}"
            );
            assert_eq!(feed.take(), ["ES1!"], "{step:?} reloads history");
        }

        // Ok without a change, and undoing an edit that leaves the choices, tell the host
        // nothing and keep the history.
        open(&mut terminal);
        let ok = find(&mut terminal, "Ok").expect("Ok");
        click(&mut terminal, SIZE, ok);
        settle_futures(&mut terminal);
        terminal.run(Action::TopToolbar(TopToolbarAction::ChartStyleSelected(
            egui_charts::model::ChartType::Line,
        )));
        terminal.run(Action::TopToolbar(TopToolbarAction::Undo));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), vec![]);
        assert_eq!(feed.take(), Vec::<String>::new());

        // A host that reports no change of history keeps the chart's.
        refuse.set(true);
        set_futures_choices(&mut terminal, 0, (true, false));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("ES1!", true, false));
        assert_eq!(feed.take(), Vec::<String>::new());
        refuse.set(false);

        // Opening a layout tells the host the choices it stored, without Apply.
        set_futures_choices(&mut terminal, 0, (true, true));
        settle_futures(&mut terminal);
        assert!(terminal.run(Action::Layout(LayoutAction::Save)).is_none());
        settle_futures(&mut terminal);
        set_futures_choices(&mut terminal, 0, (false, false));
        settle_futures(&mut terminal);
        assert_eq!(
            calls.take(),
            [told("ES1!", true, true), told("ES1!", false, false)].concat()
        );
        let open_layout = Action::Layout(LayoutAction::Open("Unnamed".into()));
        assert!(terminal.run(open_layout).is_none());
        settle_futures(&mut terminal);
        assert_eq!(futures_choices(&terminal, 0), (true, true));
        assert_eq!(calls.take(), told("ES1!", true, true));

        // Another futures symbol keeps the chart's choices, which the host hears for it.
        terminal.switch_symbol("NQ1!");
        settle_futures(&mut terminal);
        assert_eq!(futures_choices(&terminal, 0), (true, true));
        assert_eq!(calls.take(), told("NQ1!", true, true));
    }

    /// Guards #4852 with two chart slots: a change in either reaches the host with that slot's
    /// symbol and choices, and reloads only the charts that show that symbol, all of them. A
    /// layout tab switch tells the host every chart it shows again, the active one last, a slot
    /// the arrangement hides is told only once shown, and a slot that leaves futures is told
    /// again when it returns.
    #[test]
    fn futures_data_choices_follow_each_slot_and_reload_its_symbol() {
        use egui_charts::ui::top_toolbar::LayoutAction;
        use egui_charts::widget::ChartLayoutMode;

        let (mut terminal, feed, calls, _) = futures_terminal("ES1!", true);
        let grid = LayoutAction::SelectGrid(ChartLayoutMode::TwoHorizontal);
        assert!(terminal.run(Action::Layout(grid)).is_none());
        settle_futures(&mut terminal);
        assert_eq!(terminal.active, 0);
        // The new slot is a chart the host has not heard about.
        assert_eq!(
            calls.take(),
            [told("ES1!", false, true), told("ES1!", false, true)].concat()
        );
        feed.take();

        // Both slots show ES1!: a change in the inactive one reloads both, and leaves the
        // other slot's choices as they were.
        set_futures_choices(&mut terminal, 1, (true, true));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("ES1!", true, true));
        assert_eq!(feed.take(), ["ES1!", "ES1!"]);
        assert_eq!(futures_choices(&terminal, 0), (false, true));

        // The inactive slot switches to NQ1! with its choices, which the host hears for it.
        terminal.charts[1].set_symbol("NQ1!");
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("NQ1!", true, true));
        feed.take();

        // A change there reloads NQ1! only.
        set_futures_choices(&mut terminal, 1, (false, false));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("NQ1!", false, false));
        assert_eq!(feed.take(), ["NQ1!"]);

        // Layout tab A: slot 1 returns to ES1! with back adjustment, slot 0 keeps it off.
        terminal.charts[1].set_symbol("ES1!");
        set_futures_choices(&mut terminal, 1, (true, true));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("ES1!", true, true));
        // Tab B opens with one copy of the active chart, back adjustment off.
        let tab = |terminal: &mut Terminal, action: LayoutAction| {
            assert!(terminal.run(Action::Layout(action)).is_none());
            settle_futures(terminal);
        };
        tab(&mut terminal, LayoutAction::CreateNew(String::new()));
        assert_eq!(terminal.charts.len(), 1);
        assert_eq!(calls.take(), told("ES1!", false, true));
        // Back on tab A the host hears both slots again, the active one last.
        tab(&mut terminal, LayoutAction::Open("Unnamed".into()));
        assert_eq!(terminal.active, 0);
        assert_eq!(
            calls.take(),
            [told("ES1!", true, true), told("ES1!", false, true)].concat()
        );
        // A change in the inactive slot reaches the host when it happens. Slot 0 was last told
        // back adjustment off, the host now serves it on.
        set_futures_choices(&mut terminal, 1, (true, false));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("ES1!", true, false));
        feed.take();
        // Tab B's chart, in slot 0, has what slot 0 was told, but the host serves other choices.
        tab(&mut terminal, LayoutAction::Open("Unnamed 2".into()));
        assert_eq!(futures_choices(&terminal, 0), (false, true));
        assert_eq!(calls.take(), told("ES1!", false, true));
        assert_eq!(feed.take(), ["ES1!"]);
        // Back on tab A the active slot's choices are the ones the host ends on.
        tab(&mut terminal, LayoutAction::Open("Unnamed".into()));
        assert_eq!(
            calls.take(),
            [told("ES1!", true, false), told("ES1!", false, true)].concat()
        );

        // A slot the arrangement hides is not told, and is told once shown again.
        let grid = |mode| LayoutAction::SelectGrid(mode);
        tab(&mut terminal, grid(ChartLayoutMode::Single));
        set_futures_choices(&mut terminal, 1, (false, false));
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), vec![]);
        tab(&mut terminal, grid(ChartLayoutMode::TwoHorizontal));
        assert_eq!(calls.take(), told("ES1!", false, false));

        // Slot 0 was last told settlement as close on for ES1!, slot 1 on ES1! has it off, which
        // is what the host serves. Slot 0 leaves for a stock, slot 1 for NQ1!, and slot 0 returns
        // to ES1! with its own choices: the host must hear them and reload ES1!.
        assert_eq!(futures_choices(&terminal, 0), (false, true));
        terminal.charts[0].set_symbol("AAPL");
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), vec![]);
        terminal.charts[1].set_symbol("NQ1!");
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("NQ1!", false, false));
        feed.take();
        terminal.charts[0].set_symbol("ES1!");
        settle_futures(&mut terminal);
        assert_eq!(calls.take(), told("ES1!", false, true));
        // One load for the symbol switch, one for the host's change of history.
        assert_eq!(feed.take(), ["ES1!", "ES1!"]);
    }
}
