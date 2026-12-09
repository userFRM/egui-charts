//! Rising and falling wedges.
//!
//! Detects two converging trendlines through confirmed swing pivots, and confirms the wedge when
//! the close leaves it on the side the pattern points to.
//!
//! # Rule
//!
//! Swing pivots are confirmed `right` bars after their bar and alternate between highs and lows
//! (see [`PivotPointsHighLow`](super::PivotPointsHighLow)). Whenever the swings change, the latest
//! `touches` pivot highs and `touches` pivot lows form a candidate when:
//!
//! ```text
//! Rising:   highs rise, lows rise, both lines slope up, the lower line more steeply
//! Falling:  highs fall, lows fall, both lines slope down, the upper line more steeply
//! Both:     width at the last anchor <= width at the first anchor * (100 - convergence) / 100
//!           and the anchors span at most max_bars bars
//! ```
//!
//! The upper line joins the first and last pivot high and the lower line the first and last pivot
//! low; every pivot between them must keep the direction, which is how touches are counted. A
//! candidate is developing: its lines are output on every bar from the bar it is found until it
//! is confirmed, replaced or ends. The wedge is confirmed on the first bar that closes below the
//! lower line of a rising wedge or above the upper line of a falling one. It ends without
//! confirmation when the close leaves it on the other side, when its lines meet before a close
//! leaves it, or after `max_bars` bars from the first anchor. A confirmed wedge consumes its
//! pivots, so the next candidate needs new ones. With Require closes inside the boundaries on, the
//! default, a candidate one of whose closes from its first pivot to its last lies beyond either
//! line is not a wedge; studies saved before restore with it off.
//!
//! A wedge that broke out projects a target the wedge's starting width beyond the broken line,
//! below it for a rising wedge and above it for a falling one. From the next bar, a low (high)
//! reaching it settles it as Reached and a high above the wedge's highest pivot (a low below its
//! lowest) as Failed; a bar doing both leaves it Indefinable, and the breakout bar can reach the
//! target but cannot fail it. A close leaving the wedge on the other side before its breakout
//! keeps it as Failed. With Latest 600 bars only on, the default, a wedge is found, listed, drawn
//! and marked only while its first anchor lies among the latest 600 source bars, skipped bars
//! included; the upper and lower line values remain.
//!
//! The outputs are the developing upper and lower lines, on the confirmation bar only the price
//! of the line the close broke, and line 3 Target, which styles the dotted target drawings ending
//! in a Target label: orange while Awaiting, green when Reached, red when Failed and grey when
//! Indefinable, with the price and status on hover. The legend reads the two lines; the breakout
//! value only places its mark, so the legend omits it and the price scale starts without its tag.
//! The table lists the developing wedge and the last `history` confirmed ones with the times of
//! their anchors and confirmation. With `drawings`, their boundaries span the first pivot through
//! the latest usable bar or the breakout, retaining the same confirmed history as the table.
//! Every drawn wedge also draws its price path through its pivots in the Price line style. With
//! In Progress on, the default, a wedge whose last pivot is not yet known is also drawn, the most
//! extreme bar since the pivot before standing in for it (the first of equal ones), while no wedge
//! is developing and no close from that bar on leaves its lines; its last leg uses In Progress leg,
//! dotted. It raises New pattern but never confirms, marks a bar or lists a row.
//! Breakout marks carry the wedge's name. Patterns and Price targets choose the wedges and targets
//! drawn. Turning off Draw wedge and name keeps the post-discovery lines and unnamed marks of
//! older saves. Alerts report New pattern on the bar a wedge is first drawn, in progress or found,
//! and again when its first, second or next-to-last pivot changes, Pattern failed and Target
//! reached when those outcomes are known (an Indefinable one raises neither) and Pattern breakout
//! on the breakout bar; display filters change none of them, and a breakout whose wedge Patterns
//! hides draws no mark or name. Wedges saved before restore with In Progress off, their price path
//! hidden and the hidden `legacy_drawings` input on, which marks and names every breakout whatever
//! Patterns draws and raises New pattern each time a wedge is found. Numerical outputs remain
//! causal in either presentation. Bars with a non-finite high, low or close are skipped. The
//! defaults are 5 bars on each side of a pivot, 2 touches, a convergence of 10 percent, at most
//! 100 bars, 5 confirmed wedges, Patterns and Price targets All, and In Progress, Latest 600 bars
//! only and Require closes inside the boundaries on.

use super::chart_patterns::FormationStatus;
use super::swings::{Swing, Swings};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues, StudyCell, StudyTable};
use chrono::{DateTime, Utc};
use egui::Color32;
use std::collections::VecDeque;

/// A wedge that slopes up and narrows, confirmed by a close below its lower line.
pub type RisingWedge = Wedge<true>;
/// A wedge that slopes down and narrows, confirmed by a close above its upper line.
pub type FallingWedge = Wedge<false>;

/// Source bars a wedge's first anchor lies among, with Latest 600 bars only.
const HISTORY: usize = 600;

/// Which wedges the boundaries and targets are drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PatternFilter {
    All,
    AwaitingAndReached,
    OnlyAwaiting,
    LastAwaiting,
}

impl PatternFilter {
    fn label(&self) -> &'static str {
        match self {
            Self::All => "All",
            Self::AwaitingAndReached => "Awaiting and reached",
            Self::OnlyAwaiting => "Only awaiting",
            Self::LastAwaiting => "Last awaiting",
        }
    }
}

/// Which targets are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriceTargets {
    All,
    OnlyAwaiting,
    AwaitingAndReached,
    None,
}

impl PriceTargets {
    fn label(&self) -> &'static str {
        match self {
            Self::All => "All",
            Self::OnlyAwaiting => "Only awaiting",
            Self::AwaitingAndReached => "Awaiting and reached",
            Self::None => "None",
        }
    }
}

/// What happened on a source bar, for the alert conditions.
#[derive(Clone, Copy, Debug, Default)]
struct Events {
    found: bool,
    failed: bool,
    reached: bool,
    breakout: bool,
}

/// A rising or falling wedge found from confirmed swing pivots.
#[derive(Clone, Debug)]
pub struct Wedge<const RISING: bool> {
    left: usize,
    right: usize,
    touches: usize,
    convergence: usize,
    max_bars: usize,
    history: usize,
    draw_pattern: bool,
    in_progress: bool,
    pattern_filter: PatternFilter,
    price_targets: PriceTargets,
    recent: bool,
    held_boundaries: bool,
    /// Whether marks and New pattern follow wedges saved before: every breakout is marked
    /// whatever Patterns draws, and New pattern is raised each time a wedge is found.
    legacy_drawings: bool,
    events: Vec<Events>,
    values: IndicatorValues,
    stepper: Stepper<State>,
    table: StudyTable,
    colors: [Color32; 6],
    visible: bool,
    #[cfg(feature = "drawings")]
    drawings: Vec<crate::drawings::Drawing>,
    #[cfg(feature = "drawings")]
    drawing_plots: Vec<usize>,
    /// The breakout bars of the drawn wedges, ascending.
    #[cfg(feature = "drawings")]
    drawn_breakouts: Vec<usize>,
    #[cfg(feature = "drawings")]
    precision: Option<usize>,
    #[cfg(feature = "drawings")]
    label_precision: Option<usize>,
}

/// A line through two points, by position among the usable bars.
#[derive(Clone, Copy, Debug)]
struct Line {
    from: (f64, f64),
    to: (f64, f64),
}

impl Line {
    fn at(&self, x: f64) -> f64 {
        self.from.1 + (self.to.1 - self.from.1) * (x - self.from.0) / (self.to.0 - self.from.0)
    }
}

/// The fitted boundaries and the first and last swing that define them.
#[derive(Clone, Debug)]
struct Candidate {
    upper: Line,
    lower: Line,
    first: Swing,
    last: Swing,
    /// Every pivot of the wedge, oldest first, as source index and price.
    anchors: Vec<(usize, f64)>,
}

/// A usable bar after the last pivot, by position among the usable bars and source index.
#[derive(Clone, Copy, Debug)]
struct WedgeBar {
    position: usize,
    index: usize,
    time: DateTime<Utc>,
    high: f64,
    low: f64,
    close: f64,
}

/// The identity New pattern is raised for: the source indices of the first, second and
/// next-to-last pivots, so a wedge whose last point becomes a pivot, or moves while in progress,
/// stays the same wedge.
fn identity(anchors: &[(usize, f64)]) -> [usize; 3] {
    [anchors[0].0, anchors[1].0, anchors[anchors.len() - 2].0]
}

/// A frozen wedge ending at its confirming or failing source bar.
#[derive(Clone, Debug)]
struct Confirmed {
    candidate: Candidate,
    time: DateTime<Utc>,
    level: f64,
    status: FormationStatus,
    target: Option<f64>,
    #[cfg(feature = "drawings")]
    at: usize,
    #[cfg(feature = "drawings")]
    resolved: Option<usize>,
    #[cfg(feature = "drawings")]
    end: (usize, usize), // source index, usable-bar position
}

/// Causal calculation state; source coordinates include skipped bars.
#[derive(Clone, Debug, Default)]
struct State {
    swings: Swings,
    candidate: Option<Candidate>,
    confirmed: VecDeque<Confirmed>,
    #[cfg(feature = "drawings")]
    failed: VecDeque<Confirmed>,
    marks: VecDeque<(usize, usize)>,
    /// The closes of the latest usable bars, the newest last.
    closes: VecDeque<f64>,
    /// The usable bars after the last pivot, oldest first, at most `max_bars + 1`: where a wedge
    /// in progress finds the bar standing in for its next pivot.
    since_pivot: VecDeque<WedgeBar>,
    /// The latest wedges drawn, by [`identity`], for New pattern.
    announced: VecDeque<[usize; 3]>,
    /// The wedge in progress after the last usable bar.
    #[cfg(feature = "drawings")]
    preview: Option<Candidate>,
    #[cfg(feature = "drawings")]
    last_usable: Option<(usize, usize)>,
}

impl State {
    /// Record a drawn wedge and return whether it was not drawn before.
    fn announce(&mut self, identity: [usize; 3]) -> bool {
        if self.announced.contains(&identity) {
            return false;
        }
        self.announced.push_back(identity);
        // Identities only move forward with the pivots, so a few cover every wedge still found.
        if self.announced.len() > 8 {
            self.announced.pop_front();
        }
        true
    }
}

impl<const RISING: bool> Wedge<RISING> {
    /// Pivots with `left` and `right` bars on each side, `touches` pivot highs and lows per
    /// wedge, a narrowing of at least `convergence` percent, at most `max_bars` bars between the
    /// first and last anchor and the last `history` confirmed wedges listed and drawn. Lengths are
    /// raised to at least 1, touches to 2 and at most 10, convergence to at most 100 and history to
    /// at most 100. Numeric breakout values and names remain after boundaries leave that history,
    /// until the 600-bar limit removes the mark. Patterns and Price targets start at All, and In
    /// Progress and Latest 600 bars only on; set them with `set_input`.
    ///
    /// ```
    /// use egui_charts::studies::{FallingWedge, RisingWedge};
    /// let rising = RisingWedge::new(5, 5, 2, 10, 100, 5);
    /// let falling = FallingWedge::new(5, 5, 2, 10, 100, 5);
    /// ```
    pub fn new(
        left: usize,
        right: usize,
        touches: usize,
        convergence: usize,
        max_bars: usize,
        history: usize,
    ) -> Self {
        Self {
            left: left.max(1),
            right: right.max(1),
            touches: touches.clamp(2, 10),
            convergence: convergence.min(100),
            max_bars: max_bars.max(1),
            history: history.clamp(1, 100),
            draw_pattern: true,
            in_progress: true,
            pattern_filter: PatternFilter::All,
            price_targets: PriceTargets::All,
            recent: true,
            held_boundaries: true,
            legacy_drawings: false,
            events: Vec::new(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            table: StudyTable {
                title: if RISING {
                    "Rising Wedge"
                } else {
                    "Falling Wedge"
                }
                .into(),
                columns: ["Wedge", "Anchors", "Confirmed"].map(String::from).to_vec(),
                rows: Vec::new(),
                ..Default::default()
            },
            colors: if RISING {
                [
                    palette::GREEN,
                    palette::GREEN,
                    palette::RED,
                    palette::GRAY,
                    palette::GRAY,
                    palette::GRAY,
                ]
            } else {
                [
                    palette::RED,
                    palette::RED,
                    palette::GREEN,
                    palette::GRAY,
                    palette::GRAY,
                    palette::GRAY,
                ]
            },
            visible: true,
            #[cfg(feature = "drawings")]
            drawings: Vec::new(),
            #[cfg(feature = "drawings")]
            drawing_plots: Vec::new(),
            #[cfg(feature = "drawings")]
            drawn_breakouts: Vec::new(),
            #[cfg(feature = "drawings")]
            precision: None,
            #[cfg(feature = "drawings")]
            label_precision: None,
        }
    }

    /// Whether every close from the candidate's first pivot to its last lies on or between its
    /// lines; `closes` ends at position `newest`.
    fn closes_inside(c: &Candidate, closes: &VecDeque<f64>, newest: usize) -> bool {
        let Some(oldest) = (newest + 1).checked_sub(closes.len()) else {
            return false;
        };
        let (from, to) = (c.first.position, c.last.position);
        from >= oldest
            && to <= newest
            && (from..=to).all(|position| {
                let (x, close) = (position as f64, closes[position - oldest]);
                // A line value that overflows or cannot be evaluated is not crossed.
                let (top, bottom) = (c.upper.at(x), c.lower.at(x));
                !((close > top && top.is_finite()) || (close < bottom && bottom.is_finite()))
            })
    }

    fn fail_level(c: &Candidate) -> f64 {
        if RISING { c.upper.to.1 } else { c.lower.to.1 }
    }

    /// The wedge the latest `touches` pivot highs and lows form, if any.
    fn detect(&self, pivots: &VecDeque<Swing>) -> Option<Candidate> {
        let used = self.touches * 2;
        let pivots = pivots.range(pivots.len().checked_sub(used)?..);
        let rises = |a: f64, b: f64| if RISING { b > a } else { b < a };
        let side = |high: bool| -> Option<Vec<Swing>> {
            let swings: Vec<_> = pivots.clone().filter(|s| s.high == high).copied().collect();
            swings
                .windows(2)
                .all(|pair| rises(pair[0].price, pair[1].price))
                .then_some(swings)
        };
        let (highs, lows) = (side(true)?, side(false)?);
        let line = |swings: &[Swing]| {
            let (a, b) = (swings[0], swings[swings.len() - 1]);
            Line {
                from: (a.position as f64, a.price),
                to: (b.position as f64, b.price),
            }
        };
        let (upper, lower) = (line(&highs), line(&lows));
        let slope = |line: Line| (line.to.1 - line.from.1) / (line.to.0 - line.from.0);
        let (upper_slope, lower_slope) = (slope(upper), slope(lower));
        let converging = if RISING {
            upper_slope > 0.0 && lower_slope > upper_slope
        } else {
            lower_slope < 0.0 && upper_slope < lower_slope
        };
        let first = *pivots.clone().next()?;
        let last = *pivots.clone().last()?;
        let (start, end) = (first.position as f64, last.position as f64);
        let (before, after) = (
            upper.at(start) - lower.at(start),
            upper.at(end) - lower.at(end),
        );
        let narrows = before > 0.0
            && after > 0.0
            && after * 100.0 <= before * (100 - self.convergence) as f64;
        (converging && narrows && last.position - first.position <= self.max_bars).then(|| {
            Candidate {
                upper,
                lower,
                first,
                last,
                anchors: pivots.map(|s| (s.index, s.price)).collect(),
            }
        })
    }

    /// The wedge in progress after the last usable bar: the latest `2 * touches - 1` pivots and,
    /// standing in for the next, the most extreme bar of the other kind since the last pivot (the
    /// first of equal ones), as [`detect`](Self::detect) accepts them, while every close from that
    /// bar on lies on or between its lines (from the first pivot on with Require closes inside the
    /// boundaries), its lines have not met and it spans at most `max_bars` bars.
    fn in_progress_wedge(&self, state: &State, cutoff: usize) -> Option<Candidate> {
        let pivots = &state.swings.pivots;
        let previous = *pivots.back()?;
        let high = !previous.high;
        let reach = |bar: &&WedgeBar| if high { -bar.high } else { bar.low };
        let tip = *state
            .since_pivot
            .iter()
            .min_by(|a, b| reach(a).total_cmp(&reach(b)))?;
        let mut points: VecDeque<Swing> = pivots
            .range(pivots.len().checked_sub(self.touches * 2 - 1)?..)
            .copied()
            .collect();
        points.push_back(Swing {
            position: tip.position,
            index: tip.index,
            time: tip.time,
            price: if high { tip.high } else { tip.low },
            high,
        });
        let candidate = self.detect(&points)?;
        let newest = state.since_pivot.back()?.position;
        let x = newest as f64;
        let (upper, lower) = (candidate.upper.at(x), candidate.lower.at(x));
        // A line value that overflows or cannot be evaluated is not crossed.
        let inside = |bar: &WedgeBar| {
            let x = bar.position as f64;
            let (top, bottom) = (candidate.upper.at(x), candidate.lower.at(x));
            !((bar.close > top && top.is_finite()) || (bar.close < bottom && bottom.is_finite()))
        };
        let open = !(upper.is_finite() && lower.is_finite() && upper <= lower);
        (open
            && (!self.recent || candidate.first.index >= cutoff)
            && newest - candidate.first.position <= self.max_bars
            && (!self.held_boundaries || Self::closes_inside(&candidate, &state.closes, newest))
            && state
                .since_pivot
                .iter()
                .filter(|bar| bar.position >= tip.position)
                .all(inside))
        .then_some(candidate)
    }

    #[cfg(feature = "drawings")]
    fn rebuild_drawings(&mut self, data: &[Bar]) {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType, LineTextHorizontalAlign};
        use FormationStatus::*;

        self.drawings.clear();
        self.drawing_plots.clear();
        self.drawn_breakouts.clear();
        if !self.draw_pattern {
            return;
        }
        struct Drawn {
            candidate: Candidate,
            end: (usize, usize),
            status: FormationStatus,
            at: usize,
            target: Option<f64>,
            resolved: Option<usize>,
        }
        let state = self.stepper.state();
        let wedges: Vec<Drawn> = state
            .confirmed
            .iter()
            .chain(&state.failed)
            .map(|wedge| Drawn {
                candidate: wedge.candidate.clone(),
                end: wedge.end,
                status: wedge.status,
                at: wedge.at,
                target: wedge.target,
                resolved: wedge.resolved,
            })
            .chain(
                [(&state.candidate, Developing), (&state.preview, InProgress)]
                    .into_iter()
                    .filter_map(|(candidate, status)| {
                        let (candidate, end) = candidate.clone().zip(state.last_usable)?;
                        Some(Drawn {
                            candidate,
                            end,
                            status,
                            at: end.0,
                            target: None,
                            resolved: None,
                        })
                    }),
            )
            .collect();
        let awaiting = |status| matches!(status, Developing | Awaiting | InProgress);
        let last_awaiting = wedges
            .iter()
            .enumerate()
            .filter(|(_, wedge)| awaiting(wedge.status))
            .max_by_key(|(_, wedge)| wedge.candidate.first.index)
            .map(|(i, _)| i);
        for (i, wedge) in wedges.iter().enumerate() {
            let shown = match self.pattern_filter {
                PatternFilter::All => true,
                PatternFilter::AwaitingAndReached => !matches!(wedge.status, Failed | Indefinable),
                PatternFilter::OnlyAwaiting => awaiting(wedge.status),
                PatternFilter::LastAwaiting => last_awaiting == Some(i),
            };
            if !shown {
                continue;
            }
            if wedge.target.is_some() {
                self.drawn_breakouts.push(wedge.at);
            }
            let (candidate, end) = (&wedge.candidate, wedge.end);
            let first = (candidate.first.index, candidate.first.position);
            let mut anchors = vec![first];
            let mut previous = first;
            // Only skipped runs bend a line in source coordinates; usable interiors are collinear.
            for (index, bar) in data.iter().enumerate().take(end.0 + 1).skip(first.0 + 1) {
                if [bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
                    let next = (index, previous.1 + 1);
                    if index > previous.0 + 1 {
                        anchors.extend([previous, next]);
                    }
                    previous = next;
                }
            }
            anchors.push(end);
            anchors.dedup();
            let mut segments = Vec::new();
            for (plot, line) in [candidate.upper, candidate.lower].into_iter().enumerate() {
                let points: Option<Vec<_>> = anchors
                    .iter()
                    .map(|&(index, position)| {
                        let x = index as f32;
                        let price = line.at(position as f64);
                        (x.is_finite() && price.is_finite()).then_some(ChartPoint::new(x, price))
                    })
                    .collect();
                let Some(points) = points else { continue };
                segments.extend(points.windows(2).map(|pair| (pair.to_vec(), plot)));
            }
            // The price path joins the pivots; a wedge in progress dots its leg to the stand-in.
            let legs = candidate.anchors.len() - 1;
            segments.extend(candidate.anchors.windows(2).enumerate().map(|(leg, pair)| {
                let points = pair
                    .iter()
                    .map(|&(index, price)| ChartPoint::new(index as f32, price))
                    .collect();
                let last = wedge.status == InProgress && leg + 1 == legs;
                (points, if last { 5 } else { 4 })
            }));
            for (points, plot) in segments {
                let style = self.plot_style(plot);
                let mut drawing = Drawing::new(self.drawings.len(), DrawingToolType::TrendLine);
                drawing.chart_points = points;
                drawing.completed = true;
                drawing.extend_left = false;
                drawing.extend_right = false;
                drawing.fill_color = None;
                drawing.label = Some(self.name().to_owned());
                drawing.color = style.color.to_srgba_unmultiplied();
                drawing.stroke_width = style.width;
                drawing.line_style = style.pattern;
                self.drawings.push(drawing);
                self.drawing_plots.push(plot);
            }
            let target_shown = match self.price_targets {
                PriceTargets::All => true,
                PriceTargets::OnlyAwaiting => wedge.status == Awaiting,
                PriceTargets::AwaitingAndReached => matches!(wedge.status, Awaiting | Reached),
                PriceTargets::None => false,
            };
            if target_shown && let Some(target) = wedge.target.filter(|t| t.is_finite()) {
                let (status_label, text_color) = match wedge.status {
                    Reached => ("Reached", palette::UP),
                    Failed => ("Failed", palette::DOWN),
                    Indefinable => ("Indefinable", palette::GRAY),
                    _ => ("Awaiting", palette::WARM_ORANGE),
                };
                let style = self.plot_style(3);
                let to = wedge
                    .resolved
                    .or_else(|| state.last_usable.map(|u| u.0))
                    .unwrap_or(wedge.at);
                let price = crate::scales::StudyFormat::Price
                    .format(target, self.label_precision.or(self.precision));
                let mut drawing = Drawing::new(self.drawings.len(), DrawingToolType::TrendLine);
                drawing.chart_points = vec![
                    ChartPoint::new(wedge.at as f32, target),
                    ChartPoint::new(to as f32, target),
                ];
                drawing.completed = true;
                drawing.extend_left = false;
                drawing.extend_right = false;
                drawing.fill_color = None;
                drawing.color = style.color.to_srgba_unmultiplied();
                drawing.stroke_width = style.width;
                drawing.line_style = style.pattern;
                drawing.text = Some("Target".to_owned());
                drawing.text_color = Some(text_color.to_srgba_unmultiplied());
                drawing.line_measurements.text_horizontal_align = LineTextHorizontalAlign::Right;
                drawing.label = Some(format!("{}\nTarget {price}\n{status_label}", self.name()));
                self.drawings.push(drawing);
                self.drawing_plots.push(3);
            }
        }
        self.drawn_breakouts.sort_unstable();
    }

    /// Whether the breakout mark at `bar` is hidden because Patterns hides its wedge.
    fn mark_hidden(&self, bar: usize) -> bool {
        #[cfg(feature = "drawings")]
        {
            self.draw_pattern
                && !self.legacy_drawings
                && self.pattern_filter != PatternFilter::All
                && self.drawn_breakouts.binary_search(&bar).is_err()
        }
        #[cfg(not(feature = "drawings"))]
        {
            let _ = bar;
            false
        }
    }
}

/// Construct with the conventional default parameters.
impl<const RISING: bool> Default for Wedge<RISING> {
    fn default() -> Self {
        Self::new(5, 5, 2, 10, 100, 5)
    }
}

impl<const RISING: bool> Indicator for Wedge<RISING> {
    crate::studies::inputs::study_inputs!(self;
        left: length("Pivot bars left", 1, usize::MAX),
        right: length("Pivot bars right", 1, usize::MAX),
        touches: length("Touches per line", 2, 10),
        convergence: length("Minimum convergence (%)", 0, 100),
        max_bars: length("Maximum bars", 1, usize::MAX),
        history: length("Confirmed wedges listed", 1, 100),
        draw_pattern: toggle("Draw wedge and name"),
        in_progress: toggle("In Progress") if draw_pattern in [1],
        pattern_filter: choice(
            "Patterns",
            [
                PatternFilter::All,
                PatternFilter::AwaitingAndReached,
                PatternFilter::OnlyAwaiting,
                PatternFilter::LastAwaiting,
            ]
        ) if draw_pattern in [1],
        price_targets: choice(
            "Price targets",
            [
                PriceTargets::All,
                PriceTargets::OnlyAwaiting,
                PriceTargets::AwaitingAndReached,
                PriceTargets::None,
            ]
        ) if draw_pattern in [1],
        recent: toggle("Latest 600 bars only"),
        held_boundaries: toggle("Require closes inside the boundaries"),
        // Wedges saved before hidden marks and the current New pattern rule restore with it on.
        legacy_drawings: toggle("Legacy drawings and alerts") if legacy_drawings in Vec::new()
    ; {});

    fn name(&self) -> &str {
        if RISING {
            "Rising Wedge"
        } else {
            "Falling Wedge"
        }
    }

    fn desc(&self) -> &str {
        if RISING {
            "Rising Wedge - Converging upward trendlines through swing pivots, confirmed by a close below the lower line"
        } else {
            "Falling Wedge - Converging downward trendlines through swing pivots, confirmed by a close above the upper line"
        }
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
        self.events.truncate(start);
        let mut events = std::mem::take(&mut self.events);
        let mut aged = Vec::new();
        let capacity = self.touches * 2;
        let mut stepper = std::mem::take(&mut self.stepper);
        let mut values = std::mem::take(&mut self.values);
        stepper.run(data, from, &mut values, |state, bar| {
            let index = state.swings.position + state.swings.skipped;
            let mut event = Events::default();
            let cutoff = (index + 1).saturating_sub(HISTORY);
            if self.recent {
                if state
                    .candidate
                    .as_ref()
                    .is_some_and(|candidate| candidate.first.index < cutoff)
                {
                    state.candidate = None;
                }
                state
                    .confirmed
                    .retain(|wedge| wedge.candidate.first.index >= cutoff);
                #[cfg(feature = "drawings")]
                state
                    .failed
                    .retain(|wedge| wedge.candidate.first.index >= cutoff);
                state.marks.retain(|&(first, at)| {
                    if first >= cutoff {
                        true
                    } else {
                        aged.push(at);
                        false
                    }
                });
            }
            if ![bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
                state.swings.skip();
                events.push(event);
                return IndicatorValue::None;
            }
            for wedge in &mut state.confirmed {
                if wedge.status != FormationStatus::Awaiting {
                    continue;
                }
                let fail = Self::fail_level(&wedge.candidate);
                let reached = wedge.target.is_some_and(|target| {
                    target.is_finite()
                        && if RISING {
                            bar.low <= target
                        } else {
                            bar.high >= target
                        }
                });
                let failed = if RISING {
                    bar.high > fail
                } else {
                    bar.low < fail
                };
                let status = match (reached, failed) {
                    (true, true) => FormationStatus::Indefinable,
                    (true, false) => FormationStatus::Reached,
                    (false, true) => FormationStatus::Failed,
                    (false, false) => continue,
                };
                wedge.status = status;
                #[cfg(feature = "drawings")]
                {
                    wedge.resolved = Some(index);
                }
                event.failed |= status == FormationStatus::Failed;
                event.reached |= status == FormationStatus::Reached;
            }
            let x = state.swings.position as f64;
            #[cfg(feature = "drawings")]
            {
                state.last_usable = Some((index, state.swings.position));
            }
            state.closes.push_back(bar.close);
            if state.closes.len() > self.max_bars.saturating_add(self.right).saturating_add(1) {
                state.closes.pop_front();
            }
            state.since_pivot.push_back(WedgeBar {
                position: state.swings.position,
                index,
                time: bar.time,
                high: bar.high,
                low: bar.low,
                close: bar.close,
            });
            if state.since_pivot.len() > self.max_bars.saturating_add(1) {
                state.since_pivot.pop_front();
            }
            if state.swings.push(bar, self.left, self.right, capacity) {
                let pivot = state.swings.pivots.back().map_or(0, |p| p.position);
                state.since_pivot.retain(|bar| bar.position > pivot);
                let newest = state.swings.position - 1;
                state.candidate = self
                    .detect(&state.swings.pivots)
                    .filter(|candidate| !self.recent || candidate.first.index >= cutoff)
                    .filter(|candidate| {
                        !self.held_boundaries
                            || Self::closes_inside(candidate, &state.closes, newest)
                    });
                if let Some(key) = state.candidate.as_ref().map(|c| identity(&c.anchors)) {
                    // Wedges saved before raise New pattern each time one is found.
                    event.found = self.legacy_drawings || state.announce(key);
                }
            }
            let mut row = [f64::NAN; 6];
            if let Some(candidate) = state.candidate.clone() {
                let (upper, lower) = (candidate.upper.at(x), candidate.lower.at(x));
                let first = candidate.first.position as f64;
                let broke = if RISING {
                    bar.close < lower
                } else {
                    bar.close > upper
                };
                let left_other_side = if RISING {
                    bar.close > upper
                } else {
                    bar.close < lower
                };
                // Lines that have met end the wedge; an overflowing line value meets nothing.
                if upper.is_finite() && lower.is_finite() && upper <= lower {
                    state.candidate = None;
                } else if broke {
                    let level = if RISING { lower } else { upper };
                    let height = candidate.upper.at(first) - candidate.lower.at(first);
                    let target = if RISING {
                        level - height
                    } else {
                        level + height
                    };
                    let reached = target.is_finite()
                        && if RISING {
                            bar.low <= target
                        } else {
                            bar.high >= target
                        };
                    let status = if reached {
                        event.reached = true;
                        FormationStatus::Reached
                    } else {
                        FormationStatus::Awaiting
                    };
                    event.breakout = true;
                    state.confirmed.push_front(Confirmed {
                        candidate: candidate.clone(),
                        time: bar.time,
                        level,
                        status,
                        target: Some(target),
                        #[cfg(feature = "drawings")]
                        at: index,
                        #[cfg(feature = "drawings")]
                        resolved: reached.then_some(index),
                        #[cfg(feature = "drawings")]
                        end: (index, state.swings.position - 1),
                    });
                    state.confirmed.truncate(self.history);
                    if self.recent {
                        state.marks.push_back((candidate.first.index, index));
                    }
                    row[..3].copy_from_slice(&[upper, lower, level]);
                    state.candidate = None;
                    state.swings.pivots.clear();
                } else if x - first > self.max_bars as f64 {
                    state.candidate = None;
                } else if left_other_side {
                    #[cfg(feature = "drawings")]
                    {
                        state.failed.push_front(Confirmed {
                            candidate,
                            time: bar.time,
                            level: if RISING { upper } else { lower },
                            status: FormationStatus::Failed,
                            target: None,
                            at: index,
                            resolved: Some(index),
                            end: (index, state.swings.position - 1),
                        });
                        state.failed.truncate(self.history);
                    }
                    event.failed = true;
                    state.candidate = None;
                } else {
                    row[..2].copy_from_slice(&[upper, lower]);
                }
            }
            #[cfg(feature = "drawings")]
            {
                state.preview = None;
            }
            if self.in_progress
                && self.draw_pattern
                && state.candidate.is_none()
                && let Some(preview) = self.in_progress_wedge(state, cutoff)
            {
                event.found |= !self.legacy_drawings && state.announce(identity(&preview.anchors));
                #[cfg(feature = "drawings")]
                {
                    state.preview = Some(preview);
                }
            }
            events.push(event);
            IndicatorValue::Multiple(row.to_vec())
        });
        for bar in aged {
            values.set_value(2, bar, f64::NAN);
        }
        self.events = events;
        let state = stepper.state();
        let time = |time: DateTime<Utc>| time.format("%Y-%m-%d %H:%M").to_string();
        let anchors =
            |first: &Swing, last: &Swing| format!("{} to {}", time(first.time), time(last.time));
        let text = |text: String| StudyCell::Text(text);
        self.table.rows = state
            .candidate
            .iter()
            .map(|c| {
                vec![
                    text("Developing".into()),
                    text(anchors(&c.first, &c.last)),
                    text("-".into()),
                ]
            })
            .chain(state.confirmed.iter().map(|c| {
                vec![
                    text(format!("Broke {:.2}", c.level)),
                    text(anchors(&c.candidate.first, &c.candidate.last)),
                    text(time(c.time)),
                ]
            }))
            .collect();
        if self.table.rows.is_empty() {
            self.table
                .rows
                .push(["No wedge", "-", "-"].map(|t| text(t.into())).to_vec());
        }
        self.stepper = stepper;
        self.values = values;
        #[cfg(feature = "drawings")]
        self.rebuild_drawings(data);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn table(&self) -> Option<&StudyTable> {
        Some(&self.table)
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

    #[cfg(feature = "drawings")]
    fn drawing_replaces_plot(&self, line: usize) -> bool {
        self.draw_pattern && line < 2
    }

    fn plot_text(&self, line: usize, bar: usize) -> Option<String> {
        (self.draw_pattern
            && line == 2
            && self.values.value(2, bar).is_some()
            && !self.mark_hidden(bar))
        .then(|| self.name().to_owned())
    }

    // A breakout whose wedge Patterns hides keeps its value but draws no mark.
    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        (line == 2 && self.values.value(2, bar).is_some() && self.mark_hidden(bar))
            .then_some(Color32::TRANSPARENT)
    }

    fn plot_tooltip(&self, line: usize, bar: usize) -> Option<String> {
        self.plot_text(line, bar)
    }

    #[cfg(feature = "drawings")]
    fn set_instrument(&mut self, instrument: Option<&crate::model::Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        std::mem::replace(&mut self.precision, precision) != precision
    }

    #[cfg(feature = "drawings")]
    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision;
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: if line < 2 { 2.0 } else { 1.0 },
            pattern: if matches!(line, 3 | 5) {
                crate::model::LineStyle::Dotted
            } else {
                crate::model::LineStyle::Solid
            },
            plot_type: match line {
                // A developing line exists only while its wedge does.
                0 | 1 => crate::studies::PlotType::LineWithBreaks,
                3..=5 => crate::studies::PlotType::Line,
                _ if RISING => crate::studies::PlotType::TriangleDown,
                _ => crate::studies::PlotType::TriangleUp,
            },
            visible: true,
        }
    }

    // Target only styles the target drawings.
    fn plot_holds_values(&self, line: usize) -> bool {
        line < 3
    }

    // A breakout's value only places its mark on the line it broke, which the legend reads.
    fn legend_lines(&self) -> Vec<usize> {
        vec![0, 1]
    }

    fn plot_tagged(&self, line: usize) -> bool {
        line < 2
    }

    fn alert_outputs(&self) -> Vec<(usize, String)> {
        self.line_names().into_iter().enumerate().take(3).collect()
    }

    // Same order as the chart pattern studies, so a condition index means the same there.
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
        let events = self.events.get(bar)?;
        match condition {
            0 => Some(events.found),
            1 => Some(events.failed),
            2 => Some(events.reached),
            3 => Some(events.breakout),
            _ => None,
        }
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (old, new) in self.colors.iter_mut().zip(colors) {
            *old = new;
        }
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

    fn line_names(&self) -> Vec<String> {
        [
            "Upper Line",
            "Lower Line",
            "Confirmed Breakout",
            "Target",
            "Price line",
            "In Progress leg",
        ]
        .map(String::from)
        .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_bars(closes: &[f64]) -> Vec<Bar> {
        super::super::hlc_bars(&closes.iter().map(|&c| (c, c, c)).collect::<Vec<_>>())
    }

    fn lines<const RISING: bool>(wedge: &Wedge<RISING>, bars: &[Bar]) -> [Vec<Option<f64>>; 3] {
        let mut wedge = wedge.clone();
        wedge.calculate(bars);
        [0, 1, 2].map(|line| {
            (0..bars.len())
                .map(|at| wedge.values().value(line, at))
                .collect()
        })
    }

    /// One pivot on each side, two touches, by hand. Pivots: low 10 at bar 1, high 20 at 3, low 14
    /// at 5 and high 23 at 7, confirmed on bar 8. The upper line has slope 3/4 and the lower 1, so
    /// they meet and the width falls from 8.5 at bar 1 to 7 at bar 7. At bar 8 the lines are 23.75
    /// and 17, at bar 9 24.5 and 18. Bar 10 closes at 17.5 under the lower line 19: confirmed.
    /// Negated prices give the falling wedge, confirmed by a close over its upper line.
    #[test]
    fn wedges_follow_the_swing_and_breakout_rules() {
        let rising = [
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
        ];
        let (up, down) = (
            RisingWedge::new(1, 1, 2, 0, 100, 5),
            FallingWedge::new(1, 1, 2, 0, 100, 5),
        );
        let nan = None;
        let bars = flat_bars(&rising);
        assert_eq!(
            lines(&up, &bars),
            [
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(23.75),
                    Some(24.5),
                    Some(25.25)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(17.0),
                    Some(18.0),
                    Some(19.0)
                ]
                .to_vec(),
                [nan, nan, nan, nan, nan, nan, nan, nan, nan, nan, Some(19.0)].to_vec(),
            ]
        );
        let mut wedge = up.clone();
        wedge.calculate(&bars);
        let rows: Vec<_> = wedge
            .table()
            .unwrap()
            .rows
            .iter()
            .map(|row| format!("{row:?}"))
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].contains("Broke 19.00")
                && rows[0].contains("1970-01-02 00:00 to 1970-01-08 00:00")
        );
        assert!(rows[0].contains("1970-01-11 00:00"), "{}", rows[0]);
        super::super::assert_replay_matches_batch(&up, &bars);
        // The second high 19 is under the first 20, so no rising wedge forms; the falling one needs
        // falling lows, and the rising series has none.
        let ambiguous = flat_bars(&[
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 19.0, 18.0, 17.0, 16.0,
        ]);
        assert!(lines(&up, &ambiguous).iter().flatten().all(Option::is_none));
        assert!(lines(&down, &bars).iter().flatten().all(Option::is_none));
        // The mirror image is the falling wedge, its lines swapped and confirmed over the upper.
        let mirrored = flat_bars(&rising.map(|price| -price));
        assert_eq!(
            lines(&down, &mirrored),
            [
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-17.0),
                    Some(-18.0),
                    Some(-19.0)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-23.75),
                    Some(-24.5),
                    Some(-25.25)
                ]
                .to_vec(),
                [
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    nan,
                    Some(-19.0)
                ]
                .to_vec(),
            ]
        );
        // Bar 9 closes at 25 over the upper line 24.5, which ends the wedge unconfirmed. The low 21
        // on bar 8 is confirmed then and forms a wedge whose upper line is the same, so it ends too.
        let invalidated = flat_bars(&[
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
        ]);
        let [upper, _, confirmed] = lines(&up, &invalidated);
        assert_eq!(upper[8], Some(23.75));
        assert!(upper[9..].iter().chain(&confirmed).all(Option::is_none));

        #[cfg(feature = "drawings")]
        for (mut wedge, bars, sign) in [
            (
                Box::new(up.clone()) as Box<dyn Indicator>,
                bars.clone(),
                1.0,
            ),
            (Box::new(down.clone()), mirrored.clone(), -1.0),
        ] {
            // Boundaries and targets only: the wedge in progress and the price path are covered by
            // wedges_settle_targets_and_outcomes.
            wedge
                .set_input("in_progress", crate::studies::InputValue::Toggle(false))
                .unwrap();
            for end in 1..=bars.len() {
                wedge.update(&bars[..end], end - 1);
                if end < 9 {
                    assert!(wedge.drawings().is_empty());
                    continue;
                }
                assert_eq!(
                    bounds(wedge.as_ref()).len(),
                    if end == bars.len() { 3 } else { 2 },
                    "two pivot-spanning boundaries"
                );
                let upper = [
                    (1.0, 18.5),
                    ((end - 1) as f32, 20.0 + 0.75 * (end as f64 - 4.0)),
                ];
                let lower = [(1.0, 10.0), ((end - 1) as f32, end as f64 + 8.0)];
                for (plot, points) in [upper, lower].into_iter().enumerate() {
                    let source = if sign > 0.0 { plot } else { 1 - plot };
                    let drawing = &wedge.drawings()[source];
                    assert_eq!(wedge.drawing_plot(source), Some(source));
                    assert_eq!(drawing.label.as_deref(), Some(wedge.name()));
                    assert_eq!(
                        drawing
                            .chart_points
                            .iter()
                            .map(|p| (p.bar_idx, p.price))
                            .collect::<Vec<_>>(),
                        points.map(|(x, y)| (x, sign * y))
                    );
                }
                if end == bars.len() {
                    assert_eq!(
                        bounds(wedge.as_ref())[2],
                        (Some(3), vec![(10.0, sign * 10.5), (10.0, sign * 10.5)])
                    );
                }
                let mut fresh = wedge.clone();
                fresh.calculate(&bars[..end]);
                assert_eq!(geometry(wedge.as_ref()), geometry(fresh.as_ref()));
            }
            let confirmed = bounds(wedge.as_ref());
            let mut edited = bars.clone();
            edited[10] = Bar::new(
                bars[10].time,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                1.0,
            );
            wedge.update(&edited, 10);
            let replacement = if sign > 0.0 {
                [
                    vec![(3.0, 20.0), (10.0, 25.25)],
                    vec![(3.0, 11.0), (10.0, 21.5)],
                ]
            } else {
                [
                    vec![(3.0, -11.0), (10.0, -21.5)],
                    vec![(3.0, -20.0), (10.0, -25.25)],
                ]
            };
            assert_eq!(
                bounds(wedge.as_ref()),
                replacement
                    .clone()
                    .into_iter()
                    .enumerate()
                    .map(|(i, points)| (Some(i), points))
                    .collect::<Vec<_>>()
            );
            wedge.update(&bars, 10);
            assert_eq!(bounds(wedge.as_ref()), confirmed);

            for invalid in [f64::NAN, f64::INFINITY] {
                let mut closes: Vec<_> = bars.iter().map(|b| b.close).collect();
                closes.insert(4, invalid);
                let gapped = flat_bars(&closes);
                wedge.calculate(&gapped);
                let upper = [(1.0, 18.5), (3.0, 20.0), (5.0, 20.75), (11.0, 25.25)];
                let lower = [(1.0, 10.0), (3.0, 12.0), (5.0, 13.0), (11.0, 19.0)];
                let expected: Vec<_> = (0..2)
                    .flat_map(|plot| {
                        let points = if (plot == 0) == (sign > 0.0) {
                            upper
                        } else {
                            lower
                        };
                        points
                            .windows(2)
                            .map(move |pair| {
                                (
                                    Some(plot),
                                    pair.iter().map(|&(x, y)| (x, sign * y)).collect::<Vec<_>>(),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .chain(std::iter::once((
                        Some(3),
                        vec![(11.0, sign * 10.5), (11.0, sign * 10.5)],
                    )))
                    .collect();
                assert_eq!(bounds(wedge.as_ref()), expected);
                assert_eq!(wedge.values().value(2, 11), Some(sign * 19.0));
                assert!(wedge.drawings().iter().all(|d| d.completed
                    && !d.extend_left
                    && !d.extend_right
                    && d.fill_color.is_none()));
            }
            let mut trailing = bars[..10].to_vec();
            wedge.calculate(&trailing);
            let developing = bounds(wedge.as_ref());
            trailing.push(Bar::whitespace(bars[10].time));
            wedge.update(&trailing, 10);
            assert_eq!(bounds(wedge.as_ref()), developing);
            wedge.calculate(&bars);
            let mut unused_fields = bars.clone();
            for bar in &mut unused_fields {
                bar.open = f64::NAN;
                bar.volume = f64::INFINITY;
            }
            wedge.calculate(&unused_fields);
            assert_eq!(bounds(wedge.as_ref()), confirmed);

            let mut prepended = vec![bars[0].clone(), bars[0].clone()];
            prepended[0].time -= chrono::TimeDelta::days(2);
            prepended[1].time -= chrono::TimeDelta::days(1);
            prepended.extend(bars.clone());
            wedge.set_visible(false);
            wedge.update(&prepended, 0);
            wedge.set_visible(true);
            let shifted: Vec<_> = confirmed
                .iter()
                .map(|(plot, points)| {
                    (
                        *plot,
                        points
                            .iter()
                            .map(|&(x, y)| (x + 2.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(bounds(wedge.as_ref()), shifted);
            assert_eq!(wedge.values().value(2, 12), Some(sign * 19.0));

            let invalidated = flat_bars(
                &[
                    12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
                ]
                .map(|p| sign * p),
            );
            wedge.update(&invalidated, 9);
            assert_eq!(bounds(wedge.as_ref()).len(), 2);
            assert!(
                wedge.values().value(0, 8).is_some(),
                "old causal values remain readable"
            );
            wedge.calculate(&bars);
            wedge.update(&bars[..5], 5);
            assert!(wedge.drawings().is_empty());
            wedge.calculate(&bars);
            wedge.calculate(&[]);
            assert!(wedge.drawings().is_empty());
            assert_eq!(wedge.plot_text(2, 10), None);

            wedge
                .set_input("history", crate::studies::InputValue::Length(1))
                .unwrap();
            let mut repeated = bars.clone();
            repeated.extend(bars.iter().cloned().map(|mut bar| {
                bar.time += chrono::TimeDelta::days(11);
                bar
            }));
            wedge.calculate(&repeated);
            assert_eq!(bounds(wedge.as_ref()).len(), 3);
            let expected: Vec<_> = confirmed
                .iter()
                .map(|(plot, points)| {
                    (
                        *plot,
                        points
                            .iter()
                            .map(|&(x, y)| (x + 11.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(bounds(wedge.as_ref()), expected);
            assert_eq!(wedge.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(wedge.values().value(2, 21), Some(sign * 19.0));
            assert_eq!(wedge.plot_text(2, 10).as_deref(), Some(wedge.name()));
            repeated[21] = Bar::new(
                repeated[21].time,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                sign * 22.0,
                1.0,
            );
            wedge.update(&repeated, 21);
            assert_eq!(bounds(wedge.as_ref()).len(), 5);
            assert_eq!(&bounds(wedge.as_ref())[..2], &confirmed[..2]);
            assert_eq!(
                bounds(wedge.as_ref())[2],
                (Some(3), vec![(10.0, sign * 10.5), (12.0, sign * 10.5)])
            );
            let replacement: Vec<_> = replacement
                .into_iter()
                .enumerate()
                .map(|(plot, points)| {
                    (
                        Some(plot),
                        points
                            .into_iter()
                            .map(|(x, y)| (x + 11.0, y))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            assert_eq!(&bounds(wedge.as_ref())[3..], replacement);
            assert_eq!(wedge.values().value(2, 21), None);
            let mut fresh = wedge.clone();
            fresh.calculate(&repeated);
            assert_eq!(geometry(wedge.as_ref()), geometry(fresh.as_ref()));
            wedge
                .set_input("draw_pattern", crate::studies::InputValue::Toggle(false))
                .unwrap();
            wedge.calculate(&bars);
            assert!(wedge.drawings().is_empty());
            assert_eq!(wedge.values().value(2, 10), Some(sign * 19.0));
        }

        #[cfg(feature = "drawings")]
        {
            let mut wedge = up.clone();
            wedge.calculate(&flat_bars(&rising.map(|price| price - 10.0)));
            assert_eq!(bounds(&wedge).len(), 3);
            assert_eq!(wedge.drawings()[1].chart_points[0].price, 0.0);
            let extreme = flat_bars(&rising[..9].iter().map(|p| p * 6.6e306).collect::<Vec<_>>());
            wedge.calculate(&extreme);
            // The lower interpolation's intermediate product overflows at discovery; the
            // independently finite upper boundary remains usable.
            assert_eq!(bounds(&wedge).len(), 1);
            assert_eq!(wedge.drawing_plot(0), Some(0));
            assert!(
                wedge
                    .drawings()
                    .iter()
                    .flat_map(|d| &d.chart_points)
                    .all(|p| p.bar_idx.is_finite() && p.price.is_finite())
            );
            for closes in [vec![], vec![1.0], vec![1.0; 30]] {
                wedge.calculate(&flat_bars(&closes));
                assert!(wedge.drawings().is_empty());
            }
        }
    }

    #[cfg(feature = "drawings")]
    type Geometry = Vec<(Option<usize>, Vec<(f32, f64)>)>;

    #[cfg(feature = "drawings")]
    fn geometry(study: &dyn Indicator) -> Geometry {
        study
            .drawings()
            .iter()
            .enumerate()
            .map(|(i, drawing)| {
                (
                    study.drawing_plot(i),
                    drawing
                        .chart_points
                        .iter()
                        .map(|p| (p.bar_idx, p.price))
                        .collect(),
                )
            })
            .collect()
    }

    /// The boundaries and target of [`geometry`], without the price path.
    #[cfg(feature = "drawings")]
    fn bounds(study: &dyn Indicator) -> Geometry {
        geometry(study)
            .into_iter()
            .filter(|(plot, _)| plot.is_some_and(|plot| plot < 4))
            .collect()
    }

    #[test]
    fn wedges_open_with_two_touches_and_keep_saved_settings() {
        use crate::studies::{IndicatorFactory, InputValue};
        for study in [
            Box::new(RisingWedge::default()) as Box<dyn Indicator>,
            Box::new(FallingWedge::default()),
        ] {
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(2))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(true))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "pattern_filter" && i.value == InputValue::Choice(0))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "price_targets" && i.value == InputValue::Choice(0))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "recent" && i.value == InputValue::Toggle(true))
            );
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "in_progress" && i.value == InputValue::Toggle(true))
            );
        }
        for name in ["Rising Wedge", "Falling Wedge"] {
            let mut study = IndicatorFactory::default().create(name).unwrap();
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|i| i.id == "touches")
                    .unwrap()
                    .value,
                InputValue::Length(2)
            );
            let path = [12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0];
            let mut closes: Vec<_> = (0..=54)
                .map(|i| {
                    let at = (i / 6).min(8);
                    path[at] + (path[at + 1] - path[at]) * (i - at * 6) as f64 / 6.0
                })
                .collect();
            closes.extend([19.8, 19.6, 19.4, 19.2, 19.0, 17.5]);
            let sign = if name == "Rising Wedge" { 1.0 } else { -1.0 };
            study.calculate(&flat_bars(
                &closes.iter().map(|p| sign * p).collect::<Vec<_>>(),
            ));
            assert!((0..47).all(|i| study.values().value(0, i).is_none()));
            assert_eq!(
                study.values().value(0, 47),
                Some(if sign > 0.0 {
                    23.625
                } else {
                    -(10.0 + 41.0 / 6.0)
                })
            );
            assert_eq!(study.values().value(2, 60), Some(sign * 19.0));
            assert!((0..60).all(|i| study.values().value(2, i).is_none()));
        }
        #[cfg(feature = "drawings")]
        use crate::studies::ConfiguredStudy;
        use crate::studies::StudyTemplate;
        // Literal saves from the preceding releases, including omitted inputs and optional fields.
        for (literal, touches, expected_draw_pattern) in [
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":5}],["right",{"Length":5}],["touches",{"Length":3}],["convergence",{"Length":10}],["max_bars",{"Length":100}],["history",{"Length":5}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                3,
                false,
            ),
            (
                r#"{"name":"Falling Wedge","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.FallingWedge.html","plots":[{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                3,
                false,
            ),
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":1}],["right",{"Length":1}],["touches",{"Length":2}],["convergence",{"Length":0}],["max_bars",{"Length":100}],["history",{"Length":5}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[111,7,90,128],"width":3.0,"pattern":"Dashed","plot_type":"Line","visible":false},{"color":[20,180,230,255],"width":5.0,"pattern":"Dotted","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":6,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                2,
                false,
            ),
            (
                r#"{"name":"Falling Wedge","inputs":[["touches",{"Length":4}]],"settings":{"plots":[{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true}],"precision":null,"hidden_intervals":[]},"visible":true}"#,
                4,
                false,
            ),
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":1}],["right",{"Length":1}],["touches",{"Length":2}],["convergence",{"Length":0}],["max_bars",{"Length":100}],["history",{"Length":5}],["draw_pattern",{"Toggle":true}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[111,7,90,128],"width":3.0,"pattern":"Dashed","plot_type":"Line","visible":false},{"color":[20,180,230,255],"width":5.0,"pattern":"Dotted","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":6,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                2,
                true,
            ),
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":1}],["right",{"Length":1}],["touches",{"Length":2}],["convergence",{"Length":0}],["max_bars",{"Length":100}],["history",{"Length":5}],["draw_pattern",{"Toggle":true}],["pattern_filter",{"Choice":0}],["price_targets",{"Choice":3}],["recent",{"Toggle":false}],["held_boundaries",{"Toggle":false}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2,3],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                2,
                true,
            ),
            // The same save with Patterns Only awaiting.
            (
                r#"{"name":"Rising Wedge","inputs":[["left",{"Length":1}],["right",{"Length":1}],["touches",{"Length":2}],["convergence",{"Length":0}],["max_bars",{"Length":100}],["history",{"Length":5}],["draw_pattern",{"Toggle":true}],["pattern_filter",{"Choice":2}],["price_targets",{"Choice":3}],["recent",{"Toggle":false}],["held_boundaries",{"Toggle":false}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.RisingWedge.html","plots":[{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[2,3],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                2,
                true,
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(literal).unwrap();
            // Pane identities have no saved styles; their omitted inputs migrate independently.
            let mut identity = saved.clone();
            identity.settings.plots.clear();
            let own = IndicatorFactory::default()
                .create(&saved.name)
                .unwrap()
                .inputs();
            let identity = identity.upgraded(&saved.name, &own, true).unwrap();
            assert!(identity.settings.plots.is_empty());
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "draw_pattern"
                        && *value == InputValue::Toggle(expected_draw_pattern))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "touches" && *value == InputValue::Length(touches))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "price_targets" && *value == InputValue::Choice(3))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "recent" && *value == InputValue::Toggle(false))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "held_boundaries"
                        && *value == InputValue::Toggle(false))
            );
            assert!(
                identity
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "in_progress" && *value == InputValue::Toggle(false))
            );

            let alert = crate::model::AlertStudy::new(0, &saved.name, saved.inputs.clone());
            let mut alert_template = saved.clone();
            alert_template.name = alert.name;
            alert_template.inputs = alert.inputs;
            alert_template.settings = IndicatorFactory::default()
                .create(&saved.name)
                .unwrap()
                .settings();
            let alert_study = alert_template.create().unwrap();
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(touches))
            );
            assert!(
                alert_study.inputs().iter().any(|i| i.id == "draw_pattern"
                    && i.value == InputValue::Toggle(expected_draw_pattern))
            );
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "price_targets" && i.value == InputValue::Choice(3))
            );
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "recent" && i.value == InputValue::Toggle(false))
            );
            assert!(
                alert_study
                    .inputs()
                    .iter()
                    .any(|i| i.id == "in_progress" && i.value == InputValue::Toggle(false))
            );
            // A target style follows, and the price path and its leg in progress stay hidden.
            let mut expected_settings = saved.settings.clone();
            for line in expected_settings.plots.len()..6 {
                expected_settings.plots.push(crate::studies::PlotStyle {
                    visible: line < 4,
                    ..RisingWedge::default().plot_style(line)
                });
            }
            for line in 3..6 {
                if !expected_settings.untagged_plots.contains(&line) {
                    expected_settings.untagged_plots.push(line);
                }
            }
            expected_settings.user_edit_enabled = Some(true);
            expected_settings.plot_variants.resize_with(6, Vec::new);
            // The drawings an earlier save showed, its hidden price path aside.
            #[cfg(feature = "drawings")]
            let earlier = |study: &dyn Indicator| {
                let plots = study.settings().plots;
                (0..study.drawings().len())
                    .filter(|&i| {
                        let plot = study.drawing_plot(i).unwrap();
                        assert!(plot < 4 || !plots[plot].visible);
                        plot < 4
                    })
                    .count()
            };
            let restored = vec![saved.create().unwrap()];
            #[cfg(feature = "ui")]
            let restored = {
                let mut restored = restored;
                use crate::widget::Chart;
                let mut chart = Chart::new(crate::model::BarData::new());
                let id = chart.add_indicator(saved.create().unwrap());
                let mut snapshot = chart.snapshot().unwrap();
                snapshot
                    .studies
                    .iter_mut()
                    .find(|s| s.id == id.0)
                    .unwrap()
                    .study = saved.clone();
                chart.restore(&snapshot).unwrap();
                restored.push(
                    chart
                        .indicators()
                        .find(|(_, s)| s.name() == saved.name)
                        .unwrap()
                        .1
                        .clone_box(),
                );
                restored
            };
            #[cfg(feature = "drawings")]
            let restored = {
                let mut restored = restored;
                use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
                use crate::widget::Chart;
                let mut chart =
                    Chart::new(crate::model::BarData::from_bars(flat_bars(&[1.0, 2.0])));
                let mut host = Drawing::new(1, DrawingToolType::TrendLine);
                host.chart_points = vec![ChartPoint::new(0.0, 1.0), ChartPoint::new(1.0, 2.0)];
                host.completed = true;
                chart.drawings_mut().add_drawing(host).unwrap();
                let mut copied = serde_json::to_value(&saved).unwrap();
                copied["overlay"] = serde_json::json!(true);
                copied["scale"] =
                    serde_json::json!(saved.scale.unwrap_or(crate::studies::StudyScale::Main));
                let id = chart
                    .paste_indicator(
                        &format!("egui-charts-study\n{copied}"),
                        &IndicatorFactory::default(),
                    )
                    .unwrap();
                restored.push(chart.indicator_mut(id).unwrap().clone_box());
                assert_eq!(
                    chart.drawings().drawings.len(),
                    1,
                    "derived geometry leaves host drawings alone"
                );
                restored
            };
            for study in restored {
                let mut study = study;
                for _ in 0..2 {
                    let inputs = study.inputs();
                    let touch_input = inputs.iter().find(|i| i.id == "touches").unwrap();
                    assert_eq!(touch_input.value, InputValue::Length(touches));
                    assert_eq!(touch_input.default, InputValue::Length(2));
                    assert!(inputs.iter().any(|i| i.id == "draw_pattern"
                        && i.value == InputValue::Toggle(expected_draw_pattern)));
                    // Patterns restores as saved, All where the save omits it.
                    let patterns = saved
                        .inputs
                        .iter()
                        .find(|(id, _)| id == "pattern_filter")
                        .map_or(InputValue::Choice(0), |(_, value)| value.clone());
                    assert!(
                        inputs
                            .iter()
                            .any(|i| i.id == "pattern_filter" && i.value == patterns)
                    );
                    assert!(
                        inputs
                            .iter()
                            .any(|i| i.id == "price_targets" && i.value == InputValue::Choice(3))
                    );
                    assert!(
                        inputs
                            .iter()
                            .any(|i| i.id == "recent" && i.value == InputValue::Toggle(false))
                    );
                    assert!(
                        inputs
                            .iter()
                            .any(|i| i.id == "in_progress" && i.value == InputValue::Toggle(false))
                    );
                    for (id, value) in &saved.inputs {
                        assert_eq!(&inputs.iter().find(|i| i.id == *id).unwrap().value, value);
                    }
                    assert_eq!(study.settings(), expected_settings);
                    if let Some(scale) = saved.scale {
                        assert_eq!(study.scale(), scale);
                    }
                    let bars = flat_bars(&[
                        12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
                    ]);
                    study.calculate(&bars);
                    if expected_draw_pattern {
                        assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
                        #[cfg(feature = "drawings")]
                        {
                            assert_eq!(earlier(&*study), 2);
                            assert!(study.drawing_replaces_plot(0));
                            assert!(study.drawing_replaces_plot(1));
                        }
                        // A wedge that reached its target on bar 11 keeps its named mark,
                        // whichever wedges Patterns draws.
                        study.calculate(&flat_bars(&[
                            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5, 10.0,
                        ]));
                        assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
                        let mut long_closes = vec![
                            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
                        ];
                        for k in 11..700 {
                            long_closes.push(17.5 - 0.01 * (k - 10) as f64);
                        }
                        study.calculate(&flat_bars(&long_closes));
                        assert_eq!(study.values().value(2, 10), Some(19.0));
                        #[cfg(feature = "drawings")]
                        {
                            assert_eq!(earlier(&*study), 2);
                            assert!(
                                !study
                                    .drawings()
                                    .iter()
                                    .any(|d| d.text.as_deref() == Some("Target"))
                            );
                        }
                        let failed = flat_bars(&[
                            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
                        ]);
                        study.calculate(&failed);
                        // Only Patterns All draws a wedge that failed before its breakout.
                        #[cfg(feature = "drawings")]
                        {
                            let all = patterns == InputValue::Choice(0);
                            assert_eq!(earlier(&*study), if all { 2 } else { 0 });
                            assert!(
                                !study
                                    .drawings()
                                    .iter()
                                    .any(|d| d.text.as_deref() == Some("Target"))
                            );
                        }
                    } else {
                        assert_eq!(study.plot_text(2, 10), None);
                        #[cfg(feature = "drawings")]
                        {
                            assert!(study.drawings().is_empty());
                            assert!(!study.drawing_replaces_plot(0));
                            assert!(!study.drawing_replaces_plot(1));
                        }
                        if touches == 2 {
                            assert_eq!(study.values().value(2, 10), Some(19.0));
                        }
                    }
                    let again = StudyTemplate::from_study(study.as_ref());
                    study = again.create().unwrap();
                }
            }
        }
        for name in ["Rising Wedge", "Falling Wedge"] {
            for draw_pattern in [true, false] {
                for touches in [None, Some(2), Some(3)] {
                    let study = IndicatorFactory::default().create(name).unwrap();
                    let mut saved = StudyTemplate::from_study(study.as_ref());
                    saved
                        .inputs
                        .retain(|(id, _)| id != "touches" && id != "draw_pattern");
                    saved
                        .inputs
                        .push(("draw_pattern".into(), InputValue::Toggle(draw_pattern)));
                    if let Some(touches) = touches {
                        saved
                            .inputs
                            .push(("touches".into(), InputValue::Length(touches)));
                    }
                    saved.settings.plots[0].width = 3.0;
                    saved.settings.plots[1].pattern = crate::model::LineStyle::Dashed;
                    for _ in 0..2 {
                        let study = saved.create().unwrap();
                        assert_eq!(study.settings(), saved.settings);
                        assert!(study.inputs().iter().any(|i| i.id == "draw_pattern"
                            && i.value == InputValue::Toggle(draw_pattern)));
                        assert!(study.inputs().iter().any(|i| i.id == "touches"
                            && i.value == InputValue::Length(touches.unwrap_or(2))));
                        saved = StudyTemplate::from_study(study.as_ref());
                    }
                }
            }
            let mut factory = IndicatorFactory::default();
            if name == "Rising Wedge" {
                factory.register(name, || Box::new(RisingWedge::new(1, 1, 4, 0, 100, 5)));
            } else {
                factory.register(name, || Box::new(FallingWedge::new(1, 1, 4, 0, 100, 5)));
            }
            let mut saved = StudyTemplate::from_study(factory.create(name).unwrap().as_ref());
            saved.inputs.clear();
            let host = saved.create_with(&factory).unwrap();
            assert!(
                host.inputs()
                    .iter()
                    .any(|i| i.id == "touches" && i.value == InputValue::Length(4))
            );
            assert!(
                host.inputs()
                    .iter()
                    .any(|i| i.id == "draw_pattern" && i.value == InputValue::Toggle(true))
            );
        }
        #[cfg(feature = "drawings")]
        {
            use crate::model::{BarClock, Timeframe};
            use crate::studies::StudyData;
            let mut closes = vec![
                12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
            ];
            let bars = flat_bars(&closes);
            let halves: Vec<_> = bars
                .iter()
                .flat_map(|bar| {
                    [0, 12].map(|hours| {
                        let mut half = bar.clone();
                        half.time += chrono::TimeDelta::hours(hours);
                        half
                    })
                })
                .collect();
            closes.insert(4, f64::NAN);
            let gapped = flat_bars(&closes);
            let symbol = ("calculation_symbol", InputValue::Symbol("OTHER".into()));
            let day = (
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Day1)),
            );
            let half_day: Timeframe = "12h".parse().unwrap();
            // What the chart draws of the upper and the lower line, by the chart's own bars.
            type Lines = [Vec<(f32, f64)>; 2];
            type Row<'a> = (
                &'a str,
                (&'a str, InputValue),
                (Timeframe, &'a [Bar]),
                &'a [Bar],
                bool,
                Lines,
                Option<f32>,
            );
            let rows: [Row; 4] = [
                (
                    "a symbol with the chart's bar times",
                    symbol.clone(),
                    (Timeframe::Day1, &bars),
                    &bars,
                    true,
                    [
                        vec![(1.0, 18.5), (10.0, 25.25)],
                        vec![(1.0, 10.0), (10.0, 19.0)],
                    ],
                    Some(10.0),
                ),
                (
                    "a longer interval, on the last chart bar of each of its bars",
                    day.clone(),
                    (half_day, &halves),
                    &bars,
                    false,
                    [
                        vec![(3.0, 18.5), (21.0, 25.25)],
                        vec![(3.0, 10.0), (21.0, 19.0)],
                    ],
                    Some(21.0),
                ),
                (
                    "a longer interval whose last bar, the breakout, has not closed",
                    day,
                    (half_day, &halves),
                    &bars,
                    true,
                    [
                        vec![(3.0, 18.5), (19.0, 24.5)],
                        vec![(3.0, 10.0), (19.0, 18.0)],
                    ],
                    None,
                ),
                (
                    "a gapped symbol whose first pivot lies before the chart",
                    symbol,
                    (Timeframe::Day1, &gapped[2..]),
                    &gapped,
                    true,
                    [
                        vec![(1.0, 20.0), (3.0, 20.75), (9.0, 25.25)],
                        vec![(1.0, 12.0), (3.0, 13.0), (9.0, 19.0)],
                    ],
                    Some(9.0),
                ),
            ];
            for (name, (id, value), (timeframe, chart), history, wait, lines, target_bar) in rows {
                let mut study =
                    ConfiguredStudy::new(Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)));
                study.set_timeframe(timeframe);
                study.set_input(id, value).unwrap();
                study
                    .set_input("wait_for_close", InputValue::Toggle(wait))
                    .unwrap();
                let source = StudyData {
                    request: study.data_requests().remove(0),
                    bars: history,
                    clock: BarClock::new(Timeframe::Day1),
                    instrument: None,
                    timeframe: Timeframe::Day1,
                    chart: None,
                };
                study.update_data(chart, 0, &[source]);
                let expected: Vec<_> = lines
                    .iter()
                    .enumerate()
                    .flat_map(|(plot, line)| line.windows(2).map(move |p| (Some(plot), p.to_vec())))
                    .chain(target_bar.map(|b| (Some(3), vec![(b, 10.5), (b, 10.5)])))
                    .collect();
                for study in [&study, &study.clone()] {
                    let mut drawn = geometry(study);
                    let mut drawings = study.drawings().iter();
                    drawn.retain(|_| drawings.next().unwrap().visible);
                    // The price path is covered by wedges_settle_targets_and_outcomes.
                    drawn.retain(|(plot, _)| plot.is_some_and(|plot| plot < 4));
                    assert_eq!(drawn, expected, "{name}");
                    assert_eq!(
                        [0, 1, 2].map(|line| study.drawing_replaces_plot(line)),
                        [true, true, false],
                        "{name}"
                    );
                }
                study.update_data(chart, 0, &[]);
                assert!(study.drawings().is_empty(), "{name}: no history");
            }
        }
    }

    #[test]
    fn wedges_name_only_their_confirmed_breakouts() {
        for mut study in [
            Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
            Box::new(FallingWedge::new(1, 1, 2, 0, 100, 5)),
        ] {
            let sign = if study.name() == "Rising Wedge" {
                1.0
            } else {
                -1.0
            };
            let mut bars = flat_bars(
                &[
                    12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
                ]
                .map(|p| sign * p),
            );
            study.calculate(&bars);
            assert_eq!(study.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
            assert_eq!(study.plot_tooltip(2, 10).as_deref(), Some(study.name()));
            for (line, bar) in (0..4).flat_map(|line| (0..12).map(move |bar| (line, bar))) {
                if (line, bar) != (2, 10) {
                    assert_eq!(study.plot_text(line, bar), None);
                    assert_eq!(study.plot_tooltip(line, bar), None);
                }
            }
            bars[10].close = sign * 22.0;
            study.update(&bars, 10);
            assert_eq!(study.plot_text(2, 10), None);
            bars[10].close = sign * 17.5;
            study.update(&bars, 10);
            assert_eq!(study.plot_text(2, 10).as_deref(), Some(study.name()));
            study
                .set_input("draw_pattern", crate::studies::InputValue::Toggle(false))
                .unwrap();
            study.calculate(&bars);
            assert_eq!(study.values().value(2, 10), Some(sign * 19.0));
            assert_eq!(study.plot_text(2, 10), None);
            assert_eq!(study.plot_tooltip(2, 10), None);
        }
    }

    #[test]
    fn wedges_settle_targets_and_outcomes() {
        type TargetExpectation = (&'static str, Color32, [(f32, f64); 2]);
        type OutcomeRow<'a> = (
            &'a str,
            Vec<(f64, f64, f64)>,
            Option<TargetExpectation>,
            &'a [usize],
            &'a [usize],
            &'a [usize],
            &'a [usize],
        );

        let r = [
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
        ];
        let base: Vec<(f64, f64, f64)> = r.into_iter().map(|c| (c, c, c)).collect();
        let with_extra = |bar: (f64, f64, f64)| {
            let mut series = base.clone();
            series.push(bar);
            series
        };
        let mut reached_on_breakout = base.clone();
        reached_on_breakout[10] = (17.5, 10.0, 17.5);
        let failed_before: Vec<_> = [
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 25.0, 26.0,
        ]
        .into_iter()
        .map(|c| (c, c, c))
        .collect();

        let rows: [OutcomeRow<'_>; 7] = [
            (
                "awaiting",
                base.clone(),
                Some((
                    "Awaiting",
                    palette::WARM_ORANGE,
                    [(10.0, 10.5), (10.0, 10.5)],
                )),
                &[7],
                &[],
                &[],
                &[10],
            ),
            (
                "reached on breakout",
                reached_on_breakout,
                Some(("Reached", palette::UP, [(10.0, 10.5), (10.0, 10.5)])),
                &[7],
                &[],
                &[10],
                &[10],
            ),
            (
                "reached at equality",
                with_extra((10.5, 10.5, 10.5)),
                Some(("Reached", palette::UP, [(10.0, 10.5), (11.0, 10.5)])),
                &[7],
                &[],
                &[11],
                &[10],
            ),
            (
                "failure level touched",
                with_extra((23.0, 23.0, 23.0)),
                Some((
                    "Awaiting",
                    palette::WARM_ORANGE,
                    [(10.0, 10.5), (11.0, 10.5)],
                )),
                &[7],
                &[],
                &[],
                &[10],
            ),
            (
                "failed after breakout",
                with_extra((23.5, 23.5, 23.5)),
                Some(("Failed", palette::DOWN, [(10.0, 10.5), (11.0, 10.5)])),
                &[7],
                &[11],
                &[],
                &[10],
            ),
            (
                "indefinable",
                with_extra((24.0, 10.0, 15.0)),
                Some(("Indefinable", palette::GRAY, [(10.0, 10.5), (11.0, 10.5)])),
                &[7],
                &[],
                &[],
                &[10],
            ),
            (
                "failed before breakout",
                failed_before,
                None,
                &[7, 9],
                &[9],
                &[],
                &[],
            ),
        ];

        for (template, sign) in [
            (
                Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
                1.0,
            ),
            (
                Box::new(FallingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
                -1.0,
            ),
        ] {
            let make_bars = |series: &[(f64, f64, f64)]| {
                let signed: Vec<_> = series
                    .iter()
                    .map(
                        |&(h, l, c)| {
                            if sign > 0.0 { (h, l, c) } else { (-l, -h, -c) }
                        },
                    )
                    .collect();
                super::super::hlc_bars(&signed)
            };

            for &(label, ref series, target_spec, found, failed, reached, breakout) in &rows {
                #[cfg(not(feature = "drawings"))]
                let _ = target_spec;
                let bars = make_bars(series);
                let mut batch = template.clone_box();
                batch.calculate(&bars);
                let mut stream = template.clone_box();
                for end in 1..=bars.len() {
                    stream.update(&bars[..end], end - 1);
                }

                for (mode, study) in [("batch", &batch), ("stream", &stream)] {
                    assert_eq!(
                        study.alert_conditions(),
                        [
                            "New pattern",
                            "Pattern failed",
                            "Target reached",
                            "Pattern breakout"
                        ],
                        "{} {label} ({mode})",
                        study.name()
                    );
                    assert_eq!(
                        study.alert_outputs(),
                        [
                            (0, "Upper Line".into()),
                            (1, "Lower Line".into()),
                            (2, "Confirmed Breakout".into()),
                        ],
                        "{} {label} ({mode})",
                        study.name()
                    );
                    assert_eq!(study.alert_condition(4, 0), None);
                    assert_eq!(study.alert_condition(0, bars.len()), None);
                    for bar in 0..bars.len() {
                        assert_eq!(
                            study.alert_condition(0, bar),
                            Some(found.contains(&bar)),
                            "{} {label} ({mode}): found@{bar}",
                            study.name()
                        );
                        assert_eq!(
                            study.alert_condition(1, bar),
                            Some(failed.contains(&bar)),
                            "{} {label} ({mode}): failed@{bar}",
                            study.name()
                        );
                        assert_eq!(
                            study.alert_condition(2, bar),
                            Some(reached.contains(&bar)),
                            "{} {label} ({mode}): reached@{bar}",
                            study.name()
                        );
                        assert_eq!(
                            study.alert_condition(3, bar),
                            Some(breakout.contains(&bar)),
                            "{} {label} ({mode}): breakout@{bar}",
                            study.name()
                        );
                    }

                    #[cfg(feature = "drawings")]
                    {
                        let targets: Vec<_> = study
                            .drawings()
                            .iter()
                            .enumerate()
                            .filter(|(_, d)| d.text.as_deref() == Some("Target"))
                            .collect();
                        if let Some((status, color, pts)) = target_spec {
                            assert_eq!(targets.len(), 1, "{} {label} ({mode})", study.name());
                            let (idx, drawing) = targets[0];
                            assert_eq!(study.drawing_plot(idx), Some(3));
                            assert_eq!(drawing.text_color, Some(color.to_srgba_unmultiplied()));
                            assert_eq!(drawing.line_style, crate::model::LineStyle::Dotted);
                            assert_eq!(
                                drawing.line_measurements.text_horizontal_align,
                                crate::drawings::LineTextHorizontalAlign::Right
                            );
                            let expected_label =
                                format!("{}\nTarget {:.2}\n{status}", study.name(), sign * 10.5);
                            assert_eq!(
                                drawing.label.as_deref(),
                                Some(expected_label.as_str()),
                                "{} {label} ({mode})",
                                study.name()
                            );
                            let got: Vec<_> = drawing
                                .chart_points
                                .iter()
                                .map(|p| (p.bar_idx, p.price))
                                .collect();
                            let want: Vec<_> = pts.iter().map(|&(x, y)| (x, sign * y)).collect();
                            assert_eq!(got, want, "{} {label} ({mode})", study.name());
                        } else {
                            assert!(targets.is_empty(), "{} {label} ({mode})", study.name());
                            // The failed wedge's lines and path, then the wedge in progress after
                            // it: lines and a path of three legs.
                            assert_eq!(
                                study.drawings().len(),
                                10,
                                "{} {label} ({mode})",
                                study.name()
                            );
                            let upper = [(3.0_f32, 20.0_f64), (9.0, 24.5)];
                            let lower = [(3.0_f32, 28.0 / 3.0), (9.0, 70.0 / 3.0)];
                            for (plot, pts) in [upper, lower].into_iter().enumerate() {
                                let idx = if sign > 0.0 { plot } else { 1 - plot };
                                let d = &study.drawings()[idx];
                                assert_eq!(study.drawing_plot(idx), Some(idx));
                                assert_eq!(d.chart_points.len(), 2);
                                for (got, &(wx, wy)) in d.chart_points.iter().zip(&pts) {
                                    assert_eq!(got.bar_idx, wx);
                                    assert!(
                                        (got.price - sign * wy).abs() < 1e-9,
                                        "{} {label}: got {} want {}",
                                        study.name(),
                                        got.price,
                                        sign * wy
                                    );
                                }
                            }
                        }
                    }
                }
            }

            #[cfg(feature = "drawings")]
            {
                use crate::studies::InputValue;
                let developing = base[..10].to_vec();
                let filter_cases = [
                    // (label, series, is_awaiting_or_dev, is_reached, is_failed_or_indef, has_target)
                    (
                        "developing",
                        developing.as_slice(),
                        true,
                        false,
                        false,
                        false,
                    ),
                    ("awaiting", rows[0].1.as_slice(), true, false, false, true),
                    (
                        "reached on breakout",
                        rows[1].1.as_slice(),
                        false,
                        true,
                        false,
                        true,
                    ),
                    (
                        "reached at equality",
                        rows[2].1.as_slice(),
                        false,
                        true,
                        false,
                        true,
                    ),
                    (
                        "failure level touched",
                        rows[3].1.as_slice(),
                        true,
                        false,
                        false,
                        true,
                    ),
                    (
                        "failed after breakout",
                        rows[4].1.as_slice(),
                        false,
                        false,
                        true,
                        true,
                    ),
                    (
                        "indefinable",
                        rows[5].1.as_slice(),
                        false,
                        false,
                        true,
                        true,
                    ),
                    (
                        "failed before breakout",
                        rows[6].1.as_slice(),
                        false,
                        false,
                        true,
                        false,
                    ),
                ];
                for &(label, series, awaiting, reached, failed_or_indef, has_target) in
                    &filter_cases
                {
                    let bars = make_bars(series);
                    // Without the wedge in progress that follows a failed one.
                    let template = {
                        let mut study = template.clone_box();
                        study
                            .set_input("in_progress", InputValue::Toggle(false))
                            .unwrap();
                        study
                    };
                    for pf in 0..=3 {
                        let mut study = template.clone_box();
                        study
                            .set_input("pattern_filter", InputValue::Choice(pf))
                            .unwrap();
                        study.calculate(&bars);
                        let want_bounds = match pf {
                            0 => true,
                            1 => !failed_or_indef,
                            2 | 3 => awaiting,
                            _ => unreachable!(),
                        };
                        let has_bounds = study
                            .drawings()
                            .iter()
                            .enumerate()
                            .any(|(i, _)| matches!(study.drawing_plot(i), Some(0 | 1)));
                        assert_eq!(
                            has_bounds,
                            want_bounds,
                            "{} {label} pattern_filter={pf}",
                            study.name()
                        );
                        // A breakout keeps its mark and name only while Patterns draws its wedge.
                        let marked = has_target && (pf == 0 || want_bounds);
                        assert_eq!(
                            study.plot_text(2, 10).is_some(),
                            marked,
                            "{} {label} pattern_filter={pf}",
                            study.name()
                        );
                        assert_eq!(
                            study.plot_color(2, 10),
                            (has_target && !marked).then_some(Color32::TRANSPARENT),
                            "{} {label} pattern_filter={pf}",
                            study.name()
                        );
                    }
                    for pt in 0..=3 {
                        let mut study = template.clone_box();
                        study
                            .set_input("price_targets", InputValue::Choice(pt))
                            .unwrap();
                        study.calculate(&bars);
                        let want_target = has_target
                            && match pt {
                                0 => true,
                                1 => awaiting,
                                2 => awaiting || reached,
                                3 => false,
                                _ => unreachable!(),
                            };
                        let got_target = study
                            .drawings()
                            .iter()
                            .any(|d| d.text.as_deref() == Some("Target"));
                        assert_eq!(
                            got_target,
                            want_target,
                            "{} {label} price_targets={pt}",
                            study.name()
                        );
                    }
                }

                // On bar 7 the high 23 stands in for the last pivot of a wedge in progress: its
                // lines, its path through the pivots and, dotted, the leg to the stand-in, and it
                // raises New pattern. Without In Progress nothing is drawn yet; once the high is a
                // pivot the wedge is found, drawn solid and raises nothing more.
                let drawn = |study: &dyn Indicator| -> Vec<(usize, Vec<(f32, f64)>)> {
                    (0..study.drawings().len())
                        .map(|i| {
                            let points = &study.drawings()[i].chart_points;
                            let points = points.iter().map(|p| (p.bar_idx, p.price)).collect();
                            (study.drawing_plot(i).unwrap(), points)
                        })
                        .collect()
                };
                let leg = |a: (f32, f64), b: (f32, f64)| vec![(a.0, sign * a.1), (b.0, sign * b.1)];
                let (high, low) = (leg((1.0, 18.5), (7.0, 23.0)), leg((1.0, 10.0), (7.0, 16.0)));
                let (upper, lower) = if sign > 0.0 { (high, low) } else { (low, high) };
                let mut early = template.clone_box();
                early.calculate(&make_bars(&base[..8]));
                assert_eq!(
                    drawn(&*early),
                    [
                        (0, upper),
                        (1, lower),
                        (4, leg((1.0, 10.0), (3.0, 20.0))),
                        (4, leg((3.0, 20.0), (5.0, 14.0))),
                        (5, leg((5.0, 14.0), (7.0, 23.0))),
                    ],
                    "{}",
                    early.name()
                );
                assert_eq!(early.alert_condition(0, 7), Some(true));
                let mut hidden = template.clone_box();
                hidden
                    .set_input("in_progress", InputValue::Toggle(false))
                    .unwrap();
                hidden.calculate(&make_bars(&base[..8]));
                assert!(hidden.drawings().is_empty(), "{}", hidden.name());
                early.calculate(&make_bars(&base[..9]));
                let plots: Vec<_> = drawn(&*early).into_iter().map(|(plot, _)| plot).collect();
                assert_eq!(plots, [0, 1, 4, 4, 4], "{}", early.name());
                assert_eq!(early.alert_condition(0, 8), Some(false));

                // Last awaiting keeps only the newest awaiting or developing wedge. Each is drawn
                // with a price path of three legs, the awaiting one with its target.
                let mut two_awaiting = base.clone();
                two_awaiting.extend(
                    [14.0, 12.0, 16.0, 19.0, 17.0, 15.0, 18.0, 21.0, 19.5, 19.0].map(|c| (c, c, c)),
                );
                let two_bars = make_bars(&two_awaiting);
                let mut only_awaiting = template.clone_box();
                only_awaiting
                    .set_input("pattern_filter", InputValue::Choice(2))
                    .unwrap();
                only_awaiting.calculate(&two_bars);
                assert_eq!(
                    only_awaiting.drawings().len(),
                    11,
                    "{}",
                    only_awaiting.name()
                );
                let mut last_awaiting = template.clone_box();
                last_awaiting
                    .set_input("pattern_filter", InputValue::Choice(3))
                    .unwrap();
                last_awaiting.calculate(&two_bars);
                assert_eq!(
                    last_awaiting.drawings().len(),
                    5,
                    "{}",
                    last_awaiting.name()
                );
                assert!(
                    !last_awaiting
                        .drawings()
                        .iter()
                        .any(|d| d.text.as_deref() == Some("Target"))
                );

                // Label precision formats the target price.
                let mut precise = template.clone_box();
                precise.set_label_precision(Some(4));
                precise.calculate(&make_bars(&base));
                let target_drawing = precise
                    .drawings()
                    .iter()
                    .find(|d| d.text.as_deref() == Some("Target"))
                    .unwrap();
                assert_eq!(
                    target_drawing.label.as_deref(),
                    Some(
                        format!("{}\nTarget {:.4}\nAwaiting", precise.name(), sign * 10.5).as_str()
                    )
                );
            }
        }
    }

    #[test]
    fn wedges_keep_only_the_latest_600_bars() {
        use crate::studies::InputValue;
        let mut closes = vec![
            12.0, 10.0, 15.0, 20.0, 17.0, 14.0, 19.0, 23.0, 21.0, 20.0, 17.5,
        ];
        for k in 11..700 {
            closes.push(17.5 - 0.01 * (k - 10) as f64);
        }
        for (template, sign) in [
            (
                Box::new(RisingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
                1.0,
            ),
            (
                Box::new(FallingWedge::new(1, 1, 2, 0, 100, 5)) as Box<dyn Indicator>,
                -1.0,
            ),
        ] {
            let bars = flat_bars(&closes.iter().map(|c| sign * c).collect::<Vec<_>>());
            let mut at_601 = template.clone_box();
            at_601.calculate(&bars[..601]);
            assert_eq!(at_601.values().value(2, 10), Some(sign * 19.0));
            let rows_601: Vec<_> = at_601
                .table()
                .unwrap()
                .rows
                .iter()
                .map(|r| format!("{r:?}"))
                .collect();
            let broke_text = format!("Broke {:.2}", sign * 19.0);
            assert!(
                rows_601.iter().any(|r| r.contains(&broke_text)),
                "{}: {rows_601:?}",
                at_601.name()
            );
            // Its lines, price path and target.
            #[cfg(feature = "drawings")]
            assert_eq!(at_601.drawings().len(), 6, "{}", at_601.name());

            let mut at_602 = template.clone_box();
            at_602.calculate(&bars[..602]);
            assert_eq!(at_602.values().value(2, 10), None, "{}", at_602.name());
            assert_eq!(at_602.plot_text(2, 10), None, "{}", at_602.name());
            assert_eq!(
                at_602.values().value(0, 9),
                Some(if sign > 0.0 { 24.5 } else { -18.0 }),
                "{}: causal line stays",
                at_602.name()
            );
            let rows_602: Vec<_> = at_602
                .table()
                .unwrap()
                .rows
                .iter()
                .map(|r| format!("{r:?}"))
                .collect();
            assert!(
                rows_602.iter().any(|r| r.contains("No wedge")),
                "{}: {rows_602:?}",
                at_602.name()
            );
            #[cfg(feature = "drawings")]
            assert!(at_602.drawings().is_empty(), "{}", at_602.name());

            // Streaming bar by bar and last-bar rewind match fresh calculate at 601 and 602.
            let mut stream = template.clone_box();
            for end in 1..=602 {
                stream.update(&bars[..end], end - 1);
                if end == 601 || end == 602 {
                    let expected = if end == 601 { &at_601 } else { &at_602 };
                    for line in 0..3 {
                        for bar in 0..end {
                            assert_eq!(
                                stream.values().value(line, bar),
                                expected.values().value(line, bar),
                                "{} end={end} line={line} bar={bar}",
                                stream.name()
                            );
                        }
                    }
                    for cond in 0..4 {
                        for bar in 0..end {
                            assert_eq!(
                                stream.alert_condition(cond, bar),
                                expected.alert_condition(cond, bar),
                                "{} end={end} cond={cond} bar={bar}",
                                stream.name()
                            );
                        }
                    }
                    #[cfg(feature = "drawings")]
                    assert_eq!(
                        geometry(stream.as_ref()),
                        geometry(expected.as_ref()),
                        "{} end={end}",
                        stream.name()
                    );
                }
            }
            for _ in 0..2 {
                stream.update(&bars[..602], 601);
                assert_eq!(stream.values().value(2, 10), None);
                #[cfg(feature = "drawings")]
                assert!(stream.drawings().is_empty());
                for cond in 0..4 {
                    for bar in 0..602 {
                        assert_eq!(
                            stream.alert_condition(cond, bar),
                            at_602.alert_condition(cond, bar)
                        );
                    }
                }
            }

            // Disabling Latest 600 bars only keeps the wedge and mark at 700 bars.
            let mut all_history = template.clone_box();
            all_history
                .set_input("recent", InputValue::Toggle(false))
                .unwrap();
            all_history.calculate(&bars);
            assert_eq!(all_history.values().value(2, 10), Some(sign * 19.0));
            #[cfg(feature = "drawings")]
            assert_eq!(all_history.drawings().len(), 6, "{}", all_history.name());
        }
    }

    /// Closes along straight legs of 5 bars between `anchors`.
    fn legs(anchors: &[f64]) -> Vec<f64> {
        let mut closes = vec![anchors[0]];
        for pair in anchors.windows(2) {
            closes.extend((1..=5).map(|i| pair[0] + (pair[1] - pair[0]) * f64::from(i) / 5.0));
        }
        closes
    }

    /// The bars on which `wedge` breaks out.
    fn breakouts<const RISING: bool>(wedge: &Wedge<RISING>, bars: &[Bar]) -> Vec<usize> {
        let mut wedge = wedge.clone();
        wedge.calculate(bars);
        (0..bars.len())
            .filter(|&bar| wedge.alert_condition(3, bar) == Some(true))
            .collect()
    }

    /// A wedge through lows of 100 and 106 and highs of 110 and 111 has lines meeting at bar 24,
    /// before its last pivot is known on bar 25: it ends without a breakout, in a full
    /// calculation and bar by bar, and so does its falling mirror.
    #[test]
    fn wedges_end_where_their_lines_meet() {
        let mut closes = legs(&[104.0, 100.0, 110.0, 106.0, 111.0]);
        closes.resize(41, 110.0);
        let mirrored: Vec<f64> = closes.iter().map(|c| 260.0 - c).collect();
        let (rising, falling) = (RisingWedge::default(), FallingWedge::default());
        assert!(breakouts(&rising, &flat_bars(&closes)).is_empty());
        assert!(breakouts(&falling, &flat_bars(&mirrored)).is_empty());
        super::super::assert_replay_matches_batch(&rising, &flat_bars(&closes));
        super::super::assert_replay_matches_batch(&falling, &flat_bars(&mirrored));
    }

    /// A close beyond a line between a wedge's first and last pivot drops it; a close just
    /// inside under a wick beyond the line does not. Saves from before the rule keep it.
    #[test]
    fn wedges_drop_closes_beyond_their_lines() {
        let closes = legs(&[104.0, 100.0, 110.0, 104.0, 112.0, 95.0]);
        let (rising, falling) = (
            RisingWedge::new(3, 3, 2, 10, 100, 5),
            FallingWedge::new(3, 3, 2, 10, 100, 5),
        );
        let saved = |wedge: &dyn Indicator| {
            let mut template = crate::studies::StudyTemplate::from_study(wedge);
            template.inputs.retain(|(id, _)| id != "held_boundaries");
            template.create().unwrap()
        };
        for (close, expected) in [(104.3, vec![]), (104.5, vec![23])] {
            let mut bars = flat_bars(&closes);
            (bars[16].high, bars[16].low, bars[16].close) = (105.6, 104.3, close);
            let mut mirrored = flat_bars(&closes.iter().map(|c| 260.0 - c).collect::<Vec<_>>());
            (mirrored[16].high, mirrored[16].low, mirrored[16].close) =
                (260.0 - 104.3, 260.0 - 105.6, 260.0 - close);
            assert_eq!(breakouts(&rising, &bars), expected, "rising {close}");
            assert_eq!(breakouts(&falling, &mirrored), expected, "falling {close}");
            for (wedge, bars) in [(saved(&rising), &bars), (saved(&falling), &mirrored)] {
                let mut wedge = wedge;
                wedge.calculate(bars);
                let got: Vec<_> = (0..bars.len())
                    .filter(|&bar| wedge.alert_condition(3, bar) == Some(true))
                    .collect();
                assert_eq!(got, [23], "{} saved {close}", wedge.name());
            }
        }
    }
}
