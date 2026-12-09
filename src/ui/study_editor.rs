//! Study editor panel: an editing surface for host-owned study source.
//!
//! The panel holds a document title and its text, tells whether the text changed since it was
//! opened or saved, lists the host's diagnostics and sends open, save and apply requests. The
//! host owns the language, the files and the study: it compiles the text, answers with
//! [`set_diagnostics`](StudyEditor::set_diagnostics) and
//! [`apply_result`](StudyEditor::apply_result), and the edits stay in the panel whatever it
//! answers. A host that knows its language can also colour the text, offer completions at the
//! cursor, list example documents and note facts after lines. Opening another document over
//! unsaved text, from the Examples menu or through [`request_open`](StudyEditor::request_open),
//! asks first whether to save it, discard it or keep editing. The panel needs no other part of
//! the library and can sit in any layout.

use crate::localization as l10n;
use crate::ui_kit::buttons::Button;
use crate::ui_kit::dialog::DialogFooter;
use crate::ui_kit::modal::Modal;
use crate::ui_kit::status_message::{MessageKind, status_message};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat, TextWrapping};
use egui::text_edit::{TextEditOutput, TextEditState};
use egui::{
    Align, Align2, AtomExt, Color32, Event, EventFilter, Frame, Galley, Id, Key, LayerId, Order,
    RichText, ScrollArea, Stroke, SurrenderFocusOn, TextBuffer, TextEdit, TextStyle, Ui, Visuals,
};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;
use std::sync::Arc;

/// Most completions the list shows.
const COMPLETIONS: usize = 12;
/// The width of the completion list.
const LIST_WIDTH: f32 = 420.0;

/// How serious a [`Diagnostic`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Severity {
    /// A hint.
    Info,
    /// The text works but may not do what was meant.
    Warning,
    /// The text cannot be applied.
    Error,
}

impl Severity {
    /// The colour the panel shows it in.
    fn color(self, visuals: &Visuals) -> Color32 {
        match self {
            Self::Error => visuals.error_fg_color,
            Self::Warning => visuals.warn_fg_color,
            Self::Info => visuals.weak_text_color(),
        }
    }
}

/// A host message about a span of the document.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Diagnostic {
    /// How serious it is.
    pub severity: Severity,
    /// What the host found.
    pub message: String,
    /// The byte range of the text it concerns, underlined in the text. A range past the text or
    /// inside a character is clamped to the text and to character boundaries.
    pub span: Range<usize>,
}

impl Diagnostic {
    /// A `severity` message about the bytes `span` of the document.
    pub fn new(severity: Severity, message: impl Into<String>, span: Range<usize>) -> Self {
        Self {
            severity,
            message: message.into(),
            span,
        }
    }
}

/// Colours for the text: byte ranges and their colours, for the current visuals. Ranges past the
/// text or inside a character are clamped; where two overlap, the one that starts first wins.
pub type Highlighter = Arc<dyn Fn(&str, &Visuals) -> Vec<(Range<usize>, Color32)> + Send + Sync>;

/// The completions for a text and the cursor's byte offset in it.
pub type Completer = Arc<dyn Fn(&str, usize) -> Vec<Completion> + Send + Sync>;

/// Byte ranges of a text with their colours.
type Colours = Vec<(Range<usize>, Color32)>;

/// One completion the panel offers at the cursor.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Completion {
    /// Shown in the list.
    pub label: String,
    /// Written at the cursor in place of the end of the text before it that begins `insert`.
    pub insert: String,
    /// Shown beside the label, such as a signature and a summary.
    pub detail: String,
}

impl Completion {
    /// A completion shown as `label` that writes `insert`, with `detail` beside it.
    pub fn new(
        label: impl Into<String>,
        insert: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            insert: insert.into(),
            detail: detail.into(),
        }
    }
}

/// What the user asked of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StudyEditorAction {
    /// Nothing was asked.
    None,
    /// The user wants to open another document: the host picks one and calls
    /// [`StudyEditor::open_document`]. Unsaved edits are still in the panel until it does. Open
    /// it with [`StudyEditor::request_open`] to ask before unsaved edits are replaced.
    Open,
    /// The user wants the document stored: the host saves it and calls
    /// [`StudyEditor::mark_saved`].
    Save {
        /// The document title.
        title: String,
        /// The document text.
        text: String,
    },
    /// The user wants the text applied as a study: the host compiles it and calls
    /// [`StudyEditor::apply_result`].
    Apply {
        /// The document title.
        title: String,
        /// The document text.
        text: String,
    },
}

/// The host's answer to an apply request.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Applied,
    Rejected(String),
}

/// The completion list while it is open.
struct Open {
    items: Vec<Completion>,
    selected: usize,
    /// The cursor's byte offset the items were asked for.
    cursor: usize,
}

/// A document waiting to replace the modified one until the user answers.
struct Replacing {
    title: String,
    text: String,
    /// The text sent to the host to save first, once the user chose to save it.
    saving: Option<String>,
}

/// The study editor panel.
#[derive(Default)]
pub struct StudyEditor {
    title: String,
    text: String,
    apply_only: bool,
    /// The text as last opened or saved, to tell whether it was modified.
    saved: String,
    diagnostics: Vec<Diagnostic>,
    status: Option<Status>,
    /// A span to select and scroll to in the next frame.
    reveal: Option<Range<usize>>,
    highlighter: Option<Highlighter>,
    completer: Option<Completer>,
    /// The titles and texts the Examples menu opens.
    examples: Vec<(String, String)>,
    /// Notes drawn after the rows containing their cursors, until the text changes.
    notes: Vec<(CCursor, String)>,
    /// The text and visuals the highlighter last ran for, with its ranges clamped and sorted.
    colours: Option<(String, Visuals, Colours)>,
    completion: Option<Open>,
    /// List keys pressed after a text or selection operation in the same frame, which act in the
    /// next frame on the list as it follows that operation.
    pending_completion_keys: Vec<Key>,
    /// Whether the title's edit state, with its cursor and undo history, was started afresh for
    /// the open document.
    title_state_ready: bool,
    /// Whether the text's edit state was started afresh for the open document.
    source_state_ready: bool,
    /// The document the user asked to open over modified text, until they answer.
    replacing: Option<Replacing>,
}

impl std::fmt::Debug for StudyEditor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StudyEditor")
            .field("title", &self.title)
            .field("text", &self.text)
            .field("saved", &self.saved)
            .field("diagnostics", &self.diagnostics)
            .field("status", &self.status)
            .field("replacing", &self.replacing.as_ref().map(|r| &r.title))
            .finish_non_exhaustive()
    }
}

impl StudyEditor {
    /// An empty, untitled document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Hides Open and Save for a host that applies studies without managing script documents.
    pub fn with_apply_only(mut self) -> Self {
        self.apply_only = true;
        self
    }

    /// Replaces the document, clearing diagnostics, line notes and status and the modified
    /// state. The title and the text start with fresh cursors and undo histories, so undo cannot
    /// bring back the previous document, even when the new one has the same text.
    pub fn open_document(&mut self, title: impl Into<String>, text: impl Into<String>) {
        self.title = title.into();
        self.text = text.into();
        self.saved = self.text.clone();
        self.diagnostics.clear();
        self.status = None;
        self.reveal = None;
        self.notes.clear();
        self.completion = None;
        self.title_state_ready = false;
        self.source_state_ready = false;
        self.replacing = None;
    }

    /// Opens `title` with `text` as [`open_document`](Self::open_document) does when the text is
    /// unmodified. Otherwise the panel first asks, in the next frame it is shown, whether to save
    /// the changes, discard them or keep editing, as it does for an entry of the Examples menu:
    /// Save changes sends [`StudyEditorAction::Save`] and opens the document once the host calls
    /// [`mark_saved`](Self::mark_saved) with the saved text; Discard changes opens it; Keep
    /// editing, Escape and the close button leave the title, the text, the cursor and the undo
    /// history as they were. An editor made [`with_apply_only`](Self::with_apply_only) offers
    /// Discard changes and Keep editing only.
    pub fn request_open(&mut self, title: impl Into<String>, text: impl Into<String>) {
        if self.is_modified() {
            self.replacing = Some(Replacing {
                title: title.into(),
                text: text.into(),
                saving: None,
            });
        } else {
            self.open_document(title, text);
        }
    }

    /// Opens the document `title` last opened or saved as `saved`, holding the unsaved `text`, as
    /// a host restores the editor after a restart: it is modified when the two texts differ. Like
    /// [`open_document`](Self::open_document) it clears diagnostics, notes and status and starts
    /// fresh cursors and undo histories.
    pub fn open_modified(
        &mut self,
        title: impl Into<String>,
        saved: impl Into<String>,
        text: impl Into<String>,
    ) {
        self.open_document(title, text);
        self.saved = saved.into();
    }

    /// The document title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The document text, with the user's edits.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the text differs from the text last opened or saved.
    pub fn is_modified(&self) -> bool {
        self.text != self.saved
    }

    /// The text as last opened or saved, which [`is_modified`](Self::is_modified) compares with.
    pub fn saved_text(&self) -> &str {
        &self.saved
    }

    /// Records that the host stored `text`, which clears the modified state if the user has not
    /// edited the document since the save request. A document waiting for that save, after Save
    /// changes in the question [`request_open`](Self::request_open) asks, opens then.
    pub fn mark_saved(&mut self, text: &str) {
        self.saved = text.to_owned();
        if self.text == text
            && let Some(replacing) = self
                .replacing
                .take_if(|r| r.saving.as_deref() == Some(text))
        {
            self.open_document(replacing.title, replacing.text);
        }
    }

    /// Replaces the diagnostics shown, most serious first as the host sends them.
    pub fn set_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) {
        self.diagnostics = diagnostics;
    }

    /// The diagnostics shown.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Records the host's answer to [`StudyEditorAction::Apply`]: `Ok` shows the text as applied,
    /// `Err` shows the reason. Neither changes the text.
    pub fn apply_result(&mut self, result: Result<(), String>) {
        self.status = Some(match result {
            Ok(()) => Status::Applied,
            Err(reason) => Status::Rejected(reason),
        });
    }

    /// Selects the byte `span` in the text and scrolls to it in the next frame.
    pub fn reveal(&mut self, span: Range<usize>) {
        self.reveal = Some(span);
    }

    /// Colour the text with `highlighter`, called again when the text or the theme changes.
    pub fn set_highlighter(&mut self, highlighter: Highlighter) {
        self.highlighter = Some(highlighter);
        self.colours = None;
    }

    /// Offer completions from `completer` while the user types a name or a quote: the list opens
    /// below the cursor's row, or above it in the lower half of the window, the arrow keys choose,
    /// Tab or Enter write the chosen completion and Escape closes the list. While it is closed
    /// these keys edit the text as before.
    ///
    /// ```
    /// use egui_charts::ui::study_editor::{Completer, Completion, StudyEditor};
    /// use std::sync::Arc;
    ///
    /// let mut editor = StudyEditor::new();
    /// editor.set_highlighter(Arc::new(|text: &str, visuals: &egui::Visuals| {
    ///     let plots = text.match_indices("plot");
    ///     plots.map(|(at, word)| (at..at + word.len(), visuals.hyperlink_color)).collect()
    /// }));
    /// // The names that begin with the word before the cursor, a byte offset in the text.
    /// let completer: Completer = Arc::new(|text: &str, cursor: usize| {
    ///     let word = text[..cursor].rsplit(|c: char| !c.is_alphanumeric()).next();
    ///     let word = word.filter(|word| !word.is_empty());
    ///     ["plot", "close"]
    ///         .into_iter()
    ///         .filter(|name| word.is_some_and(|word| name.starts_with(word)))
    ///         .map(|name| Completion::new(name, name, "A name of the language"))
    ///         .collect()
    /// });
    /// let found = completer("x = cl", 6);
    /// assert_eq!(found, [Completion::new("close", "close", "A name of the language")]);
    /// editor.set_completer(completer);
    /// ```
    pub fn set_completer(&mut self, completer: Completer) {
        self.completer = Some(completer);
    }

    /// Titles and texts that the Examples menu opens as new documents; none hides the menu.
    pub fn set_examples(&mut self, examples: Vec<(String, String)>) {
        self.examples = examples;
    }

    /// Short notes drawn after the text of one-based lines, such as a profiler's calls and time,
    /// until the text changes or another document opens. Lines end at line feeds; notes for the
    /// same line are drawn in order.
    pub fn set_line_notes(&mut self, notes: Vec<(usize, String)>) {
        let ends: Vec<_> = self
            .text
            .match_indices('\n')
            .map(|(at, _)| at)
            .chain([self.text.len()])
            .collect();
        self.notes = notes
            .into_iter()
            .filter_map(|(line, note)| {
                let byte = *ends.get(line.checked_sub(1)?)?;
                Some((CCursor::new(self.char_range(&(byte..byte)).start), note))
            })
            .collect();
    }

    /// Short notes drawn after the displayed rows containing byte offsets in the document,
    /// until the text changes or another document opens. Offsets are clamped to the text and its
    /// character boundaries; notes on the same row are drawn in order.
    pub fn set_source_notes(&mut self, notes: Vec<(usize, String)>) {
        self.notes = notes
            .into_iter()
            .map(|(byte, note)| {
                let cursor = CCursor {
                    prefer_next_row: true,
                    ..CCursor::new(self.char_range(&(byte..byte)).start)
                };
                (cursor, note)
            })
            .collect();
    }

    /// The span as character offsets, clamped to the text.
    fn char_range(&self, span: &Range<usize>) -> Range<usize> {
        let span = clamp(&self.text, span);
        let at = |byte: usize| self.text[..byte].chars().count();
        at(span.start)..at(span.end)
    }

    /// Shows the panel in `ui` and returns what the user asked of the host.
    pub fn show(&mut self, ui: &mut Ui) -> StudyEditorAction {
        let mut action = StudyEditorAction::None;
        let mut example = None;
        let weak = ui.visuals().weak_text_color();
        let title_editor = ui.make_persistent_id("study_editor_title");
        if !std::mem::replace(&mut self.title_state_ready, true) {
            TextEditState::default().store(ui.ctx(), title_editor);
        }
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new(l10n::text(ui.ctx(), "Title")).color(weak));
            let title = TextEdit::singleline(&mut self.title).id(title_editor);
            ui.add(title.desired_width(220.0)).labelled_by(label.id);
            if !self.apply_only && self.is_modified() {
                ui.label(RichText::new(l10n::text(ui.ctx(), "Unsaved changes")).color(weak));
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if Button::new("Apply").show(ui).clicked() {
                    action = StudyEditorAction::Apply {
                        title: self.title.clone(),
                        text: self.text.clone(),
                    };
                }
                if !self.apply_only {
                    if Button::new("Save").show(ui).clicked() {
                        action = StudyEditorAction::Save {
                            title: self.title.clone(),
                            text: self.text.clone(),
                        };
                    }
                    if Button::new("Open").show(ui).clicked() {
                        action = StudyEditorAction::Open;
                    }
                }
                if !self.examples.is_empty() {
                    ui.menu_button(l10n::text(ui.ctx(), "Examples"), |ui| {
                        for (title, text) in &self.examples {
                            if ui.button(title).clicked() {
                                example = Some((title.clone(), text.clone()));
                                ui.close();
                            }
                        }
                    });
                }
            });
        });
        if let Some((title, text)) = example {
            self.request_open(title, text);
        }
        if let Some(save) = self.ask_replacing(ui) {
            action = save;
        }
        match &self.status {
            Some(Status::Applied) => {
                status_message(ui, MessageKind::Success, &l10n::text(ui.ctx(), "Applied"));
            }
            Some(Status::Rejected(reason)) => {
                status_message(ui, MessageKind::Error, reason);
            }
            None => {}
        }
        let editor = ui.make_persistent_id("study_editor_text");
        if !std::mem::replace(&mut self.source_state_ready, true) {
            TextEditState::default().store(ui.ctx(), editor);
        }
        let list = editor.with("completion");
        let height = (ui.available_height() - self.diagnostics_height(ui)).max(80.0);
        let reveal = self.reveal.take().map(|span| self.char_range(&span));
        let inserted = self.completion_keys(ui, editor);
        ScrollArea::vertical()
            .id_salt("study_editor_scroll")
            .max_height(height)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let width =
                    (ui.available_width() - self.notes_width(ui)).max(ui.spacing().interact_size.x);
                let underlined = (self.diagnostics.iter())
                    .any(|diagnostic| !clamp(&self.text, &diagnostic.span).is_empty());
                let styled = self.highlighter.is_some() || underlined;
                let (highlighter, colours) = (&self.highlighter, &mut self.colours);
                let diagnostics = &self.diagnostics;
                let mut layouter = |ui: &Ui, text: &dyn TextBuffer, wrap_width: f32| {
                    let text = text.as_str();
                    if let Some(highlighter) = highlighter
                        && colours.as_ref().is_none_or(|(seen, visuals, _)| {
                            seen != text || visuals != ui.visuals()
                        })
                    {
                        let mut ranges = highlighter(text, ui.visuals());
                        for (range, _) in &mut ranges {
                            *range = clamp(text, range);
                        }
                        ranges.sort_by_key(|(range, _)| range.start);
                        *colours = Some((text.to_owned(), ui.visuals().clone(), ranges));
                    }
                    let colours = colours.as_ref().map_or(&[][..], |(.., ranges)| ranges);
                    let mut underlines: Vec<_> = (diagnostics.iter())
                        .map(|diagnostic| {
                            let color = diagnostic.severity.color(ui.visuals());
                            (clamp(text, &diagnostic.span), color, diagnostic.severity)
                        })
                        .collect();
                    underlines.sort_by_key(|(.., severity)| std::cmp::Reverse(*severity));
                    layout(ui, text, colours, &underlines, wrap_width)
                };
                let mut text_edit = TextEdit::multiline(&mut self.text)
                    .id(editor)
                    .hint_text(l10n::text(ui.ctx(), "Study source"))
                    .code_editor()
                    .desired_width(width)
                    .desired_rows(
                        (height / ui.text_style_height(&egui::TextStyle::Monospace)) as usize,
                    );
                let filter = text_edit.get_event_filter();
                if styled {
                    text_edit = text_edit.layouter(&mut layouter);
                }
                // A click on the list must not take the focus from the text first.
                let on_list = self.completion.is_some()
                    && (ui.ctx().pointer_interact_pos()).and_then(|pos| ui.ctx().layer_id_at(pos))
                        == Some(LayerId::new(Order::Foreground, list));
                let surrender = ui.options(|options| options.input_options.surrender_focus_on);
                if on_list {
                    ui.options_mut(|options| {
                        options.input_options.surrender_focus_on = SurrenderFocusOn::Never;
                    });
                }
                let mut output = text_edit.show(ui);
                if on_list {
                    ui.options_mut(|options| options.input_options.surrender_focus_on = surrender);
                }
                if let Some(range) = reveal {
                    let cursors =
                        CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end));
                    output.state.cursor.set_char_range(Some(cursors));
                    output.state.clone().store(ui.ctx(), editor);
                    ui.memory_mut(|memory| memory.request_focus(editor));
                    let at = output.galley.pos_from_cursor(CCursor::new(range.start));
                    ui.scroll_to_rect(
                        at.translate(output.galley_pos.to_vec2()),
                        Some(Align::Center),
                    );
                }
                let typed = output.response.changed();
                if typed || inserted {
                    self.notes.clear();
                }
                self.paint_notes(ui, &output, weak);
                self.follow_cursor(&output, typed);
                if self.completion.is_some() {
                    // Escape closes the list instead of taking the focus from the text.
                    let filter = EventFilter {
                        escape: true,
                        ..filter
                    };
                    ui.memory_mut(|memory| memory.set_focus_lock_filter(editor, filter));
                    self.show_completion(ui, &output, list, editor);
                }
            });
        let mut reveal = None;
        for diagnostic in &self.diagnostics {
            let color = diagnostic.severity.color(ui.visuals());
            let label = match diagnostic.severity {
                Severity::Error => "Error",
                Severity::Warning => "Warning",
                Severity::Info => "Info",
            };
            let line = ui.horizontal(|ui| {
                ui.label(RichText::new(l10n::text(ui.ctx(), label)).color(color));
                ui.add(
                    egui::Label::new(&diagnostic.message)
                        .sense(egui::Sense::click())
                        .truncate(),
                )
                .clicked()
            });
            if line.inner {
                reveal = Some(diagnostic.span.clone());
            }
        }
        if reveal.is_some() {
            self.reveal = reveal;
            ui.ctx().request_repaint();
        }
        action
    }

    /// Asks whether to save the modified text before the waiting document replaces it, and acts on
    /// the answer; the save request when the user chose to save first. The question ends when the
    /// text changes after a save request the host has not answered.
    fn ask_replacing(&mut self, ui: &Ui) -> Option<StudyEditorAction> {
        let replacing = self.replacing.as_ref()?;
        if let Some(sent) = &replacing.saving {
            if *sent != self.text {
                self.replacing = None;
            }
            return None;
        }
        let apply_only = self.apply_only;
        let mut open = true;
        let mut discard = false;
        let answer = Modal::new(
            ui.make_persistent_id("study_editor_replace"),
            "Unsaved changes",
        )
        .width(380.0)
        .show(ui.ctx(), &mut open, |ui| {
            if apply_only {
                let body = "Opening another document discards the changes to this one.";
                ui.label(l10n::text(ui.ctx(), body));
                let (discarded, kept) = DialogFooter::new("Discard changes")
                    .danger()
                    .secondary("Keep editing")
                    .show(ui);
                discard = discarded;
                (false, kept)
            } else {
                let body = "Save the changes to this document before opening another one?";
                ui.label(l10n::text(ui.ctx(), body));
                DialogFooter::new("Save changes")
                    .secondary("Keep editing")
                    .show_with_left(ui, |ui| {
                        discard = Button::new("Discard changes").ghost().show(ui).clicked();
                    })
            }
        })
        .map_or((false, false), |response| response.inner);
        if discard {
            let replacing = self.replacing.take()?;
            self.open_document(replacing.title, replacing.text);
        } else if answer.0 {
            let text = self.text.clone();
            self.replacing.as_mut()?.saving = Some(text.clone());
            return Some(StudyEditorAction::Save {
                title: self.title.clone(),
                text,
            });
        } else if answer.1 || !open {
            self.replacing = None;
        }
        None
    }

    /// Takes the keys of the open completion list before the text sees them, while the text has
    /// the focus, and acts on them; whether a completion was written. A key that follows a read or
    /// change of the text or selection acts in the next frame, on the list after that event.
    fn completion_keys(&mut self, ui: &mut Ui, editor: Id) -> bool {
        let mut keys = std::mem::take(&mut self.pending_completion_keys);
        if self.completion.is_some() && ui.memory(|memory| memory.has_focus(editor)) {
            ui.input_mut(|input| {
                let dragging = input.pointer.any_down();
                // Whether an earlier event of the frame may read or change the text or selection.
                let mut text_event = false;
                input.events.retain(|event| match event {
                    Event::Key {
                        key:
                            key @ (Key::ArrowDown | Key::ArrowUp | Key::Tab | Key::Enter | Key::Escape),
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.is_none() => {
                        if text_event {
                            self.pending_completion_keys.push(*key);
                        } else {
                            keys.push(*key);
                        }
                        false
                    }
                    Event::Text(_)
                    | Event::Paste(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::Ime(_)
                    | Event::MiddleClickPaste { .. }
                    | Event::AccessKitActionRequest(_)
                    | Event::PointerButton { .. }
                    | Event::Key { pressed: true, .. } => {
                        text_event = true;
                        true
                    }
                    Event::PointerMoved(_) => {
                        text_event |= dragging;
                        true
                    }
                    _ => true,
                });
            });
        }
        for key in keys {
            let Some(open) = &mut self.completion else {
                break;
            };
            match key {
                Key::ArrowDown => open.selected = (open.selected + 1).min(open.items.len() - 1),
                Key::ArrowUp => open.selected = open.selected.saturating_sub(1),
                Key::Escape => self.completion = None,
                _ => {
                    let (insert, cursor) = (open.items[open.selected].insert.clone(), open.cursor);
                    self.completion = None;
                    self.insert(ui, editor, &insert, cursor);
                    return true;
                }
            }
        }
        false
    }

    /// Writes `insert` at byte `cursor` in place of the end of the text before it that begins
    /// `insert`, so a name typed in part is completed, and puts the cursor after it.
    fn insert(&mut self, ui: &Ui, editor: Id, insert: &str, cursor: usize) {
        let cursor = clamp(&self.text, &(cursor..cursor)).start;
        let before = &self.text[..cursor];
        let start = (0..=cursor)
            .filter(|&at| before.is_char_boundary(at))
            .find(|&at| insert.starts_with(&before[at..]))
            .unwrap_or(cursor);
        self.text.replace_range(start..cursor, insert);
        let end = CCursor::new(self.text[..start + insert.len()].chars().count());
        let mut state = TextEditState::load(ui.ctx(), editor).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(end)));
        state.store(ui.ctx(), editor);
        self.notes.clear();
        ui.ctx().request_repaint();
    }

    /// Opens, refreshes or closes the completion list after the text edit ran: typing a name or a
    /// quote asks the completer, as does any edit while the list is open; moving the cursor
    /// otherwise or leaving the text closes it.
    fn follow_cursor(&mut self, output: &TextEditOutput, typed: bool) {
        let cursor = output.cursor_range.map(|range| {
            let index = range.primary.index.0;
            (self.text.char_indices().nth(index)).map_or(self.text.len(), |(at, _)| at)
        });
        let Some(cursor) = cursor.filter(|_| output.response.has_focus()) else {
            self.completion = None;
            return;
        };
        if !typed {
            if self
                .completion
                .as_ref()
                .is_some_and(|open| open.cursor != cursor)
            {
                self.completion = None;
            }
            return;
        }
        let word = (self.text[..cursor].chars().next_back())
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"');
        if let Some(completer) = &self.completer
            && (word || self.completion.is_some())
        {
            let mut items = completer(&self.text, cursor);
            items.truncate(COMPLETIONS);
            self.completion = (!items.is_empty()).then_some(Open {
                items,
                selected: 0,
                cursor,
            });
        }
    }

    /// The completion list on the side of the cursor's row with more room, so that it never
    /// covers the row; a clicked row is written at the cursor.
    fn show_completion(&mut self, ui: &Ui, output: &TextEditOutput, list: Id, editor: Id) {
        let Some(open) = &self.completion else {
            return;
        };
        let cursor = CCursor::new(self.text[..open.cursor].chars().count());
        let row = (output.galley.pos_from_cursor(cursor)).translate(output.galley_pos.to_vec2());
        let (pivot, at) = if row.center().y > ui.ctx().content_rect().center().y {
            (Align2::LEFT_BOTTOM, row.left_top())
        } else {
            (Align2::LEFT_TOP, row.left_bottom())
        };
        let font = TextStyle::Monospace.resolve(ui.style());
        let mut clicked = None;
        egui::Area::new(list)
            .order(Order::Foreground)
            .pivot(pivot)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(LIST_WIDTH);
                    for (at, item) in open.items.iter().enumerate() {
                        let label = RichText::new(&item.label).font(font.clone());
                        let detail = RichText::new(&item.detail).weak().atom_shrink(true);
                        let button = egui::Button::selectable(at == open.selected, (label, detail))
                            .truncate()
                            .min_size(egui::vec2(ui.available_width(), 0.0));
                        if ui.add(button).clicked() {
                            clicked = Some(at);
                        }
                    }
                });
            });
        if let Some(at) = clicked
            && let Some(open) = self.completion.take()
        {
            self.insert(ui, editor, &open.items[at].insert, open.cursor);
        }
    }

    /// Room for all notes that can share a displayed row after wrapping.
    fn notes_width(&self, ui: &Ui) -> f32 {
        if self.notes.is_empty() {
            return 0.0;
        }
        let font = TextStyle::Monospace.resolve(ui.style());
        let color = ui.visuals().weak_text_color();
        let space = ui.fonts_mut(|fonts| fonts.glyph_width(&font, ' '));
        let source = ui
            .painter()
            .layout_no_wrap(self.text.clone(), font.clone(), color);
        let mut widths = vec![0.0; source.rows.len()];
        for (cursor, note) in &self.notes {
            let row = source.layout_from_cursor(*cursor).row;
            let note = ui
                .painter()
                .layout_no_wrap(note.clone(), font.clone(), color);
            widths[row] += space + note.size().x;
        }
        widths.into_iter().fold(0.0, f32::max)
    }

    /// Paints each note after the text of the row containing its source position.
    fn paint_notes(&self, ui: &Ui, output: &TextEditOutput, color: Color32) {
        if self.notes.is_empty() {
            return;
        }
        let font = TextStyle::Monospace.resolve(ui.style());
        let space = ui.fonts_mut(|fonts| fonts.glyph_width(&font, ' '));
        let mut ends: Vec<_> = output
            .galley
            .rows
            .iter()
            .map(|row| {
                row.rect().right_top() + output.galley_pos.to_vec2() + egui::vec2(space, 0.0)
            })
            .collect();
        for (cursor, note) in &self.notes {
            let row = output.galley.layout_from_cursor(*cursor).row;
            let Some(at) = ends.get_mut(row) else {
                continue;
            };
            let rect = ui
                .painter()
                .text(*at, Align2::LEFT_TOP, note, font.clone(), color);
            at.x = rect.right() + space;
        }
    }

    /// Room kept below the text for the diagnostics list.
    fn diagnostics_height(&self, ui: &Ui) -> f32 {
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        row * self.diagnostics.len().min(6) as f32
    }
}

/// `span` clamped to `text` and to its character boundaries.
fn clamp(text: &str, span: &Range<usize>) -> Range<usize> {
    let at = |byte: usize| {
        let mut byte = byte.min(text.len());
        while !text.is_char_boundary(byte) {
            byte -= 1;
        }
        byte
    };
    at(span.start)..at(span.end.max(span.start))
}

/// `text` laid out as the text edit lays it out, in the colours of `colours` where they cover it
/// and underlined in the colour of the first of `underlines` that covers it.
fn layout(
    ui: &Ui,
    text: &str,
    colours: &[(Range<usize>, Color32)],
    underlines: &[(Range<usize>, Color32, Severity)],
    wrap_width: f32,
) -> Arc<Galley> {
    let visuals = ui.visuals();
    let base =
        (visuals.override_text_color).unwrap_or_else(|| visuals.widgets.inactive.text_color());
    let font = TextStyle::Monospace.resolve(ui.style());
    let line_height =
        ui.fonts_mut(|fonts| fonts.row_height(&font)) + ui.spacing().extra_text_line_spacing;
    let format = |color, underline| TextFormat {
        font_id: font.clone(),
        color,
        underline,
        line_height: Some(line_height),
        ..Default::default()
    };
    let mut cuts: Vec<_> = (colours.iter().map(|(range, _)| range))
        .chain(underlines.iter().map(|(range, ..)| range))
        .flat_map(|range| [range.start, range.end])
        .chain([0, text.len()])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        keep_trailing_whitespace: true,
        ..Default::default()
    };
    let colour_of = first_covering(&cuts, colours, |(range, _)| range);
    let underline_of = first_covering(&cuts, underlines, |(range, ..)| range);
    for ((piece, colour), underline) in cuts.windows(2).zip(colour_of).zip(underline_of) {
        let color = colour.map_or(base, |i| colours[i].1);
        let underline = underline.map_or(Stroke::NONE, |i| Stroke::new(1.0, underlines[i].1));
        job.append(&text[piece[0]..piece[1]], 0.0, format(color, underline));
    }
    if job.sections.is_empty() {
        job.append("", 0.0, format(base, Stroke::NONE));
    }
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

/// For each piece between two consecutive sorted `cuts`, the index of the first of `ranges` that
/// covers it, found in one sweep since the layout runs every frame the editor shows.
fn first_covering<T>(
    cuts: &[usize],
    ranges: &[T],
    range: impl Fn(&T) -> &Range<usize>,
) -> Vec<Option<usize>> {
    let mut order: Vec<_> = (0..ranges.len()).collect();
    order.sort_by_key(|&i| range(&ranges[i]).start);
    let mut next = order.into_iter().peekable();
    // The ranges begun so far, first index on top; one that ends before a piece covers no later one.
    let mut begun = BinaryHeap::new();
    let pieces = cuts.windows(2);
    pieces
        .map(|piece| {
            while let Some(i) = next.next_if(|&i| range(&ranges[i]).start <= piece[0]) {
                begun.push(Reverse(i));
            }
            while let Some(&Reverse(i)) = begun.peek()
                && range(&ranges[i]).end < piece[1]
            {
                begun.pop();
            }
            begun.peek().map(|&Reverse(i)| i)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_apply_keeps_the_edits_and_a_save_clears_the_modified_state() {
        let mut editor = StudyEditor::new();
        editor.open_document("RSI cross", "plot(rsi)");
        assert!(!editor.is_modified());
        editor.text.push_str("\nplot(sma)");
        assert!(editor.is_modified());
        editor.apply_result(Err("line 2: unknown name".into()));
        assert_eq!(editor.text(), "plot(rsi)\nplot(sma)");
        assert!(editor.is_modified());
        let saved = editor.text().to_owned();
        editor.mark_saved(&saved);
        assert!(!editor.is_modified());
    }

    #[test]
    fn spans_are_clamped_to_characters_of_the_text() {
        let mut editor = StudyEditor::new();
        editor.open_document("t", "aé=1");
        // Bytes: a=0, é=1..3, '='=3, '1'=4.
        assert_eq!(editor.char_range(&(1..3)), 1..2);
        assert_eq!(editor.char_range(&(2..99)), 1..4);
    }

    /// A harness showing `editor` in a 600 by 400 point window.
    fn harness(editor: StudyEditor) -> egui_kittest::Harness<'static, StudyEditor> {
        egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui_state(
                |ui, editor: &mut StudyEditor| {
                    editor.show(ui);
                },
                editor,
            )
    }

    /// The text shapes of the last frame.
    fn texts(output: &egui::FullOutput) -> Vec<&egui::epaint::TextShape> {
        let shapes = output.shapes.iter();
        shapes
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// The rows of the open completion list, each drawing its detail `listed`.
    fn list_rows(h: &egui_kittest::Harness<'_, StudyEditor>) -> usize {
        let shapes = texts(h.output());
        (shapes.iter())
            .filter(|shape| shape.galley.text() == "listed")
            .count()
    }

    #[test]
    fn hooks_colour_underline_and_annotate_the_text() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut editor = StudyEditor::new();
        editor.open_document("t", "plot(x)\nbad");
        editor.set_highlighter(Arc::new(|_: &str, _: &Visuals| vec![(0..4, Color32::RED)]));
        editor.set_diagnostics(vec![Diagnostic::new(Severity::Error, "unknown", 8..11)]);
        editor.set_line_notes(vec![(1, "3 calls".into()), (9, "gone".into())]);
        let mut h = harness(editor);
        h.run();
        let error = h.ctx.global_style().visuals.error_fg_color;
        let shapes = texts(h.output());
        let text = (shapes.iter())
            .find(|shape| shape.galley.text() == "plot(x)\nbad")
            .expect("the document is drawn");
        let sections = (text.galley.job.sections.iter()).map(|section| {
            let bytes = section.byte_range.start.0..section.byte_range.end.0;
            (bytes, &section.format)
        });
        let sections: Vec<_> = sections.collect();
        assert!(
            (sections.iter())
                .any(|(bytes, format)| *bytes == (0..4) && format.color == Color32::RED)
        );
        let underlined: Vec<_> = (sections.iter())
            .filter(|(_, format)| format.underline != Stroke::NONE)
            .map(|(bytes, format)| (bytes.clone(), format.underline.color))
            .collect();
        assert_eq!(underlined, [(8..11, error)]);
        let notes: Vec<_> = (shapes.iter())
            .filter(|shape| shape.galley.text() == "3 calls")
            .collect();
        assert_eq!(notes.len(), 1);
        let first_row = text.galley.rows[0].rect().translate(text.pos.to_vec2());
        assert!(first_row.y_range().contains(notes[0].pos.y));
        assert!(!shapes.iter().any(|shape| shape.galley.text() == "gone"));

        h.get_by_role(Role::MultilineTextInput).focus();
        h.run();
        h.get_by_role(Role::MultilineTextInput).type_text("z");
        h.run();
        let shapes = texts(h.output());
        assert!(
            shapes
                .iter()
                .any(|shape| shape.galley.text() == "plot(x)\nbadz")
        );
        assert!(!shapes.iter().any(|shape| shape.galley.text() == "3 calls"));
    }

    #[test]
    fn completion_opens_moves_inserts_and_closes_with_keys() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut editor = StudyEditor::new();
        editor.set_completer(Arc::new(|text: &str, cursor: usize| {
            let before = &text[..cursor];
            let names: &[&str] = if before.ends_with("pl") {
                &["plot", "plots"]
            } else if before.ends_with("study(\"RSI Di") {
                &["RSI Divergence Indicator"]
            } else {
                &[]
            };
            let names = names.iter();
            names
                .map(|name| Completion::new(*name, *name, "listed"))
                .collect()
        }));
        let mut h = harness(editor);
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run();
        let type_text = |h: &mut egui_kittest::Harness<'_, StudyEditor>, text: &str| {
            h.event(Event::Text(text.into()));
            h.run();
        };
        let press = |h: &mut egui_kittest::Harness<'_, StudyEditor>, keys: &[Key]| {
            for key in keys {
                h.key_press(*key);
            }
            h.run();
        };

        type_text(&mut h, "pl");
        assert_eq!(list_rows(&h), 2);
        press(&mut h, &[Key::ArrowDown, Key::Tab]);
        assert_eq!((h.state().text(), list_rows(&h)), ("plots", 0));
        type_text(&mut h, " pl");
        assert_eq!(list_rows(&h), 2);
        press(&mut h, &[Key::ArrowDown, Key::ArrowUp, Key::Enter]);
        assert_eq!((h.state().text(), list_rows(&h)), ("plots plot", 0));
        // Escape closes the list and keeps the focus, and the keys edit the text again.
        type_text(&mut h, " pl");
        press(&mut h, &[Key::Escape]);
        assert_eq!((h.state().text(), list_rows(&h)), ("plots plot pl", 0));
        press(&mut h, &[Key::Enter]);
        assert_eq!(h.state().text(), "plots plot pl\n");
        type_text(&mut h, "pl");
        assert_eq!(list_rows(&h), 2);
        press(&mut h, &[Key::ArrowLeft]);
        assert_eq!((h.state().text(), list_rows(&h)), ("plots plot pl\npl", 0));
        // A name with spaces replaces what was typed of it, not only the last word.
        h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
        type_text(&mut h, "study(\"RSI Di");
        assert_eq!(list_rows(&h), 1);
        press(&mut h, &[Key::Enter]);
        assert_eq!(h.state().text(), "study(\"RSI Divergence Indicator");
    }

    #[test]
    fn completion_waits_for_earlier_text_in_the_frame() {
        use egui::Key::{ArrowDown, Backspace, Enter, Tab};
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let text = |typed: &str| Event::Text(typed.into());
        let paste = |pasted: &str| Event::Paste(pasted.into());
        // The text typed first, the events of one frame, the text they leave and any copy.
        let rows = [
            ("é = cl", vec![text("o"), key(Tab)], "é = close", None),
            ("cl", vec![paste("o"), key(Enter)], "close", None),
            ("clo", vec![key(Backspace), key(Tab)], "close", None),
            (
                "cl",
                vec![text("o"), key(ArrowDown), key(Tab)],
                "clock",
                None,
            ),
            // A key pressed before the edit still acts before it.
            ("cl", vec![key(Tab), text("o")], "closeo", None),
            // A key that waited writes nothing once the edit has closed the list.
            ("cl", vec![text("x"), key(Tab)], "clx", None),
            ("cl", vec![Event::Copy], "cl", Some("cl")),
            ("cl", vec![Event::Copy, key(Tab)], "close", Some("cl")),
        ];
        for (row, (typed, events, done, copied)) in rows.into_iter().enumerate() {
            let mut editor = StudyEditor::new();
            editor.set_completer(Arc::new(|text: &str, cursor: usize| {
                let word = text[..cursor].rsplit(|c: char| !c.is_alphanumeric()).next();
                let word = word.filter(|word| !word.is_empty());
                ["close", "clock"]
                    .into_iter()
                    .filter(|name| word.is_some_and(|word| name.starts_with(word)))
                    .map(|name| Completion::new(name, name, "listed"))
                    .collect()
            }));
            let mut h = harness(editor);
            h.get_by_role(Role::MultilineTextInput).focus();
            h.run();
            h.event(text(typed));
            h.run();
            assert_eq!(list_rows(&h), 2, "row {row}");
            if copied.is_some() {
                // Select in an earlier frame so only Copy can make the list key wait.
                h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
                h.run();
                assert_eq!(list_rows(&h), 2, "row {row}");
            }
            // Every event in one frame: the harness gives each queued event a frame of its own.
            h.input_mut().events.extend(events);
            h.step();
            let copies: Vec<_> = h
                .output()
                .platform_output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(copies, copied.into_iter().collect::<Vec<_>>(), "row {row}");
            h.run();
            assert_eq!(h.state().text(), done, "row {row}");
        }
    }

    #[test]
    fn opening_a_document_clears_its_fields_undo_and_redo() {
        use egui::Modifiers;
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        // How the second document replaces the first.
        #[derive(Clone, Copy, Debug)]
        enum Open {
            Host(&'static str, &'static str),
            Example,
            NewEditor,
        }
        let (undo, redo) = (Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT);
        let press_z = |h: &mut egui_kittest::Harness<'_, StudyEditor>, modifiers| {
            h.key_press_modifiers(modifiers, Key::Z);
            h.run();
        };
        let rows = [
            (Role::MultilineTextInput, Open::Host("two", "second")),
            (Role::TextInput, Open::Host("two", "second")),
            // Opening the text the editor already holds still starts a new document.
            (Role::MultilineTextInput, Open::Host("one", "first-edit")),
            // The menu opens its document after the title is drawn.
            (Role::TextInput, Open::Example),
            // A new editor shown in place of the old one.
            (Role::MultilineTextInput, Open::NewEditor),
        ];
        for (role, open) in rows {
            let in_title = role == Role::TextInput;
            let field = |h: &egui_kittest::Harness<'_, StudyEditor>| {
                let (title, text) = (h.state().title(), h.state().text());
                (if in_title { title } else { text }).to_owned()
            };
            let mut editor = StudyEditor::new();
            editor.set_examples(vec![("two".into(), "second".into())]);
            editor.open_document("one", "first");
            let mut h = harness(editor);
            h.get_by_role(role).focus();
            h.run();
            h.get_by_role(role).type_text("-edit");
            h.run();
            let edited = if in_title { "one-edit" } else { "first-edit" };
            assert_eq!(field(&h), edited, "{open:?}");
            let document = match open {
                Open::Host(title, text) => {
                    h.state_mut().open_document(title, text);
                    (title, text)
                }
                Open::Example => {
                    h.get_by_label("Examples").click();
                    h.run();
                    h.get_by_label("two").click();
                    ("two", "second")
                }
                Open::NewEditor => {
                    *h.state_mut() = StudyEditor::new();
                    ("", "")
                }
            };
            h.run();
            h.get_by_role(role).focus();
            h.run();
            for modifiers in [undo, redo] {
                press_z(&mut h, modifiers);
                let editor = h.state();
                let shown = (editor.title(), editor.text(), editor.is_modified());
                assert_eq!(shown, (document.0, document.1, false), "{role:?} {open:?}");
            }
            // The new document keeps its own history.
            let opened = if in_title { document.0 } else { document.1 };
            h.get_by_role(role).type_text("X");
            h.run();
            assert_eq!(field(&h), format!("{opened}X"), "{open:?}");
            press_z(&mut h, undo);
            assert_eq!(field(&h), opened, "{open:?}");
            press_z(&mut h, redo);
            assert_eq!(field(&h), format!("{opened}X"), "{open:?}");
        }
    }

    #[test]
    fn replacing_modified_text_asks_first() {
        use egui::Modifiers;
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        type State = (StudyEditor, Vec<StudyEditorAction>);
        // How the other document is asked for, and how the question is answered.
        #[derive(Clone, Copy, Debug)]
        enum Ask {
            Examples,
            Request,
        }
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Answer {
            KeepEditing,
            Escape,
            Discard,
            Save,
        }
        let kept = ("one", "first-edit", true);
        let opened = ("two", "second", false);
        let rows = [
            (Ask::Examples, false, Answer::KeepEditing, kept),
            (Ask::Request, false, Answer::Escape, kept),
            (Ask::Examples, false, Answer::Discard, opened),
            (Ask::Request, false, Answer::Save, kept),
            (Ask::Examples, true, Answer::Discard, opened),
        ];
        for (ask, apply_only, answer, expected) in rows {
            let row = format!("{ask:?} {apply_only} {answer:?}");
            let mut editor = StudyEditor::new();
            if apply_only {
                editor = editor.with_apply_only();
            }
            editor.set_examples(vec![("two".into(), "second".into())]);
            editor.open_document("one", "first");
            let mut h = egui_kittest::Harness::builder()
                .allow_missing_glyphs()
                .with_size(egui::vec2(600.0, 400.0))
                .build_ui_state(
                    |ui, (editor, actions): &mut State| {
                        let action = editor.show(ui);
                        if action != StudyEditorAction::None {
                            actions.push(action);
                        }
                    },
                    (editor, Vec::new()),
                );
            h.get_by_role(Role::MultilineTextInput).focus();
            h.run();
            h.get_by_role(Role::MultilineTextInput).type_text("-edit");
            h.run();
            match ask {
                Ask::Examples => {
                    h.get_by_label("Examples").click();
                    h.run();
                    h.get_by_label("two").click();
                }
                Ask::Request => h.state_mut().0.request_open("two", "second"),
            }
            h.run();
            let dialog = h.query_by_role_and_label(Role::Dialog, "Unsaved changes");
            assert!(dialog.is_some(), "{row}");
            assert_eq!(
                h.query_by_label("Save changes").is_some(),
                !apply_only,
                "{row}"
            );
            match answer {
                Answer::KeepEditing => h.get_by_label("Keep editing").click(),
                Answer::Escape => h.key_press(Key::Escape),
                Answer::Discard => h.get_by_label("Discard changes").click(),
                Answer::Save => h.get_by_label("Save changes").click(),
            }
            h.run();
            let (editor, actions) = h.state();
            let shown = (editor.title(), editor.text(), editor.is_modified());
            assert_eq!(shown, expected, "{row}");
            assert!(h.query_by_label("Keep editing").is_none(), "{row}");
            if answer == Answer::Save {
                let save = StudyEditorAction::Save {
                    title: "one".into(),
                    text: "first-edit".into(),
                };
                assert_eq!(actions, &[save], "{row}");
                h.state_mut().0.mark_saved("first-edit");
                let editor = &h.state().0;
                let shown = (editor.title(), editor.text(), editor.is_modified());
                assert_eq!(shown, opened, "{row}");
            } else if expected == kept {
                // The text keeps its undo history.
                h.get_by_role(Role::MultilineTextInput).focus();
                h.run();
                for (modifiers, text) in [
                    (Modifiers::COMMAND, "first"),
                    (Modifiers::COMMAND | Modifiers::SHIFT, "first-edit"),
                ] {
                    h.key_press_modifiers(modifiers, Key::Z);
                    h.run();
                    assert_eq!(h.state().0.text(), text, "{row}");
                }
            }
        }
    }
}
