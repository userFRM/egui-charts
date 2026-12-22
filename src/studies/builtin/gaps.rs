//! Gaps.
//!
//! Marks price gaps between consecutive bars as zones that extend right until price fills
//! them.
//!
//! # Rule
//!
//! ```text
//! Up gap at bar i:   low[i] > high[i - 1], zone from high[i - 1] to low[i]
//! Down gap at bar i: high[i] < low[i - 1], zone from high[i] to low[i - 1]
//! kept when its height >= deviation% * SMA(high - low, 14) at bar i, or at any height while
//! fewer than 14 bars give that average
//! ```
//!
//! A zone starts at the bar before the gap. A later bar enters an up gap when its low is below
//! the zone's top, and a down gap when its high is above the zone's bottom; touching the edge
//! does not enter it. By default the first bar to enter a gap closes it, and the zone ends on
//! that bar. With `close_partially`, the zone ends only when a bar goes beyond its far edge; a
//! bar that enters it part way, or exactly to its far edge, narrows it at that bar to the part
//! the bar has not covered, which may have no height.
//! With `limit_trail`, a gap also ends once `trail_length` bars have passed since the left
//! edge of its current zone, the bar before the gap or the bar of its latest partial fill,
//! checked on every bar from the one after the gap, a bar that enters the gap included; a
//! limit of 1 therefore ends a gap on the bar after it, as 2 does. With both, a gap that
//! reaches its limit drops the zone still open and keeps those its partial fills closed.
//! Studies saved before this rule keep the earlier one through the hidden
//! `original_calculation` input.
//!
//! Only the latest `max_gaps` gaps are shown, open or closed, each as one [`StudyZone`] per
//! extent it has held, the next starting on the bar where the previous ends. Zones of up gaps
//! take the style of output 0, "Up gaps", and zones of down gaps that of output 1, "Down gaps":
//! the output's colour, width and pattern outline them and its Fill state, by default the edge
//! colour at 15% opacity, fills them; neither output has values, so memory grows with the zones
//! and the gaps found, not with the bars. The defaults are 15 gaps, a deviation of 30%, partial
//! closing off and a trail length of 300 bars, off.
//!
//! The alert condition "New gap appeared" is true on the bar a gap that meets the settings is
//! found, and "Gap closed" on the bar an open gap is covered or reaches its trail limit; a
//! partial fill and a gap dropped by `max_gaps` do not close it.
//!
//! While bars are loaded and no gap meets the settings, the study shows a notice in its pane.
//!
//! Studies saved before early gaps, the far-edge piece and outlines keep the earlier rules
//! through the hidden `original_zones` input: no gap counts before the average range exists, a
//! bar that reaches the far edge closes the gap, and zones are edged at their top and bottom
//! only.
//!
//! # Example
//!
//! ```rust
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Gaps, Indicator, StudyZone};
//!
//! // Fourteen bars of range 2 around 100, then a bar that opens a gap from 101 to 102.
//! let bars: Vec<Bar> = [100.0; 14]
//!     .into_iter()
//!     .chain([103.0, 104.0])
//!     .enumerate()
//!     .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64 * 60, 0).unwrap(), p, p + 1.0, p - 1.0, p, 1.0))
//!     .collect();
//! let mut gaps = Gaps::default();
//! gaps.calculate(&bars);
//! // The zone starts at the bar before the gap and is still open on the last bar.
//! let zone = StudyZone { bars: 13..16, top: 102.0, bottom: 101.0, plot: 0 };
//! assert_eq!(gaps.zones(), [zone]);
//! ```

use super::clamp_param;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, PlotVariant, StudyCell, StudyTable, StudyZone,
};
use egui::Color32;

/// Most gaps a chart shows.
const MAX_GAPS: usize = 500;

/// Bars in the average range a gap is measured against.
const RANGE_LENGTH: usize = 14;

/// Record `bar` once in `events`, whose bars ascend.
fn mark(events: &mut Vec<usize>, bar: usize) {
    if events.last() != Some(&bar) {
        events.push(bar);
    }
}

/// Gaps: zones between consecutive bars that do not overlap, open until price fills them.
#[derive(Clone, Debug)]
pub struct Gaps {
    max_gaps: usize,
    deviation: f64,
    close_partially: bool,
    limit_trail: bool,
    trail_length: usize,
    original_calculation: bool,
    original_zones: bool,
    values: IndicatorValues,
    stepper: Stepper<State>,
    closed: Vec<(usize, StudyZone)>,
    before_last_closed: usize,
    expired: Vec<(usize, (usize, StudyZone))>,
    zones: Vec<StudyZone>,
    /// Source bars a gap was found on and bars an open gap closed on, ascending.
    appeared: Vec<usize>,
    closes: Vec<usize>,
    notice: Option<StudyTable>,
    up_color: Color32,
    down_color: Color32,
    visible: bool,
}

/// One open gap.
#[derive(Clone, Debug)]
struct Gap {
    /// Gaps found before it.
    index: usize,
    up: bool,
    near: f64,
    far: f64,
    /// Usable-bar index of its current zone's left edge, which the trail limit counts from.
    left: usize,
    source_left: usize,
}

impl Gap {
    /// Its current extent from its left edge to `last`, inclusive.
    fn zone(&self, last: usize) -> (usize, StudyZone) {
        let zone = StudyZone {
            bars: self.source_left..last + 1,
            top: self.near.max(self.far),
            bottom: self.near.min(self.far),
            plot: usize::from(!self.up),
        };
        (self.index, zone)
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    source: usize,
    usable: usize,
    previous: Option<(usize, [f64; 2])>,
    last_source: Option<usize>,
    ranges: std::collections::VecDeque<f64>,
    open: Vec<Gap>,
    found: usize,
}

impl Gaps {
    /// The latest `max_gaps` gaps (1 to 500) of at least `deviation` percent (1 to 100, NaN to
    /// 1) of the average bar range.
    pub fn new(max_gaps: usize, deviation: f64) -> Self {
        Self {
            max_gaps: max_gaps.clamp(1, MAX_GAPS),
            deviation: clamp_param(deviation, 1.0, 100.0),
            close_partially: false,
            limit_trail: false,
            trail_length: 300,
            original_calculation: false,
            original_zones: false,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            closed: Vec::new(),
            before_last_closed: 0,
            expired: Vec::new(),
            zones: Vec::new(),
            appeared: Vec::new(),
            closes: Vec::new(),
            notice: None,
            up_color: palette::GREEN,
            down_color: palette::RED,
            visible: true,
        }
    }

    /// Shrink a gap a bar enters part way instead of closing it.
    pub fn with_partial_closing(mut self, close_partially: bool) -> Self {
        self.close_partially = close_partially;
        self
    }

    /// End every gap once `length` bars (at least 1) have passed since its current zone's left
    /// edge, or `None` for no limit; see the module rule.
    pub fn with_trail_limit(mut self, length: Option<usize>) -> Self {
        self.limit_trail = length.is_some();
        if let Some(length) = length {
            self.trail_length = length.max(1);
        }
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for Gaps {
    fn default() -> Self {
        Self::new(15, 30.0)
    }
}

impl Indicator for Gaps {
    crate::studies::inputs::study_inputs!(self;
        close_partially: toggle("Close gaps partially"),
        max_gaps: length("Max number of gaps", 1, MAX_GAPS),
        deviation: number("Minimal deviation (%)", 1.0, 100.0),
        limit_trail: toggle("Limit max gap trail length"),
        trail_length: length("Max gap trail length (bars)", 1, usize::MAX) active_when(limit_trail, [1]),
        original_calculation: toggle("Original trail limit") if original_calculation in Vec::new(),
        original_zones: toggle("Original zones") if original_zones in Vec::new()
    ; {});

    fn name(&self) -> &str {
        "Gaps"
    }

    fn desc(&self) -> &str {
        "Gaps - Price gaps between bars, extended until price fills them"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let len = self.values.len();
        if len > 0 && from == len && data.len() == len {
            return;
        }
        if len == 0 || from < len - 1 || data.len() < len {
            self.closed.clear();
            self.zones.clear();
        } else if from == len - 1 {
            if self.expired.is_empty() {
                self.closed.truncate(self.before_last_closed);
                self.zones.truncate(self.before_last_closed);
            } else {
                let mut kept = std::mem::take(&mut self.closed).into_iter();
                let mut expired = std::mem::take(&mut self.expired).into_iter().peekable();
                for at in 0..self.before_last_closed {
                    self.closed
                        .push(if expired.peek().is_some_and(|(index, _)| *index == at) {
                            expired.next().unwrap().1
                        } else {
                            kept.next().unwrap()
                        });
                }
                self.zones.clear();
            }
        } else {
            self.zones.truncate(self.closed.len());
        }
        // Events before the first bar the stepper recalculates stay.
        let start = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        for events in [&mut self.appeared, &mut self.closes] {
            events.truncate(events.partition_point(|&bar| bar < start));
        }
        let mut retained = self.zones.len();
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let source = state.source;
                state.source += 1;
                let last = source + 1 == data.len();
                if last {
                    self.before_last_closed = self.closed.len();
                    self.expired.clear();
                }
                if !bar.high.is_finite() || !bar.low.is_finite() {
                    return IndicatorValue::None;
                }
                let i = state.usable;
                state.usable += 1;
                state.last_source = Some(source);
                state.ranges.push_back(bar.high - bar.low);
                if state.ranges.len() > RANGE_LENGTH {
                    state.ranges.pop_front();
                }
                let average = if state.ranges.len() < RANGE_LENGTH && !self.original_zones {
                    // The minimal deviation is 0 until the average range exists.
                    0.0
                } else if state.ranges.len() == RANGE_LENGTH
                    && state.ranges.iter().all(|v| v.is_finite())
                {
                    state.ranges.iter().sum::<f64>() / RANGE_LENGTH as f64
                } else {
                    f64::NAN
                };
                state.open.retain_mut(|gap| {
                    // Reaching the far edge leaves a gap of no height, which a bar beyond it closes.
                    let (entered, covered) = if gap.up {
                        (
                            bar.low < gap.near,
                            bar.low < gap.far || (self.original_zones && bar.low == gap.far),
                        )
                    } else {
                        (
                            bar.high > gap.near,
                            bar.high > gap.far || (self.original_zones && bar.high == gap.far),
                        )
                    };
                    // The limit counts from the current zone's left edge and is checked on every
                    // bar.
                    let expired = self.limit_trail && i - gap.left >= self.trail_length;
                    if entered {
                        self.closed.push(gap.zone(source));
                        if covered
                            || !self.close_partially
                            || (expired && !self.original_calculation)
                        {
                            mark(&mut self.closes, source);
                            return false;
                        }
                        gap.near = if gap.up { bar.low } else { bar.high };
                        gap.left = i;
                        gap.source_left = source;
                    } else if expired {
                        // With partial closing, a gap that reaches its limit drops its open zone.
                        if !self.close_partially || self.original_calculation {
                            self.closed.push(gap.zone(source));
                        }
                        mark(&mut self.closes, source);
                        return false;
                    }
                    true
                });
                let Some((previous_source, previous)) =
                    state.previous.replace((source, [bar.high, bar.low]))
                else {
                    return IndicatorValue::None;
                };
                let threshold = average * self.deviation / 100.0;
                let (up, near, far) = if bar.low > previous[0] && bar.low - previous[0] >= threshold
                {
                    (true, bar.low, previous[0])
                } else if bar.high < previous[1] && previous[1] - bar.high >= threshold {
                    (false, bar.high, previous[1])
                } else {
                    return IndicatorValue::None;
                };
                let gap = Gap {
                    index: state.found,
                    up,
                    near,
                    far,
                    left: i - 1,
                    source_left: previous_source,
                };
                state.found += 1;
                self.appeared.push(source);
                if self.limit_trail && self.trail_length == 1 && self.original_calculation {
                    self.closed.push(gap.zone(source));
                    mark(&mut self.closes, source);
                } else {
                    state.open.push(gap);
                }
                let shown = state.found.saturating_sub(self.max_gaps);
                state.open.retain(|gap| gap.index >= shown);
                let mut at = 0;
                self.closed.retain(|zone| {
                    let keep = zone.0 >= shown;
                    if !keep && last && at < self.before_last_closed {
                        self.expired.push((at, zone.clone()));
                    }
                    if !keep {
                        retained = 0;
                    }
                    at += 1;
                    keep
                });
                IndicatorValue::None
            });
        let state = self.stepper.state();
        // Completed segments do not move on a tick and must stay outside the cloned checkpoint.
        self.zones.truncate(retained);
        self.zones
            .extend(self.closed[retained..].iter().map(|(_, zone)| zone.clone()));
        if let Some(last) = state.last_source {
            self.zones
                .extend(state.open.iter().map(|gap| gap.zone(last).1));
        }
        let wanted = state.found == 0 && state.usable > 0;
        if wanted != self.notice.is_some() {
            self.notice = wanted.then(|| StudyTable {
                title: "Gaps".to_owned(),
                columns: vec!["Settings".to_owned()],
                rows: vec![vec![StudyCell::Text(
                    "No gaps found that match these settings".into(),
                )]],
                ..StudyTable::default()
            });
        }
    }

    fn table(&self) -> Option<&StudyTable> {
        self.notice.as_ref()
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn zones(&self) -> &[StudyZone] {
        &self.zones
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.up_color, self.down_color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(&color) = colors.first() {
            self.up_color = color;
        }
        if let Some(&color) = colors.get(1) {
            self.down_color = color;
        }
    }

    // The default fills are the default edges at 15% opacity, which every zone had before.
    fn plot_variants(&self, line: usize) -> Vec<PlotVariant> {
        let color = match line {
            0 => palette::GREEN,
            1 => palette::RED,
            _ => return Vec::new(),
        };
        vec![PlotVariant::new("Fill", color.gamma_multiply(0.15))]
    }

    fn zone_fill_variant(&self, plot: usize) -> Option<usize> {
        (plot < 2).then_some(0)
    }

    // Older saves keep zones edged at their top and bottom only.
    fn zones_outlined(&self) -> bool {
        !self.original_zones
    }

    fn alert_conditions(&self) -> Vec<String> {
        vec!["New gap appeared".to_owned(), "Gap closed".to_owned()]
    }

    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let events = match condition {
            0 => &self.appeared,
            1 => &self.closes,
            _ => return None,
        };
        (bar < self.values.len()).then(|| events.binary_search(&bar).is_ok())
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
        vec!["Up gaps".to_string(), "Down gaps".to_string()]
    }

    // The lines only style zones and hold no values.
    fn legend_lines(&self) -> Vec<usize> {
        Vec::new()
    }

    fn plot_holds_values(&self, _line: usize) -> bool {
        false
    }

    fn alert_outputs(&self) -> Vec<(usize, String)> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    /// A half-point gap is below 30% of range 2, but meets 25% exactly.
    #[test]
    fn a_notice_shows_while_no_gap_meets_the_settings() {
        use crate::studies::{InputValue, StudyCell};
        let bars: Vec<_> = [100.0; 14]
            .into_iter()
            .chain([102.5])
            .enumerate()
            .map(|(i, p)| {
                Bar::new(
                    Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                    p,
                    p + 1.0,
                    p - 1.0,
                    p,
                    1.0,
                )
            })
            .collect();
        let mut gaps = Gaps::default();
        gaps.calculate(&bars);
        assert!(gaps.zones().is_empty());
        assert_eq!(
            gaps.table().unwrap().rows,
            [vec![StudyCell::Text(
                "No gaps found that match these settings".into()
            )]]
        );
        gaps.set_input("deviation", InputValue::Number(25.0))
            .unwrap();
        gaps.calculate(&bars);
        assert_eq!(gaps.table(), None);
        assert_eq!(
            gaps.zones(),
            [StudyZone {
                bars: 13..15,
                top: 101.5,
                bottom: 101.0,
                plot: 0
            }]
        );
        gaps.calculate(&[]);
        assert_eq!(gaps.table(), None);
        let mut invalid = bars;
        for bar in &mut invalid {
            bar.high = f64::NAN;
        }
        gaps.calculate(&invalid);
        assert_eq!(gaps.table(), None);
    }

    /// Gaps keep no per-bar column, so their memory follows the gaps shown, not the bars.
    #[test]
    fn memory_grows_with_the_gaps_shown_not_the_bars() {
        // Range-2 bars that step 10 higher every 100 bars, leaving 999 gaps no bar fills.
        let bars = |step: f64| -> Vec<Bar> {
            (0..100_000)
                .map(|i| {
                    let p = 100.0 + step * (i / 100) as f64;
                    let time = Utc.timestamp_opt(i as i64 * 60, 0).unwrap();
                    Bar::new(time, p, p + 1.0, p - 1.0, p, 1.0)
                })
                .collect()
        };
        let mut gaps = Gaps::new(500, 30.0);
        gaps.calculate(&bars(0.0));
        assert!(gaps.values().columns().is_empty() && gaps.zones().is_empty());
        gaps.calculate(&bars(10.0));
        assert!(gaps.values().columns().is_empty());
        assert_eq!(gaps.zones().len(), 500);
        assert!(gaps.zones().iter().all(|zone| zone.bars.end == 100_000));
        assert_eq!(gaps.zones()[0].bars.start, 49_999);
    }

    /// A study zone that spans the visible bars widens the auto range to its edges, as a
    /// per-bar value would, although the bars it began on are out of view.
    #[test]
    fn visible_study_zones_auto_scale() {
        // Fourteen bars around 100, a bar that leaves a gap from 101 to 102, then bars at 150.
        let bars: Vec<Bar> = [100.0; 14]
            .into_iter()
            .chain([103.0])
            .chain([150.0; 100])
            .enumerate()
            .map(|(i, p)| {
                let t = Utc.timestamp_opt(1_700_000_000 + i as i64 * 60, 0).unwrap();
                Bar::new(t, p, p + 1.0, p - 1.0, p, 1.0)
            })
            .collect();
        let mut gaps = Gaps::default();
        gaps.calculate(&bars);
        let mut state = crate::studies::ChartState::new(crate::model::BarData::from_bars(bars));
        state.time_scale_mut().set_width(80.0);
        state.time_scale_mut().set_bar_spacing(8.0);
        let transform = state.fit_price_scale([&gaps as &dyn Indicator]);
        let range = state.price_scale().range();
        assert!(transform.to_price(range.min) <= 101.0, "{range:?}");
    }

    /// Trail limits count from the current zone's left edge on every bar from the one after the
    /// gap, entering bars included; a limit of 1 ends on the next bar as 2 does; with partial
    /// closing an expired gap drops its open zone without showing the no-gaps notice; and
    /// `original_calculation` keeps the earlier rule for older saves. Full calculations, bar-by-bar
    /// streaming and live bar corrections agree on zones and notice.
    #[test]
    fn trail_limits_count_from_the_current_zone() {
        use crate::studies::InputValue;

        let make_bar = |i: usize, m: f64| {
            Bar::new(
                Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                m,
                m + 1.0,
                m - 1.0,
                m,
                1.0,
            )
        };
        let zone = |bars, top, bottom| StudyZone {
            bars,
            top,
            bottom,
            plot: 0,
        };
        type Row<'a> = (&'a [f64], bool, usize, bool, &'a [StudyZone]);
        let rows: &[Row<'_>] = &[
            (
                &[103.0, 102.5, 103.0, 103.0, 103.0],
                true,
                3,
                false,
                &[zone(13..16, 102.0, 101.0)],
            ),
            (
                &[103.0, 102.5, 103.0, 103.0, 103.0],
                true,
                3,
                true,
                &[zone(13..16, 102.0, 101.0), zone(15..19, 101.5, 101.0)],
            ),
            (
                &[103.0, 103.0, 102.5, 103.0, 103.0, 103.0, 103.0],
                true,
                3,
                false,
                &[zone(13..17, 102.0, 101.0)],
            ),
            (
                &[103.0, 103.0, 103.0],
                false,
                1,
                false,
                &[zone(13..16, 102.0, 101.0)],
            ),
            (
                &[103.0, 103.0, 103.0],
                false,
                1,
                true,
                &[zone(13..15, 102.0, 101.0)],
            ),
            (&[103.0, 103.0, 103.0, 103.0], true, 3, false, &[]),
        ];

        for (case, &(mids, partial, limit, original, expected)) in rows.iter().enumerate() {
            let bars: Vec<Bar> = [100.0; 14]
                .into_iter()
                .chain(mids.iter().copied())
                .enumerate()
                .map(|(i, m)| make_bar(i, m))
                .collect();
            let build = || {
                let mut gaps = Gaps::default()
                    .with_partial_closing(partial)
                    .with_trail_limit(Some(limit));
                gaps.set_input("original_calculation", InputValue::Toggle(original))
                    .unwrap();
                gaps
            };

            let mut full = build();
            full.calculate(&bars);
            assert_eq!(full.zones(), expected, "case {case} zones");
            assert_eq!(full.table(), None, "case {case} notice");

            let mut incremental = build();
            incremental.calculate(&[]);
            for end in 1..=bars.len() {
                incremental.update(&bars[..end], end - 1);
                let mut fresh = build();
                fresh.calculate(&bars[..end]);
                assert_eq!(
                    incremental.zones(),
                    fresh.zones(),
                    "case {case} stream zones {end}"
                );
                assert_eq!(
                    incremental.table(),
                    fresh.table(),
                    "case {case} stream notice {end}"
                );

                let mut corrected = bars[..end].to_vec();
                let m = corrected[end - 1].close - 0.5;
                corrected[end - 1] = make_bar(end - 1, m);
                incremental.update(&corrected, end - 1);
                let mut fresh_corrected = build();
                fresh_corrected.calculate(&corrected);
                assert_eq!(
                    incremental.zones(),
                    fresh_corrected.zones(),
                    "case {case} correction zones {end}"
                );
                assert_eq!(
                    incremental.table(),
                    fresh_corrected.table(),
                    "case {case} correction notice {end}"
                );

                incremental.update(&bars[..end], end - 1);
                assert_eq!(
                    incremental.zones(),
                    fresh.zones(),
                    "case {case} restore zones {end}"
                );
                assert_eq!(
                    incremental.table(),
                    fresh.table(),
                    "case {case} restore notice {end}"
                );
            }
        }
    }

    /// "New gap appeared" is true on the bar each gap is found and "Gap closed" on the bar an
    /// open gap is covered or reaches its trail limit, never on a partial fill or a gap that Max
    /// number of gaps drops; a bar past the data and an unknown condition have no answer. Full
    /// calculations, bar-by-bar streaming and live bar corrections agree.
    #[test]
    fn alerts_mark_new_and_closed_gaps() {
        let make_bar = |i: usize, m: f64| {
            Bar::new(
                Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                m,
                m + 1.0,
                m - 1.0,
                m,
                1.0,
            )
        };
        type Row<'a> = (
            &'a [f64],
            bool,
            Option<usize>,
            usize,
            &'a [usize],
            &'a [usize],
        );
        let rows: &[Row<'_>] = &[
            (&[103.0, 103.0, 102.5, 103.0], false, None, 15, &[14], &[16]),
            (
                &[103.0, 103.0, 102.5, 103.0, 102.0, 101.5],
                true,
                None,
                15,
                &[14],
                &[19],
            ),
            (
                &[103.0, 103.0, 103.0, 103.0],
                false,
                Some(3),
                15,
                &[14],
                &[16],
            ),
            (&[103.0, 106.0, 106.0], false, None, 1, &[14, 15], &[]),
        ];

        for (case, &(mids, partial, limit, max, appeared, closed)) in rows.iter().enumerate() {
            let bars: Vec<Bar> = [100.0; 14]
                .into_iter()
                .chain(mids.iter().copied())
                .enumerate()
                .map(|(i, m)| make_bar(i, m))
                .collect();
            let build = || {
                Gaps::new(max, 30.0)
                    .with_partial_closing(partial)
                    .with_trail_limit(limit)
            };
            let events = |gaps: &Gaps, len: usize| -> [Vec<Option<bool>>; 2] {
                [0, 1].map(|c| (0..=len).map(|bar| gaps.alert_condition(c, bar)).collect())
            };

            let mut full = build();
            full.calculate(&bars);
            assert_eq!(
                full.alert_conditions(),
                ["New gap appeared", "Gap closed"],
                "case {case}"
            );
            for (condition, marked) in [appeared, closed].into_iter().enumerate() {
                let expected: Vec<_> = (0..=bars.len())
                    .map(|bar| (bar < bars.len()).then_some(marked.contains(&bar)))
                    .collect();
                assert_eq!(
                    events(&full, bars.len())[condition],
                    expected,
                    "case {case} condition {condition}"
                );
            }
            assert_eq!(full.alert_condition(2, 14), None, "case {case}");

            let mut incremental = build();
            incremental.calculate(&[]);
            for end in 1..=bars.len() {
                incremental.update(&bars[..end], end - 1);
                let mut fresh = build();
                fresh.calculate(&bars[..end]);
                assert_eq!(
                    events(&incremental, end),
                    events(&fresh, end),
                    "case {case} stream {end}"
                );

                let mut corrected = bars[..end].to_vec();
                let m = corrected[end - 1].close - 0.5;
                corrected[end - 1] = make_bar(end - 1, m);
                incremental.update(&corrected, end - 1);
                let mut fresh_corrected = build();
                fresh_corrected.calculate(&corrected);
                assert_eq!(
                    events(&incremental, end),
                    events(&fresh_corrected, end),
                    "case {case} correction {end}"
                );

                incremental.update(&bars[..end], end - 1);
                assert_eq!(
                    events(&incremental, end),
                    events(&fresh, end),
                    "case {case} restore {end}"
                );
            }
        }
    }

    /// Until fourteen bars give an average range any gap counts, and with partial closing a bar
    /// that reaches exactly the far edge leaves a piece of no height that the next bar beyond it
    /// closes. Studies saved before these rules keep the earlier ones.
    #[test]
    fn gaps_count_before_the_average_and_close_beyond_the_far_edge() {
        use crate::studies::InputValue;

        let zone = |bars, top, bottom, plot| StudyZone {
            bars,
            top,
            bottom,
            plot,
        };
        let early: Vec<f64> = [100.0; 6].into_iter().chain([104.0; 3]).collect();
        let flat =
            |mids: &[f64]| -> Vec<f64> { [100.0; 14].into_iter().chain(mids.to_vec()).collect() };
        let up = flat(&[103.0, 102.0, 102.0, 101.5]);
        let down = flat(&[97.0, 98.0, 98.0, 98.5]);
        type Row<'a> = (&'a [f64], bool, bool, Vec<StudyZone>);
        let rows: [Row<'_>; 6] = [
            (&early, false, false, vec![zone(5..9, 103.0, 101.0, 0)]),
            (&early, false, true, vec![]),
            (
                &up,
                true,
                false,
                vec![zone(13..16, 102.0, 101.0, 0), zone(15..18, 101.0, 101.0, 0)],
            ),
            (&up, true, true, vec![zone(13..16, 102.0, 101.0, 0)]),
            (
                &down,
                true,
                false,
                vec![zone(13..16, 99.0, 98.0, 1), zone(15..18, 99.0, 99.0, 1)],
            ),
            (&down, true, true, vec![zone(13..16, 99.0, 98.0, 1)]),
        ];
        for (case, (mids, partial, original, expected)) in rows.into_iter().enumerate() {
            let bars: Vec<Bar> = mids
                .iter()
                .enumerate()
                .map(|(i, &m)| {
                    let time = Utc.timestamp_opt(i as i64 * 60, 0).unwrap();
                    Bar::new(time, m, m + 1.0, m - 1.0, m, 1.0)
                })
                .collect();
            let mut gaps = Gaps::default().with_partial_closing(partial);
            gaps.set_input("original_zones", InputValue::Toggle(original))
                .unwrap();
            gaps.calculate(&bars);
            assert_eq!(gaps.zones(), expected, "case {case}");
        }
    }
}
