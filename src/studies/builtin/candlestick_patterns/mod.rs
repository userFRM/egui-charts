//! All Candlestick Patterns
//!
//! Detects the common Japanese candlestick patterns described by Steve Nison and Thomas
//! Bulkowski, filtered by the prevailing trend, and marks each bar where one completes.
//!
//! # Definitions
//!
//! Each bar has a body from `min(open, close)` to `max(open, close)`, an upper shadow
//! `high - max(open, close)`, a lower shadow `min(open, close) - low` and a range
//! `high - low`. The body average is the EMA of the body over 14 bars. Body average seeds it
//! with the mean of the first 14 bodies, as new studies do, or starts it at the first candle's
//! body. A body is long
//! above the average and small below it. A bar is white when its close is above its open and
//! black when below. A doji body is at most 5% of a nonzero range; a doji has a doji body and
//! shadows within twice each other's length. A shadow is present when it exceeds 5% of the
//! body. Prices are equal when they differ by at most 5% of the body average. Every rule treats
//! values within 1e-10 of each other as equal, so a price exactly on a bound in decimal, such as
//! a shadow of exactly 34% of the range, meets an at-least or at-most bound and fails an above,
//! below or longer-than one.
//!
//! The trend rule decides whether a bar is in a downtrend or an uptrend: `Sma50` compares
//! the close with SMA(close, 50) (below is down, above is up), `Sma50Sma200` also requires
//! SMA(close, 50) to be below or above SMA(close, 200), and `NoDetection` treats every bar
//! as both. Before the averages exist no bar is in either trend. A pattern that requires a
//! trend checks it on the bar named below.
//!
//! | Abbr. | Pattern | Side | Rule (`b` the bar, `p1`, `p2`, ... the bars before it) |
//! |---|---|---|---|
//! | AB | Abandoned Baby | bearish | `p2` white in an uptrend, `p1` a doji body whose low gaps above `p2`'s high, `b` black whose high gaps below `p1`'s low |
//! | AB | Abandoned Baby | bullish | mirror: `p2` black in a downtrend, `p1` doji body gapping below, `b` white gapping above |
//! | DCC | Dark Cloud Cover | bearish | `p1` long white in an uptrend; `b` black, opening at or above `p1`'s high, closing below the middle of `p1`'s body and above its open |
//! | D | Doji | neutral | a doji that is neither a dragonfly nor a gravestone doji |
//! | DS | Doji Star | bearish | `b` in an uptrend; `p1` long white; `b` a doji body gapping above `p1`'s body |
//! | DS | Doji Star | bullish | `b` in a downtrend; `p1` long black; `b` a doji body gapping below `p1`'s body |
//! | DTG | Downside Tasuki Gap | bearish | `b` in a downtrend; `p2` long black; `p1` small black, its body gapping below `p2`'s; `b` white, from any open, closing inside the gap between the two bodies or on either edge |
//! | DD | Dragonfly Doji | bullish | in a downtrend: a doji body with an upper shadow no longer than the body |
//! | BE | Engulfing | bearish | `b` long black in an uptrend; `p1` small white; `b`'s body covers `p1`'s, extending past at least one end |
//! | BE | Engulfing | bullish | `b` long white in a downtrend; `p1` small black; `b`'s body covers `p1`'s, extending past at least one end |
//! | EDS | Evening Doji Star | bearish | as Evening Star with a doji body for `p1` |
//! | ES | Evening Star | bearish | `b` in an uptrend; `p2` long white; `p1` small, its body gapping above `p2`'s; `b` long black, its body gapping below `p1`'s and closing into the lower half of `p2`'s body |
//! | FTM | Falling Three Methods | bearish | `p4` long black in a downtrend; `p3`, `p2`, `p1` small white, opening and closing within `p4`'s range; `b` long black closing below `p4`'s close |
//! | FW | Falling Window | bearish | `p1` in a downtrend; `b`'s high below `p1`'s low, neither range zero |
//! | GD | Gravestone Doji | bearish | a doji body with a lower shadow no longer than the body |
//! | H | Hammer | bullish | in a downtrend: a small nonzero body above the range midpoint, lower shadow at least twice the body, no upper shadow |
//! | HM | Hanging Man | bearish | the hammer shape in an uptrend |
//! | BH | Harami | bearish | `p1` long white in an uptrend; `b` small black within `p1`'s body, shadows included |
//! | BH | Harami | bullish | `p1` long black in a downtrend; `b` small white within `p1`'s body, shadows included |
//! | HC | Harami Cross | bearish | as the bearish Harami with a doji body for `b` |
//! | HC | Harami Cross | bullish | as the bullish Harami with a doji body for `b` |
//! | IH | Inverted Hammer | bullish | in a downtrend: a small nonzero body below the range midpoint, upper shadow at least twice the body, no lower shadow |
//! | K | Kicking | bearish | `p1` a white marubozu, `b` a black marubozu whose high gaps below `p1`'s low |
//! | K | Kicking | bullish | `p1` a black marubozu, `b` a white marubozu whose low gaps above `p1`'s high |
//! | LLS | Long Lower Shadow | bullish | lower shadow longer than 75% of the range |
//! | LUS | Long Upper Shadow | bearish | upper shadow longer than 75% of the range |
//! | MB | Marubozu Black | bearish | long black body, each shadow at most 5% of the body |
//! | MW | Marubozu White | bullish | long white body, each shadow at most 5% of the body |
//! | MDS | Morning Doji Star | bullish | as Morning Star with a doji body for `p1` |
//! | MS | Morning Star | bullish | `b` in a downtrend; `p2` long black; `p1` small, its body gapping below `p2`'s; `b` long white, its body gapping above `p1`'s and closing into the upper half of `p2`'s body |
//! | ON | On Neck | bearish | `b` in a downtrend; `p1` long black; `b` small white, opening below `p1`'s close and closing equal to `p1`'s low |
//! | P | Piercing | bullish | `p1` long black in a downtrend; `b` white, opening at or below `p1`'s low, closing above the middle of `p1`'s body and below its open |
//! | RTM | Rising Three Methods | bullish | `p4` long white in an uptrend; `p3`, `p2`, `p1` small black, opening and closing within `p4`'s range; `b` long white closing above `p4`'s close |
//! | RW | Rising Window | bullish | `p1` in an uptrend; `b`'s low above `p1`'s high, neither range zero |
//! | SS | Shooting Star | bearish | the inverted hammer shape in an uptrend |
//! | STB | Spinning Top Black | neutral | black, not a doji body, each shadow at least 34% of the range |
//! | STW | Spinning Top White | neutral | white, not a doji body, each shadow at least 34% of the range |
//! | 3BC | Three Black Crows | bearish | three long black bars, each closing lower, opening within the previous body, with a lower shadow under 5% of its range |
//! | 3WS | Three White Soldiers | bullish | three long white bars, each closing higher, opening within the previous body, with an upper shadow under 5% of its range |
//! | 3S | Tri-Star | bearish | three dojis, `p2` in an uptrend, `p1`'s body gapping above both neighbours' bodies |
//! | 3S | Tri-Star | bullish | three dojis, `p2` in a downtrend, `p1`'s body gapping below both neighbours' bodies |
//! | TB | Tweezer Bottom | bullish | `p1` long black in a downtrend; `b` white with a low equal to `p1`'s, not a doji body unless it has both shadows |
//! | TT | Tweezer Top | bearish | `p1` long white in an uptrend; `b` black with a high equal to `p1`'s, not a doji body unless it has both shadows |
//! | UTG | Upside Tasuki Gap | bullish | `b` in an uptrend; `p2` long white; `p1` small white, its body gapping above `p2`'s; `b` black, from any open, closing inside the gap between the two bodies or on either edge |
//!
//! # Outputs
//!
//! Three lines: Bullish at the low of a bar with a bullish pattern (an upward triangle),
//! Bearish at the high of a bar with a bearish one (a downward triangle) and Neutral at the
//! low of a bar with a doji or spinning top (a circle). These values only place the marks: the
//! legend lists none of them, and the price scale starts without their tags. Each mark is
//! labelled with the abbreviations of its side's patterns found on the bar, one per line, so a
//! neutral pattern keeps its own label below the low, in the neutral colour and with its own
//! hover text, when a bullish or bearish pattern completes on the same bar. Hovering a
//! mark shows the full name of each pattern it labels, such as "Three White Soldiers - Bullish",
//! each followed by its rule in words, in the label's order. New studies have one toggle per
//! pattern family, such as Engulfing, covering both its sides; Abandoned Baby, Doji, Dragonfly
//! Doji, Engulfing and Hammer are on by default. The pattern type marks both sides (the default)
//! or only the bullish or only the bearish patterns; neutral patterns are marked under every
//! type while their toggle is on. Studies saved with one toggle per side keep them. Keep only
//! the 50 latest labels, on for new studies, hides older marks, text and hover targets while
//! their detections and alerts remain; each side's label on a bar counts as one, so a bar with
//! a bullish and a neutral label counts two. Studies saved before the choice keep every label.
//!
//! Each pattern also has its own study, registered under its label, such as "Doji" or
//! "Engulfing - Bearish". It draws two lines: its marks, named and styled as its side's line
//! above except that the Doji study draws an upward triangle under its label instead of a
//! circle, and Background, which tints every candle of each pattern it finds in the side colour
//! at 90% transparency. In an N-candle formation, a candle's tint waits for N-1 later source
//! bars. Consecutive candles reveal from the first at completion, then one more per following
//! bar. Unusable bars stay outside detection and tinting. Tint candles as later bars arrive,
//! on by default, can instead tint the whole span immediately, as older saves do. A live bar that stops
//! completing a pattern removes its tint. The marks
//! carry only that pattern's abbreviation and hover text. Keep only the 50 latest labels,
//! on for new studies, hides older marks, text and hover targets across the whole history,
//! while their detections, alerts and Background remain. Older saves keep all their labels.
//! A pattern whose rule
//! reads the trend offers the trend rule, SMA50 by default. A rule that reads the body average
//! offers Body average: From the first 14 candles (the default) or From the first candle.
//! Studies saved with a choice keep it; studies saved before the choice use the 14-candle seed.
//! Abandoned Baby, whose rule reads
//! no body average, restores a saved Body average without it. Single-study marks, labels and
//! hover targets sit 0.6 ATR(30) beyond the completing candle's low or high once 30 usable
//! candles give ATR(30). A candle after a bar without finite prices takes its own range as its
//! true range rather than reaching back to the close before the gap. Wait for ATR(30) before labelling, on for new single studies, keeps
//! earlier detections unlabelled without delaying detection, alerts or Background. Turning it
//! off, as older saves do, labels from the first candle, at its edge before ATR is ready.
//! The Style tab's label offset
//! switch keeps the edge position when off, as studies saved before the choice do.
//! A pattern of two or more candles also offers Consecutive candles only, on by default:
//! when on, a formation must lie on consecutive source bars, so a bar without finite open,
//! high, low and close inside it prevents the mark, label, alert and Background; when off,
//! such a bar is skipped as in every other study.
//!
//! Each single study declares "New pattern detected" as an alert condition, whose message starts
//! as "New Morning Star - Bullish pattern detected" with the study's label. The combined study
//! declares one per pattern in the toggle order; each follows the pattern's formation and the
//! trend rule, whatever its toggle and the pattern type.
//!
//! # Example
//! ```
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{CandlestickPatterns, Indicator, PatternTrend};
//!
//! let mut patterns = CandlestickPatterns::new(PatternTrend::Sma50Sma200);
//! patterns.calculate(&bars);
//! let labels: Vec<String> = (0..bars.len()).filter_map(|bar| patterns.plot_text(0, bar)).collect();
//! ```

use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, InputKind, InputValue, StudyError, StudyInput,
};
use egui::Color32;

/// How [`CandlestickPatterns`] decides whether a bar is in a downtrend or an uptrend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PatternTrend {
    /// The close below or above SMA(close, 50).
    #[default]
    Sma50,
    /// The close below SMA(close, 50) below SMA(close, 200), or the reverse.
    Sma50Sma200,
    /// Every bar counts as both, so trend conditions always hold.
    NoDetection,
}

impl PatternTrend {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Sma50 => "SMA50",
            Self::Sma50Sma200 => "SMA50, SMA200",
            Self::NoDetection => "No detection",
        }
    }
}

/// Which signals [`CandlestickPatterns`] marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PatternType {
    /// Bullish, bearish and neutral patterns.
    #[default]
    Both,
    /// Bullish and neutral patterns.
    Bullish,
    /// Bearish and neutral patterns.
    Bearish,
}

impl PatternType {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Both => "Both",
            Self::Bullish => "Bullish",
            Self::Bearish => "Bearish",
        }
    }

    /// Whether this choice marks patterns of `side`; neutral ones are always marked.
    fn marks(self, side: Side) -> bool {
        match self {
            Self::Both => true,
            Self::Bullish => side != Bearish,
            Self::Bearish => side != Bullish,
        }
    }
}

mod rules;

use rules::Side::{Bearish, Bullish, Neutral};
use rules::{BODY_AVERAGE, Candle, PATTERNS, Pattern, Side};

/// Trend rules in input choice order.
const TRENDS: [PatternTrend; 3] = [
    PatternTrend::Sma50,
    PatternTrend::Sma50Sma200,
    PatternTrend::NoDetection,
];
/// Pattern sides in input choice order.
const TYPES: [PatternType; 3] = [
    PatternType::Both,
    PatternType::Bullish,
    PatternType::Bearish,
];

/// The patterns All Candlestick Patterns marks when it is added; the others start off.
const ON_BY_DEFAULT: [&str; 7] = [
    "Abandoned Baby - Bearish",
    "Abandoned Baby - Bullish",
    "Doji",
    "Dragonfly Doji - Bullish",
    "Engulfing - Bearish",
    "Engulfing - Bullish",
    "Hammer - Bullish",
];

/// Single neutral studies whose marks point up at the candle rather than sit beside it.
const POINTER_MARKS: [&str; 1] = ["Doji"];
/// Bullish, bearish and neutral pattern colours, in line order.
const COLORS: [Color32; 3] = [palette::BLUE, palette::RED, palette::GRAY];
/// The line of a single pattern study that tints the pattern's candles.
const BACKGROUND: usize = 1;
/// Labels kept by a study with its label limit on.
const RECENT_LABELS: usize = 50;
/// ATR period and multiple used to place single-pattern marks.
const MARK_ATR: usize = 30;
const MARK_OFFSET: f64 = 0.6;

/// Patterns whose rules do not read the body average.
const AVERAGE_FREE: [&str; 13] = [
    "Abandoned Baby - Bearish",
    "Abandoned Baby - Bullish",
    "Doji",
    "Dragonfly Doji - Bullish",
    "Falling Window - Bearish",
    "Gravestone Doji - Bearish",
    "Long Lower Shadow - Bullish",
    "Long Upper Shadow - Bearish",
    "Rising Window - Bullish",
    "Spinning Top Black",
    "Spinning Top White",
    "Tri-Star - Bearish",
    "Tri-Star - Bullish",
];

/// Whether a source bar supplies a candle to the pattern rules.
fn usable(bar: &Bar) -> bool {
    [bar.open, bar.high, bar.low, bar.close]
        .iter()
        .all(|v| v.is_finite())
}

/// A pattern's family, its label without the side, such as "Engulfing" for both Engulfing
/// patterns.
fn family(label: &'static str) -> &'static str {
    label.split_once(" - ").map_or(label, |(family, _)| family)
}

/// The saved input id of a family toggle, such as `family_tri_star` for "Tri-Star".
fn family_id(family: &str) -> String {
    format!(
        "family_{}",
        family.to_ascii_lowercase().replace([' ', '-'], "_")
    )
}

/// All Candlestick Patterns: the common candlestick patterns, with one toggle per pattern family,
/// marked and labelled at the bar that completes them. Body average chooses whether the body
/// average starts at the first candle or after 14 candles.
///
/// The factory also lists each pattern under its label, such as "Engulfing - Bearish". That
/// study marks only its pattern, tints its candles, and offers the trend rule, SMA50 by
/// default, only when the pattern's rule reads the trend. A study of two or more candles can
/// also require them on consecutive source bars, on by default; older saves keep their choice.
#[derive(Clone, Debug)]
pub struct CandlestickPatterns {
    trend: PatternTrend,
    /// For a single study of two or more candles, whether its formation must lie on consecutive
    /// source bars, so that a bar without finite prices inside it prevents the pattern.
    consecutive: bool,
    pattern_type: PatternType,
    /// A single study's toggle index, or `None` for the combined study.
    only: Option<usize>,
    patterns: [bool; PATTERNS.len()],
    /// Offer one toggle per pattern side, as All Candlestick Patterns did before family toggles.
    /// Set by a side toggle, saved or set through `set_input`, and by `with_patterns` choices that
    /// split a family; never cleared. Only the combined study reads it.
    sided: bool,
    /// One bit per pattern of [`PATTERNS`] formed on each source bar under the trend rule,
    /// whatever the toggles and pattern type; a single study sets only its own pattern's bit.
    formed: Vec<u64>,
    /// For a single study, the first source bar of the pattern found on each source bar.
    spans: Vec<Option<usize>>,
    /// A single study's Background colour.
    background: Color32,
    /// Start the body average at the first usable candle.
    first_body: bool,
    /// Place single-pattern marks beyond the completing candle using ATR(30).
    atr_marks: bool,
    /// Reveal later formation candles as following source bars arrive.
    trailing_tint: bool,
    /// Keep only the latest labels, leaving detections and tint intact.
    recent_labels: bool,
    /// Wait for ATR(30) before showing a single-pattern label.
    atr_ready: bool,
    /// Labelled source bars, their output lines and mark values, oldest first, including hidden
    /// history.
    labels: Vec<(usize, usize, f64)>,
    /// First source bar shown under the label limit after the last run.
    shown_from: usize,
    values: IndicatorValues,
    stepper: Stepper<State>,
    colors: [Color32; 3],
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    /// Source index of the next bar.
    next: usize,
    /// Source index of each candle in `candles`.
    sources: std::collections::VecDeque<usize>,
    closes: std::collections::VecDeque<f64>,
    bodies: std::collections::VecDeque<f64>,
    average: Option<f64>,
    ranges: usize,
    range_sum: f64,
    atr: Option<f64>,
    candles: std::collections::VecDeque<Candle>,
}

impl CandlestickPatterns {
    /// Saved input id of the body-average seed.
    pub(crate) const BODY_AVERAGE_ID: &str = "body_average";
    /// Saved input id of the single study's volatility-based label position.
    pub(crate) const LABEL_OFFSET_ID: &str = "label_offset";
    /// Saved input id of the single study's Background reveal timing.
    pub(crate) const BACKGROUND_REVEAL_ID: &str = "background_reveal";

    /// Detect every pattern with the given trend rule, keeping the 50 latest labels.
    pub fn new(trend: PatternTrend) -> Self {
        Self {
            trend,
            consecutive: false,
            pattern_type: PatternType::Both,
            only: None,
            patterns: [true; PATTERNS.len()],
            sided: false,
            formed: Vec::new(),
            spans: Vec::new(),
            background: Color32::TRANSPARENT,
            first_body: false,
            atr_marks: false,
            trailing_tint: false,
            recent_labels: true,
            atr_ready: false,
            labels: Vec::new(),
            shown_from: 0,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: COLORS,
            visible: true,
        }
    }

    /// Number of patterns, each available as a toggle and a separate study.
    pub(crate) const PATTERN_COUNT: usize = PATTERNS.len();

    /// Mark only the pattern at `index`, below [`PATTERN_COUNT`](Self::PATTERN_COUNT),
    /// under its label with the default trend rule.
    pub(crate) fn only(index: usize) -> Self {
        let label = PATTERNS[index].label;
        let color = COLORS[PATTERNS[index].side.line()];
        Self {
            only: Some(index),
            consecutive: true,
            atr_marks: true,
            trailing_tint: true,
            recent_labels: true,
            atr_ready: true,
            background: Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26),
            ..Self::new(PatternTrend::Sma50).with_patterns(|pattern| pattern == label)
        }
    }

    /// Mark both sides, or only bullish or only bearish patterns; neutral ones are always marked.
    pub fn with_pattern_type(mut self, pattern_type: PatternType) -> Self {
        self.pattern_type = pattern_type;
        self
    }

    /// Detect only the patterns whose label, such as `"Hammer - Bullish"` or `"Doji"`,
    /// `keep` accepts. A choice that differs between the sides of one family, such as only
    /// `"Engulfing - Bullish"`, keeps the study on one toggle per side.
    pub fn with_patterns(mut self, keep: impl Fn(&str) -> bool) -> Self {
        for (on, pattern) in self.patterns.iter_mut().zip(&PATTERNS) {
            *on = keep(pattern.label);
        }
        // A choice that splits a family's sides keeps the side toggles, so it saves as chosen.
        self.sided |= PATTERNS.iter().zip(self.patterns).any(|(pattern, on)| {
            PATTERNS.iter().zip(self.patterns).any(|(other, other_on)| {
                family(other.label) == family(pattern.label) && other_on != on
            })
        });
        self
    }

    /// The patterns marks and labels show: enabled toggles of the sides the pattern type marks.
    fn shown(&self) -> u64 {
        PATTERNS
            .iter()
            .zip(self.patterns)
            .enumerate()
            .filter(|(_, (pattern, on))| *on && self.pattern_type.marks(pattern.side))
            .fold(0, |bits, (k, _)| bits | 1 << k)
    }

    /// The shown patterns found on a source bar, from the last calculation.
    fn found(&self, bar: usize, side: Side) -> impl Iterator<Item = &'static Pattern> + '_ {
        let bits = self.formed.get(bar).copied().unwrap_or(0) & self.shown();
        PATTERNS
            .iter()
            .enumerate()
            .filter(move |(k, p)| bits >> k & 1 == 1 && p.side == side)
            .map(|(_, p)| p)
    }

    /// The patterns one line labels at a source bar: those of its side.
    fn labelled(&self, line: usize, bar: usize) -> Vec<&'static Pattern> {
        // A hidden label has no text or hover target.
        if (self.only.is_some() && line == BACKGROUND) || self.values.value(line, bar).is_none() {
            return Vec::new();
        }
        [Bullish, Bearish, Neutral]
            .get(self.combined_line(line))
            .map_or_else(Vec::new, |&side| self.found(bar, side).collect())
    }

    /// The combined side's line for a mark. Line 0 of a single study stands for its side's
    /// line; its line 1 is the Background.
    fn combined_line(&self, line: usize) -> usize {
        self.only.map_or(line, |k| PATTERNS[k].side.line())
    }

    /// Whether the trend rule can change the bars marked: always for All Candlestick Patterns,
    /// and for a single study when its pattern's rule reads the trend.
    fn reads_trend(&self) -> bool {
        self.only.is_none_or(|k| PATTERNS[k].trend)
    }

    /// The trend rule input, SMA50 by default.
    fn trend_input(&self) -> StudyInput {
        use crate::studies::inputs::input_spec;

        input_spec!("trend", self.trend, choice("Detect trend based on", TRENDS))
            .with_default(InputValue::Choice(0))
    }

    /// The single study registered under `label`, or `None` for another name.
    pub(crate) fn single(label: &str) -> Option<Self> {
        PATTERNS
            .iter()
            .position(|pattern| pattern.label == label)
            .map(Self::only)
    }

    /// The line of All Candlestick Patterns that marks the pattern labelled `label`, which that
    /// pattern's own study drew on while it drew all three lines, or `None` for another name.
    pub(crate) fn pattern_line(label: &str) -> Option<usize> {
        PATTERNS
            .iter()
            .find(|pattern| pattern.label == label)
            .map(|pattern| pattern.side.line())
    }
}

/// Construct with the conventional default trend rule and the usual patterns on: Abandoned
/// Baby, Doji, Dragonfly Doji, Engulfing and Hammer.
impl Default for CandlestickPatterns {
    fn default() -> Self {
        Self::new(PatternTrend::Sma50).with_patterns(|label| ON_BY_DEFAULT.contains(&label))
    }
}

impl Indicator for CandlestickPatterns {
    fn inputs(&self) -> Vec<StudyInput> {
        use crate::studies::inputs::input_spec;

        let mut inputs: Vec<StudyInput> = self
            .reads_trend()
            .then(|| self.trend_input())
            .into_iter()
            .collect();
        // Choice 0 starts the EMA at the first candle's body, choice 1 at the mean of the first 14.
        let body_average = || {
            StudyInput::new(
                Self::BODY_AVERAGE_ID,
                "Body average",
                InputValue::Choice(usize::from(!self.first_body)),
                InputKind::Choice(vec![
                    "From the first candle".into(),
                    "From the first 14 candles".into(),
                ]),
            )
            .with_default(InputValue::Choice(1))
        };
        if let Some(k) = self.only {
            inputs.push(
                StudyInput::new(
                    "recent_labels",
                    "Keep only the 50 latest labels",
                    InputValue::Toggle(self.recent_labels),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true)),
            );
            inputs.push(
                StudyInput::new(
                    "atr_ready",
                    "Wait for ATR(30) before labelling",
                    InputValue::Toggle(self.atr_ready),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true)),
            );
            if !AVERAGE_FREE.contains(&PATTERNS[k].label) {
                inputs.push(body_average());
            }
            inputs.push(
                StudyInput::new(
                    Self::LABEL_OFFSET_ID,
                    "Labels 0.6 ATR(30) beyond the candle",
                    InputValue::Toggle(self.atr_marks),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true))
                .in_style_tab(),
            );
            if PATTERNS[k].bars > 1 {
                inputs.push(
                    StudyInput::new(
                        "consecutive_candles",
                        "Consecutive candles only",
                        InputValue::Toggle(self.consecutive),
                        InputKind::Toggle,
                    )
                    .with_default(InputValue::Toggle(true)),
                );
                inputs.push(
                    StudyInput::new(
                        Self::BACKGROUND_REVEAL_ID,
                        "Tint candles as later bars arrive",
                        InputValue::Toggle(self.trailing_tint),
                        InputKind::Toggle,
                    )
                    .with_default(InputValue::Toggle(true))
                    .in_style_tab(),
                );
            }
        } else {
            // The single study always marks its pattern, whatever its side.
            inputs.push(
                input_spec!(
                    "pattern_type",
                    self.pattern_type,
                    choice("Pattern type", TYPES)
                )
                .with_default(InputValue::Choice(0)),
            );
            inputs.push(body_average());
            inputs.push(
                StudyInput::new(
                    "recent_labels",
                    "Keep only the 50 latest labels",
                    InputValue::Toggle(self.recent_labels),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true)),
            );
            if self.sided {
                // These ids, including the space, are stored in existing charts and templates.
                inputs.extend(PATTERNS.iter().zip(self.patterns).enumerate().map(
                    |(k, (pattern, on))| {
                        StudyInput::new(
                            format!("patterns [{k}]"),
                            pattern.label,
                            InputValue::Toggle(on),
                            InputKind::Toggle,
                        )
                        .with_default(InputValue::Toggle(ON_BY_DEFAULT.contains(&pattern.label)))
                    },
                ));
            } else {
                let mut families: Vec<&'static str> = Vec::new();
                for pattern in &PATTERNS {
                    let name = family(pattern.label);
                    if !families.contains(&name) {
                        families.push(name);
                    }
                }
                inputs.extend(families.into_iter().map(|name| {
                    let on = PATTERNS
                        .iter()
                        .zip(self.patterns)
                        .any(|(pattern, on)| family(pattern.label) == name && on);
                    let default = PATTERNS.iter().any(|pattern| {
                        family(pattern.label) == name && ON_BY_DEFAULT.contains(&pattern.label)
                    });
                    StudyInput::new(
                        family_id(name),
                        name,
                        InputValue::Toggle(on),
                        InputKind::Toggle,
                    )
                    .with_default(InputValue::Toggle(default))
                }));
            }
        }
        inputs
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), StudyError> {
        // A single study whose rule has no trend condition accepts a valid trend rule, which
        // charts and templates saved before it dropped the input hold, and ignores it.
        if id == "trend" && !self.reads_trend() {
            return if self.trend_input().accepts(&value) {
                Ok(())
            } else {
                Err(StudyError::invalid_input(id))
            };
        }
        if self.only.is_none() {
            let side = id
                .strip_prefix("patterns [")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|k| k.parse::<usize>().ok())
                .filter(|&k| k < PATTERNS.len());
            let members: Vec<usize> = match side {
                Some(k) => vec![k],
                None => (0..PATTERNS.len())
                    .filter(|&k| family_id(family(PATTERNS[k].label)) == id)
                    .collect(),
            };
            if !members.is_empty() {
                let InputValue::Toggle(on) = value else {
                    return Err(StudyError::invalid_input(id));
                };
                // A side toggle, as studies saved before family toggles hold, keeps them.
                self.sided |= side.is_some();
                for k in members {
                    self.patterns[k] = on;
                }
                self.calculate(&[]);
                return Ok(());
            }
        }
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| StudyError::UnknownInput(id.into()))?;
        if !schema.accepts(&value) {
            return Err(StudyError::invalid_input(id));
        }
        match (id, value) {
            ("trend", InputValue::Choice(k)) => self.trend = TRENDS[k],
            ("pattern_type", InputValue::Choice(k)) => self.pattern_type = TYPES[k],
            ("recent_labels", InputValue::Toggle(on)) => self.recent_labels = on,
            ("atr_ready", InputValue::Toggle(on)) => self.atr_ready = on,
            (Self::BODY_AVERAGE_ID, InputValue::Choice(k)) => self.first_body = k == 0,
            (Self::LABEL_OFFSET_ID, InputValue::Toggle(on)) => self.atr_marks = on,
            (Self::BACKGROUND_REVEAL_ID, InputValue::Toggle(on)) => self.trailing_tint = on,
            ("consecutive_candles", InputValue::Toggle(on)) => self.consecutive = on,
            _ => return Err(StudyError::UnknownInput(id.into())),
        }
        self.calculate(&[]);
        Ok(())
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        if self.only.is_some() && line == BACKGROUND {
            return crate::studies::PlotStyle {
                color: self.background,
                width: 1.0,
                pattern: crate::model::LineStyle::Solid,
                plot_type: crate::studies::PlotType::BackgroundColor,
                visible: true,
            };
        }
        let line = self.combined_line(line);
        crate::studies::PlotStyle {
            color: self.colors[line.min(2)],
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: match line {
                0 => crate::studies::PlotType::TriangleUp,
                1 => crate::studies::PlotType::TriangleDown,
                _ if self
                    .only
                    .is_some_and(|k| POINTER_MARKS.contains(&PATTERNS[k].label)) =>
                {
                    crate::studies::PlotType::TriangleUp
                }
                _ => crate::studies::PlotType::Circles,
            },
            visible: true,
        }
    }

    fn plot_color_only(&self, line: usize) -> bool {
        self.only.is_some() && line == BACKGROUND
    }

    fn plot_shape_side(&self, line: usize) -> crate::studies::ShapeSide {
        // Bullish and neutral marks hold the bar's low, bearish ones its high.
        if self.combined_line(line) == 1 {
            crate::studies::ShapeSide::Above
        } else {
            crate::studies::ShapeSide::Below
        }
    }

    fn plot_label_colors(&self, line: usize) -> Option<(Color32, Color32)> {
        self.colors
            .get(self.combined_line(line))
            .map(|&color| (color, Color32::WHITE))
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        let text: Vec<&str> = self.labelled(line, bar).iter().map(|p| p.abbr).collect();
        (!text.is_empty()).then(|| text.join("\n"))
    }

    fn plot_tooltip(&self, line: usize, bar: usize) -> Option<String> {
        let names: Vec<String> = self
            .labelled(line, bar)
            .iter()
            .map(|p| format!("{}\n{}", p.label, p.rule))
            .collect();
        (!names.is_empty()).then(|| names.join("\n\n"))
    }

    fn name(&self) -> &str {
        self.only
            .map_or("All Candlestick Patterns", |k| PATTERNS[k].label)
    }

    fn desc(&self) -> &str {
        // A label contains " - ", the picker's full-name separator, so use only the rule here.
        self.only.map_or(
            "All Candlestick Patterns - Japanese candlestick patterns with a trend filter",
            |k| PATTERNS[k].rule,
        )
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let len = self.values.len();
        let start = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        self.formed.truncate(start);
        let dropped = self
            .spans
            .get(start..)
            .into_iter()
            .flatten()
            .flatten()
            .copied()
            .min();
        self.spans.truncate(start);
        let kept = self.labels.partition_point(|&(bar, _, _)| bar < start);
        self.labels.truncate(kept);
        let own = self.only.map(|k| PATTERNS[k].side.line());
        let shown = self.shown();
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let at = state.next;
                state.next += 1;
                if !usable(bar) {
                    self.spans.push(None);
                    self.formed.push(0);
                    return IndicatorValue::None;
                }
                // The true range reads the previous source bar's close only when that bar was
                // usable; after a gap it is the candle's own range.
                let adjacent = state
                    .sources
                    .back()
                    .is_some_and(|&previous| previous + 1 == at);
                state.closes.push_back(bar.close);
                let previous_close = state
                    .closes
                    .len()
                    .checked_sub(2)
                    .filter(|_| adjacent)
                    .map(|i| state.closes[i]);
                let range = bar.high - bar.low;
                let true_range = previous_close.map_or(range, |close| {
                    range
                        .max((bar.high - close).abs())
                        .max((bar.low - close).abs())
                });
                state.atr = match state.atr {
                    Some(atr) => {
                        Some(true_range / MARK_ATR as f64 + (1.0 - 1.0 / MARK_ATR as f64) * atr)
                    }
                    None => {
                        state.ranges += 1;
                        state.range_sum += true_range;
                        (state.ranges == MARK_ATR).then(|| state.range_sum / MARK_ATR as f64)
                    }
                };
                if state.closes.len() > 200 {
                    state.closes.pop_front();
                }
                let sma = |period| {
                    if state.closes.len() < period {
                        f64::NAN
                    } else {
                        state
                            .closes
                            .iter()
                            .skip(state.closes.len() - period)
                            .sum::<f64>()
                            / period as f64
                    }
                };
                let (down, up) = match self.trend {
                    PatternTrend::Sma50 => {
                        let mean = sma(50);
                        (bar.close < mean, bar.close > mean)
                    }
                    PatternTrend::Sma50Sma200 => {
                        let (fast, slow) = (sma(50), sma(200));
                        (
                            bar.close < fast && fast < slow,
                            bar.close > fast && fast > slow,
                        )
                    }
                    PatternTrend::NoDetection => (true, true),
                };
                let body = (bar.close - bar.open).abs();
                state.bodies.push_back(body);
                if state.bodies.len() > BODY_AVERAGE {
                    state.bodies.pop_front();
                }
                let average = if self.first_body {
                    let next = match state.average {
                        Some(previous) => {
                            previous + (2.0 / (BODY_AVERAGE + 1) as f64) * (body - previous)
                        }
                        None => body,
                    };
                    // Finite OHLC can still overflow when the body is subtracted.
                    if next.is_finite() {
                        state.average = Some(next);
                    }
                    state.average.unwrap_or(f64::NAN)
                } else {
                    let average = match state.average {
                        Some(previous) => {
                            previous + (2.0 / (BODY_AVERAGE + 1) as f64) * (body - previous)
                        }
                        None if state.bodies.len() == BODY_AVERAGE => {
                            if state.bodies.iter().all(|v| v.is_finite()) {
                                state.bodies.iter().sum::<f64>() / BODY_AVERAGE as f64
                            } else {
                                f64::NAN
                            }
                        }
                        None => f64::NAN,
                    };
                    if state.bodies.len() == BODY_AVERAGE {
                        state.average = Some(average);
                    }
                    average
                };
                state.sources.push_back(at);
                state.candles.push_back(Candle {
                    open: bar.open,
                    high: bar.high,
                    low: bar.low,
                    close: bar.close,
                    average,
                    down,
                    up,
                });
                let max_bars = PATTERNS.iter().map(|pattern| pattern.bars).max().unwrap();
                if state.candles.len() > max_bars {
                    state.candles.pop_front();
                    state.sources.pop_front();
                }
                let candles = state.candles.make_contiguous();
                let mut formed = 0;
                for (bit, pattern) in PATTERNS.iter().enumerate() {
                    if self.only.is_none_or(|k| k == bit)
                        && candles.len() >= pattern.bars
                        // A formation over a skipped source bar is not consecutive.
                        && (!self.consecutive
                            || state.sources[state.sources.len() - pattern.bars] + pattern.bars - 1
                                == at)
                        && (pattern.found)(&candles[candles.len() - pattern.bars..])
                    {
                        formed |= 1 << bit;
                    }
                }
                self.formed.push(formed);
                let bits = formed & shown;
                self.spans.push(
                    self.only
                        .filter(|&k| bits >> k & 1 == 1)
                        .map(|k| state.sources[state.sources.len() - PATTERNS[k].bars]),
                );
                let found = |side| {
                    PATTERNS
                        .iter()
                        .enumerate()
                        .any(|(bit, pattern)| bits >> bit & 1 == 1 && pattern.side == side)
                };
                let (bull, bear, neutral) = (found(Bullish), found(Bearish), found(Neutral));
                let offset = state
                    .atr
                    .filter(|_| self.atr_marks)
                    .map(|atr| MARK_OFFSET * atr);
                let beyond = |edge: f64, sign: f64| {
                    offset
                        .map(|o| edge + sign * o)
                        .filter(|v| v.is_finite())
                        .unwrap_or(edge)
                };
                let marks = [
                    if bull {
                        beyond(bar.low, -1.0)
                    } else {
                        f64::NAN
                    },
                    if bear {
                        beyond(bar.high, 1.0)
                    } else {
                        f64::NAN
                    },
                    if neutral {
                        beyond(bar.low, -1.0)
                    } else {
                        f64::NAN
                    },
                ];
                // A single study draws only its side's line.
                match own {
                    Some(line) => {
                        let mark = if !self.atr_ready || state.atr.is_some() {
                            marks[line]
                        } else {
                            f64::NAN
                        };
                        if mark.is_finite() {
                            self.labels.push((at, 0, mark));
                        }
                        IndicatorValue::Multiple(vec![mark, f64::NAN])
                    }
                    None => {
                        // Each side's caption counts as one label, in line order within a bar.
                        for (line, &mark) in marks.iter().enumerate() {
                            if mark.is_finite() {
                                self.labels.push((at, line, mark));
                            }
                        }
                        IndicatorValue::Multiple(marks.to_vec())
                    }
                }
            });
        if self.recent_labels {
            let cut = self.labels.len().saturating_sub(RECENT_LABELS);
            let first = self.labels.get(cut).map_or(0, |&(bar, _, _)| bar);
            // Earlier labels stay hidden; only changed limits and recalculated bars need work.
            let lowest = self.shown_from.min(first).min(start);
            let from = self.labels.partition_point(|&(bar, _, _)| bar < lowest);
            for (k, &(bar, line, mark)) in self.labels.iter().enumerate().skip(from) {
                self.values
                    .set_value(line, bar, if k >= cut { mark } else { f64::NAN });
            }
            self.shown_from = first;
        }
        if let Some(k) = self.only {
            let reveal = if self.trailing_tint {
                PATTERNS[k].bars - 1
            } else {
                0
            };
            // Bars a later bar can reveal, and bars tinted by a pattern found from `start` on.
            let from = self.spans[start..]
                .iter()
                .flatten()
                .copied()
                .chain(dropped)
                .min()
                .map_or(start, |first| first.min(start))
                .min(start.saturating_sub(reveal));
            for bar in from..start {
                self.values.set_value(BACKGROUND, bar, f64::NAN);
            }
            let shown = data.len().saturating_sub(reveal);
            for end in from..self.spans.len() {
                if let Some(first) = self.spans[end] {
                    for bar in (first..=end).filter(|&bar| bar < shown && usable(&data[bar])) {
                        self.values.set_value(BACKGROUND, bar, data[bar].close);
                    }
                }
            }
        }
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn alert_conditions(&self) -> Vec<String> {
        if self.only.is_some() {
            vec!["New pattern detected".into()]
        } else {
            PATTERNS
                .iter()
                .map(|pattern| pattern.label.to_owned())
                .collect()
        }
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let pattern = match self.only {
            Some(index) if condition == 0 => index,
            Some(_) => return None,
            None => condition,
        };
        PATTERNS.get(pattern)?;
        Some(self.formed.get(bar)? >> pattern & 1 == 1)
    }

    // A single study's only condition names its pattern; the combined study's carry none.
    fn alert_condition_message(&self, condition: usize) -> Option<String> {
        let k = self.only.filter(|_| condition == 0)?;
        Some(format!("New {} pattern detected", PATTERNS[k].label))
    }

    // A mark's value only places its shape at the bar's high or low, so it is no reading.
    fn legend_lines(&self) -> Vec<usize> {
        Vec::new()
    }

    fn plot_tagged(&self, _line: usize) -> bool {
        false
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        match self.only {
            Some(k) => vec![self.colors[PATTERNS[k].side.line()], self.background],
            None => self.colors.to_vec(),
        }
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (line, color) in colors.into_iter().take(self.line_count()).enumerate() {
            if self.only.is_some() && line == BACKGROUND {
                self.background = color;
            } else {
                let slot = self.combined_line(line);
                self.colors[slot] = color;
            }
        }
    }

    fn line_names(&self) -> Vec<String> {
        let names = ["Bullish", "Bearish", "Neutral"];
        match self.only {
            Some(k) => vec![names[PATTERNS[k].side.line()].into(), "Background".into()],
            None => names.map(String::from).into(),
        }
    }

    // A side holds values only while the pattern type marks it and one of its patterns is on.
    fn alert_outputs(&self) -> Vec<(usize, String)> {
        self.line_names()
            .into_iter()
            .enumerate()
            .filter(|(line, _)| {
                if self.only.is_some() && *line == BACKGROUND {
                    return false;
                }
                let side = [Bullish, Bearish, Neutral][self.combined_line(*line)];
                self.pattern_type.marks(side)
                    && PATTERNS
                        .iter()
                        .zip(self.patterns)
                        .any(|(pattern, on)| on && pattern.side == side)
            })
            .collect()
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    type Ohlc = (f64, f64, f64, f64);
    /// Label, line, abbreviation, bars that form the pattern and near misses.
    type Case = (
        &'static str,
        usize,
        &'static str,
        &'static [Ohlc],
        &'static [&'static [Ohlc]],
    );

    /// Bars of body 1 through `closes`, each opening one point away from its close.
    fn walk(closes: impl IntoIterator<Item = f64>) -> Vec<Bar> {
        let mut prev: Option<f64> = None;
        closes
            .into_iter()
            .map(|close| {
                let open = prev.unwrap_or(close - 1.0);
                prev = Some(close);
                let (top, bottom) = (open.max(close), open.min(close));
                Bar::new(Utc::now(), open, top + 0.25, bottom - 0.25, close, 1.0)
            })
            .collect()
    }

    /// The last bar's text from the factory study for `label`, or all patterns for an empty
    /// label, under `trend`.
    fn text(
        trend: PatternTrend,
        before: &[Bar],
        bars: &[Ohlc],
        label: &str,
        line: usize,
    ) -> Option<String> {
        use crate::studies::{IndicatorFactory, InputValue};

        let mut data = before.to_vec();
        data.extend(
            bars.iter()
                .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.0)),
        );
        let name = if label.is_empty() {
            "All Candlestick Patterns"
        } else {
            label
        };
        let mut study: Box<dyn Indicator> = if label.is_empty() {
            Box::new(CandlestickPatterns::new(trend))
        } else {
            IndicatorFactory::new().create(name).unwrap()
        };
        let rule = TRENDS.iter().position(|&rule| rule == trend).unwrap();
        study.set_input("trend", InputValue::Choice(rule)).unwrap();
        // These formations follow short histories, labelled before ATR(30) is ready.
        if !label.is_empty() {
            study
                .set_input("atr_ready", InputValue::Toggle(false))
                .unwrap();
        }
        study.calculate(&data);
        let line = if label.is_empty() { line } else { 0 };
        study.plot_text(line, data.len() - 1)
    }

    #[rustfmt::skip]
    const CASES: [Case; 44] = [
        ("Abandoned Baby - Bearish", 1, "AB",
            &[(100.0, 103.0, 99.5, 102.5), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.25, 100.0, 100.5)],
            &[&[(100.0, 103.0, 99.5, 102.5), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.5, 100.0, 100.5)]]),
        ("Abandoned Baby - Bullish", 0, "AB",
            &[(102.5, 103.0, 99.5, 100.0), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.25, 102.0)],
            &[&[(102.5, 103.0, 99.5, 100.0), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.0, 102.0)]]),
        ("Dark Cloud Cover - Bearish", 1, "DCC",
            &[(100.0, 103.5, 99.5, 103.0), (104.0, 104.5, 101.0, 101.25)],
            &[&[(100.0, 103.5, 99.5, 103.0), (104.0, 104.5, 101.5, 101.75)]]),
        ("Doji", 2, "D", &[(100.0, 102.0, 98.0, 100.0625)], &[&[(100.0, 102.0, 98.0, 100.5)]]),
        ("Doji Star - Bearish", 1, "DS",
            &[(100.0, 103.25, 99.75, 103.0), (103.5, 104.5, 102.5, 103.5625)],
            &[&[(100.0, 103.25, 99.75, 103.0), (102.75, 103.75, 101.75, 102.8125)]]),
        ("Doji Star - Bullish", 0, "DS",
            &[(103.0, 103.25, 99.75, 100.0), (99.5, 100.5, 98.5, 99.4375)],
            &[&[(103.0, 103.25, 99.75, 100.0), (100.25, 101.25, 99.25, 100.1875)]]),
        ("Downside Tasuki Gap - Bearish", 1, "DTG",
            &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 100.25, 98.75, 99.75)],
            &[&[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 100.5, 98.75, 100.25)],
              &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (100.0, 100.25, 99.5, 99.75)]]),
        ("Dragonfly Doji - Bullish", 0, "DD",
            &[(100.0, 100.0625, 96.0, 100.0625)], &[&[(100.0, 100.5, 96.0, 100.0625)]]),
        ("Engulfing - Bearish", 1, "BE",
            &[(100.5, 101.25, 100.25, 101.0), (101.25, 101.5, 99.75, 100.0)],
            &[&[(100.5, 101.25, 100.25, 101.0), (100.75, 101.0, 99.25, 99.5)]]),
        ("Engulfing - Bullish", 0, "BE",
            &[(101.0, 101.25, 100.25, 100.5), (100.25, 101.75, 100.0, 101.5)],
            &[&[(101.0, 101.25, 100.25, 100.5), (100.75, 102.0, 100.5, 102.0)]]),
        ("Evening Doji Star - Bearish", 1, "EDS",
            &[(100.0, 104.25, 99.75, 104.0), (105.0, 106.0, 104.5, 105.0625), (104.5, 104.75, 101.0, 101.5)],
            &[&[(100.0, 104.25, 99.75, 104.0), (105.0, 106.0, 104.5, 105.5), (104.5, 104.75, 101.0, 101.5)]]),
        ("Evening Star - Bearish", 1, "ES",
            &[(100.0, 104.25, 99.75, 104.0), (105.0, 106.0, 104.5, 105.5), (104.5, 104.75, 101.0, 101.5)],
            &[&[(100.0, 104.25, 99.75, 104.0), (105.0, 106.0, 104.5, 105.5), (104.5, 104.75, 102.0, 102.25)]]),
        ("Falling Three Methods - Bearish", 1, "FTM",
            &[(104.0, 104.5, 99.5, 100.0), (101.0, 101.75, 100.75, 101.5), (101.0, 101.75, 100.75, 101.5),
              (101.0, 101.75, 100.75, 101.5), (101.5, 101.75, 98.5, 99.0)],
            &[&[(104.0, 104.5, 99.5, 100.0), (101.0, 101.75, 100.75, 101.5), (101.0, 101.75, 100.75, 101.5),
              (101.0, 101.75, 100.75, 101.5), (101.5, 101.75, 100.0, 100.25)]]),
        ("Falling Window - Bearish", 1, "FW",
            &[(101.0, 101.5, 99.5, 100.0), (99.0, 99.25, 98.0, 98.5)],
            &[&[(101.0, 101.5, 99.5, 100.0), (99.0, 99.5, 98.0, 98.5)]]),
        ("Gravestone Doji - Bearish", 1, "GD",
            &[(100.0, 104.0, 100.0, 100.0625)], &[&[(100.0, 104.0, 99.5, 100.0625)]]),
        ("Hammer - Bullish", 0, "H", &[(100.0, 100.5, 98.0, 100.5)], &[&[(100.0, 100.75, 98.0, 100.5)]]),
        ("Hanging Man - Bearish", 1, "HM", &[(100.0, 100.5, 98.0, 100.5)], &[&[(100.0, 100.75, 98.0, 100.5)]]),
        ("Harami - Bearish", 1, "BH",
            &[(100.0, 104.5, 99.5, 104.0), (102.5, 103.0, 101.5, 102.0)],
            &[&[(100.0, 104.5, 99.5, 104.0), (102.5, 104.25, 101.5, 102.0)]]),
        ("Harami - Bullish", 0, "BH",
            &[(104.0, 104.5, 99.5, 100.0), (101.5, 103.0, 101.0, 102.0)],
            &[&[(104.0, 104.5, 99.5, 100.0), (101.5, 103.0, 99.75, 102.0)]]),
        ("Harami Cross - Bearish", 1, "HC",
            &[(100.0, 104.5, 99.5, 104.0), (102.0, 103.0, 101.0, 102.0625)],
            &[&[(100.0, 104.5, 99.5, 104.0), (102.0, 103.0, 101.0, 102.25)]]),
        ("Harami Cross - Bullish", 0, "HC",
            &[(104.0, 104.5, 99.5, 100.0), (102.0, 103.0, 101.0, 102.0625)],
            &[&[(104.0, 104.5, 99.5, 100.0), (102.0, 103.0, 101.0, 102.25)]]),
        ("Inverted Hammer - Bullish", 0, "IH", &[(100.0, 102.5, 100.0, 100.5)], &[&[(100.0, 102.5, 99.75, 100.5)]]),
        ("Kicking - Bearish", 1, "K",
            &[(105.0, 107.0, 105.0, 107.0), (104.0, 104.0, 102.0, 102.0)],
            &[&[(105.0, 107.0, 105.0, 107.0), (105.0, 105.0, 103.0, 103.0)]]),
        ("Kicking - Bullish", 0, "K",
            &[(104.0, 104.0, 102.0, 102.0), (105.0, 107.0, 105.0, 107.0)],
            &[&[(104.0, 104.0, 102.0, 102.0), (104.0, 106.0, 104.0, 106.0)]]),
        ("Long Lower Shadow - Bullish", 0, "LLS", &[(100.0, 100.5, 96.0, 100.25)], &[&[(100.0, 101.0, 97.0, 100.25)]]),
        ("Long Upper Shadow - Bearish", 1, "LUS", &[(100.0, 104.0, 99.5, 99.75)], &[&[(100.0, 103.0, 99.0, 99.75)]]),
        ("Marubozu Black - Bearish", 1, "MB", &[(102.0, 102.0, 100.0, 100.0)], &[&[(102.0, 102.0, 99.75, 100.0)]]),
        ("Marubozu White - Bullish", 0, "MW", &[(100.0, 102.0, 100.0, 102.0)], &[&[(100.0, 102.25, 100.0, 102.0)]]),
        ("Morning Doji Star - Bullish", 0, "MDS",
            &[(104.0, 104.25, 99.75, 100.0), (98.5, 99.5, 98.0, 98.5625), (99.5, 103.0, 99.25, 102.5)],
            &[&[(104.0, 104.25, 99.75, 100.0), (99.0, 99.5, 98.0, 98.5), (99.5, 103.0, 99.25, 102.5)]]),
        ("Morning Star - Bullish", 0, "MS",
            &[(104.0, 104.25, 99.75, 100.0), (99.0, 99.5, 98.0, 98.5), (99.5, 103.0, 99.25, 102.5)],
            &[&[(104.0, 104.25, 99.75, 100.0), (99.0, 99.5, 98.0, 98.5), (99.5, 102.0, 99.25, 101.75)]]),
        ("On Neck - Bearish", 1, "ON",
            &[(104.0, 104.5, 99.75, 100.0), (99.0, 100.0, 98.75, 99.75)],
            &[&[(104.0, 104.5, 99.75, 100.0), (99.0, 100.5, 98.75, 100.25)]]),
        ("Piercing - Bullish", 0, "P",
            &[(103.0, 103.5, 99.5, 100.0), (99.0, 102.0, 98.5, 101.75)],
            &[&[(103.0, 103.5, 99.5, 100.0), (99.0, 102.0, 98.5, 101.25)]]),
        ("Rising Three Methods - Bullish", 0, "RTM",
            &[(100.0, 104.5, 99.5, 104.0), (103.0, 103.25, 102.25, 102.5), (103.0, 103.25, 102.25, 102.5),
              (103.0, 103.25, 102.25, 102.5), (102.5, 105.25, 102.25, 105.0)],
            &[&[(100.0, 104.5, 99.5, 104.0), (103.0, 103.25, 102.25, 102.5), (103.0, 103.25, 102.25, 102.5),
              (103.0, 103.25, 102.25, 102.5), (102.5, 104.0, 102.25, 103.75)]]),
        ("Rising Window - Bullish", 0, "RW",
            &[(100.0, 101.5, 99.5, 101.0), (102.0, 103.0, 101.75, 102.5)],
            &[&[(100.0, 101.5, 99.5, 101.0), (102.0, 103.0, 101.5, 102.5)]]),
        ("Shooting Star - Bearish", 1, "SS", &[(100.0, 102.5, 100.0, 100.5)], &[&[(100.0, 102.5, 99.75, 100.5)]]),
        ("Spinning Top Black", 2, "STB", &[(100.5, 102.0, 98.0, 100.0)], &[&[(100.5, 101.75, 98.0, 100.0)]]),
        ("Spinning Top White", 2, "STW", &[(100.0, 102.0, 98.0, 100.5)], &[&[(100.0, 101.75, 98.0, 100.5)]]),
        ("Three Black Crows - Bearish", 1, "3BC",
            &[(104.0, 104.5, 102.0, 102.0), (103.0, 103.5, 101.0, 101.0), (102.0, 102.5, 100.0, 100.0)],
            &[&[(104.0, 104.5, 102.0, 102.0), (103.0, 103.5, 101.0, 101.0), (102.0, 102.5, 99.5, 100.0)]]),
        ("Three White Soldiers - Bullish", 0, "3WS",
            &[(100.0, 102.0, 99.5, 102.0), (101.0, 103.0, 100.5, 103.0), (102.0, 104.0, 101.5, 104.0)],
            &[&[(100.0, 102.0, 99.5, 102.0), (101.0, 103.0, 100.5, 103.0), (102.0, 104.5, 101.5, 104.0)]]),
        ("Tri-Star - Bearish", 1, "3S",
            &[(100.0, 101.0, 99.0, 100.0), (102.0, 103.0, 101.0, 102.0), (100.0, 101.0, 99.0, 100.0)],
            &[&[(100.0, 101.0, 99.0, 100.0), (100.0, 101.0, 99.0, 100.0), (100.0, 101.0, 99.0, 100.0)]]),
        ("Tri-Star - Bullish", 0, "3S",
            &[(100.0, 101.0, 99.0, 100.0), (98.0, 99.0, 97.0, 98.0), (100.0, 101.0, 99.0, 100.0)],
            &[&[(100.0, 101.0, 99.0, 100.0), (100.0, 101.0, 99.0, 100.0), (100.0, 101.0, 99.0, 100.0)]]),
        ("Tweezer Bottom - Bullish", 0, "TB",
            &[(103.0, 103.25, 99.5, 100.0), (100.0, 101.5, 99.5, 101.0)],
            &[&[(103.0, 103.25, 99.5, 100.0), (100.0, 101.5, 99.25, 101.0)]]),
        ("Tweezer Top - Bearish", 1, "TT",
            &[(100.0, 103.5, 99.75, 103.0), (103.0, 103.5, 101.5, 102.0)],
            &[&[(100.0, 103.5, 99.75, 103.0), (103.0, 103.75, 101.5, 102.0)]]),
        ("Upside Tasuki Gap - Bullish", 0, "UTG",
            &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.25, 104.0, 104.25)],
            &[&[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.25, 103.5, 103.75)],
              &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.0, 104.5, 103.75, 104.25)]]),
    ];

    const LABEL_CASES: [(&str, &str); 19] = [
        ("Evening Star - Bearish", "ES"),
        ("Falling Three Methods - Bearish", "FTM"),
        ("Falling Window - Bearish", "FW"),
        ("Gravestone Doji - Bearish", "GD"),
        ("Hammer - Bullish", "H"),
        ("Hanging Man - Bearish", "HM"),
        ("Harami - Bearish", "BH"),
        ("Harami - Bullish", "BH"),
        ("Harami Cross - Bearish", "HC"),
        ("Harami Cross - Bullish", "HC"),
        ("Inverted Hammer - Bullish", "IH"),
        ("Kicking - Bearish", "K"),
        ("Rising Window - Bullish", "RW"),
        ("Shooting Star - Bearish", "SS"),
        ("Spinning Top Black", "STB"),
        ("Spinning Top White", "STW"),
        ("Three Black Crows - Bearish", "3BC"),
        ("Three White Soldiers - Bullish", "3WS"),
        ("Tri-Star - Bearish", "3S"),
    ];

    fn candle((o, h, l, c): Ohlc) -> Bar {
        Bar::new(Utc::now(), o, h, l, c, 1.0)
    }

    fn separator() -> Bar {
        candle((100.0, 101.25, 99.75, 101.0))
    }

    fn single(label: &str) -> Box<dyn Indicator> {
        let mut study = crate::studies::IndicatorFactory::new()
            .create(label)
            .unwrap();
        if study.inputs().iter().any(|input| input.id == "trend") {
            study.set_input("trend", InputValue::Choice(2)).unwrap();
        }
        study
    }

    /// Sixty isolated formations, with ten ordinary candles between each pair.
    fn repeated(label: &str) -> (Vec<Bar>, Vec<usize>) {
        let formation = CASES.iter().find(|row| row.0 == label).unwrap().3;
        let mut data = walk((0..60).map(|i| 100.0 + f64::from(i % 2)));
        let mut completions = Vec::new();
        for _ in 0..60 {
            data.extend(formation.iter().copied().map(candle));
            completions.push(data.len() - 1);
            data.extend(std::iter::repeat_with(separator).take(10));
        }
        (data, completions)
    }

    fn same_as_fresh(study: &dyn Indicator, data: &[Bar]) {
        let mut fresh = crate::studies::StudyTemplate::from_study(study)
            .create()
            .unwrap();
        fresh.calculate(data);
        assert_eq!(
            format!("{:?}", study.values()),
            format!("{:?}", fresh.values()),
            "{}",
            study.name()
        );
        for bar in 0..data.len() {
            assert_eq!(study.alert_condition(0, bar), fresh.alert_condition(0, bar));
            assert_eq!(study.plot_text(0, bar), fresh.plot_text(0, bar));
            assert_eq!(study.plot_tooltip(0, bar), fresh.plot_tooltip(0, bar));
        }
    }

    /// Expired labels disappear together with their marks and hover targets, keeping detections
    /// and Background. Live withdrawal brings the oldest retained label back.
    #[test]
    fn single_patterns_keep_their_fifty_latest_labels() {
        use crate::studies::StudyTemplate;
        for (label, abbr) in LABEL_CASES {
            let (data, completions) = repeated(label);
            let n = CASES.iter().find(|row| row.0 == label).unwrap().3.len();
            let mut study = single(label);
            study.calculate(&data);
            for bar in 0..data.len() {
                assert_eq!(
                    study.alert_condition(0, bar),
                    Some(completions.contains(&bar)),
                    "{label}: {bar}"
                );
                let tinted = completions
                    .iter()
                    .any(|&end| (end + 1 - n..=end).contains(&bar));
                assert_eq!(
                    study.values().value(1, bar).is_some(),
                    tinted,
                    "{label}: tint {bar}"
                );
            }
            for (k, &bar) in completions.iter().enumerate() {
                assert_eq!(
                    study.values().value(0, bar).is_some(),
                    k >= 10,
                    "{label}: mark {k}"
                );
                assert_eq!(
                    study.plot_text(0, bar).as_deref(),
                    (k >= 10).then_some(abbr),
                    "{label}: text {k}"
                );
                assert_eq!(
                    study.plot_tooltip(0, bar).is_some(),
                    k >= 10,
                    "{label}: hover {k}"
                );
            }
            let shown = |study: &dyn Indicator, len: usize| {
                (0..len)
                    .filter(|&bar| study.values().value(0, bar).is_some())
                    .collect::<Vec<_>>()
            };
            let anchors: Vec<_> = completions[10..]
                .iter()
                .map(|&bar| study.values().value(0, bar).unwrap())
                .collect();
            for limited in [true, false] {
                study
                    .set_input("recent_labels", InputValue::Toggle(limited))
                    .unwrap();
                let json =
                    serde_json::to_string(&StudyTemplate::from_study(study.as_ref())).unwrap();
                let mut restored = serde_json::from_str::<StudyTemplate>(&json)
                    .unwrap()
                    .create()
                    .unwrap();
                restored.calculate(&data);
                assert_eq!(
                    shown(restored.as_ref(), data.len()),
                    completions[if limited { 10 } else { 0 }..],
                    "{label}: restored"
                );
                for (&bar, &anchor) in completions[10..].iter().zip(&anchors) {
                    assert_eq!(
                        restored.values().value(0, bar),
                        Some(anchor),
                        "{label}: retained anchor {bar}"
                    );
                }
            }
            study
                .set_input("recent_labels", InputValue::Toggle(true))
                .unwrap();
            study.calculate(&data);
            let mut appended = data.clone();
            let formation = CASES.iter().find(|row| row.0 == label).unwrap().3;
            appended.extend(formation.iter().copied().map(candle));
            study.update(&appended, data.len());
            let last = appended.len() - 1;
            assert_eq!(
                shown(study.as_ref(), appended.len()),
                completions[11..]
                    .iter()
                    .copied()
                    .chain([last])
                    .collect::<Vec<_>>(),
                "{label}: append"
            );
            same_as_fresh(study.as_ref(), &appended);
            appended[last] = separator();
            study.update(&appended, last);
            assert_eq!(
                shown(study.as_ref(), appended.len()),
                completions[10..],
                "{label}: withdrawal"
            );
            same_as_fresh(study.as_ref(), &appended);
            let mut corrected = data.clone();
            corrected[completions[30]] = separator();
            study.update(&corrected, completions[30]);
            let expected: Vec<_> = completions[9..]
                .iter()
                .copied()
                .filter(|&bar| bar != completions[30])
                .collect();
            assert_eq!(
                shown(study.as_ref(), corrected.len()),
                expected,
                "{label}: correction"
            );
            same_as_fresh(study.as_ref(), &corrected);
        }
    }

    /// ATR(30) first exists on usable candle 30; earlier detections keep their alerts and tint
    /// but never acquire a label retroactively.
    /// All Candlestick Patterns keeps its 50 latest labels, counting each side's label on a bar
    /// once; detections stay, and saves from before the limit keep every label.
    #[test]
    fn all_candlestick_patterns_keep_their_fifty_latest_labels() {
        use crate::studies::StudyTemplate;
        let doji = PATTERNS.iter().position(|p| p.label == "Doji").unwrap();
        let (data, completions) = repeated("Doji");
        let shown = |study: &dyn Indicator, len: usize| {
            (0..len)
                .filter(|&bar| study.values().value(2, bar).is_some())
                .collect::<Vec<_>>()
        };
        let mut study = CandlestickPatterns::default().with_patterns(|label| label == "Doji");
        study.calculate(&data);
        for (k, &bar) in completions.iter().enumerate() {
            assert_eq!(study.alert_condition(doji, bar), Some(true), "{k}");
            assert_eq!(study.values().value(2, bar).is_some(), k >= 10, "mark {k}");
            let text = study.plot_text(2, bar);
            assert_eq!(text.as_deref(), (k >= 10).then_some("D"), "text {k}");
            assert_eq!(study.plot_tooltip(2, bar).is_some(), k >= 10, "hover {k}");
        }
        let mut unlimited = study.clone();
        unlimited
            .set_input("recent_labels", InputValue::Toggle(false))
            .unwrap();
        unlimited.calculate(&data);
        assert_eq!(shown(&unlimited, data.len()), completions);
        // Saved before the limit: every label.
        let mut older = StudyTemplate::from_study(&study);
        older.inputs.retain(|(id, _)| id != "recent_labels");
        let mut restored = older.create().unwrap();
        let input = restored
            .inputs()
            .into_iter()
            .find(|input| input.id == "recent_labels")
            .unwrap();
        assert_eq!(input.value, InputValue::Toggle(false));
        restored.calculate(&data);
        assert_eq!(shown(restored.as_ref(), data.len()), completions);
        // A new label hides the oldest shown one; withdrawing it brings that one back.
        let mut appended = data.clone();
        let formation = CASES.iter().find(|row| row.0 == "Doji").unwrap().3;
        appended.extend(formation.iter().copied().map(candle));
        study.update(&appended, data.len());
        let last = appended.len() - 1;
        let expected: Vec<_> = completions[11..].iter().copied().chain([last]).collect();
        assert_eq!(shown(&study, appended.len()), expected, "append");
        same_as_fresh(&study, &appended);
        appended[last] = separator();
        study.update(&appended, last);
        assert_eq!(
            shown(&study, appended.len()),
            completions[10..],
            "withdrawal"
        );
        same_as_fresh(&study, &appended);

        // Thirteen Tri-Stars give 39 Doji labels and 13 Tri-Star labels: the two oldest Doji
        // labels are hidden, though no bar of the first formation drops out entirely.
        let mut data = walk((0..60).map(|i| 100.0 + f64::from(i % 2)));
        let mut formations = Vec::new();
        for _ in 0..13 {
            formations.push(data.len());
            for ohlc in [
                (100.0, 101.0, 99.0, 100.0),
                (98.0, 99.0, 97.0, 98.0),
                (100.0, 101.0, 99.0, 100.0),
            ] {
                data.push(candle(ohlc));
            }
            data.extend(std::iter::repeat_with(separator).take(10));
        }
        let mut study = CandlestickPatterns::new(PatternTrend::NoDetection)
            .with_patterns(|label| label == "Doji" || label.starts_with("Tri-Star"));
        study.calculate(&data);
        let labels: Vec<_> = (0..data.len())
            .flat_map(|bar| (0..3).map(move |line| (line, bar)))
            .filter(|&(line, bar)| study.values().value(line, bar).is_some())
            .collect();
        let mut expected: Vec<_> = formations
            .iter()
            .flat_map(|&first| [(2, first), (2, first + 1), (0, first + 2), (2, first + 2)])
            .collect();
        expected.sort_by_key(|&(line, bar)| (bar, line));
        assert_eq!(expected.len(), 52);
        expected.retain(|&label| label != (2, formations[0]) && label != (2, formations[0] + 1));
        assert_eq!(labels, expected);
    }

    #[test]
    fn single_patterns_wait_for_atr_before_labelling() {
        for (label, abbr) in LABEL_CASES {
            let formation = CASES.iter().find(|row| row.0 == label).unwrap().3;
            for (count, gap) in [(29, false), (30, false), (29, true)] {
                let mut data = walk((0..count - formation.len()).map(|i| 100.0 + (i % 2) as f64));
                if gap {
                    data.insert(10, Bar::whitespace(Utc::now()));
                }
                let first = data.len();
                data.extend(formation.iter().copied().map(candle));
                let last = data.len() - 1;
                let ready = count == 30;
                let mut study = single(label);
                study.calculate(&data);
                assert_eq!(study.alert_condition(0, last), Some(true), "{label}");
                assert!(study.values().value(1, first).is_some(), "{label}: tint");
                assert_eq!(
                    study.values().value(0, last).is_some(),
                    ready,
                    "{label}: candle {count}, gap={gap}"
                );
                assert_eq!(
                    study.plot_text(0, last).as_deref(),
                    ready.then_some(abbr),
                    "{label}"
                );
                assert_eq!(study.plot_tooltip(0, last).is_some(), ready, "{label}");
                study.calculate(&data[..last]);
                study.update(&data, last);
                same_as_fresh(study.as_ref(), &data);
                data.push(separator());
                study.update(&data, last + 1);
                assert_eq!(
                    study.plot_text(0, last).is_some(),
                    ready,
                    "{label}: later candle"
                );
                study
                    .set_input("atr_ready", InputValue::Toggle(false))
                    .unwrap();
                study.calculate(&data);
                assert_eq!(
                    study.plot_text(0, last).as_deref(),
                    Some(abbr),
                    "{label}: readiness off"
                );
            }
        }
    }

    /// The label limit applies to the whole history, through panning and either scale direction.
    #[cfg(feature = "widget")]
    #[test]
    fn single_pattern_labels_paint_the_latest_fifty() {
        use crate::model::{BarData, LogicalRange};
        use crate::widget::{
            Chart,
            test_frames::{frame, shapes},
        };
        use chrono::TimeZone;
        use egui::{Context, Event, Shape};
        for (label, abbr) in LABEL_CASES {
            let (mut data, completions) = repeated(label);
            for (i, bar) in data.iter_mut().enumerate() {
                bar.time = Utc.timestamp_opt(1_700_000_000 + i as i64 * 60, 0).unwrap();
            }
            for inverted in [false, true] {
                let ctx = Context::default();
                let mut chart = Chart::new(BarData::from_bars(data.clone()));
                chart.config_mut().show_volume = false;
                chart.price_scale_mut().options_mut().invert_scale = inverted;
                let study = single(label);
                let tint = study.plot_style(1).color;
                let id = chart.add_indicator(study);
                frame(&ctx, &mut chart, 0., vec![Event::PointerGone]);
                for (limited, end, expected) in [
                    (true, data.len(), 50),
                    (true, completions[9] + 2, 0),
                    (false, data.len(), 60),
                ] {
                    chart
                        .indicator_mut(id)
                        .unwrap()
                        .set_input("recent_labels", InputValue::Toggle(limited))
                        .unwrap();
                    assert!(
                        chart.set_visible_logical_range(LogicalRange::new(-0.5, end as f32 - 0.5))
                    );
                    frame(&ctx, &mut chart, 0.1, vec![Event::PointerGone]);
                    let painted = shapes(&ctx, &mut chart, 0.2, vec![Event::PointerGone]);
                    let count = painted.iter().filter(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == abbr && text.galley.job.sections.iter().all(|section| section.format.color == Color32::WHITE))).count();
                    assert_eq!(
                        count, expected,
                        "{label}: inverted={inverted}, limited={limited}, end={end}"
                    );
                    assert!(
                        painted
                            .iter()
                            .any(|shape| matches!(shape, Shape::Rect(rect) if rect.fill == tint)),
                        "{label}: background survives panning"
                    );
                }
            }
        }
    }

    /// Uneven opening bodies distinguish a first-body EMA from a 14-body mean seed.
    #[test]
    fn single_pattern_body_averages_follow_their_seed() {
        use crate::studies::IndicatorFactory;
        let white = (100.0, 100.75, 99.75, 100.5);
        let black = (100.5, 100.75, 99.75, 100.0);
        #[rustfmt::skip]
        let early: &[(&str, &[Ohlc])] = &[
            ("Evening Star - Bearish", &[(99.,100.25,98.75,100.), (100.,104.25,99.75,104.), (105.,106.,104.5,105.5), (104.5,104.75,101.,101.5)]),
            ("Falling Three Methods - Bearish", &[(99.,100.25,98.75,100.), (104.,104.5,99.5,100.), (101.,101.75,100.75,101.5), (101.,101.75,100.75,101.5), (101.,101.75,100.75,101.5), (101.5,101.75,98.5,99.)]),
            ("Hammer - Bullish", &[(100.,102.,100.,102.), (100.,100.5,98.,100.5)]),
            ("Hanging Man - Bearish", &[(100.,102.,100.,102.), (100.,100.5,98.,100.5)]),
            ("Inverted Hammer - Bullish", &[(100.,102.,100.,102.), (100.,102.5,100.,100.5)]),
            ("Harami - Bearish", &[white, (100.,104.5,99.5,104.), (102.5,103.,101.5,102.)]),
            ("Harami - Bullish", &[black, (104.,104.5,99.5,100.), (101.5,103.,101.,102.)]),
            ("Harami Cross - Bearish", &[white, (100.,104.5,99.5,104.), (102.,103.,101.,102.0625)]),
            ("Harami Cross - Bullish", &[black, (104.,104.5,99.5,100.), (102.,103.,101.,102.0625)]),
            ("Kicking - Bearish", &[(99.,100.25,98.75,100.), (105.,108.,105.,108.), (104.,104.,101.,101.)]),
        ];
        #[rustfmt::skip]
        let later: &[(&str, &[Ohlc])] = &[
            ("Marubozu White - Bullish", &[(100.,101.1,100.,101.1)]),
            ("Marubozu Black - Bearish", &[(101.1,101.1,100.,100.)]),
            ("Kicking - Bullish", &[(102.1,102.1,101.,101.), (103.,104.1,103.,104.1)]),
            ("Morning Star - Bullish", &[(102.1,102.2,100.9,101.), (100.5,100.6,100.2,100.4), (100.6,101.7,100.55,101.65)]),
            ("Morning Doji Star - Bullish", &[(102.1,102.2,100.9,101.), (100.4,100.6,100.2,100.41), (100.6,101.7,100.55,101.65)]),
            ("On Neck - Bearish", &[(102.1,102.2,100.9,101.), (100.5,100.95,100.4,100.9)]),
            ("Piercing - Bullish", &[(102.1,102.2,100.9,101.), (100.8,101.9,100.7,101.8)]),
            ("Rising Three Methods - Bullish", &[(100.,101.2,99.9,101.1), (101.,101.05,100.6,100.7), (101.,101.05,100.6,100.7), (101.,101.05,100.6,100.7), (100.7,101.9,100.65,101.85)]),
        ];
        let factory = IndicatorFactory::new();
        for (rows, expected) in [(early, true), (later, false)] {
            for &(name, formation) in rows {
                let mut tuples = if expected {
                    Vec::new()
                } else {
                    let mut history = vec![(90., 100.25, 89.75, 100.)];
                    history.extend(std::iter::repeat_n((100., 101.25, 99.75, 101.), 29));
                    history
                };
                tuples.extend_from_slice(formation);
                let data: Vec<_> = tuples
                    .iter()
                    .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.))
                    .collect();
                for mean_seed in [false, true] {
                    let mut study = factory.create(name).unwrap();
                    if study.inputs().iter().any(|i| i.id == "trend") {
                        study.set_input("trend", InputValue::Choice(2)).unwrap();
                    }
                    study
                        .set_input("body_average", InputValue::Choice(usize::from(mean_seed)))
                        .unwrap();
                    study
                        .set_input("atr_ready", InputValue::Toggle(false))
                        .unwrap();
                    study.calculate(&data);
                    let marked: Vec<_> = (0..data.len())
                        .filter(|&i| study.alert_condition(0, i) == Some(true))
                        .collect();
                    let hit = expected != mean_seed;
                    assert_eq!(
                        marked,
                        if hit { vec![data.len() - 1] } else { vec![] },
                        "{name}, mean_seed={mean_seed}"
                    );
                    for i in 0..data.len() {
                        assert_eq!(
                            study.values().value(0, i).is_some(),
                            marked.contains(&i),
                            "{name}"
                        );
                        assert_eq!(
                            study.plot_text(0, i).is_some(),
                            marked.contains(&i),
                            "{name}"
                        );
                    }
                    if hit {
                        let pattern = PATTERNS.iter().find(|p| p.label == name).unwrap();
                        assert_eq!(
                            study.plot_text(0, data.len() - 1).as_deref(),
                            Some(pattern.abbr)
                        );
                        assert!(
                            study.values().value(1, data.len() - pattern.bars).is_some(),
                            "{name}"
                        );
                    } else {
                        assert!(
                            (0..data.len()).all(|i| study.values().value(1, i).is_none()),
                            "{name}"
                        );
                    }
                }
            }
        }
        // New studies seed from the first 14 bodies, so five candles form no long body; from the
        // first candle, the averages 1, 1, 1.13, 1.25 and 1.35 leave the bodies of 2 long.
        let crows: Vec<Bar> = [
            (100., 101.25, 99.75, 101.),
            (101., 101.25, 99.75, 100.),
            (104., 104.5, 102., 102.),
            (103., 103.5, 101., 101.),
            (102., 102.5, 100., 100.),
        ]
        .into_iter()
        .map(candle)
        .collect();
        let mut study = factory.create("Three Black Crows - Bearish").unwrap();
        let seed = study
            .inputs()
            .into_iter()
            .find(|input| input.id == "body_average")
            .unwrap();
        assert_eq!(
            (seed.value, seed.default),
            (InputValue::Choice(1), InputValue::Choice(1))
        );
        study.calculate(&crows);
        assert_eq!(study.alert_condition(0, 4), Some(false));
        assert!((2..5).all(|bar| study.values().value(1, bar).is_none()));
        study
            .set_input("body_average", InputValue::Choice(0))
            .unwrap();
        study.calculate(&crows);
        assert_eq!(study.alert_condition(0, 4), Some(true));
    }

    /// Price anchors include the current true range, seeded from 30 usable candles.
    #[test]
    fn single_pattern_marks_sit_beyond_the_candle_by_atr() {
        use crate::studies::IndicatorFactory;
        let factory = IndicatorFactory::new();
        #[rustfmt::skip]
        let anchors = [
            ("Doji", 97.05),
            ("Falling Window - Bearish",100.16966666666667),
            ("Gravestone Doji - Bearish",104.95),
            ("Hammer - Bullish",97.07),
            ("Hanging Man - Bearish",101.43),
            ("Harami - Bearish",103.98766666666667),
            ("Harami - Bullish",100.00233333333333),
            ("Harami Cross - Bearish",103.99766666666666),
            ("Harami Cross - Bullish",100.00233333333333),
            ("Inverted Hammer - Bullish",99.08),
            ("Kicking - Bearish",105.057),
            ("Kicking - Bullish",104.001),
            ("Long Lower Shadow - Bullish",95.03),
            ("Long Upper Shadow - Bearish",104.96),
            ("Marubozu Black - Bearish",102.91),
            ("Marubozu White - Bullish",99.09),
            ("Morning Doji Star - Bullish",98.22551666666666),
            ("Morning Star - Bullish",98.22426666666667),
            ("On Neck - Bearish",100.95783333333333),
            ("Piercing - Bullish",97.51166666666667),
            ("Rising Three Methods - Bullish",101.27337158024691),
            ("Abandoned Baby - Bearish",104.25796111111111),
            ("Abandoned Baby - Bullish",98.244_538_888_888_9),
        ];
        for (name, anchor) in anchors {
            let formation = CASES.iter().find(|r| r.0 == name).unwrap().3;
            let mut data = walk((0..40).map(|i| 100. + f64::from(i % 2)));
            data.extend(
                formation
                    .iter()
                    .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.)),
            );
            let mut study = factory.create(name).unwrap();
            study.set_input("trend", InputValue::Choice(2)).unwrap();
            study.calculate(&data);
            let actual = study.values().value(0, data.len() - 1).unwrap();
            assert!(
                (actual - anchor).abs() < 1e-9,
                "{name}: {actual} != {anchor}"
            );
            #[cfg(feature = "widget")]
            if name.starts_with("Abandoned Baby") {
                use crate::chart::indicators::hit_test_indicator;
                use crate::chart::rendering::{
                    ChartMapping, IndicatorRenderer, PlotLayer, RenderContext,
                };
                use crate::scales::{PriceMap, PriceRange, PriceTransform};
                use egui::{Context, Pos2, RawInput, Rect, Shape};
                let last = data.len() - 1;
                let bullish = name.ends_with("Bullish");
                let (edge, other) = if bullish {
                    (data[last].low, data[last].high)
                } else {
                    (data[last].high, data[last].low)
                };
                for inverted in [false, true] {
                    for (low, high) in [(90., 110.), (95., 105.)] {
                        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(400., 300.));
                        let price = PriceMap::new(
                            PriceTransform::default(),
                            PriceRange::new(low, high),
                            0.,
                            300.,
                            inverted,
                        );
                        let coords = ChartMapping::new(rect, 15., 20, 46, 0., price);
                        let output = Context::default().run_ui(RawInput::default(), |ui| {
                            IndicatorRenderer::render_study(
                                &RenderContext::new(ui.painter(), rect),
                                study.as_ref(),
                                &data,
                                0,
                                &price,
                                &coords,
                            );
                        });
                        let triangle = output
                            .shapes
                            .iter()
                            .find_map(|shape| match &shape.shape {
                                Shape::Path(path)
                                    if path.points.len() == 3
                                        && path.fill == study.plot_style(0).color =>
                                {
                                    Some(&path.points)
                                }
                                _ => None,
                            })
                            .expect("pattern triangle");
                        let direction = (price.price_to_y(edge) - price.price_to_y(other)).signum();
                        let distance = |y| (y - price.price_to_y(anchor)) * direction;
                        let near = triangle
                            .iter()
                            .map(|p| distance(p.y))
                            .min_by(f32::total_cmp)
                            .unwrap();
                        assert!(
                            (near - 2.).abs() < 0.01,
                            "{name} inverted={inverted}: tip {near}"
                        );
                        let centre = Pos2::new(
                            triangle.iter().map(|p| p.x).sum::<f32>() / 3.,
                            triangle.iter().map(|p| p.y).sum::<f32>() / 3.,
                        );
                        assert!((centre.x - coords.idx_to_x(last)).abs() < 0.01);
                        let hit = hit_test_indicator(
                            centre,
                            study.as_ref(),
                            7,
                            20..data.len(),
                            &coords,
                            |p| price.price_to_y(p),
                            PlotLayer::Foreground,
                        )
                        .unwrap();
                        assert_eq!((hit.indicator_idx, hit.bar_idx), (7, last));
                        let text = output
                            .shapes
                            .iter()
                            .find_map(|shape| match &shape.shape {
                                Shape::Text(text) if text.galley.text() == "AB" => Some(text),
                                _ => None,
                            })
                            .expect("pattern label");
                        let far = triangle
                            .iter()
                            .map(|p| distance(p.y))
                            .max_by(f32::total_cmp)
                            .unwrap();
                        let near_text =
                            distance(text.pos.y).min(distance(text.pos.y + text.galley.size().y));
                        assert!(
                            near_text > far,
                            "{name} inverted={inverted}: label past triangle"
                        );
                        output.drop_without_applying_deltas();
                    }
                }
            }
        }
        // Every bar of the walk has true range 1.5, so ATR(30) is 1.5 before the hammer, whose
        // true range is 3 from the previous close 101, or its own range 2.5 after a gap:
        // 98 - 0.6 * (2.5 / 30 + 29 / 30 * 1.5) = 97.08.
        for (bars, whitespace, offset, expected) in [
            (40, None, true, 97.07),
            (40, Some(20), true, 97.07),
            (40, Some(40), true, 97.08),
            (14, None, true, 98.),
            (40, None, false, 98.),
        ] {
            let mut data = walk((0..bars).map(|i| 100. + f64::from(i % 2)));
            if let Some(at) = whitespace {
                data.insert(at, Bar::whitespace(Utc::now()));
            }
            data.push(Bar::new(Utc::now(), 100., 100.5, 98., 100.5, 1.));
            let mut study = factory.create("Hammer - Bullish").unwrap();
            study.set_input("trend", InputValue::Choice(2)).unwrap();
            study
                .set_input("label_offset", InputValue::Toggle(offset))
                .unwrap();
            // Anchor placement remains available before ATR is ready when requested.
            study
                .set_input("atr_ready", InputValue::Toggle(false))
                .unwrap();
            study.calculate(&data);
            assert!((study.values().value(0, data.len() - 1).unwrap() - expected).abs() < 1e-9);
        }
    }

    /// Completing a formation reveals its first column; following bars reveal its rest.
    #[test]
    fn single_pattern_backgrounds_follow_the_bars_after_a_formation() {
        use crate::studies::{IndicatorFactory, StudyTemplate};
        let names = [
            "Evening Star - Bearish",
            "Falling Three Methods - Bearish",
            "Falling Window - Bearish",
            "Harami - Bearish",
            "Harami - Bullish",
            "Harami Cross - Bearish",
            "Harami Cross - Bullish",
            "Kicking - Bearish",
            "Kicking - Bullish",
            "Morning Star - Bullish",
            "Morning Doji Star - Bullish",
            "Abandoned Baby - Bearish",
            "Abandoned Baby - Bullish",
            "On Neck - Bearish",
            "Piercing - Bullish",
            "Rising Three Methods - Bullish",
        ];
        let factory = IndicatorFactory::new();
        let tinted = |study: &dyn Indicator, data: &[Bar]| {
            (0..data.len())
                .filter(|&i| study.values().value(1, i).is_some())
                .collect::<Vec<_>>()
        };
        let same = |a: &dyn Indicator, b: &dyn Indicator, data: &[Bar]| {
            for line in 0..2 {
                for bar in 0..data.len() {
                    assert_eq!(
                        a.values().value(line, bar).map(f64::to_bits),
                        b.values().value(line, bar).map(f64::to_bits),
                        "{} line {line} bar {bar}",
                        a.name()
                    );
                }
            }
        };
        for name in names {
            let row = CASES.iter().find(|r| r.0 == name).unwrap();
            let formation = row.3;
            let first = if matches!(
                name,
                "Evening Star - Bearish" | "Falling Three Methods - Bearish"
            ) {
                60
            } else {
                40
            };
            let mut data = walk((0..first).map(|i| 100. + (i % 2) as f64));
            data.extend(
                formation
                    .iter()
                    .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.)),
            );
            let completion = data.clone();
            let mut study = factory.create(name).unwrap();
            study.set_input("trend", InputValue::Choice(2)).unwrap();
            study.calculate(&data);
            for following in 0..formation.len() {
                if following > 0 {
                    let len = data.len();
                    if first == 60 {
                        data.push(separator());
                    } else {
                        let close = data.last().unwrap().close;
                        data.push(Bar::new(Utc::now(), close, close, close, close, 1.));
                    }
                    study.update(&data, len);
                }
                assert_eq!(
                    tinted(study.as_ref(), &data),
                    (first..=first + following).collect::<Vec<_>>(),
                    "{name}: {following}"
                );
                assert_eq!(study.alert_condition(0, completion.len() - 1), Some(true));
                let mut fresh = factory.create(name).unwrap();
                fresh.set_input("trend", InputValue::Choice(2)).unwrap();
                fresh.calculate(&data);
                same(study.as_ref(), fresh.as_ref(), &data);
                if following == 1 {
                    let mut restored = StudyTemplate::from_study(study.as_ref()).create().unwrap();
                    restored.calculate(&data);
                    same(study.as_ref(), restored.as_ref(), &data);
                }
            }
            study
                .set_input("background_reveal", InputValue::Toggle(false))
                .unwrap();
            study.calculate(&completion);
            assert_eq!(
                tinted(study.as_ref(), &completion),
                (first..completion.len()).collect::<Vec<_>>(),
                "{name}: immediate"
            );
            if name == "Falling Window - Bearish" {
                let mut gapped = completion.clone();
                gapped.insert(41, Bar::whitespace(Utc::now()));
                study
                    .set_input("consecutive_candles", InputValue::Toggle(false))
                    .unwrap();
                study
                    .set_input("background_reveal", InputValue::Toggle(true))
                    .unwrap();
                study.calculate(&gapped);
                assert_eq!(tinted(study.as_ref(), &gapped), [40]);
                let len = gapped.len();
                gapped.push(Bar::whitespace(Utc::now()));
                study.update(&gapped, len);
                assert_eq!(tinted(study.as_ref(), &gapped), [40, 42]);
                assert_eq!(study.alert_condition(0, 42), Some(true));
            }
            if [
                "Evening Star - Bearish",
                "Falling Three Methods - Bearish",
                "Falling Window - Bearish",
                "Morning Star - Bullish",
                "Rising Three Methods - Bullish",
            ]
            .contains(&name)
            {
                study
                    .set_input("background_reveal", InputValue::Toggle(true))
                    .unwrap();
                study.calculate(&data);
                study.update(&completion, completion.len());
                assert_eq!(
                    tinted(study.as_ref(), &completion),
                    [first],
                    "{name}: truncation"
                );
                let mut corrected = completion.clone();
                let last = corrected.len() - 1;
                let (o, h, l, c) = row.4[0][formation.len() - 1];
                corrected[last] = Bar::new(Utc::now(), o, h, l, c, 1.);
                study.update(&corrected, last);
                assert!(
                    tinted(study.as_ref(), &corrected).is_empty(),
                    "{name}: live withdrawal"
                );
                data[10].close += 0.25;
                study.update(&data, 10);
                let mut fresh = factory.create(name).unwrap();
                fresh.set_input("trend", InputValue::Choice(2)).unwrap();
                fresh.calculate(&data);
                same(study.as_ref(), fresh.as_ref(), &data);
            }
        }
    }

    /// Formations a rule accepts besides its row in `CASES`, each with near misses: Tasuki
    /// third candles closing on either gap edge or opening outside the second body, and
    /// Abandoned Babies after a short first candle.
    #[rustfmt::skip]
    const MORE_HITS: [Case; 10] = [
        ("Abandoned Baby - Bearish", 1, "AB",
            &[(102.0, 103.0, 99.5, 102.5), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.25, 100.0, 100.5)],
            &[&[(102.0, 103.0, 99.5, 102.5), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.5, 100.0, 100.5)],
              &[(102.5, 103.0, 99.5, 102.0), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.25, 100.0, 100.5)]]),
        ("Abandoned Baby - Bullish", 0, "AB",
            &[(100.5, 103.0, 99.5, 100.0), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.25, 102.0)],
            &[&[(100.5, 103.0, 99.5, 100.0), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.0, 102.0)],
              &[(100.0, 103.0, 99.5, 100.5), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.25, 102.0)]]),
        ("Downside Tasuki Gap - Bearish", 1, "DTG",
            &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (98.75, 100.0, 98.5, 99.75)], &[]),
        ("Downside Tasuki Gap - Bearish", 1, "DTG",
            &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 99.75, 98.75, 99.5)],
            &[&[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 99.75, 98.75, 99.375)]]),
        ("Downside Tasuki Gap - Bearish", 1, "DTG",
            &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 100.25, 98.75, 100.0)],
            &[&[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.25, 100.25, 98.75, 100.0625)]]),
        ("Downside Tasuki Gap - Bearish", 1, "DTG",
            &[(104.0, 104.25, 99.75, 100.0), (99.5, 99.75, 98.75, 99.0), (99.75, 100.0, 99.5, 99.875)], &[]),
        ("Upside Tasuki Gap - Bullish", 0, "UTG",
            &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (105.5, 105.75, 104.0, 104.25)], &[]),
        ("Upside Tasuki Gap - Bullish", 0, "UTG",
            &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.0, 104.5, 104.5)],
            &[&[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.0, 104.5, 104.5625)]]),
        ("Upside Tasuki Gap - Bullish", 0, "UTG",
            &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.0, 103.75, 104.0)],
            &[&[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.75, 105.0, 103.75, 103.9375)]]),
        ("Upside Tasuki Gap - Bullish", 0, "UTG",
            &[(100.0, 104.25, 99.75, 104.0), (104.5, 105.25, 104.25, 105.0), (104.25, 104.5, 104.0, 104.125)], &[]),
    ];

    /// Prices exactly on a rule's bound in decimal meet at-least and at-most bounds and fail
    /// above, below and longer-than ones, whatever their binary rounding.
    #[test]
    fn pattern_rules_treat_values_within_1e_10_as_equal() {
        // Bodies of 0.01 seed a body average under which the Piercing study's 0.30 body is long.
        let small: Vec<Bar> = (0..14)
            .map(|_| candle((16.5, 16.52, 16.49, 16.51)))
            .collect();
        // (label, abbreviation, bars before, formation, marked)
        type Row<'a> = (&'a str, &'a str, &'a [Bar], &'a [Ohlc], bool);
        let cases: [Row; 5] = [
            // Upper shadow 0.17, exactly 34% of the 0.50 range.
            (
                "Spinning Top Black",
                "STB",
                &[],
                &[(19.26, 19.43, 18.93, 19.23)],
                true,
            ),
            // Body 0.03, exactly 5% of the 0.60 range: a doji body.
            (
                "Spinning Top White",
                "STW",
                &[],
                &[(63.61, 63.88, 63.28, 63.64)],
                false,
            ),
            // The close 16.26 is exactly the middle of the previous body, not above it.
            (
                "Piercing - Bullish",
                "P",
                &small,
                &[(16.41, 16.46, 16.07, 16.11), (16.01, 16.31, 15.96, 16.26)],
                false,
            ),
            // The first body 0.01 is exactly 5% of its 0.20 range: a doji body.
            (
                "Tri-Star - Bullish",
                "3S",
                &[],
                &[
                    (73.92, 74.02, 73.82, 73.91),
                    (73.72, 73.82, 73.64, 73.72),
                    (73.92, 74.02, 73.80, 73.92),
                ],
                true,
            ),
            // Upper shadow 0.15, exactly 75% of the 0.20 range, not longer.
            (
                "Long Upper Shadow - Bearish",
                "LUS",
                &[],
                &[(87.14, 87.29, 87.09, 87.13)],
                false,
            ),
        ];
        for (label, abbr, before, bars, marked) in cases {
            assert_eq!(
                text(PatternTrend::NoDetection, before, bars, label, 0),
                marked.then(|| abbr.to_owned()),
                "{label}"
            );
        }
    }

    /// Each pattern's own study, after bars of body 1 that set the body average and without
    /// a trend filter, marks its abbreviation on its own line and rejects each near miss.
    /// `MORE_HITS` adds further formations each rule accepts.
    #[test]
    fn patterns_match_their_definitions() {
        let flat = walk((0..14).map(|i| 100.0 + f64::from(i % 2)));
        let none = PatternTrend::NoDetection;
        // Bars near 100 are in a downtrend after closes falling to 90 and in an uptrend after
        // closes rising to 99. A reversal needs the trend it ends, a continuation the trend
        // it continues, and the shapes below need none. Without detection every pattern is
        // marked after either history.
        let falling = walk((90..150).rev().map(f64::from));
        let rising = walk((40..100).map(f64::from));
        for (label, line, abbr, hit, miss) in CASES.into_iter().chain(MORE_HITS) {
            let index = PATTERNS
                .iter()
                .position(|pattern| pattern.label == label)
                .unwrap();
            for (formation, expected) in
                std::iter::once((hit, true)).chain(miss.iter().map(|bars| (*bars, false)))
            {
                let mut data = flat.clone();
                data.extend(
                    formation
                        .iter()
                        .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.0)),
                );
                let last = data.len() - 1;
                for only in [None, Some(index)] {
                    let mut study = only
                        .map_or_else(|| CandlestickPatterns::new(none), CandlestickPatterns::only);
                    study.trend = none;
                    study.calculate(&data);
                    let condition = if only.is_some() { 0 } else { index };
                    let names = study.alert_conditions();
                    assert_eq!(
                        names[condition],
                        if only.is_some() {
                            "New pattern detected"
                        } else {
                            label
                        }
                    );
                    assert_eq!(
                        study.alert_condition_message(condition),
                        only.map(|_| format!("New {label} pattern detected"))
                    );
                    assert_eq!(study.alert_condition_message(names.len()), None);
                    assert_eq!(
                        study.alert_condition(condition, last),
                        Some(expected),
                        "{label}, {only:?}"
                    );
                    assert_eq!(study.alert_condition(names.len(), last), None);
                    assert_eq!(study.alert_condition(condition, data.len()), None);
                    if only.is_some() {
                        let tinted: Vec<_> = (0..data.len())
                            .filter(|&bar| study.values().value(1, bar).is_some())
                            .collect();
                        let expected_bars: Vec<_> = if expected {
                            vec![flat.len()]
                        } else {
                            Vec::new()
                        };
                        assert_eq!(tinted, expected_bars, "{label}, {formation:?}");
                        if !expected && formation[..formation.len() - 1] == hit[..hit.len() - 1] {
                            let mut original = flat.clone();
                            original.extend(
                                hit.iter()
                                    .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.0)),
                            );
                            study.calculate(&original);
                            study.update(&data, last);
                            assert!(
                                (0..data.len()).all(|bar| study.values().value(1, bar).is_none()),
                                "{label}: live removal"
                            );
                        }
                    }
                }
            }
            assert_eq!(
                text(none, &flat, hit, label, line).as_deref(),
                Some(abbr),
                "{label}"
            );
            for bars in miss {
                for line in 0..3 {
                    assert_eq!(
                        text(none, &flat, bars, label, line),
                        None,
                        "{label} near miss {bars:?}"
                    );
                }
            }
            let trendless = [
                "D", "GD", "K", "LLS", "LUS", "MB", "MW", "STB", "STW", "3BC", "3WS",
            ];
            let continuation = ["DTG", "FTM", "FW", "ON", "RTM", "RW", "UTG"];
            let (with, against) = if (line == 0) != continuation.contains(&abbr) {
                (&falling, &rising)
            } else {
                (&rising, &falling)
            };
            let sma = PatternTrend::Sma50;
            assert_eq!(
                text(sma, with, hit, label, line).as_deref(),
                Some(abbr),
                "{label} in trend"
            );
            assert_eq!(
                text(sma, against, hit, label, line).as_deref(),
                trendless.contains(&abbr).then_some(abbr),
                "{label} against trend"
            );
            for history in [with, against] {
                assert_eq!(
                    text(none, history, hit, label, line).as_deref(),
                    Some(abbr),
                    "{label} without trend detection"
                );
            }
        }

        // Abandoned Baby reads no body average, so a 3-bar history detects it in both the
        // 14-candle-seed combined study and the single study without trend detection, while
        // SMA trend rules still wait for their averages.
        for (label, _, _, hit, _) in &MORE_HITS[..2] {
            let index = PATTERNS
                .iter()
                .position(|pattern| pattern.label == *label)
                .unwrap();
            let short: Vec<_> = hit.iter().copied().map(candle).collect();
            let mut combined = CandlestickPatterns::new(none);
            combined.calculate(&short);
            assert_eq!(
                combined.alert_condition(index, short.len() - 1),
                Some(true),
                "{label}: combined before 14 bodies"
            );
            for (trend, expected) in [
                (PatternTrend::NoDetection, true),
                (PatternTrend::Sma50, false),
                (PatternTrend::Sma50Sma200, false),
            ] {
                let mut single = CandlestickPatterns::only(index);
                single.trend = trend;
                single.calculate(&short);
                assert_eq!(
                    single.alert_condition(0, short.len() - 1),
                    Some(expected),
                    "{label}: short history {trend:?}"
                );
            }
        }

        // The trend is checked on the bar the definition names: a window rising from a bar
        // below SMA(50) is not marked, even when the gap carries the close above it.
        let window: &[Ohlc] = &[(90.0, 90.25, 88.75, 89.0), (120.0, 121.0, 119.5, 120.5)];
        let rw = "Rising Window - Bullish";
        assert_eq!(text(PatternTrend::Sma50, &falling, window, rw, 0), None);

        // A hammer needs a downtrend: the close below SMA(50), and for the stricter rule also
        // SMA(50) below SMA(200). After 150 rising and 60 falling closes SMA(50) is above the
        // close but above SMA(200).
        let hammer: &[Ohlc] = &[(89.0, 89.5, 87.0, 89.5)];
        let turned = walk((1..=150).chain((90..150).rev()).map(f64::from));
        let long_fall = walk((90..300).rev().map(f64::from));
        let h = "Hammer - Bullish";
        assert_eq!(
            text(PatternTrend::Sma50, &falling, hammer, h, 0).as_deref(),
            Some("H")
        );
        assert_eq!(text(PatternTrend::Sma50, &rising, hammer, h, 0), None);
        assert_eq!(
            text(PatternTrend::Sma50, &turned, hammer, h, 0).as_deref(),
            Some("H")
        );
        assert_eq!(text(PatternTrend::Sma50Sma200, &turned, hammer, h, 0), None);
        assert_eq!(
            text(PatternTrend::Sma50Sma200, &long_fall, hammer, h, 0).as_deref(),
            Some("H")
        );

        // Several patterns on a bar are listed in toggle order, one per line.
        let dragonfly: &[Ohlc] = &[(100.0, 100.0625, 96.0, 100.0625)];
        assert_eq!(
            text(none, &flat, dragonfly, "", 0).as_deref(),
            Some("DD\nH\nLLS")
        );
        // Adding one pattern from the picker leaves only its abbreviation on this bar.
        assert_eq!(
            text(none, &flat, dragonfly, "Hammer - Bullish", 0).as_deref(),
            Some("H")
        );

        // A neutral doji closing a bearish Tri-Star keeps its own label below the low.
        let tri_star: &[Ohlc] = &[
            (100.0, 101.0, 99.0, 100.0),
            (102.0, 103.0, 101.0, 102.0),
            (100.0, 101.0, 99.0, 100.0),
        ];
        assert_eq!(text(none, &flat, tri_star, "", 1).as_deref(), Some("3S"));
        assert_eq!(text(none, &flat, tri_star, "", 2).as_deref(), Some("D"));

        // A neutral doji closing a bullish Tri-Star keeps its own label below the low.
        let bullish: &[Ohlc] = &[
            (100.0, 101.0, 99.0, 100.0),
            (98.0, 99.0, 97.0, 98.0),
            (100.0, 101.0, 99.0, 100.0),
        ];
        assert_eq!(text(none, &flat, bullish, "", 0).as_deref(), Some("3S"));
        assert_eq!(text(none, &flat, bullish, "", 2).as_deref(), Some("D"));

        // The pattern type filters directional patterns while neutral patterns remain enabled.
        let mut data = flat.clone();
        data.extend(
            tri_star
                .iter()
                .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.0)),
        );
        let last = data.len() - 1;
        let mut both = CandlestickPatterns::new(none);
        both.calculate(&data);
        assert_eq!(both.values().value(1, last), Some(101.0));
        assert_eq!(both.values().value(2, last), Some(99.0));
        let mut study = CandlestickPatterns::new(none).with_pattern_type(PatternType::Bullish);
        study.calculate(&data);
        assert_eq!(study.plot_text(1, last), None);
        assert_eq!(study.plot_text(2, last).as_deref(), Some("D"));
        assert_eq!(study.values().value(2, last), Some(99.0));
        let doji = PATTERNS.iter().position(|p| p.label == "Doji").unwrap();
        let tri = PATTERNS
            .iter()
            .position(|p| p.label == "Tri-Star - Bearish")
            .unwrap();
        assert_eq!(study.alert_condition(doji, last), Some(true));
        assert_eq!(study.alert_condition(tri, last), Some(true));
        assert_eq!(
            study.alert_outputs(),
            [(0, "Bullish".into()), (2, "Neutral".into())]
        );
        let mut study = study.with_pattern_type(PatternType::Bearish);
        study.calculate(&data);
        assert_eq!(study.plot_text(1, last).as_deref(), Some("3S"));
        assert_eq!(study.plot_text(2, last).as_deref(), Some("D"));

        // Alert conditions follow formations and the trend rule, whatever the toggles and type.
        let mut hidden = CandlestickPatterns::new(none).with_patterns(|_| false);
        hidden.calculate(&data);
        assert_eq!(hidden.alert_condition(doji, last), Some(true));
        assert_eq!(hidden.alert_condition(tri, last), Some(true));
        assert_eq!(hidden.plot_text(1, last), None);
        assert_eq!(hidden.plot_text(2, last), None);
        let mut withdrawn = data.clone();
        withdrawn[last] = separator();
        hidden.update(&withdrawn, last);
        assert_eq!(hidden.alert_condition(doji, last), Some(false));
        assert_eq!(hidden.alert_condition(tri, last), Some(false));

        let mut trended = CandlestickPatterns::new(PatternTrend::Sma50).with_patterns(|_| false);
        trended.calculate(&data);
        assert_eq!(trended.alert_condition(tri, last), Some(false));
        assert_eq!(trended.alert_condition(doji, last), Some(true));
    }

    /// With Consecutive candles only on, a bar without finite prices inside a formation prevents
    /// its mark, label, alert and Background, while adjacent candles still form it; off, as for
    /// saves made before the choice, the bar is skipped. New studies require consecutive candles.
    /// Each row holds over a
    /// full calculation, an appended bar, live and historical corrections, a saved template and a
    /// chart.
    #[test]
    fn formations_can_require_consecutive_candles() {
        use crate::studies::{IndicatorFactory, InputValue, StudyTemplate};

        // The last bar's alert, mark and label, and the bars that Background tints.
        type Outcome = (Option<bool>, bool, Option<String>, Vec<usize>);
        let outcome = |study: &dyn Indicator, len: usize| -> Outcome {
            let last = len - 1;
            (
                study.alert_condition(0, last),
                study.values().value(0, last).is_some(),
                study.plot_text(0, last),
                (0..len)
                    .filter(|&bar| study.values().value(BACKGROUND, bar).is_some())
                    .collect(),
            )
        };
        let study = |label: &str, on: bool| {
            let mut study = IndicatorFactory::new().create(label).unwrap();
            study.set_input("trend", InputValue::Choice(2)).unwrap();
            study
                .set_input("background_reveal", InputValue::Toggle(false))
                .unwrap();
            study
                .set_input("consecutive_candles", InputValue::Toggle(on))
                .unwrap();
            study
        };
        let consecutive = |study: &dyn Indicator| {
            study
                .inputs()
                .into_iter()
                .find(|input| input.id == "consecutive_candles")
                .map(|input| input.value)
        };
        let candle = |&(o, h, l, c): &Ohlc| Bar::new(Utc::now(), o, h, l, c, 1.0);
        // A candle that neither completes nor continues any of the formations below, wherever it
        // falls in them.
        let plain = candle(&(100.75, 101.75, 98.75, 100.75));
        let nan_open = Bar {
            open: f64::NAN,
            ..plain.clone()
        };
        let blank = Bar::whitespace(Utc::now());
        let flat = walk((0..40).map(|i| 100.0 + f64::from(i % 2)));
        #[rustfmt::skip]
        let rows: [(&str, &str, &[Ohlc]); 8] = [
            ("Abandoned Baby - Bearish", "AB",
                &[(100.0, 103.0, 99.5, 102.5), (104.0, 105.0, 103.5, 104.0625), (103.0, 103.25, 100.0, 100.5)]),
            ("Abandoned Baby - Bullish", "AB",
                &[(102.5, 103.0, 99.5, 100.0), (98.5, 99.0, 97.5, 98.5625), (99.5, 102.5, 99.25, 102.0)]),
            ("Dark Cloud Cover - Bearish", "DCC", &[(100.0, 103.5, 99.5, 103.0), (104.0, 104.5, 101.0, 101.25)]),
            ("Doji Star - Bearish", "DS", &[(100.0, 103.25, 99.75, 103.0), (103.5, 104.5, 102.5, 103.5625)]),
            ("Doji Star - Bullish", "DS", &[(103.0, 103.25, 99.75, 100.0), (99.5, 100.5, 98.5, 99.4375)]),
            ("Engulfing - Bearish", "BE", &[(100.5, 101.25, 100.25, 101.0), (101.25, 101.5, 99.75, 100.0)]),
            ("Engulfing - Bullish", "BE", &[(101.0, 101.25, 100.25, 100.5), (100.25, 101.75, 100.0, 101.5)]),
            ("Evening Doji Star - Bearish", "EDS",
                &[(100.0, 104.25, 99.75, 104.0), (105.0, 106.0, 104.5, 105.0625), (104.5, 104.75, 101.0, 101.5)]),
        ];
        let additional = LABEL_CASES.iter().filter_map(|&(label, abbr)| {
            let formation = CASES.iter().find(|row| row.0 == label).unwrap().3;
            (formation.len() > 1).then_some((label, abbr, formation))
        });
        for (label, abbr, formation) in rows.into_iter().chain(additional) {
            let fresh = single(label);
            assert_eq!(
                consecutive(fresh.as_ref()),
                Some(InputValue::Toggle(true)),
                "{label}: fresh"
            );
            let n = formation.len();
            let found = |tinted: Vec<usize>| -> Outcome {
                (Some(true), true, Some(abbr.to_owned()), tinted)
            };
            let missing: Outcome = (Some(false), false, None, Vec::new());
            // Found on the last candle across the gap at 40 + at, which stays untinted.
            let skip = |at: usize| found((40..=40 + n).filter(|&bar| bar != 40 + at).collect());
            let mut adjacent = flat.clone();
            adjacent.extend(formation.iter().map(candle));
            // The formation with `gap` before its candle `at`, from 1 to n - 1.
            let with_gap = |at: usize, gap: &Bar| {
                let mut data = flat.clone();
                data.extend(formation[..at].iter().map(candle));
                data.push(gap.clone());
                data.extend(formation[at..].iter().map(candle));
                data
            };
            // Correct an unavailable penultimate candle both in history and while it is live.
            for unavailable in [&nan_open, &blank] {
                let mut data = adjacent.clone();
                let penultimate = data.len() - 2;
                data[penultimate] = unavailable.clone();
                let last = data.len() - 1;
                let mut fresh = single(label);
                fresh.calculate(&data);
                assert_eq!(
                    fresh.alert_condition(0, last),
                    Some(false),
                    "{label}: penultimate gap"
                );
                assert!(fresh.values().value(0, last).is_none());
                assert!(fresh.plot_text(0, last).is_none());
                assert!((40..data.len()).all(|bar| fresh.values().value(1, bar).is_none()));
                for on in [false, true] {
                    let mut corrected = study(label, on);
                    corrected.calculate(&data);
                    let mut filled = adjacent.clone();
                    corrected.update(&filled, penultimate);
                    same_as_fresh(corrected.as_ref(), &filled);
                    assert_eq!(
                        corrected.alert_condition(0, last),
                        Some(true),
                        "{label}: history filled"
                    );
                    corrected.calculate(&data[..last]);
                    corrected.update(&filled[..last], penultimate);
                    corrected.update(&filled, last);
                    same_as_fresh(corrected.as_ref(), &filled);
                    assert_eq!(
                        corrected.alert_condition(0, last),
                        Some(true),
                        "{label}: live filled"
                    );
                    filled[last] = unavailable.clone();
                    corrected.update(&filled, last);
                    same_as_fresh(corrected.as_ref(), &filled);
                    assert_eq!(
                        corrected.alert_condition(0, last),
                        Some(false),
                        "{label}: withdrawn"
                    );
                }
            }
            assert_eq!(
                study(label, false).alert_conditions(),
                ["New pattern detected"],
                "{label}"
            );
            for on in [false, true] {
                let mode = if on { "on" } else { "off" };
                let skipped = |at: usize| if on { missing.clone() } else { skip(at) };
                let mut cases = vec![(
                    "adjacent".to_owned(),
                    adjacent.clone(),
                    found((40..40 + n).collect()),
                )];
                // Every gap of a longer formation, not only the one before its last candle.
                for at in 1..n {
                    for (kind, gap, expected) in [
                        ("finite", &plain, missing.clone()),
                        ("non-finite open", &nan_open, skipped(at)),
                        ("whitespace", &blank, skipped(at)),
                    ] {
                        cases.push((format!("{kind} {}", 40 + at), with_gap(at, gap), expected));
                    }
                }
                for (case, data, expected) in &cases {
                    let mut full = study(label, on);
                    full.calculate(data);
                    let context = format!("{label}, {mode}, {case}");
                    assert_eq!(outcome(full.as_ref(), data.len()), *expected, "{context}");
                    let mut appended = study(label, on);
                    appended.calculate(&data[..data.len() - 1]);
                    appended.update(data, data.len() - 1);
                    let result = outcome(appended.as_ref(), data.len());
                    assert_eq!(result, *expected, "{context}, appended");
                }

                // A blank live bar completes the formation, then turns blank again.
                let mut live = with_gap(n - 1, &blank);
                live.pop();
                let last = live.len() - 1;
                let mut corrected = study(label, on);
                corrected.calculate(&live);
                let result = outcome(corrected.as_ref(), live.len());
                assert_eq!(result, missing, "{label}, {mode}, live blank");
                live[last] = candle(&formation[n - 1]);
                corrected.update(&live, last);
                let result = outcome(corrected.as_ref(), live.len());
                assert_eq!(
                    result,
                    found((40..40 + n).collect()),
                    "{label}, {mode}, live"
                );
                live[last] = blank.clone();
                corrected.update(&live, last);
                let result = outcome(corrected.as_ref(), live.len());
                assert_eq!(result, missing, "{label}, {mode}, live removal");

                // Filling each blank bar inside the formation, then blanking it again.
                for at in 1..n {
                    let gap = 40 + at;
                    let mut data = with_gap(at, &blank);
                    let mut corrected = study(label, on);
                    corrected.calculate(&data);
                    data[gap] = plain.clone();
                    corrected.update(&data, gap);
                    let result = outcome(corrected.as_ref(), data.len());
                    assert_eq!(result, missing, "{label}, {mode}, filled {gap}");
                    data[gap] = blank.clone();
                    corrected.update(&data, gap);
                    let result = outcome(corrected.as_ref(), data.len());
                    assert_eq!(result, skipped(at), "{label}, {mode}, blanked {gap}");
                }

                // Saved on, the choice restores on; a save without it restores off.
                if on {
                    let data = with_gap(n - 1, &blank);
                    let mut template = StudyTemplate::from_study(study(label, true).as_ref());
                    let saved = serde_json::to_string(&template).unwrap();
                    let mut restored = serde_json::from_str::<StudyTemplate>(&saved)
                        .unwrap()
                        .create()
                        .unwrap();
                    assert_eq!(
                        consecutive(restored.as_ref()),
                        Some(InputValue::Toggle(true))
                    );
                    restored.calculate(&data);
                    let result = outcome(restored.as_ref(), data.len());
                    assert_eq!(result, missing, "{label}, saved");
                    template
                        .inputs
                        .retain(|(id, _)| id != "consecutive_candles");
                    let mut older = template.create().unwrap();
                    assert_eq!(consecutive(older.as_ref()), Some(InputValue::Toggle(false)));
                    older.calculate(&data);
                    let result = outcome(older.as_ref(), data.len());
                    assert_eq!(result, skip(n - 1), "{label}, saved without the choice");
                }

                // On a chart only whitespace reaches a study; filling the slot breaks the pattern.
                #[cfg(feature = "widget")]
                {
                    use crate::model::BarData;
                    use crate::widget::{Chart, SeriesId, test_frames::frame};
                    use chrono::TimeZone;

                    let bars: Vec<Bar> = with_gap(n - 1, &blank)
                        .into_iter()
                        .enumerate()
                        .map(|(i, bar)| Bar {
                            time: Utc.timestamp_opt(1_700_000_000 + 60 * i as i64, 0).unwrap(),
                            ..bar
                        })
                        .collect();
                    let mut chart = Chart::new(BarData::from_bars(bars.clone()));
                    let id = chart.add_indicator(study(label, on));
                    let read = |chart: &Chart| {
                        let (_, added) = chart.indicators().find(|(at, _)| *at == id).unwrap();
                        outcome(added, bars.len())
                    };
                    assert_eq!(read(&chart), skipped(n - 1), "{label}, {mode}, chart");
                    let filled = Bar {
                        time: bars[40 + n - 1].time,
                        ..plain.clone()
                    };
                    chart.update(SeriesId::MAIN, filled);
                    frame(&egui::Context::default(), &mut chart, 0.0, Vec::new());
                    assert_eq!(read(&chart), missing, "{label}, {mode}, chart filled");
                }
            }
        }
    }

    /// A pattern study starts on SMA50, offers no pattern type or per-pattern toggles, and restores a
    /// changed rule. Older combined studies keep their trend, side and individual toggles. Kicking -
    /// Bearish and Marubozu White - Bullish saved with the trend rule and three lines restore
    /// without the rule, with their side's colour, and mark the same bar. Dark Cloud Cover -
    /// Bearish saved before Consecutive candles only restores with it off and keeps skipping a
    /// whitespace bar.
    #[test]
    fn pattern_studies_restore_their_saved_inputs() {
        use crate::studies::{IndicatorFactory, InputValue, StudyTemplate};

        let with = |mut history: Vec<Bar>, bars: &[Ohlc]| {
            history.extend(
                bars.iter()
                    .map(|&(o, h, l, c)| Bar::new(Utc::now(), o, h, l, c, 1.0)),
            );
            history
        };
        let marks = |study: &mut Box<dyn Indicator>, data: &[Bar], line| {
            study.calculate(data);
            study.plot_text(line, data.len() - 1)
        };
        let hammer: &[Ohlc] = &[(89.0, 89.5, 87.0, 89.5)];
        let turned = with(
            walk((1..=150).chain((90..150).rev()).map(f64::from)),
            hammer,
        );
        let rising = with(walk((40..100).map(f64::from)), hammer);
        let long_fall = with(walk((90..300).rev().map(f64::from)), hammer);

        let mut combined = IndicatorFactory::new()
            .create("All Candlestick Patterns")
            .unwrap();
        let expected_families: [(&str, &str, bool); 37] = [
            ("family_abandoned_baby", "Abandoned Baby", true),
            ("family_dark_cloud_cover", "Dark Cloud Cover", false),
            ("family_doji", "Doji", true),
            ("family_doji_star", "Doji Star", false),
            ("family_downside_tasuki_gap", "Downside Tasuki Gap", false),
            ("family_dragonfly_doji", "Dragonfly Doji", true),
            ("family_engulfing", "Engulfing", true),
            ("family_evening_doji_star", "Evening Doji Star", false),
            ("family_evening_star", "Evening Star", false),
            (
                "family_falling_three_methods",
                "Falling Three Methods",
                false,
            ),
            ("family_falling_window", "Falling Window", false),
            ("family_gravestone_doji", "Gravestone Doji", false),
            ("family_hammer", "Hammer", true),
            ("family_hanging_man", "Hanging Man", false),
            ("family_harami", "Harami", false),
            ("family_harami_cross", "Harami Cross", false),
            ("family_inverted_hammer", "Inverted Hammer", false),
            ("family_kicking", "Kicking", false),
            ("family_long_lower_shadow", "Long Lower Shadow", false),
            ("family_long_upper_shadow", "Long Upper Shadow", false),
            ("family_marubozu_black", "Marubozu Black", false),
            ("family_marubozu_white", "Marubozu White", false),
            ("family_morning_doji_star", "Morning Doji Star", false),
            ("family_morning_star", "Morning Star", false),
            ("family_on_neck", "On Neck", false),
            ("family_piercing", "Piercing", false),
            ("family_rising_three_methods", "Rising Three Methods", false),
            ("family_rising_window", "Rising Window", false),
            ("family_shooting_star", "Shooting Star", false),
            ("family_spinning_top_black", "Spinning Top Black", false),
            ("family_spinning_top_white", "Spinning Top White", false),
            ("family_three_black_crows", "Three Black Crows", false),
            ("family_three_white_soldiers", "Three White Soldiers", false),
            ("family_tri_star", "Tri-Star", false),
            ("family_tweezer_bottom", "Tweezer Bottom", false),
            ("family_tweezer_top", "Tweezer Top", false),
            ("family_upside_tasuki_gap", "Upside Tasuki Gap", false),
        ];
        let inputs = combined.inputs();
        let ids: Vec<&str> = inputs.iter().map(|input| input.id.as_str()).collect();
        let mut expected_ids = vec!["trend", "pattern_type", "body_average", "recent_labels"];
        expected_ids.extend(expected_families.iter().map(|(id, _, _)| *id));
        assert_eq!(ids, expected_ids);
        for (input, &(id, label, on)) in inputs[4..].iter().zip(&expected_families) {
            assert_eq!(input.id, id);
            assert_eq!(input.label, label, "{id}");
            assert_eq!(input.value, InputValue::Toggle(on), "{id}");
            assert_eq!(input.default, InputValue::Toggle(on), "{id}");
        }
        combined.set_input("trend", InputValue::Choice(2)).unwrap();
        let flat = walk((0..14).map(|i| 100.0 + f64::from(i % 2)));
        let dragonfly = with(flat.clone(), &[(100.0, 100.0625, 96.0, 100.0625)]);
        assert_eq!(
            marks(&mut combined, &dragonfly, 0).as_deref(),
            Some("DD\nH")
        );
        // One family toggle controls both sides of Engulfing and survives a template round trip.
        let bull_engulfing = with(
            flat.clone(),
            &[
                (101.0, 101.25, 100.25, 100.5),
                (100.25, 101.75, 100.0, 101.5),
            ],
        );
        let bear_engulfing = with(
            flat.clone(),
            &[
                (100.5, 101.25, 100.25, 101.0),
                (101.25, 101.5, 99.75, 100.0),
            ],
        );
        assert_eq!(
            marks(&mut combined, &bull_engulfing, 0).as_deref(),
            Some("BE")
        );
        assert_eq!(
            marks(&mut combined, &bear_engulfing, 1).as_deref(),
            Some("BE")
        );
        combined
            .set_input("family_engulfing", InputValue::Toggle(false))
            .unwrap();
        assert_eq!(marks(&mut combined, &bull_engulfing, 0), None);
        assert_eq!(marks(&mut combined, &bear_engulfing, 1), None);
        // Body average: the 14-body mean by default; the first-candle seed marks a long white
        // second body. Average 1 + (2 / 15) * (2 - 1) = 17 / 15 on bar 1.
        let body_average = combined
            .inputs()
            .into_iter()
            .find(|input| input.id == "body_average")
            .unwrap();
        assert_eq!(body_average.value, InputValue::Choice(1));
        assert_eq!(body_average.default, InputValue::Choice(1));
        combined
            .set_input("family_marubozu_white", InputValue::Toggle(true))
            .unwrap();
        let long_white = with(
            Vec::new(),
            &[(100.0, 101.0, 100.0, 101.0), (101.0, 103.0, 101.0, 103.0)],
        );
        assert_eq!(marks(&mut combined, &long_white, 0), None);
        combined
            .set_input("body_average", InputValue::Choice(0))
            .unwrap();
        assert_eq!(marks(&mut combined, &long_white, 0).as_deref(), Some("MW"));
        assert_eq!(combined.plot_text(0, 0), None);
        assert_eq!(combined.values().value(0, 1), Some(101.0));
        let before_roundtrip: Vec<(String, InputValue)> = combined
            .inputs()
            .into_iter()
            .map(|input| (input.id, input.value))
            .collect();
        let saved = serde_json::to_string(&StudyTemplate::from_study(combined.as_ref())).unwrap();
        let mut restored = serde_json::from_str::<StudyTemplate>(&saved)
            .unwrap()
            .create()
            .unwrap();
        let after_roundtrip: Vec<(String, InputValue)> = restored
            .inputs()
            .into_iter()
            .filter(|input| {
                !matches!(
                    input.id.as_str(),
                    "calculation_symbol" | "calculation_timeframe" | "wait_for_close"
                )
            })
            .map(|input| (input.id, input.value))
            .collect();
        assert_eq!(after_roundtrip, before_roundtrip);
        assert_eq!(
            after_roundtrip
                .iter()
                .find(|(id, _)| id == "family_engulfing")
                .map(|(_, v)| v),
            Some(&InputValue::Toggle(false))
        );
        assert_eq!(marks(&mut restored, &long_white, 0).as_deref(), Some("MW"));
        assert!(matches!(
            combined.set_input("family_engulfing", InputValue::Choice(0)),
            Err(StudyError::InvalidInput { .. })
        ));
        assert!(matches!(
            combined.set_input("patterns [44]", InputValue::Toggle(true)),
            Err(StudyError::UnknownInput(_))
        ));

        // A choice that splits a family's sides keeps one toggle per side through a round trip.
        let split = CandlestickPatterns::default().with_patterns(|l| l == "Engulfing - Bullish");
        let split_ids: Vec<String> = split.inputs().into_iter().map(|input| input.id).collect();
        let mut expected_split = vec![
            "trend".to_owned(),
            "pattern_type".to_owned(),
            "body_average".to_owned(),
            "recent_labels".to_owned(),
        ];
        expected_split.extend((0..PATTERNS.len()).map(|k| format!("patterns [{k}]")));
        assert_eq!(split_ids, expected_split);
        assert!(split_ids.iter().all(|id| !id.starts_with("family_")));
        let saved_split = serde_json::to_string(&StudyTemplate::from_study(&split)).unwrap();
        let restored_split = serde_json::from_str::<StudyTemplate>(&saved_split)
            .unwrap()
            .create()
            .unwrap();
        let restored_split_inputs = restored_split.inputs();
        assert!(
            restored_split_inputs
                .iter()
                .all(|input| !input.id.starts_with("family_"))
        );
        assert_eq!(
            restored_split_inputs
                .iter()
                .find(|input| input.id == "patterns [8]")
                .unwrap()
                .value,
            InputValue::Toggle(false)
        );
        assert_eq!(
            restored_split_inputs
                .iter()
                .find(|input| input.id == "patterns [9]")
                .unwrap()
                .value,
            InputValue::Toggle(true)
        );

        let mut study = IndicatorFactory::new().create("Hammer - Bullish").unwrap();
        let ids: Vec<String> = study.inputs().into_iter().map(|input| input.id).collect();
        assert_eq!(
            ids,
            [
                "trend",
                "recent_labels",
                "atr_ready",
                "body_average",
                "label_offset"
            ]
        );
        // Close 89.5 < SMA(50) 113.51, but SMA(50) > SMA(200) 92.5925.
        assert_eq!(marks(&mut study, &turned, 0).as_deref(), Some("H"));
        // After a rise SMA(50) is 75.29, below the hammer's close.
        assert_eq!(marks(&mut study, &rising, 0), None);
        assert!(matches!(
            study.set_input("family_hammer", InputValue::Toggle(false)),
            Err(StudyError::UnknownInput(_))
        ));
        study.set_input("trend", InputValue::Choice(1)).unwrap();
        let saved = serde_json::to_string(&StudyTemplate::from_study(study.as_ref())).unwrap();
        let mut restored = serde_json::from_str::<StudyTemplate>(&saved)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(restored.registered_name(), "Hammer - Bullish");
        assert_eq!(marks(&mut restored, &turned, 0), None);
        // On the long decline SMA(200) is 188.5025, above SMA(50).
        assert_eq!(marks(&mut restored, &long_fall, 0).as_deref(), Some("H"));

        // Literal saved on main before individual pattern studies: no trend detection,
        // bullish only, with Dragonfly Doji (toggle 7) disabled.
        let old = r#"{"name":"All Candlestick Patterns","inputs":[["trend",{"Choice":2}],["pattern_type",{"Choice":1}],["patterns [0]",{"Toggle":true}],["patterns [1]",{"Toggle":true}],["patterns [2]",{"Toggle":true}],["patterns [3]",{"Toggle":true}],["patterns [4]",{"Toggle":true}],["patterns [5]",{"Toggle":true}],["patterns [6]",{"Toggle":true}],["patterns [7]",{"Toggle":false}],["patterns [8]",{"Toggle":true}],["patterns [9]",{"Toggle":true}],["patterns [10]",{"Toggle":true}],["patterns [11]",{"Toggle":true}],["patterns [12]",{"Toggle":true}],["patterns [13]",{"Toggle":true}],["patterns [14]",{"Toggle":true}],["patterns [15]",{"Toggle":true}],["patterns [16]",{"Toggle":true}],["patterns [17]",{"Toggle":true}],["patterns [18]",{"Toggle":true}],["patterns [19]",{"Toggle":true}],["patterns [20]",{"Toggle":true}],["patterns [21]",{"Toggle":true}],["patterns [22]",{"Toggle":true}],["patterns [23]",{"Toggle":true}],["patterns [24]",{"Toggle":true}],["patterns [25]",{"Toggle":true}],["patterns [26]",{"Toggle":true}],["patterns [27]",{"Toggle":true}],["patterns [28]",{"Toggle":true}],["patterns [29]",{"Toggle":true}],["patterns [30]",{"Toggle":true}],["patterns [31]",{"Toggle":true}],["patterns [32]",{"Toggle":true}],["patterns [33]",{"Toggle":true}],["patterns [34]",{"Toggle":true}],["patterns [35]",{"Toggle":true}],["patterns [36]",{"Toggle":true}],["patterns [37]",{"Toggle":true}],["patterns [38]",{"Toggle":true}],["patterns [39]",{"Toggle":true}],["patterns [40]",{"Toggle":true}],["patterns [41]",{"Toggle":true}],["patterns [42]",{"Toggle":true}],["patterns [43]",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let template = serde_json::from_str::<StudyTemplate>(old).unwrap();
        let mut restored = template.create().unwrap();
        let old_inputs = restored.inputs();
        assert!(
            old_inputs
                .iter()
                .all(|input| !input.id.starts_with("family_"))
        );
        for k in 0..PATTERNS.len() {
            let input = old_inputs
                .iter()
                .find(|input| input.id == format!("patterns [{k}]"))
                .unwrap();
            assert_eq!(input.value, InputValue::Toggle(k != 7), "patterns [{k}]");
        }
        // Saved before the label limit: every label.
        assert!(
            old_inputs.iter().any(
                |input| input.id == "recent_labels" && input.value == InputValue::Toggle(false)
            )
        );
        // Saved on origin/main 6a0c8346b, before the 14-candle seed, the RGB (41, 98, 255) bullish
        // colour and the Doji pointer: each keeps its seed, colours and mark shape.
        let hammer = r#"{"name":"Hammer - Bullish","inputs":[["trend",{"Choice":0}],["recent_labels",{"Toggle":true}],["atr_ready",{"Toggle":true}],["body_average",{"Choice":0}],["label_offset",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[3,15,25,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let restored = serde_json::from_str::<StudyTemplate>(hammer)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(
            restored
                .inputs()
                .into_iter()
                .find(|input| input.id == "body_average")
                .map(|input| input.value),
            Some(InputValue::Choice(0))
        );
        assert_eq!(restored.plot_style(0).color, palette::LIGHT_BLUE);
        assert_eq!(
            restored.plot_style(1).color,
            Color32::from_rgba_premultiplied(3, 15, 25, 26)
        );
        let doji = r#"{"name":"Doji","inputs":[["recent_labels",{"Toggle":true}],["atr_ready",{"Toggle":true}],["label_offset",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true},{"color":[12,13,14,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[8,8,8,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let restored = serde_json::from_str::<StudyTemplate>(doji)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(
            restored.plot_style(0).plot_type,
            crate::studies::PlotType::Circles
        );
        let flat = walk((0..14).map(|i| 100.0 + f64::from(i % 2)));
        let dragonfly = with(flat.clone(), &[(100.0, 100.0625, 96.0, 100.0625)]);
        assert_eq!(
            marks(&mut restored, &dragonfly, 0).as_deref(),
            Some("H\nLLS")
        );
        let tri_star = with(
            flat.clone(),
            &[
                (100.0, 101.0, 99.0, 100.0),
                (102.0, 103.0, 101.0, 102.0),
                (100.0, 101.0, 99.0, 100.0),
            ],
        );
        assert_eq!(marks(&mut restored, &tri_star, 1), None);
        // Saved before the choice: the 14-body mean, so no Marubozu on the second candle.
        assert_eq!(marks(&mut restored, &long_white, 0), None);

        // Charts saved while every pattern study drew three lines and took the trend rule:
        // Kicking - Bearish without trend detection and an orange bearish line, Marubozu White -
        // Bullish on SMA50 and SMA200 with a teal bullish line.
        let kicking = r#"{"name":"Kicking - Bearish","inputs":[["trend",{"Choice":2}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let marubozu = r#"{"name":"Marubozu White - Bullish","inputs":[["trend",{"Choice":1}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[8,153,129,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        // Saved on origin/main 2be0b0108, when each single pattern had one plot.
        let doji = r#"{"name":"Doji","inputs":[["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[8,8,8,16],"untagged_plots":[0],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let engulfing = r#"{"name":"Engulfing - Bearish","inputs":[["trend",{"Choice":2}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[0],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        // Captured on origin/main b6346e7a9, with both plots visible.
        let hammer = r#"{"name":"Hammer - Bullish","inputs":[["trend",{"Choice":2}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[4,10,26,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let saves: [(&str, Color32, &[Ohlc], &str); 5] = [
            (hammer, palette::BLUE, &[(100.0, 100.5, 98.0, 100.5)], "H"),
            (
                kicking,
                Color32::from_rgb(255, 152, 0),
                &[(105.0, 107.0, 105.0, 107.0), (104.0, 104.0, 102.0, 102.0)],
                "K",
            ),
            (
                marubozu,
                Color32::from_rgb(8, 153, 129),
                &[(100.0, 102.0, 100.0, 102.0)],
                "MW",
            ),
            (doji, palette::GRAY, &[(100.0, 102.0, 98.0, 100.0625)], "D"),
            (
                engulfing,
                palette::RED,
                &[
                    (100.5, 101.25, 100.25, 101.0),
                    (101.25, 101.5, 99.75, 100.0),
                ],
                "BE",
            ),
        ];
        for (saved, color, bars, abbr) in saves {
            let template = serde_json::from_str::<StudyTemplate>(saved).unwrap();
            let name = template.name.as_str();
            let mut restored = template.create().unwrap();
            assert_eq!(restored.registered_name(), name);
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == "atr_ready")
                    .unwrap()
                    .value,
                InputValue::Toggle(false),
                "{name}"
            );
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == "recent_labels")
                    .unwrap()
                    .value,
                InputValue::Toggle(false),
                "{name}"
            );
            let consecutive = restored
                .inputs()
                .into_iter()
                .find(|input| input.id == "consecutive_candles");
            assert_eq!(
                consecutive.map(|input| input.value),
                matches!(name, "Kicking - Bearish" | "Engulfing - Bearish")
                    .then_some(InputValue::Toggle(false)),
                "{name}"
            );
            if let Some(input) = restored
                .inputs()
                .iter()
                .find(|input| input.id == "background_reveal")
            {
                assert_eq!(input.value, InputValue::Toggle(false), "{name}");
            }
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == "label_offset")
                    .unwrap()
                    .value,
                InputValue::Toggle(false),
                "{name}"
            );
            if let Some(input) = restored
                .inputs()
                .iter()
                .find(|input| input.id == "body_average")
            {
                assert_eq!(
                    input.value,
                    InputValue::Choice(1),
                    "{name}: earlier body average"
                );
            }
            assert_eq!(
                restored.inputs().iter().any(|input| input.id == "trend"),
                matches!(name, "Engulfing - Bearish" | "Hammer - Bullish"),
                "{name}"
            );
            assert_eq!(restored.settings().plots.len(), 2, "{name}");
            assert_eq!(
                restored.plot_style(1).visible,
                name == "Hammer - Bullish",
                "{name}"
            );
            assert_eq!(
                restored.plot_style(1).plot_type,
                crate::studies::PlotType::BackgroundColor,
                "{name}"
            );
            assert_eq!(restored.plot_style(0).color, color, "{name}");
            let data = with(flat.clone(), bars);
            restored.calculate(&data);
            let marked: Vec<(usize, String)> = (0..data.len())
                .filter_map(|bar| Some((bar, restored.plot_text(0, bar)?)))
                .collect();
            assert_eq!(marked, [(data.len() - 1, abbr.to_owned())], "{name}");
            if name == "Kicking - Bearish" {
                let tinted: Vec<_> = (0..data.len())
                    .filter(|&i| restored.values().value(1, i).is_some())
                    .collect();
                assert_eq!(tinted, (flat.len()..data.len()).collect::<Vec<_>>());
            }
            if name == "Hammer - Bullish" {
                assert_eq!(restored.settings(), template.settings);
                let long = with(walk((0..40).map(|i| 100.0 + f64::from(i % 2))), bars);
                restored.calculate(&long);
                assert_eq!(
                    restored.values().value(0, 40),
                    Some(98.0),
                    "saved candle-edge anchor"
                );
                let short = with(
                    Vec::new(),
                    &[(100.0, 102.0, 100.0, 102.0), (100.0, 100.5, 98.0, 100.5)],
                );
                restored.calculate(&short);
                assert_eq!(
                    restored.alert_condition(0, 1),
                    Some(false),
                    "saved mean seed"
                );
            }
        }

        // Captured on origin/main 18730ee82, after body-average and Background choices.
        let harami = r#"{"name":"Harami - Bearish","inputs":[["trend",{"Choice":2}],["body_average",{"Choice":0}],["label_offset",{"Toggle":true}],["consecutive_candles",{"Toggle":false}],["background_reveal",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[25,6,7,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let template: StudyTemplate = serde_json::from_str(harami).unwrap();
        let mut restored = template.create().unwrap();
        let (data, completions) = repeated("Harami - Bearish");
        for _ in 0..2 {
            restored.calculate(&data);
            let labelled: Vec<_> = (0..data.len())
                .filter(|&bar| restored.plot_text(0, bar).is_some())
                .collect();
            assert_eq!(labelled, completions, "earlier unlimited labels");
            assert_eq!(restored.settings(), template.settings);
            let json =
                serde_json::to_string(&StudyTemplate::from_study(restored.as_ref())).unwrap();
            restored = serde_json::from_str::<StudyTemplate>(&json)
                .unwrap()
                .create()
                .unwrap();
        }
        let mut gapped = data[..62].to_vec();
        gapped.insert(61, Bar::whitespace(Utc::now()));
        restored.calculate(&gapped);
        assert_eq!(
            restored.alert_condition(0, 62),
            Some(true),
            "earlier skipped candle"
        );
        assert_eq!(restored.plot_text(0, 62).as_deref(), Some("BH"));

        // Saved on origin/main b6346e7a9, before Consecutive candles only: Dark Cloud Cover -
        // Bearish without trend detection restores with the choice off and still finds the
        // pattern across a whitespace bar.
        let dark_cloud = r#"{"name":"Dark Cloud Cover - Bearish","inputs":[["trend",{"Choice":2}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[25,6,7,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let mut restored = serde_json::from_str::<StudyTemplate>(dark_cloud)
            .unwrap()
            .create()
            .unwrap();
        let consecutive = restored
            .inputs()
            .into_iter()
            .find(|input| input.id == "consecutive_candles")
            .map(|input| input.value);
        assert_eq!(consecutive, Some(InputValue::Toggle(false)));
        let mut data = with(flat.clone(), &[(100.0, 103.5, 99.5, 103.0)]);
        data.push(Bar::whitespace(Utc::now()));
        let data = with(data, &[(104.0, 104.5, 101.0, 101.25)]);
        assert_eq!(marks(&mut restored, &data, 0).as_deref(), Some("DCC"));

        // In the form origin/main febd7e8b6 saves, when Abandoned Baby offered Body average.
        let abandoned = r#"{"name":"Abandoned Baby - Bearish","inputs":[["trend",{"Choice":2}],["recent_labels",{"Toggle":true}],["atr_ready",{"Toggle":true}],["body_average",{"Choice":1}],["label_offset",{"Toggle":true}],["consecutive_candles",{"Toggle":true}],["background_reveal",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.CandlestickPatterns.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[25,6,7,26],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let template: StudyTemplate = serde_json::from_str(abandoned).unwrap();
        let mut restored = template.create().unwrap();
        let ids: Vec<String> = restored
            .inputs()
            .into_iter()
            .map(|input| input.id)
            .collect();
        assert_eq!(
            ids,
            [
                "trend",
                "recent_labels",
                "atr_ready",
                "label_offset",
                "consecutive_candles",
                "background_reveal",
                "calculation_symbol",
                "calculation_timeframe",
                "wait_for_close",
            ]
        );
        assert!(matches!(
            restored.set_input("body_average", InputValue::Choice(1)),
            Err(StudyError::UnknownInput(_))
        ));
        assert_eq!(restored.settings(), template.settings);
        let data = with(
            flat.clone(),
            &[
                (102.0, 103.0, 99.5, 102.5),
                (104.0, 105.0, 103.5, 104.0625),
                (103.0, 103.25, 100.0, 100.5),
            ],
        );
        restored.calculate(&data);
        assert_eq!(
            restored.alert_condition(0, data.len() - 1),
            Some(true),
            "short first candle"
        );
    }

    /// Each pattern's own study offers the trend rule only when its rule reads the trend and
    /// Consecutive candles only when it has two or more candles, and draws its side's marks and
    /// an independently editable Background plot.
    #[test]
    fn single_studies_offer_only_the_settings_they_use() {
        use crate::studies::{IndicatorFactory, PlotType};

        assert_eq!(
            CandlestickPatterns::default().plot_style(0).color,
            palette::BLUE
        );
        assert_eq!(
            CandlestickPatterns::default().plot_style(2).plot_type,
            PlotType::Circles
        );
        // The rules without a trend condition in the definitions above.
        let trendless = [
            "Doji",
            "Gravestone Doji - Bearish",
            "Kicking - Bearish",
            "Kicking - Bullish",
            "Long Lower Shadow - Bullish",
            "Long Upper Shadow - Bearish",
            "Marubozu Black - Bearish",
            "Marubozu White - Bullish",
            "Spinning Top Black",
            "Spinning Top White",
            "Three Black Crows - Bearish",
            "Three White Soldiers - Bullish",
        ];
        let average_free = [
            "Abandoned Baby - Bearish",
            "Abandoned Baby - Bullish",
            "Doji",
            "Dragonfly Doji - Bullish",
            "Falling Window - Bearish",
            "Gravestone Doji - Bearish",
            "Long Lower Shadow - Bullish",
            "Long Upper Shadow - Bearish",
            "Rising Window - Bullish",
            "Spinning Top Black",
            "Spinning Top White",
            "Tri-Star - Bearish",
            "Tri-Star - Bullish",
        ];
        let factory = IndicatorFactory::new();
        let changed = Color32::from_rgb(1, 2, 3);
        for pattern in &PATTERNS {
            let label = pattern.label;
            let mut study = factory.create(label).unwrap();
            let ids: Vec<String> = study.inputs().into_iter().map(|input| input.id).collect();
            let mut expected = Vec::new();
            if !trendless.contains(&label) {
                expected.push("trend");
            }
            expected.push("recent_labels");
            expected.push("atr_ready");
            if !average_free.contains(&label) {
                expected.push("body_average");
            }
            expected.push("label_offset");
            let one_candle = [
                "Doji",
                "Dragonfly Doji - Bullish",
                "Gravestone Doji - Bearish",
                "Hammer - Bullish",
                "Hanging Man - Bearish",
                "Inverted Hammer - Bullish",
                "Long Lower Shadow - Bullish",
                "Long Upper Shadow - Bearish",
                "Marubozu Black - Bearish",
                "Marubozu White - Bullish",
                "Shooting Star - Bearish",
                "Spinning Top Black",
                "Spinning Top White",
            ];
            if !one_candle.contains(&label) {
                expected.push("consecutive_candles");
                expected.push("background_reveal");
            }
            assert_eq!(ids, expected, "{label}");
            if !one_candle.contains(&label) {
                let input = study
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == "consecutive_candles")
                    .unwrap();
                assert_eq!(input.value, InputValue::Toggle(true), "{label}");
                assert_eq!(input.default, InputValue::Toggle(true), "{label}");
            }
            let (side, color, shape) = if label.ends_with(" - Bullish") {
                ("Bullish", palette::BLUE, PlotType::TriangleUp)
            } else if label.ends_with(" - Bearish") {
                ("Bearish", palette::RED, PlotType::TriangleDown)
            } else {
                let shape = if label == "Doji" {
                    PlotType::TriangleUp
                } else {
                    PlotType::Circles
                };
                ("Neutral", palette::GRAY, shape)
            };
            assert_eq!(study.line_names(), [side, "Background"], "{label}");
            let background = study.plot_style(1);
            assert_eq!(background.plot_type, PlotType::BackgroundColor, "{label}");
            assert!(background.visible && study.plot_color_only(1), "{label}");
            let (r, g, b) = match side {
                "Bullish" => (41, 98, 255),
                "Bearish" => (242, 54, 69),
                _ => (120, 123, 134),
            };
            assert_eq!(
                background.color,
                Color32::from_rgba_unmultiplied(r, g, b, 26),
                "{label}"
            );
            assert_eq!(study.alert_outputs(), [(0, side.into())], "{label}");
            assert_eq!(study.plot_text(1, 0), None);
            assert_eq!(study.plot_tooltip(1, 0), None);
            study.set_color(1, changed);
            assert_eq!(study.plot_style(1).color, changed, "{label}");
            assert_eq!(study.plot_style(0).color, color, "{label}");
            let style = study.plot_style(0);
            assert_eq!((style.color, style.plot_type), (color, shape), "{label}");
            study.set_color(0, changed);
            assert_eq!(study.plot_style(0).color, changed, "{label}");
            let saved = crate::studies::StudyTemplate::from_study(study.as_ref());
            let restored = saved.create().unwrap();
            assert_eq!(restored.settings(), saved.settings, "{label}");
            let restored_inputs = restored.inputs();
            for input in study.inputs() {
                assert_eq!(
                    restored_inputs
                        .iter()
                        .find(|saved| saved.id == input.id)
                        .map(|saved| &saved.value),
                    Some(&input.value),
                    "{label}: current {}",
                    input.id
                );
            }
            assert!(restored.plot_style(1).visible, "{label}");
            assert_eq!(restored.plot_style(1).color, changed, "{label}");
        }
    }
}
