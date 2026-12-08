//! What a script declares, independent of the language it was written in.

use ecolor::Color32;
use egui_charts::model::AlertFrequency;
use egui_charts::scales::StudyFormat;
use egui_charts::studies::{FillBoundary, Indicator, InputKind, InputValue, PlotType, StudyScale};
use std::sync::{Arc, Mutex, MutexGuard};

/// A position in the text the user wrote: one-based line and column in characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Span {
    pub line: u32,
    pub column: u32,
}

/// A literal a declaration takes: `na` is a missing number.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Literal {
    Number(f64),
    Int(i64),
    Bool(bool),
    Text(String),
}

/// The study's placement and units, from `display(...)`; `None` keeps the default.
#[derive(Clone, Debug, Default)]
pub(crate) struct Display {
    pub overlay: bool,
    pub format: Option<StudyFormat>,
    pub scale: Option<StudyScale>,
}

/// An `input NAME = KIND(...)` declaration.
#[derive(Clone, Debug)]
pub(crate) struct InputDecl {
    pub id: String,
    pub label: String,
    pub kind: InputKind,
    pub default: InputValue,
}

/// A `state NAME = LITERAL` declaration.
#[derive(Clone, Debug)]
pub(crate) struct StateDecl {
    pub name: String,
    pub initial: Literal,
}

/// A `series NAME = EXPR` declaration.
#[derive(Clone, Debug)]
pub(crate) struct SeriesDecl {
    pub name: String,
}

/// A `plot(TITLE, EXPR, ...)` declaration, numbered in source order.
#[derive(Clone, Debug)]
pub(crate) struct PlotDecl {
    pub title: String,
    pub color: Option<Color32>,
    pub style: PlotType,
    pub offset: isize,
    /// The `color = EXPR` option: the custom syntax input holding the expression and the plot's
    /// place among the plots coloured that way, whose colours follow the alert conditions in a row.
    pub dynamic: Option<(usize, usize)>,
}

/// A `fill(A, B, ...)` declaration between two plots or levels.
#[derive(Clone, Debug)]
pub(crate) struct FillDecl {
    pub first: FillBoundary,
    pub second: FillBoundary,
    pub color: Option<Color32>,
    pub inverted: Option<Color32>,
}

/// A study a script calls, with the inputs its calls start from.
#[derive(Clone)]
pub(crate) struct Prototype(pub Arc<Mutex<Box<dyn Indicator>>>);

impl Prototype {
    /// The study, to read or clone.
    pub fn lock(&self) -> MutexGuard<'_, Box<dyn Indicator>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl std::fmt::Debug for Prototype {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Prototype")
    }
}

/// An input a `study(...)` call gives.
#[derive(Clone, Debug)]
pub(crate) struct StudyArg {
    pub id: String,
    /// The place of its value among the expressions of the call.
    pub place: usize,
    /// Whether it takes a series; any other input takes a series' value on the bar.
    pub series: bool,
}

/// A `study(NAME, ID = EXPR, ..., output = TITLE)` call, numbered in the order the calls end.
#[derive(Clone, Debug)]
pub(crate) struct StudyDecl {
    pub name: String,
    pub prototype: Prototype,
    pub inputs: Vec<StudyArg>,
    /// The title of the line read; the first line when the call names none.
    pub output: Option<String>,
}

/// Where a `bars` declaration takes its symbol or its interval from: a literal or the script's
/// input at an index.
#[derive(Clone, Debug)]
pub(crate) enum TextRef {
    Literal(String),
    Input(usize),
}

/// A `bars NAME = history(SYMBOL, INTERVAL)` declaration.
#[derive(Clone, Debug)]
pub(crate) struct HistoryDecl {
    pub name: String,
    pub symbol: TextRef,
    pub interval: TextRef,
}

/// An alert condition of a script: its name, the message an alert on it starts with when a call
/// gives one, and whether the calls of `raise_alert` raise it rather than an `alert` call.
#[derive(Clone, Debug)]
pub(crate) struct AlertDecl {
    pub name: String,
    pub message: Option<String>,
    /// The frequency of the calls of `raise_alert` when they raise this condition rather than an
    /// `alert` call.
    pub raised: Option<RaiseFrequency>,
}

/// How often an alert on the calls of `raise_alert` fires, from their frequency argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RaiseFrequency {
    /// `"all"`: on every calculation or decision whose calls run.
    All,
    /// `"once_per_bar"`, the default: on the first calculation or decision of each bar whose calls
    /// run.
    #[default]
    OncePerBar,
    /// `"once_per_bar_close"`: on the closed bar only.
    OncePerBarClose,
}

impl RaiseFrequency {
    /// Each frequency as a script writes it.
    pub const NAMES: [(&'static str, Self); 3] = [
        ("all", Self::All),
        ("once_per_bar", Self::OncePerBar),
        ("once_per_bar_close", Self::OncePerBarClose),
    ];

    /// The frequency `text` names.
    pub fn parse(text: &str) -> Option<Self> {
        (Self::NAMES.iter()).find_map(|&(name, frequency)| (name == text).then_some(frequency))
    }

    /// The name a script writes.
    pub fn name(self) -> &'static str {
        (Self::NAMES.iter())
            .find_map(|&(name, frequency)| (frequency == self).then_some(name))
            .expect("every frequency has a name")
    }

    /// The frequency an alert on the raised condition starts with.
    pub fn alert(self) -> AlertFrequency {
        match self {
            Self::All => AlertFrequency::EveryTime,
            Self::OncePerBar => AlertFrequency::OncePerBar,
            Self::OncePerBarClose => AlertFrequency::OncePerBarClose,
        }
    }
}

/// Which drawing helpers a script calls, read when it compiles, so the study states before it
/// runs what it may draw.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DrawingCalls {
    pub labels: bool,
    pub segments: bool,
    pub zones: bool,
    pub markers: bool,
}

/// The name of the alert condition the calls of `raise_alert` raise, which follows the declared
/// ones in [`ScriptSpec::alerts`].
pub(crate) const RAISED: &str = "Any raise_alert call";

/// Every declaration and study call of a script, in source order.
#[derive(Clone, Debug, Default)]
pub(crate) struct ScriptSpec {
    pub display: Display,
    pub inputs: Vec<InputDecl>,
    pub states: Vec<StateDecl>,
    pub series: Vec<SeriesDecl>,
    pub histories: Vec<HistoryDecl>,
    pub studies: Vec<StudyDecl>,
    pub plots: Vec<PlotDecl>,
    pub fills: Vec<FillDecl>,
    /// The alert calls of the script, by name in order of first appearance, then [`RAISED`]
    /// when it calls `raise_alert`.
    pub alerts: Vec<AlertDecl>,
    /// The drawing helpers the script calls, read when it compiles.
    pub calls: DrawingCalls,
}

impl ScriptSpec {
    /// Whether the script declares histories or calls a study whose lower candles or executions
    /// the chart supplies, so it offers history settings before its first calculation.
    pub fn reads_histories(&self) -> bool {
        !self.histories.is_empty()
            || self
                .studies
                .iter()
                .any(|call| super::bindings::relayed(&**call.prototype.lock()))
    }

    /// The plots coloured by an expression.
    pub fn coloured(&self) -> usize {
        (self.plots.iter())
            .filter(|plot| plot.dynamic.is_some())
            .count()
    }

    /// The values of a bar's row: the plots, the alert conditions, then the colours of the plots
    /// coloured by an expression.
    pub fn width(&self) -> usize {
        self.plots.len() + self.alerts.len() + self.coloured()
    }

    /// Whether the script calls `raise_alert`, whose condition is the last of `alerts`.
    pub fn raises(&self) -> bool {
        self.alerts
            .last()
            .is_some_and(|alert| alert.raised.is_some())
    }

    /// The frequency of the calls of `raise_alert`, `None` for a script that does not raise.
    pub fn raised_frequency(&self) -> Option<RaiseFrequency> {
        self.alerts.last()?.raised
    }

    /// The alert conditions the script declares with `alert`, the first of `alerts`.
    pub fn declared_alerts(&self) -> &[AlertDecl] {
        &self.alerts[..self.alerts.len() - usize::from(self.raises())]
    }
}
