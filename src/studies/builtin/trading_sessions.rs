//! Trading Sessions
//!
//! Marks the bars that open within each of up to three trading sessions, by default the
//! regular hours of the Tokyo, London and New York stock exchanges, the Asian, European and
//! North American sessions, each in its own exchange time zone so daylight saving shifts the
//! marks with the session. A session without a time zone follows the time zone of the
//! symbol's exchange, or UTC without one.
//!
//! # Calculation
//! A bar belongs to a session when its open time, read in the session's time zone, lies in
//! `[start, end)`. A session whose end is at or before its start runs overnight, from the
//! start to the end on the next day; one whose end equals its start lasts the whole day.
//! Sessions apply on every day; markets without weekend bars have no weekend sessions. Like any
//! session study it needs intraday bars: on intervals of a day or longer it draws nothing and
//! shows a notice that it works on intraday intervals only.
//!
//! By default each session is drawn as a box from its high to its low, tinted in the session
//! colour, labelled below it with its name, range (in ticks of the symbol's tick size, or high
//! minus low without one) and average price (the mean of its closes), and crossed by lines at its
//! open and close, dashed by default and shown by one switch, with the band between them tinted
//! again while both show, and at its average price, dotted by default, which shows with the
//! average price label. With Show session backgrounds on, each session is also a background
//! plot, 1 on the bars in the session and without a value elsewhere, tinting the full height of
//! the pane; off, as by default, the outputs hold no values. Lines and labels
//! take the session colour at full opacity. An overnight session is one session across midnight,
//! and one lasting the whole day ends at its start time. Bars with a price that is not finite do
//! not count.
//!
//! # Example
//! ```
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Indicator, TradingSessions};
//!
//! // 00:00 UTC is 09:00 in Tokyo, in its session; 09:00 UTC is 09:00 in London in January.
//! let bars: Vec<Bar> = [0, 9]
//!     .into_iter()
//!     .map(|h| Bar::new(Utc.with_ymd_and_hms(2024, 1, 15, h, 0, 0).unwrap(), 1.0, 1.0, 1.0, 1.0, 1.0))
//!     .collect();
//! let mut sessions = TradingSessions::new().with_backgrounds(true);
//! sessions.calculate(&bars);
//! assert_eq!(sessions.values().value(0, 0), Some(1.0));
//! assert_eq!(sessions.values().value(1, 0), None);
//! assert_eq!(sessions.values().value(1, 1), Some(1.0));
//! ```

use crate::model::local_time;
use crate::model::{Bar, BarClock, LineStyle, TimezoneId};
use crate::studies::inputs::{clock, minutes, upgrade_saved_value};
use crate::studies::palette;
use crate::studies::stepper::update_window;
use crate::studies::{Indicator, IndicatorValues, LabelPlacement, StudyLabel, StudyZone};
use chrono::{NaiveDate, NaiveTime, TimeDelta, Timelike};
use egui::Color32;
use std::ops::Range;

/// Boxes, labels and lines of up to three trading sessions on intraday charts.
///
/// The chart supplies its interval through [`Indicator::set_bar_clock`]; without it every
/// bar is treated as intraday.
#[derive(Clone, Debug)]
pub struct TradingSessions {
    names: [String; 3],
    show: [bool; 3],
    /// Session start, in minutes after midnight in the session's time zone.
    start: [usize; 3],
    /// Session end, in minutes after midnight in the session's time zone.
    end: [usize; 3],
    /// Each session's time zone; `None` follows `exchange`.
    zones: [Option<TimezoneId>; 3],
    /// The instrument's exchange time zone from `set_instrument`, UTC without one.
    exchange: TimezoneId,
    /// Whether the chart interval is a day or longer.
    daily: bool,
    values: IndicatorValues,
    colors: [Color32; 3],
    visible: bool,
    boxes: bool,
    name_labels: bool,
    range_labels: bool,
    average_labels: bool,
    open_lines: bool,
    close_lines: bool,
    average_lines: bool,
    /// Whether the open and close lines keep a switch each, as studies saved before the two were
    /// one do.
    separate_lines: bool,
    /// Whether each session also tints the full height of the pane over its bars.
    backgrounds: bool,
    /// Whether the study keeps the look of studies saved before boxes were tints: edged boxes,
    /// no band between the open and the close, and an average line with its own switch.
    legacy_style: bool,
    /// Patterns of the session open, close and average lines.
    open_style: LineStyle,
    close_style: LineStyle,
    average_style: LineStyle,
    /// The instrument's decimals and those of the study's presentation settings.
    precision: Option<usize>,
    label_precision: Option<usize>,
    /// The instrument's tick size, positive and finite, that session ranges are counted in.
    tick: Option<f64>,
    /// Sorted by first bar, then slot, as `study_zones` is.
    sessions: Vec<SessionSummary>,
    study_zones: Vec<StudyZone>,
    /// Sorted by bar, then plot, as `Indicator::labels` requires.
    labels: Vec<StudyLabel>,
    /// The session each slot was building before the last of `source_len` bars, when known.
    before_last: Option<[Option<SessionSummary>; 3]>,
    source_len: usize,
}

/// One session of one slot on one day.
#[derive(Clone, Debug)]
struct SessionSummary {
    slot: usize,
    day: NaiveDate,
    bars: Range<usize>,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    close_sum: f64,
    closes: usize,
}

impl SessionSummary {
    /// The mean of its closes.
    fn average(&self) -> f64 {
        self.close_sum / self.closes as f64
    }

    /// The bar its label is centred on: the middle one, or the first of the two middle ones.
    fn middle(&self) -> usize {
        self.bars.start + (self.bars.len() - 1) / 2
    }
}

/// The exchange time zones of the default sessions, each with the standard-time offset in hours
/// that stands in for it without `timezones`.
const ZONES: [(&str, i32); 3] = [
    ("Asia/Tokyo", 9),
    ("Europe/London", 0),
    ("America/New_York", -5),
];

/// Patterns of the session lines, in input order.
const LINE_STYLES: [LineStyle; 3] = [LineStyle::Solid, LineStyle::Dashed, LineStyle::Dotted];

/// The time zone named `name` or, without `timezones`, the offset that stands in for the zone
/// of a default session, so that a template saved with `timezones` loads without it.
fn zone(name: &str) -> Option<TimezoneId> {
    TimezoneId::named(name).or_else(|| {
        let (_, hours) = ZONES.into_iter().find(|(zone, _)| *zone == name)?;
        TimezoneId::fixed_offset(hours * 3600)
    })
}

impl TradingSessions {
    /// Tokyo 09:00 to 15:00, London 08:30 to 16:30 and New York 09:30 to 16:00, each in
    /// its exchange time zone. Without `timezones`, these use fixed standard-time offsets
    /// of +09:00, +00:00 and -05:00. Override them with [`with_session`](Self::with_session).
    pub fn new() -> Self {
        let tint =
            |color: Color32| Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 38);
        Self {
            names: ["Tokyo".into(), "London".into(), "New York".into()],
            show: [true; 3],
            start: [9 * 60, 8 * 60 + 30, 9 * 60 + 30],
            end: [15 * 60, 16 * 60 + 30, 16 * 60],
            zones: ZONES.map(|(name, _)| zone(name)),
            exchange: TimezoneId::utc(),
            daily: false,
            values: IndicatorValues::new(),
            colors: [
                tint(palette::BLUE),
                tint(palette::WARM_ORANGE),
                tint(palette::TEAL),
            ],
            visible: true,
            boxes: true,
            name_labels: true,
            range_labels: true,
            average_labels: true,
            open_lines: true,
            close_lines: true,
            average_lines: false,
            separate_lines: false,
            backgrounds: false,
            legacy_style: false,
            open_style: LineStyle::Dashed,
            close_style: LineStyle::Dashed,
            average_style: LineStyle::Dotted,
            precision: None,
            label_precision: None,
            tick: None,
            sessions: Vec::new(),
            study_zones: Vec::new(),
            labels: Vec::new(),
            before_last: None,
            source_len: 0,
        }
    }

    /// Replaces session `slot` (0, 1 or 2; others are ignored) with `name`, open from `start`
    /// to `end` in `zone`. Seconds are dropped, and the name is kept on one line, without control
    /// characters or surrounding spaces.
    pub fn with_session(
        mut self,
        slot: usize,
        name: impl Into<String>,
        start: NaiveTime,
        end: NaiveTime,
        zone: TimezoneId,
    ) -> Self {
        if slot < 3 {
            let name: String = name.into();
            self.names[slot] = name.replace(char::is_control, " ").trim().to_owned();
            self.start[slot] = minutes(start);
            self.end[slot] = minutes(end);
            self.zones[slot] = Some(zone);
        }
        self
    }

    /// Shows or hides session `slot`.
    pub fn with_shown(mut self, slot: usize, show: bool) -> Self {
        if let Some(shown) = self.show.get_mut(slot) {
            *shown = show;
        }
        self
    }

    /// Whether each session is drawn as a box from its high to its low over its bars, tinted in
    /// the session colour. On by default.
    pub fn with_boxes(mut self, boxes: bool) -> Self {
        self.boxes = boxes;
        self
    }

    /// Whether each session also tints the full height of the pane over its bars, its output
    /// holding 1 on them. Off by default: the outputs then hold no values.
    pub fn with_backgrounds(mut self, backgrounds: bool) -> Self {
        self.backgrounds = backgrounds;
        self
    }

    /// Which labels each session carries below its box: its name (on by default), its range
    /// (its height in ticks of the instrument's tick size, or high minus low without one) and its
    /// average price, the mean of its closes, which also draws the session's average line, dotted
    /// unless its style input chooses another pattern. All three on by default.
    pub fn with_labels(mut self, names: bool, ranges: bool, averages: bool) -> Self {
        self.name_labels = names;
        self.range_labels = ranges;
        self.average_labels = averages;
        self
    }

    /// Which lines cross each session: at its open and its close, dashed unless their style
    /// inputs choose another pattern, with the band between them tinted while both show. Equal
    /// `opens` and `closes` set the one Show session open and close lines switch; different ones
    /// keep a switch each, as studies saved before the switches were one do. `averages` is the
    /// separate average line switch of studies restored with `legacy_style` on; on other studies
    /// the average price of [`with_labels`](Self::with_labels) draws the average line. On by
    /// default for the open and close lines.
    pub fn with_lines(mut self, opens: bool, closes: bool, averages: bool) -> Self {
        self.open_lines = opens;
        self.close_lines = closes;
        self.average_lines = averages;
        self.separate_lines = opens != closes;
        self
    }
}

impl TradingSessions {
    /// The time zone session `slot` is read in.
    fn session_zone(&self, slot: usize) -> &TimezoneId {
        self.zones[slot].as_ref().unwrap_or(&self.exchange)
    }

    /// Whether a time of day, in seconds after midnight, lies in session `slot`.
    fn inside(&self, slot: usize, second: u32) -> bool {
        let (start, end) = (self.start[slot] as u32 * 60, self.end[slot] as u32 * 60);
        match start.cmp(&end) {
            std::cmp::Ordering::Less => (start..end).contains(&second),
            std::cmp::Ordering::Greater => second >= start || second < end,
            std::cmp::Ordering::Equal => true,
        }
    }

    /// Whether sessions draw their average line: with their average price, or by its own switch
    /// on studies saved before the two were one.
    fn average_line(&self) -> bool {
        if self.legacy_style {
            self.average_lines
        } else {
            self.average_labels
        }
    }

    /// Whether sessions draw their close line: with the open line, or by its own switch on
    /// studies saved before the two were one.
    fn close_line(&self) -> bool {
        if self.separate_lines {
            self.close_lines
        } else {
            self.open_lines
        }
    }

    /// Whether the band between each session's open and close is tinted: on new studies, while
    /// both lines show.
    fn bands(&self) -> bool {
        !self.legacy_style && self.open_lines && self.close_line()
    }

    /// The sessions of `slot` in `data` from bar `first` on, each day's from its start time,
    /// continuing `current`, the session the bars before `first` were building. Returns the
    /// session the bars before the last were building.
    fn scan(
        &self,
        slot: usize,
        data: &[Bar],
        first: usize,
        mut current: Option<SessionSummary>,
        out: &mut Vec<SessionSummary>,
    ) -> Option<SessionSummary> {
        let mut before_last = None;
        let start = TimeDelta::minutes(self.start[slot] as i64);
        for (at, bar) in data.iter().enumerate().skip(first) {
            if at + 1 == data.len() {
                before_last = current.clone();
            }
            if ![bar.open, bar.high, bar.low, bar.close]
                .iter()
                .all(|price| price.is_finite())
            {
                continue;
            }
            let local = local_time(self.session_zone(slot).clone(), bar.time);
            if !self.inside(slot, local.num_seconds_from_midnight()) {
                continue;
            }
            let day = local
                .checked_sub_signed(start)
                .map_or(local.date(), |time| time.date());
            match &mut current {
                Some(session) if session.day == day => {
                    session.bars.end = at + 1;
                    session.high = session.high.max(bar.high);
                    session.low = session.low.min(bar.low);
                    session.close = bar.close;
                    session.close_sum += bar.close;
                    session.closes += 1;
                }
                _ => {
                    out.extend(current.take());
                    current = Some(SessionSummary {
                        slot,
                        day,
                        bars: at..at + 1,
                        open: bar.open,
                        high: bar.high,
                        low: bar.low,
                        close: bar.close,
                        close_sum: bar.close,
                        closes: 1,
                    });
                }
            }
        }
        out.extend(current);
        before_last
    }

    /// Writes the zones of `session`.
    fn emit_zones(&mut self, session: &SessionSummary) {
        let plot = 3 + session.slot;
        let line = |price: f64, plot: usize| StudyZone {
            bars: session.bars.clone(),
            top: price,
            bottom: price,
            plot,
        };
        if self.boxes {
            self.study_zones.push(StudyZone {
                bars: session.bars.clone(),
                top: session.high,
                bottom: session.low,
                plot,
            });
        }
        // Under the lines, and emitted without height too: `update_sessions` counts the zones of
        // every session alike.
        if self.bands() {
            self.study_zones.push(StudyZone {
                bars: session.bars.clone(),
                top: session.open.max(session.close),
                bottom: session.open.min(session.close),
                plot: 15 + session.slot,
            });
        }
        if self.open_lines {
            self.study_zones.push(line(session.open, 9 + session.slot));
        }
        if self.close_line() {
            self.study_zones
                .push(line(session.close, 12 + session.slot));
        }
        if self.average_line() {
            self.study_zones
                .push(line(session.average(), 6 + session.slot));
        }
    }

    /// The label of `session`, centred below its box, unless it has no text.
    fn label(&self, session: &SessionSummary) -> Option<StudyLabel> {
        let precision = self.label_precision.or(self.precision);
        let price = |value: f64| crate::scales::StudyFormat::Price.format(value, precision);
        let mut lines = Vec::new();
        if self.name_labels && !self.names[session.slot].is_empty() {
            lines.push(self.names[session.slot].clone());
        }
        if self.range_labels {
            let range = session.high - session.low;
            // Adding 0 writes the -0 that a malformed bar can round to as 0.
            let ticks = self.tick.map(|tick| (range / tick).round() + 0.0);
            lines.push(match ticks.filter(|ticks| ticks.is_finite()) {
                Some(1.0) => "Range: 1 tick".to_owned(),
                Some(ticks) => format!("Range: {ticks:.0} ticks"),
                None => format!("Range: {}", price(range)),
            });
        }
        if self.average_labels {
            lines.push(format!("Avg: {}", price(session.average())));
        }
        (!lines.is_empty()).then(|| StudyLabel {
            bar: session.middle(),
            price: session.low,
            text: lines.join("\n"),
            placement: LabelPlacement::Below,
            plot: session.slot,
        })
    }

    /// Brings the sessions up to date. Each slot resumes the session its bars before `from` were
    /// building: the one kept before the last bar when only that bar changed, else its latest
    /// session that ends by `from`, after reading again the bars of one that reaches past it.
    fn update_sessions(&mut self, data: &[Bar], from: usize) {
        let from = from.min(self.source_len).min(data.len());
        // The chart follows an update with `update(data, len)`, which must keep `before_last`.
        if from == data.len() && from == self.source_len {
            return;
        }
        let before_last = self
            .before_last
            .take()
            .filter(|_| from + 1 == self.source_len);
        self.source_len = data.len();
        if self.daily {
            self.sessions.clear();
            self.study_zones.clear();
            self.labels.clear();
            return;
        }
        // Per slot, the bar to read from and the session the bars before it were building.
        let started = self
            .sessions
            .partition_point(|session| session.bars.start < from);
        let resume: [_; 3] = std::array::from_fn(|slot| {
            if let Some(before_last) = &before_last {
                return (from, before_last[slot].clone());
            }
            if !self.show[slot] {
                return (from, None);
            }
            let mut latest = self.sessions[..started]
                .iter()
                .rev()
                .filter(|session| session.slot == slot);
            match (latest.next(), latest.next()) {
                (Some(last), previous) if last.bars.end > from => {
                    (last.bars.start, previous.cloned())
                }
                (last, _) => (from, last.cloned()),
            }
        });
        // Sessions of a slot from the one it resumes on are written again.
        let cut = |slot: usize| {
            let (first, current) = &resume[slot];
            current
                .as_ref()
                .map_or(*first, |session| session.bars.start)
        };
        let first = cut(0).min(cut(1)).min(cut(2));
        let keep = self
            .sessions
            .partition_point(|session| session.bars.start < first);
        let mut tail = self.sessions.split_off(keep);
        tail.retain(|session| session.bars.start < cut(session.slot));
        let kept = self.labels.partition_point(|label| label.bar < first);
        self.labels.truncate(kept);
        let per_session = [
            self.boxes,
            self.bands(),
            self.open_lines,
            self.close_line(),
            self.average_line(),
        ]
        .iter()
        .filter(|shown| **shown)
        .count();
        self.study_zones.truncate(keep * per_session);
        let mut before_last: [_; 3] = Default::default();
        for (slot, (first, current)) in resume.into_iter().enumerate() {
            if self.show[slot] {
                before_last[slot] = self.scan(slot, data, first, current, &mut tail);
            }
        }
        self.before_last = (from < data.len()).then_some(before_last);
        tail.sort_by_key(|session| (session.bars.start, session.slot));
        for session in &tail {
            self.emit_zones(session);
        }
        // A kept session centred at or after `first` lost its label to the cut above.
        let mut labels: Vec<_> = self
            .sessions
            .iter()
            .filter(|session| session.middle() >= first)
            .chain(&tail)
            .filter_map(|session| self.label(session))
            .collect();
        labels.sort_by_key(|label| (label.bar, label.plot));
        self.labels.append(&mut labels);
        self.sessions.append(&mut tail);
    }

    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::missing(data.len());
        if !data.is_empty() {
            // Every bar holds a value for each of the three plots, even a hidden one.
            values.set_value(2, 0, f64::NAN);
        }
        if self.daily || !self.backgrounds {
            return values;
        }
        for slot in (0..3).filter(|&slot| self.show[slot]) {
            let zone = self.session_zone(slot);
            for (i, bar) in data.iter().enumerate() {
                let second = local_time(zone.clone(), bar.time).num_seconds_from_midnight();
                if self.inside(slot, second) {
                    values.set_value(slot, i, 1.0);
                }
            }
        }
        values
    }
}

impl Default for TradingSessions {
    fn default() -> Self {
        Self::new()
    }
}

/// The ordinal of each session in input labels, in lower and upper case.
const SLOTS: [(&str, &str); 3] = [("first", "First"), ("second", "Second"), ("third", "Third")];

impl Indicator for TradingSessions {
    /// Each session shows or not, and has a name, a start and an end time of day and a time zone
    /// that [`TimezoneId::named`] reads, or none to follow the instrument's exchange time zone
    /// (UTC without one). A start or end set as a count of minutes after midnight and a zone set
    /// as text, as studies saved them before, are accepted too. The toggles after them apply to
    /// every session; its average price is the mean of its closes. The line styles, in the Style
    /// tab, set the pattern of every session's open, close and average lines. Show session
    /// average prices also draws each session's average line, and Show session open and close
    /// lines draws both lines; the `close_lines` input is then hidden and has no effect. Show
    /// session backgrounds tints the full pane height over each session's bars. Studies saved
    /// before boxes were tints restore with the hidden `legacy_style` input on: edged boxes, no
    /// band and a separate Show session average lines switch. Studies saved before one switch drew
    /// both lines restore with the hidden `separate_lines` input on, a switch for each line.
    fn inputs(&self) -> Vec<crate::studies::StudyInput> {
        use crate::studies::{InputKind, InputValue, StudyInput};
        let defaults = Self::default();
        let mut inputs = Vec::with_capacity(28);
        for (slot, (lower, upper)) in SLOTS.into_iter().enumerate() {
            let input = |field: &str, label: String, value, default, kind| {
                StudyInput::new(format!("{field} [{slot}]"), label, value, kind)
                    .with_default(default)
            };
            // An empty name follows the exchange.
            let zone_value = |zones: &[Option<TimezoneId>; 3]| {
                InputValue::TimeZone(zones[slot].as_ref().map_or("", TimezoneId::name).into())
            };
            inputs.extend([
                input(
                    "show",
                    format!("Show {lower} session"),
                    InputValue::Toggle(self.show[slot]),
                    InputValue::Toggle(defaults.show[slot]),
                    InputKind::Toggle,
                ),
                input(
                    "name",
                    format!("{upper} session name"),
                    InputValue::Text(self.names[slot].clone()),
                    InputValue::Text(defaults.names[slot].clone()),
                    InputKind::Text,
                ),
                input(
                    "start",
                    format!("{upper} session start"),
                    InputValue::TimeOfDay(clock(self.start[slot])),
                    InputValue::TimeOfDay(clock(defaults.start[slot])),
                    InputKind::TimeOfDay,
                ),
                input(
                    "end",
                    format!("{upper} session end"),
                    InputValue::TimeOfDay(clock(self.end[slot])),
                    InputValue::TimeOfDay(clock(defaults.end[slot])),
                    InputKind::TimeOfDay,
                ),
                input(
                    "zone",
                    format!("{upper} session time zone"),
                    zone_value(&self.zones),
                    zone_value(&defaults.zones),
                    InputKind::TimeZone { exchange: true },
                ),
            ]);
        }
        for (id, label, value, default) in [
            ("boxes", "Show session boxes", self.boxes, defaults.boxes),
            (
                "backgrounds",
                "Show session backgrounds",
                self.backgrounds,
                defaults.backgrounds,
            ),
            (
                "name_labels",
                "Show session names",
                self.name_labels,
                defaults.name_labels,
            ),
            (
                "range_labels",
                "Show session ranges",
                self.range_labels,
                defaults.range_labels,
            ),
            (
                "average_labels",
                "Show session average prices",
                self.average_labels,
                defaults.average_labels,
            ),
            (
                "open_lines",
                if self.separate_lines {
                    "Show session open lines"
                } else {
                    "Show session open and close lines"
                },
                self.open_lines,
                defaults.open_lines,
            ),
            (
                "close_lines",
                "Show session close lines",
                self.close_lines,
                defaults.close_lines,
            ),
            (
                "average_lines",
                "Show session average lines",
                self.average_lines,
                defaults.average_lines,
            ),
        ] {
            let input = StudyInput::new(id, label, InputValue::Toggle(value), InputKind::Toggle)
                .with_default(InputValue::Toggle(default));
            // New studies draw the average line with the average price, and the close line with
            // the open line.
            let hidden = match id {
                "average_lines" => !self.legacy_style,
                "close_lines" => !self.separate_lines,
                _ => false,
            };
            inputs.push(if hidden {
                input.shown_when("boxes", Vec::new())
            } else {
                input
            });
        }
        let choice = |style: LineStyle| {
            InputValue::Choice(LINE_STYLES.iter().position(|s| *s == style).unwrap_or(0))
        };
        for (id, label, parent, style, default) in [
            (
                "open_line_style",
                "Session open line style",
                "open_lines",
                self.open_style,
                defaults.open_style,
            ),
            (
                "close_line_style",
                "Session close line style",
                if self.separate_lines {
                    "close_lines"
                } else {
                    "open_lines"
                },
                self.close_style,
                defaults.close_style,
            ),
            (
                "average_line_style",
                "Session average line style",
                if self.legacy_style {
                    "average_lines"
                } else {
                    "average_labels"
                },
                self.average_style,
                defaults.average_style,
            ),
        ] {
            let styles = vec!["Solid".into(), "Dashed".into(), "Dotted".into()];
            inputs.push(
                StudyInput::new(id, label, choice(style), InputKind::Choice(styles))
                    .with_default(choice(default))
                    .shown_when(parent, [1])
                    .in_style_tab(),
            );
        }
        // Studies saved before boxes were tints keep their look; never shown.
        inputs.push(
            StudyInput::new(
                "legacy_style",
                "Earlier session style",
                InputValue::Toggle(self.legacy_style),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("boxes", Vec::new()),
        );
        // Studies saved before one switch drew both lines keep a switch each; never shown.
        inputs.push(
            StudyInput::new(
                "separate_lines",
                "Separate session open and close switches",
                InputValue::Toggle(self.separate_lines),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("boxes", Vec::new()),
        );
        inputs
    }

    fn set_input(
        &mut self,
        id: &str,
        value: crate::studies::InputValue,
    ) -> Result<(), crate::studies::StudyError> {
        use crate::studies::InputValue;
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        let value = upgrade_saved_value(&schema.kind, value);
        if !schema.accepts(&value) {
            return Err(crate::studies::StudyError::invalid_input(id));
        }
        let style = match id {
            "open_line_style" => Some(&mut self.open_style),
            "close_line_style" => Some(&mut self.close_style),
            "average_line_style" => Some(&mut self.average_style),
            _ => None,
        };
        if let (Some(style), InputValue::Choice(choice)) = (style, &value) {
            // Read when drawing; nothing to calculate.
            *style = LINE_STYLES[*choice];
            return Ok(());
        }
        let option = match id {
            "boxes" => Some(&mut self.boxes),
            "backgrounds" => Some(&mut self.backgrounds),
            "name_labels" => Some(&mut self.name_labels),
            "range_labels" => Some(&mut self.range_labels),
            "average_labels" => Some(&mut self.average_labels),
            "open_lines" => Some(&mut self.open_lines),
            "close_lines" => Some(&mut self.close_lines),
            "average_lines" => Some(&mut self.average_lines),
            "legacy_style" => Some(&mut self.legacy_style),
            "separate_lines" => Some(&mut self.separate_lines),
            _ => None,
        };
        if let (Some(option), InputValue::Toggle(on)) = (option, &value) {
            *option = *on;
            self.calculate(&[]);
            return Ok(());
        }
        // Every other id is `field [slot]`, as the schema lookup confirmed.
        let (field, slot) = id
            .split_once(" [")
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        let slot: usize = slot
            .trim_end_matches(']')
            .parse()
            .map_err(|_| crate::studies::StudyError::UnknownInput(id.into()))?;
        match (field, value) {
            ("show", InputValue::Toggle(show)) => self.show[slot] = show,
            ("name", InputValue::Text(name)) => self.names[slot] = name,
            ("start", InputValue::TimeOfDay(time)) => self.start[slot] = minutes(time),
            ("end", InputValue::TimeOfDay(time)) => self.end[slot] = minutes(time),
            ("zone", InputValue::TimeZone(name)) => {
                self.zones[slot] = if name.is_empty() {
                    None
                } else {
                    Some(
                        zone(&name).ok_or_else(|| crate::studies::StudyError::InvalidInput {
                            id: id.into(),
                            reason: "names no known time zone".into(),
                        })?,
                    )
                };
            }
            _ => return Err(crate::studies::StudyError::UnknownInput(id.into())),
        }
        self.calculate(&[]);
        Ok(())
    }

    fn name(&self) -> &str {
        "Trading Sessions"
    }

    fn desc(&self) -> &str {
        "Trading Sessions - Boxes, ranges and averages of the Tokyo, London and New York sessions"
    }

    /// Session boxes use plots 3 to 5, average lines 6 to 8, open lines 9 to 11, close lines 12 to
    /// 14 and the bands between the open and the close 15 to 17, past the three outputs. Boxes and
    /// bands are tints, the session colour as it is without edges; lines are in that colour at
    /// full opacity, as the labels are. Studies saved before boxes were tints edge their boxes in
    /// the opaque colour over a fill at 15% of it.
    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        if (3..18).contains(&line) {
            let color = self.colors[line % 3];
            let tint = matches!(line / 3, 1 | 5) && !self.legacy_style;
            return crate::studies::PlotStyle {
                color: if tint { color } else { color.to_opaque() },
                // `paint_zones` fills the zones of a plot without width, without edges.
                width: if tint {
                    0.0
                } else if line / 3 == 2 {
                    2.0
                } else {
                    1.0
                },
                pattern: match line / 3 {
                    2 => self.average_style,
                    3 => self.open_style,
                    4 => self.close_style,
                    _ => LineStyle::Solid,
                },
                plot_type: crate::studies::PlotType::Line,
                visible: true,
            };
        }
        crate::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: LineStyle::Solid,
            plot_type: crate::studies::PlotType::BackgroundColor,
            visible: true,
        }
    }

    /// A session's box and lines take the visibility of its output.
    fn plot_output(&self, line: usize) -> usize {
        line % 3
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Fixed(0)
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let mut values = std::mem::take(&mut self.values);
        update_window(
            &mut values,
            data,
            from,
            |_, from| from,
            |data| self.compute(data),
        );
        self.values = values;
        self.update_sessions(data, from);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn set_bar_clock(&mut self, clock: &BarClock) -> bool {
        let daily = clock.timeframe().is_some_and(|timeframe| {
            timeframe.duration_ms() >= crate::model::Timeframe::Day1.duration_ms()
        });
        let changed = daily != self.daily;
        self.daily = daily;
        changed
    }

    fn set_instrument(&mut self, instrument: Option<&crate::model::Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        let tick = instrument
            .and_then(|instrument| instrument.tick_size)
            .filter(|tick| tick.is_finite() && *tick > 0.0);
        let exchange = instrument
            .and_then(|instrument| instrument.time_zone.clone())
            .unwrap_or_else(TimezoneId::utc);
        // Only sessions without a time zone of their own move with the exchange.
        let changed = precision != self.precision
            || tick != self.tick
            || (exchange != self.exchange && self.zones.iter().any(Option::is_none));
        self.precision = precision;
        self.tick = tick;
        self.exchange = exchange;
        changed
    }

    fn zones(&self) -> &[StudyZone] {
        &self.study_zones
    }

    fn zones_cover_whole_bars(&self) -> bool {
        true
    }

    fn labels(&self) -> &[StudyLabel] {
        &self.labels
    }

    /// The study's own values are whole numbers, so its presentation settings hold 0 decimals by
    /// default, which says nothing about prices. Any other setting applies.
    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision.filter(|&decimals| decimals != 0);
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

    /// On daily and longer charts, a notice that sessions show on intraday intervals only.
    fn table(&self) -> Option<&crate::studies::StudyTable> {
        static NOTICE: std::sync::LazyLock<crate::studies::StudyTable> =
            std::sync::LazyLock::new(|| crate::studies::StudyTable {
                title: "Trading Sessions".to_owned(),
                columns: vec!["Interval".to_owned()],
                rows: vec![vec![crate::studies::StudyCell::Text(
                    "Works on intraday intervals only".to_owned(),
                )]],
                ..crate::studies::StudyTable::default()
            });
        self.daily.then(|| &*NOTICE)
    }

    // Its labels sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        self.names.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    type Row = (u32, u32, f64, f64, f64, f64);
    type ZoneRow = (Range<usize>, f64, f64, usize);
    // (name, study, zones, text of the label)
    type Case<'a> = (&'a str, Box<dyn Indicator>, Vec<ZoneRow>, Option<&'a str>);

    /// The one session "Name" from `start` to `end` hours, UTC, over bars of (day, hour, open,
    /// high, low, close) of January 2024.
    fn study(name: &str, start: u32, end: u32) -> TradingSessions {
        let time = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        TradingSessions::new()
            .with_session(0, name, time(start), time(end), TimezoneId::utc())
            .with_shown(1, false)
            .with_shown(2, false)
    }

    fn bars(rows: &[Row]) -> Vec<Bar> {
        rows.iter()
            .map(|&(day, hour, open, high, low, close)| {
                let time = Utc.with_ymd_and_hms(2024, 1, day, hour, 0, 0).unwrap();
                Bar::new(time, open, high, low, close, 1.0)
            })
            .collect()
    }

    fn zones(study: &dyn Indicator) -> Vec<ZoneRow> {
        let zones = study.zones().iter();
        zones
            .map(|zone| (zone.bars.clone(), zone.top, zone.bottom, zone.plot))
            .collect()
    }

    /// New York's 09:30 to 16:00, set as times of day or as the minute counts and zone text
    /// studies saved before (570 and 960), highlights the same bars in each session: 14:30 to
    /// 20:30 UTC on 15 January 2024, under standard time (UTC-5), and 13:30 to 19:30 on 15 July,
    /// under daylight saving time (UTC-4). Each session then reports a time of day and a zone.
    #[cfg(feature = "timezones")]
    #[test]
    fn session_hours_set_as_times_or_minute_counts_highlight_the_same_bars() {
        use crate::studies::{InputKind, InputValue};
        // Half-hour bars over 15 January and 15 July 2024, UTC.
        let data: Vec<Bar> = [1, 7]
            .into_iter()
            .flat_map(|month| {
                let midnight = Utc.with_ymd_and_hms(2024, month, 15, 0, 0, 0).unwrap();
                (0..48).map(move |i| {
                    Bar::new(
                        midnight + TimeDelta::minutes(i * 30),
                        1.0,
                        1.0,
                        1.0,
                        1.0,
                        1.0,
                    )
                })
            })
            .collect();
        let expected: Vec<_> = [(1, 14), (7, 13)]
            .into_iter()
            .flat_map(|(month, hour)| {
                let first = Utc.with_ymd_and_hms(2024, month, 15, hour, 30, 0).unwrap();
                (0..13).map(move |i| first + TimeDelta::minutes(i * 30))
            })
            .collect();
        let time =
            |hour, minute| InputValue::TimeOfDay(NaiveTime::from_hms_opt(hour, minute, 0).unwrap());
        let zone = "America/New_York".to_owned();
        let times = [
            ("start", time(9, 30)),
            ("end", time(16, 0)),
            ("zone", InputValue::TimeZone(zone.clone())),
        ];
        let saved = [
            ("start", InputValue::Length(570)),
            ("end", InputValue::Length(960)),
            ("zone", InputValue::Text(zone)),
        ];
        for (slot, (_, upper)) in SLOTS.into_iter().enumerate() {
            for set in [&times, &saved] {
                let mut sessions = TradingSessions::new().with_backgrounds(true);
                for (field, value) in set {
                    let id = format!("{field} [{slot}]");
                    sessions.set_input(&id, value.clone()).unwrap();
                }
                sessions.calculate(&data);
                let highlighted: Vec<_> = data
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| sessions.values().value(slot, *i) == Some(1.0))
                    .map(|(_, bar)| bar.time)
                    .collect();
                assert_eq!(highlighted, expected, "{set:?} [{slot}]");
                let inputs = sessions.inputs();
                for ((field, value), label) in times.iter().zip(["start", "end", "time zone"]) {
                    let input = inputs
                        .iter()
                        .find(|input| input.id == format!("{field} [{slot}]"))
                        .unwrap();
                    assert_eq!(input.label, format!("{upper} session {label}"));
                    assert_eq!(&input.value, value, "{set:?} [{slot}]");
                    assert!(
                        matches!(
                            (&input.kind, *field),
                            (InputKind::TimeOfDay, "start" | "end")
                                | (InputKind::TimeZone { exchange: true }, "zone")
                        ),
                        "{field} [{slot}]"
                    );
                }
            }
        }
    }

    /// A session without a time zone reads it as empty and follows the instrument's exchange:
    /// 09:00 to 12:00 is 04:00 to 07:00 UTC at +05:00, and 09:00 to 12:00 UTC without a zone. A
    /// session in a time zone of its own stays where it is.
    #[test]
    fn a_blank_zone_follows_the_exchange_time_zone() {
        use crate::model::Instrument;
        use crate::studies::InputValue;
        let day: Vec<Row> = (0..24).map(|hour| (15, hour, 1.0, 1.0, 1.0, 1.0)).collect();
        let data = bars(&day);
        let highlighted = |sessions: &TradingSessions| -> Vec<u32> {
            (0..data.len())
                .filter(|&i| sessions.values().value(0, i) == Some(1.0))
                .map(|i| data[i].time.hour())
                .collect()
        };
        let mut sessions = study("Test", 9, 12).with_backgrounds(true);
        sessions
            .set_input("zone [0]", InputValue::TimeZone(String::new()))
            .unwrap();
        let inputs = sessions.inputs();
        let zone = inputs.iter().find(|input| input.id == "zone [0]").unwrap();
        assert_eq!(zone.value, InputValue::TimeZone(String::new()));
        sessions.calculate(&data);
        assert_eq!(highlighted(&sessions), [9, 10, 11]);
        let exchange =
            Instrument::new("X").with_time_zone(TimezoneId::fixed_offset(5 * 3600).unwrap());
        let unzoned = Instrument::new("X");
        for (instrument, changed, hours) in [
            (&exchange, true, [4, 5, 6]),
            (&exchange, false, [4, 5, 6]),
            (&unzoned, true, [9, 10, 11]),
        ] {
            assert_eq!(sessions.set_instrument(Some(instrument)), changed);
            sessions.calculate(&data);
            assert_eq!(highlighted(&sessions), hours, "{:?}", instrument.time_zone);
        }

        let mut named = study("Test", 9, 12).with_backgrounds(true);
        assert!(!named.set_instrument(Some(&exchange)));
        named.calculate(&data);
        assert_eq!(highlighted(&named), [9, 10, 11]);
    }

    /// Session bars 1, 2 and 3, 12:00 being past its end: high 13, low 8.5, range 4.5, open 10,
    /// close 9 and average (11 + 12.5 + 9) / 3 = 10.8333.
    const DAY: &[Row] = &[
        (15, 8, 10.0, 11.0, 9.0, 10.0),
        (15, 9, 10.0, 12.0, 9.5, 11.0),
        (15, 10, 11.0, 13.0, 10.0, 12.5),
        (15, 11, 12.5, 12.8, 8.5, 9.0),
        (15, 12, 9.0, 10.0, 8.0, 9.5),
    ];

    /// Open and close lines tint the band between them, and the average price draws the average
    /// line; studies saved before keep edged boxes, no band and a separate average line switch.
    #[test]
    fn a_session_draws_its_box_labels_and_lines_each_with_its_own_toggle() {
        let average = 32.5 / 3.0;
        let square = (1..4, 13.0, 8.5, 3);
        let band = (1..4, 10.0, 9.0, 15);
        let open = (1..4, 10.0, 10.0, 9);
        let close = (1..4, 9.0, 9.0, 12);
        let mean = (1..4, average, average, 6);
        let all = || {
            study("Test", 9, 12)
                .with_labels(true, true, true)
                .with_lines(true, true, true)
        };
        let legacy = |mut sessions: TradingSessions| {
            sessions
                .set_input("legacy_style", crate::studies::InputValue::Toggle(true))
                .unwrap();
            sessions
        };
        let mut tick = all();
        let instrument = crate::model::Instrument::new("X").with_tick_size(0.001);
        tick.set_instrument(Some(&instrument));
        let mut one_tick = all();
        let instrument = crate::model::Instrument::new("X").with_tick_size(4.5);
        one_tick.set_instrument(Some(&instrument));
        // The style tab's default of 0 decimals for the study's own values keeps the prices.
        let mut styled = crate::studies::ConfiguredStudy::new(Box::new(all()));
        styled.apply_settings(&[], styled.settings()).unwrap();
        let mut set = crate::studies::ConfiguredStudy::new(Box::new(all()));
        let mut settings = set.settings();
        settings.precision = Some(3);
        set.apply_settings(&[], settings).unwrap();
        let mut unboxed = study("Test", 9, 12);
        unboxed
            .set_input("boxes", crate::studies::InputValue::Toggle(false))
            .unwrap();
        let mut unlined = all();
        unlined
            .set_input("open_lines", crate::studies::InputValue::Toggle(false))
            .unwrap();
        let all_text = "Test\nRange: 4.50\nAvg: 10.83";
        let all_zones = vec![
            square.clone(),
            band.clone(),
            open.clone(),
            close.clone(),
            mean.clone(),
        ];
        let rows: Vec<Case> = vec![
            (
                "defaults",
                Box::new(study("Test", 9, 12)),
                all_zones.clone(),
                Some(all_text),
            ),
            (
                "one switch for both lines",
                Box::new(unlined),
                vec![square.clone(), mean.clone()],
                Some(all_text),
            ),
            ("all", Box::new(all()), all_zones.clone(), Some(all_text)),
            (
                "no box",
                Box::new(all().with_boxes(false)),
                vec![band.clone(), open.clone(), close.clone(), mean.clone()],
                Some(all_text),
            ),
            (
                "no box, through the input",
                Box::new(unboxed),
                vec![band.clone(), open.clone(), close.clone(), mean.clone()],
                Some(all_text),
            ),
            (
                "no labels",
                Box::new(all().with_labels(false, false, false)),
                vec![square.clone(), band.clone(), open.clone(), close.clone()],
                None,
            ),
            (
                "range only",
                Box::new(all().with_labels(false, true, false)),
                vec![square.clone(), band.clone(), open.clone(), close.clone()],
                Some("Range: 4.50"),
            ),
            (
                "no lines",
                Box::new(all().with_lines(false, false, false)),
                vec![square.clone(), mean.clone()],
                Some(all_text),
            ),
            (
                "open line only",
                Box::new(
                    all()
                        .with_boxes(false)
                        .with_labels(true, true, false)
                        .with_lines(true, false, false),
                ),
                vec![open.clone()],
                Some("Test\nRange: 4.50"),
            ),
            (
                "instrument tick",
                Box::new(tick),
                all_zones.clone(),
                Some("Test\nRange: 4500 ticks\nAvg: 10.833"),
            ),
            (
                "one tick",
                Box::new(one_tick),
                all_zones.clone(),
                Some("Test\nRange: 1 tick\nAvg: 10.8"),
            ),
            (
                "default style precision",
                Box::new(styled),
                all_zones.clone(),
                Some(all_text),
            ),
            (
                "style precision",
                Box::new(set),
                all_zones.clone(),
                Some("Test\nRange: 4.500\nAvg: 10.833"),
            ),
            (
                "average price only",
                Box::new(
                    study("Test", 9, 12)
                        .with_labels(false, false, true)
                        .with_lines(false, false, false),
                ),
                vec![square.clone(), mean.clone()],
                Some("Avg: 10.83"),
            ),
            (
                "average line switch alone",
                Box::new(
                    study("Test", 9, 12)
                        .with_labels(true, false, false)
                        .with_lines(false, false, true),
                ),
                vec![square.clone()],
                Some("Test"),
            ),
            (
                "earlier save",
                Box::new(legacy(all())),
                vec![square.clone(), open.clone(), close.clone(), mean.clone()],
                Some(all_text),
            ),
            (
                "earlier save, average price only",
                Box::new(legacy(
                    study("Test", 9, 12)
                        .with_labels(false, false, true)
                        .with_lines(false, false, false),
                )),
                vec![square.clone()],
                Some("Avg: 10.83"),
            ),
            (
                "earlier save, average line only",
                Box::new(legacy(
                    study("Test", 9, 12)
                        .with_labels(true, false, false)
                        .with_lines(false, false, true),
                )),
                vec![square.clone(), mean.clone()],
                Some("Test"),
            ),
        ];
        let data = bars(DAY);
        for (name, mut study, want_zones, want_text) in rows {
            study.calculate(&data);
            assert_eq!(zones(study.as_ref()), want_zones, "{name}");
            let labels = study.labels();
            assert_eq!(labels.first().map(|l| l.text.as_str()), want_text, "{name}");
            if let Some(label) = labels.first() {
                assert_eq!(labels.len(), 1, "{name}");
                // Centred below the box, under the middle of its three bars.
                assert_eq!(
                    (label.bar, label.price, label.placement, label.plot),
                    (2, 8.5, LabelPlacement::Below, 0),
                    "{name}"
                );
            }
        }

        // Daily and longer charts draw nothing and say why, until the chart is intraday again.
        let mut daily = all();
        assert!(daily.table().is_none());
        for timeframe in [
            crate::model::Timeframe::Day1,
            crate::model::Timeframe::Week1,
        ] {
            daily.set_bar_clock(&BarClock::new(timeframe));
            daily.calculate(&data);
            assert!(daily.zones().is_empty() && daily.labels().is_empty());
            let rows = &daily.table().expect("notice").rows;
            assert_eq!(
                *rows,
                [[crate::studies::StudyCell::Text(
                    "Works on intraday intervals only".into()
                )]],
                "{timeframe}"
            );
        }
        daily.set_bar_clock(&BarClock::new(crate::model::Timeframe::Min5));
        assert!(daily.table().is_none());
    }

    /// Session bars tint the full pane height only with their own switch: the outputs hold no
    /// values by default, and 1 on bars 1 to 3 once it is on, with the same box.
    #[test]
    fn session_backgrounds_are_a_switch_of_their_own_off_by_default() {
        let data = bars(DAY);
        let mut sessions = study("Test", 9, 12);
        for (backgrounds, expected) in [
            (false, [None; 5]),
            (true, [None, Some(1.0), Some(1.0), Some(1.0), None]),
        ] {
            if backgrounds {
                sessions
                    .set_input("backgrounds", crate::studies::InputValue::Toggle(true))
                    .unwrap();
            }
            sessions.calculate(&data);
            let values: Vec<_> = (0..5).map(|i| sessions.values().value(0, i)).collect();
            assert_eq!(values, expected, "{backgrounds}");
            assert_eq!(zones(&sessions)[0], (1..4, 13.0, 8.5, 3), "{backgrounds}");
        }
    }

    /// Session bars 1 to 4 across midnight: high 13, low 9 and average 45.6 / 4 = 11.4, which the
    /// average price draws as a line. The two bars after 02:00 are outside it, and the next night's
    /// bar opens another session, averaging its close of 20.
    #[test]
    fn an_overnight_session_is_one_session_across_midnight() {
        let data = bars(&[
            (15, 21, 1.0, 50.0, 1.0, 1.0),
            (15, 22, 10.0, 11.0, 9.0, 10.5),
            (15, 23, 10.5, 12.0, 10.0, 11.5),
            (16, 0, 11.5, 11.8, 10.2, 11.0),
            (16, 1, 11.0, 13.0, 10.8, 12.6),
            (16, 2, 1.0, 50.0, 1.0, 1.0),
            (16, 3, 1.0, 50.0, 1.0, 1.0),
            (16, 22, 20.0, 21.0, 19.0, 20.0),
        ]);
        let mut night = study("Night", 22, 2).with_lines(false, false, false);
        night.calculate(&data);
        assert_eq!(
            zones(&night),
            [
                (1..5, 13.0, 9.0, 3),
                (1..5, 11.4, 11.4, 6),
                (7..8, 21.0, 19.0, 3),
                (7..8, 20.0, 20.0, 6)
            ]
        );
        assert_eq!(night.labels()[0].text, "Night\nRange: 4.00\nAvg: 11.40");
    }

    /// Hiding a session's output in the style tab hides its box and lines with its highlight.
    #[test]
    fn a_hidden_output_hides_its_box_and_lines() {
        let mut study = crate::studies::ConfiguredStudy::new(Box::new(TradingSessions::new()));
        let mut settings = study.settings();
        settings.plots[0].visible = false;
        study.apply_settings(&[], settings).unwrap();
        let visible: Vec<_> = (3..15).map(|line| study.plot_style(line).visible).collect();
        assert_eq!(visible, [[false, true, true]; 4].concat());
    }

    /// Every session's open and close lines are dashed and its average line dotted until their
    /// style inputs choose another pattern, at the widths and in the colour of the session.
    #[test]
    fn session_lines_take_their_style_inputs() {
        use crate::model::LineStyle::{Dashed, Dotted, Solid};
        use crate::studies::InputValue;
        // The box, average, open and close plots of the first two sessions.
        let patterns = |sessions: &TradingSessions| {
            let plots = [[3, 6, 9, 12], [4, 7, 10, 13]];
            plots.map(|plots| plots.map(|line| sessions.plot_style(line).pattern))
        };
        let mut sessions = TradingSessions::new();
        assert_eq!(patterns(&sessions), [[Solid, Dotted, Dashed, Dashed]; 2]);
        for (id, choice, expected) in [
            ("open_line_style", 0, [Solid, Dotted, Solid, Dashed]),
            ("close_line_style", 2, [Solid, Dotted, Solid, Dotted]),
            ("average_line_style", 1, [Solid, Dashed, Solid, Dotted]),
        ] {
            sessions.set_input(id, InputValue::Choice(choice)).unwrap();
            assert_eq!(patterns(&sessions), [expected; 2], "{id}");
        }
        let widths = [3, 6, 9, 12].map(|line| sessions.plot_style(line).width);
        assert_eq!(widths, [0.0, 2.0, 1.0, 1.0]);
        let color = sessions.colors()[0].to_opaque();
        assert_eq!(sessions.plot_style(12).color, color);
    }

    /// Show session average prices draws the average line, so a new study offers no separate
    /// average line switch and shows the line's style while the prices show. A study saved before
    /// keeps its own switch, and the style shows with that switch. The compatibility input is
    /// never shown.
    #[test]
    fn the_average_line_style_shows_with_the_switch_that_draws_the_line() {
        use crate::studies::InputValue::Toggle;
        // (earlier save, average prices, average lines) -> (switch shown, style shown)
        for (legacy, prices, lines, shown) in [
            (false, true, false, (false, true)),
            (false, false, true, (false, false)),
            (true, true, false, (true, false)),
            (true, false, true, (true, true)),
        ] {
            let mut sessions = TradingSessions::new();
            if legacy {
                sessions.set_input("legacy_style", Toggle(true)).unwrap();
            }
            sessions
                .set_input("average_labels", Toggle(prices))
                .unwrap();
            sessions.set_input("average_lines", Toggle(lines)).unwrap();
            let inputs = sessions.inputs();
            let is_shown = |id: &str| {
                let input = inputs.iter().find(|input| input.id == id).unwrap();
                input.is_shown(&inputs)
            };
            let row = format!("{legacy} {prices} {lines}");
            assert_eq!(
                (is_shown("average_lines"), is_shown("average_line_style")),
                shown,
                "{row}"
            );
            assert!(!is_shown("legacy_style"), "{row}");
        }
    }

    /// Hourly bars from 08:00 on the 15th to 10:00 on the 16th, sessions 08:00 to 16:00 and 14:00
    /// to 21:00. The latest second session, bars 6 to 12, overlaps the finished first session,
    /// bars 0 to 7, which a new bar must not start again from bar 6.
    #[test]
    fn a_new_bar_leaves_a_finished_session_that_overlaps_another() {
        let time = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let data: Vec<Bar> = (0..27)
            .map(|hour| {
                let time =
                    Utc.with_ymd_and_hms(2024, 1, 15, 8, 0, 0).unwrap() + TimeDelta::hours(hour);
                Bar::new(time, 1.5, 2.0, 1.0, 1.5, 1.0)
            })
            .collect();
        let mut sessions = study("First", 8, 16)
            .with_labels(true, false, false)
            .with_lines(false, false, false)
            .with_session(1, "Second", time(14), time(21), TimezoneId::utc())
            .with_shown(1, true);
        sessions.calculate(&data[..26]);
        sessions.update(&data, 26);
        assert_eq!(
            zones(&sessions),
            [
                (0..8, 2.0, 1.0, 3),
                (6..13, 2.0, 1.0, 4),
                (24..27, 2.0, 1.0, 3)
            ]
        );
    }

    /// Hourly bars from 00:00 on the 15th to 03:00 on the 16th, a whole-day session and one from
    /// 06:00 to 07:00. The labels keep bar order, as the chart reads them: the first day's, centred
    /// on bar 11, follows the shorter session's at bar 6, and survives an update of the last bar,
    /// which reads the shorter session again.
    #[test]
    fn centred_labels_stay_in_bar_order_through_updates() {
        let time = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let hours: Vec<Row> = (0..28)
            .map(|hour| (15 + hour / 24, hour % 24, 1.0, 1.0, 1.0, 1.0))
            .collect();
        let mut data = bars(&hours);
        let mut sessions = study("Day", 0, 0)
            .with_session(1, "Short", time(6), time(7), TimezoneId::utc())
            .with_shown(1, true);
        let order = |sessions: &TradingSessions| -> Vec<_> {
            let labels = sessions.labels().iter();
            labels.map(|label| (label.bar, label.plot)).collect()
        };
        sessions.calculate(&data);
        assert_eq!(order(&sessions), [(6, 1), (11, 0), (25, 0)]);
        data[27].high = 2.0;
        sessions.update(&data, 27);
        assert_eq!(order(&sessions), [(6, 1), (11, 0), (25, 0)]);
    }

    /// A bar that does not count does not split a session, even when it is the newest when the
    /// next bar arrives, and joins its session once corrected, even after the session's last bar
    /// and before the next session.
    #[test]
    fn a_session_continues_past_a_bar_without_prices() {
        let mut data = bars(DAY);
        let next = data.pop().unwrap();
        let mut sessions = study("Test", 9, 13)
            .with_labels(true, false, false)
            .with_lines(false, false, false);
        data[3] = Bar::whitespace(data[3].time);
        sessions.calculate(&data);
        assert_eq!(zones(&sessions), [(1..3, 13.0, 9.5, 3)]);
        data.push(next);
        sessions.update(&data, 4);
        assert_eq!(zones(&sessions), [(1..5, 13.0, 8.0, 3)]);

        let mut data = bars(&[
            (15, 9, 10.0, 11.0, 9.0, 10.0),
            (15, 10, 10.0, 11.0, 9.0, 10.0),
            (15, 11, 10.0, 11.0, 9.0, 10.0),
            (16, 9, 10.0, 11.0, 9.0, 10.0),
        ]);
        let corrected = Bar::new(data[2].time, 10.0, 20.0, 9.0, 10.0, 1.0);
        for at in [1, 2] {
            data[at] = Bar::whitespace(data[at].time);
        }
        let mut sessions = study("Test", 9, 12)
            .with_labels(true, false, false)
            .with_lines(false, false, false);
        sessions.calculate(&data);
        assert_eq!(
            zones(&sessions),
            [(0..1, 11.0, 9.0, 3), (3..4, 11.0, 9.0, 3)]
        );
        data[2] = corrected;
        sessions.update(&data, 2);
        assert_eq!(
            zones(&sessions),
            [(0..3, 20.0, 9.0, 3), (3..4, 11.0, 9.0, 3)]
        );
    }

    /// An update of the last bar reads that bar, not every bar since the oldest session still
    /// open, so 30 of them on 22 hours of 5-second bars take less than one calculation.
    #[test]
    fn a_last_bar_update_reads_only_that_bar() {
        let start = Utc.with_ymd_and_hms(2024, 1, 15, 0, 0, 0).unwrap();
        let mut data: Vec<Bar> = (0..15_840)
            .map(|i| {
                let close = 100.0 + (i as f64 / 50.0).sin();
                let time = start + TimeDelta::seconds(5 * i);
                Bar::new(time, close, close + 0.5, close - 0.5, close, 1.0)
            })
            .collect();
        let mut sessions = TradingSessions::new();
        let calculation = std::time::Instant::now();
        sessions.calculate(&data);
        let calculation = calculation.elapsed();
        let last = data.len() - 1;
        let updates = std::time::Instant::now();
        for tick in 0..30 {
            data[last].close = 100.0 + tick as f64 / 100.0;
            sessions.update(&data, last);
        }
        assert!(updates.elapsed() < calculation, "{:?}", updates.elapsed());
    }
}
