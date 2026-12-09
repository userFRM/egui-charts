//! The script editor: scripted studies and strategies written with completion, studies checked on
//! the active chart's bars before they replace its study, strategies selected in the strategy
//! tester, and both saved locally.

use super::DemoApp;
use egui_charts::data::ReplyReader;
use egui_charts::model::StudySource;
use egui_charts::services::{Storage, StoreKind};
use egui_charts::strategies::{Strategy, StrategyFactory};
use egui_charts::studies::{
    Calculation, ConfiguredStudy, CustomIndicator, Indicator, IndicatorFactory, IndicatorValue,
    InputKind, InputValue, StudyInput,
};
use egui_charts::ui::dialogs::templates::TemplateStore;
use egui_charts::ui::study_editor::{
    Completion, Diagnostic, Severity, StudyEditor, StudyEditorAction,
};
use egui_charts::ui::widget_bar::{WidgetBarSection, WidgetBarWidget};
use egui_charts::widget::{ChartLayoutMode, SavedLayout, SeriesId};
use egui_charts_scripting::{Profile, Reference, Script, TokenClass, line_range};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

/// The native sample study, still registered so that charts saved with it open.
const TITLE: &str = "Sample close difference";
/// A sample study the demo offers as premium, to show the browser's Premium section.
const PREMIUM_TITLE: &str = "Sample premium close difference";
const GUIDE: &str = "Scripts are Rhai with declarations for inputs, plots and study calls; Examples opens the bundled ones. alert(\"name\", condition) declares an alert condition: after Apply, Add alert offers it as a condition of the study, and alert(\"name\", condition, \"message\") gives it the message the alert dialog fills in when it is chosen. raise_alert(message) raises one more condition with a message built from the bar's values, as \"Close \" + close, which the alert delivers. plot(..., color = EXPR) colours a plot per bar with rgb(r, g, b), rgba(r, g, b, alpha), \"#RRGGBB\" or a color input, and the colour set in the study's settings paints the bars where EXPR is na; style = \"bar_color\" or \"background_color\" paints the price bars or the background; label, segment, zone and marker draw on the chart in the colour of the plot they name. Apply checks the script on the active chart's bars, then adds it to the chart or updates its studies there in place, keeping their inputs, styles and the studies that read them, and saves it locally; Save also updates them; Profile lines takes effect at the next Apply. Other charts showing a script of the same title keep the version they run until they are opened again. An alert keeps the version of the script it was created with. A script that places orders is a strategy: Apply saves it and selects it in the strategy tester, where Run backtests it.";

pub(super) struct SampleStudyEditor {
    pub open: bool,
    editor: StudyEditor,
    choosing: bool,
    message: String,
    /// The saved scripts, in `StoreKind::Scripts`.
    store: TemplateStore<ScriptDocument>,
    /// Every saved script that compiles, by title: the studies as registered in the study dialog,
    /// the strategies as registered in the strategy tester.
    scripts: BTreeMap<String, Script>,
    /// The editor's text as last read and whether it places orders, `None` when it does not
    /// compile.
    kind: (String, Option<bool>),
    /// Whether the editor completes and colours scripts, set up the first time it shows.
    hooked: bool,
    /// A script being checked before it replaces the chart's study: title, text, script, study.
    pending: Option<(String, String, Script, CustomIndicator)>,
    /// The script last applied from the editor, whose later errors and profile the editor shows.
    applied: Option<Script>,
    /// Whether Apply records the calls and time of each line.
    profiling: bool,
    /// The profile shown as line notes.
    noted: Option<Profile>,
    /// The Save or Apply waiting for the user to confirm that it replaces another saved script.
    replace_asked: Option<StudyEditorAction>,
}

/// The right toolbar entry that opens and closes the script editor.
pub(super) const EDITOR_WIDGET: u64 = 8;

/// The right toolbar entry of the script editor, named as its quick search command.
pub(super) fn editor_widget() -> WidgetBarWidget {
    WidgetBarWidget::new(
        EDITOR_WIDGET,
        egui_charts::icons::icons::CODE,
        "Script editor",
        WidgetBarSection::Bottom,
    )
}

/// The editor's document as the demo keeps it between sessions, unsaved edits included.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct ScriptDraft {
    title: String,
    text: String,
    /// The text as last opened or saved, so the restored document is modified as it was.
    saved: String,
}

/// The stored form of a script.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ScriptDocument {
    source: String,
}

impl SampleStudyEditor {
    /// The editor of the scripts saved in `storage`, opened on `draft`, the document kept from the
    /// last session, or else on the first bundled example.
    pub(super) fn new(
        storage: Arc<super::storage::DemoStorage>,
        ctx: &egui::Context,
        draft: Option<ScriptDraft>,
    ) -> Self {
        let mut store = TemplateStore::<ScriptDocument>::new(StoreKind::Scripts);
        store.set_storage(storage);
        // The demo's storage answers at once, so one poll reads every saved script.
        store.poll(ctx);
        let factory = IndicatorFactory::new();
        let scripts = (store.entries().iter())
            .filter_map(|(title, document)| {
                let script = Script::compile(title.as_str(), &document.source, &factory).ok()?;
                Some((title.clone(), script))
            })
            .collect();
        let examples = egui_charts_scripting::examples();
        let mut editor = StudyEditor::new();
        editor.set_examples(
            (examples.iter())
                .map(|(title, text)| (title.to_string(), text.to_string()))
                .collect(),
        );
        match draft {
            Some(draft) => editor.open_modified(draft.title, draft.saved, draft.text),
            None => editor.open_document(examples[0].0, examples[0].1),
        }
        Self {
            open: false,
            editor,
            choosing: false,
            message: String::new(),
            store,
            scripts,
            kind: (String::new(), None),
            hooked: false,
            pending: None,
            applied: None,
            profiling: false,
            noted: None,
            replace_asked: None,
        }
    }

    /// The editor's document to keep for the next session.
    pub(super) fn draft(&self) -> ScriptDraft {
        ScriptDraft {
            title: self.editor.title().to_owned(),
            text: self.editor.text().to_owned(),
            saved: self.editor.saved_text().to_owned(),
        }
    }

    /// The demo catalogue: the built-in studies, the native sample, a premium sample and every
    /// saved study script that compiles, so that saved charts holding them open from start-up.
    pub(super) fn study_factory(&self, color: egui::Color32) -> IndicatorFactory {
        let mut factory = IndicatorFactory::new();
        factory.register_in(IndicatorFactory::PERSONAL, TITLE, move || {
            Box::new(sample(TITLE, color))
        });
        factory.register_in(IndicatorFactory::PREMIUM, PREMIUM_TITLE, move || {
            Box::new(sample(PREMIUM_TITLE, color))
        });
        let studies = self
            .scripts
            .iter()
            .filter(|(_, script)| !script.places_orders());
        for (title, script) in studies {
            let script = script.clone();
            factory.register_in(IndicatorFactory::PERSONAL, title, move || {
                Box::new(script.study())
            });
        }
        // Alerts rebuild a script from the text they were created with, not the title's latest version.
        factory.set_definitions(egui_charts_scripting::defined_study);
        factory
    }

    /// The strategy tester's catalogue: the built-in strategies and every saved strategy script
    /// that compiles.
    pub(super) fn strategy_factory(&self) -> StrategyFactory {
        let mut factory = StrategyFactory::new();
        let strategies = self
            .scripts
            .iter()
            .filter(|(_, script)| script.places_orders());
        for (title, script) in strategies {
            let script = script.clone();
            factory.register(title, move || Box::new(script.strategy()));
        }
        factory
    }

    /// The saved text of the strategy script `title`, which a live run keeps so that later edits
    /// leave it as it started. `None` for anything else, built-in strategies included.
    pub(super) fn strategy_source(&self, title: &str) -> Option<String> {
        self.scripts
            .get(title)
            .filter(|script| script.places_orders())?;
        let document = self.store.entries().get(title)?;
        Some(document.source.clone())
    }

    /// `source` compiled as the strategy script `title`, as start-up compiles saved scripts.
    pub(super) fn compile_strategy(title: &str, source: &str) -> Result<Box<dyn Strategy>, String> {
        let script = Script::compile(title, source, &IndicatorFactory::new())
            .map_err(|error| error.to_string())?;
        if !script.places_orders() {
            return Err("its script no longer places orders".into());
        }
        Ok(Box::new(script.strategy()))
    }

    /// What the editor's text is, read again only when it changed.
    fn kind(&mut self) -> &'static str {
        let text = self.editor.text();
        if self.kind.0 != text {
            let compiled = Script::compile("", text, &IndicatorFactory::new());
            self.kind = (
                text.to_owned(),
                compiled.ok().map(|script| script.places_orders()),
            );
        }
        match self.kind.1 {
            Some(true) => "This script places orders, so it is a strategy.",
            Some(false) => "This script is a study.",
            None => "",
        }
    }
}

/// The native sample: the close less the close a number of bars before, 10 by default.
fn sample(title: &str, color: egui::Color32) -> CustomIndicator {
    CustomIndicator::new(title, |bars| difference(bars, 10))
        .with_overlay(false)
        .with_color(color)
        .with_inputs(
            vec![StudyInput::new(
                "lookback",
                "Lookback bars",
                InputValue::Length(10),
                InputKind::Length(1, 10_000),
            )],
            |bars, inputs, _, _| {
                let InputValue::Length(lookback) = inputs[0].value else {
                    return Vec::new();
                };
                difference(bars, lookback)
            },
        )
        .expect("the sample's input is valid")
}

fn difference(bars: &[egui_charts::model::Bar], lookback: usize) -> Vec<IndicatorValue> {
    bars.iter()
        .enumerate()
        .map(|(i, bar)| {
            i.checked_sub(lookback)
                .map_or(IndicatorValue::None, |before| {
                    IndicatorValue::Single(bar.close - bars[before].close)
                })
        })
        .collect()
}

/// The past tense of `doing`, "saving" or "applying", for a refusal.
fn done(doing: &str) -> &'static str {
    match doing {
        "saving" => "saved",
        _ => "applied",
    }
}

/// What `script` changes of the shape the layouts, layout tabs, other charts and study templates
/// holding the study `saved` restore it with: its plot count, the ids and accepted values of the
/// inputs a chart saves for it, or its alert conditions in order. `None` when the shape is the
/// same.
fn changed_shape(saved: &Script, script: &Script) -> Option<String> {
    let shape = |script: &Script| {
        let study = ConfiguredStudy::new(Box::new(script.study()));
        // `InputKind` has no `PartialEq`; its `Debug` text names every bound and choice.
        let mut inputs: Vec<_> = (study.inputs().into_iter())
            .map(|input| (input.id, format!("{:?}", input.kind)))
            .collect();
        inputs.sort();
        (study.line_count(), inputs, study.alert_conditions())
    };
    let ((plots, inputs, alerts), (new_plots, new_inputs, new_alerts)) =
        (shape(saved), shape(script));
    let changed: Vec<_> = [
        (plots != new_plots, "plots"),
        (inputs != new_inputs, "inputs"),
        (alerts != new_alerts, "alerts"),
    ]
    .into_iter()
    .filter_map(|(changed, what)| changed.then_some(what))
    .collect();
    (!changed.is_empty()).then(|| listed(&changed))
}

/// `items` joined as "a, b and c".
fn listed(items: &[impl AsRef<str>]) -> String {
    let items: Vec<_> = items.iter().map(AsRef::as_ref).collect();
    match items.as_slice() {
        [] => String::new(),
        [item] => (*item).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// `next`, a new version of the script study `previous` on a chart, wrapped for its settings and
/// carrying what the new version still offers: the value of each input with the same id that it
/// accepts, the style of each plot at the same position, the levels, fills and gradients when it
/// declares as many, the precision, legend and background choices. Another study's output chosen
/// as its source comes back apart, since a replacement cannot read one; the chart takes it again
/// once the study is replaced.
fn carried(
    previous: &dyn Indicator,
    next: Box<dyn Indicator>,
) -> (Box<dyn Indicator>, Option<StudySource>) {
    let mut next: Box<dyn Indicator> = Box::new(ConfiguredStudy::new(next));
    let offered: Vec<_> = (next.inputs().into_iter()).map(|input| input.id).collect();
    let mut source = None;
    let mut pending: Vec<_> = (previous.inputs().into_iter())
        .filter_map(|input| match input.value {
            InputValue::Source(read @ StudySource::Study { .. }) => {
                source = Some(read);
                None
            }
            value => offered.contains(&input.id).then_some((input.id, value)),
        })
        .collect();
    // An input can change the range another accepts, so retry until a pass sets none.
    loop {
        let remaining = pending.len();
        pending.retain(|(id, value)| next.set_input(id, value.clone()).is_err());
        if pending.len() == remaining {
            break;
        }
    }
    let old = previous.settings();
    let mut settings = next.settings();
    settings.show_legend_values = old.show_legend_values;
    settings.show_legend_inputs = old.show_legend_inputs;
    settings.precision = old.precision;
    settings.background_visible = old.background_visible;
    settings.hidden_intervals = old.hidden_intervals.clone();
    settings.timeframe_visibility = old.timeframe_visibility.clone();
    if settings.background.is_some() && old.background.is_some() {
        settings.background = old.background;
    }
    let plots = settings.plots.len();
    for (at, style) in old.plots.iter().enumerate().take(plots) {
        settings.plots[at] = style.clone();
        if let (Some(variants), Some(old)) = (
            settings.plot_variants.get_mut(at),
            old.plot_variants.get(at),
        ) && variants.len() == old.len()
        {
            *variants = old.clone();
        }
    }
    settings.untagged_plots = (old.untagged_plots.iter().copied())
        .filter(|plot| *plot < plots)
        .collect();
    settings.price_line_plots = (old.price_line_plots.iter().copied())
        .filter(|plot| *plot < plots)
        .collect();
    if old.levels.len() == settings.levels.len() {
        settings.levels = old.levels.clone();
        settings.fill_between_levels = old.fill_between_levels;
        settings.level_fill_color = old.level_fill_color;
    }
    if old.fills.len() == settings.fills.len() {
        settings.fills = old.fills.clone();
    }
    if old.gradients.len() == settings.gradients.len() {
        settings.gradients = old.gradients.clone();
    }
    // A refused style keeps the new version's, with the inputs carried above.
    let _ = next.apply_settings(&[], settings);
    (next, source)
}

/// The colours of a script's words for the editor, from the theme.
fn colours(text: &str, visuals: &egui::Visuals) -> Vec<(Range<usize>, egui::Color32)> {
    // Dark themes draw links close to the text colour; there keywords take the accent, which
    // outlines an active control, lightened to read on the dark background.
    let keyword = if visuals.dark_mode {
        (visuals.widgets.active.bg_stroke.color).lerp_to_gamma(egui::Color32::WHITE, 0.4)
    } else {
        visuals.hyperlink_color
    };
    let tokens = egui_charts_scripting::tokens(text).into_iter();
    tokens
        .map(|(range, class)| {
            let color = match class {
                TokenClass::Keyword | TokenClass::Declaration => keyword,
                TokenClass::Number | TokenClass::Text => visuals.warn_fg_color,
                TokenClass::Comment => visuals.weak_text_color(),
                // Built-in names, and any class a later version adds.
                _ => visuals.strong_text_color(),
            };
            (range, color)
        })
        .collect()
}

impl DemoApp {
    /// Opens the script editor as quick search does, or closes it.
    pub(super) fn toggle_script_editor(&mut self) {
        if self.sample_study.open {
            self.sample_study.open = false;
        } else {
            self.sample_scene = None;
            self.sample_study.open = true;
        }
    }

    pub(super) fn show_sample_study(&mut self, ui: &mut egui::Ui) {
        self.sample_study.store.poll(ui.ctx());
        self.check_script(ui.ctx());
        self.follow_applied_script();
        if !self.sample_study.open {
            return;
        }
        let editor = &mut self.sample_study;
        if !editor.hooked {
            editor.hooked = true;
            let reference = Reference::new(&IndicatorFactory::new());
            editor
                .editor
                .set_completer(Arc::new(move |text: &str, cursor: usize| {
                    let entries = reference.complete(text, cursor).into_iter();
                    entries
                        .map(|entry| {
                            let detail = format!("{}: {}", entry.signature, entry.summary);
                            Completion::new(&entry.name, &entry.name, detail)
                        })
                        .collect()
                }));
            editor.editor.set_highlighter(Arc::new(colours));
        }
        let mut action = StudyEditorAction::None;
        // The document to open, and whether it was picked after Open rather than reloaded.
        let mut load = None;
        let mut confirmed = None;
        egui::Panel::bottom("sample_study_editor")
            .resizable(true)
            .default_size(250.0)
            .size_range(180.0..=450.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Script editor");
                    if ui.button("Reload saved").clicked() {
                        load = Some((editor.editor.title().trim().to_owned(), false));
                    }
                    ui.checkbox(&mut editor.profiling, "Profile lines");
                    if ui.button("Close editor").clicked() {
                        editor.open = false;
                    }
                });
                ui.label(GUIDE);
                let kind = editor.kind();
                if !kind.is_empty() {
                    ui.label(kind);
                }
                if !editor.message.is_empty() {
                    ui.label(&editor.message);
                }
                if let Some(
                    StudyEditorAction::Save { title, .. } | StudyEditorAction::Apply { title, .. },
                ) = &editor.replace_asked
                {
                    let title = title.trim().to_owned();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "A saved script is named {title}. Replace it with this text?"
                        ));
                        if ui.button("Replace saved script").clicked() {
                            confirmed = editor.replace_asked.take();
                        }
                        if ui.button("Keep saved script").clicked() {
                            editor.replace_asked = None;
                        }
                    });
                }
                if editor.choosing {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Open local document:");
                        for name in editor.store.entries().keys() {
                            if ui.button(name).clicked() {
                                load = Some((name.clone(), true));
                            }
                        }
                        if ui.button("Cancel open").clicked() {
                            editor.choosing = false;
                        }
                    });
                }
                action = editor.editor.show(ui);
            });
        if let Some((name, picked)) = load {
            match editor.store.entries().get(&name) {
                // Reload saved is the command that discards the edits; a pick asks first.
                Some(document) if picked => {
                    editor.editor.request_open(name, document.source.clone());
                    editor.choosing = false;
                    editor.message.clear();
                }
                Some(document) => {
                    editor.editor.open_document(name, document.source.clone());
                    editor.choosing = false;
                    editor.message.clear();
                }
                None => editor.message = "Save this document locally before reloading it.".into(),
            }
        }
        self.handle_sample_study(action, false);
        if let Some(action) = confirmed {
            self.handle_sample_study(action, true);
        }
    }

    /// Acts on what the user asked of the editor; `replace` when they confirmed that a Save or
    /// Apply replaces another saved script.
    fn handle_sample_study(&mut self, action: StudyEditorAction, replace: bool) {
        if let StudyEditorAction::Open
        | StudyEditorAction::Save { .. }
        | StudyEditorAction::Apply { .. } = action
        {
            self.sample_study.replace_asked = None;
        }
        // A saved script other than the editor's document, whose text the user would lose.
        if let StudyEditorAction::Save { title, .. } | StudyEditorAction::Apply { title, .. } =
            &action
            && !replace
            && (self.sample_study.store.entries().get(title.trim()))
                .is_some_and(|document| document.source != self.sample_study.editor.saved_text())
        {
            self.sample_study.replace_asked = Some(action);
            return;
        }
        match action {
            StudyEditorAction::Open => self.sample_study.choosing = true,
            StudyEditorAction::Save { title, text } => {
                let title = title.trim();
                let compiled = Script::compile(title, &text, &IndicatorFactory::new());
                let saved = (self.check_title(title, "saving", compiled.as_ref().ok())).and_then(|()| {
                    match compiled {
                        // Charts and saved layouts hold the registered version, which start-up
                        // registers again from the stored text only when it compiles.
                        Err(error) if self.sample_study.scripts.contains_key(title) => Err(
                            format!("Not saved: {title} is in use and this text does not compile ({error}). Fix it, or save it under another title."),
                        ),
                        Ok(script) if !script.places_orders() => {
                            let script = script.with_profiling(self.sample_study.profiling);
                            let updated = (self.update_applied_studies(title, &script))
                                .map_err(|reason| format!("Not saved: {reason}"))?;
                            self.store_script(title, &text, Some(script.clone()))?;
                            if updated > 0 {
                                self.sample_study.applied = Some(script);
                                self.sample_study.noted = None;
                            }
                            Ok(())
                        }
                        script => self.store_script(title, &text, script.ok()),
                    }
                });
                self.sample_study.message = match saved {
                    Ok(()) => format!("Saved locally: {title}"),
                    Err(message) => message,
                };
            }
            StudyEditorAction::Apply { title, text } => {
                let title = title.trim();
                // A newer Apply replaces the check of an older one.
                self.sample_study.pending = None;
                self.sample_study.message.clear();
                let compiled = Script::compile(title, &text, &IndicatorFactory::new());
                if let Err(message) = self.check_title(title, "applying", compiled.as_ref().ok()) {
                    self.sample_study.message = message;
                    return;
                }
                match compiled {
                    Ok(script) if script.places_orders() => {
                        self.apply_strategy(title, &text, script);
                    }
                    Ok(script) => {
                        let script = script.with_profiling(self.sample_study.profiling);
                        let mut study = script.study();
                        study.calculate(self.chart.bars(SeriesId::MAIN));
                        self.sample_study.pending = Some((title.to_owned(), text, script, study));
                        self.sample_study.message = "Checking the script".into();
                    }
                    Err(error) => {
                        let editor = &mut self.sample_study.editor;
                        let span = error.span(&text);
                        let message = error.to_string();
                        editor.set_diagnostics(vec![Diagnostic::new(
                            Severity::Error,
                            message.clone(),
                            span,
                        )]);
                        editor.apply_result(Err(message));
                    }
                }
            }
            _ => {}
        }
    }

    /// Refuses a blank title, for a study the name of a study of the dialog that is not a script
    /// and for a strategy the name of a built-in strategy, so that a script never replaces a
    /// built-in study, the native sample, a feed's metric or a built-in strategy. A title saved
    /// as a study cannot take a strategy or the reverse, since the charts, layouts and tester
    /// holding it would no longer open it, and a saved study cannot take other plots, inputs or
    /// alerts while the layouts, layout tabs, other charts and study templates holding it restore
    /// it with them. The active chart's studies are updated in place instead. `script` is the
    /// compiled text, `None` when it does not compile.
    fn check_title(&self, title: &str, doing: &str, script: Option<&Script>) -> Result<(), String> {
        let saved = self.sample_study.scripts.get(title);
        let orders = script.map(Script::places_orders);
        if title.is_empty() {
            Err(format!("Enter a document title before {doing}."))
        } else if orders == Some(true) {
            if StrategyFactory::new().create(title).is_some() {
                Err(format!(
                    "A built-in strategy is named {title}; choose another title."
                ))
            } else if saved.is_some_and(|saved| !saved.places_orders()) {
                Err(format!(
                    "Not {}: {title} is saved as a study; save this strategy under another title.",
                    done(doing)
                ))
            } else {
                Ok(())
            }
        } else if self.indicator_dialog.factory().has(title) && saved.is_none() {
            Err(format!(
                "A built-in study is named {title}; choose another title."
            ))
        } else if orders == Some(false) && saved.is_some_and(Script::places_orders) {
            Err(format!(
                "Not {}: {title} is saved as a strategy; save this study under another title.",
                done(doing)
            ))
        } else if let (Some(saved), Some(script)) = (saved, script)
            && let Some(changed) = changed_shape(saved, script)
            && let holders = self.study_holders(title)
            && !holders.is_empty()
        {
            Err(format!(
                "Not {}: {title} is held by {}, and this text changes its {changed}; saving it under another title keeps both.",
                done(doing),
                listed(&holders),
            ))
        } else {
            Ok(())
        }
    }

    /// What restores the study `title` with its saved shape: stored layouts, layout tabs, other
    /// charts of this layout and study templates, as they are named in a refusal.
    fn study_holders(&self, title: &str) -> Vec<String> {
        let holds = |chart: &egui_charts::Chart| {
            (chart.indicators()).any(|(_, study)| study.registered_name() == title)
        };
        let mut holders = Vec::new();
        let (names, reply) = ReplyReader::new();
        self.storage.list(StoreKind::Layouts, reply);
        let mut names = names.take().and_then(Result::ok).unwrap_or_default();
        names.sort();
        let mut stored = Vec::new();
        for name in names {
            let (json, reply) = ReplyReader::new();
            self.storage.load(StoreKind::Layouts, &name, reply);
            // A layout that cannot be read cannot open either.
            let Some(Ok(Some(json))) = json.take() else {
                continue;
            };
            let Ok(layout) = SavedLayout::from_json(&json) else {
                continue;
            };
            let charts = layout.charts.iter();
            if charts
                .flat_map(|chart| &chart.studies)
                .any(|saved| saved.study.name == title)
            {
                holders.push(format!("the layout {name}"));
            }
            stored.push(name);
        }
        for (at, tab) in self.layout_tabs.iter().enumerate() {
            if at != self.layout_tab
                && !stored.contains(&tab.name)
                && tab.charts().any(|chart| holds(chart))
            {
                holders.push(format!("the layout tab {}", tab.name));
            }
        }
        // Slots a smaller grid hides keep their charts but show none of them.
        let mode = self.layout.mode;
        let shown = if mode == ChartLayoutMode::Tabs {
            self.extra_charts.len()
        } else {
            mode.chart_count().saturating_sub(1)
        };
        for extra in self.extra_charts.iter().take(shown) {
            if holds(&extra.chart) {
                let symbol = extra.chart.symbol();
                let chart = if symbol.is_empty() {
                    "another chart in this layout".to_owned()
                } else {
                    format!("the chart of {symbol} in this layout")
                };
                if !holders.contains(&chart) {
                    holders.push(chart);
                }
            }
        }
        for (name, set) in self.study_templates.templates.entries() {
            if set.studies.iter().any(|study| study.name == title) {
                holders.push(format!("the study template {name}"));
            }
        }
        holders
    }

    /// Replaces each study of `title` on the active chart with `script`'s study, carrying what the
    /// new version still offers, as one undo step; the number replaced. Refuses, leaving the chart
    /// as it was, when a study reads a plot the new version drops or a replacement is refused.
    fn update_applied_studies(&mut self, title: &str, script: &Script) -> Result<usize, String> {
        let ids: Vec<_> = (self.chart.indicators())
            .filter(|(_, study)| study.registered_name() == title)
            .map(|(id, _)| id)
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let plots = script.study().line_count();
        for (_, study) in self.chart.indicators() {
            if let Some(StudySource::Study { id, plot }) = study.source()
                && ids.contains(&SeriesId(id))
                && plot >= plots
            {
                return Err(format!(
                    "{} reads plot {} of {title}, which this text removes.",
                    study.name(),
                    plot + 1
                ));
            }
        }
        let mut replaced = 0;
        let result = self.chart.user_action(|chart| {
            for id in &ids {
                let (_, previous) = (chart.indicators())
                    .find(|(candidate, _)| candidate == id)
                    .ok_or("A study of the script was removed.")?;
                let (next, source) = carried(previous, Box::new(script.study()));
                chart.try_replace_indicator(*id, next)?;
                replaced += 1;
                if let Some(source) = source {
                    (chart.set_indicator_source(*id, source)).map_err(|error| error.to_string())?;
                }
            }
            Ok::<_, String>(())
        });
        if let Err(reason) = result {
            // Everything replaced so far is one undo step.
            if replaced > 0 {
                self.chart.undo();
            }
            return Err(reason);
        }
        Ok(ids.len())
    }

    /// Saves `text` as the script `title` and registers `script`, when it compiled, in the study
    /// dialog, or in the strategy tester when it places orders.
    fn store_script(
        &mut self,
        title: &str,
        text: &str,
        script: Option<Script>,
    ) -> Result<(), String> {
        let editor = &mut self.sample_study;
        let document = ScriptDocument {
            source: text.to_owned(),
        };
        editor.store.save(title, document)?;
        editor.editor.mark_saved(text);
        if let Some(script) = script {
            let orders = script.places_orders();
            editor.scripts.insert(title.to_owned(), script);
            if orders {
                self.strategy_report.set_factory(editor.strategy_factory());
            } else {
                let mut factory = editor.study_factory(self.theme.ui.accent);
                super::live::register_options_profile(&mut factory, &self.live);
                let dialog = std::mem::take(&mut *self.indicator_dialog);
                *self.indicator_dialog = dialog.with_factory(factory);
            }
        }
        Ok(())
    }

    /// Saves the strategy `script` and selects it in the strategy tester, which shows, so that Run
    /// there backtests it on the active chart's bars.
    fn apply_strategy(&mut self, title: &str, text: &str, script: Script) {
        if self.synthetic_only("Strategy tester") {
            return;
        }
        let selected = self
            .store_script(title, text, Some(script.clone()))
            .and_then(|()| (self.strategy_report.select_strategy(title)).map_err(String::from));
        let editor = &mut self.sample_study;
        if let Err(message) = selected {
            editor.message = message;
            return;
        }
        self.strategy_open = true;
        editor.editor.set_diagnostics(Vec::new());
        editor.editor.apply_result(Ok(()));
        editor.applied = Some(script);
        editor.noted = None;
        editor.message = "Selected in the strategy tester; Run there backtests it.".into();
    }

    /// Advances the check of the script being applied by one frame. Once it ends without an
    /// error, the script replaces the studies of its title on the active chart and is saved and
    /// registered; otherwise the chart is left as it was and the error is shown where it is.
    fn check_script(&mut self, ctx: &egui::Context) {
        let editor = &mut self.sample_study;
        let Some((_, text, script, study)) = &mut editor.pending else {
            return;
        };
        let error = match study.calculation() {
            Some(Calculation::Running(done)) => {
                let bars = self.chart.bars(SeriesId::MAIN);
                study.update(bars, bars.len());
                editor.message = format!("Checking the script, {:.0} %", done * 100.0);
                ctx.request_repaint();
                return;
            }
            Some(Calculation::Stopped(message)) => {
                Some((script.last_error()).map_or((message, 0..0), |error| {
                    (error.to_string(), error.span(text))
                }))
            }
            _ => (script.last_error()).map(|error| (error.to_string(), error.span(text))),
        };
        let Some((title, text, script, study)) = editor.pending.take() else {
            return;
        };
        editor.message.clear();
        if let Some((message, span)) = error {
            let diagnostic = Diagnostic::new(Severity::Error, message.clone(), span);
            editor.editor.set_diagnostics(vec![diagnostic]);
            editor.editor.apply_result(Err(message));
            return;
        }
        match self.update_applied_studies(&title, &script) {
            Ok(0) => {
                self.chart
                    .user_action(|chart| chart.add_indicator(Box::new(study)));
            }
            Ok(_) => {}
            Err(reason) => {
                let editor = &mut self.sample_study.editor;
                editor.set_diagnostics(Vec::new());
                editor.apply_result(Err(format!("Not applied: {reason}")));
                return;
            }
        }
        if let Err(message) = self.store_script(&title, &text, Some(script.clone())) {
            self.sample_study.message = message;
        }
        let editor = &mut self.sample_study;
        editor.editor.set_diagnostics(Vec::new());
        editor.editor.apply_result(Ok(()));
        editor.applied = Some(script);
        editor.noted = None;
    }

    /// Shows the later runtime errors of the script last applied and, while lines are profiled,
    /// the calls and time of each line, as long as the editor holds a document of its title.
    fn follow_applied_script(&mut self) {
        let editor = &mut self.sample_study;
        let Some(script) = (editor.applied.as_ref())
            .filter(|script| script.name() == editor.editor.title().trim())
        else {
            return;
        };
        if let Some(error) = script.last_error() {
            let message = error.to_string();
            let shown = editor.editor.diagnostics();
            if !shown.iter().any(|diagnostic| diagnostic.message == message) {
                let span = error.span(editor.editor.text());
                let diagnostic = Diagnostic::new(Severity::Error, message, span);
                editor.editor.set_diagnostics(vec![diagnostic]);
            }
        }
        if editor.profiling
            && let Some(profile) = script.profile()
            && editor.noted.as_ref() != Some(&profile)
        {
            let source = editor.editor.text();
            let lines = profile.lines().iter();
            let notes = lines
                .filter_map(|&(line, calls, time)| {
                    let start = line_range(source, line)?.start;
                    let ms = time.as_secs_f64() * 1e3;
                    Some((start, format!("{calls} calls, {ms:.1} ms")))
                })
                .collect();
            editor.editor.set_source_notes(notes);
            editor.noted = Some(profile);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DemoApp;
    use eframe::App;
    use egui::{Event, Key, Modifiers, Pos2, RawInput};
    use egui_charts::data::MetricSeries;
    use egui_charts::model::{Bar, BarData};
    use egui_charts::scales::StudyFormat;
    use egui_charts::studies::{Calculation, IndicatorFactory, InputValue, MetricStudy};
    use egui_charts::widget::{ChartLayoutMode, SeriesId};
    use std::time::Duration;

    /// A script with one input: the close less the close `lookback` bars before.
    const LOOKBACK: &str = "input lookback = length(\"Lookback bars\", 1, 1, 10000);\nplot(\"Difference\", close - close[lookback]);";

    #[derive(Default)]
    struct Memory(std::collections::HashMap<String, String>);

    impl eframe::Storage for Memory {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    /// The shapes of one frame.
    fn shapes(app: &mut DemoApp, ctx: &egui::Context, events: Vec<Event>) -> Vec<egui::Shape> {
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
        );
        let shapes = output.shapes.drain(..).map(|shape| shape.shape).collect();
        output.drop_without_applying_deltas();
        shapes
    }

    /// The text shapes of one frame.
    fn frame(
        app: &mut DemoApp,
        ctx: &egui::Context,
        events: Vec<Event>,
    ) -> Vec<egui::epaint::TextShape> {
        (shapes(app, ctx, events).into_iter())
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Every shape of one frame, those of nested lists included.
    fn painted(app: &mut DemoApp, ctx: &egui::Context) -> Vec<egui::Shape> {
        let mut nested = shapes(app, ctx, Vec::new());
        let mut flat = Vec::new();
        while let Some(shape) = nested.pop() {
            match shape {
                egui::Shape::Vec(shapes) => nested.extend(shapes),
                shape => flat.push(shape),
            }
        }
        flat
    }

    fn render(app: &mut DemoApp, ctx: &egui::Context, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let texts = frame(app, ctx, events).into_iter();
        texts
            .map(|text| {
                let center = text.pos + text.galley.size() / 2.0;
                (text.galley.text().to_owned(), center)
            })
            .collect()
    }

    /// The underlined parts of the drawn `text`.
    fn underlined(app: &mut DemoApp, ctx: &egui::Context, text: &str) -> Vec<String> {
        let shapes = frame(app, ctx, Vec::new());
        let shape = (shapes.iter())
            .find(|shape| shape.galley.text() == text)
            .unwrap_or_else(|| panic!("not drawn: {text}"));
        let sections = shape.galley.job.sections.iter();
        sections
            .filter(|section| section.format.underline != egui::Stroke::NONE)
            .map(|section| text[section.byte_range.start.0..section.byte_range.end.0].to_owned())
            .collect()
    }

    /// Clicks the lowest drawn `label`: the bottom panels' control rather than the chart's.
    fn click(app: &mut DemoApp, ctx: &egui::Context, label: &str) {
        let point = render(app, ctx, Vec::new())
            .into_iter()
            .filter_map(|(text, point)| (text == label).then_some(point))
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("missing control: {label}"));
        render(
            app,
            ctx,
            vec![
                Event::PointerMoved(point),
                Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }

    /// Clicks the control named `label` through AccessKit, as assistive technology does, which
    /// reaches a list entry scrolled out of view too.
    fn activate(app: &mut DemoApp, ctx: &egui::Context, label: &str) {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        ctx.enable_accesskit();
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
        );
        let update = output.platform_output.accesskit_update.as_ref();
        let nodes = update.expect("an AccessKit update").nodes.clone();
        output.drop_without_applying_deltas();
        let (target_node, _) = *super::super::tests::control(&nodes, label);
        let request = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        };
        render(app, ctx, vec![Event::AccessKitActionRequest(request)]);
    }

    fn edit(app: &mut DemoApp, ctx: &egui::Context, old: &str, new: &str) {
        click(app, ctx, old);
        render(
            app,
            ctx,
            vec![
                Event::Key {
                    key: Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers {
                        ctrl: true,
                        command: true,
                        ..Default::default()
                    },
                },
                Event::Text(new.into()),
            ],
        );
    }

    /// The demo with its live feed paused and the script editor open.
    fn editor_app(ctx: &egui::Context) -> Box<DemoApp> {
        let mut app = DemoApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        app.live.set_paused(true);
        app.execute_search_command(ctx, "sample-study");
        app
    }

    /// One bar a minute from the epoch, at `closes`.
    fn minute_bars(closes: impl IntoIterator<Item = f64>) -> Vec<Bar> {
        let closes = closes.into_iter().enumerate();
        closes
            .map(|(i, close)| {
                let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
                Bar::from_value(time, close)
            })
            .collect()
    }

    /// Renders frames until the script being applied has been checked and no study of a chart
    /// is calculating.
    fn calculated(app: &mut DemoApp, ctx: &egui::Context) {
        for _ in 0..5_000 {
            render(app, ctx, Vec::new());
            let extra = app.extra_charts.iter().map(|extra| &extra.chart);
            let mut studies = std::iter::once(&app.chart)
                .chain(extra)
                .flat_map(|chart| chart.indicators());
            let running = studies
                .any(|(_, study)| matches!(study.calculation(), Some(Calculation::Running(_))));
            if app.sample_study.pending.is_none() && !running {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the scripts did not finish calculating");
    }

    /// Saves `layout` as `name` and renders frames until it is in storage.
    fn saved_layout(
        app: &mut DemoApp,
        ctx: &egui::Context,
        name: &str,
        layout: &egui_charts::widget::SavedLayout,
    ) {
        app.top_toolbar.layout_menu.save(name, layout);
        for _ in 0..100 {
            if app.layout_is_saved(name) {
                return;
            }
            render(app, ctx, Vec::new());
        }
        panic!("the layout {name} was not saved");
    }

    /// The drawn texts of one frame.
    fn drawn(app: &mut DemoApp, ctx: &egui::Context) -> Vec<String> {
        let texts = render(app, ctx, Vec::new()).into_iter();
        texts.map(|(text, _)| text).collect()
    }

    /// The editor's title, text and whether it is modified.
    fn document(app: &DemoApp) -> (String, String, bool) {
        let editor = &app.sample_study.editor;
        let (title, text) = (editor.title().to_owned(), editor.text().to_owned());
        (title, text, editor.is_modified())
    }

    /// The stored text of the script `title`.
    fn stored(app: &DemoApp, title: &str) -> String {
        app.sample_study.store.entries()[title].source.clone()
    }

    /// The id of the only study named `name` on `chart`.
    fn study_id(chart: &egui_charts::Chart, name: &str) -> SeriesId {
        let mut ids = (chart.indicators())
            .filter(|(_, study)| study.name() == name)
            .map(|(id, _)| id);
        let id = ids
            .next()
            .unwrap_or_else(|| panic!("no study named {name}"));
        assert!(ids.next().is_none(), "two studies named {name}");
        id
    }

    /// The first output of the study `id` of `chart` on each bar.
    fn values(chart: &egui_charts::Chart, id: SeriesId) -> Vec<Option<f64>> {
        let (_, study) = (chart.indicators())
            .find(|(candidate, _)| *candidate == id)
            .unwrap();
        let values = study.values();
        (0..chart.bars(SeriesId::MAIN).len())
            .map(|bar| values.value(0, bar))
            .collect()
    }

    #[test]
    fn editor_applies_live_inputs_preserves_invalid_edits_and_reopens_local_documents() {
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text == "Script editor")
        );
        let bars = minute_bars([100.0, 103.0, 101.0]);
        let last = bars[2].time;
        *app.chart = egui_charts::Chart::new(BarData::from_bars(bars));
        app.sample_study
            .editor
            .open_document("Close difference", LOOKBACK);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let id = study_id(&app.chart, "Close difference");
        assert_eq!(values(&app.chart, id), [None, Some(3.0), Some(-2.0)]);
        // A second chart showing the script, beside which another version is applied below.
        app.ensure_chart_slots(ChartLayoutMode::TwoHorizontal);

        let broken = LOOKBACK.replace("close[lookback]);", "close[");
        edit(&mut app, &ctx, LOOKBACK, &broken);
        click(&mut app, &ctx, "Apply");
        let text = render(&mut app, &ctx, Vec::new());
        assert!(
            text.iter()
                .any(|(text, _)| text.starts_with("line 2, column"))
        );
        assert!(text.iter().any(|(text, _)| *text == broken));
        assert_eq!(study_id(&app.chart, "Close difference"), id);
        app.chart
            .indicator_mut(id)
            .unwrap()
            .set_input("lookback", InputValue::Length(2))
            .unwrap();
        calculated(&mut app, &ctx);
        assert_eq!(values(&app.chart, id)[2], Some(1.0));
        app.chart
            .indicator_mut(id)
            .unwrap()
            .set_input("lookback", InputValue::Length(1))
            .unwrap();
        app.chart
            .update(SeriesId::MAIN, Bar::from_value(last, 108.0));
        calculated(&mut app, &ctx);
        assert_eq!(values(&app.chart, id)[2], Some(5.0));

        // Applied again, a script replaces its study on the active chart only: the other chart
        // keeps the version it runs.
        let negated = "input lookback = length(\"Bars back\", 1, 1, 10000);\nplot(\"Difference\", close[lookback] - close);";
        edit(&mut app, &ctx, &broken, negated);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let id = study_id(&app.chart, "Close difference");
        assert_eq!(values(&app.chart, id), [None, Some(-3.0), Some(-5.0)]);
        let other = &app.extra_charts[0].chart;
        let (_, kept) = (other.indicators())
            .find(|(_, study)| study.name() == "Close difference")
            .unwrap();
        assert_eq!(kept.inputs()[0].label, "Lookback bars");
        // The copy of this test chart is still reading its drawings, which would keep the
        // workspace from being saved below.
        app.ensure_chart_slots(ChartLayoutMode::Single);
        let layout = app.capture_layout().unwrap();

        edit(&mut app, &ctx, negated, LOOKBACK);
        click(&mut app, &ctx, "Save");
        // A text that does not compile is not saved over a script charts use.
        edit(&mut app, &ctx, LOOKBACK, &broken);
        click(&mut app, &ctx, "Save");
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text.starts_with("Not saved: Close difference is in use"))
        );
        click(&mut app, &ctx, "Reload saved");
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text == LOOKBACK)
        );
        // Nor one with other plots, inputs or alerts, while a layout holding it restores it with
        // them.
        saved_layout(&mut app, &ctx, "Kept", &layout);
        let renamed = LOOKBACK.replace("lookback", "bars_back");
        for (text, button, refused, changed) in [
            (
                format!("{LOOKBACK}\nplot(\"Close\", close);"),
                "Save",
                "Not saved",
                "plots",
            ),
            (renamed.clone(), "Save", "Not saved", "inputs"),
            (
                format!("{LOOKBACK}\nalert(\"Rising\", close > close[1]);"),
                "Save",
                "Not saved",
                "alerts",
            ),
            // A first label takes away the Offset, Symbol and Interval inputs of the charts.
            (
                format!("{LOOKBACK}\nlabel(\"Difference\", bar_index, close, \"x\");"),
                "Save",
                "Not saved",
                "inputs",
            ),
            (
                format!("{renamed}\nplot(\"Close\", close);"),
                "Apply",
                "Not applied",
                "plots and inputs",
            ),
        ] {
            edit(&mut app, &ctx, LOOKBACK, &text);
            click(&mut app, &ctx, button);
            let message = format!(
                "{refused}: Close difference is held by the layout Kept, and this text changes its {changed}; saving it under another title keeps both."
            );
            assert!(
                render(&mut app, &ctx, Vec::new())
                    .iter()
                    .any(|(drawn, _)| *drawn == message),
                "{button} {text}"
            );
            click(&mut app, &ctx, "Reload saved");
        }
        // Colours are not part of what the charts restore with.
        let coloured = LOOKBACK.replace(
            "close - close[lookback]);",
            "close - close[lookback], color = if close > open { \"#26A69A\" } else { na });",
        );
        edit(&mut app, &ctx, LOOKBACK, &coloured);
        click(&mut app, &ctx, "Save");
        assert!(
            !render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text.starts_with("Not saved"))
        );
        click(&mut app, &ctx, "Reload saved");
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| *text == coloured)
        );
        // The restarted application has storage: its first-visit choice is already answered.
        let answered = super::super::owndata::store::Saved {
            asked: true,
            ..Default::default()
        };
        answered.save(&app.storage);
        let mut saved = Memory::default();
        app.save(&mut saved);
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(&saved);
        let mut restored = DemoApp::new(&cc);
        restored.live.set_paused(true);
        restored.execute_search_command(&ctx, "sample-study");
        click(&mut restored, &ctx, "Open");
        click(&mut restored, &ctx, "Close difference");
        assert!(
            render(&mut restored, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| *text == coloured)
        );

        // The workspace kept the applied study with its input and opened it as saved, and the
        // study copies and applies.
        let restored_study = |app: &DemoApp| {
            app.chart
                .indicators()
                .filter(|(_, study)| study.name() == "Close difference")
                .map(|(_, study)| {
                    let input = study.inputs().swap_remove(0);
                    (input.label, input.value)
                })
                .collect::<Vec<_>>()
        };
        let saved_version = ("Lookback bars".to_owned(), InputValue::Length(1));
        assert_eq!(
            restored_study(&restored),
            std::slice::from_ref(&saved_version)
        );
        restored.paste_drawing_text(&app.chart.copy_indicator(id).unwrap());
        assert_eq!(restored_study(&restored).len(), 2);
        restored.load_study_template(&app.chart.study_template_set());
        assert_eq!(restored_study(&restored), [saved_version]);
        // A layout saved before those edits opens too.
        assert!(restored.restore_layout("Before the edits".into(), layout, Ok(Vec::new())));

        // A template saved on 9e84e7444 keeps the Offset of a script that discovers histories.
        let (source, saved) = (
            r#"plot("Delta", study("Volume Delta"));"#,
            r#"{"name":"Older delta","inputs":[["plot_offset",{"Integer":3}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        );
        let mut factory = IndicatorFactory::new();
        let script =
            egui_charts_scripting::Script::compile("Older delta", source, &factory).unwrap();
        factory.register("Older delta", move || Box::new(script.study()));
        let older: egui_charts::studies::StudyTemplate = serde_json::from_str(saved).unwrap();
        let restored = older.create_with(&factory).unwrap();
        assert_eq!(restored.plot_offset(0), 3);
        let roundtrip = egui_charts::studies::StudyTemplate::from_study(restored.as_ref());
        assert_eq!(roundtrip.inputs, older.inputs);
        assert_eq!(roundtrip.settings, older.settings);
        assert_eq!(
            (roundtrip.visible, roundtrip.scale),
            (older.visible, older.scale)
        );

        // Older scripts retain a study-output Source even when a disabled call needs candles.
        let saved = r#"{"name":"Linked delta","inputs":[["source",{"Source":{"Study":{"id":0,"plot":0}}}],["delta",{"Toggle":false}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        for called in ["Volume Delta", "Cumulative Volume Delta", "Up/Down Volume"] {
            use egui_charts::studies::{StudySource, StudyTemplate, StudyTemplateSet};

            let mut factory = IndicatorFactory::new();
            let source = format!(
                "input source = source(\"Source\", close); input delta = bool(\"Delta\", false); \
                 plot(\"x\", if delta {{ source + study({called:?}) }} else {{ source }});"
            );
            let script =
                egui_charts_scripting::Script::compile("Linked delta", &source, &factory).unwrap();
            factory.register("Linked delta", move || Box::new(script.study()));
            let older: StudyTemplate = serde_json::from_str(saved).unwrap();
            let mut set = StudyTemplateSet::default();
            set.studies = vec![
                StudyTemplate::from_study(&egui_charts::studies::SMA::new(2)),
                older.clone(),
            ];
            *app.chart =
                egui_charts::Chart::new(BarData::from_bars(minute_bars([100.0, 103.0, 101.0])));
            let ids = app
                .chart
                .apply_study_template_set_with(&set, &factory)
                .unwrap();
            let link = StudySource::Study {
                id: ids[0].0,
                plot: 0,
            };
            let linked = || {
                let (_, study) = app
                    .chart
                    .indicators()
                    .find(|(id, _)| *id == ids[1])
                    .unwrap();
                assert_eq!(study.source(), Some(link), "{called}");
                let restored = StudyTemplate::from_study(study);
                for (id, value) in &older.inputs {
                    let expected = if id == "source" {
                        InputValue::Source(link)
                    } else {
                        value.clone()
                    };
                    assert_eq!(
                        restored.inputs.iter().find(|(key, _)| key == id),
                        Some(&(id.clone(), expected)),
                        "{called}: {id}"
                    );
                }
                assert_eq!(restored.settings, older.settings);
                assert_eq!(restored.visible, older.visible);
                assert_eq!(restored.scale, older.scale);
            };
            linked();
            calculated(&mut app, &ctx);
            let expected = vec![None, Some(101.5), Some(102.0)];
            assert_eq!(values(&app.chart, ids[0]), expected);
            assert_eq!(values(&app.chart, ids[1]), expected, "{called}");
            app.chart
                .indicator_mut(ids[1])
                .unwrap()
                .set_input("delta", InputValue::Toggle(true))
                .unwrap();
            calculated(&mut app, &ctx);
            let (_, study) = app
                .chart
                .indicators()
                .find(|(id, _)| *id == ids[1])
                .unwrap();
            assert!(!study.data_requests().is_empty(), "{called}");
            assert_eq!(study.source(), Some(link), "{called}");
            assert!(
                matches!(study.calculation(), Some(Calculation::Stopped(message))
                    if message.contains("Source") && message.contains("histories")),
                "{called}: {:?}",
                study.calculation()
            );
            assert_eq!(values(&app.chart, ids[1]), expected, "{called}");
            let active = app.chart.study_template_set();
            assert_eq!(
                active.studies[1]
                    .inputs
                    .iter()
                    .find(|(id, _)| id == "source"),
                older.inputs.iter().find(|(id, _)| id == "source")
            );
            app.chart
                .indicator_mut(ids[1])
                .unwrap()
                .set_input("delta", InputValue::Toggle(false))
                .unwrap();
            calculated(&mut app, &ctx);
            assert_eq!(values(&app.chart, ids[1]), expected, "{called}");
            let (_, study) = app
                .chart
                .indicators()
                .find(|(id, _)| *id == ids[1])
                .unwrap();
            assert_eq!(study.source(), Some(link));
            assert!(study.data_requests().is_empty());
            assert!(matches!(study.calculation(), Some(Calculation::Done(_))));

            // A saved price Source reaches the calculation before and after history discovery.
            use egui_charts::model::{BarClock, PriceSource, Timeframe};
            use egui_charts::studies::{Indicator, StudyData};
            let mut priced = older.clone();
            let open = StudySource::Price(PriceSource::Open);
            priced
                .inputs
                .iter_mut()
                .find(|(id, _)| id == "source")
                .unwrap()
                .1 = InputValue::Source(open);
            let mut study = priced.create_with(&factory).unwrap();
            study.set_timeframe(Timeframe::Hour1);
            study.set_bar_clock(&BarClock::new(Timeframe::Hour1));
            let mut bar = Bar::from_value(chrono::DateTime::UNIX_EPOCH, 10.0);
            bar.high = 20.0;
            bar.close = 20.0;
            bar.volume = 5.0;
            let bars = [bar];
            let mut candle = bars[0].clone();
            candle.high = 11.0;
            candle.close = 11.0;
            let candles = [candle];
            let calculate = |study: &mut dyn Indicator, histories: &[StudyData<'_>]| {
                let until = std::time::Instant::now() + Duration::from_secs(30);
                loop {
                    study.update_data(&bars, 0, histories);
                    match study.calculation() {
                        Some(Calculation::Running(_)) => {
                            assert!(std::time::Instant::now() < until, "{called}: timed out");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Some(Calculation::Done(_)) => break,
                        other => panic!("{called}: {other:?}"),
                    }
                }
                assert_eq!(study.source(), Some(open));
            };
            calculate(study.as_mut(), &[]);
            assert_eq!(study.values().value(0, 0), Some(10.0), "{called}");
            study.set_input("delta", InputValue::Toggle(true)).unwrap();
            calculate(study.as_mut(), &[]);
            let requests = study.data_requests();
            assert_eq!(requests.len(), 1, "{called}");
            assert_eq!(requests[0].timeframe, Some(Timeframe::Min1));
            let history = StudyData {
                request: requests[0].clone(),
                bars: &candles,
                clock: BarClock::new(Timeframe::Min1),
                instrument: None,
                timeframe: Timeframe::Min1,
                chart: None,
            };
            calculate(study.as_mut(), std::slice::from_ref(&history));
            assert_eq!(study.values().value(0, 0), Some(15.0), "{called}");
            study.set_input("delta", InputValue::Toggle(false)).unwrap();
            calculate(study.as_mut(), std::slice::from_ref(&history));
            assert_eq!(study.values().value(0, 0), Some(10.0), "{called}");
            let restored = StudyTemplate::from_study(study.as_ref());
            assert_eq!(restored.inputs.len(), priced.inputs.len());
            for input in &priced.inputs {
                assert_eq!(
                    restored.inputs.iter().find(|(id, _)| id == &input.0),
                    Some(input),
                    "{called}: {}",
                    input.0
                );
            }
            assert_eq!(restored.settings, priced.settings);

            // Supplying candles cannot silently replace an incompatible study-output Source.
            study.set_input("source", InputValue::Source(link)).unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                study.update_source(&bars, 0, &[30.0]);
                match study.calculation() {
                    Some(Calculation::Running(_)) => {
                        assert!(std::time::Instant::now() < until, "{called}: timed out");
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Some(Calculation::Done(_)) => break,
                    other => panic!("{called}: {other:?}"),
                }
            }
            assert_eq!(study.values().value(0, 0), Some(30.0), "{called}");
            study.set_input("delta", InputValue::Toggle(true)).unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                study.update_data(&bars, 0, std::slice::from_ref(&history));
                if !matches!(study.calculation(), Some(Calculation::Running(_))) {
                    break;
                }
                assert!(std::time::Instant::now() < until, "{called}: timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                matches!(study.calculation(), Some(Calculation::Stopped(message))
                if message.contains("Source") && message.contains("histories"))
            );
            assert_eq!(study.source(), Some(link));
            assert_eq!(study.values().value(0, 0), Some(30.0), "{called}");
        }
    }

    #[test]
    fn open_asks_before_replacing_unsaved_text_which_survives_a_restart() {
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        app.sample_study.editor.open_document("Other", LOOKBACK);
        click(&mut app, &ctx, "Save");
        let close = "plot(\"Close\", close);";
        let open = "plot(\"Open\", open);";
        app.sample_study.editor.open_document("Third", close);
        edit(&mut app, &ctx, close, open);
        let edited = ("Third".to_owned(), open.to_owned(), true);
        assert_eq!(document(&app), edited);
        click(&mut app, &ctx, "Open");
        click(&mut app, &ctx, "Other");
        activate(&mut app, &ctx, "Keep editing");
        assert_eq!(document(&app), edited);
        click(&mut app, &ctx, "Open");
        click(&mut app, &ctx, "Other");
        activate(&mut app, &ctx, "Discard changes");
        assert_eq!(document(&app), ("Other".into(), LOOKBACK.into(), false));

        let draft = format!("{LOOKBACK}\n// draft");
        edit(&mut app, &ctx, LOOKBACK, &draft);
        // The restarted application has storage: its first-visit choice is already answered.
        let answered = super::super::owndata::store::Saved {
            asked: true,
            ..Default::default()
        };
        answered.save(&app.storage);
        let mut saved = Memory::default();
        app.save(&mut saved);
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(&saved);
        let restored = DemoApp::new(&cc);
        assert_eq!(document(&restored), ("Other".into(), draft, true));
        assert_eq!(restored.sample_study.editor.saved_text(), LOOKBACK);
    }

    #[test]
    fn saving_over_another_saved_script_asks_first() {
        let question = "A saved script is named Other. Replace it with this text?";
        for button in ["Save", "Apply"] {
            let ctx = egui::Context::default();
            let mut app = editor_app(&ctx);
            *app.chart =
                egui_charts::Chart::new(BarData::from_bars(minute_bars([100.0, 103.0, 101.0])));
            let press = |app: &mut DemoApp| {
                click(app, &ctx, button);
                calculated(app, &ctx);
            };
            let (a, b, c) = (
                "plot(\"A\", close);",
                "plot(\"B\", open);",
                "plot(\"C\", open);",
            );
            app.sample_study.editor.open_document("Other", a);
            press(&mut app);
            assert_eq!(stored(&app, "Other"), a, "{button}");
            assert!(!drawn(&mut app, &ctx).iter().any(|text| text == question));
            app.sample_study.editor.open_document("Third", b);
            edit(&mut app, &ctx, "Third", "Other");
            press(&mut app);
            assert!(drawn(&mut app, &ctx).iter().any(|text| text == question));
            assert_eq!(stored(&app, "Other"), a, "{button}");
            click(&mut app, &ctx, "Keep saved script");
            assert!(!drawn(&mut app, &ctx).iter().any(|text| text == question));
            assert_eq!(stored(&app, "Other"), a, "{button}");
            press(&mut app);
            click(&mut app, &ctx, "Replace saved script");
            calculated(&mut app, &ctx);
            assert_eq!(stored(&app, "Other"), b, "{button}");
            assert!(!app.sample_study.editor.is_modified(), "{button}");
            // The document saved under its own title stays one click.
            edit(&mut app, &ctx, b, c);
            press(&mut app);
            assert!(!drawn(&mut app, &ctx).iter().any(|text| text == question));
            assert_eq!(stored(&app, "Other"), c, "{button}");
        }
    }

    #[test]
    fn a_new_version_updates_the_applied_studies_in_place() {
        use egui_charts::studies::StudySource;
        let doubled =
            LOOKBACK.replace("close - close[lookback]", "(close - close[lookback]) * 2.0");
        let broken = doubled.replace("close[lookback]) * 2.0);", "close[");
        for button in ["Apply", "Save"] {
            let ctx = egui::Context::default();
            let mut app = editor_app(&ctx);
            *app.chart = egui_charts::Chart::new(BarData::from_bars(minute_bars([
                100.0, 103.0, 101.0, 106.0,
            ])));
            app.sample_study
                .editor
                .open_document("Close difference", LOOKBACK);
            click(&mut app, &ctx, "Apply");
            calculated(&mut app, &ctx);
            let id = study_id(&app.chart, "Close difference");
            let study = app.chart.indicator_mut(id).unwrap();
            study.set_input("lookback", InputValue::Length(2)).unwrap();
            let mut settings = study.settings();
            settings.plots[0].color = egui::Color32::RED;
            study.apply_settings(&[], settings).unwrap();
            let factory = IndicatorFactory::new();
            let ma = app.chart.add_indicator(factory.create("SMA").unwrap());
            let link = StudySource::Study { id: id.0, plot: 0 };
            app.chart.set_indicator_source(ma, link).unwrap();
            calculated(&mut app, &ctx);
            let before = [None, None, Some(1.0), Some(3.0)];
            assert_eq!(values(&app.chart, id), before, "{button}");

            edit(&mut app, &ctx, LOOKBACK, &doubled);
            click(&mut app, &ctx, button);
            calculated(&mut app, &ctx);
            assert_eq!(study_id(&app.chart, "Close difference"), id, "{button}");
            let (_, study) = (app.chart.indicators()).find(|(at, _)| *at == id).unwrap();
            let lookback = study
                .inputs()
                .into_iter()
                .find(|input| input.id == "lookback");
            assert_eq!(lookback.unwrap().value, InputValue::Length(2), "{button}");
            assert_eq!(study.settings().plots[0].color, egui::Color32::RED);
            let (_, sma) = (app.chart.indicators()).find(|(at, _)| *at == ma).unwrap();
            assert_eq!(sma.source(), Some(link), "{button}");
            let after = [None, None, Some(2.0), Some(6.0)];
            assert_eq!(values(&app.chart, id), after, "{button}");
            // One undo brings back the earlier version.
            app.chart.undo();
            calculated(&mut app, &ctx);
            assert_eq!(values(&app.chart, id), before, "{button}");

            // A text that does not compile leaves the running version.
            edit(&mut app, &ctx, &doubled, &broken);
            click(&mut app, &ctx, button);
            calculated(&mut app, &ctx);
            let refused = match button {
                "Apply" => "line 2, column",
                _ => "Not saved: Close difference is in use",
            };
            assert!(
                drawn(&mut app, &ctx)
                    .iter()
                    .any(|text| text.starts_with(refused)),
                "{button}"
            );
            assert_eq!(values(&app.chart, id), before, "{button}");
        }
    }

    #[test]
    fn shape_changes_wait_only_for_what_holds_the_study() {
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        app.sample_study
            .editor
            .open_document("Held difference", LOOKBACK);
        click(&mut app, &ctx, "Save");
        let plus = format!("{LOOKBACK}\nplot(\"Close\", close);");
        // Nothing holds the study: its shape changes and changes back.
        edit(&mut app, &ctx, LOOKBACK, &plus);
        click(&mut app, &ctx, "Save");
        assert!(
            drawn(&mut app, &ctx)
                .iter()
                .any(|text| text == "Saved locally: Held difference")
        );
        assert_eq!(stored(&app, "Held difference"), plus);
        edit(&mut app, &ctx, &plus, LOOKBACK);
        click(&mut app, &ctx, "Save");
        assert_eq!(stored(&app, "Held difference"), LOOKBACK);

        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let layout = app.capture_layout().unwrap();
        saved_layout(&mut app, &ctx, "Swing", &layout);
        let refused = |app: &mut DemoApp, holders: &str| {
            edit(app, &ctx, LOOKBACK, &plus);
            click(app, &ctx, "Save");
            let message = format!(
                "Not saved: Held difference is held by {holders}, and this text changes its plots; saving it under another title keeps both."
            );
            assert!(drawn(app, &ctx).contains(&message), "{message}");
            assert_eq!(stored(app, "Held difference"), LOOKBACK);
            click(app, &ctx, "Reload saved");
        };
        refused(&mut app, "the layout Swing");
        let set = app.chart.study_template_set();
        app.study_templates.templates.save("Momentum", set).unwrap();
        refused(&mut app, "the layout Swing and the study template Momentum");

        app.top_toolbar.layout_menu.delete("Swing");
        app.study_templates.templates.delete("Momentum").unwrap();
        for _ in 0..100 {
            if !app.layout_is_saved("Swing") {
                break;
            }
            render(&mut app, &ctx, Vec::new());
        }
        assert!(!app.layout_is_saved("Swing"));
        app.ensure_chart_slots(ChartLayoutMode::TwoHorizontal);
        // The new slot copies the active chart, symbol included.
        let symbol = app.chart.symbol().to_owned();
        refused(&mut app, &format!("the chart of {symbol} in this layout"));
    }

    #[test]
    fn the_right_toolbar_opens_and_closes_the_script_editor() {
        use egui_charts::ui::widget_bar::RightBarIcon;
        let ctx = egui::Context::default();
        let mut app = DemoApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        app.live.set_paused(true);
        // Whether the toolbar entry is drawn selected.
        let selected = |app: &mut DemoApp| {
            ctx.enable_accesskit();
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            let update = output.platform_output.accesskit_update.as_ref();
            let nodes = &update.expect("an AccessKit update").nodes;
            let (_, node) = super::super::tests::control(nodes, "Script editor");
            let selected = node.toggled() == Some(egui::accesskit::Toggled::True);
            output.drop_without_applying_deltas();
            selected
        };
        assert!(!selected(&mut app));
        activate(&mut app, &ctx, "Script editor");
        assert!(app.sample_study.open);
        assert!(selected(&mut app));
        // The editor stays open beside a side panel, and its entry stays selected.
        app.toggle_panel(RightBarIcon::Alerts);
        let side = app.open_panel;
        assert!(side.is_some());
        assert!(selected(&mut app));
        assert!(app.sample_study.open);
        activate(&mut app, &ctx, "Script editor");
        assert!(!app.sample_study.open);
        assert!(app.open_panel == side);
        assert!(!selected(&mut app));
        // However the editor opens or closes, the entry follows.
        app.execute_search_command(&ctx, "sample-study");
        assert!(selected(&mut app));
        click(&mut app, &ctx, "Close editor");
        assert!(!selected(&mut app));
    }

    #[test]
    fn editor_backtests_strategy_scripts_in_the_strategy_tester() {
        use egui_charts::model::{AlertCondition, StrategyEvents, Timeframe};

        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        app.switch_timeframe(Timeframe::Min1);
        app.chart.set_feed_paused(true);
        // The tester runs on the first five bars; the last is still forming.
        let bars = minute_bars([
            100.0, 101.0, 103.0, 102.0, 101.0, 101.0, 102.0, 104.0, 105.0,
        ]);
        app.chart.set_data(SeriesId::MAIN, bars[..6].to_vec());
        let momentum = "if close > close[1] && position() == 0.0 {\n    entry(\"Long\", \"long\", #{ qty: equity() / 1000.0 });\n} else if close < close[1] && position() > 0.0 {\n    exit_order(\"Close\");\n}\nalert(\"Momentum paused\", close == close[1]);";
        app.sample_study
            .editor
            .open_document("Momentum script", momentum);
        let shown = |app: &mut DemoApp, wanted: &dyn Fn(&str) -> bool| {
            (render(app, &ctx, Vec::new()).iter()).any(|(text, _)| wanted(text))
        };
        assert!(shown(&mut app, &|text| text
            == "This script places orders, so it is a strategy."));
        click(&mut app, &ctx, "Apply");
        assert_eq!(app.strategy_report.strategy(), "Momentum script");
        assert!(shown(&mut app, &|text| text == "Strategy tester"));
        assert!(!app.indicator_dialog.factory().has("Momentum script"));

        let run = |app: &mut DemoApp, ctx: &egui::Context| {
            click(app, ctx, "Run");
            for _ in 0..1_000 {
                if !app.strategy_report.is_stale() {
                    return;
                }
                render(app, ctx, Vec::new());
            }
            panic!("the backtest did not finish");
        };
        // With 10,000 in the account, bought 10 at the open of 103 after the rise to 101, sold
        // at the open of 101 after the fall to 102.
        let mut settings = app.strategy_report.settings().clone();
        settings.initial_capital = 10_000.0;
        app.strategy_report.set_settings(settings).unwrap();
        run(&mut app, &ctx);
        let report = app.strategy_report.report().expect("a report");
        let [trade] = report.trades.as_slice() else {
            panic!("{:?}", report.trades);
        };
        let exit = trade.exit.as_ref().map(|exit| (exit.price, exit.profit));
        assert_eq!(
            (trade.entry_price, trade.quantity, exit),
            (103.0, 10.0, Some((101.0, -20.0)))
        );

        click(&mut app, &ctx, "Add alert");
        assert!(app.alert_dialog.is_open);
        let id = app
            .live_strategies
            .first()
            .expect("a live script run")
            .id
            .clone();
        click(&mut app, &ctx, "Save alert");
        assert!(!app.alert_dialog.is_open);
        let saved = app.alert_host.engine().alerts();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].condition, AlertCondition::StrategyFills(id));
        assert_eq!(saved[0].strategy_events, StrategyEvents::FillsAndAlerts);
        app.alerts.poll(&ctx, &mut app.toasts);
        assert!(app.alerts.log().is_empty(), "priming does not notify");

        // Closing the flat sixth bar raises the script's condition without an order or fill.
        app.chart.set_data(SeriesId::MAIN, bars[..7].to_vec());
        app.update_live_strategy();
        app.alerts.poll(&ctx, &mut app.toasts);
        let triggers = app.alerts.log();
        assert_eq!(triggers.len(), 1, "a script alert notifies without a fill");
        let trigger = &triggers[0];
        assert_eq!(Some(&trigger.id), saved[0].id.as_ref());
        assert_eq!(trigger.message, "Momentum paused");
        assert_eq!((trigger.time, trigger.price), (bars[5].time, Some(101.0)));
        assert_eq!(
            app.live_strategies
                .first()
                .unwrap()
                .run
                .report()
                .unwrap()
                .trades
                .len(),
            1
        );
        app.update_live_strategy();
        app.alerts.poll(&ctx, &mut app.toasts);
        assert_eq!(
            app.alerts.log().len(),
            1,
            "an unchanged update never repeats the alert"
        );

        // The next rise buys again: fill delivery remains beside the script's alert calls.
        app.chart.set_data(SeriesId::MAIN, bars.clone());
        app.update_live_strategy();
        app.alerts.poll(&ctx, &mut app.toasts);
        let triggers = app.alerts.log();
        assert_eq!(triggers.len(), 2);
        let fill = &triggers[1];
        assert_eq!(Some(&fill.id), saved[0].id.as_ref());
        assert_eq!((fill.time, fill.price), (bars[7].time, Some(104.0)));
        assert!(fill.message.starts_with("Buy 9.98 at "), "{}", fill.message);
        let report = app.live_strategies[0].run.report().unwrap();
        assert_eq!(report.trades.len(), 2);
        let trade = &report.trades[1];
        assert_eq!((trade.entry_price, trade.quantity), (104.0, 9.98));
        app.update_live_strategy();
        app.alerts.poll(&ctx, &mut app.toasts);
        assert_eq!(
            app.alerts.log().len(),
            2,
            "an unchanged update never repeats a fill"
        );
        app.stop_live_strategy();

        // A runtime error withholds the report and is shown at its line and bar.
        let broken = momentum.replace("\"long\", #{ qty: equity() / 1000.0 }", "\"up\"");
        edit(&mut app, &ctx, momentum, &broken);
        click(&mut app, &ctx, "Apply");
        run(&mut app, &ctx);
        assert!(shown(&mut app, &|text| text.starts_with("line 2, column")
            && text.ends_with(", on bar 1")));
        assert!(app.strategy_report.report().unwrap().trades.is_empty());

        // A title saved as a strategy takes no study.
        let study = "plot(\"x\", close);";
        edit(&mut app, &ctx, &broken, study);
        click(&mut app, &ctx, "Save");
        assert!(shown(&mut app, &|text| text
            == "Not saved: Momentum script is saved as a strategy; save this study under another title."));

        // The restarted application lists the saved strategy in its tester.
        let answered = super::super::owndata::store::Saved {
            asked: true,
            ..Default::default()
        };
        answered.save(&app.storage);
        let mut saved = Memory::default();
        app.save(&mut saved);
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(&saved);
        let mut restored = DemoApp::new(&cc);
        assert_eq!(
            restored.strategy_report.select_strategy("Momentum script"),
            Ok(())
        );

        // Save keeps accepted edits while replacing the declarations and numeric ranges.
        for theme in [super::super::Theme::light(), super::super::Theme::dark()] {
            let ctx = egui::Context::default();
            let mut app = editor_app(&ctx);
            app.theme = theme.clone();
            egui_charts::theme::apply_to_egui(&ctx, &theme);
            *app.chart = egui_charts::Chart::new(BarData::from_bars(minute_bars([
                100.0, 101.0, 103.0, 102.0, 101.0, 104.0, 105.0, 106.0, 107.0, 108.0, 109.0,
            ])));
            let original = "input length = length(\"Length\", 3, 1, 10);\nif close > close[length] { entry(\"Long\", \"long\"); }";
            let revised = "input length = length(\"Window\", 7, 1, 100);\ninput stop = float(\"Stop\", 2.0, 0.0, 100.0);\nif close > close[length] { entry(\"Long\", \"long\", #{ qty: stop }); }";
            app.sample_study.editor.open_document("Schema", original);
            click(&mut app, &ctx, "Apply");
            assert_eq!(app.strategy_report.strategy(), "Schema");
            click(&mut app, &ctx, "Inputs");
            edit(&mut app, &ctx, "3", "5");
            click(&mut app, &ctx, "Optimisation");
            click(&mut app, &ctx, "Length");
            // The lower 3 is To, leaving From as the only 3 for the next edit.
            edit(&mut app, &ctx, "3", "8");
            edit(&mut app, &ctx, "3", "2");
            edit(&mut app, &ctx, "1", "2");
            click(&mut app, &ctx, "Backtest settings");
            click(&mut app, &ctx, "Inputs");
            edit(&mut app, &ctx, original, revised);
            click(&mut app, &ctx, "Save");
            assert_eq!(app.sample_study.message, "Saved locally: Schema");
            assert_eq!(app.strategy_report.strategy(), "Schema");
            let shown = |app: &mut DemoApp, wanted: &str| {
                render(app, &ctx, Vec::new())
                    .iter()
                    .any(|(text, _)| text == wanted)
            };
            // Check before editing again: set_input would refresh the schema itself.
            for text in ["Window", "Stop", "5", "2.0"] {
                assert!(shown(&mut app, text), "missing saved input: {text}");
            }
            edit(&mut app, &ctx, "2.0", "3.5");
            click(&mut app, &ctx, "Optimisation");
            for text in ["Window", "Stop", "From", "To", "Step", "8", "4 trials"] {
                assert!(shown(&mut app, text), "missing saved range: {text}");
            }
            let enabled_ranges = |app: &mut DemoApp| {
                render(app, &ctx, Vec::new())
                    .iter()
                    .filter(|(text, _)| text == "From")
                    .count()
            };
            assert_eq!(enabled_ranges(&mut app), 1);
            // Show Stop's new disabled range on its own, at its default with a unit step.
            click(&mut app, &ctx, "Stop");
            click(&mut app, &ctx, "Window");
            assert_eq!(enabled_ranges(&mut app), 1);
            for text in ["2.0", "1.0", "1 trials"] {
                assert!(shown(&mut app, text), "missing new range: {text}");
            }
            click(&mut app, &ctx, "Backtest settings");
            click(&mut app, &ctx, "Inputs");
            assert!(shown(&mut app, "3.5"));
            run(&mut app, &ctx);
            let report = app
                .strategy_report
                .report()
                .expect("run with edited inputs");
            assert!(
                report
                    .properties
                    .contains(&("Input: Window".into(), "5".into()))
            );
            assert!(
                report
                    .properties
                    .contains(&("Input: Stop".into(), "3.5".into()))
            );
            // Window 5 first enters after bar 5, at bar 6's open, using the edited Stop as qty.
            assert_eq!(report.trades.len(), 1);
            assert_eq!(
                (report.trades[0].entry_price, report.trades[0].quantity),
                (105.0, 3.5)
            );
            click(&mut app, &ctx, "Inputs");
            click(&mut app, &ctx, "Reset inputs");
            for text in ["7", "2.0"] {
                assert!(shown(&mut app, text), "missing reset default: {text}");
            }
            run(&mut app, &ctx);
            let report = app.strategy_report.report().expect("run with reset inputs");
            assert!(
                report
                    .properties
                    .contains(&("Input: Window".into(), "7".into()))
            );
            assert!(
                report
                    .properties
                    .contains(&("Input: Stop".into(), "2".into()))
            );
            assert_eq!(report.trades.len(), 1);
            assert_eq!(
                (report.trades[0].entry_price, report.trades[0].quantity),
                (107.0, 2.0)
            );
        }
    }

    /// Add alert and Quick alert offer the declared and raised conditions, deliver default and
    /// per-bar messages, and restore each saved alert and its study after a restart, as well as a
    /// script saved before `raise_alert` that declares its condition's name.
    #[test]
    fn editor_alerts_fire_on_script_conditions() {
        use egui_charts::model::{AlertCondition, AlertFrequency, AlertSource};
        let ctx = egui::Context::default();
        // A fixed time keeps the generated feed the same on every run.
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-04T17:30:00Z".parse().unwrap(),
            false,
        );
        app.live.set_paused(true);
        super::super::tests::finish_feed(&app.live);
        app.apply_session();
        app.execute_search_command(&ctx, "sample-study");
        app.sample_study.editor.open_document(
            "Positive close",
            "alert(\"Close above zero\", close > 0.0, \"{{ticker}} closed above zero\");\n\
             if close > 0.0 { raise_alert(\"Close \" + close); }\n\
             plot(\"Close\", close);",
        );
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        // A script saved before `raise_alert` may name its condition as `raise_alert` does now.
        app.sample_study.store.poll(&ctx);
        app.sample_study
            .store
            .save(
                "Older close",
                super::ScriptDocument {
                    source:
                        "alert(\"Any raise_alert call\", close > 0.0);\nplot(\"Close\", close);"
                            .to_owned(),
                },
            )
            .unwrap();
        app.sample_study.store.poll(&ctx);

        let inputs = app.chart.alert_inputs();
        // "Study condition" chooses the first declared condition by default.
        let conditions: Vec<_> = (inputs.sources.iter())
            .filter(|(source, _)| matches!(source, AlertSource::StudyCondition { .. }))
            .cloned()
            .collect();
        let [(source, name), (raised, raised_name)] = conditions.as_slice() else {
            panic!("{conditions:?}");
        };
        assert!(matches!(
            source,
            AlertSource::StudyCondition { condition: 0, .. }
        ));
        assert_eq!(name.to_string(), "Positive close: Close above zero");
        assert_eq!(name.default_message(), Some("{{ticker}} closed above zero"));
        assert!(matches!(
            raised,
            AlertSource::StudyCondition { condition: 1, .. }
        ));
        assert_eq!(
            raised_name.to_string(),
            "Positive close: Any raise_alert call"
        );
        assert_eq!(raised_name.default_message(), None);
        let study = inputs
            .studies
            .iter()
            .find(|study| study.name == "Positive close")
            .expect("the applied script's study");
        assert!(
            matches!(source, AlertSource::StudyCondition { id, .. } if *id == study.id.to_string())
        );
        // Quick alert goes first so opening the dialog cannot supply its sources or inputs.
        app.sample_study.open = false;
        for (number, quick) in [(0, true), (0, false), (1, false)] {
            let (source, name) = &conditions[number];
            let source = source.clone();
            let message = name.default_message().unwrap_or_default();
            let created = app.alert_host.engine().alerts().len();
            let fired = app.alerts.log().len();
            if quick {
                activate(&mut app, &ctx, "Alerts");
                assert!(app.open_panel == Some(super::super::SidePanel::Alerts));
                activate(&mut app, &ctx, "Quick alert");
                activate(&mut app, &ctx, "Condition");
                activate(&mut app, &ctx, "Study condition");
                activate(&mut app, &ctx, "Create alert");
            } else {
                app.open_alert(None);
                assert_eq!(app.alert_dialog.sources, inputs.sources);
                // The modal places its controls from its second frame on.
                render(&mut app, &ctx, Vec::new());
                activate(&mut app, &ctx, "Condition");
                activate(&mut app, &ctx, "Study condition");
                if number == 1 {
                    activate(&mut app, &ctx, "Source");
                    activate(&mut app, &ctx, "Positive close: Any raise_alert call");
                }
                let chosen = &app.alert_dialog.alert;
                assert_eq!(chosen.source, source);
                assert_eq!(chosen.condition, AlertCondition::Holds);
                assert_eq!(chosen.message, message);
                activate(&mut app, &ctx, "Frequency");
                activate(&mut app, &ctx, "Once per bar close");
                click(&mut app, &ctx, "Save alert");
            }
            let alerts = app.alert_host.engine().alerts();
            assert_eq!(alerts.len(), created + 1);
            let alert = alerts.last().unwrap().clone();
            assert_eq!(alert.source, source);
            assert_eq!(alert.condition, AlertCondition::Holds);
            assert_eq!(alert.message, message);
            assert_eq!(
                alert.frequency,
                if quick {
                    AlertFrequency::Once
                } else {
                    AlertFrequency::OncePerBarClose
                }
            );
            let captured = alert.inputs.as_ref().expect("captured creation inputs");
            assert_eq!(captured.studies, inputs.studies);
            assert_eq!(captured.sources, inputs.sources);
            assert_eq!(
                captured
                    .sources
                    .iter()
                    .find(|(saved, _)| *saved == source)
                    .unwrap()
                    .1
                    .default_message(),
                name.default_message()
            );

            // Every close of the generated feed is above zero, so each alert fires once.
            for _ in 0..1_000 {
                super::super::tests::finish_feed(&app.alert_live);
                app.poll_alerts(&ctx);
                if app.alerts.log().len() > fired {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            for _ in 0..4 {
                super::super::tests::finish_feed(&app.alert_live);
                app.poll_alerts(&ctx);
            }
            assert_eq!(app.alerts.log().len(), fired + 1);
            let delivered = app.alerts.log().back().unwrap();
            assert_eq!(Some(&delivered.id), alert.id.as_ref());
            if number == 0 {
                assert_eq!(delivered.message, "SAMPLE closed above zero");
            } else {
                let close = delivered
                    .message
                    .strip_prefix("Close ")
                    .and_then(|close| close.parse::<f64>().ok());
                assert!(
                    close.is_some_and(|close| close > 0.0),
                    "{}",
                    delivered.message
                );
                assert_eq!(close, delivered.price);
            }
            if !quick {
                let bars = app.alert_live.snapshot(
                    alert.timeframe.unwrap(),
                    app.chart.bar_clock().clone(),
                    app.chart.extended_hours(),
                );
                assert_eq!(delivered.price, Some(bars[bars.len() - 2].close));
            }

            // The restarted application keeps the alert and the study its condition belongs to.
            let answered = super::super::owndata::store::Saved {
                asked: true,
                ..Default::default()
            };
            answered.save(&app.storage);
            let mut saved = Memory::default();
            app.save(&mut saved);
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&saved);
            let mut restored = DemoApp::new(&cc);
            let restored_alerts = restored.alert_host.engine().alerts();
            let kept = restored_alerts
                .iter()
                .find(|kept| kept.id == alert.id)
                .unwrap();
            assert_eq!(kept.source, source);
            assert_eq!(kept.frequency, alert.frequency);
            assert_eq!(kept.message, alert.message);
            assert_eq!(kept.inputs, alert.inputs);
            assert!(restored.indicator_dialog.factory().has("Positive close"));
            if number == 1 {
                let older = restored.indicator_dialog.factory().create("Older close");
                restored.chart.add_indicator(older.unwrap());
                calculated(&mut restored, &ctx);
                let id = study_id(&restored.chart, "Older close");
                let (_, older) = (restored.chart.indicators())
                    .find(|(candidate, _)| *candidate == id)
                    .unwrap();
                assert_eq!(older.alert_conditions(), ["Any raise_alert call"]);
                let last = restored.chart.bars(SeriesId::MAIN).len() - 1;
                assert_eq!(older.alert_condition(0, last), Some(true));
            }
            app.open_panel = None;
        }
    }

    /// A saved alert on a script study keeps the version of the script it was created with after
    /// the script is edited under the same title and the application restarts, while an alert
    /// created after the edit uses the edited script.
    #[test]
    fn saved_alerts_keep_the_script_they_were_created_with() {
        use egui_charts::data::ReplyReader;
        use egui_charts::model::AlertStatus;
        use egui_charts::services::Alerts;
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-04T17:30:00Z".parse().unwrap(),
            false,
        );
        app.live.set_paused(true);
        super::super::tests::finish_feed(&app.live);
        app.apply_session();
        app.execute_search_command(&ctx, "sample-study");
        app.sample_study.editor.open_document(
            "Signals",
            "alert(\"Signal\", close > 0.0);\nplot(\"Close\", close);",
        );
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);

        // Quick alert on the created version, then pause it so applying the edit cannot fire it
        // before the restart.
        app.sample_study.open = false;
        activate(&mut app, &ctx, "Alerts");
        assert!(app.open_panel == Some(super::super::SidePanel::Alerts));
        activate(&mut app, &ctx, "Quick alert");
        activate(&mut app, &ctx, "Condition");
        activate(&mut app, &ctx, "Study condition");
        activate(&mut app, &ctx, "Create alert");
        let before_edit = app.alert_host.engine().alerts().last().unwrap().clone();
        let mut paused = before_edit.clone();
        paused.status = AlertStatus::Disabled;
        let (done, reply) = ReplyReader::new();
        app.alert_host.save(paused, reply);
        assert_eq!(done.take(), Some(Ok(())));

        // Edit the same title to a condition that never holds on positive prices and replace the
        // registration.
        app.sample_study.open = true;
        let created = "alert(\"Signal\", close > 0.0);\nplot(\"Close\", close);";
        app.sample_study.editor.open_document("Signals", created);
        edit(&mut app, &ctx, created, &created.replace('>', "<"));
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        assert!(
            app.sample_study.message.is_empty(),
            "edit refused: {}",
            app.sample_study.message
        );
        let id = study_id(&app.chart, "Signals");
        let (_, edited) = (app.chart.indicators())
            .find(|(candidate, _)| *candidate == id)
            .unwrap();
        let last = app.chart.bars(SeriesId::MAIN).len() - 1;
        assert_eq!(edited.alert_condition(0, last), Some(false));

        // Create a second alert after the edit, which must use the edited script.
        app.sample_study.open = false;
        activate(&mut app, &ctx, "Quick alert");
        activate(&mut app, &ctx, "Condition");
        activate(&mut app, &ctx, "Study condition");
        activate(&mut app, &ctx, "Create alert");
        let after_edit = app.alert_host.engine().alerts().last().unwrap().clone();
        assert_ne!(before_edit.id, after_edit.id);
        assert!(app.alerts.log().is_empty());

        // Restart from saved storage, re-enable the first alert and poll.
        let answered = super::super::owndata::store::Saved {
            asked: true,
            ..Default::default()
        };
        answered.save(&app.storage);
        let mut saved = Memory::default();
        app.save(&mut saved);
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(&saved);
        let mut restored = DemoApp::new(&cc);
        let mut resumed = restored
            .alert_host
            .engine()
            .alerts()
            .into_iter()
            .find(|alert| alert.id == before_edit.id)
            .unwrap();
        resumed.status = AlertStatus::Active;
        let (done, reply) = ReplyReader::new();
        restored.alert_host.save(resumed, reply);
        assert_eq!(done.take(), Some(Ok(())));

        let fired = restored.alerts.log().len();
        // Every close of the generated feed is above zero: the created version (`close > 0.0`)
        // fires once and the edited version (`close < 0.0`) never holds.
        for _ in 0..1_000 {
            super::super::tests::finish_feed(&restored.alert_live);
            restored.poll_alerts(&ctx);
            if restored.alerts.log().len() > fired {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..20 {
            super::super::tests::finish_feed(&restored.alert_live);
            restored.poll_alerts(&ctx);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(restored.alerts.log().len(), fired + 1);
        let delivered = restored.alerts.log().back().unwrap();
        assert_eq!(Some(&delivered.id), before_edit.id.as_ref());
        let after_edit_state = restored
            .alert_host
            .engine()
            .alerts()
            .into_iter()
            .find(|alert| alert.id == after_edit.id)
            .unwrap();
        assert_eq!(after_edit_state.status, AlertStatus::Active);
    }

    #[test]
    fn editor_runs_study_calls_histories_and_the_profiler_on_the_active_chart() {
        use egui_charts::model::Timeframe;

        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        // The chart's feed serves the daily history the script reads.
        let daily = "bars day = history(\"\", \"1D\");\nplot(\"Day close\", day.close);";
        app.sample_study.editor.open_document("Day close", daily);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        // The feed serves the history the study requests, which then calculates with it.
        super::super::tests::settle(&mut app, &ctx);
        calculated(&mut app, &ctx);
        let last = (values(&app.chart, study_id(&app.chart, "Day close")).last())
            .copied()
            .flatten();
        let closes: Vec<_> = (app.market_history().iter()).map(|bar| bar.close).collect();
        assert!(last.is_some_and(|last| closes.contains(&last)), "{last:?}");

        // A called study requests its histories from the chart, so it equals the chart's own.
        let week = "plot(\"1W\", study(\"Performance\", output = \"1W\"));";
        app.sample_study.editor.open_document("Week", week);
        click(&mut app, &ctx, "Apply");
        let performance = IndicatorFactory::new().create("Performance").unwrap();
        let performance = app.chart.add_indicator(performance);
        calculated(&mut app, &ctx);
        super::super::tests::settle(&mut app, &ctx);
        calculated(&mut app, &ctx);
        let native = values(&app.chart, performance);
        assert_eq!(values(&app.chart, study_id(&app.chart, "Week")), native);
        assert!(native.last().copied().flatten().is_some(), "{native:?}");

        // Lower-interval candles reach a study applied through the editor on its feed-backed chart.
        let delta = "plot(\"Delta\", study(\"Volume Delta\", lower_interval = \"1min\"));";
        app.sample_study.editor.open_document("Delta", delta);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        super::super::tests::settle(&mut app, &ctx);
        calculated(&mut app, &ctx);
        let mut delta = IndicatorFactory::new().create("Volume Delta").unwrap();
        delta
            .set_input(
                "lower_interval",
                InputValue::Timeframe(Some(Timeframe::Min1)),
            )
            .unwrap();
        let delta = app.chart.add_indicator(delta);
        super::super::tests::settle(&mut app, &ctx);
        calculated(&mut app, &ctx);
        let native = values(&app.chart, delta);
        assert_eq!(values(&app.chart, study_id(&app.chart, "Delta")), native);
        assert!(native.last().copied().flatten().is_some(), "{native:?}");

        // A study call gives the values of the built-in study on the chart's bars.
        let bars = minute_bars((0..40).map(|i| 100.0 + (i % 7) as f64 - (i % 3) as f64));
        *app.chart = egui_charts::Chart::new(BarData::from_bars(bars.clone()));
        let call = "plot(\"x\", study(\"RSI\", period = 14));";
        app.sample_study.editor.open_document("RSI copy", call);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let mut rsi = IndicatorFactory::new().create("RSI").unwrap();
        rsi.calculate(&bars);
        let native: Vec<_> = (0..bars.len())
            .map(|bar| rsi.values().value(0, bar))
            .collect();
        assert_eq!(values(&app.chart, study_id(&app.chart, "RSI copy")), native);

        // Profiled, each line shows the calls and time of its runtime operations.
        click(&mut app, &ctx, "Profile lines");
        let editor_ctx = egui::Context::default();
        let boundary = "let a = sma(close, 5); // ccccccccccccc\rplot(\"x\", a);";
        let line_feed_wrapped = format!(
            "let a = sma(close, 5); // {}\nplot(\"x\", a);",
            "c ".repeat(50)
        );
        let wrapped = format!(
            "let a = sma(close, 5); // {}\rplot(\"x\", a);",
            "c".repeat(400)
        );
        let mut failures = Vec::new();
        for (case, average) in [
            "let a = sma(close, 5);\nplot(\"x\", a);",
            line_feed_wrapped.as_str(),
            "input n = length(\"N\", 1, 1, 9 // c\r);\nlet a = sma(close, 5);\nplot(\"x\", a);",
            "let a = sma(close, 5); // c\rplot(\"x\", a);",
            boundary,
            wrapped.as_str(),
        ]
        .into_iter()
        .enumerate()
        {
            let title = format!("Profiled {case}");
            app.sample_study.editor.open_document(&title, average);
            click(&mut app, &ctx, "Apply");
            calculated(&mut app, &ctx);
            assert_eq!(app.sample_study.applied.as_ref().unwrap().name(), title);
            let mut output = editor_ctx.run_ui(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(400.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.sample_study.editor.show(ui);
                },
            );
            output.textures_delta.clear();
            let shapes: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((text, shape.clip_rect)),
                    _ => None,
                })
                .collect();
            let notes: Vec<_> = shapes
                .iter()
                .filter(|(text, _)| text.galley.text().starts_with("40 calls, "))
                .collect();
            assert_eq!(notes.len(), 2, "{average:?}");
            let (source, _) = shapes
                .iter()
                .find(|(text, _)| text.galley.text() == average)
                .expect("the profiled source is drawn");
            if average == wrapped {
                assert!(source.galley.rows.len() > 1);
            }
            if average == boundary {
                assert!(
                    source
                        .galley
                        .rows
                        .iter()
                        .any(|row| row.text().starts_with("plot("))
                );
            }
            for ((note, clip), call) in notes.iter().zip(["let a = sma", "plot"]) {
                let byte = average.find(call).unwrap();
                let character = average[..byte].chars().count();
                let mut start = 0;
                let row = source
                    .galley
                    .rows
                    .iter()
                    .find(|row| {
                        let contains = (start..start + row.glyphs.len()).contains(&character);
                        start += row.glyphs.len() + usize::from(row.ends_with_newline);
                        contains
                    })
                    .expect("the statement's first glyph is on a displayed row")
                    .rect()
                    .translate(source.pos.to_vec2());
                if !row.y_range().contains(note.pos.y) {
                    failures.push(format!(
                        "wrong row for {call}: {average:?}, row {row:?}, note {:?}",
                        note.pos
                    ));
                }
                assert!(note.pos.x > row.right(), "{call}: {average:?}");
                let rect = egui::Rect::from_min_size(note.pos, note.galley.size());
                if !clip.contains_rect(rect) {
                    failures.push(format!(
                        "clipped note for {call}: {average:?}, note {rect:?}, clip {clip:?}"
                    ));
                }
            }
            if notes[0].0.pos.y == notes[1].0.pos.y {
                assert!(notes[0].0.pos.x + notes[0].0.galley.size().x < notes[1].0.pos.x);
            }
            output.drop_without_applying_deltas();
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn editor_scripts_paint_colours_and_drawings() {
        use egui::{Color32, Shape};
        use egui_charts::studies::Indicator;
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        // Bar i opens at 100 + i and rises by 1 on even bars, falls by 0.5 on odd ones.
        let bar = |i: usize, close: f64| {
            let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
            let open = 100.0 + i as f64;
            Bar::new(time, open, open.max(close), open.min(close), close, 1.0)
        };
        let rise = |i: usize| if i % 2 == 0 { 1.0 } else { -0.5 };
        let bars = (0..12)
            .map(|i| bar(i, 100.0 + i as f64 + rise(i)))
            .collect();
        *app.chart = egui_charts::Chart::new(BarData::from_bars(bars));
        let script = r##"display(overlay = true);
input up = color("Up", "#0A7B83");
plot("Close", close, color = if close > open { up } else { na });
plot("Bars", close, style = "bar_color", color = if close > open { "#7209B7" } else { na });
plot("Shade", 1.0, style = "background_color", color = if bar_index % 3 == 0.0 { "#F7258540" } else { na });
plot("Marks", na, color = "#B5179E");
if bar_index == 6 {
    label("Marks", bar_index, high, "Top");
    segment("Marks", bar_index - 6, low[6], bar_index, high);
    zone("Marks", bar_index - 3, bar_index, high[3], low);
    marker(bar_index, low, "up");
}"##;
        app.sample_study.editor.open_document("Painted", script);
        let before = painted(&mut app, &ctx);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);

        // What the chart paints beyond what it painted before Apply.
        let added = |shapes: &[Shape], test: &dyn Fn(&Shape) -> bool| {
            let count = |shapes: &[Shape]| shapes.iter().filter(|shape| test(shape)).count();
            count(shapes) - count(&before)
        };
        let filled = |fill: Color32| move |shape: &Shape| matches!(shape, Shape::Rect(rect) if rect.fill == fill);
        let stroked = |color: Color32| {
            move |shape: &Shape| match shape {
                Shape::LineSegment { stroke, .. } => stroke.color == color,
                Shape::Path(path) => path.stroke.color == egui::epaint::ColorMode::Solid(color),
                _ => false,
            }
        };
        let up = Color32::from_rgb(0x0A, 0x7B, 0x83);
        let bars_color = Color32::from_rgb(0x72, 0x09, 0xB7);
        let shade = Color32::from_rgba_unmultiplied(0xF7, 0x25, 0x85, 0x40);
        let marks = Color32::from_rgb(0xB5, 0x17, 0x9E);
        let success = egui_charts::tokens::DESIGN_TOKENS.semantic.extended.success;
        let after = painted(&mut app, &ctx);
        // The bodies of the rising bars, the background of bars 0, 3, 6 and 9, and the zone.
        assert_eq!(added(&after, &filled(bars_color)), 6);
        assert_eq!(added(&after, &filled(shade)), 4);
        assert_eq!(added(&after, &filled(marks.gamma_multiply(0.15))), 1);
        // The segment and the zone's edges, then the rising parts of the close.
        assert!(added(&after, &stroked(marks)) >= 3);
        assert!(added(&after, &stroked(up)) >= 1);
        assert!(after.iter().any(|shape| matches!(shape, Shape::Text(text)
            if text.galley.text() == "Top" && text.fallback_color == marks)));
        let triangle = |shape: &Shape| {
            matches!(shape, Shape::Path(path)
            if path.closed && path.points.len() == 3 && path.fill == success)
        };
        assert_eq!(added(&after, &triangle), 1);
        let id = study_id(&app.chart, "Painted");
        let (_, study) = (app.chart.indicators())
            .find(|(candidate, _)| *candidate == id)
            .unwrap();
        let colors: Vec<_> = (0..12).map(|bar| study.plot_color(0, bar)).collect();
        let expected: Vec<_> = (0..12).map(|bar| (bar % 2 == 0).then_some(up)).collect();
        assert_eq!(colors, expected);

        // A tick paints the forming bar as a full calculation does, and nothing where its colour
        // is missing.
        for (close, rising) in [(113.0, 7), (111.5, 6)] {
            app.chart.update(SeriesId::MAIN, bar(12, close));
            calculated(&mut app, &ctx);
            let shapes = painted(&mut app, &ctx);
            assert_eq!(added(&shapes, &filled(bars_color)), rising);
            assert_eq!(added(&shapes, &filled(shade)), 5);
            let bars = app.chart.bars(SeriesId::MAIN);
            let mut fresh = app.sample_study.scripts["Painted"].study();
            fresh.calculate(bars);
            while matches!(fresh.calculation(), Some(Calculation::Running(_))) {
                fresh.update(bars, bars.len());
            }
            let (_, study) = (app.chart.indicators())
                .find(|(candidate, _)| *candidate == id)
                .unwrap();
            for (line, bar) in (0..4).flat_map(|line| (0..bars.len()).map(move |bar| (line, bar))) {
                assert_eq!(
                    study.plot_color(line, bar),
                    fresh.plot_color(line, bar),
                    "{line} {bar}"
                );
            }
            assert_eq!(study.labels(), fresh.labels());
            assert_eq!(study.price_segments(), fresh.price_segments());
            assert_eq!(study.zones(), fresh.zones());
            assert_eq!(
                format!("{:?}", study.markers()),
                format!("{:?}", fresh.markers())
            );
        }
    }

    #[test]
    fn applying_a_script_keeps_a_feed_metric_shown_under_its_title() {
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        *app.chart = egui_charts::Chart::new(BarData::from_bars(minute_bars([100.0, 103.0])));
        // A feed's metric is registered, and saved, under its own key, not its display name.
        let metric = MetricSeries::new("open_interest", "Open interest", StudyFormat::Volume);
        let mut factory = IndicatorFactory::new();
        factory.register("Metric: open_interest", move || {
            Box::new(MetricStudy::new(metric.clone()))
        });
        let study = factory.create("Metric: open_interest").unwrap();
        app.chart.add_indicator(study);
        app.sample_study
            .editor
            .open_document("Open interest", LOOKBACK);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let keys: Vec<_> = (app.chart.indicators())
            .map(|(_, study)| study.registered_name().to_owned())
            .collect();
        for key in ["Metric: open_interest", "Open interest"] {
            assert!(keys.iter().any(|kept| kept == key), "{key} not in {keys:?}");
        }
    }

    #[test]
    fn reference_completion_inserts_names() {
        for theme in [
            egui_charts::theme::Theme::dark(),
            egui_charts::theme::Theme::light(),
        ] {
            let ctx = egui::Context::default();
            let mut app = editor_app(&ctx);
            app.theme = theme;
            app.chart.set_theme(&ctx, &app.theme);
            // Keep the initial document's click point inside the editor's viewport.
            app.sample_study
                .editor
                .open_document("Completion", LOOKBACK);
            render(&mut app, &ctx, Vec::new());
            for (prefix, label, detail, completed) in [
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
                let old = app.sample_study.editor.text().to_owned();
                edit(&mut app, &ctx, &old, prefix);
                assert_eq!(app.sample_study.editor.text(), prefix);
                let drawn = render(&mut app, &ctx, Vec::new());
                assert!(drawn.iter().any(|(text, _)| text == label), "{prefix}");
                assert!(
                    drawn.iter().any(|(text, _)| text.starts_with(detail)),
                    "{prefix}: {drawn:?}"
                );
                render(
                    &mut app,
                    &ctx,
                    vec![Event::Key {
                        key: Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
                assert_eq!(app.sample_study.editor.text(), completed);
            }
        }
    }

    #[test]
    fn editor_completes_at_the_caret_and_keeps_the_study_on_errors() {
        let ctx = egui::Context::default();
        let mut app = editor_app(&ctx);
        let bars = minute_bars([100.0, 103.0, 101.0]);
        let next = bars[2].time + chrono::TimeDelta::minutes(1);
        *app.chart = egui_charts::Chart::new(BarData::from_bars(bars));
        app.sample_study
            .editor
            .open_document("Close difference", LOOKBACK);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        let id = study_id(&app.chart, "Close difference");
        let applied = [None, Some(3.0), Some(-2.0)];
        assert_eq!(values(&app.chart, id), applied);

        // Completion offers the inputs of the called study at the caret, and Tab writes one.
        edit(
            &mut app,
            &ctx,
            LOOKBACK,
            "let strength = study(\"RSI\", per",
        );
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text == "period")
        );
        let tab = Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        render(&mut app, &ctx, vec![tab]);
        let completed = "let strength = study(\"RSI\", period";
        assert_eq!(app.sample_study.editor.text(), completed);

        // A failed check leaves the chart's study as it was and shows the error where it is.
        let unknown = "plot(\"x\", nope(close));";
        edit(&mut app, &ctx, completed, unknown);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text.contains("line 1, column 11"))
        );
        assert_eq!(underlined(&mut app, &ctx, unknown), ["nope"]);
        // The scripts below keep the applied script's input, as a saved study's inputs stay.
        let input = LOOKBACK.lines().next().unwrap();
        let mut text = unknown.to_owned();
        for (script, shown) in [
            (format!("{input}\nplot(\"x\", close[-1]);"), "on bar 0"),
            (
                format!("{input}\nloop {{}}\nplot(\"x\", close);"),
                "time limit of 500 ms for one bar reached",
            ),
        ] {
            edit(&mut app, &ctx, &text, &script);
            text = script.clone();
            click(&mut app, &ctx, "Apply");
            calculated(&mut app, &ctx);
            assert!(
                render(&mut app, &ctx, Vec::new())
                    .iter()
                    .any(|(drawn, _)| drawn.contains(shown)),
                "{script}"
            );
            assert_eq!(study_id(&app.chart, "Close difference"), id, "{script}");
            assert_eq!(values(&app.chart, id), applied, "{script}");
        }

        // An error of the applied script on a later bar is shown too.
        let late =
            format!("{input}\nplot(\"x\", if bar_index > 2 {{ close[-1] }} else {{ close }});");
        edit(&mut app, &ctx, &text, &late);
        click(&mut app, &ctx, "Apply");
        calculated(&mut app, &ctx);
        // Applied again, the script updates its study in place.
        assert_eq!(study_id(&app.chart, "Close difference"), id);
        app.chart
            .update(SeriesId::MAIN, Bar::from_value(next, 104.0));
        calculated(&mut app, &ctx);
        assert!(
            render(&mut app, &ctx, Vec::new())
                .iter()
                .any(|(text, _)| text.contains("on bar 3"))
        );

        // Examples opens a bundled script, drawn with its declarations coloured apart from names.
        let (title, example) = egui_charts_scripting::examples()[1];
        click(&mut app, &ctx, "Examples");
        click(&mut app, &ctx, title);
        assert_eq!(app.sample_study.editor.text(), example);
        let shapes = frame(&mut app, &ctx, Vec::new());
        let drawn = (shapes.iter())
            .find(|shape| shape.galley.text() == example)
            .expect("the example is drawn");
        let colour_at = |word: &str| {
            let at = example.find(word).unwrap();
            let mut sections = drawn.galley.job.sections.iter();
            sections
                .find(|section| {
                    (section.byte_range.start.0..section.byte_range.end.0).contains(&at)
                })
                .map(|section| section.format.color)
        };
        assert_ne!(colour_at("input fast"), colour_at("fast ="));
    }

    /// A strategy script's live run resumes after a restart with the text it started with, not
    /// with an edit saved since.
    #[test]
    fn editor_strategy_runs_resume_with_the_script_they_started_with() {
        let ctx = egui::Context::default();
        let at = "2026-10-27T19:29:50Z".parse().unwrap();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            at,
            true,
        );
        app.execute_search_command(&ctx, "sample-study");
        for _ in 0..4 {
            super::super::tests::finish_feed(&app.live);
            render(&mut app, &ctx, Vec::new());
        }
        assert!(!app.chart.bars(SeriesId::MAIN).is_empty());
        let script = "if close > close[1] && position() == 0.0 {\n    entry(\"Long\", \"long\", #{ qty: 1.0 });\n} else if close < close[1] && position() > 0.0 {\n    exit_order(\"Close\");\n}";
        app.sample_study.editor.open_document("Qty script", script);
        click(&mut app, &ctx, "Apply");
        click(&mut app, &ctx, "Add alert");
        // The modal places its controls from its second frame on.
        render(&mut app, &ctx, Vec::new());
        click(&mut app, &ctx, "Save alert");
        let edited = script.replace("qty: 1.0", "qty: 2.0");
        edit(&mut app, &ctx, script, &edited);
        click(&mut app, &ctx, "Apply");
        assert_eq!(app.sample_study.strategy_source("Qty script"), Some(edited));

        let mut saved = Memory::default();
        app.save(&mut saved);
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(&saved);
        let mut restored = DemoApp::new_at(&cc, at, true);
        for _ in 0..10_000 {
            if (restored.live_strategies.iter()).all(|live| live.run.report().is_some()) {
                break;
            }
            restored.advance_live_strategy_source(restored.live.now());
            restored.update_live_strategy();
        }
        let [live] = restored.live_strategies.as_slice() else {
            panic!("{} runs resumed", restored.live_strategies.len());
        };
        let report = live
            .run
            .report()
            .expect("the run computes its history again");
        assert!(!report.trades.is_empty(), "the history fills orders");
        assert!(
            report.trades.iter().all(|trade| trade.quantity == 1.0),
            "{:?}",
            report
                .trades
                .iter()
                .map(|trade| trade.quantity)
                .collect::<Vec<_>>()
        );
    }

    /// The premium sample is listed in the browser's own Premium section, with its badge, and
    /// clicking its row adds it to the chart.
    #[test]
    fn premium_sample_is_listed_in_its_own_section_and_added() {
        use egui_charts::ui::top_toolbar::TopToolbarAction;
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        app.handle_top_toolbar(&ctx, TopToolbarAction::OpenIndicators);
        for _ in 0..3 {
            render(&mut app, &ctx, Vec::new());
        }
        click(&mut app, &ctx, "Premium");
        let texts = render(&mut app, &ctx, Vec::new());
        for label in [super::PREMIUM_TITLE, "PREMIUM"] {
            assert!(texts.iter().any(|(text, _)| text == label), "{label}");
        }
        click(&mut app, &ctx, super::PREMIUM_TITLE);
        assert!(
            app.chart
                .indicators()
                .any(|(_, study)| study.name() == super::PREMIUM_TITLE)
        );
    }
}
