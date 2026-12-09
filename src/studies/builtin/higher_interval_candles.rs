//! Higher-interval candle ranges built from the chart's bars.

use crate::model::{Bar, BarClock, Instrument, Timeframe};
use crate::studies::{
    Indicator, IndicatorValues, InputKind, InputValue, PlotVariant, StudyCandle, StudyData,
    StudyDataRequest, StudyInput,
};
use egui::Color32;
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;

/// Candles spanning the loaded bars of a higher interval, which follows the chart's by default.
///
/// The automatic interval is two hours on charts below one minute, a bar that runs past two hours
/// staying with the period it opens in, one day on the other charts below one day, one week below
/// one week, one month below one month, three months below three months and twelve months from
/// there on, counting months at their average length, so that a 30-day chart groups by calendar
/// month and a 90-day chart by quarter. Turning it off aggregates into the chosen interval, any
/// preset or custom one, one month on a new study, which must be no shorter than the chart's; an
/// interval equal to the chart's, or the chart interval itself, draws a candle per bar.
///
/// The chart supplies its input interval and instrument metadata. Direct callers set them through
/// [`Indicator::set_timeframe`] and [`Indicator::set_instrument`] before calculating, and
/// [`Indicator::set_bar_clock`] when their calendar differs from UTC. A bar clock with a session,
/// as the chart's, also sets the hours: the candles keep to the hours it selects, and turning
/// Include extended hours off keeps them to regular hours. Input bars must be chronological.
/// The last period is rebuilt on every update, including corrections to
/// its opening bar. Bars longer than a day join the period they open in. Incompatible intervals
/// have no output.
///
/// Use daily-based values takes daily and longer periods from the chart symbol's daily bars,
/// requested from the feed and passed to [`Indicator::update_data`]. Without that history there
/// are no candles. Daily values can differ from chart-built periods, for example when they omit
/// extended hours or include official prices that differ from intraday bars. Include extended
/// hours does not apply to them. Periods that are not a whole number of days cannot be made of
/// daily bars: they ignore the daily-based switch and build from the chart's bars. The first
/// period continues from the daily periods before it: True Range reaches the previous close and
/// Heikin Ashi continues from them. The study reads the daily history from just before its first
/// period, and loading older daily bars updates both.
///
/// Calculation draws the high-low range (the default), the open-close range, OHLC, or True Range,
/// which extends the high-low range to the previous period's close. A first True Range period
/// without an earlier daily period spans its high-low range. OHLC draws two boxes across each
/// period, its high-low range and its open-close body over it, in the direction's border and fill
/// colours; [`Indicator::candles`] then holds two candles per period, the range first, as
/// Bollinger Bars do. Studies saved before keep the body and wick through the hidden Earlier OHLC
/// candles input. Only the newest 500 boxes are drawn: [`Indicator::candles`] holds the newest
/// 500 candles, while the outputs keep every period. Display Heikin Ashi values transforms the
/// periods before choosing their ranges, direction and output values.
///
/// [`Indicator::candles`] exposes period OHLCV and source ranges. The two output columns contain
/// each period's close on its source bars, in the up or down column; unchanged closes count as up.
/// Up and Down plot colours draw the outline and wick; each plot's Fill state colours its inside.
/// Older templates keep daily automatic grouping on seconds intervals that do not divide two
/// hours through the Original automatic interval input.
#[derive(Clone, Debug)]
pub struct HigherIntervalCandles {
    /// The chosen interval; `None` is the chart's own.
    interval: Option<Timeframe>,
    automatic: bool,
    original_calculation: bool,
    period_box: PeriodBox,
    /// Whether OHLC draws an open-close body with a high-low wick, as studies saved before it
    /// drew two boxes do.
    ohlc_wick: bool,
    heikin_ashi: bool,
    daily_based: bool,
    daily_start: Option<chrono::DateTime<chrono::Utc>>,
    /// The daily-based period before the first candle, Heikin Ashi when shown: True Range and
    /// Heikin Ashi continue from it.
    previous: Option<Bar>,
    clock: BarClock,
    instrument: Instrument,
    extended_hours: bool,
    candles: Vec<StudyCandle>,
    values: IndicatorValues,
    colors: [Color32; 2],
    visible: bool,
}

/// The range each period draws, in Calculation input order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeriodBox {
    HighLow,
    OpenClose,
    Ohlc,
    TrueRange,
}
const PERIOD_BOXES: [PeriodBox; 4] = [
    PeriodBox::HighLow,
    PeriodBox::OpenClose,
    PeriodBox::Ohlc,
    PeriodBox::TrueRange,
];
const PERIOD_BOX_LABELS: [&str; 4] = ["High/Low Range", "Open/Close Range", "OHLC", "True Range"];

/// Boxes drawn at most, the newest ones, as many as the usual study keeps.
const MAX_BOXES: usize = 500;

impl HigherIntervalCandles {
    /// Aggregate into `interval` whatever the chart's. Count intervals cannot be derived from
    /// OHLCV bars.
    pub fn new(interval: Timeframe) -> Self {
        Self {
            interval: Some(interval),
            automatic: false,
            original_calculation: false,
            period_box: PeriodBox::HighLow,
            ohlc_wick: false,
            heikin_ashi: false,
            daily_based: false,
            daily_start: None,
            previous: None,
            clock: BarClock::new(Timeframe::Min1),
            instrument: Instrument::new(""),
            extended_hours: true,
            candles: Vec::new(),
            values: IndicatorValues::new(),
            colors: [
                crate::studies::palette::DEEP_TEAL,
                crate::studies::palette::BRIGHT_RED,
            ],
            visible: true,
        }
    }

    /// The period interval, when the chart has a compatible interval to aggregate.
    fn period_interval(&self) -> Option<Timeframe> {
        let source = self.clock.timeframe()?;
        let interval = if self.automatic {
            if self.original_calculation
                && source.duration_ms() < Timeframe::Min1.duration_ms()
                && 7_200_000_i64.checked_rem(source.duration_ms()) != Some(0)
            {
                Timeframe::Day1
            } else {
                automatic_interval(source)
            }
        } else {
            self.interval.unwrap_or(source)
        };
        // An interval equal to the chart's draws a candle per bar.
        if source.duration_ms() == 0 || length_ms(interval) < length_ms(source) {
            return None;
        }
        Some(interval)
    }
    /// Whether each period draws two boxes, its range and its body.
    fn two_boxes(&self) -> bool {
        self.period_box == PeriodBox::Ohlc && !self.ohlc_wick
    }
    fn reads_daily(&self, interval: Timeframe) -> bool {
        let day = Timeframe::Day1.duration_ms();
        self.daily_based && interval.duration_ms() >= day && interval.duration_ms() % day == 0
    }
    fn daily_request() -> StudyDataRequest {
        StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        }
    }
    fn restart(&self, data: &[Bar], from: usize) -> usize {
        self.candles
            .last()
            .filter(|candle| {
                from > 0
                    && from >= candle.bars.start
                    && from <= self.values.len()
                    && candle.bars.start < data.len()
            })
            .map_or(0, |candle| candle.bars.start)
    }
    fn calculate_from(&mut self, data: &[Bar], start: usize, daily: Option<&StudyData<'_>>) {
        if start == 0 {
            self.daily_start = None;
        }
        self.values.truncate(start);
        self.values
            .resize(data.len(), crate::studies::IndicatorValue::None);
        self.candles.truncate(
            self.candles
                .partition_point(|candle| candle.bars.end <= start),
        );
        let continues = self.candles.is_empty();
        if start == 0 && !data.is_empty() {
            self.values.set_value(1, 0, f64::NAN);
        }
        let Some(interval) = self.period_interval() else {
            return;
        };
        let source = self.clock.timeframe().unwrap();
        // A bad direct-call input has no value and does not contaminate the rest of its period.
        let indices: Vec<_> = data
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(_, bar)| crate::data::merge::valid(bar))
            .map(|(i, _)| i)
            .collect();
        let bars: Vec<_> = indices.iter().map(|&i| data[i].clone()).collect();
        let target = self.clock.for_timeframe(interval);
        // A period's label carries its date in the chart's calendar, sessions included; the
        // daily history labels that date in its own calendar.
        let calendar = target.sessions();
        let periods = if source.duration_ms() > Timeframe::Day1.duration_ms() {
            calendar_periods(&bars, &target)
        } else {
            // A chart's clock keeps only the hours the chart shows.
            let instrument = match self.clock.session() {
                Some(session) => self.instrument.clone().with_session(session.clone()),
                None => self.instrument.clone(),
            };
            // Non-dividing seconds bars join the period of their open, retaining session hours.
            let source = if self.automatic
                && !self.original_calculation
                && source.duration_ms() < Timeframe::Min1.duration_ms()
                && 7_200_000 % source.duration_ms() != 0
            {
                self.clock.for_timeframe(Timeframe::Sec1)
            } else {
                self.clock.clone()
            };
            crate::data::resample_periods(
                &bars,
                source,
                target,
                &instrument,
                self.extended_hours,
                true,
            )
        };
        let Some(periods) = periods else {
            if start > 0 {
                self.calculate_from(data, 0, daily);
            }
            return;
        };
        let reads_daily = self.reads_daily(interval);
        let daily_open = |clock: &BarClock, label| clock.open_on_date(calendar.trading_date(label));
        let valid = |bars: &[Bar]| -> Vec<Bar> {
            bars.iter()
                .filter(|bar| crate::data::merge::valid(bar))
                .cloned()
                .collect()
        };
        let daily_periods = daily.filter(|_| reads_daily).and_then(|daily| {
            let clock = daily.clock.for_timeframe(interval);
            // The periods from the first rebuilt one on, and those before it for a first candle.
            let first = daily_open(&clock, periods.first()?.1.time)?;
            let from = daily.bars.partition_point(|bar| bar.time < first);
            let periods = calendar_periods(&valid(&daily.bars[from..]), &clock)?;
            let earlier = if continues {
                calendar_periods(&valid(&daily.bars[..from]), &clock).unwrap_or_default()
            } else {
                Vec::new()
            };
            Some((clock, first, periods, earlier))
        });
        if start == 0 && reads_daily {
            // From just before the first period, so that the feed also loads the period before it.
            let first = match &daily_periods {
                Some((_, first, ..)) => Some(*first),
                None => periods.first().map(|(_, bar)| bar.time),
            };
            self.daily_start =
                first.and_then(|time| time.checked_sub_signed(chrono::TimeDelta::milliseconds(1)));
        }
        if continues {
            self.previous = daily_periods.as_ref().and_then(|(.., earlier)| {
                let mut earlier: Vec<_> = earlier.iter().map(|(_, bar)| bar.clone()).collect();
                if self.heikin_ashi {
                    let mut ha = Vec::new();
                    crate::model::BarData::extend_heikin_ashi(&mut ha, &earlier);
                    earlier = ha;
                }
                earlier.into_iter().rev().find(|bar| !bar.is_whitespace())
            });
        }
        for (range, mut bar) in periods {
            if reads_daily {
                // A weekly or monthly label can fall on a day without a daily bar.
                let Some(source) = daily_periods.as_ref().and_then(|(clock, _, periods, _)| {
                    let open = daily_open(clock, bar.time)?;
                    let i = periods.binary_search_by_key(&open, |(_, p)| p.time).ok()?;
                    Some(&periods[i].1)
                }) else {
                    continue;
                };
                bar = Bar {
                    time: bar.time,
                    ..source.clone()
                };
            }
            if self.heikin_ashi {
                let mut ha: Vec<_> = self
                    .candles
                    .last()
                    .map(|c| c.bar.clone())
                    .or_else(|| self.previous.clone())
                    .into_iter()
                    .collect();
                crate::model::BarData::extend_heikin_ashi(&mut ha, std::slice::from_ref(&bar));
                bar = Bar {
                    time: bar.time,
                    ..ha.pop().unwrap()
                };
            }
            let plot = usize::from(bar.close < bar.open);
            for &i in &indices[range.clone()] {
                self.values.set_value(plot, i, bar.close);
            }
            let candle = StudyCandle {
                bars: indices[range.start]..indices[range.end - 1] + 1,
                bar,
                plot,
            };
            // The range, then the body.
            if self.two_boxes() {
                self.candles.push(candle.clone());
            }
            self.candles.push(candle);
        }
    }
}

/// An average Gregorian month, 365.2425 / 12 days: a 30-day chart is shorter than a month and a
/// 90-day chart shorter than three.
const MONTH_MS: i64 = 2_629_746_000;

/// `timeframe`'s length for comparing intervals, with calendar months at their average length.
fn length_ms(timeframe: Timeframe) -> i64 {
    match timeframe {
        Timeframe::Month1 => MONTH_MS,
        Timeframe::Months(count) => i64::from(count.get()).saturating_mul(MONTH_MS),
        other => other.duration_ms(),
    }
}

/// The interval that follows the chart's `source` interval when none is chosen. A chart of
/// twelve average months or more has no longer one and draws a candle per bar.
fn automatic_interval(source: Timeframe) -> Timeframe {
    let months = |count| Timeframe::Months(NonZeroU32::new(count).unwrap());
    match length_ms(source) {
        // Below a minute, two-hour periods; a straddling bar stays with the period it opens in.
        ms if ms < Timeframe::Min1.duration_ms() => {
            Timeframe::Custom(NonZeroU64::new(7200).unwrap())
        }
        ms if ms < Timeframe::Day1.duration_ms() => Timeframe::Day1,
        ms if ms < Timeframe::Week1.duration_ms() => Timeframe::Week1,
        ms if ms < MONTH_MS => Timeframe::Month1,
        ms if ms < 3 * MONTH_MS => months(3),
        ms if ms < 12 * MONTH_MS => months(12),
        _ => source,
    }
}

/// Periods of `bars` longer than a day, which do not nest in longer intervals: each bar joins
/// the `target` period it opens in. `None` when the bars of a period do not combine.
fn calendar_periods(bars: &[Bar], target: &BarClock) -> Option<Vec<(Range<usize>, Bar)>> {
    let mut periods: Vec<(Range<usize>, Bar)> = Vec::new();
    for (i, bar) in bars.iter().enumerate() {
        let open = target.bar_open(bar.time);
        match periods.last_mut() {
            Some((range, period)) if period.time == open => {
                *period = crate::data::merge::fold(period, bar)?;
                range.end = i + 1;
            }
            // The colours and payload of a source bar are not those of its period.
            _ => periods.push((
                i..i + 1,
                Bar {
                    time: open,
                    colors: None,
                    payload: None,
                    ..bar.clone()
                },
            )),
        }
    }
    Some(periods)
}

impl Default for HigherIntervalCandles {
    /// Follows the chart's interval, with one month as the interval chosen otherwise.
    fn default() -> Self {
        Self {
            automatic: true,
            ..Self::new(Timeframe::Month1)
        }
    }
}

impl Indicator for HigherIntervalCandles {
    fn name(&self) -> &str {
        "Higher Interval Candles"
    }
    fn desc(&self) -> &str {
        "Higher-interval OHLC candles built from chart bars"
    }
    fn inputs(&self) -> Vec<StudyInput> {
        vec![
            StudyInput::new(
                "original_calculation",
                "Original automatic interval",
                InputValue::Toggle(self.original_calculation),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
            StudyInput::new(
                "auto_interval",
                "Automatic interval",
                InputValue::Toggle(self.automatic),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(true)),
            StudyInput::new(
                "interval",
                "Candle interval",
                InputValue::Timeframe(self.interval),
                InputKind::Timeframe,
            )
            .with_default(InputValue::Timeframe(Some(Timeframe::Month1))),
            StudyInput::new(
                "calculation",
                "Calculation",
                InputValue::Choice(
                    PERIOD_BOXES
                        .iter()
                        .position(|kind| *kind == self.period_box)
                        .unwrap(),
                ),
                InputKind::Choice(PERIOD_BOX_LABELS.map(String::from).to_vec()),
            )
            .with_default(InputValue::Choice(0)),
            StudyInput::new(
                "heikin_ashi",
                "Display Heikin Ashi values",
                InputValue::Toggle(self.heikin_ashi),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
            StudyInput::new(
                "daily_based",
                "Use daily-based values",
                InputValue::Toggle(self.daily_based),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
            StudyInput::new(
                "extended_hours",
                "Include extended hours",
                InputValue::Toggle(self.extended_hours),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(true)),
            // Studies saved before OHLC drew two boxes keep the body and wick; never shown.
            StudyInput::new(
                "ohlc_wick",
                "Earlier OHLC candles",
                InputValue::Toggle(self.ohlc_wick),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("calculation", Vec::new()),
        ]
    }
    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        match (id, value) {
            ("interval", InputValue::Timeframe(interval)) => self.interval = interval,
            ("original_calculation", InputValue::Toggle(enabled)) => {
                self.original_calculation = enabled
            }
            ("calculation", InputValue::Choice(index)) => {
                self.period_box = *PERIOD_BOXES
                    .get(index)
                    .ok_or_else(|| crate::studies::StudyError::invalid_input(id))?;
            }
            ("ohlc_wick", InputValue::Toggle(enabled)) => self.ohlc_wick = enabled,
            ("heikin_ashi", InputValue::Toggle(enabled)) => self.heikin_ashi = enabled,
            ("daily_based", InputValue::Toggle(enabled)) => self.daily_based = enabled,
            ("auto_interval", InputValue::Toggle(enabled)) => self.automatic = enabled,
            ("extended_hours", InputValue::Toggle(enabled)) => self.extended_hours = enabled,
            _ => return Err(crate::studies::StudyError::rejected(&self.inputs(), id)),
        }
        self.candles.clear();
        self.values.clear();
        self.daily_start = None;
        Ok(())
    }
    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.clock = self.clock.for_timeframe(timeframe);
    }
    fn set_bar_clock(&mut self, clock: &BarClock) -> bool {
        if self.clock == *clock {
            return false;
        }
        self.clock = clock.clone();
        true
    }
    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        let next = instrument.cloned().unwrap_or_else(|| Instrument::new(""));
        let changed =
            self.instrument.time_zone != next.time_zone || self.instrument.session != next.session;
        self.instrument = next;
        changed
    }
    fn calculate(&mut self, data: &[Bar]) {
        self.calculate_from(data, 0, None);
    }
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        match self.period_interval() {
            Some(interval) if self.reads_daily(interval) => vec![Self::daily_request()],
            _ => Vec::new(),
        }
    }
    fn data_start(&self, request: &StudyDataRequest) -> Option<chrono::DateTime<chrono::Utc>> {
        (*request == Self::daily_request())
            .then_some(self.daily_start)
            .flatten()
    }
    fn requests_allow_other_intervals(&self) -> bool {
        true
    }
    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        let request = self.data_requests().pop();
        let daily = request.as_ref().and_then(|request| {
            sources
                .iter()
                .find(|source| source.request == *request && !source.bars.is_empty())
        });
        // Withdrawing the history must also remove completed periods.
        let start = if request.is_some() && (from == 0 || daily.is_none()) {
            0
        } else {
            self.restart(data, from)
        };
        self.calculate_from(data, start, daily);
    }
    fn update(&mut self, data: &[Bar], from: usize) {
        self.update_data(data, from, &[]);
    }
    fn plot_variants(&self, line: usize) -> Vec<PlotVariant> {
        self.colors.get(line).map_or_else(Vec::new, |color| {
            vec![PlotVariant::new("Fill", color.gamma_multiply_u8(77))]
        })
    }
    fn candle_fill_variant(&self, plot: usize) -> Option<usize> {
        (plot < 2).then_some(0)
    }
    fn candle_box(&self, index: usize) -> Option<[f64; 2]> {
        let at = self.candles.len().saturating_sub(MAX_BOXES) + index;
        let bar = &self.candles.get(at)?.bar;
        let previous = at
            .checked_sub(1)
            .map(|at| &self.candles[at].bar)
            .or(self.previous.as_ref())
            .map(|bar| bar.close);
        match self.period_box {
            PeriodBox::Ohlc if self.ohlc_wick => None,
            // Pairs start at even indices: the range, then the body painted over it.
            PeriodBox::Ohlc if at.is_multiple_of(2) => Some([bar.high, bar.low]),
            PeriodBox::Ohlc => Some([bar.open.max(bar.close), bar.open.min(bar.close)]),
            PeriodBox::HighLow => Some([bar.high, bar.low]),
            PeriodBox::OpenClose => Some([bar.open.max(bar.close), bar.open.min(bar.close)]),
            PeriodBox::TrueRange => Some(previous.map_or([bar.high, bar.low], |close| {
                [bar.high.max(close), bar.low.min(close)]
            })),
        }
    }
    fn is_incremental(&self) -> bool {
        !self.candles.is_empty()
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn candles(&self) -> &[StudyCandle] {
        &self.candles[self.candles.len().saturating_sub(MAX_BOXES)..]
    }
    fn line_names(&self) -> Vec<String> {
        vec!["Up".into(), "Down".into()]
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
}

#[cfg(all(test, feature = "timezones"))]
mod tests {
    use super::*;
    use crate::model::{Session, SessionWindow, TimezoneId};
    use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeDelta, Utc, Weekday};

    /// Hand-folded daily OHLC and the recursive HA values must survive a forming-period update.
    #[test]
    fn calculations_and_heikin_ashi_shape_each_period() {
        let bar =
            |time: &str, [o, h, l, c]: [f64; 4]| Bar::new(time.parse().unwrap(), o, h, l, c, 1.0);
        let initial = vec![
            bar("2024-03-11T00:00:00Z", [10.0, 14.0, 9.0, 12.0]),
            bar("2024-03-11T01:00:00Z", [12.0, 13.0, 7.0, 8.0]),
            bar("2024-03-12T00:00:00Z", [11.0, 15.0, 11.0, 13.0]),
            bar("2024-03-12T01:00:00Z", [13.0, 16.0, 12.0, 15.0]),
            bar("2024-03-13T00:00:00Z", [20.0, 22.0, 19.0, 21.0]),
        ];
        for (calculation, ha, boxes, updated) in [
            (
                0,
                false,
                [Some([14.0, 7.0]), Some([16.0, 11.0]), Some([22.0, 19.0])],
                Some([22.0, 17.0]),
            ),
            (
                1,
                false,
                [Some([10.0, 8.0]), Some([15.0, 11.0]), Some([21.0, 20.0])],
                Some([20.0, 18.0]),
            ),
            (2, false, [None; 3], None),
            (
                3,
                false,
                [Some([14.0, 7.0]), Some([16.0, 8.0]), Some([22.0, 15.0])],
                Some([22.0, 15.0]),
            ),
            (2, true, [None; 3], None),
            (
                3,
                true,
                [
                    Some([14.0, 7.0]),
                    Some([16.0, 9.375]),
                    Some([22.0, 11.3125]),
                ],
                Some([22.0, 11.3125]),
            ),
        ] {
            let mut study = HigherIntervalCandles::default();
            study.set_timeframe(Timeframe::Hour1);
            study
                .set_input("calculation", InputValue::Choice(calculation))
                .unwrap();
            // OHLC as saved before it drew two boxes: a body and a wick.
            study
                .set_input("ohlc_wick", InputValue::Toggle(calculation == 2))
                .unwrap();
            study
                .set_input("heikin_ashi", InputValue::Toggle(ha))
                .unwrap();
            let mut data = initial.clone();
            study.calculate(&data);
            // A: HA close = 39/4, open = 18/2. B: close = 53/4, open = 18.75/2.
            // C's open = (9.375 + 13.25)/2, independent of edits to C's own close.
            let mut expected = if ha {
                [
                    [9.0, 14.0, 7.0, 9.75],
                    [9.375, 16.0, 9.375, 13.25],
                    [11.3125, 22.0, 11.3125, 20.5],
                ]
            } else {
                [
                    [10.0, 14.0, 7.0, 8.0],
                    [11.0, 16.0, 11.0, 15.0],
                    [20.0, 22.0, 19.0, 21.0],
                ]
            };
            let check = |study: &HigherIntervalCandles, expected: [[f64; 4]; 3], boxes, end| {
                assert_eq!(study.candles().len(), 3);
                assert_eq!(
                    (0..3).map(|i| study.candle_box(i)).collect::<Vec<_>>(),
                    boxes
                );
                for ((candle, expected), range) in
                    study
                        .candles()
                        .iter()
                        .zip(expected)
                        .zip([0..2, 2..4, 4..end])
                {
                    let bar = &candle.bar;
                    assert_eq!([bar.open, bar.high, bar.low, bar.close], expected);
                    assert_eq!(candle.bars, range);
                    let plot = usize::from(expected[3] < expected[0]);
                    assert_eq!(candle.plot, plot);
                    for i in candle.bars.clone() {
                        assert_eq!(study.values().value(plot, i), Some(expected[3]));
                        assert_eq!(study.values().value(1 - plot, i), None);
                    }
                }
            };
            check(&study, expected, boxes, 5);
            data.push(bar("2024-03-13T01:00:00Z", [21.0, 21.0, 17.0, 18.0]));
            study.update(&data, 5);
            expected[2] = if ha {
                [11.3125, 22.0, 11.3125, 19.25]
            } else {
                [20.0, 22.0, 17.0, 18.0]
            };
            check(&study, expected, [boxes[0], boxes[1], updated], 6);
            assert!(
                study
                    .set_input("calculation", InputValue::Choice(4))
                    .is_err()
            );
        }
    }

    /// A new study draws each period's high-low range, and OHLC draws two boxes per period, the
    /// range and then the body, both of the period's direction, through a forming-period update.
    /// Periods: A bars 0..2 down [14, 7] body [10, 8], B 2..4 up [16, 11] body [15, 11], C 4..5
    /// up [22, 19] body [21, 20], then C down [22, 17] body [20, 18] after its second bar.
    #[test]
    fn ohlc_draws_the_range_and_the_body_as_two_boxes() {
        let bar =
            |time: &str, [o, h, l, c]: [f64; 4]| Bar::new(time.parse().unwrap(), o, h, l, c, 1.0);
        let mut data = vec![
            bar("2024-03-11T00:00:00Z", [10.0, 14.0, 9.0, 12.0]),
            bar("2024-03-11T01:00:00Z", [12.0, 13.0, 7.0, 8.0]),
            bar("2024-03-12T00:00:00Z", [11.0, 15.0, 11.0, 13.0]),
            bar("2024-03-12T01:00:00Z", [13.0, 16.0, 12.0, 15.0]),
            bar("2024-03-13T00:00:00Z", [20.0, 22.0, 19.0, 21.0]),
        ];
        let boxes = |study: &HigherIntervalCandles| -> Vec<_> {
            let candles = study.candles().iter().enumerate();
            candles
                .map(|(i, c)| (c.bars.clone(), c.plot, study.candle_box(i)))
                .collect()
        };
        let mut study = HigherIntervalCandles::default();
        study.set_timeframe(Timeframe::Hour1);
        study.calculate(&data);
        assert_eq!(
            boxes(&study),
            [
                (0..2, 1, Some([14.0, 7.0])),
                (2..4, 0, Some([16.0, 11.0])),
                (4..5, 0, Some([22.0, 19.0])),
            ]
        );
        study
            .set_input("calculation", InputValue::Choice(2))
            .unwrap();
        study.calculate(&data);
        assert_eq!(
            boxes(&study),
            [
                (0..2, 1, Some([14.0, 7.0])),
                (0..2, 1, Some([10.0, 8.0])),
                (2..4, 0, Some([16.0, 11.0])),
                (2..4, 0, Some([15.0, 11.0])),
                (4..5, 0, Some([22.0, 19.0])),
                (4..5, 0, Some([21.0, 20.0])),
            ]
        );
        data.push(bar("2024-03-13T01:00:00Z", [21.0, 21.0, 17.0, 18.0]));
        study.update(&data, 5);
        assert_eq!(
            boxes(&study)[2..],
            [
                (2..4, 0, Some([16.0, 11.0])),
                (2..4, 0, Some([15.0, 11.0])),
                (4..6, 1, Some([22.0, 17.0])),
                (4..6, 1, Some([20.0, 18.0])),
            ]
        );
    }

    /// A custom interval groups and restores as chosen, and only the newest 500 boxes draw:
    /// 700 daily bars, bar i at (i, i + 2, i - 1, i + 1), give periods 200 to 699, or 450 to 699
    /// with the two OHLC boxes each, while the outputs keep every period.
    #[test]
    fn any_interval_restores_and_the_newest_500_boxes_draw() {
        let start: DateTime<Utc> = "2024-03-11T00:00:00Z".parse().unwrap();
        let hours: Vec<_> = (0..6)
            .map(|i| Bar::new(start + TimeDelta::hours(i), 1.0, 2.0, 0.5, 1.5, 1.0))
            .collect();
        let three_hours =
            InputValue::Timeframe(Some(Timeframe::Custom(NonZeroU64::new(10_800).unwrap())));
        let mut study = HigherIntervalCandles::default();
        study.set_timeframe(Timeframe::Hour1);
        study
            .set_input("auto_interval", InputValue::Toggle(false))
            .unwrap();
        study.set_input("interval", three_hours.clone()).unwrap();
        study.calculate(&hours);
        let ranges: Vec<_> = study.candles().iter().map(|c| c.bars.clone()).collect();
        assert_eq!(ranges, [0..3, 3..6]);
        let restored = crate::studies::StudyTemplate::from_study(&study)
            .create()
            .unwrap();
        let interval = restored.inputs().into_iter().find(|i| i.id == "interval");
        assert_eq!(interval.map(|i| i.value), Some(three_hours));

        let days: Vec<_> = (0..700)
            .map(|i| {
                let price = i as f64;
                let time =
                    "2024-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap() + TimeDelta::days(i);
                Bar::new(time, price, price + 2.0, price - 1.0, price + 1.0, 1.0)
            })
            .collect();
        for (calculation, first, boxes) in [
            (0, 200, vec![Some([202.0, 199.0])]),
            (2, 450, vec![Some([452.0, 449.0]), Some([451.0, 450.0])]),
        ] {
            let mut study = HigherIntervalCandles::default();
            study.set_timeframe(Timeframe::Hour1);
            study
                .set_input("calculation", InputValue::Choice(calculation))
                .unwrap();
            study.calculate(&days);
            let candles = study.candles();
            assert_eq!(candles.len(), 500, "{calculation}");
            assert_eq!(candles[0].bars, first..first + 1, "{calculation}");
            assert_eq!(candles[499].bars, 699..700, "{calculation}");
            let drawn: Vec<_> = (0..boxes.len()).map(|i| study.candle_box(i)).collect();
            assert_eq!(drawn, boxes, "{calculation}");
            assert_eq!(study.values().value(0, 0), Some(1.0), "{calculation}");
        }
    }

    #[cfg(feature = "widget")]
    #[test]
    fn true_range_boxes_fit_the_previous_close() {
        let mut study = HigherIntervalCandles::default();
        study.set_timeframe(Timeframe::Hour1);
        study
            .set_input("calculation", InputValue::Choice(3))
            .unwrap();
        let bars = vec![
            Bar::new(
                "2024-03-11T00:00:00Z".parse().unwrap(),
                10.0,
                20.0,
                9.0,
                19.0,
                1.0,
            ),
            Bar::new(
                "2024-03-12T00:00:00Z".parse().unwrap(),
                10.0,
                12.0,
                8.0,
                11.0,
                1.0,
            ),
        ];
        study.calculate(&bars);
        // The second period reaches max(12, previous close 19), min(8, 19).
        let mut state = crate::studies::ChartState::new(crate::model::BarData::from_bars(bars));
        state.time_scale_mut().set_width(40.0);
        state.time_scale_mut().set_bar_spacing(40.0);
        state.time_scale_mut().set_right_offset(0.0);
        assert_eq!(state.visible_range(), (1, 2));
        let (transform, _) = state.fit_price_scale_with_series(
            [&study as &dyn Indicator],
            None,
            false,
            None,
            None,
            std::iter::empty(),
            std::iter::empty(),
        );
        let range = state.price_scale().range();
        assert!(transform.to_price(range.min) <= 8.0 && transform.to_price(range.max) >= 19.0);
    }

    /// A save without Fill states retains the old tint, including an edited border colour.
    #[test]
    fn saves_without_fill_colours_restore_their_tinted_bodies() {
        use crate::studies::StudyTemplate;
        // Saved on origin/main b6346e7a9 with the Up colour edited.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Higher Interval Candles","inputs":[["auto_interval",{"Toggle":true}],["interval",{"Choice":14}],["extended_hours",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.HigherIntervalCandles.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let restored = vec![saved.create().unwrap()];
        #[cfg(feature = "widget")]
        let restored = {
            let mut restored = restored;
            let mut chart = crate::widget::Chart::new(crate::model::BarData::new());
            let ids = chart
                .apply_study_template_set(&crate::studies::StudyTemplateSet {
                    studies: vec![saved],
                    ..Default::default()
                })
                .unwrap();
            restored.push(chart.indicator_mut(ids[0]).unwrap().clone_box());
            restored
        };
        for study in restored {
            let again = StudyTemplate::from_study(study.as_ref()).create().unwrap();
            for study in [study, again] {
                // Each premultiplied channel is (channel * 77 + 127) / 255.
                assert_eq!(
                    study.settings().plot_variants,
                    vec![
                        vec![PlotVariant::new(
                            "Fill",
                            Color32::from_rgba_premultiplied(12, 30, 77, 77)
                        )],
                        vec![PlotVariant::new(
                            "Fill",
                            Color32::from_rgba_premultiplied(74, 20, 16, 77)
                        )],
                    ]
                );
                let inputs = study.inputs();
                for (id, value) in [
                    ("interval", InputValue::Timeframe(Some(Timeframe::Day1))),
                    ("calculation", InputValue::Choice(2)),
                    ("ohlc_wick", InputValue::Toggle(true)),
                    ("heikin_ashi", InputValue::Toggle(false)),
                    ("daily_based", InputValue::Toggle(false)),
                ] {
                    assert_eq!(
                        inputs.iter().find(|input| input.id == id).unwrap().value,
                        value
                    );
                }
            }
        }
    }

    /// Daily values are supplied independently of chart prices, including the earlier days of
    /// a partially loaded week. Missing history never becomes chart-built prices.
    #[test]
    fn daily_based_periods_read_the_requested_daily_bars() {
        use crate::studies::{ConfiguredStudy, StudyChart};
        let bar =
            |time: &str, [o, h, l, c]: [f64; 4]| Bar::new(time.parse().unwrap(), o, h, l, c, 1.0);
        let data = [
            bar("2024-03-11T00:00:00Z", [10.0, 14.0, 9.0, 12.0]),
            bar("2024-03-11T01:00:00Z", [12.0, 13.0, 7.0, 8.0]),
            bar("2024-03-12T00:00:00Z", [11.0, 15.0, 11.0, 13.0]),
        ];
        let daily = [
            bar("2024-03-07T00:00:00Z", [4.0, 7.0, 3.0, 6.0]),
            bar("2024-03-08T00:00:00Z", [6.0, 6.0, 4.0, 5.0]),
            bar("2024-03-11T00:00:00Z", [10.0, 20.0, 6.0, 9.0]),
            bar("2024-03-12T00:00:00Z", [9.0, 12.0, 8.0, 11.0]),
        ];
        let mut study = HigherIntervalCandles::default();
        study.set_timeframe(Timeframe::Hour1);
        study
            .set_input("daily_based", InputValue::Toggle(true))
            .unwrap();
        let request = StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        assert_eq!(
            study.data_requests().as_slice(),
            std::slice::from_ref(&request)
        );
        let history = |bars| StudyData {
            request: request.clone(),
            bars,
            clock: BarClock::new(Timeframe::Day1),
            instrument: None,
            timeframe: Timeframe::Day1,
            chart: Some(StudyChart {
                clock: BarClock::new(Timeframe::Hour1),
                wait_for_close: true,
            }),
        };
        let source = history(&daily[..]);
        study.update_data(&data, 0, &[]);
        assert!(study.candles().is_empty());
        for i in 0..data.len() {
            for plot in 0..2 {
                assert_eq!(study.values().value(plot, i), None);
            }
        }
        let check = |study: &HigherIntervalCandles, rows: &[(Range<usize>, [f64; 4])]| {
            assert_eq!(study.candles().len(), rows.len());
            for (candle, (range, expected)) in study.candles().iter().zip(rows) {
                let bar = &candle.bar;
                assert_eq!([bar.open, bar.high, bar.low, bar.close], *expected);
                assert_eq!(&candle.bars, range);
                assert_eq!(candle.plot, usize::from(bar.close < bar.open));
                for i in range.clone() {
                    assert_eq!(study.values().value(candle.plot, i), Some(bar.close));
                    assert_eq!(study.values().value(1 - candle.plot, i), None);
                }
            }
        };
        study.update_data(&data, 0, std::slice::from_ref(&source));
        check(
            &study,
            &[
                (0..2, [10.0, 20.0, 6.0, 9.0]),
                (2..3, [9.0, 12.0, 8.0, 11.0]),
            ],
        );
        assert_eq!(study.candles()[0].bar.time, data[0].time);
        assert_eq!(study.candles()[1].bar.time, data[2].time);
        // The feed also loads the daily bar before the first period.
        let before = |time| Some(time - TimeDelta::milliseconds(1));
        assert_eq!(study.data_start(&request), before(data[0].time));
        assert!(
            ConfiguredStudy::new(Box::new(study.clone()))
                .inputs()
                .iter()
                .any(|i| i.id == "calculation_symbol")
        );
        // The first period continues from the daily bars loaded before it, and loading older ones
        // updates it. True Range reaches 8 March's close 5. Heikin Ashi from 8 March opens it at
        // (6 + 5) / 2 and closes it at 21/4, so 11 March opens at 5.375; from 7 March (open and
        // close 5), 8 March opens at 5 and 11 March at (5 + 5.25) / 2.
        study
            .set_input("calculation", InputValue::Choice(3))
            .unwrap();
        let mut ha = study.clone();
        ha.set_input("heikin_ashi", InputValue::Toggle(true))
            .unwrap();
        for (from, first_box, first_open) in [
            (2, [20.0, 6.0], 9.5),
            (1, [20.0, 5.0], 5.375),
            (0, [20.0, 5.0], 5.125),
        ] {
            let loaded = [history(&daily[from..])];
            study.update_data(&data, 0, &loaded);
            ha.update_data(&data, 0, &loaded);
            assert_eq!(
                [study.candle_box(0), study.candle_box(1)],
                [Some(first_box), Some([12.0, 8.0])],
                "from {from}"
            );
            assert_eq!(ha.candles()[0].bar.open, first_open, "from {from}");
        }
        // 11 March closes at 45/4; 12 March opens at (5.125 + 11.25) / 2 and closes at 40/4.
        check(
            &ha,
            &[
                (0..2, [5.125, 20.0, 5.125, 11.25]),
                (2..3, [8.1875, 12.0, 8.0, 10.0]),
            ],
        );
        study
            .set_input("calculation", InputValue::Choice(2))
            .unwrap();
        study
            .set_input("ohlc_wick", InputValue::Toggle(true))
            .unwrap();
        study
            .set_input("auto_interval", InputValue::Toggle(false))
            .unwrap();
        study
            .set_input("interval", InputValue::Timeframe(Some(Timeframe::Week1)))
            .unwrap();
        study.update_data(&data, 0, std::slice::from_ref(&source));
        check(&study, &[(0..3, [10.0, 20.0, 6.0, 11.0])]);
        assert_eq!(study.data_start(&request), before(data[0].time));
        // A chart starting Tuesday still uses Monday's daily open and extremes for its week.
        study.update_data(&data[2..], 0, std::slice::from_ref(&source));
        check(&study, &[(0..1, [10.0, 20.0, 6.0, 11.0])]);
        assert_eq!(study.data_start(&request), before(data[0].time));
        // Withdrawal on a tail update removes completed candles as well as the forming one.
        study
            .set_input("auto_interval", InputValue::Toggle(true))
            .unwrap();
        study.update_data(&data, 0, std::slice::from_ref(&source));
        let empty = StudyData {
            bars: &[],
            ..source
        };
        study.update_data(&data, 2, &[empty]);
        assert!(study.candles().is_empty());
        study
            .set_input("auto_interval", InputValue::Toggle(false))
            .unwrap();
        // Intervals that are not whole days cannot be made of daily bars.
        let hours = Timeframe::Custom(NonZeroU64::new(36 * 3600).unwrap());
        for interval in [Timeframe::Hour4, hours] {
            study.interval = Some(interval);
            assert!(study.data_requests().is_empty());
            study.update_data(&data, 0, &[]);
            check(
                &study,
                &[
                    (0..2, [10.0, 14.0, 7.0, 8.0]),
                    (2..3, [11.0, 15.0, 11.0, 13.0]),
                ],
            );
        }
        // New Year's Day labels a weekly/monthly chart bar, but its daily history starts later.
        let longer = [bar("2024-01-01T00:00:00Z", [10.0, 14.0, 7.0, 8.0])];
        let trading_days = [
            bar("2024-01-02T00:00:00Z", [10.0, 20.0, 5.0, 9.0]),
            bar("2024-01-03T00:00:00Z", [9.0, 12.0, 8.0, 11.0]),
        ];
        for timeframe in [Timeframe::Week1, Timeframe::Month1] {
            let mut period = HigherIntervalCandles::default();
            period.set_timeframe(timeframe);
            period
                .set_input("daily_based", InputValue::Toggle(true))
                .unwrap();
            period.update_data(
                &longer,
                0,
                &[StudyData {
                    request: request.clone(),
                    bars: &trading_days,
                    clock: BarClock::new(Timeframe::Day1),
                    instrument: None,
                    timeframe: Timeframe::Day1,
                    chart: Some(StudyChart {
                        clock: BarClock::new(timeframe),
                        wait_for_close: true,
                    }),
                }],
            );
            check(&period, &[(0..1, [10.0, 20.0, 5.0, 11.0])]);
            assert_eq!(period.data_start(&request), before(longer[0].time));
        }
        // Sunday 18:00 in New York opens Monday's trading date after the clock change.
        let zone = TimezoneId::named("America/New_York").unwrap();
        let session = Session::new([SessionWindow::new(
            [Weekday::Mon],
            NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
            NaiveTime::from_hms_opt(17, 0, 0).unwrap(),
        )]);
        let instrument = Instrument::new("OVERNIGHT")
            .with_time_zone(zone.clone())
            .with_session(session.clone());
        let chart_clock =
            BarClock::new(Timeframe::Hour1).with_session(zone.clone(), session.clone(), true);
        let night = [bar("2024-03-10T22:00:00Z", [10.0, 14.0, 9.0, 12.0])];
        let monday = [bar("2024-03-11T00:00:00Z", [10.0, 20.0, 5.0, 9.0])];
        let mut period = HigherIntervalCandles::default();
        period.set_instrument(Some(&instrument));
        period.set_bar_clock(&chart_clock);
        period
            .set_input("daily_based", InputValue::Toggle(true))
            .unwrap();
        for chart in [
            Some(StudyChart {
                clock: chart_clock.clone(),
                wait_for_close: true,
            }),
            None,
        ] {
            period.update_data(
                &night,
                0,
                &[StudyData {
                    request: request.clone(),
                    bars: &monday,
                    clock: BarClock::new(Timeframe::Day1).with_session(
                        zone.clone(),
                        session.clone(),
                        true,
                    ),
                    instrument: Some(&instrument),
                    timeframe: Timeframe::Day1,
                    chart,
                }],
            );
            check(&period, &[(0..1, [10.0, 20.0, 5.0, 9.0])]);
            assert_eq!(period.candles()[0].bar.time, monday[0].time);
            assert!(
                period
                    .data_start(&request)
                    .is_some_and(|start| start < monday[0].time)
            );
        }
        // East of UTC a chart's local Monday midnight is Sunday in UTC; its week still reads
        // Monday's daily bars, not the week before.
        let flat = |time: &str, price| bar(time, [price; 4]);
        let daily = [
            flat("2024-02-02T00:00:00Z", 20.0),
            flat("2024-02-05T00:00:00Z", 50.0),
            flat("2024-02-06T00:00:00Z", 60.0),
            flat("2024-02-12T00:00:00Z", 120.0),
        ];
        for name in ["Europe/Berlin", "Asia/Tokyo"] {
            let zone = TimezoneId::named(name).unwrap();
            let midnight = |date: &str| {
                let date: chrono::NaiveDate = date.parse().unwrap();
                let time = crate::model::local_instant(zone.clone(), date.and_time(NaiveTime::MIN));
                Bar::new(time.unwrap(), 1.0, 1.0, 1.0, 1.0, 1.0)
            };
            let mut daily_clocks = vec![
                (Timeframe::Hour1, BarClock::new(Timeframe::Day1)),
                (Timeframe::Day1, BarClock::new(Timeframe::Day1)),
            ];
            #[cfg(feature = "widget")]
            daily_clocks.push((
                Timeframe::Day1,
                BarClock::new(Timeframe::Day1).with_trading_zone(zone.clone()),
            ));
            for (timeframe, clock) in daily_clocks {
                let (data, rows) = if timeframe == Timeframe::Day1 {
                    let dates = ["2024-02-05", "2024-02-06", "2024-02-12"];
                    (dates.map(midnight).to_vec(), [0..2, 2..3])
                } else {
                    let dates = ["2024-02-05", "2024-02-12"];
                    (dates.map(midnight).to_vec(), [0..1, 1..2])
                };
                let mut period = HigherIntervalCandles::new(Timeframe::Week1);
                period.set_bar_clock(&BarClock::new(timeframe).with_timezone(zone.clone()));
                period
                    .set_input("daily_based", InputValue::Toggle(true))
                    .unwrap();
                period.update_data(
                    &data,
                    0,
                    &[StudyData {
                        request: request.clone(),
                        bars: &daily,
                        clock,
                        instrument: None,
                        timeframe: Timeframe::Day1,
                        chart: None,
                    }],
                );
                let [first, second] = rows;
                check(
                    &period,
                    &[
                        (first.clone(), [50.0, 60.0, 50.0, 60.0]),
                        (second.clone(), [120.0; 4]),
                    ],
                );
                for (candle, range) in period.candles().iter().zip([first, second]) {
                    assert_eq!(candle.bar.time, data[range.start].time);
                }
            }
        }
    }

    /// The default study aggregates into the interval that follows the chart's, across a missing
    /// bar, a corrected historical bar rebuilds its period, and a new study turned to its chosen
    /// interval aggregates by month.
    #[test]
    fn automatic_intervals_follow_the_chart_interval() {
        let months = |count| Timeframe::Months(NonZeroU32::new(count).unwrap());
        // Chart interval, bar opens with one missing, and period opens.
        let rows: [(Timeframe, [&str; 4], &[&str]); 12] = [
            (
                Timeframe::Sec30,
                [
                    "2024-03-08T01:59:00Z",
                    "2024-03-08T01:59:30Z",
                    "2024-03-08T02:00:00Z",
                    "2024-03-08T02:01:00Z",
                ],
                &["2024-03-08T00:00:00Z", "2024-03-08T02:00:00Z"],
            ),
            // Seven seconds do not divide two hours: the bar from 01:59:56 runs past 02:00
            // and stays with the period it opens in.
            (
                Timeframe::Custom(NonZeroU64::new(7).unwrap()),
                [
                    "2024-03-08T01:59:42Z",
                    "2024-03-08T01:59:56Z",
                    "2024-03-08T02:00:03Z",
                    "2024-03-08T02:00:10Z",
                ],
                &["2024-03-08T00:00:00Z", "2024-03-08T02:00:00Z"],
            ),
            (
                Timeframe::Min15,
                [
                    "2024-03-08T23:30:00Z",
                    "2024-03-08T23:45:00Z",
                    "2024-03-09T00:00:00Z",
                    "2024-03-09T00:30:00Z",
                ],
                &["2024-03-08T00:00:00Z", "2024-03-09T00:00:00Z"],
            ),
            // Friday and Sunday, then Monday and Tuesday.
            (
                Timeframe::Day1,
                [
                    "2024-03-08T00:00:00Z",
                    "2024-03-10T00:00:00Z",
                    "2024-03-11T00:00:00Z",
                    "2024-03-12T00:00:00Z",
                ],
                &["2024-03-04T00:00:00Z", "2024-03-11T00:00:00Z"],
            ),
            // The two days from Sunday 10 March end in the next week and stay with the week they
            // open in.
            (
                Timeframe::Custom(NonZeroU64::new(172_800).unwrap()),
                [
                    "2024-03-08T00:00:00Z",
                    "2024-03-10T00:00:00Z",
                    "2024-03-12T00:00:00Z",
                    "2024-03-16T00:00:00Z",
                ],
                &["2024-03-04T00:00:00Z", "2024-03-11T00:00:00Z"],
            ),
            // The week of 29 January ends in February and stays with the month it opens in.
            (
                Timeframe::Week1,
                [
                    "2024-01-22T00:00:00Z",
                    "2024-01-29T00:00:00Z",
                    "2024-02-05T00:00:00Z",
                    "2024-02-19T00:00:00Z",
                ],
                &["2024-01-01T00:00:00Z", "2024-02-01T00:00:00Z"],
            ),
            (
                Timeframe::Month1,
                [
                    "2024-02-01T00:00:00Z",
                    "2024-03-01T00:00:00Z",
                    "2024-04-01T00:00:00Z",
                    "2024-06-01T00:00:00Z",
                ],
                &["2024-01-01T00:00:00Z", "2024-04-01T00:00:00Z"],
            ),
            // Thirty days are shorter than a month: 1 and 31 January share January.
            (
                Timeframe::Custom(NonZeroU64::new(30 * 86_400).unwrap()),
                [
                    "2025-01-01T00:00:00Z",
                    "2025-01-31T00:00:00Z",
                    "2025-05-01T00:00:00Z",
                    "2025-05-31T00:00:00Z",
                ],
                &["2025-01-01T00:00:00Z", "2025-05-01T00:00:00Z"],
            ),
            // Ninety days are shorter than three months: each bar opens its own quarter.
            (
                Timeframe::Custom(NonZeroU64::new(90 * 86_400).unwrap()),
                [
                    "2024-10-03T00:00:00Z",
                    "2025-01-01T00:00:00Z",
                    "2025-04-01T00:00:00Z",
                    "2025-09-28T00:00:00Z",
                ],
                &[
                    "2024-10-01T00:00:00Z",
                    "2025-01-01T00:00:00Z",
                    "2025-04-01T00:00:00Z",
                    "2025-07-01T00:00:00Z",
                ],
            ),
            (
                months(3),
                [
                    "2023-07-01T00:00:00Z",
                    "2023-10-01T00:00:00Z",
                    "2024-01-01T00:00:00Z",
                    "2024-07-01T00:00:00Z",
                ],
                &["2023-01-01T00:00:00Z", "2024-01-01T00:00:00Z"],
            ),
            // A twelve-month bar is its own period.
            (
                months(12),
                [
                    "2021-01-01T00:00:00Z",
                    "2022-01-01T00:00:00Z",
                    "2023-01-01T00:00:00Z",
                    "2025-01-01T00:00:00Z",
                ],
                &[
                    "2021-01-01T00:00:00Z",
                    "2022-01-01T00:00:00Z",
                    "2023-01-01T00:00:00Z",
                    "2025-01-01T00:00:00Z",
                ],
            ),
            // No automatic interval is longer than a chart of more than twelve months.
            (
                months(18),
                [
                    "2021-01-01T00:00:00Z",
                    "2022-07-01T00:00:00Z",
                    "2024-01-01T00:00:00Z",
                    "2027-01-01T00:00:00Z",
                ],
                &[
                    "2021-01-01T00:00:00Z",
                    "2022-07-01T00:00:00Z",
                    "2024-01-01T00:00:00Z",
                    "2027-01-01T00:00:00Z",
                ],
            ),
        ];
        // The third bar closes where it opens, which counts as up.
        let ohlc = [
            [10.0, 14.0, 9.0, 12.0],
            [12.0, 13.0, 7.0, 8.0],
            [8.0, 15.0, 8.0, 8.0],
            [8.0, 11.0, 6.0, 10.0],
        ];
        for (source, times, opens) in rows {
            let mut data: Vec<_> = times
                .iter()
                .zip(ohlc)
                .map(|(time, [o, h, l, c])| Bar::new(time.parse().unwrap(), o, h, l, c, 1.0))
                .collect();
            let mut study = crate::studies::IndicatorFactory::new()
                .create("Higher Interval Candles")
                .unwrap();
            study.set_timeframe(source);
            study.calculate(&data);
            // Two bars fold into a period: first open, highest high, lowest low, last close.
            let paired = opens.len() == 2;
            let mut expected = if paired {
                vec![[10.0, 14.0, 7.0, 8.0], [8.0, 15.0, 6.0, 10.0]]
            } else {
                ohlc.to_vec()
            };
            let check = |study: &dyn Indicator, expected: &[[f64; 4]]| {
                let size = if paired { 2 } else { 1 };
                assert_eq!(study.candles().len(), opens.len(), "{source}");
                for (n, candle) in study.candles().iter().enumerate() {
                    let bar = &candle.bar;
                    assert_eq!(bar.time, opens[n].parse::<DateTime<Utc>>().unwrap());
                    assert_eq!(candle.bars, n * size..(n + 1) * size, "{source}");
                    assert_eq!(
                        [bar.open, bar.high, bar.low, bar.close],
                        expected[n],
                        "{source} period {n}"
                    );
                    let plot = usize::from(expected[n][3] < expected[n][0]);
                    for i in candle.bars.clone() {
                        assert_eq!(study.values().value(plot, i), Some(expected[n][3]));
                        assert_eq!(study.values().value(1 - plot, i), None, "{source} bar {i}");
                    }
                }
            };
            check(study.as_ref(), &expected);
            data[1] = Bar::new(data[1].time, 12.0, 16.0, 11.0, 13.0, 1.0);
            study.update(&data, 1);
            if paired {
                expected[0] = [10.0, 16.0, 9.0, 13.0];
            } else {
                expected[1] = [12.0, 16.0, 11.0, 13.0];
            }
            check(study.as_ref(), &expected);
            // A new study chooses one month, "1M", when Automatic is turned off.
            let interval = study
                .inputs()
                .into_iter()
                .find(|input| input.id == "interval")
                .unwrap();
            assert!(matches!(interval.kind, InputKind::Timeframe));
            assert_eq!(
                interval.value,
                InputValue::Timeframe(Some(Timeframe::Month1)),
                "{source}"
            );
            assert_eq!(interval.default, interval.value, "{source}");
            study
                .set_input("auto_interval", InputValue::Toggle(false))
                .unwrap();
            study.calculate(&data);
            // Each bar joins the UTC month it opens in; a chart longer than a month has none, a
            // monthly chart has one per bar.
            let month = |time: DateTime<Utc>| {
                NaiveDate::from_ymd_opt(time.year(), time.month(), 1)
                    .unwrap()
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
                    .and_utc()
            };
            let mut months: Vec<_> = data.iter().map(|bar| month(bar.time)).collect();
            months.dedup();
            if source.duration_ms() > Timeframe::Month1.duration_ms() {
                months.clear();
            }
            let opens: Vec<_> = study.candles().iter().map(|c| c.bar.time).collect();
            assert_eq!(opens, months, "{source}");
            // The chart's own interval, chosen or followed, draws a candle per bar; the listed
            // intervals' bars open on their own periods.
            if !Timeframe::all().contains(&source) {
                continue;
            }
            for own in [Some(source), None] {
                study
                    .set_input("interval", InputValue::Timeframe(own))
                    .unwrap();
                study.calculate(&data);
                assert_eq!(study.candles().len(), data.len(), "{source} {own:?}");
                let ohlc = |bar: &Bar| [bar.open, bar.high, bar.low, bar.close];
                for (n, (candle, bar)) in study.candles().iter().zip(&data).enumerate() {
                    assert_eq!(candle.bars, n..n + 1, "{source}");
                    assert_eq!(candle.bar.time, bar.time, "{source} period {n}");
                    assert_eq!(ohlc(&candle.bar), ohlc(bar), "{source} period {n}");
                }
            }
        }
    }

    #[test]
    fn daily_candles_cover_session_gaps_and_replace_the_forming_period() {
        let clock = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
        let instrument = Instrument::new("OVERNIGHT")
            .with_time_zone(TimezoneId::named("America/New_York").unwrap())
            .with_session(Session::new([SessionWindow::new(
                [Weekday::Fri, Weekday::Mon, Weekday::Tue],
                clock(18),
                clock(17),
            )]));
        let bar =
            |time: &str, [o, h, l, c]: [f64; 4]| Bar::new(time.parse().unwrap(), o, h, l, c, 1.0);
        let mut data = vec![
            bar("2024-03-07T23:00:00Z", [17.0, 18.0, 9.0, 12.0]),
            bar("2024-03-08T02:00:00Z", [12.0, 15.0, 11.0, 14.0]),
            bar("2024-03-08T21:00:00Z", [14.0, 16.0, 10.0, 11.0]),
            // A weekend gap and the spring clock change precede the next session.
            bar("2024-03-10T22:00:00Z", [11.0, 12.0, 7.0, 8.0]),
            bar("2024-03-11T03:00:00Z", [8.0, 10.0, 6.0, 9.0]),
            // Tuesday is still forming, with only its first hourly bar available.
            bar("2024-03-11T22:00:00Z", [9.0, 11.0, 8.0, 10.0]),
        ];
        let mut study = crate::studies::IndicatorFactory::new()
            .create("Higher Interval Candles")
            .unwrap();
        study.set_timeframe(Timeframe::Hour1);
        study.set_instrument(Some(&instrument));
        study.calculate(&data);
        let check = |study: &dyn Indicator, expected: &[[f64; 4]]| {
            assert_eq!(study.candles().len(), 3);
            assert_eq!(study.values().len(), expected.len());
            for (i, expected) in expected.iter().enumerate() {
                let candle = study
                    .candles()
                    .iter()
                    .find(|c| c.bars.contains(&i))
                    .unwrap();
                let bar = &candle.bar;
                assert_eq!(
                    [bar.open, bar.high, bar.low, bar.close],
                    *expected,
                    "source bar {i}"
                );
                assert_eq!(study.values().value(candle.plot, i), Some(bar.close));
            }
        };
        let mut expected = vec![[17.0, 18.0, 9.0, 11.0]; 3];
        expected.extend([[11.0, 12.0, 6.0, 9.0]; 2]);
        expected.push([9.0, 11.0, 8.0, 10.0]);
        check(study.as_ref(), &expected);
        assert_eq!(
            study
                .candles()
                .iter()
                .map(|c| c.bar.time.to_rfc3339())
                .collect::<Vec<_>>(),
            [
                "2024-03-08T00:00:00+00:00",
                "2024-03-11T00:00:00+00:00",
                "2024-03-12T00:00:00+00:00"
            ]
        );
        // Correct the forming bar from up to down; neither an old high nor an up output survives.
        data[5] = bar("2024-03-11T22:00:00Z", [9.0, 10.0, 5.0, 6.0]);
        study.update(&data, 5);
        expected[5] = [9.0, 10.0, 5.0, 6.0];
        check(study.as_ref(), &expected);
        assert_eq!(study.values().value(0, 5), None);
        data.push(bar("2024-03-11T23:00:00Z", [6.0, 12.0, 4.0, 11.0]));
        study.update(&data, 6);
        expected[5] = [9.0, 12.0, 4.0, 11.0];
        expected.push(expected[5]);
        check(study.as_ref(), &expected);
        assert_eq!(study.values().value(1, 5), None);
        #[cfg(feature = "widget")]
        {
            use crate::chart::coords::ChartMapping;
            use crate::chart::rendering::{IndicatorRenderer, RenderContext};
            use crate::scales::{PriceMap, PriceRange, PriceScaleMode, PriceTransform};
            use crate::studies::ConfiguredStudy;
            use egui::{Pos2, Rect, Shape};
            let mut options = crate::config::ChartOptions::default();
            options.time_scale.timezone =
                crate::scales::TimezoneMode::Timezone("Asia/Tokyo".parse().unwrap());
            let mut chart = crate::widget::ChartBuilder::new()
                .with_chart_options(options)
                .build();
            chart.set_timeframe(Timeframe::Day1);
            chart.set_instrument(Some(
                Instrument::new("TOKYO").with_time_zone(TimezoneId::named("Asia/Tokyo").unwrap()),
            ));
            let monday = Bar::new(
                "2024-03-10T15:00:00Z".parse().unwrap(),
                10.0,
                13.0,
                9.0,
                12.0,
                1.0,
            );
            chart.set_data(crate::widget::SeriesId::MAIN, vec![monday.clone()]);
            let id = chart.add_indicator(Box::new(HigherIntervalCandles::new(Timeframe::Week1)));
            assert_eq!(
                chart
                    .indicators()
                    .find(|(candidate, _)| *candidate == id)
                    .unwrap()
                    .1
                    .candles()[0]
                    .bar
                    .time,
                monday.time
            );
            // Three hourly centres are 59, 99 and 139; the period covers x=41..157.
            // A linear 0..20 map places O=10 at y=50 and C=15 at y=25.
            let start: chrono::DateTime<chrono::Utc> = "2024-03-08T00:00:00Z".parse().unwrap();
            let bars: Vec<_> = (0..3)
                .map(|i| {
                    Bar::new(
                        start + chrono::TimeDelta::hours(i),
                        10.0,
                        18.0,
                        2.0,
                        15.0,
                        1.0,
                    )
                })
                .collect();
            for (mode, inverted, calculation, y_open, y_close, y_high, y_low) in [
                (
                    PriceScaleMode::Normal,
                    false,
                    2,
                    50.0_f32,
                    25.0_f32,
                    10.0,
                    90.0,
                ),
                (PriceScaleMode::Normal, true, 2, 50.0, 75.0, 90.0, 10.0),
                (PriceScaleMode::Normal, false, 0, 10.0, 90.0, 10.0, 90.0),
                // log10(1)..log10(100): O=10 is halfway, C=15 at 100-50*log10(15).
                (
                    PriceScaleMode::Logarithmic,
                    false,
                    2,
                    50.0,
                    41.195435,
                    37.236374,
                    84.9485,
                ),
            ] {
                let mut study = ConfiguredStudy::new(Box::new(HigherIntervalCandles::default()));
                study.set_timeframe(Timeframe::Hour1);
                study
                    .set_input("calculation", InputValue::Choice(calculation))
                    .unwrap();
                // OHLC as a body and wick, as studies saved before it drew two boxes.
                study
                    .set_input("ohlc_wick", InputValue::Toggle(calculation == 2))
                    .unwrap();
                study.calculate(&bars);
                let mut settings = study.settings();
                settings.plots[0].color = Color32::BLUE;
                settings.plot_variants[0][0].color = Color32::RED;
                study.apply_settings(&[], settings).unwrap();
                let mut state =
                    crate::studies::ChartState::new(crate::model::BarData::from_bars(bars.clone()));
                state.time_scale_mut().set_width(40.0);
                state.time_scale_mut().set_bar_spacing(40.0);
                state.time_scale_mut().set_right_offset(0.0);
                assert_eq!(state.visible_range(), (2, 3));
                state.price_scale_mut().options_mut().mode = mode;
                let (transform, _) = state.fit_price_scale_with_series(
                    [&study as &dyn Indicator],
                    None,
                    false,
                    None,
                    None,
                    std::iter::empty(),
                    std::iter::empty(),
                );
                let fitted = state.price_scale().range();
                assert!(
                    transform.to_price(fitted.min) <= 2.0 && transform.to_price(fitted.max) >= 18.0,
                    "the visible portion of a period must fit its complete wick"
                );
                let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(200.0, 100.0));
                let range = if mode == PriceScaleMode::Normal {
                    PriceRange::new(0.0, 20.0)
                } else {
                    PriceRange::new(0.0, 100.0_f64.ln())
                };
                let price = PriceMap::new(
                    PriceTransform { mode, base: 1.0 },
                    range,
                    0.0,
                    100.0,
                    inverted,
                );
                let coords = ChartMapping::new(rect, 40.0, 0, 3, 0.0, price);
                let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                    IndicatorRenderer::render_study(
                        &RenderContext::new(ui.painter(), rect),
                        &study,
                        &bars,
                        0,
                        &price,
                        &coords,
                    );
                });
                let body = output.shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::Rect(body) if body.stroke.color == Color32::BLUE => {
                        Some((body.rect, body.fill))
                    }
                    _ => None,
                });
                let wick = output.shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::LineSegment { points, stroke } if stroke.color == Color32::BLUE => {
                        Some(*points)
                    }
                    _ => None,
                });
                output.drop_without_applying_deltas();
                let (body, fill) = body.expect("period body must replace the close-price line");
                assert_eq!(fill, Color32::RED);
                if calculation == 0 {
                    assert!(wick.is_none(), "a range box has no wick");
                } else {
                    let wick = wick.expect("period wick");
                    for (actual, expected) in
                        [(wick[0].x, 99.0), (wick[0].y, y_high), (wick[1].y, y_low)]
                    {
                        assert!((actual - expected).abs() < 0.001);
                    }
                }
                for (actual, expected) in [
                    (body.left(), 41.0),
                    (body.right(), 157.0),
                    (body.top(), y_open.min(y_close)),
                    (body.bottom(), y_open.max(y_close)),
                ] {
                    assert!(
                        (actual - expected).abs() < 0.001,
                        "{mode:?}, inverted {inverted}: {actual} != {expected}"
                    );
                }
            }
        }
    }

    /// The intraday periods keep to the hours of the chart's clock: extended hours without the
    /// overnight session count from the 04:00 pre-market open, not from 20:00 the day before.
    #[test]
    fn intraday_periods_keep_to_the_chart_hours() {
        use chrono::Weekday::*;
        let at = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let days = [Mon, Tue, Wed, Thu, Fri];
        let session = Session::new([SessionWindow::new(days, at(9, 30), at(16, 0))])
            .with_extended_windows([
                SessionWindow::new(days, at(4, 0), at(9, 30)),
                SessionWindow::new(days, at(16, 0), at(20, 0)),
            ])
            .with_overnight_windows([SessionWindow::new(days, at(20, 0), at(4, 0))]);
        let instrument = Instrument::new("OVERNIGHT")
            .with_time_zone(TimezoneId::utc())
            .with_session(session.clone());
        let data: Vec<Bar> = ["04:00", "04:44", "04:45", "05:30", "10:00", "19:59"]
            .into_iter()
            .map(|time| {
                let time = format!("2024-03-11T{time}:00Z").parse().unwrap();
                Bar::new(time, 1.0, 1.0, 1.0, 1.0, 1.0)
            })
            .collect();
        let min45: Timeframe = "45min".parse().unwrap();
        // Chart hours, study input and the resulting 45-minute opens.
        type Row = ((bool, bool), bool, &'static [&'static str]);
        let rows: [Row; 6] = [
            (
                (true, false),
                true,
                &["04:00", "04:45", "05:30", "10:00", "19:45"],
            ),
            ((true, false), false, &["09:30"]),
            ((false, false), true, &["09:30"]),
            ((false, false), false, &["09:30"]),
            (
                (true, true),
                true,
                &["03:30", "04:15", "05:00", "09:30", "19:15"],
            ),
            ((true, true), false, &["09:30"]),
        ];
        let mut study = HigherIntervalCandles::new(min45);
        study.set_instrument(Some(&instrument));
        for ((extended, overnight), input, expected) in rows {
            study
                .set_input("extended_hours", InputValue::Toggle(input))
                .unwrap();
            study.set_bar_clock(&BarClock::new(Timeframe::Min1).with_session_hours(
                TimezoneId::utc(),
                session.clone(),
                extended,
                overnight,
            ));
            study.calculate(&data);
            let opens: Vec<_> = study.candles().iter().map(|c| c.bar.time).collect();
            let expected: Vec<DateTime<Utc>> = expected
                .iter()
                .map(|time| format!("2024-03-11T{time}:00Z").parse().unwrap())
                .collect();
            assert_eq!(opens, expected, "{extended} {overnight} {input}");
        }
    }
}
