//! Elliott impulse and correction waves.
//!
//! Finds five-wave impulses and a-b-c zigzag corrections in confirmed swing pivots, with the
//! wave of each anchor, and lists the developing and the confirmed constructions.
//!
//! # Rule
//!
//! Swing pivots alternate between highs and lows. With swings sized by bar count, the default, a
//! pivot is confirmed `right` bars after its bar (see
//! [`PivotPointsHighLow`](super::PivotPointsHighLow)). Sized by price or by percent, a pivot is
//! confirmed by the first later bar that moves back from it by at least the swing move, a price
//! amount or a percentage of the pivot's absolute price. Six pivots `P0` to `P5` starting at a
//! low form a bullish impulse, starting at a high a bearish one, which mirrors it. For the bullish
//! impulse, with `Wn` the length of wave `n` between `P(n-1)` and `Pn`:
//!
//! ```text
//! Wave 2 stays above the start of wave 1:   P2 > P0
//! Wave 3 passes the end of wave 1:          P3 > P1
//! Wave 4 does not overlap wave 1:           P4 > P1
//! Wave 3 is not the shortest of 1, 3 and 5: not (W3 < W1 and W3 < W5)
//! ```
//!
//! With swings sized by percent, wave lengths are compared as moves relative to the start of each
//! wave, so wave 3 must not be the shortest of waves 1, 3 and 5 in percent. A study saved before
//! keeps comparing price differences until Swing size is changed away from Percent.
//!
//! Zigzag corrections run against the impulses. Four pivots `Q0` to `Q3` starting at a low form a
//! rising correction, starting at a high a falling one, which mirrors it. For the rising one:
//!
//! ```text
//! Wave b stays above the start of wave a:   Q2 > Q0
//! Wave b retraces wave a:                   Q2 < Q1
//! Wave c passes the end of wave a:          Q3 > Q1
//! ```
//!
//! Impulses rise and corrections fall; Invert pattern searches falling impulses and rising
//! corrections. A study saved before Invert pattern existed keeps finding impulses in both
//! directions and no corrections until Invert pattern is turned on.
//!
//! A truncated fifth wave is allowed. Whenever the swings change, the latest pivots are checked for
//! the longest impulse that satisfies the rules up to the wave reached, else for a correction. From
//! wave 3 on an impulse is developing; it is invalidated when the close breaks the end of wave 1
//! (`P1`), where wave 4 would overlap wave 1, or when a later pivot breaks a rule. An impulse that
//! reaches `P5` is confirmed on the bar that confirms `P5`, and a correction on the bar that
//! confirms `Q3`. Either consumes its pivots, except the last, so the next construction needs new
//! pivots. Confirmed constructions never change. Only constructions whose start lies within the
//! latest 600 bars are found, listed and drawn; older ones age out, while the values they left on
//! their bars remain. A study saved before this limit keeps constructions of any age.
//!
//! With Show developing wave on, the developing construction shown ends at the current extreme:
//! the bars after the newest pivot are read as one more swing, a price beyond that pivot on its own
//! side moving it there and the most extreme price on the other side after it ending the next
//! wave, and the pivots are checked as above. The construction found, an impulse at wave 3 to 5 or
//! a correction at wave c, follows new highs and lows; when the extreme breaks a rule it is
//! withdrawn and the construction developing on the confirmed pivots, if any, is shown. The
//! outputs and alerts follow the confirmed pivots only. A study saved before keeps ending the
//! developing wave at its last confirmed pivot until Show developing wave is turned off.
//!
//! The outputs are the price of the latest developing anchor, the price of the last anchor of a
//! confirmed bullish and of a confirmed bearish construction, and the signed wave number, positive
//! for a bullish construction and 3 for a correction, which is hidden. Each is on the bar that
//! confirms the pivot, drawn displaced to the pivot's own bar when swings are sized by bar count.
//! The table lists the developing construction and the last `history` confirmed ones within that
//! limit with their direction, wave reached, confirmation time and the price of every anchor: the
//! start, then the end of each wave, labelled 1 to 5 in an impulse and a to c in a correction.
//! Bars with a non-finite high, low or close are skipped.
//!
//! Each shown construction is drawn as legs joining its anchors, the end of each wave labelled as
//! in the table and the start of the construction not labelled, in the style of its plot:
//! Developing Anchor, dashed by default, or the confirmed plot of its direction. With Place as
//! drawings each is drawn as an Elliott impulse wave drawing of Minor degree instead, its waves
//! labelled 1 to 5, or an Elliott correction wave drawing, its waves labelled A to C.
//! Hiding the developing wave removes the developing construction, its value and its table row.
//! Projections extend the developing construction, dashed: an impulse at wave 3 or 4 by its next
//! wave from its latest anchor, wave 4 retracing 38.2% of wave 3 but stopping at the end of wave 1
//! and wave 5 as long as the shorter of waves 1 and 3, and a correction by wave c from the end of
//! wave b, as long as wave a. The projected leg ends as many bars after its start as wave 2, wave 1
//! or wave a took. The legs and drawings need the `drawings` feature. Without it, Place as drawings
//! also hides the anchor labels; projection numbers remain available.
//!
//! # Main waves
//!
//! Main waves are searched by the same rules on swings three times as large: three times the
//! bars on each side of a pivot, or three times the swing move. They are labelled (1) to (5) and
//! (a) to (c), placed as drawings of Intermediate degree, and drawn under the sub-waves in the
//! plots of the sub-waves. A pivot that ends a wave of both levels shows one label, the main
//! wave's outside the sub-wave's. The table lists the main waves first, each row naming its
//! level. The outputs follow the sub-waves. With Show main waves off, or a swing move of 0 while
//! swings are sized by price or percent, only sub-waves are searched.
//!
//! The defaults are Invert pattern off, swings of 5 bars on each side of a pivot, a swing move of
//! 5, 5 confirmed constructions listed per level, the developing wave and main waves shown, and
//! no projections or drawings.
//!
//! # Alerts
//!
//! The alert conditions hold on the bar of their event alone, at either wave level. New pattern:
//! a construction is found on confirmed pivots that was not before, on its first developing bar,
//! or on its confirming bar when it never developed or the developing wave is hidden. Potential
//! wave: the construction developing on confirmed pivots gains or moves its latest anchor, the bar
//! of its Developing Anchor value; never while the developing wave is hidden. Formed wave: a
//! construction is confirmed.

use super::swings::{Swing, Swings};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, LabelPlacement, StudyCell, StudyLabel, StudyTable,
};
use chrono::{DateTime, Utc};
use egui::Color32;
use std::collections::VecDeque;

/// How the swings an impulse is built from are sized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwingMode {
    /// A pivot beats `left` bars before it and `right` bars after it.
    Bars,
    /// A pivot is confirmed by a move back from it of at least `swing_move` in price.
    Price,
    /// A pivot is confirmed by a move back from it of at least `swing_move` percent of its price.
    Percent,
}

impl SwingMode {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Bars => "Bars",
            Self::Price => "Price",
            Self::Percent => "Percent",
        }
    }
}

/// Elliott Wave: five-wave impulses and a-b-c zigzag corrections in confirmed swing pivots.
#[derive(Clone, Debug)]
pub struct ElliottWave {
    /// Search falling impulses and rising corrections instead of rising impulses and falling
    /// corrections.
    invert: bool,
    /// While the pattern is not inverted, search impulses in both directions and no corrections,
    /// as studies saved before corrections were found did.
    legacy_impulses: bool,
    /// List and draw constructions of any age, as studies saved before the age limit did.
    keep_aged: bool,
    /// With swings sized by percent, compare wave lengths in price, as studies saved before
    /// percentage wave lengths did.
    price_lengths: bool,
    /// End the developing wave at its last confirmed pivot, as studies saved before it followed
    /// the current extreme did.
    confirmed_ends: bool,
    swing_mode: SwingMode,
    left: usize,
    right: usize,
    swing_move: f64,
    history: usize,
    show_developing: bool,
    projections: bool,
    as_drawings: bool,
    /// Also search main waves, on swings `MAIN_SCALE` times as large.
    main_waves: bool,
    /// Per level, the developing construction shown: ending at the current extreme, else at its
    /// last confirmed pivot.
    shown: [Option<Construction>; 2],
    values: IndicatorValues,
    /// Per bar, whether a new pattern, a potential wave and a formed wave appeared on it, in the
    /// order of `alert_conditions`.
    events: Vec<[bool; 3]>,
    /// Time-axis indices of usable bars, so anchor plots stay on their pivots across gaps.
    usable_indices: Vec<usize>,
    stepper: Stepper<State>,
    table: StudyTable,
    labels: Vec<StudyLabel>,
    /// Legs, wave drawings and the projected leg, each with the plot that styles it.
    #[cfg(feature = "drawings")]
    drawings: Vec<crate::drawings::Drawing>,
    #[cfg(feature = "drawings")]
    drawing_plots: Vec<usize>,
    colors: [Color32; 3],
    visible: bool,
}

/// Anchors `P0` to `Pn` of a construction.
#[derive(Clone, Debug)]
struct Construction {
    anchors: Vec<Swing>,
    /// An a-b-c zigzag rather than an impulse.
    correction: bool,
    confirmed: Option<DateTime<Utc>>,
}

impl Construction {
    fn bullish(&self) -> bool {
        !self.anchors[0].high
    }

    /// The wave number reached.
    fn wave(&self) -> usize {
        self.anchors.len() - 1
    }

    /// Whether the construction has all its waves: five for an impulse, three for a correction.
    fn complete(&self) -> bool {
        self.wave() == if self.correction { 3 } else { 5 }
    }
}

/// How many times larger the swings of main waves are than those of sub-waves: bars on each
/// side of a pivot, or the swing move.
const MAIN_SCALE: usize = 3;

/// Constructions are found and listed only while their start lies within the latest `MAX_AGE`
/// bars.
const MAX_AGE: usize = 600;

/// What each level searches for and keeps, from the study's inputs.
#[derive(Clone, Copy, Debug)]
struct Search {
    /// The direction of the impulses searched; see `construct`.
    rising: Option<bool>,
    /// Compare wave lengths as percentage moves.
    percent: bool,
    history: usize,
    show_developing: bool,
    /// Keep constructions of any age.
    keep_aged: bool,
}

/// The swings and constructions of one wave level.
#[derive(Clone, Debug, Default)]
struct Level {
    swings: Swings,
    developing: Option<Construction>,
    confirmed: VecDeque<Construction>,
}

impl Level {
    /// The earliest time-axis index a construction may start at: constructions starting before
    /// the latest `MAX_AGE` bars age out unless `keep_aged`.
    fn oldest(&self, keep_aged: bool) -> usize {
        if keep_aged {
            0
        } else {
            (self.swings.position + self.swings.skipped).saturating_sub(MAX_AGE)
        }
    }

    /// Find, confirm or invalidate this level's constructions on `bar`, after its swings
    /// `changed` or not, keeping the last `history` confirmed ones and ageing out old ones, and
    /// raise the `events` of `alert_conditions` that happen. Returns the row of values.
    fn step(
        &mut self,
        bar: &Bar,
        changed: bool,
        search: Search,
        events: &mut [bool; 3],
    ) -> [f64; 4] {
        // Confirmed constructions start in order, the oldest at the back.
        let oldest = self.oldest(search.keep_aged);
        while self
            .confirmed
            .back()
            .is_some_and(|construction| construction.anchors[0].index < oldest)
        {
            self.confirmed.pop_back();
        }
        if self
            .developing
            .as_ref()
            .is_some_and(|construction| construction.anchors[0].index < oldest)
        {
            self.developing = None;
        }
        let mut row = [f64::NAN; 4];
        if changed {
            let start = |construction: &Construction| {
                (construction.anchors[0].index, construction.anchors[0].high)
            };
            let before = self.developing.as_ref().map(start);
            self.developing = construct(&self.swings.pivots, search.rising, search.percent, oldest);
            if let Some(mut construction) = self.developing.take() {
                let new = before != Some(start(&construction));
                let sign = if construction.bullish() { 1.0 } else { -1.0 };
                let last = construction.anchors[construction.wave()].price;
                let wave = sign * construction.wave() as f64;
                if construction.complete() {
                    // Without the developing wave, only confirmed constructions are shown.
                    events[0] |= new || !search.show_developing;
                    events[2] = true;
                    row[3] = wave;
                    row[if construction.bullish() { 1 } else { 2 }] = last;
                    construction.confirmed = Some(bar.time);
                    self.confirmed.push_front(construction);
                    self.confirmed.truncate(search.history);
                    // The last pivot starts the next construction.
                    while self.swings.pivots.len() > 1 {
                        self.swings.pivots.pop_front();
                    }
                } else {
                    if search.show_developing {
                        events[0] |= new;
                        events[1] = true;
                        row[0] = last;
                        row[3] = wave;
                    }
                    self.developing = Some(construction);
                }
            }
        } else if let Some(construction) = &self.developing {
            // Wave 4 would overlap wave 1.
            let wave_1_end = construction.anchors[1].price;
            if (construction.bullish() && bar.close < wave_1_end)
                || (!construction.bullish() && bar.close > wave_1_end)
            {
                self.developing = None;
            }
        }
        row
    }
}

/// Sub-waves, on the swings the inputs size, then main waves on swings `MAIN_SCALE` times as
/// large.
#[derive(Clone, Debug, Default)]
struct State {
    levels: [Level; 2],
}

/// The longest impulse of at least three waves that ends at the newest pivot, else an a-b-c
/// correction ending there, starting at a time-axis index of at least `oldest`. `rising` is the
/// direction of the impulses searched, with corrections in the other one; `None` searches
/// impulses in both directions and no corrections. With `percent`, wave lengths are compared as
/// moves relative to the start of each wave.
fn construct(
    pivots: &VecDeque<Swing>,
    rising: Option<bool>,
    percent: bool,
    oldest: usize,
) -> Option<Construction> {
    let last = |count: usize| -> Option<Vec<Swing>> {
        Some(
            pivots
                .range(pivots.len().checked_sub(count)?..)
                .copied()
                .collect(),
        )
    };
    let impulse = (3..=5).rev().find_map(|waves| {
        let anchors = last(waves + 1)?;
        // A rising impulse starts at a low, and an impulse that started too long ago is not
        // found again.
        if rising.is_some_and(|rising| rising == anchors[0].high) || anchors[0].index < oldest {
            return None;
        }
        // Prices as seen by a bullish impulse, negated for a bearish one.
        let sign = if anchors[0].high { -1.0 } else { 1.0 };
        let p = |n: usize| sign * anchors[n].price;
        let wave = |n: usize| p(n) - p(n - 1);
        // Wave `a` is at least as long as wave `b`: in price, or with `percent` as moves relative
        // to each wave's start, compared cross-multiplied so a start at 0 needs no division.
        let at_least = |a: usize, b: usize| {
            if percent {
                wave(a) * anchors[b - 1].price.abs() >= wave(b) * anchors[a - 1].price.abs()
            } else {
                wave(a) >= wave(b)
            }
        };
        let valid = p(2) > p(0)
            && p(3) > p(1)
            && (waves < 4 || p(4) > p(1))
            && (waves < 5 || at_least(3, 1) || at_least(3, 5));
        valid.then_some(Construction {
            anchors,
            correction: false,
            confirmed: None,
        })
    });
    impulse.or_else(|| {
        let anchors = last(4)?;
        // A correction against rising impulses starts at a high.
        if rising? != anchors[0].high || anchors[0].index < oldest {
            return None;
        }
        // Prices as seen by a rising correction, negated for a falling one.
        let sign = if anchors[0].high { -1.0 } else { 1.0 };
        let p = |n: usize| sign * anchors[n].price;
        // Wave b retraces wave a without passing its start, and wave c passes the end of wave a.
        (p(2) > p(0) && p(2) < p(1) && p(3) > p(1)).then_some(Construction {
            anchors,
            correction: true,
            confirmed: None,
        })
    })
}

/// Whether a bar takes part: bars with a non-finite high, low or close are skipped.
fn usable(bar: &Bar) -> bool {
    [bar.high, bar.low, bar.close].iter().all(|v| v.is_finite())
}

/// The construction `construct` finds when the bars of `data` after the newest pivot are read as
/// one more swing: a price beyond that pivot on its own side moves it there, as a more extreme
/// pivot of one kind replaces the other, and the most extreme price on the other side after it,
/// the first of equal ones, ends the next wave. `None` without pivots or when no construction
/// ends there.
fn provisional(
    pivots: &VecDeque<Swing>,
    data: &[Bar],
    rising: Option<bool>,
    percent: bool,
    oldest: usize,
) -> Option<Construction> {
    let mut newest = *pivots.back()?;
    let mut end: Option<Swing> = None;
    // Whether `price` lies beyond `from` on the side of highs, or of lows.
    let beyond = |price: f64, from: f64, high: bool| {
        if high { price > from } else { price < from }
    };
    let mut position = newest.position;
    for (index, bar) in data.iter().enumerate().skip(newest.index + 1) {
        if !usable(bar) {
            continue;
        }
        position += 1;
        let (own, other) = if newest.high {
            (bar.high, bar.low)
        } else {
            (bar.low, bar.high)
        };
        let swing = |price: f64, high: bool| Swing {
            position,
            index,
            time: bar.time,
            price,
            high,
        };
        // A bar that moves the pivot cannot also end the next wave: the order of its high and
        // low is unknown.
        if beyond(own, newest.price, newest.high) {
            newest = swing(own, newest.high);
            end = None;
        } else if beyond(
            other,
            end.map_or(newest.price, |end| end.price),
            !newest.high,
        ) {
            end = Some(swing(other, !newest.high));
        }
    }
    let mut pivots = pivots.clone();
    *pivots.back_mut()? = newest;
    pivots.extend(end);
    construct(&pivots, rising, percent, oldest)
}

/// The projected leg of a developing construction, as the anchor it starts from, its bar and its
/// price, in the construction's own direction. An impulse at wave 3 or 4 projects its next wave
/// from its latest anchor: wave 4 retraces 38.2% of wave 3 but stops at the end of wave 1, and
/// wave 5 is as long as the shorter of waves 1 and 3. A correction projects wave c from the end of
/// wave b, as long as wave a. The leg ends as many bars after its start as wave 2, wave 1 or wave
/// a took. `None` for an impulse at wave 5 or when the price is not finite.
fn projection(construction: &Construction) -> Option<(usize, usize, f64)> {
    let anchors = &construction.anchors;
    let sign = if construction.bullish() { 1.0 } else { -1.0 };
    let p = |n: usize| sign * anchors[n].price;
    let i = |n: usize| anchors[n].index;
    let (from, target, bar) = match (construction.correction, construction.wave()) {
        (true, _) => (2, p(2) + (p(1) - p(0)), i(2) + (i(1) - i(0))),
        (false, 3) => {
            let target = p(3) - 0.382 * (p(3) - p(2));
            // Checked first, as `max` would turn a NaN into the end of wave 1.
            let target = target.is_finite().then(|| target.max(p(1)))?;
            (3, target, i(3) + (i(2) - i(1)))
        }
        (false, 4) => (
            4,
            p(4) + (p(1) - p(0)).min(p(3) - p(2)),
            i(4) + (i(1) - i(0)),
        ),
        _ => return None,
    };
    target.is_finite().then_some((from, bar, sign * target))
}

/// The label of wave `k` of a construction: (1) to (5) and (a) to (c) for main waves, 1 to 5 and
/// a to c for sub-waves.
fn wave_label(main: bool, correction: bool, k: usize) -> String {
    let wave = if correction {
        // A correction has waves 1 to 3.
        char::from(b'a' + (k - 1) as u8).to_string()
    } else {
        k.to_string()
    };
    if main { format!("({wave})") } else { wave }
}

impl ElliottWave {
    /// Pivots with `left` and `right` bars on each side, each raised to at least 1, and the last
    /// `history` confirmed impulses and corrections listed, from 1 to 100. The other inputs start
    /// at their defaults; see the module docs.
    pub fn new(left: usize, right: usize, history: usize) -> Self {
        Self {
            invert: false,
            legacy_impulses: false,
            keep_aged: false,
            price_lengths: false,
            confirmed_ends: false,
            swing_mode: SwingMode::Bars,
            left: left.max(1),
            right: right.max(1),
            swing_move: 5.0,
            history: history.clamp(1, 100),
            show_developing: true,
            projections: false,
            as_drawings: false,
            main_waves: true,
            shown: [None, None],
            values: IndicatorValues::new(),
            events: Vec::new(),
            usable_indices: Vec::new(),
            stepper: Stepper::default(),
            table: StudyTable {
                title: "Elliott Wave".into(),
                columns: ["Pattern", "Confirmed", "Anchors"]
                    .map(String::from)
                    .to_vec(),
                rows: Vec::new(),
                ..Default::default()
            },
            labels: Vec::new(),
            #[cfg(feature = "drawings")]
            drawings: Vec::new(),
            #[cfg(feature = "drawings")]
            drawing_plots: Vec::new(),
            colors: [palette::ACCENT, palette::GREEN, palette::RED],
            visible: true,
        }
    }

    /// The direction of the impulses searched, with corrections in the other one, or `None` for
    /// impulses in both directions and no corrections.
    fn rising(&self) -> Option<bool> {
        (self.invert || !self.legacy_impulses).then_some(!self.invert)
    }

    /// The wave levels searched: sub-waves, and main waves unless they are turned off or a swing
    /// move of 0 would make them the sub-waves again.
    fn levels(&self) -> usize {
        if self.main_waves && (self.swing_mode == SwingMode::Bars || self.swing_move > 0.0) {
            2
        } else {
            1
        }
    }

    /// Rebuild the anchor labels, legs or wave drawings and the projections of the shown
    /// constructions from the calculated state: main waves first, so the sub-waves lie over them,
    /// and each level's constructions oldest first, then its projection.
    fn draw(&mut self) {
        let state = self.stepper.state();
        let label = |bar: usize, price: f64, text: String, above: bool, plot: usize| StudyLabel {
            bar,
            price,
            text,
            placement: if above {
                LabelPlacement::Above
            } else {
                LabelPlacement::Below
            },
            plot,
        };
        #[cfg(feature = "drawings")]
        let mut drawings = Vec::new();
        #[cfg(feature = "drawings")]
        let mut drawing = |tool, points: &[(usize, f64)], plot: usize, degree| {
            let style = self.plot_style(plot);
            let mut drawing = crate::drawings::Drawing::new(0, tool);
            drawing.completed = true;
            drawing.elliott_degree = degree;
            drawing.stroke_width = style.width;
            drawing.line_style = style.pattern;
            drawing.color = style.color.to_srgba_unmultiplied();
            drawing.chart_points = points
                .iter()
                .map(|&(bar, price)| crate::drawings::ChartPoint::new(bar as f32, price))
                .collect();
            drawings.push((drawing, plot));
        };
        let mut labels = Vec::new();
        for (n, level) in state.levels[..self.levels()].iter().enumerate().rev() {
            let main = n == 1;
            #[cfg(feature = "drawings")]
            let degree = if main {
                crate::drawings::ElliottDegree::Intermediate
            } else {
                crate::drawings::ElliottDegree::Minor
            };
            let developing = self.shown[n].as_ref();
            let shown = level
                .confirmed
                .iter()
                .rev()
                .map(|construction| (construction, if construction.bullish() { 1 } else { 2 }))
                .chain(developing.map(|construction| (construction, 0)));
            for (construction, plot) in shown {
                #[cfg(feature = "drawings")]
                let points: Vec<_> = construction
                    .anchors
                    .iter()
                    .map(|anchor| (anchor.index, anchor.price))
                    .collect();
                if self.as_drawings {
                    #[cfg(feature = "drawings")]
                    drawing(
                        if construction.correction {
                            crate::drawings::DrawingToolType::ElliottCorrection
                        } else {
                            crate::drawings::DrawingToolType::ElliottImpulse
                        },
                        &points,
                        plot,
                        degree,
                    );
                } else {
                    // The start of a construction carries no label: it ends an earlier wave.
                    for (k, anchor) in construction.anchors.iter().enumerate().skip(1) {
                        let text = wave_label(main, construction.correction, k);
                        labels.push(label(anchor.index, anchor.price, text, anchor.high, plot));
                    }
                    #[cfg(feature = "drawings")]
                    for leg in points.windows(2) {
                        drawing(
                            crate::drawings::DrawingToolType::TrendLine,
                            leg,
                            plot,
                            degree,
                        );
                    }
                }
            }
            if self.projections
                && let Some(construction) = developing
                && let Some((from, bar, price)) = projection(construction)
            {
                let start = construction.anchors[from];
                let next = wave_label(main, construction.correction, from + 1);
                labels.push(label(bar, price, next, !start.high, 0));
                #[cfg(feature = "drawings")]
                drawing(
                    crate::drawings::DrawingToolType::TrendLine,
                    &[(start.index, start.price), (bar, price)],
                    0,
                    degree,
                );
            }
        }
        // Stable, so the main wave's label stays first at its bar.
        labels.sort_by_key(|label| label.bar);
        // One label per point: the main wave's outside the sub-wave's, which stays next to the
        // point.
        let mut merged: Vec<StudyLabel> = Vec::with_capacity(labels.len());
        for label in labels {
            match merged
                .iter_mut()
                .rev()
                .take_while(|kept| kept.bar == label.bar)
                .find(|kept| kept.price == label.price && kept.placement == label.placement)
            {
                Some(kept) if label.placement == LabelPlacement::Above => {
                    kept.text = format!("{}\n{}", kept.text, label.text);
                }
                Some(kept) => kept.text = format!("{}\n{}", label.text, kept.text),
                None => merged.push(label),
            }
        }
        self.labels = merged;
        #[cfg(feature = "drawings")]
        {
            (self.drawings, self.drawing_plots) = drawings.into_iter().unzip();
        }
    }
}

/// Construct with the conventional default parameters.
impl Default for ElliottWave {
    fn default() -> Self {
        Self::new(5, 5, 5)
    }
}

impl Indicator for ElliottWave {
    crate::studies::inputs::study_inputs!(self;
        legacy_impulses: toggle("Impulses in both directions") if swing_mode in Vec::new(),
        keep_aged: toggle("Keep constructions of any age") if swing_mode in Vec::new(),
        price_lengths: toggle("Wave lengths in price") if swing_mode in Vec::new(),
        confirmed_ends: toggle("Developing wave ends at a pivot") if swing_mode in Vec::new(),
        invert: toggle("Invert pattern"),
        swing_mode: choice("Swing size", [SwingMode::Bars, SwingMode::Price, SwingMode::Percent]),
        left: length("Pivot bars left", 1, usize::MAX) if swing_mode in [0],
        right: length("Pivot bars right", 1, usize::MAX) if swing_mode in [0],
        swing_move: number("Swing move", 0.0, f64::MAX) if swing_mode in [1, 2],
        history: length("Confirmed patterns listed", 1, 100),
        show_developing: toggle("Show developing wave"),
        projections: toggle("Show projections"),
        as_drawings: toggle("Place as drawings"),
        main_waves: toggle("Show main waves")
    ; changed => {
        // Turning Invert pattern on ends the two-way impulse search of a study saved before
        // corrections. The hidden flag is listed first: settings apply every input in order, the
        // flag as it stood before the pattern, and Cancel or undo restore the flag before turning
        // the pattern off again, which leaves the flag as restored.
        if changed == "invert" && self.invert {
            self.legacy_impulses = false;
        }
        // Leaving Percent ends the price lengths of a study saved before percentage lengths. The
        // flag is listed before Swing size and acts only in Percent, so Cancel and undo, which
        // restore it before turning Percent back on, keep it.
        if changed == "swing_mode" && self.swing_mode != SwingMode::Percent {
            self.price_lengths = false;
        }
        // Hiding the developing wave lets a study saved before it followed the current extreme
        // follow it once shown again. The flag is listed before Show developing wave and acts
        // only while the wave is shown, so Cancel and undo, which restore it before showing the
        // wave again, keep it.
        if changed == "show_developing" && !self.show_developing {
            self.confirmed_ends = false;
        }
    });

    fn name(&self) -> &str {
        "Elliott Wave"
    }

    fn desc(&self) -> &str {
        "Elliott Wave - Impulses and zigzag corrections in confirmed swing pivots, developing and confirmed"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let start = from.min(self.values.len()).min(data.len());
        self.usable_indices
            .truncate(self.usable_indices.partition_point(|&index| index < start));
        self.usable_indices.extend(
            data.iter()
                .enumerate()
                .skip(start)
                .filter_map(|(index, bar)| usable(bar).then_some(index)),
        );
        let mut stepper = std::mem::take(&mut self.stepper);
        let mut values = std::mem::take(&mut self.values);
        let mut events = std::mem::take(&mut self.events);
        let (swing_mode, swing_move) = (self.swing_mode, self.swing_move);
        let search = Search {
            rising: self.rising(),
            percent: swing_mode == SwingMode::Percent && !self.price_lengths,
            history: self.history,
            show_developing: self.show_developing,
            keep_aged: self.keep_aged,
        };
        let levels = self.levels();
        stepper.run(data, from, &mut values, |state, bar| {
            let mut flags = [false; 3];
            let value = if usable(bar) {
                let mut row = [f64::NAN; 4];
                for (n, level) in state.levels[..levels].iter_mut().enumerate() {
                    let scale = if n == 0 { 1 } else { MAIN_SCALE };
                    let size = swing_move * scale as f64;
                    let changed = match swing_mode {
                        SwingMode::Bars => level.swings.push(
                            bar,
                            self.left.saturating_mul(scale),
                            self.right.saturating_mul(scale),
                            6,
                        ),
                        SwingMode::Price => level.swings.push_move(bar, |_| size, 6),
                        // Of the absolute price, so mirrored bars find the mirrored impulse.
                        SwingMode::Percent => {
                            level
                                .swings
                                .push_move(bar, |price| price.abs() * size / 100.0, 6)
                        }
                    };
                    let stepped = level.step(bar, changed, search, &mut flags);
                    // The values follow the sub-waves.
                    if n == 0 {
                        row = stepped;
                    }
                }
                IndicatorValue::Multiple(row.to_vec())
            } else {
                for level in &mut state.levels {
                    level.swings.skip();
                }
                IndicatorValue::None
            };
            // The bar's time-axis index, which level 0 counts on every bar, usable or not.
            let swings = &state.levels[0].swings;
            events.truncate(swings.position + swings.skipped - 1);
            events.push(flags);
            value
        });
        // A calculation on no bars steps none.
        events.truncate(values.len());
        self.events = events;
        let state = stepper.state();
        // Each level's developing construction ends at the current extreme, unless that breaks
        // a rule or the study keeps the ends it was saved with.
        self.shown = std::array::from_fn(|n| {
            let level = &state.levels[n];
            if n >= levels || !self.show_developing {
                return None;
            }
            let (pivots, oldest) = (&level.swings.pivots, level.oldest(search.keep_aged));
            (!self.confirmed_ends)
                .then(|| provisional(pivots, data, search.rising, search.percent, oldest))
                .flatten()
                .or_else(|| level.developing.clone())
        });
        let time = |time: DateTime<Utc>| time.format("%Y-%m-%d %H:%M").to_string();
        let describe = |main: bool, construction: &Construction| {
            let label = |k: usize| wave_label(main, construction.correction, k);
            let anchors = construction
                .anchors
                .iter()
                .enumerate()
                .map(|(k, anchor)| {
                    let name = if k == 0 { "Start".into() } else { label(k) };
                    format!("{name}:{:.2}", anchor.price)
                })
                .collect::<Vec<_>>()
                .join(" ");
            let direction = if construction.bullish() {
                "Bullish"
            } else {
                "Bearish"
            };
            let confirmed = construction.confirmed.map_or("-".into(), time);
            let wave = label(construction.wave());
            let prefix = match (levels, main) {
                (1, _) => "",
                (_, true) => "Main waves: ",
                _ => "Sub-waves: ",
            };
            vec![
                StudyCell::Text(format!("{prefix}{direction}, wave {wave}")),
                StudyCell::Text(confirmed),
                StudyCell::Text(anchors),
            ]
        };
        // Main waves first, each level's developing construction before its confirmed ones.
        self.table.rows = state.levels[..levels]
            .iter()
            .enumerate()
            .rev()
            .flat_map(|(n, level)| {
                self.shown[n]
                    .iter()
                    .chain(&level.confirmed)
                    .map(move |construction| describe(n == 1, construction))
            })
            .collect();
        // Studies saved before corrections were found keep their headings.
        let (heading, none) = if search.rising.is_some() {
            ("Pattern", "No pattern")
        } else {
            ("Impulse", "No impulse")
        };
        self.table.columns[0] = heading.into();
        if self.table.rows.is_empty() {
            let text = |text: &str| StudyCell::Text(text.into());
            self.table.rows.push(vec![text(none), text("-"), text("-")]);
        }
        self.stepper = stepper;
        self.values = values;
        self.draw();
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn table(&self) -> Option<&StudyTable> {
        Some(&self.table)
    }

    // Each holds on the bar of its event alone, at either wave level.
    fn alert_conditions(&self) -> Vec<String> {
        ["New pattern", "Potential wave", "Formed wave"]
            .map(str::to_owned)
            .into()
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        self.events.get(bar)?.get(condition).copied()
    }

    /// The nominal bar-count displacement; the bar mapping also accounts for skipped bars.
    /// Sized by price, the confirming bar, as the delay varies.
    fn plot_offset(&self, line: usize) -> isize {
        if line < 3 && self.swing_mode == SwingMode::Bars {
            -(self.right.min(isize::MAX as usize) as isize)
        } else {
            0
        }
    }

    fn plot_source_bar(&self, line: usize, bar: usize) -> Option<usize> {
        if line < 3 && self.swing_mode == SwingMode::Bars {
            let position = self.usable_indices.binary_search(&bar).ok()?;
            self.usable_indices
                .get(position.checked_add(self.right)?)
                .copied()
        } else {
            Some(bar)
        }
    }

    fn plot_display_bar(&self, line: usize, bar: usize) -> Option<usize> {
        if line < 3 && self.swing_mode == SwingMode::Bars {
            let position = self.usable_indices.binary_search(&bar).ok()?;
            self.usable_indices
                .get(position.checked_sub(self.right)?)
                .copied()
        } else {
            Some(bar)
        }
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        (line == 0).then(|| {
            let wave = self.values.value(3, bar)?;
            Some(if wave > 0.0 {
                self.colors[1]
            } else {
                self.colors[2]
            })
        })?
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors[line.min(2)],
            width: 1.0,
            // Dashes tell the developing legs apart.
            pattern: if line == 0 {
                crate::model::LineStyle::Dashed
            } else {
                crate::model::LineStyle::Solid
            },
            plot_type: match line {
                0 => crate::studies::PlotType::Circles,
                1 => crate::studies::PlotType::TriangleUp,
                _ => crate::studies::PlotType::TriangleDown,
            },
            visible: line < 3,
        }
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn labels(&self) -> &[StudyLabel] {
        &self.labels
    }

    #[cfg(feature = "drawings")]
    fn drawings(&self) -> &[crate::drawings::Drawing] {
        &self.drawings
    }

    /// Each construction takes the style of its own plot.
    #[cfg(feature = "drawings")]
    fn drawings_use_plot_style(&self) -> bool {
        false
    }

    #[cfg(feature = "drawings")]
    fn drawing_plot(&self, index: usize) -> Option<usize> {
        self.drawing_plots.get(index).copied()
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (old, new) in self.colors.iter_mut().zip(colors) {
            *old = new;
        }
        self.draw();
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    // Its drawings and labels cannot follow source bars onto another symbol or interval.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        let [bullish, bearish] = match self.rising() {
            Some(true) => ["Impulse", "Correction"],
            Some(false) => ["Correction", "Impulse"],
            None => ["Impulse", "Impulse"],
        };
        vec![
            "Developing Anchor".into(),
            format!("Confirmed Bullish {bullish}"),
            format!("Confirmed Bearish {bearish}"),
            "Wave".into(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::InputValue;

    const IMPULSE: [f64; 13] = [
        105.0, 100.0, 105.0, 110.0, 107.0, 104.0, 115.0, 125.0, 120.0, 115.0, 122.0, 130.0, 128.0,
    ];

    /// `IMPULSE`, then the swings 120, 126 and 110 of a correction.
    const CORRECTED: [f64; 19] = [
        105.0, 100.0, 105.0, 110.0, 107.0, 104.0, 115.0, 125.0, 120.0, 115.0, 122.0, 130.0, 128.0,
        120.0, 123.0, 126.0, 120.0, 110.0, 114.0,
    ];

    /// A sub-wave impulse inside a main wave impulse, with swings sized by a move of 2 and 6.
    const IMPULSES: [f64; 11] = [
        100.0, 110.0, 106.0, 122.0, 118.0, 130.0, 115.0, 175.0, 150.0, 190.0, 180.0,
    ];

    /// Saved on origin/main at 46b1b4b27 with swings sized by 1.5 percent.
    const SAVED_PERCENT: &str = r#"{"name":"Elliott Wave","inputs":[["legacy_impulses",{"Toggle":false}],["invert",{"Toggle":false}],["swing_mode",{"Choice":2}],["left",{"Length":5}],["right",{"Length":5}],["swing_move",{"Number":1.5}],["history",{"Length":5}],["show_developing",{"Toggle":true}],["projections",{"Toggle":false}],["as_drawings",{"Toggle":false}],["main_waves",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElliottWave.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Dashed","plot_type":"Circles","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;

    fn run(closes: &[f64]) -> (Vec<Bar>, ElliottWave) {
        run_with(closes, false)
    }

    /// Bars closing at `closes`, and a study with one bar on each side of a pivot and Invert
    /// pattern on when `invert` is, calculated on them.
    fn run_with(closes: &[f64], invert: bool) -> (Vec<Bar>, ElliottWave) {
        let hlc: Vec<_> = closes.iter().map(|&c| (c, c, c)).collect();
        let mut bars = super::super::hlc_bars(&hlc);
        for bar in &mut bars {
            if bar.close.is_nan() {
                *bar = Bar::whitespace(bar.time);
            }
        }
        let mut study = ElliottWave::new(1, 1, 5);
        if invert {
            study.set_input("invert", InputValue::Toggle(true)).unwrap();
        }
        study.calculate(&bars);
        (bars, study)
    }

    fn column(study: &ElliottWave, line: usize, len: usize) -> Vec<Option<f64>> {
        (0..len).map(|at| study.values().value(line, at)).collect()
    }

    /// Updates `study` bar by bar as a live feed does: each new last bar first arrives with its
    /// high, low and close doubled, then as it closed. `at_end` sees the study after each bar.
    fn stream(study: &mut ElliottWave, bars: &[Bar], mut at_end: impl FnMut(&ElliottWave, usize)) {
        study.calculate(&[]);
        for end in 1..=bars.len() {
            let mut revised = bars[..end].to_vec();
            let last = &mut revised[end - 1];
            (last.high, last.low, last.close) = (2.0 * last.high, 2.0 * last.low, 2.0 * last.close);
            study.update(&revised, end - 1);
            study.update(&bars[..end], end - 1);
            at_end(study, end);
        }
    }

    /// Labels as (bar, price, text, above, plot) and table rows as (pattern, confirmed, anchors)
    /// given for the rising case, as the study shows them on prices times `sign`: a negative sign
    /// negates the prices and swaps above and below, the confirmed plots, and bullish and bearish.
    fn expected(
        sign: f64,
        labels: &[(usize, f64, &str, bool, usize)],
        rows: &[(&str, &str, &str)],
    ) -> (Vec<StudyLabel>, Vec<Vec<StudyCell>>) {
        let mirrored = sign < 0.0;
        let labels = labels
            .iter()
            .map(|&(bar, price, text, above, plot)| StudyLabel {
                bar,
                price: sign * price,
                text: text.to_owned(),
                placement: if above != mirrored {
                    LabelPlacement::Above
                } else {
                    LabelPlacement::Below
                },
                plot: if mirrored { [0, 2, 1][plot] } else { plot },
            })
            .collect();
        let rows = rows
            .iter()
            .map(|&(pattern, confirmed, anchors)| {
                let (pattern, anchors) = if mirrored {
                    let swapped = pattern
                        .replace("Bullish", "Rising")
                        .replace("Bearish", "Bullish")
                        .replace("Rising", "Bearish");
                    (swapped, anchors.replace(':', ":-"))
                } else {
                    (pattern.to_owned(), anchors.to_owned())
                };
                Vec::from([pattern, confirmed.to_owned(), anchors].map(StudyCell::Text))
            })
            .collect();
        (labels, rows)
    }

    /// Pivots by hand with one bar on each side: low 100 (bar 1), high 110 (3), low 104 (5), high 125
    /// (7), low 115 (9) and high 130 (11), confirmed one bar later. Waves 1, 3 and 5 are 10, 21 and 15
    /// long, wave 2 stays over 100 and wave 4 over 110. Wave 3 is developing on bar 8 and wave 4 on
    /// bar 10, and the impulse is confirmed on bar 12. Negated prices with Invert pattern give the
    /// bearish impulse.
    #[test]
    fn impulses_are_developing_then_confirmed_without_changes() {
        let none = None;
        for sign in [1.0, -1.0] {
            let closes = IMPULSE.map(|c| sign * c);
            let (bars, study) = run_with(&closes, sign < 0.0);
            super::super::assert_replay_matches_batch(&study, &bars);
            let anchor = |price: f64| Some(sign * price);
            assert_eq!(
                column(&study, 0, 13),
                [
                    none,
                    none,
                    none,
                    none,
                    none,
                    none,
                    none,
                    none,
                    anchor(125.0),
                    none,
                    anchor(115.0),
                    none,
                    none
                ]
            );
            let confirmed = column(&study, if sign > 0.0 { 1 } else { 2 }, 13);
            assert_eq!(confirmed[..12], [none; 12]);
            assert_eq!(confirmed[12], anchor(130.0));
            assert_eq!(
                column(&study, if sign > 0.0 { 2 } else { 1 }, 13),
                [none; 13]
            );
            assert_eq!(study.plot_offset(0), -1);
            let rows = &study.table().unwrap().rows;
            assert_eq!(rows.len(), 1);
            let StudyCell::Text(anchors) = &rows[0][2] else {
                panic!()
            };
            let expected: Vec<_> = [100.0, 110.0, 104.0, 125.0, 115.0, 130.0]
                .iter()
                .enumerate()
                .map(|(n, p)| match n {
                    0 => format!("Start:{:.2}", sign * p),
                    _ => format!("{n}:{:.2}", sign * p),
                })
                .collect();
            // A bearish impulse starts at a high, so its anchors are the negated prices.
            assert_eq!(anchors, &expected.join(" "));
            assert_eq!(rows[0][1], StudyCell::Text("1970-01-13 00:00".into()));
        }
    }

    /// The developing wave ends at the current extreme, here with projections on. On `IMPULSE`
    /// up to bar 7, the pivots 100, 110 and 104 and the high at 125 develop wave 3, and wave 4 is
    /// projected to 125 - 0.382 * 21 = 116.978, two bars (as wave 2 took) after bar 7. Up to bar
    /// 9, the low at 115 ends wave 4, projected to 115 + min(10, 21) = 125 two bars (as wave 1
    /// took) later. On bars 10 and 11 the highs at 122 and 130 end wave 5, which projects nothing,
    /// and on bar 12 the impulse is confirmed and nothing develops. After the high at 125 is
    /// confirmed on bar 8, a bar 9 high at 127 passes it and ends wave 3 there, projecting wave 4
    /// to 127 - 0.382 * 23 = 118.214, while a bar 9 low at 108, under the end of wave 1, is no
    /// wave 4 and leaves wave 3 at its pivot. Negated prices with Invert pattern give the mirrored
    /// results, and a live feed the same as a calculation on its bars.
    #[test]
    fn developing_wave_follows_the_current_extreme() {
        type Labels = &'static [(usize, f64, &'static str, bool, usize)];
        type Table = &'static [(&'static str, &'static str, &'static str)];
        // Bars as (high, low, close), and for the rising case the labels as (bar, price, text,
        // above, plot) and the table rows as (pattern, confirmed, anchors).
        type Row = (Vec<(f64, f64, f64)>, Labels, Table);
        let flat = |end: usize| -> Vec<(f64, f64, f64)> {
            IMPULSE[..end]
                .iter()
                .map(|&close| (close, close, close))
                .collect()
        };
        // `IMPULSE` up to bar 8, then `last`.
        let after = |last: (f64, f64, f64)| [flat(9), vec![last]].concat();
        let rows: [Row; 7] = [
            (
                flat(8),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (7, 125.0, "3", true, 0),
                    (9, 116.978, "4", false, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 3",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:125.00",
                )],
            ),
            (
                flat(10),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (7, 125.0, "3", true, 0),
                    (9, 115.0, "4", false, 0),
                    (11, 125.0, "5", true, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 4",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00",
                )],
            ),
            (
                flat(11),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (7, 125.0, "3", true, 0),
                    (9, 115.0, "4", false, 0),
                    (10, 122.0, "5", true, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 5",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00 5:122.00",
                )],
            ),
            (
                flat(12),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (7, 125.0, "3", true, 0),
                    (9, 115.0, "4", false, 0),
                    (11, 130.0, "5", true, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 5",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00 5:130.00",
                )],
            ),
            (
                flat(13),
                &[
                    (3, 110.0, "1", true, 1),
                    (5, 104.0, "2", false, 1),
                    (7, 125.0, "3", true, 1),
                    (9, 115.0, "4", false, 1),
                    (11, 130.0, "5", true, 1),
                ],
                &[(
                    "Sub-waves: Bullish, wave 5",
                    "1970-01-13 00:00",
                    "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00 5:130.00",
                )],
            ),
            (
                after((127.0, 119.0, 126.0)),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (9, 127.0, "3", true, 0),
                    (11, 118.214, "4", false, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 3",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:127.00",
                )],
            ),
            (
                after((120.0, 108.0, 115.0)),
                &[
                    (3, 110.0, "1", true, 0),
                    (5, 104.0, "2", false, 0),
                    (7, 125.0, "3", true, 0),
                    (9, 116.978, "4", false, 0),
                ],
                &[(
                    "Sub-waves: Bullish, wave 3",
                    "-",
                    "Start:100.00 1:110.00 2:104.00 3:125.00",
                )],
            ),
        ];
        for (row, (hlc, labels, table)) in rows.iter().enumerate() {
            for sign in [1.0, -1.0] {
                let case = format!("row {row} sign {sign}");
                let signed: Vec<_> = hlc
                    .iter()
                    .map(|&(high, low, close)| {
                        if sign > 0.0 {
                            (high, low, close)
                        } else {
                            (-low, -high, -close)
                        }
                    })
                    .collect();
                let bars = super::super::hlc_bars(&signed);
                let mut study = ElliottWave::new(1, 1, 5);
                for (id, on) in [("invert", sign < 0.0), ("projections", true)] {
                    study.set_input(id, InputValue::Toggle(on)).unwrap();
                }
                study.calculate(&bars);
                super::super::assert_replay_matches_batch(&study, &bars);
                let (labels, table) = expected(sign, labels, table);
                assert_eq!(study.labels(), labels, "{case}");
                assert_eq!(study.table().unwrap().rows, table, "{case}");
                let mut streamed = study.clone();
                stream(&mut streamed, &bars, |streamed, end| {
                    let mut fresh = study.clone();
                    fresh.calculate(&bars[..end]);
                    assert_eq!(streamed.labels(), fresh.labels(), "{case} streamed {end}");
                    assert_eq!(streamed.table(), fresh.table(), "{case} streamed {end}");
                });
            }
        }
    }

    /// Pivots by hand with one bar on each side. After the high at 150 (bar 1), the low at 135,
    /// the high at 145 and the low at 125 (bars 2 to 4) are a falling zigzag: wave b, 10 long, is
    /// shorter than wave a, 15 long, and wave c ends under 135, so it is confirmed on bar 5. With
    /// Invert pattern the same pivots are a falling impulse developing to wave 4 at the last
    /// close. After `IMPULSE`,
    /// the swings 120, 126 and 110 from its end at 130 are a correction confirmed on bar 18. A
    /// wave b back to 150, or a wave c ending at 135, is none. Negated prices with Invert pattern
    /// the other way give the mirrored results.
    #[test]
    fn corrections_run_against_the_impulses_and_invert_with_them() {
        // Values as (line, bar, value) and table rows as (bullish, wave, confirmed, anchors).
        type Row = (
            &'static [f64],
            bool,
            &'static [(usize, usize, f64)],
            &'static [(bool, &'static str, &'static str, &'static str)],
        );
        let zigzag: &[f64] = &[140.0, 150.0, 135.0, 145.0, 125.0, 130.0];
        let corrected: &[f64] = &CORRECTED;
        let rows: [Row; 6] = [
            (
                &[140.0, 150.0, 135.0, 145.0, 125.0, f64::NAN, 130.0],
                false,
                &[(2, 6, 125.0), (3, 6, -3.0)],
                &[(
                    false,
                    "c",
                    "1970-01-07 00:00",
                    "Start:150.00 a:135.00 b:145.00 c:125.00",
                )],
            ),
            (
                zigzag,
                false,
                &[(2, 5, 125.0), (3, 5, -3.0)],
                &[(
                    false,
                    "c",
                    "1970-01-06 00:00",
                    "Start:150.00 a:135.00 b:145.00 c:125.00",
                )],
            ),
            (
                zigzag,
                true,
                &[(0, 5, 125.0), (3, 5, -3.0)],
                &[(
                    false,
                    "4",
                    "-",
                    "Start:150.00 1:135.00 2:145.00 3:125.00 4:130.00",
                )],
            ),
            (
                corrected,
                false,
                &[
                    (0, 8, 125.0),
                    (3, 8, 3.0),
                    (0, 10, 115.0),
                    (3, 10, 4.0),
                    (1, 12, 130.0),
                    (3, 12, 5.0),
                    (2, 18, 110.0),
                    (3, 18, -3.0),
                ],
                &[
                    (
                        false,
                        "c",
                        "1970-01-19 00:00",
                        "Start:130.00 a:120.00 b:126.00 c:110.00",
                    ),
                    (
                        true,
                        "5",
                        "1970-01-13 00:00",
                        "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00 5:130.00",
                    ),
                ],
            ),
            (&[140.0, 150.0, 135.0, 150.0, 125.0, 130.0], false, &[], &[]),
            (&[140.0, 150.0, 135.0, 145.0, 135.0, 140.0], false, &[], &[]),
        ];
        for (row, (closes, flip, values, table)) in rows.into_iter().enumerate() {
            for sign in [1.0, -1.0] {
                let mirrored = sign < 0.0;
                let invert = mirrored != flip;
                let signed: Vec<_> = closes.iter().map(|c| sign * c).collect();
                let (bars, study) = run_with(&signed, invert);
                super::super::assert_replay_matches_batch(&study, &bars);
                let case = format!("row {row} sign {sign}");
                if row == 0 {
                    let line = if mirrored { 1 } else { 2 };
                    assert_eq!(
                        study
                            .labels()
                            .iter()
                            .find(|label| label.text == "c")
                            .unwrap()
                            .bar,
                        4
                    );
                    assert_eq!(study.values().value(line, 6), Some(sign * 125.0));
                    assert_eq!(
                        [study.plot_value(line, 4), study.plot_value(line, 5)],
                        [Some(sign * 125.0), None],
                        "{case} pivot marker"
                    );
                }
                // Mirrored, the confirmed plots swap and prices and wave numbers change sign.
                let mut expected = vec![vec![None; bars.len()]; 4];
                for &(line, bar, value) in values {
                    let line = if mirrored { [0, 2, 1, 3][line] } else { line };
                    expected[line][bar] = Some(sign * value);
                }
                for (line, want) in expected.iter().enumerate() {
                    assert_eq!(
                        &column(&study, line, bars.len()),
                        want,
                        "{case} line {line}"
                    );
                }
                let text = |text: &str| StudyCell::Text(text.into());
                // Main waves find nothing in these short series, so every row is a sub-wave.
                let mut cells: Vec<_> = table
                    .iter()
                    .map(|&(bullish, wave, confirmed, anchors)| {
                        let direction = if bullish != mirrored {
                            "Bullish"
                        } else {
                            "Bearish"
                        };
                        let anchors = if mirrored {
                            anchors.replace(':', ":-")
                        } else {
                            anchors.to_owned()
                        };
                        vec![
                            text(&format!("Sub-waves: {direction}, wave {wave}")),
                            text(confirmed),
                            text(&anchors),
                        ]
                    })
                    .collect();
                if cells.is_empty() {
                    cells.push(vec![text("No pattern"), text("-"), text("-")]);
                }
                let shown = study.table().unwrap();
                assert_eq!(shown.columns[0], "Pattern", "{case}");
                assert_eq!(shown.rows, cells, "{case}");
                assert_eq!(
                    study.line_names()[1..3],
                    if invert {
                        ["Confirmed Bullish Correction", "Confirmed Bearish Impulse"]
                    } else {
                        ["Confirmed Bullish Impulse", "Confirmed Bearish Correction"]
                    },
                    "{case}"
                );
            }
        }
        // Different delays on developing anchors, a confirmed impulse and its correction
        // must not move anchors that were already drawn.
        let mut delayed = corrected.to_vec();
        for at in [18, 12, 8] {
            delayed.insert(at, f64::NAN);
        }
        for sign in [1.0, -1.0] {
            let signed: Vec<_> = delayed.iter().map(|price| sign * price).collect();
            let (bars, study) = run_with(&signed, sign < 0.0);
            for (line, source, pivot, price) in [
                (0, 9, 7, 125.0),
                (0, 11, 10, 115.0),
                (1, 14, 12, 130.0),
                (2, 21, 19, 110.0),
            ] {
                let line = if sign < 0.0 { [0, 2, 1][line] } else { line };
                assert_eq!(study.values().value(line, source), Some(sign * price));
                assert_eq!(study.plot_value(line, pivot), Some(sign * price));
                assert_eq!(study.plot_value(line, pivot + 1), None);
            }
            let mut streamed = study.clone();
            streamed.calculate(&[]);
            for end in 1..=bars.len() {
                let mut fresh = study.clone();
                fresh.calculate(&bars[..end]);
                for _ in 0..2 {
                    streamed.update(&bars[..end], end - 1);
                    for line in 0..4 {
                        for at in 0..end {
                            assert_eq!(streamed.plot_value(line, at), fresh.plot_value(line, at));
                        }
                    }
                    assert_eq!(streamed.labels(), fresh.labels());
                    assert_eq!(streamed.table(), fresh.table());
                }
            }
        }
    }

    /// After the impulse of `CORRECTED` ends at 130 on bar 11, the lows at 120 and 110 and the
    /// high at 126 between them are a falling zigzag. Before the low at 110 is confirmed as a
    /// pivot, the correction develops at wave c there, and wave c is projected as long as wave a
    /// from the end of wave b, to 126 - (130 - 120) = 116 two bars (as wave a took) after bar 15.
    /// Up to bar 16 the low at 120 only reaches the end of wave a, so nothing develops, and on bar
    /// 18 the confirmed correction takes the place of the developing one. Negated prices with
    /// Invert pattern give the mirrored results.
    #[test]
    fn developing_corrections_end_at_the_current_extreme_with_wave_c_projected() {
        type Labels = &'static [(usize, f64, &'static str, bool, usize)];
        type Table = &'static [(&'static str, &'static str, &'static str)];
        let impulse: Labels = &[
            (3, 110.0, "1", true, 1),
            (5, 104.0, "2", false, 1),
            (7, 125.0, "3", true, 1),
            (9, 115.0, "4", false, 1),
            (11, 130.0, "5", true, 1),
        ];
        let impulse_row: Table = &[(
            "Sub-waves: Bullish, wave 5",
            "1970-01-13 00:00",
            "Start:100.00 1:110.00 2:104.00 3:125.00 4:115.00 5:130.00",
        )];
        // The bars, and for the rising case the labels after the impulse's as (bar, price, text,
        // above, plot) and the table rows before the impulse's as (pattern, confirmed, anchors).
        let rows: [(usize, Labels, Table); 3] = [
            (17, &[], &[]),
            (
                18,
                &[
                    (13, 120.0, "a", false, 0),
                    (15, 126.0, "b", true, 0),
                    (17, 110.0, "c", false, 0),
                    (17, 116.0, "c", false, 0),
                ],
                &[(
                    "Sub-waves: Bearish, wave c",
                    "-",
                    "Start:130.00 a:120.00 b:126.00 c:110.00",
                )],
            ),
            (
                19,
                &[
                    (13, 120.0, "a", false, 2),
                    (15, 126.0, "b", true, 2),
                    (17, 110.0, "c", false, 2),
                ],
                &[(
                    "Sub-waves: Bearish, wave c",
                    "1970-01-19 00:00",
                    "Start:130.00 a:120.00 b:126.00 c:110.00",
                )],
            ),
        ];
        for (end, labels, table) in rows {
            for sign in [1.0, -1.0] {
                let case = format!("end {end} sign {sign}");
                let signed: Vec<_> = CORRECTED[..end].iter().map(|c| sign * c).collect();
                let (bars, mut study) = run_with(&signed, sign < 0.0);
                study
                    .set_input("projections", InputValue::Toggle(true))
                    .unwrap();
                study.calculate(&bars);
                let (labels, table) = expected(
                    sign,
                    &[impulse, labels].concat(),
                    &[table, impulse_row].concat(),
                );
                assert_eq!(study.labels(), labels, "{case}");
                assert_eq!(study.table().unwrap().rows, table, "{case}");
                // The legs in the Developing Anchor style, the projected one last.
                #[cfg(feature = "drawings")]
                {
                    let legs: &[[(f32, f64); 2]] = match end {
                        18 => &[
                            [(11.0, 130.0), (13.0, 120.0)],
                            [(13.0, 120.0), (15.0, 126.0)],
                            [(15.0, 126.0), (17.0, 110.0)],
                            [(15.0, 126.0), (17.0, 116.0)],
                        ],
                        _ => &[],
                    };
                    let legs: Vec<_> = legs
                        .iter()
                        .map(|leg| leg.map(|(bar, price)| (bar, sign * price)).to_vec())
                        .collect();
                    let drawn: Vec<Vec<_>> = study
                        .drawings()
                        .iter()
                        .enumerate()
                        .filter(|&(index, _)| study.drawing_plot(index) == Some(0))
                        .map(|(_, drawing)| {
                            let points = drawing.chart_points.iter();
                            points.map(|point| (point.bar_idx, point.price)).collect()
                        })
                        .collect();
                    assert_eq!(drawn, legs, "{case} legs");
                }
            }
        }
    }

    /// A study saved before Invert pattern, here as the release before it saved one with one bar
    /// on each side of a pivot, restores its search: after the top at 150 it finds a falling
    /// impulse at wave 3 rather than a correction, under the heading and names it had, and saved
    /// again it restores the same. Settings applied with Invert pattern turned on and the hidden
    /// flag as it stood end that search; restoring the snapshot taken before, as Cancel and undo
    /// do, brings it back, and turning the pattern off in a later edit finds the correction.
    #[test]
    fn saves_without_invert_pattern_keep_impulses_in_both_directions() {
        use crate::studies::StudyTemplate;
        // Saved on origin/main at b6346e7a9.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Elliott Wave","inputs":[["swing_mode",{"Choice":0}],["left",{"Length":1}],["right",{"Length":1}],["swing_move",{"Number":5.0}],["history",{"Length":5}],["show_developing",{"Toggle":true}],["projections",{"Toggle":false}],["as_drawings",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElliottWave.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Dashed","plot_type":"Circles","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let (bars, _) = run(&[140.0, 150.0, 135.0, 145.0, 125.0, 130.0]);
        // The table heading, and on bar 5 the developing anchor and the confirmed bearish price.
        let found = |study: &mut Box<dyn Indicator>| {
            study.calculate(&bars);
            let values = study.values();
            let heading = study.table().unwrap().columns[0].clone();
            (heading, values.value(0, 5), values.value(2, 5))
        };
        let two_way = ("Impulse".to_owned(), Some(125.0), None);
        let mut study = saved.create().unwrap();
        assert_eq!(found(&mut study), two_way);
        let rows = &study.table().unwrap().rows;
        assert_eq!(rows[0][0], StudyCell::Text("Bearish, wave 3".into()));
        assert_eq!(
            study.line_names()[1..3],
            ["Confirmed Bullish Impulse", "Confirmed Bearish Impulse"]
        );
        let mut again = StudyTemplate::from_study(study.as_ref()).create().unwrap();
        assert_eq!(found(&mut again), two_way, "saved again");
        // Settings apply every input, the hidden flag as it stood included.
        let with_invert = |study: &dyn Indicator, invert: bool| -> Vec<(String, InputValue)> {
            let inputs = study.inputs().into_iter();
            inputs
                .map(|input| match input.id.as_str() {
                    "invert" => (input.id, InputValue::Toggle(invert)),
                    _ => (input.id, input.value),
                })
                .collect()
        };
        let before = study.snapshot_settings();
        let settings = study.settings();
        let inverted = with_invert(study.as_ref(), true);
        study.apply_settings(&inverted, settings.clone()).unwrap();
        assert_eq!(
            found(&mut study),
            ("Pattern".to_owned(), Some(125.0), None),
            "inverted"
        );
        study.restore_settings(&before).unwrap();
        assert_eq!(found(&mut study), two_way, "cancelled");
        study.apply_settings(&inverted, settings.clone()).unwrap();
        let upright = with_invert(study.as_ref(), false);
        study.apply_settings(&upright, settings).unwrap();
        assert_eq!(
            found(&mut study),
            ("Pattern".to_owned(), None, Some(125.0)),
            "inverted, then not"
        );
    }

    /// A study saved before the developing wave followed the current extreme, here as the release
    /// before it saved one with one bar on each side of a pivot, keeps ending it at its last
    /// confirmed pivot: on `IMPULSE` up to bar 11 it ends wave 4 at 115 on bar 9, where a new
    /// study ends wave 5 at 130 on bar 11. Settings applied with the wave hidden and the hidden
    /// flag as it stood, then cancelled, keep that; hiding the wave and showing it again in a later
    /// edit follows the current extreme.
    #[test]
    fn saves_before_the_current_extreme_end_the_developing_wave_at_a_pivot() {
        use crate::studies::StudyTemplate;
        // Saved on origin/main at 2da2b960a.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Elliott Wave","inputs":[["legacy_impulses",{"Toggle":false}],["keep_aged",{"Toggle":false}],["price_lengths",{"Toggle":false}],["invert",{"Toggle":false}],["swing_mode",{"Choice":0}],["left",{"Length":1}],["right",{"Length":1}],["swing_move",{"Number":5.0}],["history",{"Length":5}],["show_developing",{"Toggle":true}],["projections",{"Toggle":false}],["as_drawings",{"Toggle":false}],["main_waves",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElliottWave.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Dashed","plot_type":"Circles","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let (bars, new) = run(&IMPULSE[..12]);
        // The last label and the developing row's pattern.
        fn end(study: &dyn Indicator) -> (usize, f64, String, StudyCell) {
            let label = study.labels().last().unwrap();
            let pattern = study.table().unwrap().rows[0][0].clone();
            (label.bar, label.price, label.text.clone(), pattern)
        }
        let wave = |wave: &str| StudyCell::Text(format!("Sub-waves: Bullish, wave {wave}"));
        let followed = (11, 130.0, "5".to_owned(), wave("5"));
        let pinned = (9, 115.0, "4".to_owned(), wave("4"));
        assert_eq!(end(&new), followed);
        let mut study = saved.create().unwrap();
        study.calculate(&bars);
        assert_eq!(end(study.as_ref()), pinned, "restored");
        // Settings apply every input, the hidden flag as it stood first.
        let shown = |study: &dyn Indicator, on: bool| -> Vec<(String, InputValue)> {
            let inputs = study.inputs().into_iter();
            inputs
                .map(|input| match input.id.as_str() {
                    "show_developing" => (input.id, InputValue::Toggle(on)),
                    _ => (input.id, input.value),
                })
                .collect()
        };
        let before = study.snapshot_settings();
        let settings = study.settings();
        let hidden = shown(study.as_ref(), false);
        study.apply_settings(&hidden, settings.clone()).unwrap();
        study.restore_settings(&before).unwrap();
        study.calculate(&bars);
        assert_eq!(end(study.as_ref()), pinned, "cancelled");
        study.apply_settings(&hidden, settings.clone()).unwrap();
        let again = shown(study.as_ref(), true);
        study.apply_settings(&again, settings).unwrap();
        study.calculate(&bars);
        assert_eq!(end(study.as_ref()), followed, "hidden, then shown");
    }

    /// Wave 3 shorter than waves 1 and 5 breaks the rule: with P3 = 112, P4 = 111 and P5 = 130
    /// the waves are 10, 8 and 19, so nothing is confirmed. The pivots from the 104 low are a new
    /// wave 3 on bar 12. A close under the end of wave 1 ends the developing wave on the bar.
    #[test]
    fn invalid_sequences_are_not_confirmed() {
        let (_, study) = run(&[
            105.0, 100.0, 105.0, 110.0, 107.0, 104.0, 108.0, 112.0, 111.5, 111.0, 120.0, 130.0,
            128.0,
        ]);
        assert_eq!(column(&study, 1, 13), [None; 13]);
        assert_eq!(study.values().value(0, 12), Some(130.0));
        assert_eq!(study.values().value(3, 12), Some(3.0));
        // The impulse up to bar 8, then a close at 108 under 110.
        let (_, study) = run(&[
            105.0, 100.0, 105.0, 110.0, 107.0, 104.0, 115.0, 125.0, 120.0, 108.0,
        ]);
        assert_eq!(study.values().value(0, 8), Some(125.0));
        let rows = &study.table().unwrap().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], StudyCell::Text("No pattern".into()));
        // Outside bars can be both pivot kinds and leave alternating kinds whose prices
        // do not alternate: 110, 120, 108, 100 is not a falling zigzag.
        let ranges = [
            (100.0, 90.0),
            (110.0, 95.0),
            (100.0, 96.0),
            (150.0, 80.0),
            (140.0, 130.0),
            (145.0, 120.0),
            (150.0, 130.0),
            (160.0, 80.0),
            (100.0, 90.0),
            (105.0, 92.0),
            (104.0, 95.0),
            (108.0, 103.0),
            (107.0, 100.0),
            (110.0, 104.0),
        ];
        for sign in [1.0, -1.0] {
            let hlc: Vec<_> = ranges
                .iter()
                .map(|&(high, low)| {
                    let (high, low) = if sign > 0.0 {
                        (high, low)
                    } else {
                        (-low, -high)
                    };
                    (high, low, (high + low) / 2.0)
                })
                .collect();
            let bars = super::super::hlc_bars(&hlc);
            let mut study = ElliottWave::new(1, 1, 5);
            study
                .set_input("invert", InputValue::Toggle(sign < 0.0))
                .unwrap();
            study.calculate(&bars);
            let mut streamed = study.clone();
            streamed.calculate(&[]);
            for end in 1..=bars.len() {
                streamed.update(&bars[..end], end - 1);
                streamed.update(&bars[..end], end - 1);
            }
            for study in [&study, &streamed] {
                assert_eq!(
                    study.table().unwrap().rows[0][0],
                    StudyCell::Text("No pattern".into())
                );
                assert!(study.labels().is_empty());
                #[cfg(feature = "drawings")]
                assert!(study.drawings().is_empty());
                for line in [1, 2] {
                    assert_eq!(column(study, line, bars.len()), vec![None; bars.len()]);
                }
            }
            super::super::assert_replay_matches_batch(&study, &bars);
        }
    }

    /// `IMPULSE` and a close at 122 that moves 8 back from the last high. Sized by a price move
    /// of 6, or 5.2% of the pivot price, the pivots are low 100 (confirmed on bar 3), high 110
    /// (bar 5, a fall of exactly 6), low 104 (6), high 125 (9), low 115 (10) and high 130 (13).
    /// With a move of 7, or 5.5%, the 6 fall from 110 is too short and the pivots are 100, 125,
    /// 115 and 130, so nothing is confirmed. Negated prices with Invert pattern give the bearish
    /// impulse.
    #[test]
    fn impulses_follow_price_and_percent_swing_sizes() {
        let mut closes = IMPULSE.to_vec();
        closes.push(122.0);
        for (mode, swing_move, impulse) in [
            (1, 6.0, true),
            (2, 5.2, true),
            (1, 7.0, false),
            (2, 5.5, false),
        ] {
            for sign in [1.0, -1.0] {
                let signed: Vec<_> = closes.iter().map(|c| sign * c).collect();
                let (bars, mut study) = run_with(&signed, sign < 0.0);
                study
                    .set_input("swing_mode", InputValue::Choice(mode))
                    .unwrap();
                study
                    .set_input("swing_move", InputValue::Number(swing_move))
                    .unwrap();
                study.calculate(&bars);
                super::super::assert_replay_matches_batch(&study, &bars);
                let row = format!("mode {mode} move {swing_move} sign {sign}");
                let (line, other) = if sign > 0.0 { (1, 2) } else { (2, 1) };
                assert_eq!(column(&study, other, 14), [None; 14], "{row}");
                if !impulse {
                    assert_eq!(column(&study, line, 14), [None; 14], "{row}");
                    continue;
                }
                let mut confirmed = [None; 14];
                confirmed[13] = Some(sign * 130.0);
                assert_eq!(column(&study, line, 14), confirmed, "{row}");
                let mut developing = [None; 14];
                developing[9] = Some(sign * 125.0);
                developing[10] = Some(sign * 115.0);
                assert_eq!(column(&study, 0, 14), developing, "{row}");
                assert_eq!(study.plot_offset(0), 0);
                let rows = &study.table().unwrap().rows;
                let expected: Vec<_> = [100.0, 110.0, 104.0, 125.0, 115.0, 130.0]
                    .iter()
                    .enumerate()
                    .map(|(n, p)| match n {
                        0 => format!("Start:{:.2}", sign * p),
                        _ => format!("{n}:{:.2}", sign * p),
                    })
                    .collect();
                assert_eq!(rows.len(), 1, "{row}");
                assert_eq!(rows[0][2], StudyCell::Text(expected.join(" ")), "{row}");
                assert_eq!(rows[0][1], StudyCell::Text("1970-01-14 00:00".into()));
            }
        }
        // Wide bars cannot confirm their own extremes or reverse a leg they extend. Equal
        // extremes keep the first bar, zero thresholds still need a move, and skips keep indices.
        type SwingRow = (
            &'static [(f64, f64, f64)],
            f64,
            &'static [(usize, f64, bool)],
        );
        let rows: [SwingRow; 6] = [
            (&[(20.0, 0.0, 10.0)], 0.0, &[]),
            (&[(10.0, 5.0, 8.0), (20.0, 0.0, 10.0)], 6.0, &[]),
            (
                &[
                    (10.0, 10.0, 10.0),
                    (10.0, 10.0, 10.0),
                    (12.0, 12.0, 12.0),
                    (11.0, 11.0, 11.0),
                ],
                1.0,
                &[(0, 10.0, false), (2, 12.0, true)],
            ),
            (
                &[(10.0, 10.0, 10.0), (12.0, 12.0, 12.0), (15.0, 5.0, 10.0)],
                1.0,
                &[(0, 10.0, false)],
            ),
            (
                &[
                    (f64::NAN, 10.0, 10.0),
                    (10.0, 10.0, 10.0),
                    (12.0, 12.0, 12.0),
                    (11.0, 11.0, 11.0),
                ],
                1.0,
                &[(1, 10.0, false), (2, 12.0, true)],
            ),
            (&[(10.0, 10.0, 10.0), (10.0, 10.0, 10.0)], 0.0, &[]),
        ];
        for (row, (hlc, threshold, expected)) in rows.into_iter().enumerate() {
            let mut study = ElliottWave::default();
            study
                .set_input("swing_mode", InputValue::Choice(1))
                .unwrap();
            study
                .set_input("swing_move", InputValue::Number(threshold))
                .unwrap();
            let bars = super::super::hlc_bars(hlc);
            study.calculate(&bars);
            let pivots: Vec<_> = study.stepper.state().levels[0]
                .swings
                .pivots
                .iter()
                .map(|pivot| (pivot.index, pivot.price, pivot.high))
                .collect();
            assert_eq!(pivots, expected, "swing row {row}");
            super::super::assert_replay_matches_batch(&study, &bars);
        }
    }

    /// Pivots by hand with a swing move of 0.9, in price or percent: low 100, high 110, low 109,
    /// high 119.5, low 118 and high 130.5 on bars 0 to 5, confirmed one bar later; main waves find
    /// the 100 low alone. In price, waves 1, 3 and 5 are 10, 10.5 and 12.5 long, so the impulse is
    /// confirmed on bar 6. In percent of each wave's start they are 10%, 9.63% (10.5 of 109) and
    /// 10.59% (12.5 of 118): wave 3 is the shortest, and the longest valid impulse is 109, 119.5,
    /// 118, 130.5, developing at wave 3. A study saved with Percent before percentage lengths keeps
    /// comparing prices until Swing size leaves Percent, and Cancel brings that back. Negated
    /// prices with Invert pattern give the mirrored results.
    #[test]
    fn percent_swings_compare_percentage_wave_lengths() {
        use crate::studies::StudyTemplate;
        use InputValue::{Choice, Number, Toggle};
        let saved = || -> StudyTemplate { serde_json::from_str(SAVED_PERCENT).unwrap() };
        let closes = [100.0, 110.0, 109.0, 119.5, 118.0, 130.5, 129.0];
        // Swing size, restored from the save, and on bar 6 the developing anchor, the confirmed
        // price and the wave.
        for (mode, restored, developing, confirmed, wave) in [
            (1, false, None, Some(130.5), 5.0),
            (2, false, Some(130.5), None, 3.0),
            (2, true, None, Some(130.5), 5.0),
        ] {
            for sign in [1.0, -1.0] {
                let signed: Vec<_> = closes.iter().map(|c| sign * c).collect();
                let (bars, study) = run_with(&signed, sign < 0.0);
                let mut study: Box<dyn Indicator> = if restored {
                    saved().create().unwrap()
                } else {
                    Box::new(study)
                };
                for (id, value) in [
                    ("invert", Toggle(sign < 0.0)),
                    ("swing_mode", Choice(mode)),
                    ("swing_move", Number(0.9)),
                ] {
                    study.set_input(id, value).unwrap();
                }
                study.calculate(&bars);
                super::super::assert_replay_matches_batch(study.as_ref(), &bars);
                let (line, other) = if sign > 0.0 { (1, 2) } else { (2, 1) };
                let at = |line: usize| study.values().value(line, 6);
                assert_eq!(
                    [at(0), at(line), at(other), at(3)],
                    [
                        developing.map(|price| sign * price),
                        confirmed.map(|price| sign * price),
                        None,
                        Some(sign * wave)
                    ],
                    "mode {mode} restored {restored} sign {sign}"
                );
            }
        }
        let (bars, _) = run(&closes);
        let mut study = saved().create().unwrap();
        study.set_input("swing_move", Number(0.9)).unwrap();
        let confirmed = |study: &mut Box<dyn Indicator>| {
            study.calculate(&bars);
            study.values().value(1, 6)
        };
        // Settings apply every input, the hidden flag as it stood first.
        let with_mode = |study: &dyn Indicator, mode: usize| -> Vec<(String, InputValue)> {
            let inputs = study.inputs().into_iter();
            inputs
                .map(|input| match input.id.as_str() {
                    "swing_mode" => (input.id, Choice(mode)),
                    _ => (input.id, input.value),
                })
                .collect()
        };
        let before = study.snapshot_settings();
        let settings = study.settings();
        let by_bars = with_mode(study.as_ref(), 0);
        study.apply_settings(&by_bars, settings.clone()).unwrap();
        let by_percent = with_mode(study.as_ref(), 2);
        study.apply_settings(&by_percent, settings).unwrap();
        assert_eq!(confirmed(&mut study), None, "Percent left and chosen again");
        study.restore_settings(&before).unwrap();
        assert_eq!(confirmed(&mut study), Some(130.5), "cancelled");
    }

    /// `IMPULSES` sized by 1.5% (main waves 4.5%), then closes at 180 that change no swing, up to
    /// 607 bars. Up to 600 bars every construction stays listed, as on the first 11 bars: the main
    /// and the sub-wave impulses start on bar 0 and the developing sub-wave impulse on bar 6. From
    /// 601 bars on, bar 0 lies before the latest 600, so the two impulses starting there leave
    /// the table, labels and drawings; from 607 bars on the developing one does too. The values
    /// they left on their bars stay, a live feed gives the same results and a study saved before
    /// the age limit keeps every construction.
    ///
    /// Pivots that wait past 600 bars before gaining a fourth pivot (`[100, 110, 106, ..., 106,
    /// 122, 118]` sized by a price move of 2, 605 bars) also find nothing on bar 604, neither as a
    /// developing impulse nor, with Invert pattern on, as a confirmed correction; with `keep_aged`
    /// on, both are found.
    #[test]
    fn constructions_age_out_after_600_bars() {
        use crate::studies::StudyTemplate;
        let mut closes = IMPULSES.to_vec();
        closes.resize(607, 180.0);
        let (bars, mut study) = run(&closes);
        study
            .set_input("swing_mode", InputValue::Choice(2))
            .unwrap();
        study
            .set_input("swing_move", InputValue::Number(1.5))
            .unwrap();
        let fresh = |end: usize| {
            let mut fresh = study.clone();
            fresh.calculate(&bars[..end]);
            fresh
        };
        let patterns = |study: &ElliottWave| -> Vec<String> {
            let rows = &study.table().unwrap().rows;
            rows.iter()
                .map(|row| {
                    let StudyCell::Text(text) = &row[0] else {
                        panic!()
                    };
                    text.clone()
                })
                .collect()
        };
        let first = fresh(11);
        assert_eq!(patterns(&first).len(), 3);
        fn shown_labels(study: &ElliottWave) -> Vec<(usize, f64, &str, usize)> {
            let labels = study.labels().iter();
            labels
                .map(|l| (l.bar, l.price, l.text.as_str(), l.plot))
                .collect()
        }
        let mut streamed = study.clone();
        stream(&mut streamed, &bars, |streamed, end| {
            if ![600, 601, 606, 607].contains(&end) {
                return;
            }
            let fresh = fresh(end);
            assert_eq!(streamed.table(), fresh.table(), "{end} streamed");
            assert_eq!(streamed.labels(), fresh.labels(), "{end} streamed");
            match end {
                600 => {
                    assert_eq!(fresh.table(), first.table());
                    assert_eq!(fresh.labels(), first.labels());
                }
                607 => {
                    assert_eq!(patterns(&fresh), ["No pattern"]);
                    assert!(fresh.labels().is_empty());
                    #[cfg(feature = "drawings")]
                    assert!(fresh.drawings().is_empty());
                }
                _ => {
                    assert_eq!(patterns(&fresh), ["Sub-waves: Bullish, wave 4"], "{end}");
                    assert_eq!(
                        shown_labels(&fresh),
                        [
                            (7, 175.0, "1", 0),
                            (8, 150.0, "2", 0),
                            (9, 190.0, "3", 0),
                            (10, 180.0, "4", 0)
                        ],
                        "{end}"
                    );
                    #[cfg(feature = "drawings")]
                    assert_eq!(fresh.drawings().len(), 4, "{end}");
                }
            }
            assert_eq!(fresh.values().value(1, 6), Some(130.0));
            assert_eq!(fresh.values().value(0, 10), Some(190.0));
        });
        // Saved before the limit, it also ends the developing wave at its last confirmed pivot.
        let saved: StudyTemplate = serde_json::from_str(SAVED_PERCENT).unwrap();
        let mut restored = saved.create().unwrap();
        restored.calculate(&bars);
        let mut pinned = study.clone();
        pinned
            .set_input("confirmed_ends", InputValue::Toggle(true))
            .unwrap();
        pinned.calculate(&bars[..11]);
        assert_eq!(restored.table(), pinned.table(), "saved before the limit");
        assert_eq!(restored.labels(), pinned.labels(), "saved before the limit");
        // Pivots staying unconsumed past 600 bars must not construct a pattern when a new pivot
        // arrives: L100 (bar 0), H110 (1), L106 (2) and H122 (603), confirmed on bar 604 (oldest
        // 5). Invert pattern turns the same pivots from a developing impulse into a correction.
        let mut late = vec![100.0, 110.0];
        late.resize(603, 106.0);
        late.extend([122.0, 118.0]);
        for (invert, line, pattern, kept_labels) in [
            (
                false,
                0,
                "Sub-waves: Bullish, wave 4",
                &[
                    (1, 110.0, "1", 0),
                    (2, 106.0, "2", 0),
                    (603, 122.0, "3", 0),
                    (604, 118.0, "4", 0),
                ][..],
            ),
            (
                true,
                1,
                "Sub-waves: Bullish, wave c",
                &[(1, 110.0, "a", 1), (2, 106.0, "b", 1), (603, 122.0, "c", 1)],
            ),
        ] {
            let (bars, mut study) = run_with(&late, invert);
            study
                .set_input("swing_mode", InputValue::Choice(1))
                .unwrap();
            study
                .set_input("swing_move", InputValue::Number(2.0))
                .unwrap();
            study.calculate(&bars);
            let mut streamed = study.clone();
            stream(&mut streamed, &bars, |_, _| {});
            for (kind, got) in [("fresh", &study), ("streamed", &streamed)] {
                let case = format!("late invert {invert} {kind}");
                assert_eq!(patterns(got), ["No pattern"], "{case}");
                assert!(got.labels().is_empty(), "{case}");
                #[cfg(feature = "drawings")]
                assert!(got.drawings().is_empty(), "{case}");
                assert_eq!(got.values().value(line, 604), None, "{case}");
                assert_eq!(got.alert_condition(0, 604), Some(false), "{case}");
            }
            study
                .set_input("keep_aged", InputValue::Toggle(true))
                .unwrap();
            study.calculate(&bars);
            assert_eq!(
                patterns(&study),
                [pattern],
                "late keep_aged invert {invert}"
            );
            assert_eq!(
                shown_labels(&study),
                kept_labels,
                "late keep_aged invert {invert}"
            );
            assert_eq!(
                study.values().value(line, 604),
                Some(122.0),
                "late keep_aged invert {invert}"
            );
            assert_eq!(
                study.alert_condition(0, 604),
                Some(true),
                "late keep_aged invert {invert}"
            );
        }
    }

    /// Events by hand, on confirmed pivots. `IMPULSE`: wave 3 develops on bar 8 and wave 4 on bar
    /// 10, and the impulse is confirmed on bar 12; with the developing wave hidden it is first
    /// shown when confirmed. `CORRECTED` adds a correction, which never develops on confirmed
    /// pivots, confirmed on bar 18. `IMPULSES` sized by a price move of 2: sub-waves develop on
    /// bars 4 and 5, are confirmed on bar 6 and develop again from bar 10; main waves, by a move of
    /// 6, develop on bars 8 and 9 and are confirmed on bar 10. Negated prices with Invert pattern
    /// raise the same events, and so does a live feed.
    #[test]
    fn alert_conditions_mark_new_potential_and_formed_waves() {
        use InputValue::{Choice, Number, Toggle};
        // Closes, the price move sizing the swings, else 1 bar each side, the developing wave
        // and main waves shown, and the bars of New pattern, Potential wave and Formed wave.
        type Row = (
            &'static [f64],
            Option<f64>,
            [bool; 2],
            [&'static [usize]; 3],
        );
        let rows: [Row; 5] = [
            (&IMPULSE, None, [true, true], [&[8], &[8, 10], &[12]]),
            (&IMPULSE, None, [false, true], [&[12], &[], &[12]]),
            (
                &CORRECTED,
                None,
                [true, true],
                [&[8, 18], &[8, 10], &[12, 18]],
            ),
            (
                &IMPULSES,
                Some(2.0),
                [true, true],
                [&[4, 8, 10], &[4, 5, 8, 9, 10], &[6, 10]],
            ),
            (
                &IMPULSES,
                Some(2.0),
                [true, false],
                [&[4, 10], &[4, 5, 10], &[6]],
            ),
        ];
        for (row, (closes, swing_move, [developing, main], expected)) in
            rows.into_iter().enumerate()
        {
            for sign in [1.0, -1.0] {
                let case = format!("row {row} sign {sign}");
                let signed: Vec<_> = closes.iter().map(|c| sign * c).collect();
                let (bars, mut study) = run_with(&signed, sign < 0.0);
                if let Some(size) = swing_move {
                    study.set_input("swing_mode", Choice(1)).unwrap();
                    study.set_input("swing_move", Number(size)).unwrap();
                }
                study
                    .set_input("show_developing", Toggle(developing))
                    .unwrap();
                study.set_input("main_waves", Toggle(main)).unwrap();
                study.calculate(&bars);
                assert_eq!(
                    study.alert_conditions(),
                    ["New pattern", "Potential wave", "Formed wave"]
                );
                for (condition, want) in expected.iter().enumerate() {
                    let holds: Vec<_> = (0..bars.len())
                        .filter(|&bar| study.alert_condition(condition, bar).unwrap())
                        .collect();
                    assert_eq!(holds, *want, "{case} condition {condition}");
                }
                assert_eq!(study.alert_condition(3, 0), None);
                assert_eq!(study.alert_condition(0, bars.len()), None);
                let mut streamed = study.clone();
                stream(&mut streamed, &bars, |_, _| ());
                for condition in 0..3 {
                    for bar in 0..=bars.len() {
                        assert_eq!(
                            streamed.alert_condition(condition, bar),
                            study.alert_condition(condition, bar),
                            "{case} streamed condition {condition} bar {bar}"
                        );
                    }
                }
            }
        }
    }

    /// Hand geometry with one bar on each side. The confirmed impulse is numbered 1 to 5 at its
    /// pivots, its start unlabelled; up to bar 9 the same anchors to wave 4 are developing, the
    /// last at the current low. Projected wave 5 is 115 + min(10, 21) = 125, two bars (as wave 1
    /// took) after bar 9. Up to bar 7, wave 4 is 125 - 0.382 * 21 = 116.978, two bars (as wave 2
    /// took) after the current high on bar 7. In the last row the 38.2% retracement of the 100 to
    /// 112 wave would pass the end of wave 1, so it stops at 110.
    /// The correction from the impulse's end is named a to c on the Confirmed Bearish Correction
    /// plot, or drawn as an Elliott correction wave drawing.
    #[cfg(feature = "drawings")]
    #[test]
    fn display_inputs_change_only_what_they_name() {
        use crate::drawings::DrawingToolType::{ElliottCorrection, ElliottImpulse, TrendLine};
        type Labels = Vec<(usize, f64, &'static str, usize)>;
        type Drawings = Vec<(crate::drawings::DrawingToolType, Vec<(f32, f64)>, usize)>;
        type Row<'a> = (&'a [f64], [bool; 3], Labels, Drawings);
        let anchors = [
            (1, 100.0),
            (3, 110.0),
            (5, 104.0),
            (7, 125.0),
            (9, 115.0),
            (11, 130.0),
        ];
        let numbered = |count: usize, plot: usize| -> Labels {
            anchors[1..count]
                .iter()
                .zip(["1", "2", "3", "4", "5"])
                .map(|(&(bar, price), text)| (bar, price, text, plot))
                .collect()
        };
        let legs = |count: usize, plot: usize| -> Drawings {
            anchors[..count]
                .windows(2)
                .map(|leg| {
                    let points = leg
                        .iter()
                        .map(|&(bar, price)| (bar as f32, price))
                        .collect();
                    (TrendLine, points, plot)
                })
                .collect()
        };
        let with = |mut list: Drawings, more: Drawings| {
            list.extend(more);
            list
        };
        let with_label = |mut list: Labels, more| {
            list.push(more);
            list
        };
        let leg = |from: (f32, f64), to: (f32, f64)| (TrendLine, vec![from, to], 0);
        let second = [
            (11, 130.0),
            (13, 120.0),
            (15, 126.0),
            (17, 110.0),
            (19, 118.0),
            (21, 105.0),
        ];
        let second_legs = |count: usize| -> Drawings {
            second[..count]
                .windows(2)
                .map(|leg| {
                    let points = leg
                        .iter()
                        .map(|&(bar, price)| (bar as f32, price))
                        .collect();
                    (TrendLine, points, 2)
                })
                .collect()
        };
        let mut joined_labels = numbered(6, 1);
        joined_labels.extend(
            second[1..]
                .iter()
                .zip(["1", "2", "3", "4", "5"])
                .map(|(&(bar, price), text)| (bar, price, text, 2)),
        );
        let mut corrected_labels = numbered(6, 1);
        corrected_labels.extend(
            second[1..4]
                .iter()
                .zip(["a", "b", "c"])
                .map(|(&(bar, price), text)| (bar, price, text, 2)),
        );
        let points = |anchors: &[(usize, f64)]| -> Vec<(f32, f64)> {
            anchors.iter().map(|&(b, p)| (b as f32, p)).collect()
        };
        let falling: &[f64] = &[
            105.0, 100.0, 105.0, 110.0, 107.0, 104.0, 115.0, 125.0, 120.0, 115.0, 122.0, 130.0,
            128.0, 120.0, 123.0, 126.0, 120.0, 110.0, 114.0, 118.0, 110.0, 105.0, 108.0,
        ];
        let delayed: Vec<_> = falling[..18]
            .iter()
            .copied()
            .chain([f64::NAN, 114.0])
            .collect();
        let rows: [Row<'_>; 12] = [
            (&IMPULSE, [true, false, false], numbered(6, 1), legs(6, 1)),
            (&IMPULSE, [false, false, false], numbered(6, 1), legs(6, 1)),
            (
                &IMPULSE[..10],
                [true, false, false],
                numbered(5, 0),
                legs(5, 0),
            ),
            (&IMPULSE[..11], [false, true, true], vec![], vec![]),
            (
                &IMPULSE[..10],
                [true, true, false],
                with_label(numbered(5, 0), (11, 125.0, "5", 0)),
                with(legs(5, 0), vec![leg((9.0, 115.0), (11.0, 125.0))]),
            ),
            (
                &IMPULSE[..10],
                [true, true, true],
                vec![(11, 125.0, "5", 0)],
                vec![
                    (ElliottImpulse, points(&anchors[..5]), 0),
                    leg((9.0, 115.0), (11.0, 125.0)),
                ],
            ),
            (
                &IMPULSE[..8],
                [true, true, false],
                with_label(numbered(4, 0), (9, 116.978, "4", 0)),
                with(legs(4, 0), vec![leg((7.0, 125.0), (9.0, 116.978))]),
            ),
            (
                &[105.0, 95.0, 105.0, 110.0, 105.0, 100.0, 106.0, 112.0],
                [true, true, false],
                vec![
                    (3, 110.0, "1", 0),
                    (5, 100.0, "2", 0),
                    (7, 112.0, "3", 0),
                    (9, 110.0, "4", 0),
                ],
                vec![
                    leg((1.0, 95.0), (3.0, 110.0)),
                    leg((3.0, 110.0), (5.0, 100.0)),
                    leg((5.0, 100.0), (7.0, 112.0)),
                    leg((7.0, 112.0), (9.0, 110.0)),
                ],
            ),
            // Saved before corrections were found, a bearish impulse starts at the bullish
            // impulse's last anchor. Starts are never labelled, so that point keeps its number 5.
            (
                falling,
                [true, false, false],
                joined_labels,
                [legs(6, 1), second_legs(6)].concat(),
            ),
            (
                &falling[..19],
                [true, false, false],
                corrected_labels.clone(),
                [legs(6, 1), second_legs(4)].concat(),
            ),
            (
                &falling[..19],
                [true, false, true],
                vec![],
                vec![
                    (ElliottImpulse, points(&anchors), 1),
                    (ElliottCorrection, points(&second[..4]), 2),
                ],
            ),
            (
                &delayed,
                [true, false, false],
                corrected_labels,
                [legs(6, 1), second_legs(4)].concat(),
            ),
        ];
        for (row, (closes, [developing, projections, drawings], labels, expected)) in
            rows.into_iter().enumerate()
        {
            let (bars, mut study) = run(closes);
            if row == 8 {
                study
                    .set_input("legacy_impulses", InputValue::Toggle(true))
                    .unwrap();
            }
            for (id, on) in [
                ("show_developing", developing),
                ("projections", projections),
                ("as_drawings", drawings),
            ] {
                study.set_input(id, InputValue::Toggle(on)).unwrap();
            }
            study.calculate(&bars);
            let saved = crate::studies::StudyTemplate::from_study(&study);
            let json = serde_json::to_string(&saved).unwrap();
            let saved: crate::studies::StudyTemplate = serde_json::from_str(&json).unwrap();
            let mut restored = saved.create().unwrap();
            restored.calculate(&bars);
            assert_eq!(
                restored.labels(),
                study.labels(),
                "row {row} restored labels"
            );
            assert_eq!(
                serde_json::to_value(restored.drawings()).unwrap(),
                serde_json::to_value(study.drawings()).unwrap(),
                "row {row} restored legs"
            );
            let mut streamed = study.clone();
            streamed.calculate(&[]);
            for end in 1..=bars.len() {
                streamed.update(&bars[..end], end - 1);
                streamed.update(&bars[..end], end - 1);
            }
            assert_eq!(streamed.labels(), study.labels(), "row {row} replay labels");
            for line in 0..3 {
                for at in 0..bars.len() {
                    assert_eq!(streamed.plot_value(line, at), study.plot_value(line, at));
                    assert_eq!(restored.plot_value(line, at), study.plot_value(line, at));
                }
            }
            if row == 11 {
                assert_eq!(study.values().value(2, 19), Some(110.0));
                assert_eq!(
                    [study.plot_value(2, 17), study.plot_value(2, 18)],
                    [Some(110.0), None]
                );
                assert_eq!(study.plot_value(1, 11), Some(130.0));
            }
            assert_eq!(streamed.table(), study.table(), "row {row} replay table");
            assert_eq!(
                serde_json::to_value(streamed.drawings()).unwrap(),
                serde_json::to_value(study.drawings()).unwrap(),
                "row {row} replay legs"
            );
            let round = |price: f64| (price * 1e9).round() / 1e9;
            let painted: Labels = study
                .labels()
                .iter()
                .map(|label| {
                    let text = ["1", "2", "3", "4", "5", "a", "b", "c"]
                        .into_iter()
                        .find(|text| *text == label.text)
                        .unwrap();
                    (label.bar, round(label.price), text, label.plot)
                })
                .collect();
            assert_eq!(painted, labels, "row {row}");
            let drawn: Drawings = study
                .drawings()
                .iter()
                .enumerate()
                .map(|(index, drawing)| {
                    let points = drawing
                        .chart_points
                        .iter()
                        .map(|point| (point.bar_idx, round(point.price)))
                        .collect();
                    (
                        drawing.tool_type,
                        points,
                        study.drawing_plot(index).unwrap(),
                    )
                })
                .collect();
            assert_eq!(drawn, expected, "row {row}");
            for (index, drawing) in study.drawings().iter().enumerate() {
                let plot = study.drawing_plot(index).unwrap();
                // Placed sub-waves read 1 to 5 and A to C.
                assert_eq!(
                    drawing.elliott_degree,
                    crate::drawings::ElliottDegree::Minor,
                    "row {row} drawing {index}"
                );
                assert_eq!(drawing.color, study.colors[plot].to_srgba_unmultiplied());
                assert_eq!(drawing.stroke_width, 1.0);
                assert_eq!(
                    drawing.line_style,
                    if plot == 0 {
                        crate::model::LineStyle::Dashed
                    } else {
                        crate::model::LineStyle::Solid
                    },
                    "row {row} drawing {index}"
                );
            }
            let placements: Vec<_> = study.labels().iter().map(|l| l.placement).collect();
            let above = |high: bool| {
                if high {
                    LabelPlacement::Above
                } else {
                    LabelPlacement::Below
                }
            };
            // Lows are numbered below, highs above, and the projected anchor on its own side.
            let expected_placements: Vec<_> = match row {
                0 => [true, false, true, false, true].map(above).to_vec(),
                4 => [true, false, true, false, true].map(above).to_vec(),
                7 => [true, false, true, false].map(above).to_vec(),
                _ => placements.clone(),
            };
            assert_eq!(placements, expected_placements, "row {row}");
            if !developing {
                // The confirmed impulse keeps its wave number on bar 12.
                assert!(column(&study, 0, bars.len()).iter().all(Option::is_none));
                assert!(
                    column(&study, 3, 12.min(bars.len()))
                        .iter()
                        .all(Option::is_none)
                );
            }
            if row == 1 {
                let (_, shown) = run(closes);
                for line in [1, 2] {
                    assert_eq!(column(&study, line, 13), column(&shown, line, 13));
                }
            }
            if row == 3 {
                let rows = &study.table().unwrap().rows;
                assert_eq!(rows[0][0], StudyCell::Text("No pattern".into()));
            }
        }
    }

    /// Pivots by hand, sized by a price move of 2 for sub-waves and 6 for main waves, or by 1.5%
    /// and 4.5%, which find the same pivots here. Sub-waves: the impulse 100, 110, 106, 122, 118,
    /// 130 is confirmed on bar 6, then 115, 175, 150, 190 and the current low at 180 develop wave
    /// 4. Main waves: the pullbacks of 4 are too short, so 100, 130, 115, 175, 150, 190 is an
    /// impulse confirmed on bar 10. A pivot ending waves of both levels shows one label, the main
    /// wave's outside. After the top at 150, the swings 135, 145 and 125 are a correction on both
    /// levels. Negated prices with Invert pattern give the mirrored results; a swing move of 0
    /// searches sub-waves alone.
    #[test]
    fn main_waves_label_in_parentheses_over_sub_waves() {
        use crate::studies::StudyTemplate;
        // Labels as (bar, price, text, above, plot), and table rows as (pattern, confirmed,
        // anchors) for the rising case.
        type Labels = &'static [(usize, f64, &'static str, bool, usize)];
        type Table = &'static [(&'static str, &'static str, &'static str)];
        type Row = (&'static [f64], f64, Labels, Table);
        let impulses: &[f64] = &IMPULSES;
        let correction: &[f64] = &[140.0, 150.0, 135.0, 145.0, 125.0, 132.0];
        let rows: [Row; 3] = [
            (
                impulses,
                2.0,
                &[
                    (1, 110.0, "1", true, 1),
                    (2, 106.0, "2", false, 1),
                    (3, 122.0, "3", true, 1),
                    (4, 118.0, "4", false, 1),
                    (5, 130.0, "(1)\n5", true, 1),
                    (6, 115.0, "(2)", false, 1),
                    (7, 175.0, "(3)\n1", true, 1),
                    (8, 150.0, "2\n(4)", false, 1),
                    (9, 190.0, "(5)\n3", true, 1),
                    (10, 180.0, "4", false, 0),
                ],
                &[
                    (
                        "Main waves: Bullish, wave (5)",
                        "1970-01-11 00:00",
                        "Start:100.00 (1):130.00 (2):115.00 (3):175.00 (4):150.00 (5):190.00",
                    ),
                    (
                        "Sub-waves: Bullish, wave 4",
                        "-",
                        "Start:115.00 1:175.00 2:150.00 3:190.00 4:180.00",
                    ),
                    (
                        "Sub-waves: Bullish, wave 5",
                        "1970-01-07 00:00",
                        "Start:100.00 1:110.00 2:106.00 3:122.00 4:118.00 5:130.00",
                    ),
                ],
            ),
            (
                correction,
                2.0,
                &[
                    (2, 135.0, "a\n(a)", false, 2),
                    (3, 145.0, "(b)\nb", true, 2),
                    (4, 125.0, "c\n(c)", false, 2),
                ],
                &[
                    (
                        "Main waves: Bearish, wave (c)",
                        "1970-01-06 00:00",
                        "Start:150.00 (a):135.00 (b):145.00 (c):125.00",
                    ),
                    (
                        "Sub-waves: Bearish, wave c",
                        "1970-01-06 00:00",
                        "Start:150.00 a:135.00 b:145.00 c:125.00",
                    ),
                ],
            ),
            // Main waves would repeat the sub-waves.
            (
                impulses,
                0.0,
                &[
                    (1, 110.0, "1", true, 1),
                    (2, 106.0, "2", false, 1),
                    (3, 122.0, "3", true, 1),
                    (4, 118.0, "4", false, 1),
                    (5, 130.0, "5", true, 1),
                    (7, 175.0, "1", true, 0),
                    (8, 150.0, "2", false, 0),
                    (9, 190.0, "3", true, 0),
                    (10, 180.0, "4", false, 0),
                ],
                &[
                    (
                        "Bullish, wave 4",
                        "-",
                        "Start:115.00 1:175.00 2:150.00 3:190.00 4:180.00",
                    ),
                    (
                        "Bullish, wave 5",
                        "1970-01-07 00:00",
                        "Start:100.00 1:110.00 2:106.00 3:122.00 4:118.00 5:130.00",
                    ),
                ],
            ),
        ];
        for (row, (closes, swing_move, labels, table)) in rows.into_iter().enumerate() {
            // Sized by price, then by a percentage, the main swing three times the sub-wave swing.
            for (mode, size) in [(1, swing_move), (2, swing_move * 0.75)] {
                for sign in [1.0, -1.0] {
                    let case = format!("row {row} mode {mode} sign {sign}");
                    let signed: Vec<_> = closes.iter().map(|c| sign * c).collect();
                    let (bars, mut study) = run_with(&signed, sign < 0.0);
                    study
                        .set_input("swing_mode", InputValue::Choice(mode))
                        .unwrap();
                    study
                        .set_input("swing_move", InputValue::Number(size))
                        .unwrap();
                    study.calculate(&bars);
                    super::super::assert_replay_matches_batch(&study, &bars);
                    let placement = |above: bool| {
                        if above == (sign > 0.0) {
                            LabelPlacement::Above
                        } else {
                            LabelPlacement::Below
                        }
                    };
                    // Mirrored, the confirmed plots swap and the rows of each label reverse.
                    let expected: Vec<_> = labels
                        .iter()
                        .map(|&(bar, price, text, above, plot)| StudyLabel {
                            bar,
                            price: sign * price,
                            text: if sign > 0.0 {
                                text.to_owned()
                            } else {
                                text.split('\n').rev().collect::<Vec<_>>().join("\n")
                            },
                            placement: placement(above),
                            plot: if sign > 0.0 { plot } else { [0, 2, 1][plot] },
                        })
                        .collect();
                    assert_eq!(study.labels(), expected, "{case}");
                    let cell = |text: &str| StudyCell::Text(text.into());
                    let rows: Vec<_> = table
                        .iter()
                        .map(|&(pattern, confirmed, anchors)| {
                            let (pattern, anchors) = if sign > 0.0 {
                                (pattern.to_owned(), anchors.to_owned())
                            } else {
                                let swapped = pattern
                                    .replace("Bullish", "Rising")
                                    .replace("Bearish", "Bullish")
                                    .replace("Rising", "Bearish");
                                (swapped, anchors.replace(':', ":-"))
                            };
                            vec![cell(&pattern), cell(confirmed), cell(&anchors)]
                        })
                        .collect();
                    assert_eq!(study.table().unwrap().rows, rows, "{case}");
                    // The values follow the sub-waves alone.
                    let mut alone = study.clone();
                    alone
                        .set_input("main_waves", InputValue::Toggle(false))
                        .unwrap();
                    alone.calculate(&bars);
                    for line in 0..4 {
                        assert_eq!(
                            column(&study, line, bars.len()),
                            column(&alone, line, bars.len()),
                            "{case} line {line}"
                        );
                    }
                    if row == 0 {
                        assert!(alone.labels().iter().all(|l| !l.text.contains('(')));
                        assert_eq!(alone.labels()[4].text, "5", "{case}");
                        assert_eq!(study.values().value(1, 6), (sign > 0.0).then_some(130.0));
                    }
                    let mut streamed = study.clone();
                    streamed.calculate(&[]);
                    for end in 1..=bars.len() {
                        streamed.update(&bars[..end], end - 1);
                        streamed.update(&bars[..end], end - 1);
                    }
                    assert_eq!(streamed.labels(), study.labels(), "{case} streamed");
                    assert_eq!(streamed.table(), study.table(), "{case} streamed");
                    let mut restored = StudyTemplate::from_study(&study).create().unwrap();
                    restored.calculate(&bars);
                    assert_eq!(restored.labels(), study.labels(), "{case} restored");
                    assert_eq!(restored.table(), study.table(), "{case} restored");
                    #[cfg(feature = "drawings")]
                    if row != 1 {
                        use crate::drawings::DrawingToolType::{ElliottImpulse, TrendLine};
                        use crate::drawings::ElliottDegree::{Intermediate, Minor};
                        let anchors = |bars: &[usize]| -> Vec<(f32, f64)> {
                            bars.iter().map(|&bar| (bar as f32, signed[bar])).collect()
                        };
                        let legs = |bars: &[usize], plot: usize| -> Vec<_> {
                            anchors(bars)
                                .windows(2)
                                .map(|leg| (TrendLine, leg.to_vec(), plot))
                                .collect()
                        };
                        let confirmed = if sign > 0.0 { 1 } else { 2 };
                        let drawn = |study: &ElliottWave| -> Vec<_> {
                            let drawings = study.drawings().iter().enumerate();
                            drawings
                                .map(|(index, drawing)| {
                                    let points = drawing.chart_points.iter();
                                    (
                                        drawing.tool_type,
                                        points.map(|p| (p.bar_idx, p.price)).collect::<Vec<_>>(),
                                        study.drawing_plot(index).unwrap(),
                                    )
                                })
                                .collect()
                        };
                        // Main legs first, under the sub-waves.
                        let main = if row == 0 {
                            legs(&[0, 5, 6, 7, 8, 9], confirmed)
                        } else {
                            Vec::new()
                        };
                        let sub = [
                            legs(&[0, 1, 2, 3, 4, 5], confirmed),
                            legs(&[6, 7, 8, 9, 10], 0),
                        ]
                        .concat();
                        assert_eq!(drawn(&study), [main, sub].concat(), "{case} legs");
                        let mut placed = study.clone();
                        placed
                            .set_input("as_drawings", InputValue::Toggle(true))
                            .unwrap();
                        placed.calculate(&bars);
                        assert!(placed.labels().is_empty(), "{case}");
                        let degrees: Vec<_> = placed
                            .drawings()
                            .iter()
                            .map(|drawing| (drawing.elliott_degree, drawing.chart_points.len()))
                            .collect();
                        let main = [(Intermediate, 6)].into_iter().filter(|_| row == 0);
                        let expected: Vec<_> = main.chain([(Minor, 6), (Minor, 5)]).collect();
                        assert_eq!(degrees, expected, "{case} placed");
                        assert!(
                            drawn(&placed)
                                .iter()
                                .all(|(tool, ..)| *tool == ElliottImpulse),
                            "{case} placed"
                        );
                    }
                }
            }
        }
        // Saved on origin/main at 168b02d50, before main waves: restored, it draws its sub-waves
        // alone, sized here by price as in the first row.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Elliott Wave","inputs":[["legacy_impulses",{"Toggle":false}],["invert",{"Toggle":false}],["swing_mode",{"Choice":0}],["left",{"Length":1}],["right",{"Length":1}],["swing_move",{"Number":5.0}],["history",{"Length":5}],["show_developing",{"Toggle":true}],["projections",{"Toggle":false}],["as_drawings",{"Toggle":false}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElliottWave.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Dashed","plot_type":"Circles","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let mut study = saved.create().unwrap();
        for (id, value) in [
            ("swing_mode", InputValue::Choice(1)),
            ("swing_move", InputValue::Number(2.0)),
        ] {
            study.set_input(id, value).unwrap();
        }
        let (bars, _) = run(impulses);
        study.calculate(&bars);
        let labels: Vec<_> = study.labels().iter().map(|l| l.text.as_str()).collect();
        assert_eq!(labels, ["1", "2", "3", "4", "5", "1", "2", "3"]);
        assert_eq!(
            study.table().unwrap().rows[0][0],
            StudyCell::Text("Bullish, wave 3".into())
        );
    }

    /// The chart paints the five legs of a confirmed impulse end to end in the colour of the
    /// Confirmed Bullish Impulse plot, in light and dark themes, with each wave's end numbered
    /// above a high and below a low and its start not numbered. Gaps keep developing markers on
    /// their pivots, in their direction's colour, and preserve enabled latest-value lines when the
    /// study is restored.
    #[cfg(feature = "drawings")]
    #[test]
    fn confirmed_impulse_paints_labelled_legs_on_the_chart() {
        use crate::studies::StudyTemplate;
        use crate::widget::test_frames::shapes;
        use egui::{Context, Shape};
        let bull = Color32::from_rgb(10, 200, 30);
        let (bars, _) = run(&IMPULSE);
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            let ctx = Context::default();
            let mut chart =
                crate::widget::Chart::new(crate::model::BarData::from_bars(bars.clone()));
            chart.set_theme(&ctx, &theme);
            let mut study = ElliottWave::new(1, 1, 5);
            study.set_colors(vec![palette::ACCENT, bull, palette::RED]);
            let id = chart.add_indicator(Box::new(study));
            shapes(&ctx, &mut chart, 0.0, Vec::new());
            let painted = shapes(&ctx, &mut chart, 0.1, Vec::new());
            let legs: Vec<[egui::Pos2; 2]> = painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::LineSegment { points, stroke } if stroke.color == bull => Some(*points),
                    _ => None,
                })
                .collect();
            assert_eq!(legs.len(), 5);
            let joints: Vec<_> = std::iter::once(legs[0][0])
                .chain(legs.iter().map(|leg| leg[1]))
                .collect();
            for (n, leg) in legs.iter().enumerate() {
                assert!(leg[0].distance(joints[n]) < 0.5 && leg[1].x > leg[0].x);
                // Rising legs alternate with falling ones, from a low.
                assert_eq!(leg[1].y < leg[0].y, n % 2 == 0, "leg {n}");
            }
            // The start of the impulse is not numbered.
            assert!(
                !painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                if text.fallback_color == bull && text.galley.text() == "0"))
            );
            for (n, joint) in joints.iter().enumerate().skip(1) {
                let label = painted.iter().find_map(|shape| match shape {
                    Shape::Text(text)
                        if text.fallback_color == bull && text.galley.text() == n.to_string() =>
                    {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                });
                let label = label.unwrap_or_else(|| panic!("no label {n}"));
                assert!((label.center().x - joint.x).abs() < 1.0, "label {n}");
                assert_eq!(label.max.y <= joint.y, n % 2 == 1, "label {n}");
            }
            let wrapped = chart.indicator_mut(id).unwrap();
            let mut settings = wrapped.settings();
            settings.plots[1].width = 3.0;
            wrapped.apply_settings(&[], settings.clone()).unwrap();
            let painted = shapes(&ctx, &mut chart, 0.2, Vec::new());
            let widths: Vec<_> = painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::LineSegment { stroke, .. } if stroke.color == bull => Some(stroke.width),
                    _ => None,
                })
                .collect();
            assert_eq!(widths, [3.0; 5]);
            settings.plots[1].visible = false;
            chart
                .indicator_mut(id)
                .unwrap()
                .apply_settings(&[], settings)
                .unwrap();
            let hidden = shapes(&ctx, &mut chart, 0.3, Vec::new());
            assert!(!hidden.iter().any(|shape| match shape {
                Shape::LineSegment { stroke, .. } => stroke.color == bull,
                Shape::Text(text) => text.fallback_color == bull,
                _ => false,
            }));
        }

        let bear = Color32::from_rgb(220, 20, 60);
        let mut failures = Vec::new();
        let mut delayed = IMPULSE.to_vec();
        delayed.insert(8, f64::NAN);
        for dark in [false, true] {
            for sign in [1.0, -1.0] {
                for restored in [false, true] {
                    for end in [10, 12, 14] {
                        let signed: Vec<_> = delayed[..end].iter().map(|p| sign * p).collect();
                        let (bars, mut study) = run_with(&signed, sign < 0.0);
                        study.set_colors(vec![palette::ACCENT, bull, bear]);
                        let confirmed = if sign > 0.0 { 1 } else { 2 };
                        let mut study = crate::studies::ConfiguredStudy::new(Box::new(study));
                        let mut settings = study.settings();
                        settings.price_line_plots = vec![0, confirmed];
                        study.apply_settings(&[], settings).unwrap();
                        let mut study: Box<dyn Indicator> = if restored {
                            StudyTemplate::from_study(&study).create().unwrap()
                        } else {
                            Box::new(study)
                        };
                        study.calculate(&bars);
                        assert_eq!(study.values().value(0, 9), Some(sign * 125.0));
                        assert_eq!(study.values().value(3, 9), Some(sign * 3.0));
                        assert_eq!(study.plot_value(0, 7), Some(sign * 125.0));
                        assert_eq!(study.plot_value(0, 8), None);
                        let ctx = Context::default();
                        let mut chart =
                            crate::widget::Chart::new(crate::model::BarData::from_bars(bars));
                        let theme = if dark {
                            crate::theme::Theme::dark()
                        } else {
                            crate::theme::Theme::light()
                        };
                        chart.set_theme(&ctx, &theme);
                        chart.add_indicator(study);
                        shapes(&ctx, &mut chart, 0.0, Vec::new());
                        let painted = shapes(&ctx, &mut chart, 0.1, Vec::new());
                        let map = chart.get_chart_mapping();
                        let color = if sign > 0.0 { bull } else { bear };
                        let case =
                            format!("dark={dark}, sign={sign}, restored={restored}, end={end}");
                        for (pivot, value) in [(7, 125.0), (10, 115.0)] {
                            if pivot >= end - 1 {
                                continue;
                            }
                            let at =
                                egui::pos2(map.idx_to_x(pivot), map.price.price_to_y(sign * value));
                            if !painted.iter().any(|shape| {
                                matches!(shape, Shape::Circle(circle)
                                    if circle.fill == color && circle.center.distance(at) < 0.5)
                            }) {
                                failures.push(format!(
                                    "{case}: no direction-coloured marker at {pivot}"
                                ));
                            }
                        }
                        let latest = sign
                            * match end {
                                10 => 125.0,
                                12 => 115.0,
                                _ => 130.0,
                            };
                        let y = map.price.price_to_y(latest);
                        if !painted.iter().any(|shape| {
                            matches!(shape, Shape::Mesh(mesh)
                                if !mesh.vertices.is_empty()
                                    && mesh.vertices.iter().all(|v| v.color == color)
                                    && mesh.calc_bounds().width() >= 200.0
                                    && mesh.calc_bounds().height() <= 1.0
                                    && (mesh.calc_bounds().center().y - y).abs() <= 0.5)
                        }) {
                            failures.push(format!("{case}: no latest-value line at {latest}"));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
