//! The names a script can use, for documentation and completion. The crate's names come from the
//! tables the engine registers and the compile check reads, and a registry's studies are read as a
//! `study` call resolves them, so what the reference lists is what a script compiles with.

use crate::rhai::engine::{self, Group, HELPERS};
use crate::rhai::syntax::{self, Collector, DECLARATIONS, KINDS, NA, PRICES, Token};
use crate::runtime::bindings;
use crate::runtime::series::SeriesRef;
use crate::tokens::KEYWORDS;
use ::rhai::Engine;
use egui_charts::studies::{
    Indicator, IndicatorFactory, InputKind, InputValue, StudyInput, StudySource,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex};

/// Declarations, input kinds, series, crate helpers, language keywords and callable registry
/// studies, with their options, inputs and outputs. Rhai standard functions are not yet listed.
/// [`Self::complete`] also offers the names declared before the cursor in a document.
#[derive(Clone, Debug)]
pub struct Reference {
    entries: Vec<ReferenceEntry>,
}

/// One name a script can use.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ReferenceEntry {
    /// The name: a keyword, input kind, series, helper, local binding, registry name, input id,
    /// output title or declaration option. In a completion inside a string, the name as that
    /// string writes it.
    pub name: String,
    /// What the name is.
    pub kind: EntryKind,
    /// Its heading: a helper group, study category, "Language" for keywords, "Local" for
    /// document names or the call name for declaration options; empty otherwise.
    pub group: String,
    /// How a script writes it, such as `sma(x, n)`, `study("RSI")`, `period = 14` or
    /// `output = "RSI"`.
    pub signature: String,
    /// What it is or gives.
    pub summary: String,
    /// For a study, its inputs and then its outputs; for a declaration, its named options.
    pub items: Vec<ReferenceEntry>,
}

/// What a [`ReferenceEntry`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryKind {
    /// `display`, `input`, `state`, `series`, `bars`, `plot`, `fill` or `study`.
    Declaration,
    /// A kind of `input`, such as `length`.
    InputKind,
    /// A price series such as `close`, `time`, `bar_index` or a declared series.
    Series,
    /// A helper such as `sma`, or the missing value `na`.
    Helper,
    /// A study of the registry.
    Study,
    /// An input of a study, given as `ID = EXPR` in its call.
    Input,
    /// An output of a study, read with `output = TITLE`.
    Output,
    /// A language keyword, such as `let`, `if` or `fn`.
    Keyword,
    /// A name introduced by an `input` declaration before the cursor.
    LocalInput,
    /// A persistent name introduced by a `state` declaration before the cursor.
    State,
    /// A history name introduced by a `bars` declaration before the cursor.
    History,
    /// A local variable, constant or function parameter before the cursor.
    Variable,
    /// A named function declared before the cursor.
    Function,
    /// A named option of a declaration call, such as `color` in `plot`.
    Argument,
}

impl EntryKind {
    /// The name the JSON form gives the kind.
    fn key(self) -> &'static str {
        match self {
            Self::Declaration => "declaration",
            Self::InputKind => "input_kind",
            Self::Series => "series",
            Self::Helper => "helper",
            Self::Study => "study",
            Self::Input => "input",
            Self::Output => "output",
            Self::Keyword => "keyword",
            Self::LocalInput => "local_input",
            Self::State => "state",
            Self::History => "history",
            Self::Variable => "variable",
            Self::Function => "function",
            Self::Argument => "argument",
        }
    }
}

impl ReferenceEntry {
    fn new(
        name: &str,
        kind: EntryKind,
        group: &str,
        signature: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            group: group.to_owned(),
            signature: signature.into(),
            summary: summary.into(),
            items: Vec::new(),
        }
    }
}

impl Reference {
    /// The reference for scripts compiled against `factory`: its studies as
    /// [`Script::compile`](crate::Script::compile) resolves them, at the defaults they declare,
    /// without those a script can never call.
    pub fn new(factory: &IndicatorFactory) -> Self {
        let mut entries: Vec<_> = DECLARATIONS
            .iter()
            .map(|declaration| {
                let summary = (declaration.summary)();
                let kind = EntryKind::Declaration;
                let mut entry =
                    ReferenceEntry::new(declaration.name, kind, "", declaration.signature, summary);
                if matches!(declaration.name, "plot" | "fill" | "display") {
                    let (_, arguments) = declaration.signature.split_once('(').unwrap();
                    entry.items = arguments
                        .trim_end_matches(')')
                        .split(',')
                        .filter_map(|argument| {
                            let signature = argument.trim();
                            let (name, _) = signature.split_once(" = ")?;
                            Some(ReferenceEntry::new(
                                name,
                                EntryKind::Argument,
                                declaration.name,
                                signature,
                                format!("Named option of {}. {}", declaration.name, entry.summary),
                            ))
                        })
                        .collect();
                }
                entry
            })
            .collect();
        entries.extend(KINDS.iter().map(|(name, _, signature, summary)| {
            ReferenceEntry::new(name, EntryKind::InputKind, "", *signature, *summary)
        }));
        entries.extend(PRICES.iter().map(|(name, _, summary)| {
            ReferenceEntry::new(name, EntryKind::Series, "", *name, *summary)
        }));
        let missing = Group::Missing.title();
        entries.push(ReferenceEntry::new(
            NA.0,
            EntryKind::Helper,
            missing,
            NA.0,
            NA.1,
        ));
        entries.extend(HELPERS.iter().map(|helper| {
            let group = helper.group.title();
            ReferenceEntry::new(
                helper.name,
                EntryKind::Helper,
                group,
                helper.signature,
                helper.summary,
            )
        }));
        entries.extend(KEYWORDS.iter().map(|(name, summary)| {
            ReferenceEntry::new(name, EntryKind::Keyword, "Language", *name, *summary)
        }));
        // The parser of a script's first pass, which decides the ids a call writes bare.
        let mut parser = engine::engine();
        syntax::register(&mut parser, &Arc::new(Mutex::new(Collector::new(None))));
        let mut names = factory.list();
        names.sort();
        entries.extend(
            names
                .iter()
                .filter_map(|name| study(factory, name, &parser)),
        );
        Self { entries }
    }

    /// The entries: declarations, input kinds, series, helpers and keywords in document order,
    /// then the studies by name. Document-local completion names are not stored here.
    pub fn entries(&self) -> &[ReferenceEntry] {
        &self.entries
    }

    /// The reference as one Markdown document.
    pub fn to_markdown(&self) -> String {
        let mut blocks = vec![
            "# Script reference".to_owned(),
            "The names a script can use, generated from this crate's tables and from the studies \
             of the registry the reference was built for. The crate's guide describes the language."
                .to_owned(),
        ];
        let studies = self
            .entries
            .iter()
            .position(|entry| entry.kind == EntryKind::Study);
        let (names, studies) = self.entries.split_at(studies.unwrap_or(self.entries.len()));
        let mut section = None;
        for chunk in names.chunk_by(|a, b| a.kind == b.kind && a.group == b.group) {
            let kind = chunk[0].kind;
            if section != Some(kind) {
                let title = match kind {
                    EntryKind::Declaration => "Declarations",
                    EntryKind::InputKind => "Input kinds",
                    EntryKind::Series => "Series",
                    EntryKind::Keyword => "Keywords",
                    _ => "Helpers",
                };
                blocks.push(format!("## {title}"));
                section = Some(kind);
            }
            if !chunk[0].group.is_empty() {
                blocks.push(format!("### {}", prose(&chunk[0].group)));
            }
            if kind == EntryKind::Declaration {
                let mut declarations = Vec::new();
                for entry in chunk {
                    let mut item = list(std::slice::from_ref(entry));
                    if !entry.items.is_empty() {
                        item.push_str("\n  ");
                        item.push_str(&list(&entry.items).replace('\n', "\n  "));
                    }
                    declarations.push(item);
                }
                blocks.push(declarations.join("\n"));
            } else {
                blocks.push(list(chunk));
            }
        }
        blocks.push("## Studies".to_owned());
        blocks.push(if studies.is_empty() {
            "The registry has no study a script can call.".to_owned()
        } else {
            "Studies a script can never call are left out: those that calculate on their own or \
             have no line, and those that need order flow a script cannot supply whatever inputs \
             a call gives."
                .to_owned()
        });
        for study in studies {
            blocks.push(format!("### {}", prose(&study.name)));
            blocks.push(format!(
                "{}, {}. {}",
                code(&study.signature),
                prose(&study.group),
                prose(&study.summary)
            ));
            let outputs = study
                .items
                .iter()
                .position(|item| item.kind == EntryKind::Output);
            let (inputs, outputs) = study.items.split_at(outputs.unwrap_or(study.items.len()));
            for (title, items) in [("Inputs:", inputs), ("Outputs:", outputs)] {
                if !items.is_empty() {
                    blocks.push(title.to_owned());
                    blocks.push(list(items));
                }
            }
        }
        blocks.join("\n\n") + "\n"
    }

    /// The entries as JSON: `{"format":1,"entries":[...]}`, each entry an object with the keys
    /// `name`, `kind`, `group`, `signature`, `summary` and `items`, in that order. `format` changes
    /// only when a key changes its meaning or goes away.
    pub fn to_json(&self) -> String {
        let mut json = String::from("{\"format\":1,\"entries\":");
        entries_json(&self.entries, &mut json);
        json.push('}');
        json
    }

    /// Complete the word before byte `cursor`, clamped to a character boundary of `text`.
    /// Offers preceding declarations and keywords, input kinds after `input NAME =`, study
    /// names and inputs/outputs in their call, and unused plot/fill/display option names.
    /// Locals follow block and function scopes and precede static names, once per spelling.
    /// Empty in comments, ordinary strings, after a member dot or without a terminal word.
    /// Inside a `"` string the text before the cursor is read with its escapes; each suggestion's
    /// `name` is then the string's text to write, the text typed followed by the rest of the name
    /// escaped, and input ids a call must quote are offered only inside a string.
    pub fn complete(&self, text: &str, cursor: usize) -> Vec<ReferenceEntry> {
        let mut end = cursor.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = &text[..end];
        let pieces = syntax::pieces(prefix);
        let Some((Some(last), _, range)) = pieces.last() else {
            return Vec::new();
        };
        if range.end != end {
            return Vec::new();
        }
        let tokens: Vec<_> = pieces.iter().filter_map(|(token, ..)| *token).collect();
        let starts: Vec<_> = pieces
            .iter()
            .filter(|(token, ..)| token.is_some())
            .map(|(.., range)| range.start)
            .collect();
        let before = &tokens[..tokens.len() - 1];
        let back = |n: usize| before.len().checked_sub(n).map(|at| before[at]);
        let call = open_call(before);
        let study = call
            .as_ref()
            .filter(|call| call.name == "study")
            .and_then(|call| {
                let Token::Text(written) = *tokens.get(call.open + 1)? else {
                    return None;
                };
                // The call reads a `"` string with its escapes, and a raw string as written.
                let name = if prefix[starts[call.open + 1]..].starts_with('"') {
                    match decoded(written)? {
                        (name, "") => name,
                        _ => return None,
                    }
                } else {
                    written.to_owned()
                };
                self.entries
                    .iter()
                    .find(|entry| entry.kind == EntryKind::Study && entry.name == name)
            });
        let named = |kinds: &[EntryKind], typed: &str| -> Vec<ReferenceEntry> {
            self.entries
                .iter()
                .filter(|entry| kinds.contains(&entry.kind) && entry.name.starts_with(typed))
                .cloned()
                .collect()
        };
        let items = |entry: Option<&ReferenceEntry>, kind, typed: &str| -> Vec<ReferenceEntry> {
            entry
                .into_iter()
                .flat_map(|entry| &entry.items)
                .filter(|item| item.kind == kind && item.name.starts_with(typed))
                .cloned()
                .collect()
        };
        let mut found = match *last {
            Token::Word(typed) if !typed.starts_with(|c: char| c.is_ascii_digit()) => {
                // A range `a..b` ends in a `.` too.
                let method =
                    back(1) == Some(Token::Symbol('.')) && back(2) != Some(Token::Symbol('.'));
                if method {
                    return Vec::new();
                }
                if let Some(call) = &call
                    && call.start == before.len()
                {
                    if call.name == "study" && call.argument > 0 && study.is_some() {
                        let mut inputs = items(study, EntryKind::Input, typed);
                        // An id the call must quote is offered inside a string.
                        inputs.retain(|item| !item.signature.starts_with('"'));
                        return inputs;
                    }
                    let positional = match call.name {
                        "plot" | "fill" => 2,
                        "display" => 0,
                        _ => usize::MAX,
                    };
                    if call.argument >= positional {
                        let declaration = self.entries.iter().find(|entry| {
                            entry.kind == EntryKind::Declaration && entry.name == call.name
                        });
                        let mut options = items(declaration, EntryKind::Argument, typed);
                        options.retain(|item| !call.assigned.contains(item.name.as_str()));
                        return options;
                    }
                }
                if matches!(
                    (back(3), back(2), back(1)),
                    (
                        Some(Token::Word("input")),
                        Some(Token::Word(_)),
                        Some(Token::Symbol('='))
                    )
                ) {
                    named(&[EntryKind::InputKind], typed)
                } else {
                    let mut locals = local_entries(before);
                    locals.retain(|entry| entry.name.starts_with(typed));
                    locals.sort_by(|a, b| a.name.cmp(&b.name));
                    locals.extend(named(
                        &[
                            EntryKind::Declaration,
                            EntryKind::Series,
                            EntryKind::Helper,
                            EntryKind::Keyword,
                        ],
                        typed,
                    ));
                    locals
                }
            }
            Token::Text(typed)
                if prefix[range.start..].starts_with('"')
                    && typed.as_ptr() as usize - prefix.as_ptr() as usize + typed.len() == end =>
            {
                let Some((read, tail)) = decoded(typed) else {
                    return Vec::new();
                };
                let written = &typed[..typed.len() - tail.len()];
                let mut found = if call.as_ref().is_some_and(|call| {
                    call.name == "study" && call.argument == 0 && call.start == before.len()
                }) {
                    named(&[EntryKind::Study], &read)
                } else if (back(2), back(1))
                    == (Some(Token::Word("output")), Some(Token::Symbol('=')))
                {
                    items(study, EntryKind::Output, &read)
                } else if call
                    .as_ref()
                    .is_some_and(|call| call.argument > 0 && call.start == before.len())
                {
                    items(study, EntryKind::Input, &read)
                } else {
                    Vec::new()
                };
                // The text typed stays as written; an unfinished escape keeps the names it begins.
                found.retain_mut(|entry| {
                    let rest = escaped(&entry.name[read.len()..]);
                    entry.name = format!("{written}{rest}");
                    rest.starts_with(tail)
                });
                found
            }
            _ => Vec::new(),
        };
        let mut seen = HashSet::new();
        found.retain(|entry| seen.insert(entry.name.clone()));
        found
    }
}

/// The innermost open delimiter is a barrier even when it has no known callee.
struct Call<'a> {
    open: usize,
    name: &'a str,
    argument: usize,
    start: usize,
    assigned: HashSet<&'a str>,
}

fn open_call<'a>(tokens: &[Token<'a>]) -> Option<Call<'a>> {
    let mut stack: Vec<(char, Call<'a>)> = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            Token::Symbol(symbol @ ('(' | '[' | '{')) => {
                let name = match (*symbol, at.checked_sub(1).and_then(|at| tokens.get(at))) {
                    ('(', Some(Token::Word(name)))
                        if at < 2 || tokens[at - 2] != Token::Symbol('.') =>
                    {
                        *name
                    }
                    _ => "",
                };
                stack.push((
                    *symbol,
                    Call {
                        open: at,
                        name,
                        argument: 0,
                        start: at + 1,
                        assigned: HashSet::new(),
                    },
                ));
            }
            Token::Symbol(')' | ']' | '}') => {
                let expected = match token {
                    Token::Symbol(')') => '(',
                    Token::Symbol(']') => '[',
                    _ => '{',
                };
                if stack.pop().is_none_or(|(symbol, _)| symbol != expected) {
                    return None;
                }
            }
            Token::Symbol(',') => {
                if let Some(('(', call)) = stack.last_mut() {
                    call.argument += 1;
                    call.start = at + 1;
                }
            }
            Token::Symbol('=') => {
                if let Some(('(', call)) = stack.last_mut()
                    && let [Token::Word(name) | Token::Text(name)] = &tokens[call.start..at]
                {
                    call.assigned.insert(name);
                }
            }
            _ => {}
        }
    }
    stack
        .pop()
        .and_then(|(symbol, call)| (symbol == '(').then_some(call))
}

/// Preceding bindings, with ordinary blocks and isolated function bodies, without compiling text.
fn local_entries(tokens: &[Token<'_>]) -> Vec<ReferenceEntry> {
    #[derive(Default)]
    struct Scope<'a> {
        symbol: char,
        function: bool,
        locals: HashMap<&'a str, (usize, ReferenceEntry)>,
        pending: Vec<(&'a str, usize, ReferenceEntry)>,
    }
    let mut scopes = vec![Scope::default()];
    let mut custom = HashMap::new();
    let mut functions = HashMap::new();
    let mut parameters = None;
    let mut at = 0;
    let identifier = |name: &str| {
        name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && !KEYWORDS.iter().any(|(keyword, _)| *keyword == name)
    };
    while at < tokens.len() {
        let token = tokens[at];
        let params = parameters.take();
        match token {
            Token::Word("fn") => {
                if let [Token::Word(name), Token::Symbol('('), ..] = &tokens[at + 1..]
                    && identifier(name)
                {
                    let mut end = at + 3;
                    let mut params = Vec::new();
                    while let Some(Token::Word(param)) = tokens.get(end) {
                        if !identifier(param) {
                            break;
                        }
                        params.push(*param);
                        end += 1;
                        if tokens.get(end) != Some(&Token::Symbol(',')) {
                            break;
                        }
                        end += 1;
                    }
                    if tokens.get(end) == Some(&Token::Symbol(')')) {
                        functions.insert(
                            *name,
                            (
                                at,
                                ReferenceEntry::new(
                                    name,
                                    EntryKind::Function,
                                    "Local",
                                    format!("fn {name}({})", params.join(", ")),
                                    "Named function declared before the cursor.",
                                ),
                            ),
                        );
                        parameters = Some(params);
                        at = end + 1;
                        continue;
                    }
                }
            }
            Token::Word(keyword @ ("input" | "state" | "series" | "bars" | "let" | "const"))
                if at == 0 || tokens[at - 1] != Token::Symbol('.') =>
            {
                if let [Token::Word(name), Token::Symbol('='), ..] = &tokens[at + 1..]
                    && identifier(name)
                {
                    let (kind, summary) = match keyword {
                        "input" => (EntryKind::LocalInput, "Input declared before the cursor."),
                        "state" => (
                            EntryKind::State,
                            "Persistent state declared before the cursor.",
                        ),
                        "series" => (EntryKind::Series, "Series declared before the cursor."),
                        "bars" => (EntryKind::History, "History declared before the cursor."),
                        "let" => (
                            EntryKind::Variable,
                            "Local variable declared before the cursor.",
                        ),
                        _ => (EntryKind::Variable, "Constant declared before the cursor."),
                    };
                    let entry = ReferenceEntry::new(
                        name,
                        kind,
                        "Local",
                        format!("{keyword} {name}"),
                        summary,
                    );
                    let scope = scopes.last_mut().unwrap();
                    if kind == EntryKind::Variable {
                        scope.pending.push((name, at, entry));
                    } else {
                        custom.insert(*name, (at, entry.clone()));
                        scope.locals.insert(name, (at, entry));
                    }
                    at += 3;
                    continue;
                }
            }
            Token::Symbol(symbol @ ('(' | '[' | '{')) => {
                let mut scope = Scope {
                    symbol,
                    function: symbol == '{' && params.is_some(),
                    ..Default::default()
                };
                if scope.function {
                    for name in params.unwrap() {
                        let entry = ReferenceEntry::new(
                            name,
                            EntryKind::Variable,
                            "Local",
                            name,
                            "Parameter of the current function.",
                        );
                        scope.locals.insert(name, (at, entry));
                    }
                }
                scopes.push(scope);
            }
            Token::Symbol(';') => {
                let scope = scopes.last_mut().unwrap();
                for (name, at, entry) in scope.pending.drain(..) {
                    scope.locals.insert(name, (at, entry));
                }
            }
            Token::Symbol(')' | ']' | '}') => {
                let expected = match token {
                    Token::Symbol(')') => '(',
                    Token::Symbol(']') => '[',
                    _ => '{',
                };
                if scopes.len() > 1 && scopes.last().unwrap().symbol == expected {
                    scopes.pop();
                }
            }
            _ => {}
        }
        at += 1;
    }
    let function = scopes.iter().rposition(|scope| scope.function);
    let mut visible = functions;
    if function.is_none() {
        for (name, (at, entry)) in custom {
            if visible
                .get(name)
                .is_none_or(|(previous, _)| *previous <= at)
            {
                visible.insert(name, (at, entry));
            }
        }
    }
    for scope in &mut scopes[function.unwrap_or(0)..] {
        for (name, (at, entry)) in scope.locals.drain() {
            if function.is_some() && entry.kind != EntryKind::Variable {
                continue;
            }
            if visible
                .get(name)
                .is_none_or(|(previous, _)| *previous <= at)
            {
                visible.insert(name, (at, entry));
            }
        }
    }
    visible.into_values().map(|(_, entry)| entry).collect()
}

/// The entry of study `name` of `factory` as a call resolves it, with the ids `parser` takes as
/// names written bare, or `None` for a study a script can never call.
fn study(factory: &IndicatorFactory, name: &str, parser: &Engine) -> Option<ReferenceEntry> {
    let prototype = bindings::prototype(factory, name)?;
    let study = prototype.lock();
    if bindings::unreadable(name, &**study).is_some() {
        return None;
    }
    let placement = if study.is_overlay() {
        "Drawn over the prices."
    } else {
        "Drawn in a pane of its own."
    };
    let mut summary = match study.desc().trim() {
        "" => placement.to_owned(),
        desc if desc.ends_with('.') => format!("{desc} {placement}"),
        desc => format!("{desc}. {placement}"),
    };
    let id = |id: &str| {
        // A bare `output` names the line a call reads.
        let word = id.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && id.chars().all(|c| c.is_alphanumeric() || c == '_');
        if word && id != "output" && parser.compile(format!("let {id} = 0;")).is_ok() {
            id.to_owned()
        } else {
            quoted(id)
        }
    };
    let given = |input: &StudyInput, value: &InputValue| match written(&input.kind, value) {
        Some(value) => format!("{} = {value}", id(&input.id)),
        None => id(&input.id),
    };
    if let Some(refusal) = bindings::unsupplied(name, &**study) {
        let (input, value) = needed(name, &**study)?;
        let _ = write!(
            summary,
            " A call gives {}, since with the defaults {refusal}.",
            given(&input, &value)
        );
    }
    let mut entry = ReferenceEntry::new(
        name,
        EntryKind::Study,
        factory.category(name).unwrap_or_default(),
        format!("study({})", quoted(name)),
        summary,
    );
    let inputs = study.inputs();
    for (at, input) in inputs.iter().enumerate() {
        // The chart's own input follows a study's of the same id, and is the one a call sets.
        if inputs[at + 1..].iter().any(|later| later.id == input.id) {
            continue;
        }
        let columns = input.id == "source" && study.source().is_some();
        let takes = bindings::takes(&input.kind, columns);
        let summary = format!("{}: {takes}.", input.label);
        let signature = given(input, &input.value);
        let item = ReferenceEntry::new(&input.id, EntryKind::Input, "", signature, summary);
        entry.items.push(item);
    }
    let names = study.line_names();
    for (at, (title, shown)) in bindings::titles(&names).iter().zip(&names).enumerate() {
        let mut summary = format!(
            "Line {}, shown as {shown:?} with the default inputs.",
            at + 1
        );
        if at == 0 {
            summary.push_str(" A call without output reads it.");
        }
        let signature = format!("output = {}", quoted(title));
        let item = ReferenceEntry::new(title, EntryKind::Output, "", signature, summary);
        entry.items.push(item);
    }
    Some(entry)
}

/// An input that, given in a call, lets `study` run on a script's bars where its defaults do not,
/// with the value it takes there, or `None`. One input changes at a time, to each value a script
/// gives that is no number: the other of a checkbox, every other choice, and no text, symbol or
/// interval.
fn needed(name: &str, study: &dyn Indicator) -> Option<(StudyInput, InputValue)> {
    for input in study.inputs() {
        let values = match (&input.kind, &input.value) {
            (InputKind::Toggle, InputValue::Toggle(on)) => vec![InputValue::Toggle(!on)],
            (InputKind::Choice(labels), InputValue::Choice(chosen)) => (0..labels.len())
                .filter(|at| at != chosen)
                .map(InputValue::Choice)
                .collect(),
            (InputKind::Text, InputValue::Text(text)) if !text.is_empty() => {
                vec![InputValue::Text(String::new())]
            }
            (InputKind::Symbol, InputValue::Symbol(text)) if !text.is_empty() => {
                vec![InputValue::Symbol(String::new())]
            }
            (InputKind::Timeframe, InputValue::Timeframe(Some(_))) => {
                vec![InputValue::Timeframe(None)]
            }
            _ => Vec::new(),
        };
        for value in values {
            let mut changed = study.clone_box();
            if changed.set_input(&input.id, value.clone()).is_ok()
                && bindings::unsupplied(name, &*changed).is_none()
            {
                return Some((input, value));
            }
        }
    }
    None
}

/// How a script writes `value` for an input of `kind`, or `None` for one a script cannot give.
fn written(kind: &InputKind, value: &InputValue) -> Option<String> {
    Some(match (kind, value) {
        (InputKind::Length(..), InputValue::Length(value)) => value.to_string(),
        (InputKind::Integer(..), InputValue::Integer(value)) => value.to_string(),
        (InputKind::Number(..), InputValue::Number(value)) if value.is_finite() => {
            format!("{value:?}")
        }
        (InputKind::Number(..), InputValue::Number(_)) => NA.0.to_owned(),
        (InputKind::Toggle, InputValue::Toggle(value)) => value.to_string(),
        (InputKind::Choice(labels), InputValue::Choice(at)) => quoted(labels.get(*at)?),
        (InputKind::Text, InputValue::Text(text))
        | (InputKind::Symbol, InputValue::Symbol(text)) => quoted(text),
        (InputKind::Timeframe | InputKind::AutoTimeframe(_), InputValue::Timeframe(interval)) => {
            quoted(&interval.map_or_else(String::new, |interval| interval.to_string()))
        }
        (InputKind::Source, InputValue::Source(StudySource::Price(price))) => {
            let series = SeriesRef::Price(*price);
            let found = PRICES.iter().find(|(_, price, _)| *price == series);
            found?.0.to_owned()
        }
        _ => return None,
    })
}

/// `text` as the inside of a `"` string a script writes: a backslash, a quote, a line feed, a
/// carriage return and a tab as their short escapes, any other control character as `\uXXXX`,
/// and every other character as it is.
fn escaped(text: &str) -> String {
    let mut written = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => written.push_str("\\\\"),
            '"' => written.push_str("\\\""),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            // Control characters all lie below U+00A0, so four digits hold each.
            c if c.is_control() => {
                let _ = write!(written, "\\u{:04x}", u32::from(c));
            }
            c => written.push(c),
        }
    }
    written
}

/// `text` as a `"` string a script writes.
fn quoted(text: &str) -> String {
    format!("\"{}\"", escaped(text))
}

/// What `written`, the text of a `"` string up to the cursor, reads, with the escape it ends inside
/// (empty when none); `None` where the finished string cannot read so: a malformed escape or a
/// line feed, or a line continuation, whose skipped spaces depend on the string's column.
fn decoded(written: &str) -> Option<(String, &str)> {
    let mut text = String::with_capacity(written.len());
    let mut rest = written;
    while let Some(c) = rest.chars().next() {
        if c != '\\' {
            if c == '\n' {
                return None;
            }
            text.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let digits = match rest[1..].chars().next() {
            None => return Some((text, rest)),
            Some(short @ ('\\' | '"' | 'n' | 'r' | 't')) => {
                text.push(match short {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    c => c,
                });
                rest = &rest[2..];
                continue;
            }
            Some('x') => 2,
            Some('u') => 4,
            Some('U') => 8,
            Some(_) => return None,
        };
        let hex = &rest[2..];
        let given = hex
            .chars()
            .take(digits)
            .take_while(char::is_ascii_hexdigit)
            .count();
        if given < digits {
            // Digits still being typed at the end of the text, else a malformed escape.
            return (given == hex.len()).then_some((text, rest));
        }
        let code = u32::from_str_radix(&hex[..digits], 16).ok()?;
        text.push(char::from_u32(code)?);
        rest = &hex[digits..];
    }
    Some((text, ""))
}

/// `entries` as Markdown list items, each its signature and summary.
fn list(entries: &[ReferenceEntry]) -> String {
    let items = entries
        .iter()
        .map(|entry| format!("- {}: {}", code(&entry.signature), prose(&entry.summary)));
    items.collect::<Vec<_>>().join("\n")
}

/// `text` as a Markdown code span, its fence longer than any run of backticks in it.
fn code(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// `text` as Markdown prose: on one line, with each character that would format it escaped.
fn prose(text: &str) -> String {
    let text = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>|#~".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Write `entries` to `json` as an array of objects.
fn entries_json(entries: &[ReferenceEntry], json: &mut String) {
    json.push('[');
    for (at, entry) in entries.iter().enumerate() {
        json.push_str(if at == 0 { "{" } else { ",{" });
        let fields = [
            ("name", entry.name.as_str()),
            ("kind", entry.kind.key()),
            ("group", entry.group.as_str()),
            ("signature", entry.signature.as_str()),
            ("summary", entry.summary.as_str()),
        ];
        for (key, value) in fields {
            let _ = write!(json, "\"{key}\":");
            string_json(value, json);
            json.push(',');
        }
        json.push_str("\"items\":");
        entries_json(&entry.items, json);
        json.push('}');
    }
    json.push(']');
}

/// Write `text` to `json` as a string: quotes, backslashes and control characters escaped.
fn string_json(text: &str, json: &mut String) {
    json.push('"');
    for c in text.chars() {
        match c {
            '"' => json.push_str("\\\""),
            '\\' => json.push_str("\\\\"),
            '\n' => json.push_str("\\n"),
            '\r' => json.push_str("\\r"),
            '\t' => json.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(json, "\\u{:04x}", u32::from(c));
            }
            c => json.push(c),
        }
    }
    json.push('"');
}
