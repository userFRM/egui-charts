use super::anchor_period::ExchangeDays;
use crate::model::{Bar, Instrument, LineStyle, Timeframe};
use crate::studies::palette;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, PlotStyle, PlotType, StudyData, StudyDataRequest,
};
use chrono::{DateTime, Duration, Months, NaiveDate, NaiveTime, Utc};
use egui::Color32;
use std::collections::VecDeque;

/// The bar price a 52-week extreme is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Close,
    High,
    Low,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::High => "High",
            Self::Low => "Low",
        }
    }
    fn price(self, bar: &Bar) -> f64 {
        match self {
            Self::Close => bar.close,
            Self::High => bar.high,
            Self::Low => bar.low,
        }
    }
}

/// High source choices in saved order.
const HIGH_SOURCES: [Source; 2] = [Source::Close, Source::High];
/// Low source choices in saved order.
const LOW_SOURCES: [Source; 2] = [Source::Close, Source::Low];
/// Colour of both 52-week levels, `#5D606B`.
const LEVEL_GREY: Color32 = Color32::from_rgb(93, 96, 107);

/// A bar's own time and the earliest time within 52 weeks of it, the window of `Week52HighLow`
/// and of 52 Week High/Low studies saved before the calendar year.
fn weeks(bar: &Bar) -> [DateTime<Utc>; 2] {
    let start = bar.time.checked_sub_signed(Duration::weeks(52));
    [bar.time, start.unwrap_or(DateTime::<Utc>::MIN_UTC)]
}

/// Midnight UTC of `date` and of the same date a year earlier, 28 February for 29 February: the
/// first date of its one-year window.
fn year(date: NaiveDate) -> [DateTime<Utc>; 2] {
    let earlier = date
        .checked_sub_months(Months::new(12))
        .unwrap_or(NaiveDate::MIN);
    [date, earlier].map(|date| date.and_time(NaiveTime::MIN).and_utc())
}

/// Close position in the high-low range over the inclusive last 364 days.
///
/// `(close - lowest_low) / (highest_high - lowest_low) * 100`, or 50 for a flat range.
/// Bars before 52 weeks of history have no value, regardless of the bar interval.
#[derive(Clone, Debug)]
pub struct Week52HighLow {
    values: IndicatorValues,
    state: State,
    colors: Vec<Color32>,
    visible: bool,
}

impl Week52HighLow {
    /// Create a 52-week high/low percentage study.
    pub fn new() -> Self {
        Self {
            values: IndicatorValues::new(),
            state: State::default(),
            colors: vec![palette::PINK],
            visible: true,
        }
    }
}

impl Default for Week52HighLow {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for Week52HighLow {
    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Percent
    }

    fn name(&self) -> &str {
        "52W HL%"
    }

    fn desc(&self) -> &str {
        "52-Week High/Low Percentage - Close position within the last 364 days"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.state.run(
            data,
            from,
            &mut self.values,
            [Source::High, Source::Low],
            |bar| [bar.high, bar.low, bar.close].iter().all(|x| x.is_finite()),
            weeks,
            |bar, high, low| {
                IndicatorValue::Single(if high == low {
                    50.0
                } else {
                    (bar.close - low) / (high - low) * 100.0
                })
            },
        );
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.clone()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.colors = colors;
        }
    }

    fn is_overlay(&self) -> bool {
        false
    }

    fn draws_only_plots(&self) -> bool {
        true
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
        vec!["52W HL%".to_string()]
    }
}

/// The current 52-week high and low as two horizontal levels across the chart: the highest
/// chosen high price and the lowest chosen low price, closes by default, over the year up to the
/// latest bar with usable prices, from the same date a year earlier (28 February for 29 February)
/// to that bar's date, both included. On charts of bars shorter than a day it reads the chart
/// symbol's daily bars, requested back a year from the latest trading date in the exchange time
/// zone, and moves with their live updates; other charts read their own bars by the date each
/// carries. Every bar holds those two levels, and a new extreme moves them on every bar. Before a
/// year of history no bar has a value. Older saves retain the bars' highs and lows, their own
/// plot styles, and through the hidden `original_calculation` input the inclusive 364 days of
/// the chart's own bars.
#[derive(Clone, Debug)]
pub struct Week52HighLowLevels {
    high_source: Source,
    low_source: Source,
    values: IndicatorValues,
    /// Each bar's own window extremes, from which the current pair is read.
    rolling: IndicatorValues,
    /// The pair every bar of `values` holds, if any.
    current: Option<[f64; 2]>,
    state: State,
    colors: Vec<Color32>,
    visible: bool,
    /// Studies saved before the calendar year keep 52 weeks of the chart's own bars.
    original_calculation: bool,
    /// The chart's interval: daily bars are read below one day.
    timeframe: Option<Timeframe>,
    /// The instrument's time zone and session, which date the chart's intraday bars.
    days: ExchangeDays,
    /// Trading date of the chart's last bar, from which the daily history reaches back a year
    /// until daily bars arrive.
    chart_end: Option<NaiveDate>,
    /// Date of the latest usable daily bar, from which the daily history reaches back a year.
    daily_end: Option<NaiveDate>,
}

impl Week52HighLowLevels {
    /// Create a 52-week high and low study.
    pub fn new() -> Self {
        Self {
            high_source: Source::Close,
            low_source: Source::Close,
            values: IndicatorValues::new(),
            rolling: IndicatorValues::new(),
            current: None,
            state: State::default(),
            colors: vec![LEVEL_GREY; 2],
            visible: true,
            original_calculation: false,
            timeframe: None,
            days: ExchangeDays::default(),
            chart_end: None,
            daily_end: None,
        }
    }

    /// The chart symbol's daily bars, read on charts of bars shorter than a day.
    fn daily_request(&self) -> Option<StudyDataRequest> {
        let intraday = self
            .timeframe
            .is_some_and(|timeframe| timeframe.duration_ms() < Timeframe::Day1.duration_ms());
        (intraday && !self.original_calculation).then(|| StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        })
    }
}

impl Default for Week52HighLowLevels {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for Week52HighLowLevels {
    crate::studies::inputs::study_inputs!(self;
        high_source: choice("High source", HIGH_SOURCES),
        low_source: choice("Low source", LOW_SOURCES),
        original_calculation: toggle("Original 52-week window") if original_calculation in Vec::new()
    ; {});

    fn name(&self) -> &str {
        "52W High/Low"
    }

    fn desc(&self) -> &str {
        "52-Week High/Low - Current chosen price extremes of the past year"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }
    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.timeframe = Some(timeframe);
    }

    /// The exchange time zone and session date the chart's last bar, which sets how far back
    /// daily bars are read.
    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        self.days.set(instrument)
    }

    fn data_requests(&self) -> Vec<StudyDataRequest> {
        self.daily_request().into_iter().collect()
    }

    /// A year before the latest daily bar, or before the chart's last trading date until daily
    /// bars arrive.
    fn data_start(&self, request: &StudyDataRequest) -> Option<DateTime<Utc>> {
        (Some(request) == self.daily_request().as_ref())
            .then_some(self.daily_end.or(self.chart_end))
            .flatten()
            .map(|date| year(date)[1])
    }

    fn requests_allow_other_intervals(&self) -> bool {
        true
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.update_data(data, from, &[]);
    }

    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        let prices = [self.high_source, self.low_source];
        let usable = |bar: &Bar| prices.iter().all(|source| source.price(bar).is_finite());
        let pair = |_: &Bar, high, low| IndicatorValue::Multiple(vec![high, low]);
        let original = self.original_calculation;
        let current = match self.daily_request() {
            Some(request) => {
                self.chart_end = data.last().map(|bar| self.days.day(bar, false));
                // A nonzero `from` keeps the same daily bars: only new chart bars are filled.
                if from == 0 || self.rolling.is_empty() {
                    let daily = sources
                        .iter()
                        .find(|source| source.request == request)
                        .map_or(&[][..], |source| source.bars);
                    let reach = |bar: &Bar| year(bar.time.date_naive());
                    self.state
                        .run(daily, 0, &mut self.rolling, prices, usable, reach, pair);
                    let at = daily.iter().rposition(usable);
                    self.daily_end = at.map(|at| daily[at].time.date_naive());
                    at.and_then(|at| Some([self.rolling.value(0, at)?, self.rolling.value(1, at)?]))
                } else {
                    self.current
                }
            }
            None => {
                let reach = |bar: &Bar| {
                    if original {
                        weeks(bar)
                    } else {
                        year(bar.time.date_naive())
                    }
                };
                self.state
                    .run(data, from, &mut self.rolling, prices, usable, reach, pair);
                // The window of the latest bar with usable prices sets both levels on every bar.
                data.iter()
                    .rposition(usable)
                    .and_then(|at| Some([self.rolling.value(0, at)?, self.rolling.value(1, at)?]))
            }
        };
        let bits = |pair: Option<[f64; 2]>| pair.map(|pair| pair.map(f64::to_bits));
        if bits(current) != bits(self.current) {
            self.current = current;
            self.values.clear();
        }
        self.values.truncate(data.len());
        while self.values.len() < data.len() {
            self.values
                .push_lines(self.current.as_ref().map_or(&[][..], |pair| &pair[..]));
        }
    }
    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.clone()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (kept, color) in self.colors.iter_mut().zip(colors) {
            *kept = color;
        }
    }

    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(LEVEL_GREY),
            width: 2.0,
            pattern: LineStyle::Dotted,
            plot_type: PlotType::Line,
            visible: true,
        }
    }

    fn is_overlay(&self) -> bool {
        true
    }

    fn draws_only_plots(&self) -> bool {
        true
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
        vec!["52W High".to_string(), "52W Low".to_string()]
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    processed: usize,
    /// Calendar position of the first usable bar.
    first: Option<DateTime<Utc>>,
    /// Candidate extremes as bar index and calendar position, the best first.
    extremes: [VecDeque<(usize, DateTime<Utc>)>; 2],
}

impl State {
    fn run(
        &mut self,
        data: &[Bar],
        from: usize,
        values: &mut IndicatorValues,
        prices: [Source; 2],
        usable: impl Fn(&Bar) -> bool,
        reach: impl Fn(&Bar) -> [DateTime<Utc>; 2],
        output: impl Fn(&Bar, f64, f64) -> IndicatorValue,
    ) {
        let len = values.len();
        let from = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            *self = Self::default();
            0
        };
        values.truncate(from);
        // Commit completed bars only. Revisions of the developing bar leave the queues intact.
        for at in self.processed..data.len() {
            let bar = &data[at];
            let last = at + 1 == data.len();
            let value = if usable(bar) {
                let [position, start] = reach(bar);
                let first = self.first.unwrap_or(position);
                let mut range = [prices[0].price(bar), prices[1].price(bar)];
                for (line, queue) in self.extremes.iter_mut().enumerate() {
                    // The window includes its first position.
                    let expired = |&(_, at): &(usize, DateTime<Utc>)| at < start;
                    let price = |i: usize| prices[line].price(&data[i]);
                    let better = |a: f64, b: f64| if line == 0 { a > b } else { a < b };
                    if !last {
                        while queue.front().is_some_and(expired) {
                            queue.pop_front();
                        }
                        while queue
                            .back()
                            .is_some_and(|&(i, _)| !better(price(i), price(at)))
                        {
                            queue.pop_back();
                        }
                        queue.push_back((at, position));
                    }
                    let begin = queue.partition_point(expired);
                    if let Some(&(i, _)) = queue.get(begin)
                        && better(price(i), range[line])
                    {
                        range[line] = price(i);
                    }
                }
                if !last {
                    self.first = Some(first);
                }
                if first <= start {
                    output(bar, range[0], range[1])
                } else {
                    IndicatorValue::None
                }
            } else {
                IndicatorValue::None
            };
            if at >= from {
                values.push(value);
            }
            if !last {
                self.processed = at + 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BarClock, TimezoneId};
    use crate::studies::{ConfiguredStudy, InputValue, StudyTemplate};

    /// Asserts that every one of `len` bars holds `pair`, or that no bar has a value.
    fn assert_levels(study: &Week52HighLowLevels, len: usize, pair: Option<[f64; 2]>) {
        assert_eq!(study.values().len(), len);
        for at in 0..len {
            for line in 0..2 {
                let value = pair.map(|pair| pair[line]);
                assert_eq!(study.values().value(line, at), value, "bar {at}");
            }
        }
    }

    /// Bars at `time` (RFC 3339, or a date at 00:00 UTC) with every price at `close`.
    fn bars(rows: &[(&str, f64)]) -> Vec<Bar> {
        rows.iter()
            .map(|&(time, close)| {
                let time = time
                    .parse()
                    .unwrap_or_else(|_| format!("{time}T00:00:00Z").parse().unwrap());
                Bar::new(time, close, close, close, close, 1.0)
            })
            .collect()
    }

    /// Bars as (time, close) and the pair every bar then holds.
    type Year<'a> = (&'a [(&'a str, f64)], Option<[f64; 2]>);

    /// Each bar's window is the year of dates up to it, the same date a year earlier included
    /// (28 February for 29 February), and a value needs a full year of history.
    #[test]
    fn levels_cover_one_calendar_year() {
        let rows: [Year; 5] = [
            (
                &[
                    ("2024-01-01", 100.0),
                    ("2024-01-02", 200.0),
                    ("2024-12-31", 10.0),
                    ("2025-01-01", 11.0),
                ],
                Some([200.0, 10.0]),
            ),
            (
                &[
                    ("2024-02-28", 25.0),
                    ("2024-02-29", 50.0),
                    ("2025-02-28", 30.0),
                ],
                Some([50.0, 25.0]),
            ),
            (
                &[("2023-02-28", 70.0), ("2024-02-29", 60.0)],
                Some([70.0, 60.0]),
            ),
            (
                &[("2024-01-01T23:00:00Z", 100.0), ("2025-01-01", 11.0)],
                Some([100.0, 11.0]),
            ),
            (&[("2024-01-02", 5.0), ("2025-01-01", 6.0)], None),
        ];
        for (rows, pair) in rows {
            let mut study = Week52HighLowLevels::default();
            study.calculate(&bars(rows));
            assert_levels(&study, rows.len(), pair);
        }
    }

    /// On an intraday chart the study requests the symbol's daily bars from a year before the
    /// last trading date in the exchange time zone, shows that year's levels on every chart bar
    /// and follows a live daily bar.
    #[test]
    fn levels_read_daily_bars_on_intraday_charts() {
        let mut configured = ConfiguredStudy::new(Box::new(Week52HighLowLevels::default()));
        configured.set_timeframe(Timeframe::Min1);
        assert!(
            configured
                .inputs()
                .iter()
                .any(|input| input.id == "calculation_timeframe")
        );
        let daily = StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        let mut study = Week52HighLowLevels::default();
        study.set_timeframe(Timeframe::Min1);
        // New York in winter, also in builds without named time zones.
        let zone = TimezoneId::fixed_offset(-5 * 3600).unwrap();
        study.set_instrument(Some(&Instrument::new("NY").with_time_zone(zone)));
        assert_eq!(study.data_requests(), vec![daily.clone()]);
        // 03:00 to 04:39 UTC on 2 January, still 1 January in New York.
        let open: DateTime<Utc> = "2025-01-02T03:00:00Z".parse().unwrap();
        let minute = |at: i64| Bar::new(open + Duration::minutes(at), 50.0, 50.0, 50.0, 50.0, 1.0);
        let mut chart: Vec<Bar> = (0..100).map(minute).collect();
        study.update_data(&chart, 0, &[]);
        assert_levels(&study, 100, None);
        let year_before = "2024-01-01T00:00:00Z".parse().ok();
        assert_eq!(study.data_start(&daily), year_before);
        let days = bars(&[
            ("2024-01-01", 100.0),
            ("2024-01-02", 200.0),
            ("2024-12-31", 10.0),
            ("2025-01-01", 11.0),
        ]);
        let source = |bars| StudyData {
            request: daily.clone(),
            bars,
            clock: BarClock::new(Timeframe::Day1),
            instrument: None,
            timeframe: Timeframe::Day1,
            chart: None,
        };
        study.update_data(&chart, 0, &[source(&days)]);
        assert_levels(&study, 100, Some([200.0, 10.0]));
        chart.push(minute(100));
        study.update_data(&chart, 100, &[source(&days)]);
        assert_levels(&study, 101, Some([200.0, 10.0]));
        let live = [&days[..3], &bars(&[("2025-01-01", 5.0)])].concat();
        study.update_data(&chart, 0, &[source(&live)]);
        assert_levels(&study, 101, Some([200.0, 5.0]));
        study.set_timeframe(Timeframe::Day1);
        assert!(study.data_requests().is_empty());
        study.set_timeframe(Timeframe::Min1);
        study
            .set_input("original_calculation", InputValue::Toggle(true))
            .unwrap();
        assert!(study.data_requests().is_empty());
    }

    /// Every bar holds the current window extremes of the chosen sources, drawn as dotted grey
    /// levels; a new extreme moves the whole level and trailing whitespace keeps it.
    #[test]
    fn levels_span_the_chart_at_the_current_extremes() {
        let template = StudyTemplate::from_study(&Week52HighLowLevels::default());
        let level = PlotStyle {
            color: Color32::from_rgb(93, 96, 107),
            width: 2.0,
            pattern: LineStyle::Dotted,
            plot_type: PlotType::Line,
            visible: true,
        };
        assert_eq!(template.settings.plots, vec![level; 2]);
        let new = template.create().unwrap();
        for id in ["high_source", "low_source"] {
            assert_eq!(
                new.inputs().iter().find(|i| i.id == id).map(|i| &i.value),
                Some(&InputValue::Choice(0))
            );
        }
        let start: DateTime<Utc> = "2024-01-01T00:00:00Z".parse().unwrap();
        let bar = |(day, open, high, low, close)| {
            Bar::new(start + Duration::days(day), open, high, low, close, 1.0)
        };
        let assert_pair = |study: &Week52HighLowLevels, len: usize, pair: [f64; 2]| {
            assert_eq!(study.values().len(), len);
            for at in 0..len {
                for (line, value) in pair.into_iter().enumerate() {
                    assert_eq!(study.values().value(line, at), Some(value), "bar {at}");
                }
            }
        };
        for (high, low, calculated, appended) in [
            (0, 0, [14.0, 13.0], [14.0, 13.0]),
            (1, 1, [16.0, 8.0], [30.0, 8.0]),
            (1, 0, [16.0, 13.0], [30.0, 13.0]),
        ] {
            let mut bars = vec![
                bar((0, 10.0, 20.0, 5.0, 12.0)),
                bar((366, 11.0, 15.0, 8.0, 14.0)),
                bar((367, 13.0, 16.0, 9.0, 13.0)),
            ];
            let mut study = Week52HighLowLevels::default();
            study
                .set_input("high_source", InputValue::Choice(high))
                .unwrap();
            study
                .set_input("low_source", InputValue::Choice(low))
                .unwrap();
            study.calculate(&bars);
            assert_pair(&study, 3, calculated);
            bars.push(bar((368, 13.0, 30.0, 9.0, 13.0)));
            study.update(&bars, 3);
            assert_pair(&study, 4, appended);
            bars.push(Bar::whitespace(start + Duration::days(369)));
            study.update(&bars, 4);
            assert_pair(&study, 5, appended);
        }
    }
}
