//! Intraday Pivot Points.
//!
//! The pivots of three source periods drawn together: Period One, Two and Three, 60, 240 and 480
//! minutes by default (each 1 to 1440). Each period's line is its pivot P = (high + low + close) / 3
//! of the period before it, drawn across the bars of the period it applies to; the current
//! period's line runs on to that period's end, in steps of the chart interval. Each set keeps
//! its latest `Look Back` periods (5 by default, 1 to 30), the current one included, in blue,
//! teal and red at 2 px. Periods are counted within trading sessions: the chart supplies the
//! instrument's time zone and session through [`Indicator::set_instrument`] (UTC days until
//! then). The first bar of a session opens its first period; period `k` holds the bars from
//! `k * period` to the next multiple after that bar's time, so a period never crosses a session
//! and ends at its close at the latest. The first period of a session takes its pivot from the
//! last period of the session before. A period shorter than the chart interval
//! ([`Indicator::set_timeframe`]) draws nothing, nor do intervals of a day or longer. The lines
//! are drawings: no legend values, price scale tags or labels.
//!
//! Studies saved before the three periods were drawn together, and [`IntradayPivotPoints::new`],
//! draw the eleven levels of one source period instead: pivot levels for each block of a session
//! from the block before it in the same session, with the formulas of the chosen
//! [`PivotMethod`], counted as above. The first block of a session has none, and bars a day or
//! longer, which each open a session, never have any.
//!
//! # Output
//!
//! The default draws three lines, one per period, as zones of zero height. The single-period
//! form has eleven lines, `[P, R1, S1, R2, S2, R3, S3, R4, S4, R5, S5]`, constant within a block.
//! A line is not drawn across the change from one block to the next. Each block labels each of its
//! levels, whatever the level of the block before or after, with its name, its price in
//! parentheses, or both, beside the left or right end of the level and centred on it. Overlay
//! indicator.
//!
//! # Example
//!
//! ```rust
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Indicator, IntradayPivotPoints};
//!
//! // Half-hourly bars: the second hour takes its levels from the first.
//! let bars: Vec<Bar> = [(10.0, 8.0, 9.0), (12.0, 9.0, 11.0), (11.0, 7.0, 8.0)]
//!     .into_iter()
//!     .enumerate()
//!     .map(|(i, (high, low, close))| {
//!         let time = Utc.with_ymd_and_hms(2026, 3, 2, 9, 0, 0).unwrap() + chrono::Duration::minutes(30 * i as i64);
//!         Bar::new(time, close, high, low, close, 1.0)
//!     })
//!     .collect();
//! let mut pivots = IntradayPivotPoints::new(60);
//! pivots.calculate(&bars);
//! assert_eq!(pivots.values().value(0, 1), None);
//! // P = (12 + 8 + 11) / 3 from the high, low and close of the first hour.
//! assert!((pivots.values().value(0, 2).unwrap() - 31.0 / 3.0).abs() < 1e-12);
//!
//! // Three periods together: only the 60-minute one has a completed period yet.
//! let mut periods = IntradayPivotPoints::periods([60, 120, 240]);
//! periods.calculate(&bars);
//! assert_eq!(periods.zones().len(), 1);
//! assert_eq!(periods.zones()[0].top, 31.0 / 3.0);
//! ```

use super::anchor_period::ExchangeDays;
use super::pivot_points::{
    LevelLabels, PivotLabelSide, PivotMethod, PivotPoints, refresh_level_labels,
};
use crate::model::{Bar, Instrument, Timeframe};
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorLineStyle, IndicatorValue, IndicatorValues, StudyLabel, StudyZone,
};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use egui::Color32;
use std::collections::VecDeque;

/// Intraday Pivot Points: the pivots of three source periods drawn together, or the levels of
/// one period for each block of a trading session from the block before it.
#[derive(Clone, Debug)]
pub struct IntradayPivotPoints {
    method: PivotMethod,
    minutes: usize,
    days: ExchangeDays,
    values: IndicatorValues,
    stepper: Stepper<State>,
    /// One per line: P, then R1, S1 through R5, S5.
    colors: Vec<Color32>,
    visible: bool,
    show_labels: bool,
    show_prices: bool,
    label_side: PivotLabelSide,
    /// The instrument's decimals and those of the study's presentation settings.
    precision: Option<usize>,
    label_precision: Option<usize>,
    labels: Vec<StudyLabel>,
    /// Draws the eleven levels of one source period, as studies saved before the three periods
    /// were drawn together do.
    single_period: bool,
    /// Source periods of the three pivot sets, in minutes (1 to 1440).
    period_one: usize,
    period_two: usize,
    period_three: usize,
    /// Latest periods with a pivot drawn for each set (1 to 30).
    look_back: usize,
    /// The chart interval: sets shorter than it draw nothing, and it spaces the current period's
    /// line past the last bar.
    interval: Timeframe,
    /// One per set.
    set_colors: [Color32; 3],
    /// The three-period form's lines, rebuilt after every update.
    zones: Vec<StudyZone>,
}

#[derive(Clone, Debug)]
struct State {
    session: Option<NaiveDate>,
    origin: DateTime<Utc>,
    block: i64,
    current: Option<Bar>,
    levels: [f64; 11],
    /// First bar of each block of the single-period form so far, in bar order.
    starts: Vec<usize>,
    /// Bars stepped so far, the index of the bar being stepped.
    index: usize,
    sets: [Set; 3],
}

impl Default for State {
    fn default() -> Self {
        Self {
            session: None,
            origin: DateTime::UNIX_EPOCH,
            block: 0,
            current: None,
            levels: [f64::NAN; 11],
            starts: Vec::new(),
            index: 0,
            sets: Default::default(),
        }
    }
}

/// One period's pivots in the three-period form.
#[derive(Clone, Debug, Default)]
struct Set {
    /// Trading day, first bar time and regular close of the current session.
    session: Option<NaiveDate>,
    origin: DateTime<Utc>,
    close: Option<DateTime<Utc>>,
    block: i64,
    /// Running high, low and close of the current block.
    current: Option<(f64, f64, f64)>,
    /// When the current block ends: its length after its start, cut at the session close.
    end: DateTime<Utc>,
    /// The latest pivots: first bar, first bar after the block (None while it forms), price.
    levels: VecDeque<(usize, Option<usize>, f64)>,
}

impl Set {
    /// Takes `bar`, the `index`th, of trading day `day` into blocks of `period` milliseconds.
    fn step(
        &mut self,
        bar: &Bar,
        index: usize,
        day: NaiveDate,
        period: i64,
        look_back: usize,
        days: &ExchangeDays,
    ) {
        if self.session != Some(day) {
            self.session = Some(day);
            self.origin = bar.time;
            self.close = day
                .succ_opt()
                .and_then(|next| days.close_before(next, false));
            self.block = 0;
        } else {
            let block = (bar.time - self.origin)
                .num_milliseconds()
                .div_euclid(period);
            if block == self.block {
                if let Some((high, low, close)) = &mut self.current {
                    *high = high.max(bar.high);
                    *low = low.min(bar.low);
                    *close = bar.close;
                }
                return;
            }
            self.block = block;
        }
        // A new block takes the pivot of the block before it, in this session or the last one.
        if let Some((_, end, _)) = self.levels.back_mut() {
            end.get_or_insert(index);
        }
        let pivot = self
            .current
            .map(|(high, low, close)| (high + low + close) / 3.0);
        if let Some(pivot) = pivot.filter(|pivot| pivot.is_finite()) {
            self.levels.push_back((index, None, pivot));
            while self.levels.len() > look_back {
                self.levels.pop_front();
            }
        }
        self.current = Some((bar.high, bar.low, bar.close));
        let end = TimeDelta::try_milliseconds(self.block.saturating_add(1).saturating_mul(period))
            .and_then(|length| self.origin.checked_add_signed(length))
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        self.end = self.close.map_or(end, |close| close.min(end));
    }
}

impl IntradayPivotPoints {
    /// The single-period form: Traditional pivots and their ten support and resistance levels
    /// from blocks of `minutes` (1 to 1440; 0 becomes 1). Studies saved before the three periods
    /// were drawn together restore as this form.
    pub fn new(minutes: usize) -> Self {
        Self {
            method: PivotMethod::Traditional,
            minutes: minutes.clamp(1, 1440),
            days: ExchangeDays::default(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: PivotPoints::new().colors(),
            visible: true,
            show_labels: true,
            show_prices: false,
            label_side: PivotLabelSide::Left,
            precision: None,
            label_precision: None,
            labels: Vec::new(),
            single_period: true,
            period_one: 60,
            period_two: 240,
            period_three: 480,
            look_back: 5,
            interval: Timeframe::Min1,
            set_colors: [palette::BLUE, palette::DEEP_TEAL, palette::BRIGHT_RED],
            zones: Vec::new(),
        }
    }

    /// Pivots of three source periods of `minutes` each (1 to 1440; 0 becomes 1) drawn together,
    /// each for its latest five periods.
    pub fn periods(minutes: [usize; 3]) -> Self {
        let [one, two, three] = minutes.map(|minutes| minutes.clamp(1, 1440));
        Self {
            single_period: false,
            period_one: one,
            period_two: two,
            period_three: three,
            ..Self::new(60)
        }
    }

    /// How many of the latest periods of each set are drawn in the three-period form (1 to 30;
    /// 0 becomes 1). Five by default.
    pub fn with_look_back(mut self, periods: usize) -> Self {
        self.look_back = periods.clamp(1, 30);
        self
    }

    /// The level formulas. Applies to the single-period form.
    pub fn with_method(mut self, method: PivotMethod) -> Self {
        self.method = method;
        self
    }

    /// Whether each level is labelled with its name (P, R1, S1 and so on) and with its price.
    /// Names only by default. Applies to the single-period form.
    pub fn with_labels(mut self, names: bool, prices: bool) -> Self {
        self.show_labels = names;
        self.show_prices = prices;
        self
    }

    /// The end of each level its label sits at; the left end by default. Applies to the
    /// single-period form.
    pub fn with_label_side(mut self, side: PivotLabelSide) -> Self {
        self.label_side = side;
        self
    }
}

/// Construct with the conventional default parameters: Period One, Two and Three of 60, 240 and
/// 480 minutes, five periods back.
impl Default for IntradayPivotPoints {
    fn default() -> Self {
        Self::periods([60, 240, 480])
    }
}

impl Indicator for IntradayPivotPoints {
    crate::studies::inputs::study_inputs!(self;
        look_back: length("Look Back", 1, 30) if single_period in [0],
        period_one: length("Period One", 1, 1440) if single_period in [0],
        period_two: length("Period Two", 1, 1440) if single_period in [0],
        period_three: length("Period Three", 1, 1440) if single_period in [0],
        method: choice("Type", [PivotMethod::Traditional, PivotMethod::Fibonacci, PivotMethod::Woodie, PivotMethod::Classic, PivotMethod::DM, PivotMethod::Camarilla]) if single_period in [1],
        minutes: length("Source period (minutes)", 1, 1440) if single_period in [1],
        show_labels: toggle("Show Labels") if single_period in [1],
        show_prices: toggle("Show Prices") if single_period in [1],
        label_side: choice("Labels Position", [PivotLabelSide::Left, PivotLabelSide::Right]) if single_period in [1],
        single_period: toggle("Single period") if single_period in Vec::new()
    ; {});

    fn name(&self) -> &str {
        "Intraday Pivot Points"
    }

    fn desc(&self) -> &str {
        if self.single_period {
            "Intraday Pivot Points - Support and resistance levels from the previous block of the session"
        } else {
            "Intraday Pivot Points - Pivots of three intraday periods, each from the period before"
        }
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let method = self.method;
        let block_ms = self.minutes as i64 * 60_000;
        let needs_open = matches!(method, PivotMethod::Woodie | PivotMethod::DM);
        let (single, look_back) = (self.single_period, self.look_back);
        let step = self.interval.duration_ms();
        // Sets of a period shorter than the interval, or on intervals of a day or longer, are off.
        let periods = [self.period_one, self.period_two, self.period_three].map(|minutes| {
            let period = minutes as i64 * 60_000;
            (step < Timeframe::Day1.duration_ms() && step <= period).then_some(period)
        });
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                let index = state.index;
                state.index += 1;
                if !single {
                    if bar.high.is_finite() && bar.low.is_finite() && bar.close.is_finite() {
                        let day = self.days.day(bar, false);
                        for (set, period) in state.sets.iter_mut().zip(periods) {
                            if let Some(period) = period {
                                set.step(bar, index, day, period, look_back, &self.days);
                            }
                        }
                    }
                    return IndicatorValue::None;
                }
                if !(bar.high.is_finite()
                    && bar.low.is_finite()
                    && bar.close.is_finite()
                    && (!needs_open || bar.open.is_finite()))
                {
                    return IndicatorValue::None;
                }
                let day = self.days.day(bar, false);
                let block = (bar.time - state.origin)
                    .num_milliseconds()
                    .div_euclid(block_ms);
                match &mut state.current {
                    Some(current) if state.session == Some(day) => {
                        if block != state.block {
                            state.levels = PivotPoints::levels(method, current, bar.open);
                            state.block = block;
                            *current = bar.clone();
                            state.starts.push(index);
                        } else {
                            current.high = current.high.max(bar.high);
                            current.low = current.low.min(bar.low);
                            current.close = bar.close;
                        }
                    }
                    _ => {
                        state.session = Some(day);
                        state.origin = bar.time;
                        state.block = 0;
                        state.current = Some(bar.clone());
                        state.levels = [f64::NAN; 11];
                        state.starts.push(index);
                    }
                }
                IndicatorValue::Multiple(state.levels.to_vec())
            });
        self.zones.clear();
        if !single {
            self.labels.clear();
            let Some(last_bar) = data.last() else {
                return;
            };
            let last = data.len() - 1;
            for (plot, (set, period)) in self.stepper.state().sets.iter().zip(periods).enumerate() {
                // The current block's line runs to its end in steps of the interval, at least one.
                let ahead = (set.end - last_bar.time)
                    .num_milliseconds()
                    .min(period.unwrap_or(0));
                let slots = if step > 0 && ahead > 0 {
                    (ahead - 1) / step + 1
                } else {
                    1
                };
                self.zones
                    .extend(set.levels.iter().map(|&(start, end, price)| StudyZone {
                        bars: start..end.unwrap_or(last + slots as usize),
                        top: price,
                        bottom: price,
                        plot,
                    }));
            }
            return;
        }
        let options = LevelLabels {
            names: self.show_labels,
            prices: self.show_prices,
            side: self.label_side,
            precision: self.label_precision.or(self.precision),
        };
        let starts = &self.stepper.state().starts;
        refresh_level_labels(&mut self.labels, &self.values, from, options, |bar| {
            starts.binary_search(&bar).is_ok()
        });
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn set_timeframe(&mut self, timeframe: Timeframe) {
        if self.interval != timeframe {
            self.interval = timeframe;
            // Pivots found so far may belong to periods the new interval leaves out.
            self.stepper = Stepper::default();
        }
    }

    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        let precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        let changed = precision != self.precision;
        self.precision = precision;
        self.days.set(instrument) | changed
    }

    fn labels(&self) -> &[StudyLabel] {
        &self.labels
    }

    fn set_label_precision(&mut self, precision: Option<usize>) {
        self.label_precision = precision;
    }

    fn zones(&self) -> &[StudyZone] {
        &self.zones
    }

    fn zones_cover_whole_bars(&self) -> bool {
        true
    }

    /// Transparent on the first bar of a block, so the change of level is not drawn.
    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        let previous = self.values.value(line, bar.checked_sub(1)?)?;
        (Some(previous) != self.values.value(line, bar)).then_some(Color32::TRANSPARENT)
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        if self.single_period {
            self.colors.clone()
        } else {
            self.set_colors.to_vec()
        }
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors().get(line).copied().unwrap_or(Color32::WHITE),
            width: self.line_style(line).width,
            pattern: crate::model::LineStyle::Solid,
            // A level's change at a new block is not drawn, so the line breaks at a gap rather
            // than join two levels. The three periods' lines are zones.
            plot_type: if self.single_period {
                crate::studies::PlotType::LineWithBreaks
            } else {
                crate::studies::PlotType::Line
            },
            visible: true,
        }
    }

    fn line_style(&self, _line: usize) -> IndicatorLineStyle {
        let mut style = IndicatorLineStyle::default();
        if !self.single_period {
            style.width = 2.0;
        }
        style
    }

    /// Sets the colors line by line; lines without a color keep theirs.
    fn set_colors(&mut self, colors: Vec<Color32>) {
        let lines = if self.single_period {
            &mut self.colors[..]
        } else {
            &mut self.set_colors[..]
        };
        for (line, color) in lines.iter_mut().zip(colors) {
            *line = color;
        }
    }

    fn is_overlay(&self) -> bool {
        true
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    // Its labels sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        let names: &[&str] = if self.single_period {
            &[
                "P", "R1", "S1", "R2", "S2", "R3", "S3", "R4", "S4", "R5", "S5",
            ]
        } else {
            &["Period One", "Period Two", "Period Three"]
        };
        names.iter().map(|name| name.to_string()).collect()
    }

    // The three periods' lines only style zones and hold no values.
    fn legend_lines(&self) -> Vec<usize> {
        if self.single_period {
            (0..self.line_count()).collect()
        } else {
            Vec::new()
        }
    }

    fn plot_tagged(&self, _line: usize) -> bool {
        false
    }

    fn plot_holds_values(&self, _line: usize) -> bool {
        self.single_period
    }

    fn alert_outputs(&self) -> Vec<(usize, String)> {
        if self.single_period {
            self.line_names().into_iter().enumerate().collect()
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Half-hourly bars of two sessions, with 60-minute blocks from the first bar of each.
    /// Block 0 of the first session has high 12, low 8 and close 11, so block 1 has P = 31/3,
    /// R1 = 2P - L = 38/3, S1 = 2P - H = 26/3, R2 = P + (H - L) = 43/3 and S2 = 19/3; block 2 takes
    /// block 1 (high 13, low 7, close 12), P = 32/3 and R1 = 2P - L = 43/3. The next session starts
    /// afresh, with no levels in its first block.
    #[test]
    fn levels_come_from_the_previous_block_of_the_session() {
        let start = Utc.with_ymd_and_hms(2026, 3, 2, 9, 0, 0).unwrap();
        let next_day = Utc.with_ymd_and_hms(2026, 3, 3, 9, 0, 0).unwrap();
        let data: Vec<Bar> = [
            (start, 10.0, 8.0, 9.0),
            (start + chrono::Duration::minutes(30), 12.0, 9.0, 11.0),
            (start + chrono::Duration::minutes(60), 11.0, 7.0, 8.0),
            (start + chrono::Duration::minutes(90), 13.0, 9.0, 12.0),
            (start + chrono::Duration::minutes(120), 9.0, 8.0, 8.5),
            (next_day, 9.0, 8.0, 8.5),
            (next_day + chrono::Duration::minutes(30), 9.5, 8.0, 9.0),
            (next_day + chrono::Duration::minutes(60), 9.5, 8.0, 9.0),
        ]
        .into_iter()
        .map(|(time, high, low, close)| Bar::new(time, close, high, low, close, 1.0))
        .collect();
        let mut pivots = IntradayPivotPoints::new(60);
        pivots.calculate(&data);
        let level = |line, bar| pivots.values().value(line, bar);
        for bar in [0, 1, 5, 6] {
            assert_eq!(level(0, bar), None, "bar {bar}");
        }
        for (line, want) in [31.0 / 3.0, 38.0 / 3.0, 26.0 / 3.0, 43.0 / 3.0, 19.0 / 3.0]
            .into_iter()
            .enumerate()
        {
            for bar in [2, 3] {
                assert!(
                    (level(line, bar).unwrap() - want).abs() < 1e-12,
                    "line {line} bar {bar}"
                );
            }
        }
        assert!((level(0, 4).unwrap() - 32.0 / 3.0).abs() < 1e-12);
        assert!((level(1, 4).unwrap() - 43.0 / 3.0).abs() < 1e-12);
        // The second session's second block uses its first block, 9.5, 8 and 9: P = 8.8333.
        assert!((level(0, 7).unwrap() - (9.5 + 8.0 + 9.0) / 3.0).abs() < 1e-12);
    }

    /// A new study draws the latest five pivots of 60, 240 and 480 minutes as 2 px blue, teal
    /// and red lines that show no legend values, scale tags or alerts.
    #[test]
    fn default_draws_three_periods_without_legend_values() {
        use crate::studies::{InputKind, InputValue};
        let pivots = IntradayPivotPoints::default();
        let inputs = pivots.inputs();
        let shown: Vec<_> = (inputs.iter())
            .filter(|input| input.is_shown(&inputs))
            .map(|input| {
                let range = match input.kind {
                    InputKind::Length(min, max) => Some((min, max)),
                    _ => None,
                };
                (input.id.clone(), input.value.clone(), range)
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("look_back", 5, 30),
                ("period_one", 60, 1440),
                ("period_two", 240, 1440),
                ("period_three", 480, 1440),
            ]
            .map(|(id, value, max)| (
                id.to_owned(),
                InputValue::Length(value),
                Some((1, max))
            ))
        );
        let styles: Vec<_> = (0..pivots.line_count())
            .map(|line| pivots.plot_style(line))
            .map(|style| (style.color, style.width, style.pattern))
            .collect();
        assert_eq!(
            styles,
            [
                Color32::from_rgb(0x29, 0x62, 0xFF),
                Color32::from_rgb(0x00, 0x96, 0x88),
                Color32::from_rgb(0xF4, 0x43, 0x36),
            ]
            .map(|color| (color, 2.0, crate::model::LineStyle::Solid))
        );
        assert!(pivots.legend_lines().is_empty());
        assert!(pivots.alert_outputs().is_empty());
        assert!((0..3).all(|line| !pivots.plot_tagged(line)));
    }

    /// Each period's line is the pivot of the period before it, the first period of a session
    /// taking the last one of the session before, and the latest two are kept. A closed period's
    /// line ends after its last bar; the current one runs to its end in half-hour steps, cut at
    /// the session close (UTC midnight here). Periods shorter than the interval draw nothing.
    #[test]
    fn periods_draw_their_latest_pivots_across_sessions_to_their_end() {
        let start = Utc.with_ymd_and_hms(2026, 3, 2, 9, 0, 0).unwrap();
        let next_day = Utc.with_ymd_and_hms(2026, 3, 3, 9, 0, 0).unwrap();
        let data: Vec<Bar> = [
            (start, 10.0, 8.0, 9.0),
            (start + chrono::Duration::minutes(30), 12.0, 9.0, 11.0),
            (start + chrono::Duration::minutes(60), 11.0, 7.0, 8.0),
            (start + chrono::Duration::minutes(90), 13.0, 9.0, 12.0),
            (start + chrono::Duration::minutes(120), 9.0, 8.0, 8.5),
            (next_day, 9.0, 8.0, 8.5),
            (next_day + chrono::Duration::minutes(30), 9.5, 8.0, 9.0),
        ]
        .into_iter()
        .map(|(time, high, low, close)| Bar::new(time, close, high, low, close, 1.0))
        .collect();
        let mut pivots = IntradayPivotPoints::periods([60, 120, 1440]).with_look_back(2);
        let zones = |pivots: &IntradayPivotPoints| {
            (pivots.zones().iter())
                .map(|zone| {
                    assert_eq!(zone.top, zone.bottom);
                    (zone.bars.clone(), zone.top, zone.plot)
                })
                .collect::<Vec<_>>()
        };
        pivots.set_timeframe(Timeframe::Min30);
        pivots.calculate(&data);
        assert_eq!(
            zones(&pivots),
            [
                (4..5, 32.0 / 3.0, 0),
                (5..7, 8.5, 0),
                (4..5, 32.0 / 3.0, 1),
                (5..9, 8.5, 1),
                (5..35, 9.5, 2),
            ]
        );
        assert!(
            (0..3)
                .all(|line| (0..data.len()).all(|bar| pivots.values().value(line, bar).is_none()))
        );
        assert!(pivots.labels().is_empty());
        pivots.set_timeframe(Timeframe::Hour4);
        pivots.calculate(&data);
        assert_eq!(zones(&pivots), [(5..10, 9.5, 2)]);
    }
}
