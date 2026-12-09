//! Automatic chart patterns found in confirmed swing pivots.
//!
//! [`ChartPatterns`] detects continuation formations (flags, pennants, rectangles and
//! triangles), reversal formations (cup and handle, double and triple tops and bottoms,
//! head and shoulders), or every formation together, including wedges, in a bar history, and
//! returns each one's anchors, boundary segments, direction and confirmation time through
//! [`ChartPatterns::formations`]. Developing formations are told apart from confirmed ones, a
//! formation whose last point is not yet a pivot can be reported in progress, and every
//! confirmed formation is marked on the bar that confirms it. The factory also offers each
//! formation under its own name.

use super::clamp_param;
use super::swings::{Swing, Swings};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, InputKind, InputValue, StudyInput,
};
use egui::Color32;
use std::collections::VecDeque;

/// A flag's end width stays within this fraction of its start width, and a pennant, triangle
/// or other converging pair of lines ends at most this fraction narrower.
const SLACK: f64 = 0.25;
/// Pivots kept: enough for the longest formation, eight touches on each of two boundaries.
const MAX_PIVOTS: usize = 16;
/// Developing formations kept; the oldest is dropped first.
const MAX_PENDING: usize = 8;
/// Confirmed formations kept; the oldest is dropped first.
const MAX_CONFIRMED: usize = 64;
/// Source bars a formation's first anchor lies among, with Latest 600 bars only.
const HISTORY: usize = 600;
/// A cup spans at least this many bars, whatever the minimum length.
const MIN_CUP: usize = 20;

/// The formation a detector looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormationKind {
    /// A rise, then a falling channel; confirms above it.
    BullFlag,
    /// A fall, then a rising channel; confirms below it.
    BearFlag,
    /// A rise, then converging lines; confirms above them.
    BullPennant,
    /// A fall, then converging lines; confirms below them.
    BearPennant,
    /// Flat highs over flat lows; confirms in the direction of the break.
    Rectangle,
    /// Flat highs over rising lows; confirms above.
    AscendingTriangle,
    /// Falling highs over flat lows; confirms below.
    DescendingTriangle,
    /// Falling highs over rising lows; confirms in the direction of the break.
    SymmetricalTriangle,
    /// A rounded fall and recovery to the same level, a small pullback, then a break above the
    /// handle's falling trend line, or above the rim while the handle has none.
    CupAndHandle,
    /// The mirror image: a rounded rise and return, a small bounce, then a break below the
    /// handle's rising trend line, or below the rim while the handle has none.
    InvertedCupAndHandle,
    /// Two tops at the same level; confirms below the valley between them.
    DoubleTop,
    /// Two bottoms at the same level; confirms above the peak between them.
    DoubleBottom,
    /// Three tops at the same level; confirms below the lower valley.
    TripleTop,
    /// Three bottoms at the same level; confirms above the higher peak.
    TripleBottom,
    /// A head above two shoulders; confirms below the neckline through the valleys.
    HeadAndShoulders,
    /// A head below two shoulders; confirms above the neckline through the peaks.
    InverseHeadAndShoulders,
    /// Rising highs over more steeply rising lows; confirms below.
    RisingWedge,
    /// Falling lows under more steeply falling highs; confirms above.
    FallingWedge,
}

/// Every formation, as [`ChartPatterns::all`] lists them: the continuation family, the reversal
/// family, then the wedges.
static ALL_KINDS: [FormationKind; 18] = [
    FormationKind::BullFlag,
    FormationKind::BearFlag,
    FormationKind::BullPennant,
    FormationKind::BearPennant,
    FormationKind::Rectangle,
    FormationKind::AscendingTriangle,
    FormationKind::DescendingTriangle,
    FormationKind::SymmetricalTriangle,
    FormationKind::CupAndHandle,
    FormationKind::InvertedCupAndHandle,
    FormationKind::DoubleTop,
    FormationKind::DoubleBottom,
    FormationKind::TripleTop,
    FormationKind::TripleBottom,
    FormationKind::HeadAndShoulders,
    FormationKind::InverseHeadAndShoulders,
    FormationKind::RisingWedge,
    FormationKind::FallingWedge,
];

impl FormationKind {
    fn label(self) -> &'static str {
        match self {
            Self::BullFlag => "Bull Flag",
            Self::BearFlag => "Bear Flag",
            Self::BullPennant => "Bull Pennant",
            Self::BearPennant => "Bear Pennant",
            Self::Rectangle => "Rectangle",
            Self::AscendingTriangle => "Ascending Triangle",
            Self::DescendingTriangle => "Descending Triangle",
            Self::SymmetricalTriangle => "Symmetrical Triangle",
            Self::CupAndHandle => "Cup and Handle",
            Self::InvertedCupAndHandle => "Inverted Cup and Handle",
            Self::DoubleTop => "Double Top",
            Self::DoubleBottom => "Double Bottom",
            Self::TripleTop => "Triple Top",
            Self::TripleBottom => "Triple Bottom",
            Self::HeadAndShoulders => "Head and Shoulders",
            Self::InverseHeadAndShoulders => "Inverse Head and Shoulders",
            Self::RisingWedge => "Rising Wedge",
            Self::FallingWedge => "Falling Wedge",
        }
    }

    fn abbreviation(self) -> &'static str {
        match self {
            Self::BullFlag => "BF",
            Self::BearFlag => "SF",
            Self::BullPennant => "BP",
            Self::BearPennant => "SP",
            Self::Rectangle => "REC",
            Self::AscendingTriangle => "ATR",
            Self::DescendingTriangle => "DTR",
            Self::SymmetricalTriangle => "STR",
            Self::CupAndHandle => "CH",
            Self::InvertedCupAndHandle => "ICH",
            Self::DoubleTop => "DT",
            Self::DoubleBottom => "DB",
            Self::TripleTop => "TT",
            Self::TripleBottom => "TB",
            Self::HeadAndShoulders => "HS",
            Self::InverseHeadAndShoulders => "IHS",
            Self::RisingWedge => "RW",
            Self::FallingWedge => "FW",
        }
    }

    /// The direction the formation resolves in, `None` for a two-sided one.
    fn expected(self) -> Option<PatternDirection> {
        match self {
            Self::BullFlag
            | Self::BullPennant
            | Self::AscendingTriangle
            | Self::CupAndHandle
            | Self::DoubleBottom
            | Self::TripleBottom
            | Self::InverseHeadAndShoulders
            | Self::FallingWedge => Some(PatternDirection::Bullish),
            Self::BearFlag
            | Self::BearPennant
            | Self::DescendingTriangle
            | Self::InvertedCupAndHandle
            | Self::DoubleTop
            | Self::TripleTop
            | Self::HeadAndShoulders
            | Self::RisingWedge => Some(PatternDirection::Bearish),
            Self::Rectangle | Self::SymmetricalTriangle => None,
        }
    }

    /// Whether the price path runs on to the breakout boundary on the breakout bar: double and
    /// triple tops and bottoms and head and shoulders.
    fn crosses_neckline(self) -> bool {
        matches!(
            self,
            Self::DoubleTop
                | Self::DoubleBottom
                | Self::TripleTop
                | Self::TripleBottom
                | Self::HeadAndShoulders
                | Self::InverseHeadAndShoulders
        )
    }

    /// Whether the formation follows a pole: a flag or a pennant.
    fn has_pole(self) -> bool {
        matches!(
            self,
            Self::BullFlag | Self::BearFlag | Self::BullPennant | Self::BearPennant
        )
    }
}

/// Which formations a [`ChartPatterns`] study looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternFamily {
    /// Flags, pennants, rectangles and triangles.
    Continuation,
    /// Cup and handle, double and triple tops and bottoms, head and shoulders.
    Reversal,
}

impl PatternFamily {
    /// Every family.
    pub(crate) const ALL: [Self; 2] = [Self::Continuation, Self::Reversal];

    pub(crate) fn kinds(self) -> &'static [FormationKind] {
        match self {
            Self::Continuation => &[
                FormationKind::BullFlag,
                FormationKind::BearFlag,
                FormationKind::BullPennant,
                FormationKind::BearPennant,
                FormationKind::Rectangle,
                FormationKind::AscendingTriangle,
                FormationKind::DescendingTriangle,
                FormationKind::SymmetricalTriangle,
            ],
            Self::Reversal => &[
                FormationKind::CupAndHandle,
                FormationKind::InvertedCupAndHandle,
                FormationKind::DoubleTop,
                FormationKind::DoubleBottom,
                FormationKind::TripleTop,
                FormationKind::TripleBottom,
                FormationKind::HeadAndShoulders,
                FormationKind::InverseHeadAndShoulders,
            ],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Continuation => "Continuation Chart Patterns",
            Self::Reversal => "Reversal Chart Patterns",
        }
    }
}

/// The formations a study looks for: a family, every formation, or one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Family(PatternFamily),
    All,
    One(FormationKind),
}

impl Scope {
    fn kinds(self) -> &'static [FormationKind] {
        match self {
            Self::Family(family) => family.kinds(),
            Self::All => &ALL_KINDS,
            Self::One(kind) => {
                let at = ALL_KINDS.iter().position(|&k| k == kind).unwrap();
                &ALL_KINDS[at..=at]
            }
        }
    }

    /// Whether the scope holds a formation of `family`; wedges count as continuation.
    fn covers(self, family: PatternFamily) -> bool {
        let reversal = |kind: &FormationKind| PatternFamily::Reversal.kinds().contains(kind);
        self.kinds()
            .iter()
            .any(|kind| reversal(kind) == (family == PatternFamily::Reversal))
    }
}

/// The side a confirmed formation points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternDirection {
    /// A break above the formation.
    Bullish,
    /// A break below the formation.
    Bearish,
}

/// Where a formation stands before and after its breakout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormationStatus {
    /// All its pivots are known but no close has broken its boundary yet.
    Developing,
    /// A close broke out on [`Formation::confirmed_at`], without reaching the target or failing.
    Awaiting,
    /// The price reached [`Formation::target`] on [`Formation::resolved_at`].
    Reached,
    /// A close broke the guard before breakout, or price passed the failure level before
    /// reaching the target, on [`Formation::resolved_at`].
    Failed,
    /// A bar after breakout reached the target and passed the failure level, with no known
    /// order, on [`Formation::resolved_at`].
    Indefinable,
    /// A formation whose last point is not yet a pivot, the most extreme bar since the pivot
    /// before standing in for it, and for a flag or pennant possibly its fourth point too: it
    /// moves or disappears with later bars, never confirms or marks a bar, and raises New pattern
    /// only, and with `legacy_drawings` on no alert at all.
    InProgress,
}

/// A detected formation, with bar indices into the calculated bars.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Formation {
    /// The formation's shape.
    pub kind: FormationKind,
    /// Where the formation stands.
    pub status: FormationStatus,
    /// The breakout direction; before a breakout, including a failure before one, the direction
    /// its kind resolves in, `None` for a rectangle or symmetrical triangle.
    pub direction: Option<PatternDirection>,
    /// The pivots that form it, as bar index and price, oldest first; the last one or two of a
    /// formation in progress are the bars that stand in for pivots not yet known.
    pub anchors: Vec<(usize, f64)>,
    /// Where the trend into the formation starts, which Trend height or Cup max rollback
    /// measured, as bar index and price; `None` when no such rule applied.
    pub trend_start: Option<(usize, f64)>,
    /// The price path drawn through the formation, as bar index and price: from `trend_start`,
    /// or for a double or triple top or bottom or a head and shoulders from the pivot before
    /// its first anchor, through its anchors, a cup's rims and low joined by a curve sampled at
    /// up to 8 bars per side, and for a double or triple top or bottom or a head and shoulders
    /// that broke out, on to its breakout boundary on the breakout bar. With `legacy_drawings`
    /// on, as studies saved before restore, from `trend_start` through the anchors only.
    pub path: Vec<(usize, f64)>,
    /// Boundary segments as bar index and price at each end. They end at the breakout bar, the
    /// failure bar for a failure before breakout, or the last bar while developing. A cup bounded
    /// by its handle's line draws that line from the right rim, then its rim from the left rim to
    /// the right rim.
    pub boundaries: Vec<[(usize, f64); 2]>,
    /// The bar whose close broke out.
    pub confirmed_at: Option<usize>,
    /// The breakout boundary on the breakout bar plus (bullish) or minus (bearish) the height.
    /// `None` before a breakout, including a formation that failed before one.
    pub target: Option<f64>,
    /// The bar on which the target was reached, the formation failed or became indefinable;
    /// `None` while developing or awaiting.
    pub resolved_at: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Config {
    strength: usize,
    min_length: usize,
    max_length: usize,
    tolerance: f64,
    touches: usize,
    pole: f64,
    depth: f64,
    handle: f64,
    /// How far a flag's or pennant's bars may reach beyond its lines, in percent of the distance
    /// between them.
    deviation: f64,
    /// The largest pullback of a flag or pennant from the end of its pole, in percent of the pole.
    rollback: f64,
    /// Whether formations whose last point is not yet a pivot are reported.
    in_progress: bool,
    /// The largest spread of a triple top's or bottom's three extremes, and of its two pivots
    /// between them, in percent of the pattern's height.
    tops_tolerance: f64,
    intermediate_tolerance: f64,
    /// How high the trend into a double top or bottom or a head and shoulders rises (falls), from
    /// the pivot before the formation to its first top (bottom) or left shoulder, at least, in
    /// percent of the formation's height; 0 requires no trend.
    trend_height: f64,
    /// Whether a cup needs a trend into its left rim, from the pivot before it, of which the cup
    /// gives back at most `cup_rollback` percent between that rim and its extreme.
    cup_trend: bool,
    cup_rollback: f64,
    /// Whether only formations whose first anchor lies among the latest `HISTORY` source bars are
    /// kept, without a limit on their count.
    recent: bool,
    /// Whether tolerance and depth are percentages of the price, as studies saved before they
    /// measured the formation's height restore; the original calculation always measures the
    /// price.
    price_tolerance: bool,
    /// Whether a cup breaks out along its handle's trend line once the handle has one, in place
    /// of its rim; studies saved before restore with it off, and the original calculation always
    /// uses the rim.
    handle_line: bool,
    /// Whether every close from a rectangle's, triangle's or wedge's first pivot to its last stays
    /// on or between its lines, a rectangle's lines are horizontal through its outermost high and
    /// low, and a head and shoulders fails on a close beyond its right shoulder; studies saved
    /// before restore with it off, and the original calculation never applies it.
    held_boundaries: bool,
    /// Whether flags, pennants and triples follow the rules of studies saved before the inputs
    /// above, the preceding trend, cup rollback and Second top rules are skipped, nothing is in
    /// progress and every intersecting formation is drawn.
    original_calculation: bool,
    /// Whether drawings and New pattern follow studies saved before the price path ran on past the
    /// anchors: the path joins `trend_start` and the anchors only, a pennant draws no target before
    /// its breakout, every breakout is marked whatever the display filters draw, and New pattern
    /// is raised when the last pivot of a new formation becomes known. Studies saved before
    /// restore with it on.
    legacy_drawings: bool,
}

impl Config {
    fn of(scope: Scope) -> Self {
        let reversal = !scope.covers(PatternFamily::Continuation);
        let flags = scope.kinds().iter().any(|kind| kind.has_pole());
        let trend_height = match scope {
            Scope::One(
                FormationKind::DoubleTop
                | FormationKind::DoubleBottom
                | FormationKind::HeadAndShoulders
                | FormationKind::InverseHeadAndShoulders,
            ) => 50.0,
            _ => 0.0,
        };
        Self {
            strength: 5,
            min_length: if reversal { 10 } else { 8 },
            max_length: if flags {
                600
            } else if reversal {
                200
            } else {
                120
            },
            tolerance: 10.0,
            touches: 2,
            pole: 5.0,
            depth: 3.0,
            handle: 50.0,
            deviation: 10.0,
            rollback: 50.0,
            in_progress: true,
            tops_tolerance: 10.0,
            intermediate_tolerance: 10.0,
            trend_height,
            cup_trend: false,
            cup_rollback: 50.0,
            recent: true,
            price_tolerance: false,
            handle_line: true,
            held_boundaries: true,
            original_calculation: false,
            legacy_drawings: false,
        }
    }

    /// Whether closes must stay within the boundaries before breakout.
    fn holds(&self) -> bool {
        self.held_boundaries && !self.original_calculation
    }

    /// Whether tolerance and depth are percentages of the price rather than of the height.
    fn by_price(&self) -> bool {
        self.price_tolerance || self.original_calculation
    }
}

/// The rules a study finds each of its formations with, and the swings they share.
#[derive(Clone, Copy, Debug)]
struct Rules {
    /// The pivots, the bars kept, the age limit, the original calculation and In Progress.
    swing: Config,
    /// Per slot of the scope's kinds, the rules that formation is found with.
    kinds: [Config; 18],
    /// Whether formations other than flags and pennants are previewed in progress.
    previews: bool,
}

impl Rules {
    /// The longest span any formation may take, for the bars kept.
    fn longest(&self, slots: usize) -> usize {
        self.kinds[..slots]
            .iter()
            .map(|config| config.max_length)
            .max()
            .unwrap_or(0)
    }
}

/// A usable bar, kept for the rules that read every bar of a formation.
#[derive(Clone, Copy, Debug)]
struct PatternBar {
    /// Position among the usable bars.
    position: usize,
    /// Index in the calculated bars.
    index: usize,
    time: chrono::DateTime<chrono::Utc>,
    high: f64,
    low: f64,
    close: f64,
}

/// A straight line in position and price.
#[derive(Clone, Copy, Debug)]
struct Line {
    seq: f64,
    price: f64,
    slope: f64,
    /// The position of the second point the line runs through, where it takes that point's
    /// price exactly.
    end: f64,
    end_price: f64,
}

impl Line {
    fn through(a: &Swing, b: &Swing) -> Self {
        Self {
            seq: a.position as f64,
            price: a.price,
            slope: (b.price - a.price) / (b.position as f64 - a.position as f64),
            end: b.position as f64,
            end_price: b.price,
        }
    }

    /// The price at `seq`, exactly that of a point the line runs through, so a bar at one of
    /// its own anchors never lies beyond it by rounding.
    fn at(&self, seq: usize) -> f64 {
        let seq = seq as f64;
        if seq == self.end {
            self.end_price
        } else {
            self.price + self.slope * (seq - self.seq)
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Outcome {
    Confirm(PatternDirection),
    Fail,
    Expire,
}

/// A formation whose pivots are known, waiting for a close beyond a boundary.
#[derive(Clone, Debug)]
struct Candidate {
    kind: FormationKind,
    anchors: Vec<Swing>,
    /// The pivot where a measured preceding trend starts, `None` unless a trend rule required one.
    trend: Option<Swing>,
    /// The pivot before the first anchor of a double or triple top or bottom or a head and
    /// shoulders, where its path starts; `None` for other kinds or when no pivot precedes it.
    before: Option<Swing>,
    /// Whether the path joins `trend` and the anchors only, without `before`, a cup's curve or
    /// the leg to the neckline, as studies saved before those were drawn restore.
    legacy_path: bool,
    /// Index of the anchor the drawn boundaries start at.
    from: usize,
    upper: Line,
    lower: Line,
    on_up: Outcome,
    on_down: Outcome,
    /// Whether the upper and lower line are reported as boundaries.
    shown: [bool; 2],
    /// The height projected from the breakout boundary.
    height: f64,
    /// Failure below this price after a bullish breakout, above it after a bearish one.
    fail: [f64; 2],
    /// The longest span of the rule set that found this candidate, for expiry.
    max_length: usize,
    /// A cup's handle pivot whose line from the right rim is the flattest: a high after the
    /// handle's low, every handle high since on or under its line, or for an inverted cup a low
    /// above its line. While that pivot lies below (above) the right rim, its line is the
    /// breakout boundary in place of the rim.
    handle: Option<Swing>,
}

impl Candidate {
    /// Take `pivot`, the newest swing, into a cup's handle line when it is a handle high (low)
    /// after the handle's low (high).
    fn follow_handle(&mut self, pivot: Swing) {
        let bull = match self.kind {
            FormationKind::CupAndHandle => true,
            FormationKind::InvertedCupAndHandle => false,
            _ => return,
        };
        let (left, rim) = (self.anchors[0], self.anchors[2]);
        if pivot.high != bull || pivot.position <= self.anchors[3].position {
            return;
        }
        let side = if bull { 1.0 } else { -1.0 };
        let slope = |p: &Swing| side * (p.price - rim.price) / (p.position - rim.position) as f64;
        if self.handle.is_none_or(|kept| slope(&pivot) > slope(&kept)) {
            self.handle = Some(pivot);
        }
        let line = self
            .handle
            .map(|h| Line::through(&rim, &h))
            .filter(|line| line.slope.is_finite() && side * line.slope < 0.0);
        let boundary = line.unwrap_or_else(|| {
            level(if bull {
                left.price.max(rim.price)
            } else {
                left.price.min(rim.price)
            })
        });
        if bull {
            self.upper = boundary;
        } else {
            self.lower = boundary;
        }
        self.from = if line.is_some() { 2 } else { 0 };
    }

    fn resolve(&self, close: f64, seq: usize) -> Option<Outcome> {
        let upper = self.upper.at(seq);
        let lower = self.lower.at(seq);
        // Lines that have met leave nothing to break out of.
        if seq - self.anchors[0].position > self.max_length || upper <= lower {
            Some(Outcome::Expire)
        } else if close > upper {
            Some(self.on_up)
        } else if close < lower {
            Some(self.on_down)
        } else {
            None
        }
    }

    fn formation(
        &self,
        direction: Option<PatternDirection>,
        status: FormationStatus,
        confirmed_at: Option<usize>,
        end: (usize, usize),
    ) -> Formation {
        let start = self.anchors[self.from];
        let mut boundaries: Vec<_> = [self.upper, self.lower]
            .iter()
            .zip(self.shown)
            .filter(|&(_, shown)| shown)
            .map(|(line, _)| {
                [
                    (start.index, line.at(start.position)),
                    (end.1, line.at(end.0)),
                ]
            })
            .collect();
        if self.from == 2
            && matches!(
                self.kind,
                FormationKind::CupAndHandle | FormationKind::InvertedCupAndHandle
            )
        {
            let (left, right) = (self.anchors[0], self.anchors[2]);
            let rim = if self.kind == FormationKind::CupAndHandle {
                left.price.max(right.price)
            } else {
                left.price.min(right.price)
            };
            boundaries.push([(left.index, rim), (right.index, rim)]);
        }
        let anchors: Vec<_> = self.anchors.iter().map(|p| (p.index, p.price)).collect();
        let before = self.before.filter(|_| !self.legacy_path);
        let mut path: Vec<_> = self
            .trend
            .or(before)
            .map(|p| (p.index, p.price))
            .into_iter()
            .collect();
        if !self.legacy_path
            && matches!(
                self.kind,
                FormationKind::CupAndHandle | FormationKind::InvertedCupAndHandle
            )
        {
            let (left, low, right) = (anchors[0], anchors[1], anchors[2]);
            path.extend(curve(low, left).into_iter().rev());
            path.extend(curve(low, right).into_iter().skip(1));
            path.extend(&anchors[3..]);
        } else {
            path.extend(&anchors);
        }
        Formation {
            kind: self.kind,
            status,
            direction,
            anchors,
            trend_start: self.trend.map(|p| (p.index, p.price)),
            path,
            boundaries,
            confirmed_at,
            target: None,
            resolved_at: None,
        }
    }
}

/// `a` and `b` differ by at most `tolerance` percent of their mean.
fn near(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance / 100.0 * (a.abs() + b.abs()) / 2.0
}

/// Whether `a` and `b` are even: within `tolerance` percent of `height`, a positive finite
/// height, or, by the price rule, of their mean.
fn even(config: &Config, a: f64, b: f64, height: f64) -> bool {
    if config.by_price() {
        near(a, b, config.tolerance)
    } else {
        // Percentages scale the height last, so a finite limit stays finite.
        height > 0.0 && height.is_finite() && (a - b).abs() <= height * (config.tolerance / 100.0)
    }
}

fn last_pivots(pivots: &VecDeque<Swing>, count: usize) -> Option<Vec<Swing>> {
    (pivots.len() >= count).then(|| pivots.iter().skip(pivots.len() - count).copied().collect())
}

/// The pivot before the last `count` and how far price rose (`side` 1) or fell (`side` -1) from it
/// to the first of them; `None` without such a pivot or a positive, finite move.
fn trend_before(pivots: &VecDeque<Swing>, count: usize, side: f64) -> Option<(Swing, f64)> {
    let w = last_pivots(pivots, count + 1)?;
    let trend = side * (w[1].price - w[0].price);
    (trend > 0.0 && trend.is_finite()).then_some((w[0], trend))
}

/// A flag or pennant: a pole from the first pivot to the second, then lines through the
/// second and fourth pivots and through the third and fifth. `bars` holds the latest usable bars.
fn flag(
    config: &Config,
    pivots: &VecDeque<Swing>,
    bars: &VecDeque<PatternBar>,
    bull: bool,
    pennant: bool,
) -> Option<Candidate> {
    let w = last_pivots(pivots, 5)?;
    if w[0].high == bull || (w[1].price > w[0].price) != bull {
        return None;
    }
    let pole = (w[1].price - w[0].price).abs() / w[0].price.abs() * 100.0;
    let length = w[4].position - w[1].position;
    if pole < config.pole
        || length < config.min_length
        || w[4].position - w[0].position > config.max_length
    {
        return None;
    }
    let (a, b) = (Line::through(&w[1], &w[3]), Line::through(&w[2], &w[4]));
    let (upper, lower) = if bull { (a, b) } else { (b, a) };
    let width = |seq| upper.at(seq) - lower.at(seq);
    let (start, end) = (width(w[1].position), width(w[4].position));
    if config.original_calculation {
        let middle = (w[0].price + w[1].price) / 2.0;
        if start <= 0.0
            || end <= 0.0
            || w[2..].iter().step_by(2).any(|p| (p.price > middle) != bull)
        {
            return None;
        }
    } else if !(start > 0.0
        && end > 0.0
        && start.is_finite()
        && end.is_finite()
        && consolidates(config, &w, bars, upper, lower, bull))
    {
        return None;
    }
    let shaped = if pennant {
        upper.slope < 0.0 && lower.slope > 0.0 && end <= start * (1.0 - SLACK)
    } else {
        let falling = |line: Line| (line.slope < 0.0) == bull && line.slope != 0.0;
        falling(upper) && falling(lower) && (end / start - 1.0).abs() <= SLACK
    };
    shaped.then_some(Candidate {
        kind: match (bull, pennant) {
            (true, false) => FormationKind::BullFlag,
            (false, false) => FormationKind::BearFlag,
            (true, true) => FormationKind::BullPennant,
            (false, true) => FormationKind::BearPennant,
        },
        height: (w[1].price - w[0].price).abs(),
        fail: if bull {
            [w[2].price.min(w[4].price), f64::NAN]
        } else {
            [f64::NAN, w[2].price.max(w[4].price)]
        },
        anchors: w,
        trend: None,
        before: None,
        legacy_path: config.legacy_drawings,
        from: 1,
        upper,
        lower,
        shown: [true; 2],
        on_up: if bull {
            Outcome::Confirm(PatternDirection::Bullish)
        } else {
            Outcome::Fail
        },
        on_down: if bull {
            Outcome::Fail
        } else {
            Outcome::Confirm(PatternDirection::Bearish)
        },
        max_length: config.max_length,
        handle: None,
    })
}

/// Whether the bars of a flag or pennant after its pole, up to its fifth pivot, close between its
/// lines, reach at most `deviation` percent of the distance between the lines beyond them, and
/// pull back from the end of the pole by at most `rollback` percent of the pole: down to the
/// lowest low after a rising pole, up to the highest high after a falling one. The pole's last bar
/// can hold part of the pole and is left out. False when `bars` no longer holds them all.
fn consolidates(
    config: &Config,
    w: &[Swing],
    bars: &VecDeque<PatternBar>,
    upper: Line,
    lower: Line,
    bull: bool,
) -> bool {
    let pole = (w[1].price - w[0].price).abs();
    let (from, to) = (w[1].position + 1, w[4].position);
    let Some(first) = bars.front().map(|bar| bar.position) else {
        return false;
    };
    if !(pole > 0.0 && pole.is_finite()) || from < first || to >= first + bars.len() {
        return false;
    }
    let mut pullback = 0.0_f64;
    for bar in bars.range(from - first..=to - first) {
        let (top, bottom) = (upper.at(bar.position), lower.at(bar.position));
        // Percentages scale the distance last, so a finite limit stays finite.
        let beyond = (top - bottom) * (config.deviation / 100.0);
        if !(top > bottom && beyond.is_finite() && bar.high >= bar.low)
            || bar.close > top
            || bar.close < bottom
            || bar.high > top + beyond
            || bar.low < bottom - beyond
        {
            return false;
        }
        pullback = pullback.max(if bull {
            w[1].price - bar.low
        } else {
            bar.high - w[1].price
        });
    }
    pullback <= pole * (config.rollback / 100.0)
}

/// A rectangle, triangle or wedge through the last `2 * touches` pivots.
fn channel(
    config: &Config,
    pivots: &VecDeque<Swing>,
    bars: &VecDeque<PatternBar>,
) -> Option<Candidate> {
    let w = last_pivots(pivots, 2 * config.touches)?;
    let side =
        |high: bool| -> Vec<Swing> { w.iter().filter(|p| p.high == high).copied().collect() };
    let (highs, lows) = (side(true), side(false));
    let upper = Line::through(&highs[0], highs.last()?);
    let lower = Line::through(&lows[0], lows.last()?);
    let (first, last) = (w[0].position, w[w.len() - 1].position);
    let (start, end) = (
        upper.at(first) - lower.at(first),
        upper.at(last) - lower.at(last),
    );
    let bounded = config.by_price() || (start.is_finite() && end.is_finite());
    if start <= 0.0 || end <= 0.0 || !bounded {
        return None;
    }
    let on_line = |pivots: &[Swing], line: Line| {
        pivots
            .iter()
            .all(|p| even(config, p.price, line.at(p.position), start))
    };
    if !on_line(&highs, upper)
        || !on_line(&lows, lower)
        || !(config.min_length..=config.max_length).contains(&(last - first))
    {
        return None;
    }
    let flat = |line: Line| {
        let moved = (line.at(last) - line.at(first)).abs();
        if config.by_price() {
            moved <= config.tolerance / 100.0 * line.at(first).abs().max(line.at(last).abs())
        } else {
            moved <= start * (config.tolerance / 100.0)
        }
    };
    let rect_min = if config.by_price() {
        2.0 * config.tolerance / 100.0 * lower.at(last).abs()
    } else {
        2.0 * (start * (config.tolerance / 100.0))
    };
    let kind = match (flat(upper), flat(lower)) {
        (true, true) if end >= rect_min => FormationKind::Rectangle,
        (true, false) if lower.slope > 0.0 => FormationKind::AscendingTriangle,
        (false, true) if upper.slope < 0.0 => FormationKind::DescendingTriangle,
        (false, false) if upper.slope < 0.0 && lower.slope > 0.0 => {
            FormationKind::SymmetricalTriangle
        }
        (false, false) if upper.slope > 0.0 && lower.slope > upper.slope => {
            FormationKind::RisingWedge
        }
        (false, false) if lower.slope < 0.0 && upper.slope < lower.slope => {
            FormationKind::FallingWedge
        }
        _ => return None,
    };
    let (upper, lower, height) = if kind == FormationKind::Rectangle && config.holds() {
        let top = highs
            .iter()
            .map(|p| p.price)
            .fold(f64::NEG_INFINITY, f64::max);
        let bottom = lows.iter().map(|p| p.price).fold(f64::INFINITY, f64::min);
        let height = top - bottom;
        let level_holds =
            |pivots: &[Swing], at: f64| pivots.iter().all(|p| even(config, p.price, at, height));
        if !level_holds(&highs, top) || !level_holds(&lows, bottom) {
            return None;
        }
        (level(top), level(bottom), height)
    } else {
        (upper, lower, start)
    };
    if config.holds() && !closes_inside(bars, first, last, upper, lower) {
        return None;
    }
    let up = Outcome::Confirm(PatternDirection::Bullish);
    let down = Outcome::Confirm(PatternDirection::Bearish);
    Some(Candidate {
        kind,
        height,
        fail: if matches!(
            kind,
            FormationKind::RisingWedge | FormationKind::FallingWedge
        ) {
            [
                lows.iter().map(|p| p.price).fold(f64::INFINITY, f64::min),
                highs
                    .iter()
                    .map(|p| p.price)
                    .fold(f64::NEG_INFINITY, f64::max),
            ]
        } else {
            [lows.last()?.price, highs.last()?.price]
        },
        anchors: w,
        trend: None,
        before: None,
        legacy_path: config.legacy_drawings,
        from: 0,
        upper,
        lower,
        shown: [true; 2],
        on_up: if matches!(
            kind,
            FormationKind::DescendingTriangle | FormationKind::RisingWedge
        ) {
            Outcome::Fail
        } else {
            up
        },
        on_down: if matches!(
            kind,
            FormationKind::AscendingTriangle | FormationKind::FallingWedge
        ) {
            Outcome::Fail
        } else {
            down
        },
        max_length: config.max_length,
        handle: None,
    })
}

/// Whether every bar from position `from` through `to` closes on or between `upper` and
/// `lower`; false when `bars` no longer holds them all.
fn closes_inside(
    bars: &VecDeque<PatternBar>,
    from: usize,
    to: usize,
    upper: Line,
    lower: Line,
) -> bool {
    let Some(first) = bars.front().map(|bar| bar.position) else {
        return false;
    };
    if from < first || to >= first + bars.len() {
        return false;
    }
    // A line value that overflows or cannot be evaluated is not crossed.
    bars.range(from - first..=to - first).all(|bar| {
        let (top, bottom) = (upper.at(bar.position), lower.at(bar.position));
        !((bar.close > top && top.is_finite()) || (bar.close < bottom && bottom.is_finite()))
    })
}

/// A horizontal line.
fn level(price: f64) -> Line {
    Line {
        seq: 0.0,
        price,
        slope: 0.0,
        end: 0.0,
        end_price: price,
    }
}

/// A rounded half of a cup from its `low` to a `rim`, low first: a parabola with its vertex at the
/// low, at up to 8 evenly spaced bars and at both ends.
fn curve(low: (usize, f64), rim: (usize, f64)) -> Vec<(usize, f64)> {
    let span = low.0.abs_diff(rim.0);
    let steps = span.clamp(1, 8);
    (0..=steps)
        .map(|j| {
            if j == steps {
                return rim;
            }
            let offset = (j * span + steps / 2) / steps;
            let bar = if rim.0 > low.0 {
                low.0 + offset
            } else {
                low.0 - offset
            };
            let u = offset as f64 / span.max(1) as f64;
            (bar, low.1 + (rim.1 - low.1) * (u * u))
        })
        .collect()
}

/// A double or triple top or bottom through the last three or five pivots.
fn multiple(
    config: &Config,
    pivots: &VecDeque<Swing>,
    top: bool,
    triple: bool,
) -> Option<Candidate> {
    let w = last_pivots(pivots, if triple { 5 } else { 3 })?;
    if w[0].high != top {
        return None;
    }
    let peaks: Vec<f64> = w.iter().step_by(2).map(|p| p.price).collect();
    let valleys: Vec<f64> = w.iter().skip(1).step_by(2).map(|p| p.price).collect();
    let (high, low) = (
        peaks.iter().copied().fold(f64::MIN, f64::max),
        peaks.iter().copied().fold(f64::MAX, f64::min),
    );
    let count = peaks.len() as f64;
    // Each extreme is divided before the sum so the mean of large finite prices stays finite; the
    // original calculation keeps the sum it saved its triples with.
    let mean = if triple && config.original_calculation {
        peaks.iter().sum::<f64>() / count
    } else {
        peaks.iter().map(|peak| peak / count).sum()
    };
    let side = if top { 1.0 } else { -1.0 };
    let apart = w
        .windows(3)
        .all(|p| p[2].position - p[0].position >= config.min_length);
    let neckline = if top {
        valleys.iter().copied().fold(f64::MAX, f64::min)
    } else {
        valleys.iter().copied().fold(f64::MIN, f64::max)
    };
    // The height, from the outermost extreme to the neckline, bounds the spread of the extremes
    // (and for a triple, of the valleys between them) and the valley depth.
    let height = if top { high - neckline } else { neckline - low };
    // Whether a valley fails to reach `depth` percent below (above) the tops' (bottoms') mean.
    let shallow = |valley: f64| {
        if config.by_price() {
            (mean - valley) * side / mean.abs() * 100.0 < config.depth
        } else {
            (mean - valley) * side < height * (config.depth / 100.0)
        }
    };
    let by_height = triple && !config.original_calculation;
    let even = if by_height {
        let spread = valleys.iter().copied().fold(f64::MIN, f64::max)
            - valleys.iter().copied().fold(f64::MAX, f64::min);
        height > 0.0
            && height.is_finite()
            && high - low <= height * (config.tops_tolerance / 100.0)
            && spread <= height * (config.intermediate_tolerance / 100.0)
    } else {
        even(config, high, low, height)
    };
    if !even
        || !apart
        || w[w.len() - 1].position - w[0].position > config.max_length
        || valleys.iter().any(|&v| shallow(v))
    {
        return None;
    }
    let trend = if !triple && !config.original_calculation && config.trend_height > 0.0 {
        let (start, rise) = trend_before(pivots, 3, if top { 1.0 } else { -1.0 })?;
        if rise
            .partial_cmp(&(height * (config.trend_height / 100.0)))
            .is_none_or(std::cmp::Ordering::is_lt)
        {
            return None;
        }
        Some(start)
    } else {
        None
    };
    let tolerance = config.tolerance / 100.0;
    // Bounded by height, a formation fails beyond its extremes by more than their tolerance.
    let beyond = height
        * (if by_height {
            config.tops_tolerance
        } else {
            config.tolerance
        } / 100.0);
    let kind = match (top, triple) {
        (true, false) => FormationKind::DoubleTop,
        (true, true) => FormationKind::TripleTop,
        (false, false) => FormationKind::DoubleBottom,
        (false, true) => FormationKind::TripleBottom,
    };
    let (up, down) = (
        Outcome::Confirm(PatternDirection::Bullish),
        Outcome::Confirm(PatternDirection::Bearish),
    );
    let (upper, lower, on_up, on_down, shown) = if top {
        (
            level(if by_height || !config.by_price() {
                high + beyond
            } else {
                high * (1.0 + tolerance)
            }),
            level(neckline),
            Outcome::Fail,
            down,
            [false, true],
        )
    } else {
        (
            level(neckline),
            level(if by_height || !config.by_price() {
                low - beyond
            } else {
                low * (1.0 - tolerance)
            }),
            up,
            Outcome::Fail,
            [true, false],
        )
    };
    Some(Candidate {
        kind,
        height,
        fail: if top {
            [f64::NAN, w[w.len() - 1].price]
        } else {
            [w[w.len() - 1].price, f64::NAN]
        },
        before: pivots.len().checked_sub(w.len() + 1).map(|i| pivots[i]),
        legacy_path: config.legacy_drawings,
        anchors: w,
        trend,
        from: 0,
        upper,
        lower,
        on_up,
        on_down,
        shown,
        max_length: config.max_length,
        handle: None,
    })
}

/// A head and shoulders (or its inverse) through the last five pivots.
fn head_and_shoulders(config: &Config, pivots: &VecDeque<Swing>, top: bool) -> Option<Candidate> {
    let w = last_pivots(pivots, 5)?;
    if w[0].high != top {
        return None;
    }
    let side = if top { 1.0 } else { -1.0 };
    let (left, first, head, second, right) = (w[0], w[1], w[2], w[3], w[4]);
    let neckline = Line::through(&first, &second);
    let height = side * (head.price - neckline.at(head.position));
    let above = |shoulder: &Swing| {
        if config.by_price() {
            side * (head.price - shoulder.price) / shoulder.price.abs() * 100.0 >= config.depth
        } else {
            side * (head.price - shoulder.price) >= height * (config.depth / 100.0)
        }
    };
    if !even(config, left.price, right.price, height)
        || !above(&left)
        || !above(&right)
        || side * first.price >= side * left.price
        || side * second.price >= side * right.price
        || !(config.min_length..=config.max_length).contains(&(right.position - left.position))
    {
        return None;
    }
    let trend = if !config.original_calculation && config.trend_height > 0.0 {
        let (start, rise) = trend_before(pivots, 5, side)?;
        if rise
            .partial_cmp(&(height * (config.trend_height / 100.0)))
            .is_none_or(std::cmp::Ordering::is_lt)
        {
            return None;
        }
        Some(start)
    } else {
        None
    };
    let guard = level(if config.holds() {
        right.price
    } else {
        head.price
    });
    let (kind, upper, lower, on_up, on_down, shown) = if top {
        (
            FormationKind::HeadAndShoulders,
            guard,
            neckline,
            Outcome::Fail,
            Outcome::Confirm(PatternDirection::Bearish),
            [false, true],
        )
    } else {
        (
            FormationKind::InverseHeadAndShoulders,
            neckline,
            guard,
            Outcome::Confirm(PatternDirection::Bullish),
            Outcome::Fail,
            [true, false],
        )
    };
    Some(Candidate {
        kind,
        height,
        fail: if top {
            [f64::NAN, right.price]
        } else {
            [right.price, f64::NAN]
        },
        before: pivots.len().checked_sub(w.len() + 1).map(|i| pivots[i]),
        legacy_path: config.legacy_drawings,
        anchors: w,
        trend,
        from: 1,
        upper,
        lower,
        on_up,
        on_down,
        shown,
        max_length: config.max_length,
        handle: None,
    })
}

/// A cup and handle (or its inverse) through the last four pivots: the rims, the cup's
/// extreme between them and the handle's. `bars` holds the latest usable bars, the newest at
/// position `end - 1`.
fn cup(
    config: &Config,
    pivots: &VecDeque<Swing>,
    bars: &VecDeque<PatternBar>,
    end: usize,
    bull: bool,
) -> Option<Candidate> {
    let w = last_pivots(pivots, 4)?;
    if w[0].high != bull {
        return None;
    }
    let side = if bull { 1.0 } else { -1.0 };
    let (left, base, right, handle) = (w[0], w[1], w[2], w[3]);
    let mean = (left.price + right.price) / 2.0;
    let depth = side * (mean - base.price);
    let height = if bull {
        left.price.max(right.price) - base.price
    } else {
        base.price - left.price.min(right.price)
    };
    let duration = right.position - left.position;
    let pullback = side * (right.price - handle.price);
    let shallow = if config.by_price() {
        depth / mean.abs() * 100.0 < config.depth
    } else {
        depth < height * (config.depth / 100.0)
    };
    if !even(config, left.price, right.price, height)
        || depth <= 0.0
        || shallow
        || !(config.min_length.max(MIN_CUP)..=config.max_length).contains(&duration)
        || handle.position - left.position > config.max_length
        || 4 * (base.position - left.position) < duration
        || 4 * (right.position - base.position) < duration
        || pullback <= 0.0
        || pullback > config.handle / 100.0 * depth
        || handle.position - right.position > duration
    {
        return None;
    }
    // A rounded base: at least half the bars between the rims lie in the third of the depth
    // nearest the cup's extreme, where a V spends a third of them.
    let from = (left.position + 1).checked_sub(end - bars.len())?;
    let near_base = bars
        .range(from..from + duration - 1)
        .filter(|bar| side * (if bull { bar.low } else { bar.high } - base.price) <= depth / 3.0)
        .count();
    if 2 * near_base < duration - 1 {
        return None;
    }
    let trend = if !config.original_calculation && config.cup_trend {
        let (start, rise) = trend_before(pivots, 4, side)?;
        let fall = side * (left.price - base.price);
        if fall
            .partial_cmp(&(rise * (config.cup_rollback / 100.0)))
            .is_none_or(std::cmp::Ordering::is_gt)
        {
            return None;
        }
        Some(start)
    } else {
        None
    };
    let (kind, upper, lower, on_up, on_down, shown) = if bull {
        (
            FormationKind::CupAndHandle,
            level(left.price.max(right.price)),
            level(base.price),
            Outcome::Confirm(PatternDirection::Bullish),
            Outcome::Fail,
            [true, false],
        )
    } else {
        (
            FormationKind::InvertedCupAndHandle,
            level(base.price),
            level(left.price.min(right.price)),
            Outcome::Fail,
            Outcome::Confirm(PatternDirection::Bearish),
            [false, true],
        )
    };
    Some(Candidate {
        kind,
        height,
        fail: if bull {
            [handle.price, f64::NAN]
        } else {
            [f64::NAN, handle.price]
        },
        anchors: w,
        trend,
        before: None,
        legacy_path: config.legacy_drawings,
        from: 0,
        upper,
        lower,
        on_up,
        on_down,
        shown,
        max_length: config.max_length,
        handle: None,
    })
}

/// Every enabled candidate in `scope` ending at the last pivot of `pivots`, suppressing triangles
/// and wedges that coincide with an enabled flag or pennant.
fn candidates(
    rules: &Rules,
    pivots: &VecDeque<Swing>,
    bars: &VecDeque<PatternBar>,
    end: usize,
    scope: Scope,
    enabled: &[bool; 18],
) -> Vec<(usize, Candidate)> {
    let slot_of = |kind| scope.kinds().iter().position(|&k| k == kind);
    let config = |kind| slot_of(kind).map(|slot| &rules.kinds[slot]);
    let mut found: Vec<Option<Candidate>> = Vec::new();
    for (kind, bull, pennant) in [
        (FormationKind::BullFlag, true, false),
        (FormationKind::BearFlag, false, false),
        (FormationKind::BullPennant, true, true),
        (FormationKind::BearPennant, false, true),
    ] {
        if let Some(cfg) = config(kind) {
            found.push(flag(cfg, pivots, bars, bull, pennant));
        }
    }
    if let Some(cfg) = [
        FormationKind::Rectangle,
        FormationKind::AscendingTriangle,
        FormationKind::DescendingTriangle,
        FormationKind::SymmetricalTriangle,
        FormationKind::RisingWedge,
        FormationKind::FallingWedge,
    ]
    .into_iter()
    .find_map(config)
    {
        found.push(channel(cfg, pivots, bars));
    }
    for (kind, bull) in [
        (FormationKind::CupAndHandle, true),
        (FormationKind::InvertedCupAndHandle, false),
    ] {
        if let Some(cfg) = config(kind) {
            found.push(cup(cfg, pivots, bars, end, bull));
        }
    }
    for (kind, top, triple) in [
        (FormationKind::DoubleTop, true, false),
        (FormationKind::DoubleBottom, false, false),
        (FormationKind::TripleTop, true, true),
        (FormationKind::TripleBottom, false, true),
    ] {
        if let Some(cfg) = config(kind) {
            found.push(multiple(cfg, pivots, top, triple));
        }
    }
    for (kind, top) in [
        (FormationKind::HeadAndShoulders, true),
        (FormationKind::InverseHeadAndShoulders, false),
    ] {
        if let Some(cfg) = config(kind) {
            found.push(head_and_shoulders(cfg, pivots, top));
        }
    }
    // A pennant's last four pivots are also a symmetrical triangle, and a narrowing flag's
    // a wedge; only the flag or pennant is kept.
    let pole = found
        .iter()
        .flatten()
        .any(|c| c.kind.has_pole() && slot_of(c.kind).is_some_and(|slot| enabled[slot]));
    found
        .into_iter()
        .flatten()
        .filter_map(|candidate| {
            if pole
                && matches!(
                    candidate.kind,
                    FormationKind::SymmetricalTriangle
                        | FormationKind::RisingWedge
                        | FormationKind::FallingWedge
                )
                && candidate.anchors.len() == 4
            {
                return None;
            }
            // Wedges and the other family's formations are not this study's.
            let slot = slot_of(candidate.kind)?;
            enabled[slot].then_some((slot, candidate))
        })
        .collect()
}

/// A formation that broke out and the price beyond which it fails.
#[derive(Clone, Debug)]
struct Tracked {
    formation: Formation,
    fail: f64,
}

/// What happened on one bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Events {
    /// One bit per kind that broke out bullish and bearish.
    marks: [u32; 2],
    /// A formation was drawn for the first time: found, or in progress; with `legacy_drawings`, a
    /// formation was found.
    found: bool,
    failed: bool,
    reached: bool,
    /// A close confirmed a formation in either direction.
    breakout: bool,
}

fn mark_value(marks: [u32; 2], bar: &Bar) -> IndicatorValue {
    if marks == [0, 0] {
        return IndicatorValue::None;
    }
    IndicatorValue::Multiple(vec![
        if marks[0] != 0 { bar.low } else { f64::NAN },
        if marks[1] != 0 { bar.high } else { f64::NAN },
        f64::NAN,
    ])
}

/// The detectors' state after a bar: the bars of the latest pivot test, the pivots,
/// the formations waiting for a break and the confirmed ones.
#[derive(Clone, Debug, Default)]
struct State {
    /// Bars seen, finite or not.
    index: usize,
    /// Index of the last finite bar.
    last: usize,
    swings: Swings,
    /// The latest usable bars, oldest first: as many as a formation spans when its last pivot
    /// becomes known.
    bars: VecDeque<PatternBar>,
    pending: Vec<Candidate>,
    confirmed: Vec<Tracked>,
    failed: Vec<Formation>,
    /// Per kind, the last pivot of the latest formation found.
    used: [Option<usize>; 18],
    /// The latest formations drawn, as scope slot and the bar indices of their first, second and
    /// next-to-last anchors, so New pattern is raised once per formation; the oldest is dropped
    /// first.
    announced: VecDeque<(usize, [usize; 3])>,
}

impl State {
    fn advance(
        &mut self,
        rules: &Rules,
        scope: Scope,
        enabled: &[bool; 18],
        bar: &Bar,
        aged: &mut Vec<usize>,
    ) -> Events {
        // Every family keeps its share of developing and confirmed formations.
        let share = if scope == Scope::All { 2 } else { 1 };
        let index = self.index;
        self.index += 1;
        if rules.swing.recent {
            // A formation is kept while its first anchor lies among the latest HISTORY source bars.
            let cutoff = self.index.saturating_sub(HISTORY);
            self.confirmed.retain(|t| {
                let keep = t.formation.anchors[0].0 >= cutoff;
                if !keep {
                    aged.extend(t.formation.confirmed_at);
                }
                keep
            });
            self.failed.retain(|f| f.anchors[0].0 >= cutoff);
            self.pending.retain(|c| c.anchors[0].index >= cutoff);
        }
        let mut events = Events::default();
        if ![bar.open, bar.high, bar.low, bar.close]
            .iter()
            .all(|v| v.is_finite())
        {
            self.swings.skip();
            return events;
        }
        let seq = self.swings.position;
        self.last = index;
        for tracked in &mut self.confirmed {
            let formation = &mut tracked.formation;
            if formation.status != FormationStatus::Awaiting {
                continue;
            }
            let target = formation.target.unwrap();
            let (reached, failed) = match formation.direction.unwrap() {
                PatternDirection::Bullish => (bar.high >= target, bar.low < tracked.fail),
                PatternDirection::Bearish => (bar.low <= target, bar.high > tracked.fail),
            };
            let status = match (reached, failed) {
                (true, true) => FormationStatus::Indefinable,
                (true, false) => FormationStatus::Reached,
                (false, true) => FormationStatus::Failed,
                (false, false) => continue,
            };
            events.failed |= status == FormationStatus::Failed;
            events.reached |= status == FormationStatus::Reached;
            formation.status = status;
            formation.resolved_at = Some(index);
        }
        self.bars.push_back(PatternBar {
            position: seq,
            index,
            time: bar.time,
            high: bar.high,
            low: bar.low,
            close: bar.close,
        });
        if self.bars.len()
            > rules
                .longest(scope.kinds().len())
                .saturating_add(rules.swing.strength)
                .saturating_add(1)
        {
            self.bars.pop_front();
        }
        if self
            .swings
            .push(bar, rules.swing.strength, rules.swing.strength, MAX_PIVOTS)
        {
            let pivot = *self.swings.pivots.back().unwrap();
            for candidate in &mut self.pending {
                let slot = scope
                    .kinds()
                    .iter()
                    .position(|&k| k == candidate.kind)
                    .unwrap();
                let config = &rules.kinds[slot];
                if config.handle_line && !config.original_calculation {
                    candidate.follow_handle(pivot);
                }
            }
            events.found = self.detect(rules, scope, enabled, share * MAX_PENDING);
        }
        let mut i = 0;
        while i < self.pending.len() {
            match self.pending[i].resolve(bar.close, seq) {
                None => i += 1,
                Some(Outcome::Expire) => {
                    self.pending.remove(i);
                }
                Some(Outcome::Fail) => {
                    events.failed = true;
                    let candidate = self.pending.remove(i);
                    let mut formation = candidate.formation(
                        candidate.kind.expected(),
                        FormationStatus::Failed,
                        None,
                        (seq, index),
                    );
                    formation.resolved_at = Some(index);
                    self.failed.push(formation);
                    if !rules.swing.recent && self.failed.len() > share * MAX_CONFIRMED {
                        self.failed.remove(0);
                    }
                }
                Some(Outcome::Confirm(direction)) => {
                    let candidate = self.pending.remove(i);
                    let mut formation = candidate.formation(
                        Some(direction),
                        FormationStatus::Awaiting,
                        Some(index),
                        (seq, index),
                    );
                    let (target, reached) = match direction {
                        PatternDirection::Bullish => {
                            let target = candidate.upper.at(seq) + candidate.height;
                            (target, bar.high >= target)
                        }
                        PatternDirection::Bearish => {
                            let target = candidate.lower.at(seq) - candidate.height;
                            (target, bar.low <= target)
                        }
                    };
                    formation.target = Some(target);
                    let neckline = match direction {
                        PatternDirection::Bullish => candidate.upper.at(seq),
                        PatternDirection::Bearish => candidate.lower.at(seq),
                    };
                    if !candidate.legacy_path
                        && candidate.kind.crosses_neckline()
                        && neckline.is_finite()
                    {
                        formation.path.push((index, neckline));
                    }
                    if reached {
                        events.reached = true;
                        formation.status = FormationStatus::Reached;
                        formation.resolved_at = Some(index);
                    }
                    self.confirmed.push(Tracked {
                        formation,
                        fail: candidate.fail[direction as usize],
                    });
                    if !rules.swing.recent && self.confirmed.len() > share * MAX_CONFIRMED {
                        self.confirmed.remove(0);
                    }
                    let slot = scope
                        .kinds()
                        .iter()
                        .position(|&k| k == candidate.kind)
                        .unwrap();
                    events.marks[direction as usize] |= 1 << slot;
                    events.breakout = true;
                }
            }
        }
        if !rules.swing.legacy_drawings
            && rules.kinds[..scope.kinds().len()]
                .iter()
                .any(|c| c.in_progress && !c.original_calculation)
        {
            for formation in self.in_progress(rules, scope, enabled) {
                let slot = scope.kinds().iter().position(|&k| k == formation.kind);
                let a = &formation.anchors;
                events.found |= self.announce(slot.unwrap(), [a[0].0, a[1].0, a[a.len() - 2].0]);
            }
        }
        events
    }

    /// Record a drawn formation of the kind in `slot`, known by the bar indices of its first,
    /// second and next-to-last anchors, so one whose last point becomes a pivot or moves while in
    /// progress stays the same formation; whether it was not drawn before.
    fn announce(&mut self, slot: usize, identity: [usize; 3]) -> bool {
        let key = (slot, identity);
        if self.announced.contains(&key) {
            return false;
        }
        self.announced.push_back(key);
        if self.announced.len() > 4 * MAX_PENDING {
            self.announced.pop_front();
        }
        true
    }

    fn detect(&mut self, rules: &Rules, scope: Scope, enabled: &[bool; 18], limit: usize) -> bool {
        let cutoff = self.index.saturating_sub(HISTORY);
        let mut detected = false;
        for (slot, candidate) in candidates(
            rules,
            &self.swings.pivots,
            &self.bars,
            self.swings.position,
            scope,
            enabled,
        ) {
            let (first, last) = (
                candidate.anchors[0].position,
                candidate.anchors.last().unwrap().position,
            );
            if self.used[slot].is_some_and(|used| first <= used)
                || (rules.swing.recent && candidate.anchors[0].index < cutoff)
            {
                continue;
            }
            self.used[slot] = Some(last);
            let a = &candidate.anchors;
            // Studies saved before raise New pattern for every formation found.
            detected |= rules.swing.legacy_drawings
                || self.announce(slot, [a[0].index, a[1].index, a[a.len() - 2].index]);
            self.pending.push(candidate);
            if self.pending.len() > limit {
                self.pending.remove(0);
            }
        }
        detected
    }

    /// The formations in progress after the last bar: for flags and pennants, the last three or
    /// four pivots followed by the most extreme bar since each preceding point; for every other
    /// formation when `rules.previews` is set, the confirmed pivots followed by the most extreme
    /// bar since the last pivot; each while no close from the last stand-in bar on has broken out
    /// or failed. Read afresh from the state after the last bar, so a changed or removed bar moves
    /// or drops them, and never kept.
    fn in_progress(&self, rules: &Rules, scope: Scope, enabled: &[bool; 18]) -> Vec<Formation> {
        let mut formations = Vec::new();
        let (Some(first), Some(last)) = (self.bars.front(), self.bars.back()) else {
            return formations;
        };
        let cutoff = self.index.saturating_sub(HISTORY);
        // The two readings point opposite ways, so each flag or pennant kind is read at most once.
        for known in [4, 3] {
            let Some(pivots) = last_pivots(&self.swings.pivots, known) else {
                continue;
            };
            // From a low, the points alternate to a fifth that is a low; in the mirror, a high.
            let bull = !pivots[0].high;
            let mut points: VecDeque<Swing> = pivots.into();
            while points.len() < 5 {
                let previous = points[points.len() - 1];
                let high = !previous.high;
                let reach = |bar: &&PatternBar| if high { -bar.high } else { bar.low };
                let Some(&tip) = (previous.position + 1)
                    .checked_sub(first.position)
                    .and_then(|from| {
                        self.bars
                            .iter()
                            .skip(from)
                            .min_by(|a, b| reach(a).partial_cmp(&reach(b)).unwrap())
                    })
                else {
                    break;
                };
                points.push_back(Swing {
                    position: tip.position,
                    index: tip.index,
                    time: tip.time,
                    price: if high { tip.high } else { tip.low },
                    high,
                });
            }
            if points.len() < 5 {
                continue;
            }
            let tip = points[4];
            let direction = if bull {
                PatternDirection::Bullish
            } else {
                PatternDirection::Bearish
            };
            for (slot, &kind) in scope.kinds().iter().enumerate() {
                let config = &rules.kinds[slot];
                if !kind.has_pole()
                    || !config.in_progress
                    || config.original_calculation
                    || kind.expected() != Some(direction)
                    || !enabled[slot]
                    || self.used[slot].is_some_and(|used| points[0].position <= used)
                    || (rules.swing.recent && points[0].index < cutoff)
                {
                    continue;
                }
                let pennant = matches!(
                    kind,
                    FormationKind::BullPennant | FormationKind::BearPennant
                );
                let Some(candidate) = flag(config, &points, &self.bars, bull, pennant) else {
                    continue;
                };
                let open = candidate.upper.at(last.position) - candidate.lower.at(last.position);
                let resolved = self
                    .bars
                    .iter()
                    .skip(tip.position - first.position)
                    .any(|bar| candidate.resolve(bar.close, bar.position).is_some());
                if open > 0.0 && open.is_finite() && !resolved {
                    formations.push(candidate.formation(
                        Some(direction),
                        FormationStatus::InProgress,
                        None,
                        (last.position, last.index),
                    ));
                }
            }
        }
        if rules.previews
            && let Some(&previous) = self.swings.pivots.back()
        {
            let high = !previous.high;
            let reach = |bar: &&PatternBar| if high { -bar.high } else { bar.low };
            if let Some(&tip) = (previous.position + 1)
                .checked_sub(first.position)
                .and_then(|from| {
                    self.bars
                        .iter()
                        .skip(from)
                        .min_by(|a, b| reach(a).partial_cmp(&reach(b)).unwrap())
                })
            {
                let mut points = self.swings.pivots.clone();
                points.push_back(Swing {
                    position: tip.position,
                    index: tip.index,
                    time: tip.time,
                    price: if high { tip.high } else { tip.low },
                    high,
                });
                for (slot, candidate) in candidates(
                    rules,
                    &points,
                    &self.bars,
                    self.swings.position,
                    scope,
                    enabled,
                ) {
                    let config = &rules.kinds[slot];
                    if candidate.kind.has_pole()
                        || !config.in_progress
                        || config.original_calculation
                        || self.used[slot].is_some_and(|used| candidate.anchors[0].position <= used)
                        || (rules.swing.recent && candidate.anchors[0].index < cutoff)
                    {
                        continue;
                    }
                    let open =
                        candidate.upper.at(last.position) - candidate.lower.at(last.position);
                    let resolved = self
                        .bars
                        .iter()
                        .skip(tip.position - first.position)
                        .any(|bar| candidate.resolve(bar.close, bar.position).is_some());
                    if open > 0.0 && open.is_finite() && !resolved {
                        formations.push(candidate.formation(
                            candidate.kind.expected(),
                            FormationStatus::InProgress,
                            None,
                            (last.position, last.index),
                        ));
                    }
                }
            }
        }
        formations
    }
}

/// Automatic chart patterns: a [`PatternFamily`], every formation with [`all`](Self::all),
/// or one formation registered under its label, with a toggle per kind for multiple formations,
/// detected from swing pivots and marked on the bar that confirms them. Read the formations,
/// with their anchors, boundaries, direction and confirmation bar, from
/// [`formations`](Self::formations).
///
/// # Rules
///
/// A swing pivot is a bar whose high (low) is greater (lower) than those of the `strength`
/// bars before it and at least (at most) those of the `strength` bars after it. It is known
/// `strength` bars later, and consecutive pivots of one kind keep the more extreme. A
/// formation is built from the last pivots, so it exists only once its last pivot is known,
/// except a formation in progress.
///
/// A line through two pivots is projected forward. A formation is confirmed on the first bar
/// from the one that completes it onward whose close lies beyond its breakout boundary, and
/// fails if the close first crosses the opposite guard. A formation still waiting for a break
/// is dropped once older than `max_length` bars, and one whose lines have met before a close broke
/// out ends on that bar. A bar with a non-finite price is skipped as if absent, and lengths
/// count the other bars. Every rule reads bars up to the current bar only, so results
/// on a prefix of the history equal those of the full history up to that bar.
///
/// | Formation | Pivots | Rule |
/// |---|---|---|
/// | Bull flag | low, high, low, high, low | pole from the first to the second rises at least `pole` percent; the highs and the lows after the pole fall along nearly parallel lines (the end width within a quarter of the start width); every bar after the pole's top up to the last pivot closes between the lines and reaches at most `deviation` percent of the width beyond them, and their lowest low is at most `rollback` percent of the pole below its top |
/// | Bear flag | mirror | the pole falls and the flag rises |
/// | Bull pennant | as the bull flag | the highs fall, the lows rise and the end width is at most three quarters of the start width |
/// | Bear pennant | as the bear flag | the same converging lines |
/// | Rectangle | `2 * touches` alternating pivots | each boundary through its first and last pivot is flat, all its pivots within `tolerance` percent of the starting width between the lines, and the end width at least twice that limit |
/// | Ascending triangle | as the rectangle | flat upper boundary, rising lower boundary |
/// | Descending triangle | as the rectangle | falling upper boundary, flat lower boundary |
/// | Symmetrical triangle | as the rectangle | falling upper and rising lower boundary |
/// | Rising wedge | as the rectangle | neither boundary flat, both rise and the lower more steeply; confirms bearish below the lower boundary, fails above the upper |
/// | Falling wedge | as the rectangle | neither boundary flat, both fall and the upper more steeply; confirms bullish above the upper boundary, fails below the lower |
///
/// | Cup and handle | high, low, high, low | the rims differ by at most `tolerance` percent of the height from the higher rim to the cup's low; the cup's mean rim clears its low by at least `depth` percent of that height, lasts between `min_length`, but at least 20, and `max_length` bars and has its low in the middle half of that time; its base is rounded, with at least half the bars between the rims low within a third of the depth above the cup's low; the handle pulls back from the right rim by at most `handle` percent of the cup depth over at most the cup's duration; with `cup_trend` on, the cup gives back at most `cup_rollback` percent of the trend from the pivot before its left rim; confirms bullish above the line from the right rim through the flattest handle high after the handle's low while that high lies below the right rim, otherwise above the higher rim; the line replaces the rim from the bar that high becomes a pivot; an unbroken handle line reaching the cup's low drops the formation; fails below the cup's low |
/// | Inverted cup and handle | mirror | confirms bearish below the handle's rising trend line or below the lower rim |
/// | Double top | high, low, high | the tops differ by at most `tolerance` percent of the height from the higher top to the valley; at least `min_length` bars apart; the valley at least `depth` percent of that height below the tops' mean; with `trend_height` above 0, the trend from the pivot before the first top rises at least `trend_height` percent of the height; the neckline is the valley's low; confirms bearish below it, fails above the higher top by more than `tolerance` percent of that height |
/// | Double bottom | mirror | the neckline is the valley's high; confirms bullish above it |
/// | Triple top | high, low, high, low, high | the tops differ by at most `tops_tolerance` percent and the valleys by at most `intermediate_tolerance` percent of the height from the highest top to the lower valley; otherwise as the double top for all three tops and both valleys; the neckline is the lower valley; fails above the highest top by more than `tops_tolerance` percent of the height |
/// | Triple bottom | mirror | the neckline is the higher valley |
/// | Head and shoulders | high, low, high, low, high | the shoulders differ by at most `tolerance` percent of the height from the head to the neckline at the head, the head is at least `depth` percent of that height above each, each valley lies below its shoulder, the shoulders are between `min_length` and `max_length` bars apart; with `trend_height` above 0, the trend from the pivot before the left shoulder rises at least `trend_height` percent of the head height; the neckline runs through the valleys and may slope; confirms bearish below it, fails above the head |
/// | Inverse head and shoulders | mirror | confirms bullish above the neckline |
///
/// After breakout, a target projects the formation's height from its breakout boundary:
/// the pole for a flag or pennant, starting width for a rectangle, triangle or wedge,
/// distance from tops to neckline for multiple tops or bottoms, head to neckline at the head
/// for head and shoulders, and depth below the breakout rim for a cup. Bullish targets add
/// that height; bearish targets subtract it. Before breakout, rectangles and symmetrical
/// triangles draw both projections from their current boundaries, and pennants the pole height
/// from their breakout line, with Awaiting tooltips.
/// From the next bar after breakout, a high (low) reaching the target settles a bullish (bearish)
/// formation as Reached. A low (high) passing the channel's opposite extreme for flags, pennants
/// and wedges, or the last opposite pivot for rectangles and triangles, last top or bottom,
/// right shoulder or handle settles it as Failed. A bar
/// doing both leaves it Indefinable. The breakout bar can reach the target but cannot fail it.
///
/// A boundary is flat when it moves at most `tolerance` percent of the height between the first
/// and last pivot. Tolerance defaults to 10 for every scope. A flag's or pennant's pole is a
/// percentage of its start price. A flag or pennant spans at least `min_length` bars from its
/// pole's top and at most `max_length` bars from the pole's start; the others span between
/// `min_length` and `max_length` bars from their first pivot. A bull flag, bull pennant and
/// ascending triangle
/// confirm bullish above their upper boundary; a bear flag, bear pennant and descending
/// triangle confirm bearish below their lower boundary. A
/// rectangle and a symmetrical triangle confirm in the direction of the break. A pennant's
/// last four pivots also form a symmetrical triangle, and a narrowing flag's a wedge; neither is
/// then reported. A triple top or bottom follows the double top or bottom of its first two tops.
/// Each pivot belongs to at most one formation of a kind. At most 16 pivots, 8 developing
/// formations, 64 that broke out and 64 that failed before breakout are kept, twice as many
/// for every formation at once, unless Latest 600 bars only is on, which keeps every formation
/// whose first anchor lies among the latest 600 source bars and drops the rest with their marks.
/// Wedges here follow these shared pivot, length and tolerance rules; the standalone
/// [`RisingWedge`](crate::studies::RisingWedge) and [`FallingWedge`](crate::studies::FallingWedge)
/// studies use their own touch and convergence rules and can find different wedges.
///
/// With `in_progress` on, a formation whose last point is not yet a pivot is also reported in
/// progress, the most extreme bar since the pivot before standing in for it, and for a flag or
/// pennant possibly its fourth point too (the highest high or lowest low since the point before,
/// the first of equal ones), while no close from that bar on lies beyond its lines. It moves with
/// later bars, disappears once a close breaks out or its points no longer fit the rules, never
/// confirms or marks a bar, and raises only New pattern: the formation is found once those points
/// are pivots.
///
/// Every study finds pivots with 5 bars on each side by default; formations of up to 600 bars for
/// flags and pennants, 120 for the other continuation formations and 200 for reversal ones. The
/// continuation and reversal families and All Chart Patterns find each formation with the defaults
/// of its own study (Each pattern's defaults); with it off, as studies saved before it restore,
/// they find every formation with their shared inputs and only flags and pennants in progress.
/// Double tops and bottoms and head and shoulders require a preceding trend of half their height
/// by default; Second top keeps the double tops drawn whose second top is higher or lower than the
/// first. With `original_calculation` on, as studies saved before these inputs restore, both lows
/// (highs) of a flag or pennant stay above (below) its pole's middle in place of the deviation and
/// rollback rules, a triple's tops differ by at most `tolerance` percent and it fails above the
/// higher top (below the lower bottom) by more than that, as for a double, the preceding trend,
/// cup rollback and Second top rules are skipped, nothing is in progress and intersecting
/// formations are all drawn.
///
/// With `price_tolerance` on, as studies saved before tolerance and depth measured the height
/// restore, or `original_calculation` on, tolerance and depth are percentages of the price: rims,
/// tops and shoulders differ by at most `tolerance` percent of their mean, a boundary moves at
/// most `tolerance` percent of its larger end price, a rectangle is at least twice that percentage
/// of its lower end price high, a double fails more than `tolerance` percent beyond its outer top,
/// and depth is a percentage of the mean rim, the tops' mean or the shoulder. With `handle_line`
/// off, as studies saved before restore, or `original_calculation` on, a cup confirms only beyond
/// its rim.
///
/// With `held_boundaries` on, the default, a rectangle, triangle or wedge one of whose closes from
/// its first pivot to its last lies beyond either line is not found, a rectangle's boundaries are
/// horizontal through its highest high and lowest low, and a head and shoulders fails on a close
/// beyond its right shoulder; studies saved before restore with it off, and the original
/// calculation never applies it.
///
/// With `legacy_drawings` on, as studies saved before the outer legs and the current New pattern
/// rule restore (it is never shown), a formation's price path runs from `trend_start` through its
/// anchors only, a pennant draws no target before its breakout, every breakout is marked whatever
/// the display filters draw, and New pattern is raised on the bar the last pivot of a new
/// formation becomes known, never for a formation in progress.
///
/// # Outputs
///
/// Line 0 marks a bullish confirmation at the low of its bar, line 1 a bearish one at the
/// high, each labelled with the abbreviations of the formations it confirms. Line 2,
/// Developing, holds no values. The legend lists no outputs, and the price scale starts
/// without their tags. Boundaries are also generated as drawings, each in the colour, width and
/// pattern of its plot and hidden with it: Bullish or Bearish once its formation is confirmed,
/// Developing, grey and dashed by default, until then. A reversal formation draws only its
/// neckline or breakout level. Hovering a mark or a boundary shows the formation's name, such as
/// "Bear Flag". Line 3, Target, styles dotted targets ending in a Target label: orange while
/// Awaiting, green when Reached, red when Failed and grey when Indefinable. Hovering it shows
/// the price and status. Line 4, Price line, styles [`Formation::path`]: through every pivot, including a
/// flag's pole, from the pivot before a double or triple top or bottom or head and shoulders (or
/// `trend_start`), on to the neckline on the breakout bar once such a formation breaks out, and
/// along a curve through a cup's low. Patterns, Price targets
/// and Second top choose the formations and targets drawn. Of two
/// formations of one kind sharing a bar between their first pivot and their breakout, failure or
/// last bar, one Developing or Awaiting is drawn over one Reached or Failed, and either over an
/// Indefinable one; formations of equal standing are both drawn. Formations in progress take no
/// part, and studies with `original_calculation` on draw every formation. Alerts
/// report New pattern on the bar a formation is first drawn, found or in progress, and again when
/// a formation in progress takes another first, second or next-to-last point, not when the last
/// pivot of a formation already drawn becomes known; Pattern failed and Target reached
/// when their outcomes are known, and Pattern breakout when a close confirms a formation either
/// way; an Indefinable outcome raises neither Pattern failed nor Target reached. Display filters
/// do not change these conditions or the breakout outputs; a breakout whose formations they hide
/// draws no mark, abbreviation or tooltip.
/// The final leg of a formation in progress uses line 5, In Progress leg,
/// grey and dotted by default, and emits no confirmation or outcome events.
///
/// ```
/// use egui_charts::studies::{ChartPatterns, Indicator, InputValue, PatternFamily, StudyTemplate};
///
/// let mut flags = ChartPatterns::new(PatternFamily::Continuation);
/// flags.set_input("rollback", InputValue::Number(38.2)).unwrap();
/// flags.set_input("in_progress", InputValue::Toggle(false)).unwrap();
/// let restored = StudyTemplate::from_study(&flags).create().unwrap();
/// let rollback = restored.inputs().into_iter().find(|input| input.id == "rollback");
/// assert_eq!(rollback.unwrap().value, InputValue::Number(38.2));
/// ```
#[derive(Clone, Debug)]
pub struct ChartPatterns {
    scope: Scope,
    config: Config,
    pattern_defaults: bool,
    enabled: [bool; 18],
    pattern_filter: usize,
    price_targets: usize,
    second_top: usize,
    /// Formation discoveries, breakouts and outcomes on each bar.
    found: Vec<Events>,
    values: IndicatorValues,
    stepper: Stepper<State>,
    #[cfg(feature = "drawings")]
    drawings: Vec<crate::drawings::Drawing>,
    /// The plot that styles each drawing: Bullish, Bearish, Developing, Target Price line or In Progress leg.
    #[cfg(feature = "drawings")]
    drawing_plots: Vec<usize>,
    /// Per bar with a breakout, ascending, the kind bits of each side whose formations are drawn
    /// and of those held but not drawn, which hide their marks.
    #[cfg(feature = "drawings")]
    mark_filter: Vec<(usize, [u32; 2], [u32; 2])>,
    colors: [Color32; 6],
    precision: Option<usize>,
    label_precision: Option<usize>,
    visible: bool,
}

impl ChartPatterns {
    /// Detect every formation of `family`, each with the defaults of its own study.
    pub fn new(family: PatternFamily) -> Self {
        Self::scoped(Scope::Family(family))
    }

    /// Detect every formation of both families and the rising and falling wedges, with a toggle per
    /// formation, each found with the defaults of its own study; registered as All Chart Patterns.
    pub fn all() -> Self {
        Self::scoped(Scope::All)
    }

    /// Detect only `kind`, with its own inputs and defaults, under the name of the formation.
    /// Not for a wedge, whose name the Rising Wedge and Falling Wedge studies hold.
    pub(crate) fn only(kind: FormationKind) -> Self {
        Self::scoped(Scope::One(kind))
    }

    fn scoped(scope: Scope) -> Self {
        Self {
            scope,
            config: Config::of(scope),
            pattern_defaults: true,
            enabled: [true; 18],
            pattern_filter: 0,
            price_targets: 0,
            second_top: 0,
            found: Vec::new(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            #[cfg(feature = "drawings")]
            drawings: Vec::new(),
            #[cfg(feature = "drawings")]
            drawing_plots: Vec::new(),
            #[cfg(feature = "drawings")]
            mark_filter: Vec::new(),
            colors: [
                palette::BLUE,
                palette::RED,
                palette::GRAY,
                palette::GRAY,
                palette::GRAY,
                palette::GRAY,
            ],
            precision: None,
            label_precision: None,
            visible: true,
        }
    }

    fn rules(&self) -> Rules {
        let kinds = self.scope.kinds();
        let c = self.config;
        let mut rules = Rules {
            swing: c,
            kinds: [c; 18],
            previews: kinds.len() == 1 || self.pattern_defaults,
        };
        if kinds.len() > 1 && self.pattern_defaults {
            rules.swing.strength = Config::of(self.scope).strength;
            rules.swing.original_calculation = false;
            for (slot, &kind) in kinds.iter().enumerate() {
                rules.kinds[slot] = Config {
                    in_progress: c.in_progress,
                    recent: c.recent,
                    legacy_drawings: c.legacy_drawings,
                    ..Config::of(Scope::One(kind))
                };
            }
        }
        rules
    }

    /// Detect only the formations whose label, such as `"Bull Flag"`, `keep` accepts.
    pub fn with_patterns(mut self, keep: impl Fn(&str) -> bool) -> Self {
        for (on, kind) in self.enabled.iter_mut().zip(self.scope.kinds()) {
            *on = keep(kind.label());
        }
        self
    }

    /// Set the bars on each side of a pivot (at least 1), the shortest and longest formation in
    /// bars, the tolerance in percent of the formation's height and the pivots per boundary
    /// (2 to 8). Bounds are clamped, NaN to the bottom. Every formation then takes these shared
    /// inputs: Each pattern's defaults turns off.
    pub fn with_geometry(
        mut self,
        strength: usize,
        length: std::ops::RangeInclusive<usize>,
        tolerance: f64,
        touches: usize,
    ) -> Self {
        self.pattern_defaults = false;
        self.config.strength = strength.max(1);
        self.config.min_length = *length.start();
        self.config.max_length = (*length.end()).max(*length.start());
        self.config.tolerance = clamp_param(tolerance, 0.0, 100.0);
        self.config.touches = touches.clamp(2, MAX_PIVOTS / 2);
        self
    }

    /// The smallest rise or fall of a flag or pennant pole, in percent; NaN counts as zero.
    /// Every formation then takes these shared inputs: Each pattern's defaults turns off.
    pub fn with_pole(mut self, percent: f64) -> Self {
        self.pattern_defaults = false;
        self.config.pole = clamp_param(percent, 0.0, f64::MAX);
        self
    }

    /// The smallest depth of a cup, of a valley between tops and of a head above its shoulders,
    /// in percent of the formation's height, and the largest pullback of a cup's handle, in
    /// percent of the cup's depth, each clamped into 0 to 100, NaN to 0. Every formation then
    /// takes these shared inputs: Each pattern's defaults turns off.
    pub fn with_depth(mut self, depth: f64, handle: f64) -> Self {
        self.pattern_defaults = false;
        self.config.depth = clamp_param(depth, 0.0, 100.0);
        self.config.handle = clamp_param(handle, 0.0, 100.0);
        self
    }

    /// Whether `inputs` hold every input, by id, label and choices, of a study of one scope: a host's
    /// own study sharing some of their ids is not one.
    pub(crate) fn declared_by(inputs: &[StudyInput]) -> bool {
        let mut scopes = [
            Scope::Family(PatternFamily::Continuation),
            Scope::Family(PatternFamily::Reversal),
            Scope::All,
        ]
        .into_iter()
        .chain(ALL_KINDS.iter().map(|&kind| Scope::One(kind)));
        inputs
            .iter()
            .any(|input| input.id == "original_calculation")
            && scopes.any(|scope| {
                Self::scoped(scope).inputs().iter().all(|declared| {
                    inputs.iter().any(|input| {
                        (&input.id, &input.label) == (&declared.id, &declared.label)
                            && match (&input.kind, &declared.kind) {
                                (InputKind::Choice(actual), InputKind::Choice(expected)) => {
                                    actual == expected
                                }
                                (_, InputKind::Choice(_)) => false,
                                _ => true,
                            }
                    })
                })
            })
    }

    /// The formations that broke out, oldest first, then those that failed before a breakout,
    /// then developing ones and previews, from the last calculation, whatever the Patterns input,
    /// Second top or the preference among intersecting formations draws.
    /// Developing and awaiting formations are re-evaluated on every bar.
    pub fn formations(&self) -> Vec<Formation> {
        let state = self.stepper.state();
        let end = (state.swings.position.saturating_sub(1), state.last);
        let mut formations: Vec<_> = state
            .confirmed
            .iter()
            .map(|tracked| tracked.formation.clone())
            .collect();
        formations.extend(state.failed.iter().cloned());
        formations.extend(
            state
                .pending
                .iter()
                .map(|c| c.formation(c.kind.expected(), FormationStatus::Developing, None, end)),
        );
        formations.extend(state.in_progress(&self.rules(), self.scope, &self.enabled));
        formations
    }

    /// The formations one line marks at a source bar, in the scope's order.
    fn marked(&self, line: usize, bar: usize) -> impl Iterator<Item = FormationKind> + '_ {
        #[allow(unused_mut)]
        let mut bits = self
            .found
            .get(bar)
            .and_then(|events| events.marks.get(line))
            .copied()
            .unwrap_or(0);
        // Formations the display filters hide leave no mark; one no longer held is marked only
        // while every formation is drawn. Studies saved before mark every breakout.
        #[cfg(feature = "drawings")]
        if line < 2 && !self.config.legacy_drawings {
            if let Ok(at) = self.mark_filter.binary_search_by_key(&bar, |&(b, ..)| b) {
                let (_, drawn, undrawn) = self.mark_filter[at];
                bits &= if self.pattern_filter == 0 {
                    !(undrawn[line] & !drawn[line])
                } else {
                    drawn[line]
                };
            } else if self.pattern_filter != 0 {
                bits = 0;
            }
        }
        self.scope
            .kinds()
            .iter()
            .enumerate()
            .filter(move |(k, _)| bits >> k & 1 == 1)
            .map(|(_, &kind)| kind)
    }
}

impl Indicator for ChartPatterns {
    fn inputs(&self) -> Vec<StudyInput> {
        let defaults = Self::scoped(self.scope);
        let length = |id: &str, label: &str, value, default| {
            StudyInput::new(
                id,
                label,
                InputValue::Length(value),
                InputKind::Length(1, usize::MAX),
            )
            .with_default(InputValue::Length(default))
        };
        let number = |id: &str, label: &str, value, default| {
            StudyInput::new(
                id,
                label,
                InputValue::Number(value),
                InputKind::Number(0.0, 100.0),
            )
            .with_default(InputValue::Number(default))
        };
        let toggle = |id: &str, label: &str, value, default| {
            StudyInput::new(id, label, InputValue::Toggle(value), InputKind::Toggle)
                .with_default(InputValue::Toggle(default))
        };
        let (c, d) = (&self.config, &defaults.config);
        let kinds = self.scope.kinds();
        let combined = kinds.len() > 1;
        let pd = |input: StudyInput| {
            if combined {
                input.shown_when("pattern_defaults", [0])
            } else {
                input
            }
        };
        // The original calculation reads none of the inputs added with it, which an editor and
        // the legend caption then leave out, as before they existed.
        let current = |input: StudyInput| input.shown_when("original_calculation", [0]);
        let has_pole = kinds.iter().any(|kind| kind.has_pole());
        let has_channel = kinds.iter().any(|kind| {
            matches!(
                kind,
                FormationKind::Rectangle
                    | FormationKind::AscendingTriangle
                    | FormationKind::DescendingTriangle
                    | FormationKind::SymmetricalTriangle
                    | FormationKind::RisingWedge
                    | FormationKind::FallingWedge
            )
        });
        let has_cup = kinds.iter().any(|kind| {
            matches!(
                kind,
                FormationKind::CupAndHandle | FormationKind::InvertedCupAndHandle
            )
        });
        let has_triple = kinds
            .iter()
            .any(|kind| matches!(kind, FormationKind::TripleTop | FormationKind::TripleBottom));
        let mut inputs = vec![
            StudyInput::new(
                "pattern_filter",
                "Patterns",
                InputValue::Choice(self.pattern_filter),
                InputKind::Choice(
                    [
                        "All",
                        "Awaiting and reached",
                        "Only awaiting",
                        "Last awaiting",
                    ]
                    .map(String::from)
                    .into(),
                ),
            )
            .with_default(InputValue::Choice(0)),
            StudyInput::new(
                "price_targets",
                "Price targets",
                InputValue::Choice(self.price_targets),
                InputKind::Choice(
                    ["All", "Only awaiting", "Awaiting and reached", "None"]
                        .map(String::from)
                        .into(),
                ),
            )
            .with_default(InputValue::Choice(0)),
        ];
        if combined {
            inputs.push(toggle(
                "pattern_defaults",
                "Each pattern's defaults",
                self.pattern_defaults,
                true,
            ));
        }
        inputs.extend(
            [
                length("strength", "Swing strength", c.strength, d.strength),
                length("min_length", "Minimum length", c.min_length, d.min_length),
                length("max_length", "Maximum length", c.max_length, d.max_length),
            ]
            .map(pd),
        );
        if combined || !has_pole {
            let tolerance = number("tolerance", "Tolerance %", c.tolerance, d.tolerance);
            inputs.push(if !combined && has_triple {
                tolerance.shown_when("original_calculation", [1])
            } else {
                pd(tolerance)
            });
        }
        if has_channel {
            inputs.push(pd(StudyInput::new(
                "touches",
                "Touches per boundary",
                InputValue::Length(c.touches),
                InputKind::Length(2, MAX_PIVOTS / 2),
            )
            .with_default(InputValue::Length(d.touches))));
        }
        if has_pole {
            inputs.push(pd(StudyInput::new(
                "pole",
                "Pole %",
                InputValue::Number(c.pole),
                InputKind::Number(0.0, f64::MAX),
            )
            .with_default(InputValue::Number(d.pole))));
            inputs.extend(
                [
                    number(
                        "deviation",
                        "Permissible deviation %",
                        c.deviation,
                        d.deviation,
                    ),
                    number("rollback", "Max rollback %", c.rollback, d.rollback),
                ]
                .map(current),
            );
        }
        let in_progress = toggle("in_progress", "In Progress", c.in_progress, d.in_progress);
        inputs.push(if combined {
            in_progress
        } else {
            current(in_progress)
        });
        if self.scope.covers(PatternFamily::Reversal) {
            inputs.push(pd(number("depth", "Depth %", c.depth, d.depth)));
        }
        if has_cup {
            inputs.push(pd(number(
                "handle",
                "Handle pullback %",
                c.handle,
                d.handle,
            )));
        }
        if matches!(
            self.scope,
            Scope::One(
                FormationKind::DoubleTop
                    | FormationKind::DoubleBottom
                    | FormationKind::HeadAndShoulders
                    | FormationKind::InverseHeadAndShoulders
            )
        ) {
            inputs.push(current(
                StudyInput::new(
                    "trend_height",
                    "Trend height %",
                    InputValue::Number(c.trend_height),
                    InputKind::Number(0.0, f64::MAX),
                )
                .with_default(InputValue::Number(d.trend_height)),
            ));
        }
        if matches!(
            self.scope,
            Scope::One(FormationKind::DoubleTop | FormationKind::DoubleBottom)
        ) {
            let label = if self.scope == Scope::One(FormationKind::DoubleBottom) {
                "Second bottom"
            } else {
                "Second top"
            };
            inputs.push(current(
                StudyInput::new(
                    "second_top",
                    label,
                    InputValue::Choice(self.second_top),
                    InputKind::Choice(["Both", "Higher", "Lower"].map(String::from).into()),
                )
                .with_default(InputValue::Choice(0)),
            ));
        }
        if matches!(
            self.scope,
            Scope::One(FormationKind::CupAndHandle | FormationKind::InvertedCupAndHandle)
        ) {
            inputs.extend([
                current(toggle(
                    "cup_trend",
                    "Cup max rollback",
                    c.cup_trend,
                    d.cup_trend,
                )),
                number(
                    "cup_rollback",
                    "Cup max rollback %",
                    c.cup_rollback,
                    d.cup_rollback,
                )
                .shown_when("cup_trend", [1]),
            ]);
        }
        if has_triple {
            inputs.extend(
                [
                    number(
                        "tops_tolerance",
                        "Tops/Bottoms tolerance %",
                        c.tops_tolerance,
                        d.tops_tolerance,
                    ),
                    number(
                        "intermediate_tolerance",
                        "Intermediate Minima/Maxima tolerance %",
                        c.intermediate_tolerance,
                        d.intermediate_tolerance,
                    ),
                ]
                .map(current),
            );
        }
        // Studies saved before tolerance and depth measured the height restore with it on.
        if kinds.iter().any(|kind| !kind.has_pole()) {
            inputs.push(current(toggle(
                "price_tolerance",
                if self.scope.covers(PatternFamily::Reversal) {
                    "Measure tolerance and depth in % of price"
                } else {
                    "Measure tolerance in % of price"
                },
                c.price_tolerance,
                d.price_tolerance,
            )));
        }
        if has_cup {
            inputs.push(current(toggle(
                "handle_line",
                "Break out at the handle's trend line",
                c.handle_line,
                d.handle_line,
            )));
        }
        // Studies saved before closes had to stay within the boundaries restore with it off.
        if has_channel
            || kinds.iter().any(|kind| {
                matches!(
                    kind,
                    FormationKind::HeadAndShoulders | FormationKind::InverseHeadAndShoulders
                )
            })
        {
            inputs.push(current(toggle(
                "held_boundaries",
                "Require closes inside the boundaries",
                c.held_boundaries,
                d.held_boundaries,
            )));
        }
        inputs.push(pd(toggle(
            "original_calculation",
            "Original calculation",
            c.original_calculation,
            d.original_calculation,
        )));
        // Studies saved before the outer legs, early pennant targets, hidden marks and the current
        // New pattern rule restore with it on; it is never shown.
        inputs.push(
            toggle(
                "legacy_drawings",
                "Legacy drawings and alerts",
                c.legacy_drawings,
                d.legacy_drawings,
            )
            .shown_when("legacy_drawings", Vec::new()),
        );
        inputs.push(toggle("recent", "Latest 600 bars only", c.recent, d.recent));
        // A study of one formation has no toggle to switch it off.
        if combined {
            inputs.extend(kinds.iter().enumerate().map(|(k, kind)| {
                StudyInput::new(
                    format!("patterns[{k}]"),
                    kind.label(),
                    InputValue::Toggle(self.enabled[k]),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true))
            }));
        }
        inputs
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        if !schema.accepts(&value) {
            return Err(crate::studies::StudyError::invalid_input(id));
        }
        match (id, value) {
            ("strength", InputValue::Length(v)) => self.config.strength = v,
            ("min_length", InputValue::Length(v)) => self.config.min_length = v,
            ("max_length", InputValue::Length(v)) => self.config.max_length = v,
            ("touches", InputValue::Length(v)) => self.config.touches = v,
            ("tolerance", InputValue::Number(v)) => self.config.tolerance = v,
            ("pole", InputValue::Number(v)) => self.config.pole = v,
            ("depth", InputValue::Number(v)) => self.config.depth = v,
            ("handle", InputValue::Number(v)) => self.config.handle = v,
            ("pattern_filter", InputValue::Choice(v)) => self.pattern_filter = v,
            ("price_targets", InputValue::Choice(v)) => self.price_targets = v,
            ("deviation", InputValue::Number(v)) => self.config.deviation = v,
            ("rollback", InputValue::Number(v)) => self.config.rollback = v,
            ("tops_tolerance", InputValue::Number(v)) => self.config.tops_tolerance = v,
            ("intermediate_tolerance", InputValue::Number(v)) => {
                self.config.intermediate_tolerance = v;
            }
            ("trend_height", InputValue::Number(v)) => self.config.trend_height = v,
            ("cup_rollback", InputValue::Number(v)) => self.config.cup_rollback = v,
            ("second_top", InputValue::Choice(v)) => self.second_top = v,
            ("pattern_defaults", InputValue::Toggle(on)) => self.pattern_defaults = on,
            ("recent", InputValue::Toggle(on)) => self.config.recent = on,
            ("cup_trend", InputValue::Toggle(on)) => self.config.cup_trend = on,
            ("in_progress", InputValue::Toggle(on)) => self.config.in_progress = on,
            ("price_tolerance", InputValue::Toggle(on)) => self.config.price_tolerance = on,
            ("handle_line", InputValue::Toggle(on)) => self.config.handle_line = on,
            ("held_boundaries", InputValue::Toggle(on)) => self.config.held_boundaries = on,
            ("original_calculation", InputValue::Toggle(on)) => {
                self.config.original_calculation = on;
            }
            ("legacy_drawings", InputValue::Toggle(on)) => self.config.legacy_drawings = on,
            (_, InputValue::Toggle(on)) => {
                let slot = id
                    .strip_prefix("patterns[")
                    .and_then(|rest| rest.strip_suffix(']'))
                    .and_then(|k| k.parse::<usize>().ok())
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
                self.enabled[slot] = on;
            }
            _ => return Err(crate::studies::StudyError::UnknownInput(id.into())),
        }
        self.calculate(&[]);
        Ok(())
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        let line = line.min(self.colors.len() - 1);
        crate::studies::PlotStyle {
            color: self.colors[line],
            width: 1.0,
            pattern: match line {
                2 => crate::model::LineStyle::Dashed,
                3 | 5 => crate::model::LineStyle::Dotted,
                _ => crate::model::LineStyle::Solid,
            },
            plot_type: match line {
                0 => crate::studies::PlotType::TriangleUp,
                1 => crate::studies::PlotType::TriangleDown,
                _ => crate::studies::PlotType::Line,
            },
            visible: true,
        }
    }

    fn plot_shape_side(&self, line: usize) -> crate::studies::ShapeSide {
        // A bullish confirmation marks its bar's low, a bearish one its high.
        match line {
            0 => crate::studies::ShapeSide::Below,
            1 => crate::studies::ShapeSide::Above,
            _ => crate::studies::ShapeSide::Centred,
        }
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        let text: Vec<&str> = self
            .marked(line, bar)
            .map(FormationKind::abbreviation)
            .collect();
        (!text.is_empty()).then(|| text.join("\n"))
    }

    fn plot_tooltip(&self, line: usize, bar: usize) -> Option<String> {
        let names: Vec<&str> = self.marked(line, bar).map(FormationKind::label).collect();
        (!names.is_empty()).then(|| names.join("\n"))
    }

    // A breakout whose formations the display filters hide keeps its value but draws no mark.
    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        let raw = self
            .found
            .get(bar)
            .and_then(|events| events.marks.get(line))
            .copied();
        (raw.is_some_and(|bits| bits != 0) && self.marked(line, bar).next().is_none())
            .then_some(Color32::TRANSPARENT)
    }

    fn name(&self) -> &str {
        match self.scope {
            Scope::Family(family) => family.name(),
            Scope::All => "All Chart Patterns",
            Scope::One(kind) => kind.label(),
        }
    }

    fn desc(&self) -> &str {
        "Chart patterns found in swing pivots, confirmed by a close beyond their boundary"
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
        self.found.truncate(start);
        let (rules, scope, enabled) = (self.rules(), self.scope, self.enabled);
        let mut aged = Vec::new();
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let events = state.advance(&rules, scope, &enabled, bar, &mut aged);
                self.found.push(events);
                mark_value(events.marks, bar)
            });
        aged.sort_unstable();
        aged.dedup();
        let state = self.stepper.state();
        for bar in aged {
            // The formations still kept that broke out on this bar mark it.
            let mut marks = [0u32; 2];
            for f in state
                .confirmed
                .iter()
                .map(|t| &t.formation)
                .filter(|f| f.confirmed_at == Some(bar))
            {
                let slot = scope.kinds().iter().position(|&k| k == f.kind).unwrap();
                marks[f.direction.unwrap() as usize] |= 1 << slot;
            }
            self.found[bar].marks = marks;
            self.values.set(bar, mark_value(marks, &data[bar]));
        }
        #[cfg(feature = "drawings")]
        {
            use crate::drawings::{ChartPoint, Drawing, DrawingToolType, LineTextHorizontalAlign};
            use FormationStatus::*;
            self.drawings.clear();
            self.drawing_plots.clear();
            let original = rules.swing.original_calculation;
            let (formations, second): (Vec<_>, Vec<_>) =
                self.formations().into_iter().partition(|f| {
                    original
                        || !matches!(
                            f.kind,
                            FormationKind::DoubleTop | FormationKind::DoubleBottom
                        )
                        || match self.second_top {
                            1 => f.anchors[2].1 >= f.anchors[0].1,
                            2 => f.anchors[2].1 <= f.anchors[0].1,
                            _ => true,
                        }
                });
            // The breakout bar and side of each formation, with its kind's bit among the drawn
            // or the undrawn ones.
            let mut marks: Vec<(usize, [u32; 2], [u32; 2])> = Vec::new();
            let mut note = |f: &Formation, drawn: bool| {
                if let (Some(bar), Some(direction)) = (f.confirmed_at, f.direction) {
                    let slot = scope.kinds().iter().position(|&k| k == f.kind).unwrap();
                    let mut entry = (bar, [0; 2], [0; 2]);
                    let side = if drawn { &mut entry.1 } else { &mut entry.2 };
                    side[direction as usize] = 1 << slot;
                    marks.push(entry);
                }
            };
            for formation in &second {
                note(formation, false);
            }
            let awaiting = |f: &Formation| matches!(f.status, Developing | Awaiting | InProgress);
            let last = formations
                .iter()
                .enumerate()
                .filter(|(_, f)| awaiting(f))
                .max_by_key(|(_, f)| f.anchors[0].0)
                .map(|(i, _)| i);
            // Of two intersecting formations of one kind, one developing or awaiting is drawn over
            // one reached or failed, and either over an indefinable one; equals both stay. Previews
            // take no part, and the original calculation draws every formation.
            let rank = |f: &Formation| match f.status {
                Developing | Awaiting => Some(0),
                Reached | Failed => Some(1),
                Indefinable => Some(2),
                InProgress => None,
            };
            let span = |f: &Formation| (f.anchors[0].0, f.boundaries[0][1].0);
            let outranked = |f: &Formation| {
                let (Some(own), (start, end)) = (rank(f), span(f)) else {
                    return false;
                };
                !original
                    && formations.iter().any(|g| {
                        let (other_start, other_end) = span(g);
                        g.kind == f.kind
                            && rank(g).is_some_and(|other| other < own)
                            && other_start <= end
                            && start <= other_end
                    })
            };
            for (i, formation) in formations.iter().enumerate() {
                let shown = match self.pattern_filter {
                    1 => !matches!(formation.status, Failed | Indefinable),
                    2 => awaiting(formation),
                    3 => last == Some(i),
                    _ => true,
                };
                let drawn = shown && !outranked(formation);
                note(formation, drawn);
                if !drawn {
                    continue;
                }
                let plot = match formation.direction {
                    Some(PatternDirection::Bullish) if formation.confirmed_at.is_some() => 0,
                    Some(PatternDirection::Bearish) if formation.confirmed_at.is_some() => 1,
                    _ => 2,
                };
                let name = formation.kind.label();
                let points = &formation.path;
                let legs = points.len().saturating_sub(1);
                let path = points.windows(2).enumerate().map(|(leg, ends)| {
                    let plot = if formation.status == InProgress && leg + 1 == legs {
                        5
                    } else {
                        4
                    };
                    (ends, plot)
                });
                for (segment, plot) in formation
                    .boundaries
                    .iter()
                    .map(|segment| (&segment[..], plot))
                    .chain(path)
                {
                    let mut drawing = Drawing::new(0, DrawingToolType::TrendLine);
                    drawing.completed = true;
                    drawing.stroke_width = 1.0;
                    drawing.label = Some(name.to_owned());
                    drawing.color = self.colors[plot].to_srgba_unmultiplied();
                    drawing.line_style = self.plot_style(plot).pattern;
                    drawing.chart_points = segment
                        .iter()
                        .map(|&(bar, price)| ChartPoint::new(bar as f32, price))
                        .collect();
                    self.drawings.push(drawing);
                    self.drawing_plots.push(plot);
                }
                let target_shown = match self.price_targets {
                    1 => awaiting(formation),
                    2 => matches!(
                        formation.status,
                        Developing | Awaiting | InProgress | Reached
                    ),
                    3 => false,
                    _ => true,
                };
                let pennant = matches!(
                    formation.kind,
                    FormationKind::BullPennant | FormationKind::BearPennant
                );
                let targets = match (formation.status, formation.direction) {
                    (Developing, None) => {
                        let (upper, lower) = (formation.boundaries[0], formation.boundaries[1]);
                        let height = upper[0].1 - lower[0].1;
                        [Some(upper[1].1 + height), Some(lower[1].1 - height)]
                    }
                    // A pennant projects its pole from its breakout line before it breaks out.
                    (Developing, Some(direction)) if pennant && !rules.swing.legacy_drawings => {
                        let pole = (formation.anchors[1].1 - formation.anchors[0].1).abs();
                        let target = match direction {
                            PatternDirection::Bullish => formation.boundaries[0][1].1 + pole,
                            PatternDirection::Bearish => formation.boundaries[1][1].1 - pole,
                        };
                        [Some(target), None]
                    }
                    _ => [formation.target, None],
                };
                for target in targets
                    .into_iter()
                    .flatten()
                    .filter(|target| target_shown && target.is_finite())
                {
                    let (status, color) = match formation.status {
                        Developing | Awaiting | InProgress => ("Awaiting", palette::WARM_ORANGE),
                        Reached => ("Reached", palette::UP),
                        Failed => ("Failed", palette::DOWN),
                        Indefinable => ("Indefinable", palette::GRAY),
                    };
                    let price = crate::scales::StudyFormat::Price
                        .format(target, self.label_precision.or(self.precision));
                    let mut drawing = Drawing::new(0, DrawingToolType::TrendLine);
                    drawing.completed = true;
                    drawing.stroke_width = 1.0;
                    drawing.color = self.colors[3].to_srgba_unmultiplied();
                    drawing.line_style = crate::model::LineStyle::Dotted;
                    drawing.text = Some("Target".to_owned());
                    drawing.text_color = Some(color.to_srgba_unmultiplied());
                    drawing.line_measurements.text_horizontal_align =
                        LineTextHorizontalAlign::Right;
                    drawing.label = Some(format!("{name}\nTarget {price}\n{status}"));
                    drawing.chart_points = vec![
                        ChartPoint::new(
                            formation
                                .confirmed_at
                                .unwrap_or(formation.anchors.last().unwrap().0)
                                as f32,
                            target,
                        ),
                        ChartPoint::new(
                            formation.resolved_at.unwrap_or(self.stepper.state().last) as f32,
                            target,
                        ),
                    ];
                    self.drawings.push(drawing);
                    self.drawing_plots.push(3);
                }
            }
            marks.sort_unstable_by_key(|&(bar, ..)| bar);
            self.mark_filter.clear();
            for (bar, drawn, undrawn) in marks {
                match self.mark_filter.last_mut() {
                    Some(last) if last.0 == bar => {
                        for side in 0..2 {
                            last.1[side] |= drawn[side];
                            last.2[side] |= undrawn[side];
                        }
                    }
                    _ => self.mark_filter.push((bar, drawn, undrawn)),
                }
            }
        }
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    #[cfg(feature = "drawings")]
    fn drawings(&self) -> &[crate::drawings::Drawing] {
        &self.drawings
    }

    #[cfg(feature = "drawings")]
    fn drawings_use_plot_style(&self) -> bool {
        false
    }

    #[cfg(feature = "drawings")]
    fn drawing_plot(&self, index: usize) -> Option<usize> {
        self.drawing_plots.get(index).copied()
    }

    fn set_instrument(&mut self, instrument: Option<&crate::model::Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        std::mem::replace(&mut self.precision, precision) != precision
    }

    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision;
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (slot, color) in self.colors.iter_mut().zip(colors) {
            *slot = color;
        }
    }

    fn is_overlay(&self) -> bool {
        true
    }

    fn line_names(&self) -> Vec<String> {
        [
            "Bullish",
            "Bearish",
            "Developing",
            "Target",
            "Price line",
            "In Progress leg",
        ]
        .map(str::to_owned)
        .into()
    }

    // A confirmation's value only places its mark at the bar's high or low, and the other plots
    // hold no values, so no output is a reading.
    fn legend_lines(&self) -> Vec<usize> {
        Vec::new()
    }

    fn plot_tagged(&self, _line: usize) -> bool {
        false
    }

    // Developing, Target, Price line and In Progress leg only style drawings.
    fn plot_holds_values(&self, line: usize) -> bool {
        line < 2
    }

    // The style plots hold no values, and a side holds values only while a formation that confirms
    // that way is on: a one-sided formation fails on a break the other way.
    fn alert_outputs(&self) -> Vec<(usize, String)> {
        [PatternDirection::Bullish, PatternDirection::Bearish]
            .into_iter()
            .zip(self.line_names())
            .enumerate()
            .filter(|(_, (side, _))| {
                self.scope
                    .kinds()
                    .iter()
                    .zip(self.enabled)
                    .any(|(kind, on)| {
                        on && kind.expected().is_none_or(|expected| expected == *side)
                    })
            })
            .map(|(output, (_, name))| (output, name))
            .collect()
    }

    // Breakouts also alert on the Bullish and Bearish outputs, one per side. Pattern breakout comes
    // last so alerts saved with the earlier conditions keep their index.
    fn alert_conditions(&self) -> Vec<String> {
        [
            "New pattern",
            "Pattern failed",
            "Target reached",
            "Pattern breakout",
        ]
        .map(str::to_owned)
        .into()
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let events = self.found.get(bar)?;
        match condition {
            0 => Some(events.found),
            1 => Some(events.failed),
            2 => Some(events.reached),
            3 => Some(events.breakout),
            _ => None,
        }
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    // Its drawings sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    /// Flat bars along straight legs of 5 bars between `anchors`, so every anchor is a pivot at
    /// a multiple of 5 (the first bar excepted) and is known `strength` bars later.
    fn path(anchors: &[f64]) -> Vec<Bar> {
        legs(anchors, 5)
    }

    /// Flat bars along straight legs of `bars` bars between `anchors`.
    fn legs(anchors: &[f64], bars: u32) -> Vec<Bar> {
        let mut closes = vec![anchors[0]];
        for pair in anchors.windows(2) {
            closes.extend(
                (1..=bars).map(|i| pair[0] + (pair[1] - pair[0]) * f64::from(i) / f64::from(bars)),
            );
        }
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                Bar::new(
                    Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                    c,
                    c,
                    c,
                    c,
                    1.0,
                )
            })
            .collect()
    }

    /// `bars` with every price times `factor`, after they are drawn, so no leg overflows.
    fn scaled(bars: Vec<Bar>, factor: f64) -> Vec<Bar> {
        bars.into_iter()
            .map(|bar| Bar {
                open: bar.open * factor,
                high: bar.high * factor,
                low: bar.low * factor,
                close: bar.close * factor,
                ..bar
            })
            .collect()
    }

    /// A label, anchors, the formation looked for and its expected direction and confirmation bar.
    type Case = (
        &'static str,
        Vec<f64>,
        FormationKind,
        Option<(PatternDirection, usize)>,
    );

    fn mirror(anchors: &[f64]) -> Vec<f64> {
        anchors.iter().map(|a| 260.0 - a).collect()
    }

    fn found(study: &mut ChartPatterns, bars: &[Bar]) -> Vec<Formation> {
        study.calculate(bars);
        study.formations()
    }

    /// The continuation family with the swings its fixtures are drawn for: pivots of 3 bars on
    /// each side and formations of up to 120 bars.
    fn continuation() -> ChartPatterns {
        ChartPatterns::new(PatternFamily::Continuation).with_geometry(3, 8..=120, 10.0, 2)
    }

    /// The reversal family with the swings its fixtures are drawn for: pivots of 3 bars on
    /// each side, formations of 10 to 200 bars and shared inputs without a trend rule.
    fn reversal() -> ChartPatterns {
        ChartPatterns::new(PatternFamily::Reversal).with_geometry(3, 10..=200, 10.0, 2)
    }

    /// Every formation, with pivots of 3 bars on each side and formations of up to 200 bars.
    fn all_patterns() -> ChartPatterns {
        ChartPatterns::all().with_geometry(3, 8..=200, 10.0, 2)
    }

    const BULL_FLAG: [f64; 7] = [105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 135.0];
    const BULL_PENNANT: [f64; 7] = [105.0, 100.0, 130.0, 118.0, 125.0, 120.0, 135.0];
    const RECTANGLE: [f64; 6] = [105.0, 110.0, 100.0, 110.5, 100.5, 115.0];
    const ASCENDING: [f64; 6] = [105.0, 110.0, 100.0, 110.5, 103.0, 116.0];
    const SYMMETRICAL: [f64; 6] = [106.0, 112.0, 100.0, 109.0, 103.0, 114.0];

    fn continuation_cases() -> Vec<Case> {
        use FormationKind::*;
        use PatternDirection::*;
        let flat = |a: &[f64]| a.to_vec();
        #[rustfmt::skip]
        let cases = vec![
            ("bull flag", flat(&BULL_FLAG), BullFlag, Some((Bullish, 28))),
            ("bear flag", mirror(&BULL_FLAG), BearFlag, Some((Bearish, 28))),
            ("flag with widening lows", vec![105.0, 100.0, 130.0, 122.0, 127.0, 116.0, 135.0], BullFlag, None),
            ("flag with a small pole", vec![105.0, 100.0, 104.0, 102.8, 103.5, 102.3, 108.0], BullFlag, None),
            ("bull pennant", flat(&BULL_PENNANT), BullPennant, Some((Bullish, 28))),
            ("bear pennant", mirror(&BULL_PENNANT), BearPennant, Some((Bearish, 28))),
            ("pennant too wide", vec![105.0, 100.0, 130.0, 118.0, 129.0, 118.9, 135.0], BullPennant, None),
            ("rectangle up", flat(&RECTANGLE), Rectangle, Some((Bullish, 24))),
            ("rectangle down", mirror(&RECTANGLE), Rectangle, Some((Bearish, 24))),
            ("rectangle with unequal lows", vec![105.0, 110.0, 100.0, 110.5, 98.5, 115.0], Rectangle, None),
            ("ascending triangle", flat(&ASCENDING), AscendingTriangle, Some((Bullish, 24))),
            ("descending triangle", mirror(&ASCENDING), DescendingTriangle, Some((Bearish, 24))),
            ("rising channel", vec![105.0, 110.0, 100.0, 113.0, 103.0, 116.0], AscendingTriangle, None),
            ("symmetrical triangle", flat(&SYMMETRICAL), SymmetricalTriangle, Some((Bullish, 23))),
        ];
        cases
    }

    /// Each fixture confirms its formation on the hand-computed bar, or, as a near miss that
    /// breaks one rule, finds nothing: the flag's lows widen the channel, the pennant's lines
    /// stay too far apart, the rectangle's lows differ by more than the tolerance, and the
    /// triangles lack the flat or the converging side. Mirrors give the bearish kinds.
    #[test]
    fn continuation_fixtures_confirm_where_the_rules_say() {
        use FormationKind::*;
        use PatternDirection::*;
        for (label, anchors, kind, expected) in continuation_cases() {
            let shifts: &[f64] = if kind.has_pole() {
                &[0.0]
            } else {
                &[0.0, 1000.0, -60.0]
            };
            for &shift in shifts {
                let shifted: Vec<f64> = anchors.iter().map(|a| a + shift).collect();
                let formations = found(&mut continuation(), &path(&shifted));
                let got: Vec<_> = formations
                    .iter()
                    .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                    .map(|f| (f.direction.unwrap(), f.confirmed_at.unwrap()))
                    .collect();
                assert_eq!(
                    got,
                    expected.into_iter().collect::<Vec<_>>(),
                    "{label} (shift {shift})"
                );
            }
        }

        // The small-pole flag is found once its 4 percent pole is enough.
        let small = [105.0, 100.0, 104.0, 102.8, 103.5, 102.3, 108.0];
        let formations = found(&mut continuation().with_pole(3.0), &path(&small));
        assert_eq!(
            formations.iter().map(|f| f.kind).collect::<Vec<_>>(),
            [BullFlag]
        );

        // A formation's toggle is an input: with the bull flag off, none is found.
        let mut off = ChartPatterns::new(PatternFamily::Continuation);
        off.set_input("patterns[0]", InputValue::Toggle(false))
            .unwrap();
        let formations = found(&mut off, &path(&BULL_FLAG));
        assert!(formations.iter().all(|f| f.kind != BullFlag));

        // A swing strength at the input's upper bound finds no pivot instead of overflowing.
        let mut wide = continuation();
        wide.set_input("strength", InputValue::Length(usize::MAX))
            .unwrap();
        assert!(found(&mut wide, &path(&BULL_FLAG)).is_empty());

        // A symmetrical triangle whose last low is followed by a bounce and a break down
        // confirms bearish, on the first close under its lower line.
        let down = [106.0, 112.0, 100.0, 109.0, 103.0, 105.5, 95.0];
        let formations = found(&mut continuation(), &path(&down));
        assert_eq!(
            formations
                .iter()
                .filter(|f| f.kind == SymmetricalTriangle)
                .map(|f| (f.direction, f.confirmed_at))
                .collect::<Vec<_>>(),
            [(Some(Bearish), Some(26))]
        );

        // Every chart pattern study opens with pivots of 5 bars on each side; flags, pennants,
        // the continuation family and all formations together allow up to 600 bars, other
        // continuation studies 120 and reversal studies 200.
        let factory = crate::studies::IndicatorFactory::new();
        for (name, strength, longest) in [
            ("Bull Flag", 5, 600),
            ("Bear Flag", 5, 600),
            ("Bull Pennant", 5, 600),
            ("Bear Pennant", 5, 600),
            ("Continuation Chart Patterns", 5, 600),
            ("All Chart Patterns", 5, 600),
            ("Rectangle", 5, 120),
            ("Reversal Chart Patterns", 5, 200),
            ("Triple Top", 5, 200),
        ] {
            let inputs = factory.create(name).unwrap().inputs();
            for (id, length) in [("strength", strength), ("max_length", longest)] {
                let input = inputs.iter().find(|input| input.id == id).unwrap();
                assert_eq!(input.value, InputValue::Length(length), "{name} {id}");
                assert_eq!(input.default, input.value, "{name} {id}");
            }
        }
        // So the flag's last low, on bar 25, is known on bar 30, where it confirms, and the same
        // flag drawn over 40 bars a leg, its pivots on bars 40 to 200, confirms on bar 215, where
        // the close of 125 first passes the upper line, at 130 - 0.0375 * 135 = 124.9375.
        for (bars, at) in [(path(&BULL_FLAG), 30), (legs(&BULL_FLAG, 40), 215)] {
            let formations = found(&mut ChartPatterns::new(PatternFamily::Continuation), &bars);
            assert_eq!(
                formations
                    .iter()
                    .filter(|f| f.confirmed_at.is_some())
                    .map(|f| (f.kind, f.direction, f.confirmed_at))
                    .collect::<Vec<_>>(),
                [(BullFlag, Some(Bullish), Some(at))]
            );
        }

        // Every bar after the pole stays within the permitted deviation beyond the lines: in the
        // first flag both fall 0.4 a bar, 8 apart, the lower at 131.2 on bar 12, so at 12.5
        // percent a low there reaches down to 130.2. A flag pulls back at most its rollback of
        // the pole: the second, whose lines fall 0.5 a bar 12.5 apart, pulls back 20 of its pole
        // of 40, and 25 with a bar from 142 to 115 on bar 17, which is no pivot of one bar. The
        // original calculation instead keeps both lows above the pole's middle, 120 there. A bar
        // between the pole and the last pivot that closes beyond a line, as at 126.8 on bar 21 of
        // the bull flag, where its upper line is at 126.7, rejects the formation, though its wick
        // may reach that far; the pennant's upper line is at 124.5 there. Flags and triples keep
        // their decisions with every price times a finite factor whose percentages of a pole or
        // height would overflow.
        const WIDE: [f64; 7] = [105.0, 100.0, 140.0, 130.0, 136.0, 126.0, 145.0];
        const DEEP: [f64; 7] = [105.0, 100.0, 140.0, 125.0, 135.0, 120.0, 145.0];
        let original = || ("original_calculation", InputValue::Toggle(true));
        let percent = |id, value| (id, InputValue::Number(value));
        // A label, the anchors, the pivot strength, a bar given another high, low and close, the
        // inputs set, whether the flag or pennant confirms, on bar 28, and a factor for every price.
        type Row = (
            &'static str,
            Vec<f64>,
            usize,
            Option<(usize, f64, f64, f64)>,
            Vec<(&'static str, InputValue)>,
            bool,
            f64,
        );
        #[rustfmt::skip]
        let rows: [Row; 25] = [
            ("low at the deviation", WIDE.to_vec(), 3, Some((12, 136.0, 130.2, 136.0)), vec![percent("deviation", 12.5)], true, 1.0),
            ("low beyond the deviation", WIDE.to_vec(), 3, Some((12, 136.0, 130.199, 136.0)), vec![percent("deviation", 12.5)], false, 1.0),
            ("low beyond the deviation, original calculation", WIDE.to_vec(), 3, Some((12, 136.0, 130.199, 136.0)), vec![percent("deviation", 12.5), original()], true, 1.0),
            ("high at the deviation", mirror(&WIDE), 3, Some((12, 129.8, 124.0, 124.0)), vec![percent("deviation", 12.5)], true, 1.0),
            ("high beyond the deviation", mirror(&WIDE), 3, Some((12, 129.801, 124.0, 124.0)), vec![percent("deviation", 12.5)], false, 1.0),
            ("half the pole back", DEEP.to_vec(), 3, None, vec![], true, 1.0),
            ("half the pole back, a lower rollback", DEEP.to_vec(), 3, None, vec![percent("rollback", 49.999)], false, 1.0),
            ("half the pole back, original calculation", DEEP.to_vec(), 3, None, vec![original()], false, 1.0),
            ("half the pole up", mirror(&DEEP), 3, None, vec![], true, 1.0),
            ("half the pole up, a lower rollback", mirror(&DEEP), 3, None, vec![percent("rollback", 49.999)], false, 1.0),
            ("a wide bar between pivots", DEEP.to_vec(), 1, Some((17, 142.0, 115.0, 129.0)), vec![percent("deviation", 100.0)], false, 1.0),
            ("a wide bar between pivots, a higher rollback", DEEP.to_vec(), 1, Some((17, 142.0, 115.0, 129.0)), vec![percent("deviation", 100.0), percent("rollback", 62.5)], true, 1.0),
            ("half the pole back, a higher rollback, prices times 1e305", DEEP.to_vec(), 3, None, vec![percent("rollback", 50.001)], true, 1e305),
            ("half the pole back, a lower rollback, prices times 1e305", DEEP.to_vec(), 3, None, vec![percent("rollback", 49.999)], false, 1e305),
            ("half the pole up, a lower rollback, prices times 1e305", mirror(&DEEP), 3, None, vec![percent("rollback", 49.999)], false, 1e305),
            ("a wick above the upper line", BULL_FLAG.to_vec(), 3, Some((21, 126.8, 125.4, 125.4)), vec![], true, 1.0),
            ("a close above the upper line", BULL_FLAG.to_vec(), 3, Some((21, 126.8, 126.8, 126.8)), vec![], false, 1.0),
            ("a close above the upper line, original calculation", BULL_FLAG.to_vec(), 3, Some((21, 126.8, 126.8, 126.8)), vec![original()], true, 1.0),
            ("a wick below the lower line", mirror(&BULL_FLAG), 3, Some((21, 134.6, 133.2, 134.6)), vec![], true, 1.0),
            ("a close below the lower line", mirror(&BULL_FLAG), 3, Some((21, 133.2, 133.2, 133.2)), vec![], false, 1.0),
            ("a pennant wick above the upper line", BULL_PENNANT.to_vec(), 3, Some((21, 124.6, 124.2, 124.2)), vec![], true, 1.0),
            ("a pennant close above the upper line", BULL_PENNANT.to_vec(), 3, Some((21, 124.6, 124.6, 124.6)), vec![], false, 1.0),
            ("a pennant wick below the lower line", mirror(&BULL_PENNANT), 3, Some((21, 135.8, 135.4, 135.8)), vec![], true, 1.0),
            ("a pennant close below the lower line", mirror(&BULL_PENNANT), 3, Some((21, 135.4, 135.4, 135.4)), vec![], false, 1.0),
            ("a pennant close below the lower line, original calculation", mirror(&BULL_PENNANT), 3, Some((21, 135.4, 135.4, 135.4)), vec![original()], true, 1.0),
        ];
        for (label, anchors, strength, bar, inputs, confirms, factor) in rows {
            let mut bars = path(&anchors);
            if let Some((at, high, low, close)) = bar {
                (bars[at].high, bars[at].low, bars[at].close) = (high, low, close);
            }
            let bars = scaled(bars, factor);
            let mut study = ChartPatterns::new(PatternFamily::Continuation).with_geometry(
                strength,
                8..=120,
                1.0,
                2,
            );
            for (id, value) in inputs {
                study.set_input(id, value).unwrap();
            }
            let (kind, direction) = match (anchors[2] > anchors[1], label.contains("pennant")) {
                (true, false) => (BullFlag, Bullish),
                (false, false) => (BearFlag, Bearish),
                (true, true) => (BullPennant, Bullish),
                (false, true) => (BearPennant, Bearish),
            };
            let got: Vec<_> = found(&mut study, &bars)
                .iter()
                .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                .map(|f| (f.direction, f.confirmed_at))
                .collect();
            let expected = confirms.then_some((Some(direction), Some(28)));
            assert_eq!(got, expected.into_iter().collect::<Vec<_>>(), "{label}");
        }
    }

    /// The bull flag: pole 100 to 130, falling highs 130 and 127 and lows 122 and 119 on lines
    /// of slope -0.3 (so 6.5 apart throughout), the close passing the upper line
    /// first on bar 27 but the last pivot only becoming known on bar 28, where it confirms.
    /// A flag still inside its lines is developing, drawn dashed, with a boundary end on the
    /// last bar.
    #[test]
    fn a_confirmed_flag_reports_its_anchors_boundaries_and_confirmation_bar() {
        let mut study = continuation();
        let bars = path(&BULL_FLAG);
        let formations = found(&mut study, &bars);
        assert_eq!(
            formations,
            [Formation {
                kind: FormationKind::BullFlag,
                status: FormationStatus::Awaiting,
                direction: Some(PatternDirection::Bullish),
                anchors: vec![
                    (5, 100.0),
                    (10, 130.0),
                    (15, 122.0),
                    (20, 127.0),
                    (25, 119.0)
                ],
                trend_start: None,
                path: vec![
                    (5, 100.0),
                    (10, 130.0),
                    (15, 122.0),
                    (20, 127.0),
                    (25, 119.0)
                ],
                boundaries: vec![[(10, 130.0), (28, 124.6)], [(10, 123.5), (28, 118.1)]],
                confirmed_at: Some(28),
                target: Some(154.6),
                resolved_at: None,
            }]
        );
        assert_eq!(study.plot_text(0, 28).as_deref(), Some("BF"));
        assert_eq!(study.values().value(0, 28), Some(bars[28].low));
        assert_eq!(study.plot_text(0, 27), None);
        // New pattern is raised when a formation is first drawn: the Bull Pennant in progress
        // from bar 21 and the Bull Flag from bar 25, with the same first, second and fourth
        // points as the flag found on bar 28. Without In Progress, when the flag is found.
        let new = |study: &ChartPatterns| -> Vec<usize> {
            (0..bars.len())
                .filter(|&bar| study.alert_condition(0, bar) == Some(true))
                .collect()
        };
        assert_eq!(new(&study), [21, 25]);
        let mut found_only = continuation();
        found_only
            .set_input("in_progress", InputValue::Toggle(false))
            .unwrap();
        found_only.calculate(&bars);
        assert_eq!(new(&found_only), [28]);

        // Before its last low is known the flag is in progress, with that low as its last point
        // and its lines ending on the last bar, and no bar is marked; without In Progress
        // nothing is found yet.
        let inside = found(&mut study, &bars[..27]);
        assert_eq!(
            inside,
            [Formation {
                kind: FormationKind::BullFlag,
                status: FormationStatus::InProgress,
                direction: Some(PatternDirection::Bullish),
                anchors: vec![
                    (5, 100.0),
                    (10, 130.0),
                    (15, 122.0),
                    (20, 127.0),
                    (25, 119.0)
                ],
                trend_start: None,
                path: vec![
                    (5, 100.0),
                    (10, 130.0),
                    (15, 122.0),
                    (20, 127.0),
                    (25, 119.0)
                ],
                boundaries: vec![[(10, 130.0), (26, 125.2)], [(10, 123.5), (26, 118.7)]],
                confirmed_at: None,
                target: None,
                resolved_at: None,
            }]
        );
        assert!((0..27).all(|bar| study.values().value(0, bar).is_none()));
        study
            .set_input("in_progress", InputValue::Toggle(false))
            .unwrap();
        assert_eq!(found(&mut study, &bars[..27]), []);
        // Cut after the pivot is known and before any break: the same flag is developing.
        let mut held = BULL_FLAG;
        held[6] = 122.0;
        let developing = found(&mut study, &path(&held)[..31]);
        assert_eq!(developing.len(), 1);
        assert_eq!(developing[0].status, FormationStatus::Developing);
        assert_eq!(developing[0].direction, Some(PatternDirection::Bullish));
        assert_eq!(developing[0].confirmed_at, None);
        assert_eq!(developing[0].boundaries[0][1].0, 30);
    }

    const DOUBLE_TOP: [f64; 5] = [100.0, 120.0, 105.0, 119.0, 60.0];
    const DOUBLE_TOP_TREND: [f64; 6] = [110.0, 100.0, 120.0, 105.0, 119.0, 60.0];
    const TRIPLE_TOP: [f64; 7] = [100.0, 120.0, 105.0, 119.5, 105.5, 119.0, 60.0];
    const HEAD_AND_SHOULDERS: [f64; 7] = [100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 80.0];
    const SHOULDERS_TREND: [f64; 8] = [105.0, 100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 80.0];
    const CUP: [f64; 8] = [110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 130.0];
    const CUP_TREND: [f64; 9] = [85.0, 80.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 130.0];
    const HANDLED_CUP: [f64; 10] = [
        110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 117.0, 113.0, 130.0,
    ];
    const CROSSED_HANDLE_BELOW_BASE: [f64; 11] = [
        110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 110.0, 111.0, 101.0, 100.6, 99.75,
    ];
    const CROSSED_HANDLE_ABOVE_BASE: [f64; 11] = [
        110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 110.0, 111.0, 101.0, 100.6, 100.0,
    ];
    const REACHED_BASE_HANDLE: [f64; 11] = [
        110.0, 120.0, 104.0, 100.0, 104.0, 120.0, 110.0, 112.0, 101.0, 100.5, 100.25,
    ];
    const V_CUP: [f64; 8] = [110.0, 120.0, 110.0, 100.0, 109.5, 119.0, 114.0, 130.0];
    const NARROW_CUP: [f64; 7] = [110.0, 120.0, 101.0, 100.0, 119.0, 114.0, 130.0];

    /// Targets use the pole, channel width, neckline height or cup depth; a settled outcome
    /// stays on its first bar, while a wrong-way break before the breakout is retained.
    #[test]
    fn formations_report_targets_and_outcomes() {
        use FormationKind::*;
        use FormationStatus::*;
        let extended = |end| path(&[BULL_FLAG.as_slice(), &[end]].concat());
        let mut ambiguous = path(&BULL_FLAG);
        ambiguous[29].high = 155.0;
        ambiguous[29].low = 118.0;
        let mut breakout_wick = path(&[105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 123.0, 135.0]);
        breakout_wick[31].low = 118.0;
        let channel_failure = |anchors: &[f64], last_low: f64, bearish: bool| {
            let mut bars = path(&if bearish {
                mirror(anchors)
            } else {
                anchors.to_vec()
            });
            let (open, high, low, close) = if bearish {
                (150.0, 260.0 - last_low, 145.0, 150.0)
            } else {
                (110.0, 115.0, last_low, 110.0)
            };
            bars.push(Bar::new(
                bars.last().unwrap().time + chrono::TimeDelta::minutes(1),
                open,
                high,
                low,
                close,
                1.0,
            ));
            bars
        };
        // upper(28) = 130 - 0.3 * 18 = 124.6; pole = 30; target = 154.6.
        // The double top projects 105 - (120 - 105) = 90.
        // The head is 120 - 100.5 = 19.5 over its neckline, 101.8 on bar 28.
        // The rectangle's height is 110.5 - 100 = 10.5, added to its upper line at 110.5.
        let cases = [
            (
                "flag awaiting",
                BullFlag,
                path(&BULL_FLAG),
                Awaiting,
                Some(28),
                Some(154.6),
                None,
            ),
            (
                "flag reached",
                BullFlag,
                extended(160.0),
                Reached,
                Some(28),
                Some(154.6),
                Some(34),
            ),
            (
                "flag failed",
                BullFlag,
                extended(110.0),
                Failed,
                Some(28),
                Some(154.6),
                Some(34),
            ),
            (
                "flag indefinable",
                BullFlag,
                ambiguous,
                Indefinable,
                Some(28),
                Some(154.6),
                Some(29),
            ),
            (
                "wrong-way flag",
                BullFlag,
                path(&[105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 123.0, 100.0]),
                Failed,
                None,
                None,
                Some(32),
            ),
            (
                "breakout wick cannot fail",
                BullFlag,
                breakout_wick,
                Awaiting,
                Some(31),
                Some(153.7),
                None,
            ),
            (
                "double top on breakout",
                DoubleTop,
                path(&DOUBLE_TOP),
                Reached,
                Some(18),
                Some(90.0),
                Some(18),
            ),
            (
                "head and shoulders",
                HeadAndShoulders,
                path(&HEAD_AND_SHOULDERS),
                Reached,
                Some(28),
                Some(82.3),
                Some(30),
            ),
            (
                "rectangle up",
                Rectangle,
                path(&RECTANGLE),
                Awaiting,
                Some(24),
                Some(121.0),
                None,
            ),
            (
                "rectangle down",
                Rectangle,
                path(&mirror(&RECTANGLE)),
                Awaiting,
                Some(24),
                Some(139.0),
                None,
            ),
            (
                "rectangle fails at last low",
                Rectangle,
                channel_failure(&RECTANGLE, 100.25, false),
                Failed,
                Some(24),
                Some(121.0),
                Some(26),
            ),
            (
                "rectangle fails at last high",
                Rectangle,
                channel_failure(&RECTANGLE, 100.25, true),
                Failed,
                Some(24),
                Some(139.0),
                Some(26),
            ),
            (
                "ascending triangle fails at last low",
                AscendingTriangle,
                channel_failure(&ASCENDING, 102.0, false),
                Failed,
                Some(24),
                Some(122.45),
                Some(26),
            ),
            (
                "descending triangle fails at last high",
                DescendingTriangle,
                channel_failure(&ASCENDING, 102.0, true),
                Failed,
                Some(24),
                Some(137.55),
                Some(26),
            ),
            (
                "cup",
                CupAndHandle,
                path(&CUP),
                Awaiting,
                Some(33),
                Some(140.0),
                None,
            ),
            (
                "cup on its handle's line",
                CupAndHandle,
                path(&HANDLED_CUP),
                Awaiting,
                Some(41),
                Some(135.8),
                None,
            ),
        ];
        for (label, kind, bars, status, confirmed, target, resolved) in cases {
            let mut study = ChartPatterns::only(kind);
            study.set_input("strength", InputValue::Length(3)).unwrap();
            // New pattern of formations in progress is covered by
            // a_confirmed_flag_reports_its_anchors_boundaries_and_confirmation_bar.
            study
                .set_input("in_progress", InputValue::Toggle(false))
                .unwrap();
            if matches!(kind, DoubleTop | HeadAndShoulders) {
                study
                    .set_input("trend_height", InputValue::Number(0.0))
                    .unwrap();
            }
            let formations = found(&mut study, &bars);
            assert_eq!(formations.len(), 1, "{label}");
            let found_at = match kind {
                Rectangle | AscendingTriangle | DescendingTriangle => 23,
                DoubleTop => 18,
                CupAndHandle => 33,
                _ => 28,
            };
            assert_eq!(
                study.alert_conditions(),
                [
                    "New pattern",
                    "Pattern failed",
                    "Target reached",
                    "Pattern breakout"
                ]
            );
            for bar in 0..bars.len() {
                assert_eq!(
                    study.alert_condition(0, bar),
                    Some(bar == found_at),
                    "{label}: new on {bar}"
                );
                assert_eq!(
                    study.alert_condition(1, bar),
                    Some(status == Failed && Some(bar) == resolved),
                    "{label}: failure on {bar}"
                );
                assert_eq!(
                    study.alert_condition(2, bar),
                    Some(status == Reached && Some(bar) == resolved),
                    "{label}: target on {bar}"
                );
                assert_eq!(
                    study.alert_condition(3, bar),
                    Some(Some(bar) == confirmed),
                    "{label}: breakout on {bar}"
                );
            }
            assert_eq!(study.alert_condition(4, 0), None);
            assert_eq!(study.alert_condition(0, bars.len()), None);
            let formation = &formations[0];
            assert_eq!(
                (
                    formation.status,
                    formation.confirmed_at,
                    formation.resolved_at
                ),
                (status, confirmed, resolved),
                "{label}"
            );
            match (formation.target, target) {
                (Some(actual), Some(expected)) => {
                    assert!((actual - expected).abs() < 1e-9, "{label}: {actual}")
                }
                (actual, expected) => assert_eq!(actual, expected, "{label}"),
            }
        }
    }

    /// Display filters select formations and their target drawings without altering outputs.
    #[cfg(feature = "drawings")]
    #[test]
    fn patterns_and_price_targets_choose_the_drawings() {
        let two = path(&[
            105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 135.0, 130.0, 140.0, 137.0, 139.0, 136.0,
            137.0,
        ]);
        let failed = path(&[105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 123.0, 100.0]);
        let reached = path(&[BULL_FLAG.as_slice(), &[160.0]].concat());
        // The first flag breaks out on bar 28; its mark stays only while it is drawn, and its
        // output and Pattern breakout stay whatever is drawn.
        for (bars, patterns, targets, expected, mark) in [
            (&two, 0, 0, [2, 0, 2, 1, 8, 0], Some("BF")),
            (&two, 3, 0, [0, 0, 2, 0, 4, 0], None),
            (&two, 2, 3, [2, 0, 2, 0, 8, 0], Some("BF")),
            (&failed, 0, 0, [0, 0, 2, 0, 4, 0], None),
            (&failed, 1, 0, [0, 0, 0, 0, 0, 0], None),
            (&reached, 0, 1, [2, 0, 0, 0, 4, 0], Some("BF")),
            (&reached, 0, 2, [2, 0, 0, 1, 4, 0], Some("BF")),
            (&reached, 2, 0, [0, 0, 0, 0, 0, 0], None),
        ] {
            let mut study = ChartPatterns::only(FormationKind::BullFlag);
            study.set_input("strength", InputValue::Length(3)).unwrap();
            study
                .set_input("pattern_filter", InputValue::Choice(patterns))
                .unwrap();
            study
                .set_input("price_targets", InputValue::Choice(targets))
                .unwrap();
            study.calculate(bars);
            let mut counts = [0; 6];
            for i in 0..study.drawings().len() {
                counts[study.drawing_plot(i).unwrap()] += 1;
            }
            assert_eq!(counts, expected, "{patterns} {targets}");
            let broke = !std::ptr::eq(bars, &failed);
            assert_eq!(
                study.plot_text(0, 28).as_deref(),
                mark,
                "{patterns} {targets}"
            );
            assert_eq!(
                study.plot_tooltip(0, 28).as_deref(),
                mark.map(|_| "Bull Flag"),
                "{patterns} {targets}"
            );
            assert_eq!(
                study.values().value(0, 28),
                broke.then_some(bars[28].low),
                "{patterns} {targets}"
            );
            assert_eq!(study.alert_condition(3, 28), Some(broke));
            assert_eq!(
                study.plot_color(0, 28),
                (broke && mark.is_none()).then_some(Color32::TRANSPARENT),
                "{patterns} {targets}"
            );
        }
        for (bars, end, color, status) in [
            (&two, 60, palette::WARM_ORANGE, "Awaiting"),
            (&reached, 34, palette::UP, "Reached"),
        ] {
            let mut study = ChartPatterns::only(FormationKind::BullFlag);
            study.set_input("strength", InputValue::Length(3)).unwrap();
            study.calculate(bars);
            let first_leg = study
                .drawings()
                .iter()
                .enumerate()
                .find(|(i, _)| study.drawing_plot(*i) == Some(4))
                .unwrap()
                .1;
            assert_eq!(
                first_leg
                    .chart_points
                    .iter()
                    .map(|p| (p.bar_idx, p.price))
                    .collect::<Vec<_>>(),
                [(5.0, 100.0), (10.0, 130.0)]
            );
            assert_eq!(first_leg.label.as_deref(), Some("Bull Flag"));
            let target = study
                .drawings()
                .iter()
                .enumerate()
                .find(|(i, _)| study.drawing_plot(*i) == Some(3))
                .unwrap()
                .1;
            assert_eq!(
                target
                    .chart_points
                    .iter()
                    .map(|p| (p.bar_idx, p.price))
                    .collect::<Vec<_>>(),
                [(28.0, 154.6), (end as f32, 154.6)]
            );
            assert_eq!(target.text.as_deref(), Some("Target"));
            assert_eq!(target.text_color, Some(color.to_srgba_unmultiplied()));
            assert_eq!(
                target.label.as_deref(),
                Some(format!("Bull Flag\nTarget 154.60\n{status}").as_str())
            );
        }
        for (kind, anchors, projections, breakout_target) in [
            (FormationKind::Rectangle, RECTANGLE, [121.0, 89.5], 121.0),
            (
                FormationKind::SymmetricalTriangle,
                [106.0, 112.0, 100.0, 109.0, 103.0, 105.0],
                [120.1, 90.4],
                119.8,
            ),
        ] {
            for bearish in [false, true] {
                let prices = if bearish {
                    mirror(&anchors)
                } else {
                    anchors.to_vec()
                };
                let mut bars = path(&prices)[..24].to_vec();
                let close = if bearish { 145.0 } else { 115.0 };
                bars.push(Bar::new(
                    bars[23].time + chrono::TimeDelta::minutes(1),
                    close,
                    close,
                    close,
                    close,
                    1.0,
                ));
                for patterns in 0..4 {
                    for targets in 0..4 {
                        let mut study = ChartPatterns::only(kind);
                        study.set_input("strength", InputValue::Length(3)).unwrap();
                        study
                            .set_input("pattern_filter", InputValue::Choice(patterns))
                            .unwrap();
                        study
                            .set_input("price_targets", InputValue::Choice(targets))
                            .unwrap();
                        study.calculate(&bars[..24]);
                        let formation = study.formations().remove(0);
                        assert_eq!(formation.status, FormationStatus::Developing);
                        assert_eq!(formation.direction, None);
                        let projected: Vec<_> = study
                            .drawings()
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| study.drawing_plot(*i) == Some(3))
                            .map(|(_, drawing)| drawing)
                            .collect();
                        assert_eq!(
                            projected.len(),
                            if targets == 3 { 0 } else { 2 },
                            "{kind:?} {bearish} {patterns} {targets}"
                        );
                        let prices = if bearish {
                            [260.0 - projections[1], 260.0 - projections[0]]
                        } else {
                            projections
                        };
                        for (drawing, price) in projected.iter().zip(prices) {
                            for (point, bar) in drawing.chart_points.iter().zip([20.0, 23.0]) {
                                assert_eq!(point.bar_idx, bar);
                                assert!((point.price - price).abs() < 1e-9);
                            }
                            assert_eq!(drawing.text.as_deref(), Some("Target"));
                            assert_eq!(
                                drawing.text_color,
                                Some(palette::WARM_ORANGE.to_srgba_unmultiplied())
                            );
                            assert_eq!(drawing.line_style, crate::model::LineStyle::Dotted);
                            assert_eq!(
                                drawing.label.as_deref(),
                                Some(
                                    format!("{}\nTarget {price:.2}\nAwaiting", kind.label())
                                        .as_str()
                                )
                            );
                        }
                        study.update(&bars, 24);
                        let formation = study.formations().remove(0);
                        assert_eq!(formation.status, FormationStatus::Awaiting);
                        assert_eq!(formation.confirmed_at, Some(24));
                        let target: Vec<_> = study
                            .drawings()
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| study.drawing_plot(*i) == Some(3))
                            .map(|(_, drawing)| drawing)
                            .collect();
                        assert_eq!(target.len(), usize::from(targets != 3));
                        if let Some(drawing) = target.first() {
                            let price = if bearish {
                                260.0 - breakout_target
                            } else {
                                breakout_target
                            };
                            assert_eq!(drawing.chart_points[0].bar_idx, 24.0);
                            assert!((drawing.chart_points[0].price - price).abs() < 1e-9);
                            assert_eq!(drawing.chart_points[1], drawing.chart_points[0]);
                        }
                    }
                }
            }
        }
        // A pennant whose five points are known projects its pole of 30 from its breakout line,
        // 122 (138 mirrored) on the last bar, before it breaks out, following Price targets.
        let pennant = [105.0, 100.0, 130.0, 116.0, 126.0, 119.0, 122.0];
        for (kind, prices, target) in [
            (FormationKind::BullPennant, pennant.to_vec(), 152.0),
            (FormationKind::BearPennant, mirror(&pennant), 108.0),
        ] {
            for targets in 0..4 {
                let mut study = ChartPatterns::only(kind);
                study.set_input("strength", InputValue::Length(3)).unwrap();
                study
                    .set_input("price_targets", InputValue::Choice(targets))
                    .unwrap();
                let bars = path(&prices);
                let formation = found(&mut study, &bars).remove(0);
                assert_eq!(
                    (formation.kind, formation.status, formation.target),
                    (kind, FormationStatus::Developing, None)
                );
                let projected: Vec<_> = study
                    .drawings()
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| study.drawing_plot(*i) == Some(3))
                    .map(|(_, drawing)| drawing)
                    .collect();
                assert_eq!(
                    projected.len(),
                    usize::from(targets != 3),
                    "{kind:?} {targets}"
                );
                if targets == 0 {
                    let drawing = projected[0];
                    let ends: Vec<_> = drawing
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect();
                    assert_eq!(ends.len(), 2);
                    for ((bar, price), want) in ends.into_iter().zip([25.0, 30.0]) {
                        assert!(bar == want && (price - target).abs() < 1e-9, "{kind:?}");
                    }
                    assert_eq!(drawing.text.as_deref(), Some("Target"));
                    assert_eq!(
                        drawing.text_color,
                        Some(palette::WARM_ORANGE.to_srgba_unmultiplied())
                    );
                    assert_eq!(
                        drawing.label.as_deref(),
                        Some(format!("{}\nTarget {target:.2}\nAwaiting", kind.label()).as_str())
                    );
                }
            }
        }
        // Second top / Second bottom filters double-top and double-bottom drawings by the second
        // extreme's price relative to the first, leaving `formations()` unchanged.
        for (kind, anchors, expected) in [
            (
                FormationKind::DoubleTop,
                vec![110.0, 100.0, 120.0, 105.0, 119.0, 60.0],
                [true, false, true],
            ),
            (
                FormationKind::DoubleTop,
                vec![110.0, 100.0, 120.0, 105.0, 120.0, 60.0],
                [true, true, true],
            ),
            (
                FormationKind::DoubleTop,
                vec![110.0, 100.0, 120.0, 105.0, 121.0, 60.0],
                [true, true, false],
            ),
            (
                FormationKind::DoubleBottom,
                mirror(&[110.0, 100.0, 120.0, 105.0, 119.0, 60.0]),
                [true, true, false],
            ),
        ] {
            let bars = path(&anchors);
            for (choice, drawn) in expected.into_iter().enumerate() {
                let mut study = ChartPatterns::only(kind);
                study
                    .set_input("second_top", InputValue::Choice(choice))
                    .unwrap();
                study.calculate(&bars);
                let has_drawing = study
                    .drawings()
                    .iter()
                    .any(|d| d.label.as_deref() == Some(kind.label()));
                assert_eq!(has_drawing, drawn, "{kind:?} {anchors:?} choice {choice}");
                assert_eq!(
                    study.formations().iter().filter(|f| f.kind == kind).count(),
                    1,
                    "{kind:?} formations choice {choice}"
                );
            }
        }
        // With Original calculation on, Second top is hidden and no longer filters drawings.
        let mut original_double = ChartPatterns::only(FormationKind::DoubleTop);
        original_double
            .set_input("second_top", InputValue::Choice(1))
            .unwrap();
        original_double
            .set_input("original_calculation", InputValue::Toggle(true))
            .unwrap();
        original_double.calculate(&path(&DOUBLE_TOP_TREND));
        assert!(
            original_double
                .drawings()
                .iter()
                .any(|d| d.label.as_deref() == Some("Double Top")),
            "original calculation bypasses Second top filter"
        );
        let original_formations = original_double.formations();
        assert_eq!(original_formations.len(), 1);
        assert_eq!(original_formations[0].trend_start, None);
    }

    /// Of two intersecting formations of one kind, one awaiting its target is drawn over a
    /// settled one and a settled one over an indefinable one, equals both, also after the last
    /// bar is corrected; the original calculation draws both. A rectangle on bars 5 to 20 stays
    /// pending while a second one on bars 25 to 40 breaks out on bar 45, targeting
    /// 110 + 7.25 = 117.25; bar 46 breaks the first out at 112.05, targeting 122.3.
    #[cfg(feature = "drawings")]
    #[test]
    fn awaiting_formations_are_drawn_over_intersecting_settled_ones() {
        let anchors = [
            105.0, 110.0, 100.0, 110.5, 100.5, 109.0, 102.0, 109.5, 102.5, 111.0,
        ];
        let with_last = |high: f64, low: f64| {
            let mut bars = path(&anchors);
            bars.push(Bar::new(
                bars[45].time + chrono::TimeDelta::minutes(1),
                111.0,
                high,
                low,
                112.8,
                1.0,
            ));
            bars
        };
        let reached = with_last(118.0, 111.0);
        let indefinable = with_last(123.0, 102.0);
        let both_reached = with_last(123.0, 111.0);
        let rectangles = |original: bool| {
            let mut study = ChartPatterns::only(FormationKind::Rectangle);
            study.set_input("strength", InputValue::Length(3)).unwrap();
            // The price rule and sloped lines these anchors were drawn for.
            study
                .set_input("price_tolerance", InputValue::Toggle(true))
                .unwrap();
            study
                .set_input("held_boundaries", InputValue::Toggle(false))
                .unwrap();
            study
                .set_input("tolerance", InputValue::Number(1.0))
                .unwrap();
            study
                .set_input("original_calculation", InputValue::Toggle(original))
                .unwrap();
            study
        };
        // The plot, label and points of each drawing.
        type Drawn = Vec<(usize, Option<String>, Vec<(f32, f64)>)>;
        let drawn = |study: &ChartPatterns| -> Drawn {
            study
                .drawings()
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    (
                        study.drawing_plot(i).unwrap(),
                        d.label.clone(),
                        d.chart_points
                            .iter()
                            .map(|p| (p.bar_idx, p.price))
                            .collect(),
                    )
                })
                .collect()
        };
        let target = |price: &str, status: &str| format!("Rectangle\nTarget {price}\n{status}");
        for (label, bars, original, counts, targets) in [
            (
                "both awaiting before bar 46",
                &reached[..46],
                false,
                [2, 0, 2, 3, 6, 0],
                vec![
                    target("117.25", "Awaiting"),
                    target("122.25", "Awaiting"),
                    target("91.50", "Awaiting"),
                ],
            ),
            (
                "awaiting over reached",
                &reached[..],
                false,
                [2, 0, 0, 1, 3, 0],
                vec![target("122.30", "Awaiting")],
            ),
            (
                "reached over indefinable",
                &indefinable[..],
                false,
                [2, 0, 0, 1, 3, 0],
                vec![target("122.30", "Reached")],
            ),
            (
                "both reached",
                &both_reached[..],
                false,
                [4, 0, 0, 2, 6, 0],
                vec![target("117.25", "Reached"), target("122.30", "Reached")],
            ),
            (
                "original calculation",
                &reached[..],
                true,
                [4, 0, 0, 2, 6, 0],
                vec![target("117.25", "Reached"), target("122.30", "Awaiting")],
            ),
        ] {
            let mut study = rectangles(original);
            study.calculate(bars);
            let drawings = drawn(&study);
            let mut actual = [0; 6];
            for (plot, _, _) in &drawings {
                actual[*plot] += 1;
            }
            assert_eq!(actual, counts, "{label}");
            let texts: Vec<_> = drawings
                .into_iter()
                .filter(|(plot, _, _)| *plot == 3)
                .filter_map(|(_, text, _)| text)
                .collect();
            assert_eq!(texts, targets, "{label}");
            assert_eq!(study.formations().len(), 2, "{label}");
        }
        // Bar by bar, then the last bar corrected twice, as a fresh calculation draws.
        let mut live = rectangles(false);
        for k in 1..=reached.len() {
            live.update(&reached[..k], k - 1);
        }
        for bars in [&reached, &indefinable, &both_reached] {
            live.update(bars, 46);
            let mut fresh = rectangles(false);
            fresh.calculate(bars);
            assert_eq!(
                drawn(&live),
                drawn(&fresh),
                "{} {}",
                bars[46].high,
                bars[46].low
            );
        }
        // In a combined study, enabling Each pattern's defaults hides Original calculation and
        // restores overlap preference while keeping the stored setting if turned off again.
        let mut combined_bars = path(&[
            105.0, 110.0, 100.0, 110.5, 100.5, 109.0, 102.0, 109.0, 102.0, 111.0,
        ]);
        combined_bars.push(Bar::new(
            combined_bars[45].time + chrono::TimeDelta::minutes(1),
            111.0,
            118.0,
            111.0,
            112.8,
            1.0,
        ));
        let mut combined = ChartPatterns::all().with_patterns(|label| label == "Rectangle");
        for (id, value) in [
            ("pattern_defaults", InputValue::Toggle(false)),
            ("tolerance", InputValue::Number(1.0)),
            ("original_calculation", InputValue::Toggle(true)),
            ("pattern_defaults", InputValue::Toggle(true)),
        ] {
            combined.set_input(id, value).unwrap();
        }
        combined.calculate(&combined_bars);
        let combined_targets: Vec<_> = drawn(&combined)
            .into_iter()
            .filter(|(plot, _, _)| *plot == 3)
            .filter_map(|(_, text, _)| text)
            .collect();
        assert_eq!(combined_targets, [target("121.00", "Awaiting")]);
        assert_eq!(combined.formations().len(), 2);
        combined
            .set_input("pattern_defaults", InputValue::Toggle(false))
            .unwrap();
        combined.calculate(&combined_bars);
        let shared_targets: Vec<_> = drawn(&combined)
            .into_iter()
            .filter(|(plot, _, _)| *plot == 3)
            .filter_map(|(_, text, _)| text)
            .collect();
        assert_eq!(
            shared_targets,
            [target("116.00", "Reached"), target("122.30", "Awaiting")]
        );
    }

    fn reversal_cases() -> Vec<Case> {
        use FormationKind::*;
        use PatternDirection::*;
        let flat = |a: &[f64]| a.to_vec();
        #[rustfmt::skip]
        let cases = vec![
            ("double top", flat(&DOUBLE_TOP), DoubleTop, Some((Bearish, 18))),
            ("double bottom", mirror(&DOUBLE_TOP), DoubleBottom, Some((Bullish, 18))),
            ("double top with tops a tenth of its height apart", vec![100.0, 120.0, 105.0, 118.5, 60.0], DoubleTop, Some((Bearish, 18))),
            ("double top with tops more than a tenth of its height apart", vec![100.0, 120.0, 105.0, 118.4, 60.0], DoubleTop, None),
            ("double top with unequal tops", vec![100.0, 120.0, 105.0, 115.0, 60.0], DoubleTop, None),
            ("double top over a shallow valley, its tops a quarter of its height apart", vec![100.0, 120.0, 118.0, 119.5, 60.0], DoubleTop, None),
            ("triple top", flat(&TRIPLE_TOP), TripleTop, Some((Bearish, 28))),
            ("triple bottom", mirror(&TRIPLE_TOP), TripleBottom, Some((Bullish, 28))),
            ("triple top with a low third top", vec![100.0, 120.0, 105.0, 119.5, 105.5, 112.0, 60.0], TripleTop, None),
            ("triple top with uneven valleys", vec![100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0], TripleTop, None),
            ("triple bottom with uneven peaks", mirror(&[100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0]), TripleBottom, None),
            ("head and shoulders", flat(&HEAD_AND_SHOULDERS), HeadAndShoulders, Some((Bearish, 28))),
            ("inverse head and shoulders", mirror(&HEAD_AND_SHOULDERS), InverseHeadAndShoulders, Some((Bullish, 28))),
            ("head too low", vec![100.0, 110.0, 100.0, 111.3, 101.0, 111.0, 80.0], HeadAndShoulders, None),
            ("unequal shoulders", vec![100.0, 110.0, 100.0, 125.0, 101.0, 116.0, 80.0], HeadAndShoulders, None),
            ("cup and handle", flat(&CUP), CupAndHandle, Some((Bullish, 33))),
            ("inverted cup and handle", mirror(&CUP), InvertedCupAndHandle, Some((Bearish, 33))),
            ("cup broken along its handle's line", flat(&HANDLED_CUP), CupAndHandle, Some((Bullish, 41))),
            ("inverted cup broken along its handle's line", mirror(&HANDLED_CUP), InvertedCupAndHandle, Some((Bearish, 41))),
            ("cup whose handle line crosses its base with a close below the base", flat(&CROSSED_HANDLE_BELOW_BASE), CupAndHandle, None),
            ("inverted cup whose handle line crosses its base with a close above the base", mirror(&CROSSED_HANDLE_BELOW_BASE), InvertedCupAndHandle, None),
            ("cup whose handle line crosses its base before a break", flat(&CROSSED_HANDLE_ABOVE_BASE), CupAndHandle, None),
            ("inverted cup whose handle line crosses its base before a break", mirror(&CROSSED_HANDLE_ABOVE_BASE), InvertedCupAndHandle, None),
            ("cup whose handle line reaches its base", flat(&REACHED_BASE_HANDLE), CupAndHandle, None),
            ("inverted cup whose handle line reaches its base", mirror(&REACHED_BASE_HANDLE), InvertedCupAndHandle, None),
            ("a handle high above its rim leaves the rim", vec![110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 119.5, 113.0, 130.0], CupAndHandle, Some((Bullish, 43))),
            ("cup with a handle longer than half the cup", vec![110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 117.0, 115.5, 114.0, 130.0], CupAndHandle, Some((Bullish, 43))),
            ("V-shaped cup", V_CUP.to_vec(), CupAndHandle, None),
            ("V-shaped inverted cup", mirror(&V_CUP), InvertedCupAndHandle, None),
            ("cup of 15 bars", NARROW_CUP.to_vec(), CupAndHandle, None),
            ("inverted cup of 15 bars", mirror(&NARROW_CUP), InvertedCupAndHandle, None),
            ("handle too deep", vec![110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 105.0, 130.0], CupAndHandle, None),
            ("unequal rims", vec![110.0, 120.0, 104.0, 100.0, 104.0, 112.0, 108.0, 130.0], CupAndHandle, None),
            ("cup without a break", vec![110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 116.0], CupAndHandle, None),
            ("double top that recovers", vec![100.0, 120.0, 105.0, 119.0, 125.0], DoubleTop, None),
            ("head and shoulders that recovers", vec![100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 125.0], HeadAndShoulders, None),
            ("head and shoulders closing above its right shoulder", vec![100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 105.0, 115.0, 80.0], HeadAndShoulders, None),
            ("inverse head and shoulders closing below its right shoulder", mirror(&[100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 105.0, 115.0, 80.0]), InverseHeadAndShoulders, None),
            ("head and shoulders closing up to its right shoulder", vec![100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 105.0, 110.9, 80.0], HeadAndShoulders, Some((Bearish, 37))),
            ("inverse head and shoulders closing down to its right shoulder", mirror(&[100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 105.0, 110.9, 80.0]), InverseHeadAndShoulders, Some((Bullish, 37))),
            ("double top with no break", vec![100.0, 120.0, 105.0, 119.0, 112.0], DoubleTop, None),
            ("cup with a break back down", vec![110.0, 120.0, 104.0, 100.0, 104.0, 119.0, 114.0, 116.0, 95.0, 130.0], CupAndHandle, None),
        ];
        cases
    }

    /// Each reversal fixture confirms on the hand-computed bar, often later than the first
    /// close beyond the neckline because the last pivot is known only three bars on, or, as a
    /// near miss breaking one rule, does not: unequal tops, a shallow valley, a third top
    /// that is too low, a head too close to its shoulders, shoulders of unequal height, a
    /// handle that gives back more than half the cup, a V-shaped cup and a cup of 15 bars; a
    /// handle longer than half the cup still confirms. Mirrors give the other direction.
    #[test]
    fn reversal_fixtures_confirm_where_the_rules_say() {
        use FormationKind::*;
        use PatternDirection::*;
        for (label, anchors, kind, expected) in reversal_cases() {
            for shift in [0.0, 1000.0, -60.0] {
                let shifted: Vec<f64> = anchors.iter().map(|a| a + shift).collect();
                let formations = found(&mut reversal(), &path(&shifted));
                let got: Vec<_> = formations
                    .iter()
                    .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                    .map(|f| (f.direction.unwrap(), f.confirmed_at.unwrap()))
                    .collect();
                assert_eq!(
                    got,
                    expected.into_iter().collect::<Vec<_>>(),
                    "{label} (shift {shift})"
                );
                for formation in &formations {
                    if formation.boundaries.len() == 2
                        && matches!(formation.kind, CupAndHandle | InvertedCupAndHandle)
                    {
                        let base = formation.anchors[1].1;
                        let handle_end = formation.boundaries[0][1].1;
                        let valid = if formation.kind == CupAndHandle {
                            handle_end > base
                        } else {
                            handle_end < base
                        };
                        assert!(
                            valid,
                            "{label} (shift {shift}): handle boundary {handle_end} crossed base {base}"
                        );
                    }
                }
            }
        }

        // The double top without a break is developing, with only its neckline as boundary,
        // ending on the last bar.
        let formations = found(&mut reversal(), &path(&[100.0, 120.0, 105.0, 119.0, 112.0]));
        let double: Vec<_> = formations.iter().filter(|f| f.kind == DoubleTop).collect();
        assert_eq!(double.len(), 1);
        assert_eq!(double[0].status, FormationStatus::Developing);
        assert_eq!(double[0].direction, Some(Bearish));
        assert_eq!(double[0].anchors, [(5, 120.0), (10, 105.0), (15, 119.0)]);
        assert_eq!(double[0].boundaries, [[(5, 105.0), (20, 105.0)]]);

        // A head and shoulders with a sloping neckline through (10, 100) and (20, 101) breaks
        // it where the line is, 101.7 on bar 27, but is known only on bar 28.
        let formations = found(&mut reversal(), &path(&HEAD_AND_SHOULDERS));
        let shoulders = formations
            .iter()
            .find(|f| f.kind == HeadAndShoulders)
            .unwrap();
        assert_eq!(shoulders.boundaries.len(), 1);
        let [(from, start), (to, end)] = shoulders.boundaries[0];
        assert_eq!((from, to), (10, 28));
        assert!((start - 100.0).abs() < 1e-9 && (end - 101.8).abs() < 1e-9);

        // A cup whose handle forms a lower high draws that trend line first from the right rim
        // to the breakout bar, then its rim from left rim to right rim, keeping its four anchors.
        let formations = found(&mut reversal(), &path(&HANDLED_CUP));
        let cup = formations.iter().find(|f| f.kind == CupAndHandle).unwrap();
        assert_eq!(
            cup.anchors,
            [(5, 120.0), (15, 100.0), (25, 119.0), (30, 114.0)]
        );
        let expected = [[(25, 119.0), (41, 115.8)], [(5, 120.0), (25, 120.0)]];
        assert_eq!(cup.boundaries.len(), expected.len());
        for (actual, expected) in cup.boundaries.iter().zip(expected) {
            for (&(bar, price), (expected_bar, expected_price)) in actual.iter().zip(expected) {
                assert_eq!(bar, expected_bar);
                assert!((price - expected_price).abs() < 1e-9);
            }
        }

        // Once a cup's unbroken handle line reaches or crosses the cup's base, the formation
        // expires: still developing one bar before the crossing, gone on and after it, and
        // unchanged when handle_line is off.
        for (label, anchors, kind, last_developing_bar) in [
            (
                "crossed below base",
                CROSSED_HANDLE_BELOW_BASE.to_vec(),
                CupAndHandle,
                48,
            ),
            (
                "inverted crossed below base",
                mirror(&CROSSED_HANDLE_BELOW_BASE),
                InvertedCupAndHandle,
                48,
            ),
            (
                "crossed above base",
                CROSSED_HANDLE_ABOVE_BASE.to_vec(),
                CupAndHandle,
                48,
            ),
            (
                "inverted crossed above base",
                mirror(&CROSSED_HANDLE_ABOVE_BASE),
                InvertedCupAndHandle,
                48,
            ),
            (
                "reached base",
                REACHED_BASE_HANDLE.to_vec(),
                CupAndHandle,
                49,
            ),
            (
                "inverted reached base",
                mirror(&REACHED_BASE_HANDLE),
                InvertedCupAndHandle,
                49,
            ),
        ] {
            for shift in [0.0, 1000.0, -60.0] {
                let shifted: Vec<f64> = anchors.iter().map(|a| a + shift).collect();
                let bars = path(&shifted);
                let before = found(&mut reversal(), &bars[..=last_developing_bar]);
                let developing: Vec<_> = before.iter().filter(|f| f.kind == kind).collect();
                assert_eq!(
                    developing.len(),
                    1,
                    "{label} before crossing (shift {shift})"
                );
                assert_eq!(
                    developing[0].status,
                    FormationStatus::Developing,
                    "{label} before crossing (shift {shift})"
                );
                assert_eq!(
                    developing[0].boundaries.len(),
                    2,
                    "{label} before crossing (shift {shift})"
                );
                let after = found(&mut reversal(), &bars);
                assert!(
                    after.iter().all(|f| f.kind != kind),
                    "{label} after crossing retains no cup (shift {shift}): {after:?}"
                );
            }
        }
        let mut rim_only = reversal();
        rim_only
            .set_input("handle_line", InputValue::Toggle(false))
            .unwrap();
        let rim_formations = found(&mut rim_only, &path(&CROSSED_HANDLE_ABOVE_BASE));
        let rim_cups: Vec<_> = rim_formations
            .iter()
            .filter(|f| f.kind == CupAndHandle)
            .collect();
        assert_eq!(rim_cups.len(), 1);
        assert_eq!(rim_cups[0].status, FormationStatus::Developing);
        assert_eq!(rim_cups[0].boundaries, [[(5, 120.0), (50, 120.0)]]);

        // With a minimum separation longer than the tops have, the same double top is not one.
        let apart = found(
            &mut ChartPatterns::new(PatternFamily::Reversal).with_geometry(3, 12..=200, 10.0, 2),
            &path(&DOUBLE_TOP),
        );
        assert!(apart.iter().all(|f| f.kind != DoubleTop));

        // A triple's height, from its highest top to its lower valley, 15 for these tops, bounds
        // the spread of its tops and of its valleys by their tolerances of it, a tenth by
        // default, and it fails above the highest top by more than the tops' share, above
        // 121.5. The original calculation takes tops within 3 percent of each other, whatever
        // the valleys, and fails above 120 * 1.03 = 123.6. Mirrors give the triple bottoms. With
        // a fifth of the height the triple fails above 123, also with prices large enough that
        // the height times 20 is no finite number, nor the sum of the tops.
        let uneven = [100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0];
        let lower = [100.0, 120.0, 105.0, 119.5, 105.5, 118.0, 60.0];
        let rise = |to| vec![100.0, 120.0, 105.0, 119.5, 105.5, 119.0, 112.0, to, 60.0];
        let percent = |id, value| (id, InputValue::Number(value));
        let original = || ("original_calculation", InputValue::Toggle(true));
        // A label, the anchors, a factor for every price, the inputs set and the bar the triple
        // confirms on.
        type Row = (
            &'static str,
            Vec<f64>,
            f64,
            Vec<(&'static str, InputValue)>,
            Option<usize>,
        );
        #[rustfmt::skip]
        let rows: [Row; 19] = [
            ("valleys 7 apart, intermediate tolerance 50", uneven.to_vec(), 1.0, vec![percent("intermediate_tolerance", 50.0)], Some(28)),
            ("valleys 7 apart, tops tolerance 100", uneven.to_vec(), 1.0, vec![percent("tops_tolerance", 100.0)], None),
            ("valleys 7 apart, original calculation", uneven.to_vec(), 1.0, vec![original()], Some(28)),
            ("valleys 1.5 apart", vec![100.0, 120.0, 105.0, 119.5, 106.5, 119.0, 60.0], 1.0, vec![], Some(28)),
            ("valleys 1.5001 apart", vec![100.0, 120.0, 105.0, 119.5, 106.5001, 119.0, 60.0], 1.0, vec![], None),
            ("tops 1.5 apart", vec![100.0, 120.0, 105.0, 119.5, 105.5, 118.5, 60.0], 1.0, vec![], Some(28)),
            ("tops 1.5001 apart", vec![100.0, 120.0, 105.0, 119.5, 105.5, 118.4999, 60.0], 1.0, vec![], None),
            ("tops 2 apart", lower.to_vec(), 1.0, vec![], None),
            ("tops 2 apart, tops tolerance 20", lower.to_vec(), 1.0, vec![percent("tops_tolerance", 20.0)], Some(28)),
            ("tops 2 apart, intermediate tolerance 100", lower.to_vec(), 1.0, vec![percent("intermediate_tolerance", 100.0)], None),
            ("tops 2 apart, original calculation", lower.to_vec(), 1.0, vec![original()], Some(28)),
            ("prices scaled by 1e-200", TRIPLE_TOP.to_vec(), 1e-200, vec![], Some(28)),
            ("a rise to 122", rise(122.0), 1.0, vec![], None),
            ("a rise to 121", rise(121.0), 1.0, vec![], Some(37)),
            ("a rise to 122, original calculation", rise(122.0), 1.0, vec![original()], Some(37)),
            ("a rise to 121.5, at the limit", rise(121.5), 1.0, vec![], Some(37)),
            ("a rise to 124, tops tolerance 20", rise(124.0), 1.0, vec![percent("tops_tolerance", 20.0)], None),
            ("a rise to 124, tops tolerance 20, prices times 8e305", rise(124.0), 8e305, vec![percent("tops_tolerance", 20.0)], None),
            ("a rise to 122, tops tolerance 20, prices times 8e305", rise(122.0), 8e305, vec![percent("tops_tolerance", 20.0)], Some(37)),
        ];
        for (label, anchors, factor, inputs, at) in rows {
            for (kind, direction, anchors) in [
                (TripleTop, Bearish, anchors.clone()),
                (TripleBottom, Bullish, mirror(&anchors)),
            ] {
                let mut study = reversal();
                for (id, value) in inputs.clone() {
                    study.set_input(id, value).unwrap();
                }
                let got: Vec<_> = found(&mut study, &scaled(path(&anchors), factor))
                    .iter()
                    .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                    .map(|f| (f.direction.unwrap(), f.confirmed_at.unwrap()))
                    .collect();
                let expected = at.map(|at| (direction, at));
                assert_eq!(
                    got,
                    expected.into_iter().collect::<Vec<_>>(),
                    "{label} {kind:?}"
                );
            }
        }
    }

    /// All scopes preserve family confirmations, independent toggles and template identity;
    /// the wedge's slopes 0.4 and 0.6 put its lower break on bar 26, before the double top.
    #[test]
    fn all_chart_patterns_match_the_families_and_keep_their_toggles() {
        use crate::studies::{ConfiguredStudy, IndicatorFactory, StudyTemplate};
        use FormationKind::*;
        use PatternDirection::*;

        let confirmed = |study: &mut ChartPatterns, bars: &[Bar]| -> Vec<Formation> {
            found(study, bars)
                .into_iter()
                .filter(|f| f.confirmed_at.is_some())
                .collect()
        };
        for (family, cases) in [
            (PatternFamily::Continuation, continuation_cases()),
            (PatternFamily::Reversal, reversal_cases()),
        ] {
            for (label, anchors, _, _) in cases {
                let mut one_family = match family {
                    PatternFamily::Continuation => continuation(),
                    PatternFamily::Reversal => reversal(),
                };
                let mut all = ChartPatterns::all();
                for input in one_family.inputs() {
                    if !input.id.starts_with("patterns[") {
                        all.set_input(&input.id, input.value).unwrap();
                    }
                }
                let bars = path(&anchors);
                let together: Vec<_> = confirmed(&mut all, &bars)
                    .into_iter()
                    .filter(|f| family.kinds().contains(&f.kind))
                    .collect();
                assert_eq!(together, confirmed(&mut one_family, &bars), "{label}");
            }
        }

        const RISING_WEDGE: [f64; 7] = [100.0, 110.0, 102.0, 114.0, 108.0, 113.0, 90.0];
        let bars = path(&RISING_WEDGE);
        let mut all = all_patterns();
        let formations = confirmed(&mut all, &bars);
        let signature = |formations: &[Formation]| -> Vec<_> {
            formations
                .iter()
                .map(|f| (f.kind, f.direction.unwrap(), f.confirmed_at.unwrap()))
                .collect()
        };
        // The later upper line moves 1.5 across bars 10..25, beyond a tenth of the 12.5 height.
        assert_eq!(signature(&formations), [(RisingWedge, Bearish, 26)]);
        assert_eq!(
            formations[0].anchors,
            [(5, 110.0), (10, 102.0), (15, 114.0), (20, 108.0)]
        );
        let expected = [[(5, 110.0), (26, 118.4)], [(5, 99.0), (26, 111.6)]];
        assert_eq!(formations[0].boundaries.len(), expected.len());
        for (actual, expected) in formations[0].boundaries.iter().zip(expected) {
            for (&(bar, price), (expected_bar, expected_price)) in actual.iter().zip(expected) {
                assert_eq!(bar, expected_bar);
                assert!((price - expected_price).abs() < 1e-9);
            }
        }
        assert_eq!(all.plot_text(1, 26).as_deref(), Some("RW"));
        assert_eq!(all.plot_tooltip(1, 26).as_deref(), Some("Rising Wedge"));
        assert_eq!(all.values().value(1, 26), Some(bars[26].high));
        assert_eq!(all.plot_text(1, 28), None);
        assert_eq!(
            signature(&confirmed(
                &mut all_patterns(),
                &path(&mirror(&RISING_WEDGE))
            )),
            [(FallingWedge, Bullish, 26)]
        );
        // A parallel rising channel breaking down is no rising wedge.
        assert!(
            confirmed(
                &mut all_patterns(),
                &path(&[105.0, 110.0, 100.0, 113.0, 103.0, 106.0, 90.0])
            )
            .iter()
            .all(|f| f.kind != RisingWedge)
        );
        // A narrowing flag's four pivots also make a falling wedge, reported only without the flag.
        let narrowing = path(&[105.0, 100.0, 130.0, 122.0, 127.0, 120.0, 135.0]);
        let kinds = |study: &mut ChartPatterns| -> Vec<_> {
            confirmed(study, &narrowing)
                .iter()
                .map(|f| f.kind)
                .collect()
        };
        assert_eq!(kinds(&mut all_patterns()), [BullFlag]);
        assert_eq!(
            kinds(&mut all_patterns().with_patterns(|label| label != "Bull Flag")),
            [FallingWedge]
        );
        for family in PatternFamily::ALL {
            assert!(
                confirmed(&mut ChartPatterns::new(family), &bars)
                    .iter()
                    .all(|f| !matches!(f.kind, RisingWedge | FallingWedge))
            );
        }
        let toggles: Vec<_> = all
            .inputs()
            .into_iter()
            .filter(|input| input.id.starts_with("patterns["))
            .collect();
        assert_eq!(toggles.len(), 18);
        for input in toggles {
            assert_eq!(input.value, InputValue::Toggle(true));
            let mut off = all_patterns();
            off.set_input(&input.id, InputValue::Toggle(false)).unwrap();
            let expected: Vec<_> = formations
                .iter()
                .filter(|f| f.kind.label() != input.label)
                .cloned()
                .collect();
            assert_eq!(confirmed(&mut off, &bars), expected, "{}", input.label);
        }

        all.set_input("patterns[16]", InputValue::Toggle(false))
            .unwrap();
        all.set_input("tolerance", InputValue::Number(20.0))
            .unwrap();
        let all = ConfiguredStudy::new(Box::new(all));
        let mut restored = StudyTemplate::from_study(&all).create().unwrap();
        assert_eq!(restored.name(), "All Chart Patterns");
        assert_eq!(
            StudyTemplate::from_study(restored.as_ref()).inputs,
            StudyTemplate::from_study(&all).inputs
        );
        restored.calculate(&bars);
        assert_eq!(restored.plot_text(1, 26), None);
        assert_eq!(restored.plot_text(1, 28).as_deref(), Some("DT"));

        let factory = IndicatorFactory::new();
        for (name, extra) in [
            (
                "Double Top",
                &[
                    "tolerance",
                    "in_progress",
                    "depth",
                    "trend_height",
                    "second_top",
                    "price_tolerance",
                    "original_calculation",
                    "legacy_drawings",
                    "recent",
                ] as &[&str],
            ),
            (
                "Bull Flag",
                &[
                    "pole",
                    "deviation",
                    "rollback",
                    "in_progress",
                    "original_calculation",
                    "legacy_drawings",
                    "recent",
                ],
            ),
            (
                "Triple Top",
                &[
                    "tolerance",
                    "in_progress",
                    "depth",
                    "tops_tolerance",
                    "intermediate_tolerance",
                    "price_tolerance",
                    "original_calculation",
                    "legacy_drawings",
                    "recent",
                ],
            ),
        ] {
            let single = factory.create(name).unwrap();
            let ids: Vec<_> = single.inputs().into_iter().map(|input| input.id).collect();
            assert_eq!(
                ids[..5],
                [
                    "pattern_filter",
                    "price_targets",
                    "strength",
                    "min_length",
                    "max_length",
                ]
            );
            assert_eq!(ids[5..], *extra, "{name}");
            let single = ConfiguredStudy::new(single);
            let mut restored = StudyTemplate::from_study(&single).create().unwrap();
            assert_eq!(restored.name(), name);
            assert_eq!(
                StudyTemplate::from_study(restored.as_ref()).inputs,
                StudyTemplate::from_study(&single).inputs
            );
            // Pivots of 5 bars on each side know the last anchor 5 bars later.
            let (anchors, line, bar, text): (&[f64], _, _, _) = match name {
                "Double Top" => (&DOUBLE_TOP_TREND, 1, 25, "DT"),
                "Triple Top" => (&TRIPLE_TOP, 1, 30, "TT"),
                _ => (&BULL_FLAG, 0, 30, "BF"),
            };
            restored.calculate(&path(anchors));
            assert_eq!(restored.plot_text(line, bar).as_deref(), Some(text));
        }
    }

    /// Replaying any prefix of the bars finds the confirmed formations the full history
    /// confirmed by then and no others, and updating bar by bar equals a fresh calculation.
    #[test]
    fn prefixes_and_incremental_updates_agree_with_the_full_history() {
        use PatternFamily::Continuation;
        let flat = |at: usize, price| {
            Bar::new(
                Utc.timestamp_opt(at as i64 * 60, 0).unwrap(),
                price,
                price,
                price,
                price,
                1.0,
            )
        };
        let mut double_preview = path(&[110.0, 100.0, 120.0, 105.0, 119.0]);
        double_preview.push(flat(21, 118.0));
        double_preview.push(flat(22, 117.0));
        let make_cont: fn() -> ChartPatterns = || ChartPatterns::new(Continuation);
        let make_rev: fn() -> ChartPatterns = reversal;
        let make_dt: fn() -> ChartPatterns = || ChartPatterns::only(FormationKind::DoubleTop);
        for (make, bars) in [
            (make_cont, path(&BULL_FLAG)),
            (make_cont, path(&[BULL_FLAG.as_slice(), &[160.0]].concat())),
            (make_cont, path(&RECTANGLE)),
            (make_cont, path(&mirror(&ASCENDING))),
            (make_rev, path(&TRIPLE_TOP)),
            (make_rev, path(&HEAD_AND_SHOULDERS)),
            (make_rev, path(&mirror(&CUP))),
            (make_rev, path(&mirror(&HANDLED_CUP))),
            (make_dt, double_preview.clone()),
        ] {
            let full = found(&mut make(), &bars);
            assert!(!full.is_empty());
            let mut live = make();
            for k in 1..=bars.len() {
                let confirmed = |formations: Vec<Formation>| -> Vec<Formation> {
                    formations
                        .into_iter()
                        .filter(|f| f.confirmed_at.is_some())
                        .collect()
                };
                let replay = confirmed(found(&mut make(), &bars[..k]));
                let expected: Vec<_> = confirmed(full.clone())
                    .into_iter()
                    .filter(|f| f.confirmed_at.unwrap() < k)
                    .map(|mut f| {
                        if f.resolved_at.is_some_and(|bar| bar >= k) {
                            f.status = FormationStatus::Awaiting;
                            f.resolved_at = None;
                        }
                        f
                    })
                    .collect();
                assert_eq!(replay, expected, "prefix {k}");
                live.update(&bars[..k], k - 1);
                let fresh = found(&mut make(), &bars[..k]);
                assert_eq!(live.formations(), fresh, "update at {k}");
            }
        }

        // Non-flag formations also preview In Progress with one stand-in point after the last
        // confirmed pivot, suppressed when In Progress is off or Original calculation is on.
        assert_eq!(
            found(&mut make_dt(), &double_preview),
            [Formation {
                kind: FormationKind::DoubleTop,
                status: FormationStatus::InProgress,
                direction: Some(PatternDirection::Bearish),
                anchors: vec![(10, 120.0), (15, 105.0), (20, 119.0)],
                trend_start: Some((5, 100.0)),
                path: vec![(5, 100.0), (10, 120.0), (15, 105.0), (20, 119.0)],
                boundaries: vec![[(10, 105.0), (22, 105.0)]],
                confirmed_at: None,
                target: None,
                resolved_at: None,
            }]
        );
        for (id, value) in [
            ("in_progress", InputValue::Toggle(false)),
            ("original_calculation", InputValue::Toggle(true)),
        ] {
            let mut study = make_dt();
            study.set_input(id, value).unwrap();
            assert_eq!(found(&mut study, &double_preview), [], "{id}");
        }
        // In a combined study, enabling Each pattern's defaults hides Original calculation and
        // stops applying its stored state so In Progress previews still appear.
        let mut combined_preview = ChartPatterns::all();
        for (id, value) in [
            ("pattern_defaults", InputValue::Toggle(false)),
            ("original_calculation", InputValue::Toggle(true)),
            ("pattern_defaults", InputValue::Toggle(true)),
            ("in_progress", InputValue::Toggle(true)),
        ] {
            combined_preview.set_input(id, value).unwrap();
        }
        let double_in_all: Vec<_> = found(&mut combined_preview, &double_preview)
            .into_iter()
            .filter(|f| f.kind == FormationKind::DoubleTop)
            .collect();
        assert_eq!(
            double_in_all,
            [Formation {
                kind: FormationKind::DoubleTop,
                status: FormationStatus::InProgress,
                direction: Some(PatternDirection::Bearish),
                anchors: vec![(10, 120.0), (15, 105.0), (20, 119.0)],
                trend_start: Some((5, 100.0)),
                path: vec![(5, 100.0), (10, 120.0), (15, 105.0), (20, 119.0)],
                boundaries: vec![[(10, 105.0), (22, 105.0)]],
                confirmed_at: None,
                target: None,
                resolved_at: None,
            }]
        );

        // A flag in progress follows the bars after its fourth pivot as they arrive: its last
        // point is the lowest low since then, moves when the last bar does, goes when no low
        // fits a flag, such as 110, 20 of the pole's 30 points back, and gives way to the flag
        // itself once that low is a pivot. A skipped bar moves the bar indices, not the rules.
        // The status and anchors of each bull flag found.
        type Flags = Vec<(FormationStatus, Vec<(usize, f64)>)>;
        let flag = |study: &ChartPatterns| -> Flags {
            study
                .formations()
                .into_iter()
                .filter(|f| f.kind == FormationKind::BullFlag)
                .map(|f| (f.status, f.anchors))
                .collect()
        };
        let pivots = |tip| vec![(5, 100.0), (10, 130.0), (15, 122.0), (20, 127.0), tip];
        let full = path(&BULL_FLAG);
        let mut bars = full[..26].to_vec();
        let mut live = continuation();
        let preview = |tip| Some((FormationStatus::InProgress, pivots(tip)));
        for (last, expected) in [
            (119.0, preview((25, 119.0))),
            (119.5, preview((25, 119.5))),
            (110.0, None),
            (119.0, preview((25, 119.0))),
        ] {
            bars[25] = flat(25, last);
            live.update(&bars, 25);
            assert_eq!(
                flag(&live),
                expected.into_iter().collect::<Vec<_>>(),
                "{last}"
            );
            assert_eq!(
                live.formations(),
                found(&mut continuation(), &bars),
                "{last}"
            );
        }
        live.update(&full[..29], 26);
        assert_eq!(
            flag(&live),
            [(FormationStatus::Awaiting, pivots((25, 119.0)))]
        );
        assert!((0..28).all(|bar| live.plot_text(0, bar).is_none()));
        let mut skipped = vec![flat(0, f64::NAN)];
        skipped.extend(full[..26].iter().cloned());
        let mut study = continuation();
        study.calculate(&skipped);
        let shifted: Vec<_> = pivots((25, 119.0))
            .into_iter()
            .map(|(bar, price)| (bar + 1, price))
            .collect();
        assert_eq!(flag(&study), [(FormationStatus::InProgress, shifted)]);

        // The status and anchors of each formation of a kind found in the first bars.
        let previews = |bars: &[Bar], kind| -> Flags {
            found(&mut continuation(), bars)
                .into_iter()
                .filter(|f| f.kind == kind)
                .map(|f| (f.status, f.anchors))
                .collect()
        };
        // Its fourth point need not be a pivot yet either: with 120.6 on bar 22 and 123 on bar
        // 23, the high on bar 20 is a pivot from bar 23 on, and the flag through the low on bar
        // 22 is in progress a bar before that as well; mirrored, so is the bear pennant.
        for (anchors, kind, tip, next) in [
            (BULL_FLAG.to_vec(), FormationKind::BullFlag, 120.6, 123.0),
            (
                mirror(&BULL_PENNANT),
                FormationKind::BearPennant,
                137.9,
                136.8,
            ),
        ] {
            let mut bars = path(&anchors);
            (bars[22], bars[23]) = (flat(22, tip), flat(23, next));
            let mut points: Vec<_> = (1..5).map(|k| (5 * k, anchors[k])).collect();
            points.push((22, tip));
            for k in [23, 24] {
                assert_eq!(
                    previews(&bars[..k], kind),
                    [(FormationStatus::InProgress, points.clone())],
                    "{kind:?} prefix {k}"
                );
            }
        }

        // A last point near zero lies on its own line: through a low of 1e-16 the lower line
        // ends at that low, which no rounding puts beyond it. Negated, the same for a high.
        for (side, kind) in [
            (1.0, FormationKind::BullFlag),
            (-1.0, FormationKind::BearFlag),
        ] {
            let anchors: Vec<f64> = [-2.0, -3.0, 3.0, 1.0, 2.0, 0.0, 4.0]
                .iter()
                .map(|a| a * side)
                .collect();
            for last in [0.0, 1e-16] {
                let mut bars = path(&anchors)[..26].to_vec();
                bars[25] = flat(25, last * side);
                let mut points: Vec<_> = (1..5).map(|k| (5 * k, anchors[k])).collect();
                points.push((25, last * side));
                assert_eq!(
                    previews(&bars, kind),
                    [(FormationStatus::InProgress, points)],
                    "{kind:?} {last}"
                );
            }
        }
    }

    /// Every formation is outlined through its anchors in order, from the start of a flag's pole
    /// or the pivot before a top or bottom formation, on to the neckline on the breakout bar and
    /// along a curve through a cup's low, in Formation path's style beside its boundaries, and a
    /// flag in progress draws its last leg, to the bar standing in for its last pivot, in In
    /// Progress leg's.
    #[cfg(feature = "drawings")]
    #[test]
    fn formations_draw_a_path_through_their_anchors() {
        let flag = [
            (5, 100.0),
            (10, 130.0),
            (15, 122.0),
            (20, 127.0),
            (25, 119.0),
        ];
        let developing = [(5, 120.0), (10, 105.0), (15, 119.0)];
        let double = [(5, 120.0), (10, 105.0), (15, 119.0), (18, 105.0)];
        let double_trend = [
            (5, 100.0),
            (10, 120.0),
            (15, 105.0),
            (20, 119.0),
            (25, 105.0),
        ];
        let double_bottom = [
            (5, 160.0),
            (10, 140.0),
            (15, 155.0),
            (20, 141.0),
            (23, 155.0),
        ];
        let triple = [
            (5, 100.0),
            (10, 120.0),
            (15, 105.0),
            (20, 119.5),
            (25, 105.5),
            (30, 119.0),
            (33, 105.0),
        ];
        let shoulders = [
            (5, 110.0),
            (10, 100.0),
            (15, 120.0),
            (20, 101.0),
            (25, 111.0),
            (28, 101.8),
        ];
        // Each half a parabola from the low, at offsets (10 j + 4) / 8 of its 10 bars.
        let cup = [
            (5, 120.0),
            (6, 116.2),
            (7, 112.8),
            (9, 107.2),
            (10, 105.0),
            (11, 103.2),
            (12, 101.8),
            (14, 100.2),
            (15, 100.0),
            (16, 100.19),
            (18, 101.71),
            (19, 103.04),
            (20, 104.75),
            (21, 106.84),
            (23, 112.16),
            (24, 115.39),
            (25, 119.0),
            (30, 114.0),
        ];
        let rectangle = [(5, 110.0), (10, 100.0), (15, 110.5), (20, 100.5)];
        let wedge = [(5, 110.0), (10, 102.0), (15, 114.0), (20, 108.0)];
        // A label, the study, its bars, the formation's name, the plot of its boundaries, its
        // price line points and whether its last leg is in progress.
        type Row<'a> = (
            &'static str,
            ChartPatterns,
            Vec<Bar>,
            &'static str,
            usize,
            &'a [(usize, f64)],
            bool,
        );
        let rows: [Row<'_>; 11] = [
            (
                "confirmed flag",
                continuation(),
                path(&BULL_FLAG),
                "Bull Flag",
                0,
                &flag,
                false,
            ),
            (
                "flag in progress",
                continuation(),
                path(&BULL_FLAG)[..26].to_vec(),
                "Bull Flag",
                2,
                &flag,
                true,
            ),
            (
                "double top",
                reversal(),
                path(&DOUBLE_TOP),
                "Double Top",
                1,
                &double,
                false,
            ),
            (
                "double top with trend",
                ChartPatterns::only(FormationKind::DoubleTop),
                path(&DOUBLE_TOP_TREND),
                "Double Top",
                1,
                &double_trend,
                false,
            ),
            (
                "developing double top",
                reversal(),
                path(&[100.0, 120.0, 105.0, 119.0, 112.0]),
                "Double Top",
                2,
                &developing,
                false,
            ),
            (
                "triple top",
                reversal(),
                path(&[110.0, 100.0, 120.0, 105.0, 119.5, 105.5, 119.0, 60.0]),
                "Triple Top",
                1,
                &triple,
                false,
            ),
            (
                "double bottom",
                reversal(),
                path(&mirror(&DOUBLE_TOP_TREND)),
                "Double Bottom",
                0,
                &double_bottom,
                false,
            ),
            (
                "head and shoulders",
                reversal(),
                path(&HEAD_AND_SHOULDERS),
                "Head and Shoulders",
                1,
                &shoulders,
                false,
            ),
            (
                "cup and handle",
                reversal(),
                path(&CUP),
                "Cup and Handle",
                0,
                &cup,
                false,
            ),
            (
                "rectangle",
                continuation(),
                path(&RECTANGLE),
                "Rectangle",
                0,
                &rectangle,
                false,
            ),
            (
                "rising wedge",
                all_patterns(),
                path(&[100.0, 110.0, 102.0, 114.0, 108.0, 113.0, 90.0]),
                "Rising Wedge",
                1,
                &wedge,
                false,
            ),
        ];
        for (label, mut study, bars, name, plot, points, preview) in rows {
            let formations: Vec<_> = found(&mut study, &bars)
                .into_iter()
                .filter(|f| f.kind.label() == name)
                .collect();
            assert_eq!(formations.len(), 1, "{label}");
            let traced = &formations[0].path;
            assert_eq!(traced.len(), points.len(), "{label}: {traced:?}");
            for (&(bar, price), &(want_bar, want)) in traced.iter().zip(points) {
                assert!(
                    bar == want_bar && (price - want).abs() < 1e-9,
                    "{label}: {traced:?}"
                );
            }
            let drawn: Vec<_> = study
                .drawings()
                .iter()
                .enumerate()
                .filter(|(_, drawing)| drawing.label.as_deref() == Some(name))
                .map(|(index, drawing)| {
                    let ends = [&drawing.chart_points[0], &drawing.chart_points[1]];
                    (
                        study.drawing_plot(index).unwrap(),
                        ends.map(|point| (point.bar_idx as usize, point.price)),
                    )
                })
                .collect();
            let legs = traced.len() - 1;
            let expected: Vec<_> = formations[0]
                .boundaries
                .iter()
                .map(|&ends| (plot, ends))
                .chain(traced.windows(2).enumerate().map(|(leg, ends)| {
                    (
                        if preview && leg + 1 == legs { 5 } else { 4 },
                        [ends[0], ends[1]],
                    )
                }))
                .collect();
            assert_eq!(drawn, expected, "{label}");
        }
    }

    /// Each chart pattern study shows only the inputs its detection rule reads, opens with 5-bar
    /// pivots, and combined studies show only their filters, switches and pattern toggles while
    /// Each pattern's defaults is on.
    #[test]
    fn chart_pattern_studies_declare_only_the_inputs_their_rules_read() {
        use crate::studies::IndicatorFactory;
        let factory = IndicatorFactory::new();
        let p = ["pattern_filter", "price_targets"];
        let g = ["strength", "min_length", "max_length"];
        let e = ["original_calculation", "recent"];
        let join = |parts: &[&[&str]]| -> Vec<String> {
            parts
                .iter()
                .flat_map(|part| part.iter().map(|&id| id.to_owned()))
                .collect()
        };
        let toggles =
            |n: usize| -> Vec<String> { (0..n).map(|k| format!("patterns[{k}]")).collect() };
        let combined_shown = |n: usize| -> Vec<String> {
            let mut ids = join(&[&p, &["pattern_defaults", "in_progress", "recent"]]);
            ids.extend(toggles(n));
            ids
        };
        let rows: Vec<(&[&str], Vec<String>)> = vec![
            (
                &["Bull Flag", "Bear Flag", "Bull Pennant", "Bear Pennant"],
                join(&[
                    &p,
                    &g,
                    &["pole", "deviation", "rollback", "in_progress"],
                    &e,
                ]),
            ),
            (
                &[
                    "Rectangle",
                    "Ascending Triangle",
                    "Descending Triangle",
                    "Symmetrical Triangle",
                ],
                join(&[
                    &p,
                    &g,
                    &[
                        "tolerance",
                        "touches",
                        "in_progress",
                        "price_tolerance",
                        "held_boundaries",
                    ],
                    &e,
                ]),
            ),
            (
                &["Double Top", "Double Bottom"],
                join(&[
                    &p,
                    &g,
                    &[
                        "tolerance",
                        "in_progress",
                        "depth",
                        "trend_height",
                        "second_top",
                        "price_tolerance",
                    ],
                    &e,
                ]),
            ),
            (
                &["Triple Top", "Triple Bottom"],
                join(&[
                    &p,
                    &g,
                    &[
                        "in_progress",
                        "depth",
                        "tops_tolerance",
                        "intermediate_tolerance",
                        "price_tolerance",
                    ],
                    &e,
                ]),
            ),
            (
                &["Head and Shoulders", "Inverse Head and Shoulders"],
                join(&[
                    &p,
                    &g,
                    &[
                        "tolerance",
                        "in_progress",
                        "depth",
                        "trend_height",
                        "price_tolerance",
                        "held_boundaries",
                    ],
                    &e,
                ]),
            ),
            (
                &["Cup and Handle", "Inverted Cup and Handle"],
                join(&[
                    &p,
                    &g,
                    &[
                        "tolerance",
                        "in_progress",
                        "depth",
                        "handle",
                        "cup_trend",
                        "price_tolerance",
                        "handle_line",
                    ],
                    &e,
                ]),
            ),
            (&["Continuation Chart Patterns"], combined_shown(8)),
            (&["Reversal Chart Patterns"], combined_shown(8)),
            (&["All Chart Patterns"], combined_shown(18)),
        ];
        for (names, expected) in rows {
            for &name in names {
                let study = factory.create(name).unwrap();
                let inputs = study.inputs();
                let shown: Vec<_> = inputs
                    .iter()
                    .filter(|input| input.is_shown(&inputs))
                    .map(|input| input.id.clone())
                    .collect();
                assert_eq!(shown, expected, "{name}");
                let strength = inputs.iter().find(|input| input.id == "strength").unwrap();
                assert_eq!(strength.value, InputValue::Length(5), "{name} strength");
                assert_eq!(
                    strength.default,
                    InputValue::Length(5),
                    "{name} strength default"
                );
            }
        }
        let bottom = factory.create("Double Bottom").unwrap();
        assert_eq!(
            bottom
                .inputs()
                .iter()
                .find(|input| input.id == "second_top")
                .unwrap()
                .label,
            "Second bottom"
        );
        let mut cup = factory.create("Cup and Handle").unwrap();
        cup.set_input("cup_trend", InputValue::Toggle(true))
            .unwrap();
        let cup_inputs = cup.inputs();
        let cup_shown: Vec<_> = cup_inputs
            .iter()
            .filter(|input| input.is_shown(&cup_inputs))
            .map(|input| input.id.as_str())
            .collect();
        let trend_at = cup_shown.iter().position(|&id| id == "cup_trend").unwrap();
        assert_eq!(cup_shown.get(trend_at + 1), Some(&"cup_rollback"));

        let mut all = factory.create("All Chart Patterns").unwrap();
        all.set_input("pattern_defaults", InputValue::Toggle(false))
            .unwrap();
        let all_inputs = all.inputs();
        let all_shown: Vec<_> = all_inputs
            .iter()
            .filter(|input| input.is_shown(&all_inputs))
            .map(|input| input.id.clone())
            .collect();
        let mut expected_all = join(&[
            &p,
            &["pattern_defaults"],
            &g,
            &[
                "tolerance",
                "touches",
                "pole",
                "deviation",
                "rollback",
                "in_progress",
                "depth",
                "handle",
                "tops_tolerance",
                "intermediate_tolerance",
                "price_tolerance",
                "handle_line",
                "held_boundaries",
            ],
            &e,
        ]);
        expected_all.extend(toggles(18));
        assert_eq!(all_shown, expected_all);
    }

    /// Single non-flag studies default to 5-bar pivots, double tops/bottoms and head and shoulders
    /// enforce Trend height, cups enforce Cup max rollback when enabled, and combined studies
    /// detect each formation with its own study's defaults unless Each pattern's defaults is off.
    #[test]
    fn formations_follow_their_own_trend_rollback_and_pivot_rules() {
        use FormationKind::*;
        use PatternDirection::*;
        let at_half = [113.0, 112.5, 120.0, 105.0, 119.0, 60.0];
        let below_half = [113.0, 112.6, 120.0, 105.0, 119.0, 60.0];
        let mut short_shoulders = SHOULDERS_TREND;
        short_shoulders[1] = 100.5;
        let mut deep_cup = CUP_TREND;
        deep_cup[1] = 81.0;
        type Row = (
            &'static str,
            ChartPatterns,
            Vec<f64>,
            Vec<(&'static str, InputValue)>,
            FormationKind,
            Vec<(PatternDirection, usize)>,
        );
        let rows: Vec<Row> = vec![
            (
                "double top after a trend",
                ChartPatterns::only(DoubleTop),
                DOUBLE_TOP_TREND.to_vec(),
                vec![],
                DoubleTop,
                vec![(Bearish, 25)],
            ),
            (
                "trend at half the height",
                ChartPatterns::only(DoubleTop),
                at_half.to_vec(),
                vec![],
                DoubleTop,
                vec![(Bearish, 25)],
            ),
            (
                "trend below half",
                ChartPatterns::only(DoubleTop),
                below_half.to_vec(),
                vec![],
                DoubleTop,
                vec![],
            ),
            (
                "no trend before",
                ChartPatterns::only(DoubleTop),
                DOUBLE_TOP.to_vec(),
                vec![],
                DoubleTop,
                vec![],
            ),
            (
                "5-bar pivots, no trend rule",
                ChartPatterns::only(DoubleTop),
                DOUBLE_TOP.to_vec(),
                vec![("trend_height", InputValue::Number(0.0))],
                DoubleTop,
                vec![(Bearish, 20)],
            ),
            (
                "double top, original calculation",
                ChartPatterns::only(DoubleTop),
                DOUBLE_TOP.to_vec(),
                vec![("original_calculation", InputValue::Toggle(true))],
                DoubleTop,
                vec![(Bearish, 20)],
            ),
            (
                "double bottom at half",
                ChartPatterns::only(DoubleBottom),
                mirror(&at_half),
                vec![],
                DoubleBottom,
                vec![(Bullish, 25)],
            ),
            (
                "double bottom below half",
                ChartPatterns::only(DoubleBottom),
                mirror(&below_half),
                vec![],
                DoubleBottom,
                vec![],
            ),
            (
                "shoulders after a trend",
                ChartPatterns::only(HeadAndShoulders),
                SHOULDERS_TREND.to_vec(),
                vec![],
                HeadAndShoulders,
                vec![(Bearish, 35)],
            ),
            (
                "shoulders, short trend",
                ChartPatterns::only(HeadAndShoulders),
                short_shoulders.to_vec(),
                vec![],
                HeadAndShoulders,
                vec![],
            ),
            (
                "inverse shoulders",
                ChartPatterns::only(InverseHeadAndShoulders),
                mirror(&SHOULDERS_TREND),
                vec![],
                InverseHeadAndShoulders,
                vec![(Bullish, 35)],
            ),
            (
                "shoulders, original calculation",
                ChartPatterns::only(HeadAndShoulders),
                HEAD_AND_SHOULDERS.to_vec(),
                vec![("original_calculation", InputValue::Toggle(true))],
                HeadAndShoulders,
                vec![(Bearish, 30)],
            ),
            (
                "cup, check off",
                ChartPatterns::only(CupAndHandle),
                CUP_TREND.to_vec(),
                vec![],
                CupAndHandle,
                vec![(Bullish, 40)],
            ),
            (
                "cup gives back half",
                ChartPatterns::only(CupAndHandle),
                CUP_TREND.to_vec(),
                vec![("cup_trend", InputValue::Toggle(true))],
                CupAndHandle,
                vec![(Bullish, 40)],
            ),
            (
                "cup gives back more",
                ChartPatterns::only(CupAndHandle),
                deep_cup.to_vec(),
                vec![("cup_trend", InputValue::Toggle(true))],
                CupAndHandle,
                vec![],
            ),
            (
                "cup without a trend",
                ChartPatterns::only(CupAndHandle),
                CUP.to_vec(),
                vec![("cup_trend", InputValue::Toggle(true))],
                CupAndHandle,
                vec![],
            ),
            (
                "cup without a trend, original calculation",
                ChartPatterns::only(CupAndHandle),
                CUP.to_vec(),
                vec![
                    ("cup_trend", InputValue::Toggle(true)),
                    ("original_calculation", InputValue::Toggle(true)),
                ],
                CupAndHandle,
                vec![(Bullish, 35)],
            ),
            (
                "cup gives back more, original calculation",
                ChartPatterns::only(CupAndHandle),
                deep_cup.to_vec(),
                vec![
                    ("cup_trend", InputValue::Toggle(true)),
                    ("original_calculation", InputValue::Toggle(true)),
                ],
                CupAndHandle,
                vec![(Bullish, 40)],
            ),
            (
                "all, own defaults require double top trend",
                ChartPatterns::all(),
                DOUBLE_TOP.to_vec(),
                vec![],
                DoubleTop,
                vec![],
            ),
            (
                "family, own defaults require double top trend",
                ChartPatterns::new(PatternFamily::Reversal),
                DOUBLE_TOP.to_vec(),
                vec![],
                DoubleTop,
                vec![],
            ),
            (
                "all, shared inputs take no trend rule",
                ChartPatterns::all(),
                DOUBLE_TOP.to_vec(),
                vec![("pattern_defaults", InputValue::Toggle(false))],
                DoubleTop,
                vec![(Bearish, 20)],
            ),
            (
                "all, own defaults with trend",
                ChartPatterns::all(),
                DOUBLE_TOP_TREND.to_vec(),
                vec![],
                DoubleTop,
                vec![(Bearish, 25)],
            ),
            (
                "family, own defaults with trend",
                ChartPatterns::new(PatternFamily::Reversal),
                DOUBLE_TOP_TREND.to_vec(),
                vec![],
                DoubleTop,
                vec![(Bearish, 25)],
            ),
            (
                "all, own defaults ignore stored original calculation",
                ChartPatterns::all(),
                vec![100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0],
                vec![
                    ("pattern_defaults", InputValue::Toggle(false)),
                    ("original_calculation", InputValue::Toggle(true)),
                    ("pattern_defaults", InputValue::Toggle(true)),
                    ("in_progress", InputValue::Toggle(true)),
                ],
                TripleTop,
                vec![],
            ),
            (
                "all, turning pattern defaults back off restores stored original calculation",
                ChartPatterns::all(),
                vec![100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0],
                vec![
                    ("pattern_defaults", InputValue::Toggle(false)),
                    ("original_calculation", InputValue::Toggle(true)),
                    ("pattern_defaults", InputValue::Toggle(true)),
                    ("pattern_defaults", InputValue::Toggle(false)),
                ],
                TripleTop,
                vec![(Bearish, 30)],
            ),
        ];
        for (label, mut study, anchors, inputs, kind, expected) in rows {
            for (id, value) in inputs {
                study.set_input(id, value).unwrap();
            }
            let got: Vec<_> = found(&mut study, &path(&anchors))
                .into_iter()
                .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                .map(|f| (f.direction.unwrap(), f.confirmed_at.unwrap()))
                .collect();
            assert_eq!(got, expected, "{label}");
        }
        let with_trend = found(
            &mut ChartPatterns::only(DoubleTop),
            &path(&DOUBLE_TOP_TREND),
        );
        assert_eq!(with_trend[0].trend_start, Some((5, 100.0)));
        let mut without_trend = ChartPatterns::only(DoubleTop);
        without_trend
            .set_input("trend_height", InputValue::Number(0.0))
            .unwrap();
        assert_eq!(
            found(&mut without_trend, &path(&DOUBLE_TOP))[0].trend_start,
            None
        );
        for (label, kind, anchors, inputs) in [
            (
                "double top, original calculation",
                DoubleTop,
                DOUBLE_TOP.as_slice(),
                vec![],
            ),
            (
                "shoulders, original calculation",
                HeadAndShoulders,
                HEAD_AND_SHOULDERS.as_slice(),
                vec![],
            ),
            (
                "cup without a trend, original calculation",
                CupAndHandle,
                CUP.as_slice(),
                vec![("cup_trend", InputValue::Toggle(true))],
            ),
            (
                "cup gives back more, original calculation",
                CupAndHandle,
                deep_cup.as_slice(),
                vec![("cup_trend", InputValue::Toggle(true))],
            ),
        ] {
            let mut study = ChartPatterns::only(kind);
            for (id, value) in inputs {
                study.set_input(id, value).unwrap();
            }
            study
                .set_input("original_calculation", InputValue::Toggle(true))
                .unwrap();
            let formations = found(&mut study, &path(anchors));
            assert_eq!(formations.len(), 1, "{label}");
            assert_eq!(formations[0].trend_start, None, "{label}");
        }
    }

    /// Formations whose first anchor is older than 600 source bars are dropped together with their
    /// confirmation marks, equally after a full calculation, streaming updates and last-bar rewinds.
    #[test]
    fn formations_older_than_600_bars_drop_with_their_marks() {
        let mut bars = path(&DOUBLE_TOP_TREND);
        while bars.len() < 611 {
            let i = bars.len() as i64;
            bars.push(Bar::new(
                Utc.timestamp_opt(i * 60, 0).unwrap(),
                60.0,
                60.0,
                60.0,
                60.0,
                1.0,
            ));
        }
        let mut at_610 = ChartPatterns::only(FormationKind::DoubleTop);
        at_610.calculate(&bars[..610]);
        assert_eq!(at_610.formations().len(), 1);
        assert_eq!(at_610.values().value(1, 25), Some(60.0));
        assert_eq!(at_610.plot_text(1, 25).as_deref(), Some("DT"));

        let mut at_611 = ChartPatterns::only(FormationKind::DoubleTop);
        at_611.calculate(&bars[..611]);
        assert!(at_611.formations().is_empty());
        assert_eq!(at_611.values().value(1, 25), None);
        assert_eq!(at_611.plot_text(1, 25), None);

        let mut stepped = at_610;
        stepped.update(&bars[..611], 610);
        assert_eq!(stepped.formations(), at_611.formations());
        assert_eq!(
            format!("{:?}", stepped.values()),
            format!("{:?}", at_611.values())
        );
        assert_eq!(stepped.plot_text(1, 25), None);

        let mut live = ChartPatterns::only(FormationKind::DoubleTop);
        live.calculate(&bars[..600]);
        for n in 601..=611 {
            live.update(&bars[..n], n - 1);
        }
        for _ in 0..2 {
            live.update(&bars[..611], 610);
        }
        assert_eq!(live.formations(), at_611.formations());
        assert_eq!(
            format!("{:?}", live.values()),
            format!("{:?}", at_611.values())
        );
        assert_eq!(live.plot_text(1, 25), None);

        let mut unlimited = ChartPatterns::only(FormationKind::DoubleTop);
        unlimited
            .set_input("recent", InputValue::Toggle(false))
            .unwrap();
        unlimited.calculate(&bars[..611]);
        assert_eq!(unlimited.formations().len(), 1);
        assert_eq!(unlimited.values().value(1, 25), Some(60.0));
        assert_eq!(unlimited.plot_text(1, 25).as_deref(), Some("DT"));
    }

    /// Saves from before tolerance and depth measured the formation's height, and cups broke out
    /// on their handle's trend line, restore with the price rule on and the handle line off; fresh
    /// templates restore with the height rule and handle line on.
    #[test]
    fn saves_before_height_measures_keep_the_price_rule_and_the_rim() {
        use crate::studies::StudyTemplate;
        use InputValue::Toggle;

        let value = |study: &dyn Indicator, id: &str| {
            study
                .inputs()
                .into_iter()
                .find(|input| input.id == id)
                .map(|input| input.value)
        };
        let marked = |study: &mut dyn Indicator, bars: &[Bar], line: usize, tag: &str| {
            study.calculate(bars);
            (0..bars.len())
                .filter(|&bar| {
                    study
                        .plot_text(line, bar)
                        .is_some_and(|text| text.lines().any(|entry| entry == tag))
                })
                .collect::<Vec<_>>()
        };

        // Literal save captured on origin/main 67cca2e98 before height-relative tolerances.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Reversal Chart Patterns","inputs":[["pattern_filter",{"Choice":0}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":3.0}],["depth",{"Number":3.0}],["handle",{"Number":50.0}],["tops_tolerance",{"Number":10.0}],["intermediate_tolerance",{"Number":10.0}],["original_calculation",{"Toggle":false}],["patterns[0]",{"Toggle":true}],["patterns[1]",{"Toggle":true}],["patterns[2]",{"Toggle":true}],["patterns[3]",{"Toggle":true}],["patterns[4]",{"Toggle":true}],["patterns[5]",{"Toggle":true}],["patterns[6]",{"Toggle":true}],["patterns[7]",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let mut restored = saved.create().unwrap();
        assert_eq!(
            value(restored.as_ref(), "price_tolerance"),
            Some(Toggle(true))
        );
        assert_eq!(value(restored.as_ref(), "handle_line"), Some(Toggle(false)));
        assert_eq!(
            value(restored.as_ref(), "pattern_defaults"),
            Some(Toggle(false))
        );
        let shifted_double: Vec<f64> = DOUBLE_TOP.iter().map(|a| a + 1000.0).collect();
        let shifted_bars = path(&shifted_double);
        let shifted_trend: Vec<f64> = DOUBLE_TOP_TREND.iter().map(|a| a + 1000.0).collect();
        let shifted_trend_bars = path(&shifted_trend);
        let cup_bars = path(&HANDLED_CUP);
        assert!(marked(restored.as_mut(), &shifted_bars, 1, "DT").is_empty());
        assert!(marked(restored.as_mut(), &shifted_trend_bars, 1, "DT").is_empty());
        assert_eq!(marked(restored.as_mut(), &cup_bars, 0, "CH"), [43]);

        // Enabling Each pattern's defaults ignores the hidden stored price_tolerance and
        // handle_line settings, while turning it back off restores them.
        restored
            .set_input("pattern_defaults", Toggle(true))
            .unwrap();
        assert_eq!(
            marked(restored.as_mut(), &shifted_trend_bars, 1, "DT"),
            [25]
        );
        assert_eq!(marked(restored.as_mut(), &cup_bars, 0, "CH"), [41]);
        restored
            .set_input("pattern_defaults", Toggle(false))
            .unwrap();
        assert!(marked(restored.as_mut(), &shifted_trend_bars, 1, "DT").is_empty());
        assert_eq!(marked(restored.as_mut(), &cup_bars, 0, "CH"), [43]);

        let fresh = StudyTemplate::from_study(&ChartPatterns::new(PatternFamily::Reversal));
        let mut restored_fresh = fresh.create().unwrap();
        assert_eq!(
            value(restored_fresh.as_ref(), "price_tolerance"),
            Some(Toggle(false))
        );
        assert_eq!(
            value(restored_fresh.as_ref(), "handle_line"),
            Some(Toggle(true))
        );
        assert_eq!(
            marked(restored_fresh.as_mut(), &shifted_trend_bars, 1, "DT"),
            [25]
        );
        assert_eq!(marked(restored_fresh.as_mut(), &cup_bars, 0, "CH"), [41]);
    }

    /// A bar of one price at minute `at`.
    fn flat_bar(at: usize, price: f64) -> Bar {
        Bar::new(
            Utc.timestamp_opt(at as i64 * 60, 0).unwrap(),
            price,
            price,
            price,
            price,
            1.0,
        )
    }

    /// A formation whose lines meet before a close breaks them ends there, without a breakout
    /// mark, target or alert, in a full calculation and bar by bar. The Bull Pennant through 100,
    /// 130, 118, 125 and 121 at bars 5 to 25 has lines meeting at bar 26.875, but its last pivot is
    /// known on bar 30, where its upper line lies at 120 under its lower one at 122.5; its mirror,
    /// a symmetrical triangle through 112, 100, 109 and 106 (lines meeting at 21.67) and a rising
    /// wedge through 100, 110, 106 and 111 (meeting at 24), known on bar 25, and their mirrors do
    /// the same. Until its lines meet, a developing pennant is drawn to the last bar.
    #[test]
    fn formations_end_where_their_lines_meet() {
        use FormationKind::*;
        let tail = |anchors: &[f64], close: f64| {
            let mut bars = path(anchors);
            while bars.len() <= 40 {
                bars.push(flat_bar(bars.len(), close));
            }
            bars
        };
        let wedges = || ChartPatterns::all().with_patterns(|label| label.ends_with("Wedge"));
        let only: fn(FormationKind) -> ChartPatterns = ChartPatterns::only;
        let pennant = [105.0, 100.0, 130.0, 118.0, 125.0, 121.0];
        let triangle = [106.0, 112.0, 100.0, 109.0, 106.0];
        let wedge = [104.0, 100.0, 110.0, 106.0, 111.0];
        let rows: Vec<(&str, Vec<Bar>, ChartPatterns)> = vec![
            ("bull pennant", tail(&pennant, 121.2), only(BullPennant)),
            (
                "bear pennant",
                tail(&mirror(&pennant), 138.8),
                only(BearPennant),
            ),
            (
                "symmetrical triangle",
                tail(&triangle, 107.0),
                only(SymmetricalTriangle),
            ),
            (
                "mirrored symmetrical triangle",
                tail(&mirror(&triangle), 153.0),
                only(SymmetricalTriangle),
            ),
            ("rising wedge", tail(&wedge, 110.0), wedges()),
            ("falling wedge", tail(&mirror(&wedge), 150.0), wedges()),
        ];
        for (label, bars, study) in rows {
            let mut full = study.clone();
            let formations = found(&mut full, &bars);
            assert!(
                formations
                    .iter()
                    .all(|f| f.status == FormationStatus::InProgress),
                "{label}: {formations:?}"
            );
            for bar in 0..bars.len() {
                assert_eq!(
                    full.alert_condition(3, bar),
                    Some(false),
                    "{label}: breakout on {bar}"
                );
                assert_eq!(
                    full.plot_text(0, bar),
                    None,
                    "{label}: bullish mark on {bar}"
                );
                assert_eq!(
                    full.plot_text(1, bar),
                    None,
                    "{label}: bearish mark on {bar}"
                );
            }
            super::super::assert_replay_matches_batch(&study, &bars);
        }

        // With 120 for the last low the lines meet at bar 28.57: the pennant known on bar 28
        // develops there, drawn to that bar, and ends on bar 29.
        let mut bars = path(&BULL_PENNANT[..6]);
        for at in 26..30 {
            bars.push(flat_bar(at, 120.8));
        }
        let pennants = |bars: &[Bar]| -> Vec<Formation> {
            found(&mut continuation(), bars)
                .into_iter()
                .filter(|f| f.kind == BullPennant)
                .collect()
        };
        let developing = pennants(&bars[..29]);
        assert_eq!(developing.len(), 1);
        assert_eq!(developing[0].status, FormationStatus::Developing);
        assert!(
            developing[0].boundaries.iter().all(|b| b[1].0 == 28),
            "{developing:?}"
        );
        assert_eq!(pennants(&bars), []);
    }

    /// A rectangle, triangle or wedge one of whose closes from its first pivot to its last lies
    /// beyond a line is not found; a close just inside, under a wick beyond the line, still
    /// confirms. Mirrors give the other direction.
    #[test]
    fn closes_beyond_a_line_before_the_last_pivot_drop_the_formation() {
        use FormationKind::*;
        use PatternDirection::*;
        type Row = (
            &'static str,
            Vec<f64>,
            FormationKind,
            FormationKind,
            Vec<(usize, f64, f64, f64)>,
            Option<usize>,
        );
        let rect_tail = (21, 111.0, 103.4, 103.4);
        let wedge = vec![104.0, 100.0, 110.0, 104.0, 112.0, 95.0];
        #[rustfmt::skip]
        let rows: Vec<Row> = vec![
            ("rectangle", RECTANGLE.to_vec(), Rectangle, Rectangle, vec![(19, 110.6, 109.0, 110.55), rect_tail], None),
            ("rectangle, close inside", RECTANGLE.to_vec(), Rectangle, Rectangle, vec![(19, 110.6, 109.0, 110.45), rect_tail], Some(24)),
            ("ascending triangle", ASCENDING.to_vec(), AscendingTriangle, DescendingTriangle, vec![(11, 102.1, 100.2, 100.2)], None),
            ("ascending triangle, close inside", ASCENDING.to_vec(), AscendingTriangle, DescendingTriangle, vec![(11, 102.1, 100.2, 100.4)], Some(24)),
            ("symmetrical triangle", SYMMETRICAL.to_vec(), SymmetricalTriangle, SymmetricalTriangle, vec![(6, 111.8, 109.6, 111.8)], None),
            ("symmetrical triangle, close inside", SYMMETRICAL.to_vec(), SymmetricalTriangle, SymmetricalTriangle, vec![(6, 111.8, 109.6, 111.6)], Some(23)),
            ("rising wedge", wedge.clone(), RisingWedge, FallingWedge, vec![(16, 105.6, 104.3, 104.3)], None),
            ("rising wedge, close inside", wedge.clone(), RisingWedge, FallingWedge, vec![(16, 105.6, 104.3, 104.5)], Some(23)),
        ];
        for (label, anchors, kind, mirrored, bars, confirmed) in rows {
            for flip in [false, true] {
                let mut fixture = path(&if flip {
                    mirror(&anchors)
                } else {
                    anchors.clone()
                });
                for &(at, high, low, close) in &bars {
                    (fixture[at].high, fixture[at].low, fixture[at].close) = if flip {
                        (260.0 - low, 260.0 - high, 260.0 - close)
                    } else {
                        (high, low, close)
                    };
                }
                let kind = if flip { mirrored } else { kind };
                let mut study = if matches!(kind, RisingWedge | FallingWedge) {
                    all_patterns().with_patterns(|label| label.ends_with("Wedge"))
                } else {
                    continuation()
                };
                let direction = match (kind, flip) {
                    (RisingWedge, _) | (_, true) if kind != FallingWedge => Bearish,
                    _ => Bullish,
                };
                let got: Vec<_> = found(&mut study, &fixture)
                    .iter()
                    .filter(|f| f.kind == kind && f.confirmed_at.is_some())
                    .map(|f| (f.direction.unwrap(), f.confirmed_at.unwrap()))
                    .collect();
                let expected = confirmed.map(|at| (direction, at));
                assert_eq!(
                    got,
                    expected.into_iter().collect::<Vec<_>>(),
                    "{label} (mirrored {flip})"
                );
            }
        }
    }

    /// A rectangle's boundaries are horizontal through its highest high and lowest low: after
    /// highs of 110 and 110.5 it confirms on the first close above 110.5, drawn at one price at
    /// both ends; after lows of 100 and 100.2 a close of 100.1 does not break it.
    #[test]
    fn rectangles_break_beyond_their_outermost_pivots() {
        let with = |anchors: &[f64], closes: &[f64]| {
            let mut bars = path(anchors);
            for &close in closes {
                bars.push(flat_bar(bars.len(), close));
            }
            bars
        };
        let rectangles = |bars: &[Bar]| -> Vec<Formation> {
            found(&mut ChartPatterns::only(FormationKind::Rectangle), bars)
        };
        let up = rectangles(&with(
            &[105.0, 110.0, 100.0, 110.5, 100.5],
            &[105.0, 105.0, 105.0, 105.0, 110.8, 110.9],
        ));
        assert_eq!(up.len(), 1);
        assert_eq!(
            (up[0].direction, up[0].confirmed_at),
            (Some(PatternDirection::Bullish), Some(25))
        );
        assert_eq!(
            up[0].boundaries,
            [[(5, 110.5), (25, 110.5)], [(5, 100.0), (25, 100.0)]]
        );
        let down = rectangles(&with(
            &[105.0, 110.0, 100.0, 110.2, 100.2],
            &[
                105.0, 105.0, 105.0, 105.0, 105.0, 105.0, 105.0, 105.0, 105.0, 100.1,
            ],
        ));
        assert_eq!(down.len(), 1);
        assert_eq!(
            (down[0].status, down[0].confirmed_at),
            (FormationStatus::Developing, None)
        );
    }

    /// Studies saved before closes had to stay inside the boundaries restore with that rule off
    /// and confirm where they did; fresh templates keep it on.
    #[test]
    fn saves_before_held_boundaries_keep_their_breakouts() {
        use crate::studies::StudyTemplate;
        use FormationKind::*;
        let mut sym = path(&SYMMETRICAL);
        (sym[6].high, sym[6].low, sym[6].close) = (111.8, 109.6, 111.8);
        let shoulders = path(&[100.0, 110.0, 100.0, 120.0, 101.0, 111.0, 105.0, 115.0, 80.0]);
        let mut rect = path(&[105.0, 110.0, 100.0, 110.2, 100.2]);
        while rect.len() < 30 {
            rect.push(flat_bar(rect.len(), 105.0));
        }
        rect.push(flat_bar(30, 100.1));
        for (kind, bars, line, before, tag) in [
            (SymmetricalTriangle, sym, 0, vec![23], "STR"),
            (HeadAndShoulders, shoulders, 1, vec![37], "HS"),
            (Rectangle, rect, 1, vec![30], "REC"),
        ] {
            let mut study = ChartPatterns::only(kind);
            if kind != Rectangle {
                study.set_input("strength", InputValue::Length(3)).unwrap();
            }
            if kind == HeadAndShoulders {
                study
                    .set_input("trend_height", InputValue::Number(0.0))
                    .unwrap();
            }
            let fresh = StudyTemplate::from_study(&study);
            let mut saved = fresh.clone();
            saved.inputs.retain(|(id, _)| id != "held_boundaries");
            for (template, expected) in [(saved, before), (fresh, vec![])] {
                let mut restored = template.create().unwrap();
                restored.calculate(&bars);
                let marked: Vec<_> = (0..bars.len())
                    .filter(|&bar| {
                        restored
                            .plot_text(line, bar)
                            .is_some_and(|text| text.lines().any(|entry| entry == tag))
                    })
                    .collect();
                assert_eq!(marked, expected, "{kind:?}");
            }
        }
    }

    /// Studies saved before the outer path legs, early pennant targets, hidden marks and New
    /// pattern on first drawing restore drawing and alerting as they did: a double top's path joins
    /// its anchors only, a pennant draws no target before its breakout, and a Bull Flag shown with
    /// Patterns Only awaiting keeps its mark once it reached its target and raises New pattern
    /// when it is found, not while it is in progress.
    #[test]
    fn saves_before_the_outer_legs_keep_their_drawings_and_alerts() {
        use crate::studies::StudyTemplate;
        // Saves captured on origin/main 14d943a31: each study's inputs, with the settings every
        // chart pattern study saved there.
        let settings = r#"{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]}"#;
        let restore = |name: &str, inputs: &str| {
            let saved: StudyTemplate = serde_json::from_str(&format!(
                r#"{{"name":"{name}","inputs":{inputs},"settings":{settings},"visible":true,"scale":"Main"}}"#
            ))
            .unwrap();
            saved.create().unwrap()
        };
        let new_pattern = |study: &dyn Indicator, bars: &[Bar]| -> Vec<usize> {
            (0..bars.len())
                .filter(|&bar| study.alert_condition(0, bar) == Some(true))
                .collect()
        };

        // Three-bar pivots without a trend rule: the path skips the pivot before and the leg to
        // the neckline, and the formation is new once its last top is a pivot.
        let mut double = restore(
            "Double Top",
            r#"[["pattern_filter",{"Choice":0}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":10.0}],["in_progress",{"Toggle":true}],["depth",{"Number":3.0}],["trend_height",{"Number":0.0}],["second_top",{"Choice":0}],["price_tolerance",{"Toggle":false}],["original_calculation",{"Toggle":false}],["recent",{"Toggle":true}]]"#,
        );
        let bars = path(&DOUBLE_TOP_TREND);
        double.calculate(&bars);
        #[cfg(feature = "drawings")]
        {
            let legs: Vec<Vec<_>> = (0..double.drawings().len())
                .filter(|&i| double.drawing_plot(i) == Some(4))
                .map(|i| {
                    let points = &double.drawings()[i].chart_points;
                    points.iter().map(|p| (p.bar_idx, p.price)).collect()
                })
                .collect();
            assert_eq!(
                legs,
                [
                    [(10.0, 120.0), (15.0, 105.0)],
                    [(15.0, 105.0), (20.0, 119.0)]
                ]
            );
        }
        assert_eq!(new_pattern(double.as_ref(), &bars), [23]);

        let mut pennant = restore(
            "Bull Pennant",
            r#"[["pattern_filter",{"Choice":0}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":8}],["max_length",{"Length":600}],["pole",{"Number":5.0}],["deviation",{"Number":10.0}],["rollback",{"Number":50.0}],["in_progress",{"Toggle":true}],["original_calculation",{"Toggle":false}],["recent",{"Toggle":true}]]"#,
        );
        pennant.calculate(&path(&[105.0, 100.0, 130.0, 116.0, 126.0, 119.0, 122.0]));
        #[cfg(feature = "drawings")]
        {
            let plots: Vec<_> = (0..pennant.drawings().len())
                .filter_map(|i| pennant.drawing_plot(i))
                .collect();
            assert!(plots.contains(&2) && !plots.contains(&3), "{plots:?}");
        }

        let mut flag = restore(
            "Bull Flag",
            r#"[["pattern_filter",{"Choice":2}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":8}],["max_length",{"Length":600}],["pole",{"Number":5.0}],["deviation",{"Number":10.0}],["rollback",{"Number":50.0}],["in_progress",{"Toggle":true}],["original_calculation",{"Toggle":false}],["recent",{"Toggle":true}]]"#,
        );
        let bars = path(&[BULL_FLAG.as_slice(), &[160.0]].concat());
        flag.calculate(&bars);
        assert_eq!(flag.plot_text(0, 28).as_deref(), Some("BF"));
        assert_eq!(flag.plot_tooltip(0, 28).as_deref(), Some("Bull Flag"));
        assert_eq!(new_pattern(flag.as_ref(), &bars), [28]);
    }
}
