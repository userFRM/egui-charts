//! Relative Volume at Time
//!
//! Compares the volume traded so far in the current period, by default the trading day, with
//! the average volume traded by the same point of the previous periods. A reading of 2 at
//! 10:30 means twice the usual volume by 10:30, so unusual activity shows early in the day
//! instead of once the day is complete.
//!
//! The anchor can be any interval. Shorter intervals use bars on the chart's clock; longer
//! intervals group trading days into calendar blocks (custom blocks start from 1970-01-01).
//! When the anchor is not above the chart interval, each bar is its own period, compared with
//! the previous `n` bars.
//!
//! # Calculation
//! For a bar at offset `d` into its period, with `n` the length:
//!
//! - current = the volume from the start of the period through the bar (Cumulative mode,
//!   the default), or the bar's own volume (Regular mode)
//! - past_k = the same quantity at the last bar of the k-th previous period whose offset is
//!   at most `d`, or 0 when that period has no bar by then
//! - RVOL = current / ((past_1 + ... + past_n) / n)
//!
//! The offset of a bar is the time elapsed since the open of its trading day, plus one day for
//! each calendar day from the first day of the period (the Monday of a week, the 1st of a
//! month) to that trading day, so a week's Tuesday 10:30 lines up with every other Tuesday
//! 10:30. Trading days follow the instrument's time zone and session, as for the VWAP. Bars of
//! a day or longer are dated by their UTC date and have no intraday part, so with the day
//! anchor every daily bar is a period of its own and the study compares each bar's volume with
//! the average of the previous `n` bars. There is no value before `n` previous periods, or when
//! their average is zero.
//!
//! With Adjust Unconfirmed, on by default, the open last bar's volume is scaled to a whole bar by
//! the share of its interval elapsed, so the latest reading compares like with like while the bar
//! forms. Closed bars and charts without a known time interval are not scaled.
//!
//! # Example
//! ```
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Indicator, RelativeVolumeAtTime};
//!
//! // Two hourly bars a day; the third day trades twice the volume of the first two.
//! let bars: Vec<Bar> = [(0, 100.0), (1, 300.0), (24, 100.0), (25, 300.0), (48, 200.0), (49, 600.0)]
//!     .into_iter()
//!     .map(|(h, v)| Bar::new(Utc.timestamp_opt(h * 3_600, 0).unwrap(), 1.0, 1.0, 1.0, 1.0, v))
//!     .collect();
//! let mut study = RelativeVolumeAtTime::new(2);
//! study.calculate(&bars);
//! assert_eq!(study.values().value(0, 3), None);
//! assert_eq!(study.values().value(0, 4), Some(2.0));
//! assert_eq!(study.values().value(0, 5), Some(2.0));
//! ```

use crate::model::{
    Bar, BarClock, ExchangeSessionProvider, Instrument, Session, Timeframe, TimezoneId,
};
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use chrono::{Datelike, NaiveDate};
use egui::Color32;

const DAY_MS: i64 = 86_400_000;

/// The period at whose start [`RelativeVolumeAtTime`] restarts its comparison.
/// A shorthand for [`RelativeVolumeAtTime::with_anchor_interval`] with 1D, 1W or 1M.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RelativeVolumeAnchor {
    /// Each trading day.
    #[default]
    Day,
    /// Each ISO week, Monday to Sunday, of trading days.
    Week,
    /// Each calendar month of trading days.
    Month,
}

/// The volume compared by [`RelativeVolumeAtTime`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RelativeVolumeMode {
    /// Volume accumulated since the start of the period.
    #[default]
    Cumulative,
    /// The volume of the bar alone.
    Regular,
}

impl RelativeVolumeMode {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Cumulative => "Cumulative",
            Self::Regular => "Regular",
        }
    }
}

/// Volume relative to its average at the same point of the previous periods, as columns
/// around a level at 1.
///
/// A bar with a non-finite volume has no value and adds nothing. The chart supplies the
/// instrument's time zone and session through [`Indicator::set_instrument`] and its interval
/// and clock for intraday anchors through [`Indicator::set_bar_clock`]. Without them trading
/// days are UTC days, and direct
/// callers on daily bars stamped away from UTC midnight pass a daily clock. While no loaded bar
/// has volume, the pane shows a notice that the symbol's data has no volume.
#[derive(Clone, Debug)]
pub struct RelativeVolumeAtTime {
    length: usize,
    anchor: Option<Timeframe>,
    mode: RelativeVolumeMode,
    adjust_unconfirmed: bool,
    /// Whether the last computed bar was scaled as an open bar.
    adjusted: bool,
    /// Shown while no loaded bar has volume.
    volume: super::lower_interval::NoVolume,
    instrument: Option<(TimezoneId, Option<Session>)>,
    clock: Option<BarClock>,
    values: IndicatorValues,
    stepper: Stepper<State>,
    periods: std::collections::VecDeque<Vec<(i64, f64)>>,
    undo: Undo,
    colors: [Color32; 2],
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    source: usize,
    key: Option<i64>,
    cumulative: f64,
    calendar_date: Option<NaiveDate>,
    opens: Vec<(chrono::DateTime<chrono::Utc>, NaiveDate)>,
}

#[derive(Clone, Debug, Default)]
struct Undo {
    appended: bool,
    new_period: bool,
    expired: Option<Vec<(i64, f64)>>,
}

impl RelativeVolumeAtTime {
    /// Cumulative daily relative volume over `length` previous days (zero becomes one).
    pub fn new(length: usize) -> Self {
        Self {
            length: length.max(1),
            anchor: Some(Timeframe::Day1),
            mode: RelativeVolumeMode::Cumulative,
            adjust_unconfirmed: true,
            adjusted: false,
            volume: Default::default(),
            instrument: None,
            clock: None,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            periods: std::collections::VecDeque::new(),
            undo: Undo::default(),
            colors: [
                palette::GREEN.gamma_multiply_u8(77),
                palette::DOWN.gamma_multiply_u8(77),
            ],
            visible: true,
        }
    }

    /// Restarts at each selected period.
    pub fn with_anchor(mut self, anchor: RelativeVolumeAnchor) -> Self {
        self.anchor = Some(match anchor {
            RelativeVolumeAnchor::Day => Timeframe::Day1,
            RelativeVolumeAnchor::Week => Timeframe::Week1,
            RelativeVolumeAnchor::Month => Timeframe::Month1,
        });
        self
    }

    /// Restarts at each bar of `interval`, or at every bar with `None`, as the Chart interval
    /// choice does. An interval that is not above the chart's, or that counts trades, also
    /// makes every bar a period of its own.
    pub fn with_anchor_interval(mut self, interval: Option<Timeframe>) -> Self {
        self.anchor = interval;
        self
    }

    /// Compares cumulative or single-bar volume.
    pub fn with_mode(mut self, mode: RelativeVolumeMode) -> Self {
        self.mode = mode;
        self
    }

    /// Scales the volume of the open last bar to a whole bar by the share of its interval
    /// elapsed, as of the system clock, in both calculation modes; on by default. A closed bar,
    /// and every bar without a known chart interval, counts its volume as traded.
    pub fn with_adjust_unconfirmed(mut self, adjust: bool) -> Self {
        self.adjust_unconfirmed = adjust;
        self
    }
}

impl Default for RelativeVolumeAtTime {
    fn default() -> Self {
        Self::new(10)
    }
}

impl Indicator for RelativeVolumeAtTime {
    crate::studies::inputs::study_inputs!(self;
        anchor: timeframe("Anchor Timeframe"),
        length: length("Length", 1, usize::MAX),
        mode: choice("Calculation mode", [RelativeVolumeMode::Cumulative, RelativeVolumeMode::Regular]),
        adjust_unconfirmed: toggle("Adjust Unconfirmed")
    ; {});

    fn name(&self) -> &str {
        "Relative Volume at Time"
    }

    fn desc(&self) -> &str {
        "Relative Volume at Time - Volume against its average at the same time of past periods"
    }

    fn plot_style(&self, _line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors[0],
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Columns,
            visible: true,
        }
    }

    fn draws_only_plots(&self) -> bool {
        true
    }

    fn plot_variants(&self, _line: usize) -> Vec<crate::studies::PlotVariant> {
        vec![crate::studies::PlotVariant::new(
            "At or below 1",
            self.colors[1],
        )]
    }

    fn plot_variant(&self, _line: usize, bar: usize) -> Option<usize> {
        (self.values.value(0, bar)? <= 1.0).then_some(0)
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        self.values.value(0, bar)?;
        Some(self.colors[usize::from(self.plot_variant(line, bar).is_some())])
    }

    fn plot_baseline(&self, _line: usize) -> f64 {
        1.0
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn table(&self) -> Option<&crate::studies::StudyTable> {
        self.volume.notice()
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![(1.0, palette::GRAY.gamma_multiply_u8(128), "Equality")],
            ..Default::default()
        }
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.volume.update("Relative Volume at Time", data, from);
        let len = self.values.len();
        if len > 0 && from == len && data.len() == len {
            return;
        }
        // A bar scaled while open is read again once it is not the last.
        let from = if self.adjusted && len > 0 && from >= len {
            len - 1
        } else {
            from
        };
        self.adjusted = false;
        let start = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        if start == 0 {
            self.periods.clear();
        } else if start < len {
            if self.undo.appended {
                self.periods.back_mut().unwrap().pop();
            }
            if self.undo.new_period {
                self.periods.pop_back();
            }
            if let Some(expired) = self.undo.expired.take() {
                self.periods.push_front(expired);
            }
        }
        self.undo = Undo::default();
        let chart = self.clock.as_ref().and_then(BarClock::timeframe);
        let daily = chart.is_some_and(|tf| tf.duration_ms() >= DAY_MS);
        let anchor = self.anchor.filter(|anchor| {
            anchor.duration_ms() > 0
                && chart.is_none_or(|chart| anchor.duration_ms() > chart.duration_ms())
        });
        // Trading-date offsets apply only to anchors made of whole days.
        let calendar = anchor.is_some_and(|anchor| {
            anchor.duration_ms() >= DAY_MS && anchor.duration_ms() % DAY_MS == 0
        });
        let clock = anchor.map(|anchor| {
            if calendar {
                BarClock::new(anchor)
            } else {
                self.clock
                    .clone()
                    .unwrap_or_else(|| BarClock::new(anchor))
                    .for_timeframe(anchor)
            }
        });
        // shortcut: the bar length is the interval's, so a session's shortened last bar is
        // scaled as a whole one; take the clock's bar close if such sessions show it.
        let length_ms = chart.map_or(0, |chart| chart.duration_ms());
        let now = chrono::Utc::now();
        let provider = (calendar && !daily).then(|| {
            let (zone, session) = self
                .instrument
                .clone()
                .unwrap_or_else(|| (TimezoneId::utc(), None));
            ExchangeSessionProvider::new(zone, session)
        });
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let source = state.source;
                state.source += 1;
                if !bar.volume.is_finite() {
                    return IndicatorValue::None;
                }
                let (period, offset) = if calendar {
                    if !daily && state.calendar_date != Some(bar.time.date_naive()) {
                        state.opens = provider.as_ref().unwrap().opens([bar.time]);
                        state.calendar_date = Some(bar.time.date_naive());
                    }
                    let (open, day) = if daily {
                        (bar.time, bar.time.date_naive())
                    } else {
                        match state.opens.partition_point(|(open, _)| *open <= bar.time) {
                            0 => (bar.time, bar.time.date_naive()),
                            n => state.opens[n - 1],
                        }
                    };
                    let start = clock
                        .as_ref()
                        .unwrap()
                        .bar_open(day.and_hms_opt(0, 0, 0).unwrap().and_utc())
                        .date_naive();
                    (
                        i64::from(start.num_days_from_ce()),
                        (day - start).num_days() * DAY_MS + (bar.time - open).num_milliseconds(),
                    )
                } else if let Some(clock) = &clock {
                    let open = clock.bar_open(bar.time);
                    (
                        open.timestamp_millis(),
                        (bar.time - open).num_milliseconds(),
                    )
                } else {
                    (source as i64, 0)
                };
                let last = source + 1 == data.len();
                if state.key != Some(period) {
                    state.key = Some(period);
                    state.cumulative = 0.0;
                    self.periods.push_back(Vec::new());
                    let expired = if self.periods.len() > self.length.saturating_add(1) {
                        self.periods.pop_front()
                    } else {
                        None
                    };
                    if last {
                        self.undo.new_period = true;
                        self.undo.expired = expired;
                    }
                }
                state.cumulative += bar.volume;
                let stored = match self.mode {
                    RelativeVolumeMode::Cumulative => state.cumulative,
                    RelativeVolumeMode::Regular => bar.volume,
                };
                // Past periods keep the volume traded; only the open bar's reading is scaled.
                let elapsed = (now - bar.time).num_milliseconds();
                let current =
                    if self.adjust_unconfirmed && last && 0 < elapsed && elapsed < length_ms {
                        self.adjusted = true;
                        stored + bar.volume * (length_ms as f64 / elapsed as f64 - 1.0)
                    } else {
                        stored
                    };
                self.periods.back_mut().unwrap().push((offset, stored));
                if last {
                    self.undo.appended = true;
                }
                if self.periods.len() <= self.length {
                    return IndicatorValue::None;
                }
                let total: f64 = self
                    .periods
                    .iter()
                    .take(self.length)
                    .map(|past| match past.partition_point(|&(o, _)| o <= offset) {
                        0 => 0.0,
                        n => past[n - 1].1,
                    })
                    .sum();
                let average = total / self.length as f64;
                if average != 0.0 {
                    IndicatorValue::Single(current / average)
                } else {
                    IndicatorValue::None
                }
            });
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        let next = instrument.map(|instrument| {
            (
                instrument.time_zone.clone().unwrap_or_else(TimezoneId::utc),
                instrument.session.clone(),
            )
        });
        let changed = next != self.instrument;
        self.instrument = next;
        changed
    }

    fn set_bar_clock(&mut self, clock: &BarClock) -> bool {
        let changed = self.clock.as_ref() != Some(clock);
        self.clock = Some(clock.clone());
        changed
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

    fn is_overlay(&self) -> bool {
        false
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
        vec![format!("RVOL({})", self.length)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{InputValue, StudyCell};
    use chrono::{Duration, TimeZone, Utc};

    /// While no loaded bar has volume the pane says so, and one bar with volume removes the
    /// notice.
    #[test]
    fn history_without_volume_shows_a_notice() {
        let bar = |hour: i64, volume: f64| {
            Bar::new(
                Utc.timestamp_opt(hour * 3_600, 0).unwrap(),
                1.0,
                1.0,
                1.0,
                1.0,
                volume,
            )
        };
        let mut data: Vec<Bar> = (0..80).map(|hour| bar(hour, 0.0)).collect();
        let mut study = RelativeVolumeAtTime::default();
        study.calculate(&data);
        let table = study.table().unwrap();
        assert_eq!(table.title, "Relative Volume at Time");
        assert_eq!(
            table.rows,
            [vec![StudyCell::Text(
                "This symbol's data has no volume".into()
            )]]
        );
        assert!((0..80).all(|i| study.values().value(0, i).is_none()));
        data.push(bar(80, 100.0));
        study.update(&data, 80);
        assert_eq!(study.table(), None);
    }

    /// With Adjust Unconfirmed the open last bar's volume is scaled to a whole bar by the share
    /// of its hour elapsed, in both modes: 50 traded in the first half of the hour reads as 100,
    /// level with the previous bar. Once a later bar arrives it reads as traded again.
    #[test]
    fn adjust_unconfirmed_scales_only_the_open_bar() {
        let now = Utc::now();
        let bar = |ago: i64, volume: f64| {
            Bar::new(now - Duration::minutes(ago), 1.0, 1.0, 1.0, 1.0, volume)
        };
        let mut bars = vec![bar(90, 100.0), bar(30, 50.0)];
        for mode in [RelativeVolumeMode::Cumulative, RelativeVolumeMode::Regular] {
            for (adjust, expected) in [(true, 1.0), (false, 0.5)] {
                let mut study = RelativeVolumeAtTime::new(1)
                    .with_anchor_interval(None)
                    .with_mode(mode)
                    .with_adjust_unconfirmed(adjust);
                study.set_bar_clock(&BarClock::new(Timeframe::Hour1));
                study.calculate(&bars);
                let value = study.values().value(0, 1).unwrap();
                assert!(
                    (value - expected).abs() < 0.01,
                    "{mode:?} {adjust}: {value}"
                );
            }
        }
        let mut study = RelativeVolumeAtTime::new(1).with_anchor_interval(None);
        study.set_bar_clock(&BarClock::new(Timeframe::Hour1));
        study.calculate(&bars);
        bars.push(bar(1, 1.0));
        study.update(&bars, 2);
        assert_eq!(study.values().value(0, 1), Some(0.5));
        let inputs = study.inputs();
        let input = |id: &str| inputs.iter().find(|input| input.id == id).unwrap();
        assert_eq!(input("anchor").label, "Anchor Timeframe");
        assert_eq!(input("adjust_unconfirmed").label, "Adjust Unconfirmed");
        assert_eq!(
            input("adjust_unconfirmed").default,
            InputValue::Toggle(true)
        );
    }
}
