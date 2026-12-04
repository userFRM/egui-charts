//! Percentage change over calendar periods, of the chart symbol and of the symbols it is
//! compared with.
//!
//! Each reference is the last finite close on or before the same trading date a period earlier,
//! a number of days, weeks, months or years. Month periods keep the day number and carry days past
//! the end of a shorter month into the next one, so 31 May less one month is 1 May. Year to date
//! starts from 1 January's close when the symbol's first bar that day opens at midnight, otherwise
//! from the latest close before it; on such a 1 January itself the change is 0. Dates
//! follow the instrument's trading calendar, as VWAP does. On every interval but one day the
//! study requests the symbol's daily bars. Below a day it takes the later of the daily close and
//! the chart's own close on or before each date, the daily close on the same date. On bars longer
//! than a day, which are dated by their first day, it measures from daily closes alone: each bar
//! counts as closed on the date of the last daily close inside it, and without daily bars a
//! period has no value. A connected feed loads those daily bars back to the oldest period's date,
//! five years before the latest with the default periods. A period that starts before a symbol's
//! first close is measured from that close, with its date, once the feed reports that no older
//! bars exist: the daily bars wherever they are requested, the chart's own bars on a daily chart.
//! While older bars may still load, and under the original calculation, it has no value, as does
//! a zero reference close.
//!
//! The table has a row for the chart symbol and one for each other symbol of the Symbol list,
//! whose daily bars the study requests on every interval and measures from that symbol's own
//! latest close, and a column for each period of the Timeframe list. The chart symbol's row keeps
//! its place in the Symbol list, and comes first when the list does not name it; with Include
//! chart symbol off, a listed chart symbol has a row of its own. The six plots keep the chart symbol's
//! standard periods. A new study compares `AAPL, NASDAQ:AMZN, EURUSD, ES1!, BTCUSD` over
//! `1W, 1M, 3M, 6M, 12M, YTD, 5Y` in a pane of its own, in a table at the middle centre, 100%
//! of that pane wide and 95% high, with falling changes in `#F23745`. The Timeframe list also
//! accepts `D`, `W`, `M` and `Y` for one unit, labelled `1D`, `1W`, `1M` and `1Y`. Older saves
//! keep requiring a count until Bare units mean one is enabled.
//!
//! A row is labelled with the description of its symbol's instrument when the host gives one,
//! and with the ticker otherwise. Each change is written in its sign's colour, the Positive
//! colour for no change, over a fill of that colour that runs from 90% transparency at no change
//! to 70% at Colour intensity cutoff (%) and beyond. A change without a value reads "No data".
//! Resting the pointer on a change shows the date of the close it is measured from. The table has
//! no caption and an empty corner; its headings and row labels sit on a grey fill, a row label
//! shows its full text while the pointer rests on it, and changes have no plus sign, as `21.62%`.

use super::anchor_period::ExchangeDays;
use crate::model::{Bar, Instrument, Timeframe};
use crate::scales::StudyFormat;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, PlotStyle, StudyCell, StudyData, StudyDataRequest,
    StudyTable, TablePosition,
};
use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, Utc};
use egui::Color32;

/// The standard periods: the plots, in this order.
const PERIODS: [(&str, Period); 6] = [
    ("1W", Period::Days(7)),
    ("1M", Period::Months(1)),
    ("3M", Period::Months(3)),
    ("6M", Period::Months(6)),
    ("YTD", Period::YearToDate),
    ("1Y", Period::Months(12)),
];

/// Behind each row's label and each heading.
pub(super) const LABEL_FILL: Color32 = Color32::from_rgba_unmultiplied_const(120, 123, 134, 51);
/// Behind a change without a value.
const MISSING_FILL: Color32 = Color32::from_rgba_unmultiplied_const(120, 123, 134, 26);

/// A calendar period a change is measured over.
#[derive(Clone, Copy, Debug)]
enum Period {
    /// The same date this many days earlier.
    Days(u64),
    /// The same day number this many months earlier, with days past a shorter month's end
    /// carried into the next month.
    Months(u32),
    /// 1 January of the date's year when the year opens at midnight, so that day itself reads
    /// no change, or the day before otherwise.
    YearToDate,
}

impl Period {
    /// The date the period starts from before `date`, or `None` before the calendar's start.
    fn target(self, date: NaiveDate, original: bool) -> Option<NaiveDate> {
        match self {
            Self::Days(days) => date.checked_sub_days(Days::new(days)),
            Self::Months(months) if original => {
                date.checked_sub_months(chrono::Months::new(months))
            }
            Self::Months(months) => {
                let month =
                    i64::from(date.year()) * 12 + i64::from(date.month0()) - i64::from(months);
                let year = i32::try_from(month.div_euclid(12)).ok()?;
                NaiveDate::from_ymd_opt(year, month.rem_euclid(12) as u32 + 1, 1)?
                    .checked_add_days(Days::new(u64::from(date.day0())))
            }
            Self::YearToDate if original => NaiveDate::from_ymd_opt(date.year(), 1, 1)
                .filter(|first| *first < date)
                .or_else(|| date.pred_opt()),
            Self::YearToDate => NaiveDate::from_ymd_opt(date.year(), 1, 1)?.pred_opt(),
        }
    }
}

/// Latest close's percentage change over calendar periods, of the chart symbol and of listed
/// symbols, shown as a table. The study opens in a pane of its own.
/// Older templates keep their calendar rules, caption, row order and signed percentages through
/// the Original calculation and table input; new studies use the defaults described above.
#[derive(Clone, Debug)]
pub struct Performance {
    original_calculation: bool,
    days: ExchangeDays,
    values: IndicatorValues,
    stepper: Stepper<State>,
    history: Vec<Close>,
    before_last_history: usize,
    intraday: bool,
    /// The chart interval, which decides whether daily bars are requested and whether the
    /// chart's own bars may start a period.
    timeframe: Option<Timeframe>,
    /// Finite closes of requested daily bars, in time order.
    daily: Vec<Close>,
    /// The oldest period start of any row, kept while the study is emptied for a recompute.
    oldest_target: Option<NaiveDate>,
    table: StudyTable,
    colors: [Color32; 6],
    visible: bool,
    /// The symbols to compare, separated by commas.
    symbols: String,
    /// Whether the chart symbol has a row of its own.
    include_chart_symbol: bool,
    /// The table's periods, separated by commas.
    periods: String,
    /// Whether a unit without a count denotes one unit; older saves keep counted periods.
    bare_periods: bool,
    positive_color: Color32,
    negative_color: Color32,
    /// The change, in percent, from which a cell takes its full colour.
    color_cutoff: f64,
    table_position: TablePosition,
    /// The table's width in percent of the pane, 0 to fit its cells.
    table_width: f64,
    /// The table's height in percent of the pane, 0 to fit its rows.
    table_height: f64,
    /// The chart symbol, which labels its row; empty on a chart without a symbol.
    chart_symbol: String,
    /// The chart instrument's description, which labels its row when given.
    chart_description: Option<String>,
    /// The compared symbols daily bars were last supplied or found missing for, in list order.
    compared: Vec<Compared>,
    /// Whether no chart bars older than those supplied remain, as last told through
    /// [`Indicator::set_history_complete`].
    chart_complete: bool,
    /// The requests whose histories hold no older bars, as last told.
    complete: Vec<StudyDataRequest>,
}

/// A finite close on its trading date.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Close {
    date: NaiveDate,
    value: f64,
    /// Whether its bar opened at 00:00 of `date`, the year-to-date boundary on 1 January.
    midnight: bool,
}

/// A compared symbol, the description its instrument gives, and the UTC date and finite close of
/// its daily bars, in time order.
#[derive(Clone, Debug)]
struct Compared {
    symbol: String,
    description: Option<String>,
    closes: Vec<Close>,
}

#[derive(Clone, Debug, Default)]
struct State {
    source: usize,
    previous_date: Option<NaiveDate>,
    intraday: bool,
    latest: [Option<f64>; 6],
}

impl Performance {
    /// Performance over the chart's loaded bars, and on every interval but one day over the daily
    /// bars the host supplies for [`Indicator::data_requests`], in UTC until an instrument is
    /// supplied.
    pub fn new() -> Self {
        Self {
            original_calculation: false,
            days: ExchangeDays::default(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            history: Vec::new(),
            before_last_history: 0,
            intraday: false,
            timeframe: None,
            daily: Vec::new(),
            oldest_target: None,
            table: StudyTable {
                omit_plus_sign: true,
                ..Default::default()
            },
            colors: [palette::BLUE; 6],
            visible: true,
            symbols: "AAPL, NASDAQ:AMZN, EURUSD, ES1!, BTCUSD".into(),
            include_chart_symbol: true,
            periods: "1W, 1M, 3M, 6M, 12M, YTD, 5Y".into(),
            bare_periods: true,
            positive_color: palette::UP,
            negative_color: Color32::from_rgb(242, 55, 69),
            color_cutoff: 10.0,
            table_position: TablePosition::MiddleCenter,
            table_width: 100.0,
            table_height: 95.0,
            chart_symbol: String::new(),
            chart_description: None,
            compared: Vec::new(),
            chart_complete: false,
            complete: Vec::new(),
        }
    }

    /// The chart symbol's daily bars, on every interval but one day, whose own bars are daily.
    fn daily_request(&self) -> Option<StudyDataRequest> {
        self.timeframe
            .filter(|timeframe| timeframe.duration_ms() != Timeframe::Day1.duration_ms())
            .map(|_| daily_bars(""))
    }

    /// Whether a chart symbol's period that starts before every close may start from the first
    /// close of its history: the daily bars wherever they are requested, else the chart's own
    /// bars, once that history is known to hold no older bars, and never under the original
    /// calculation.
    fn chart_whole(&self) -> bool {
        !self.original_calculation
            && match self.daily_request() {
                Some(request) => self.complete.contains(&request),
                None => self.chart_complete,
            }
    }

    /// Whether each chart bar spans more than a day. Such a bar is dated by its first day and
    /// closes at its end, so its periods are measured from daily closes alone.
    fn long_bars(&self) -> bool {
        self.timeframe
            .is_some_and(|timeframe| timeframe.duration_ms() > Timeframe::Day1.duration_ms())
    }

    /// The symbols of the Symbol list, each once, in list order.
    fn compared_symbols(&self) -> Vec<&str> {
        let mut symbols = Vec::new();
        for symbol in self.symbols.split(',').map(str::trim) {
            if !symbol.is_empty() && !symbols.contains(&symbol) {
                symbols.push(symbol);
            }
        }
        symbols
    }

    /// The oldest date a period starts from: the standard and listed periods before the chart
    /// symbol's latest close, and the listed periods before each compared symbol's own.
    fn oldest_start(&self) -> Option<NaiveDate> {
        let listed = table_periods(&self.periods, self.bare_periods);
        let mut starts = Vec::new();
        if let Some(&Close { date, .. }) = self.history.last() {
            starts.extend(
                PERIODS
                    .iter()
                    .map(|(_, period)| period.target(date, self.original_calculation)),
            );
            starts.extend(
                listed
                    .iter()
                    .map(|(_, period)| period.target(date, self.original_calculation)),
            );
        }
        for compared in &self.compared {
            if let Some(&Close { date, .. }) = compared.closes.last() {
                starts.extend(
                    listed
                        .iter()
                        .map(|(_, period)| period.target(date, self.original_calculation)),
                );
            }
        }
        starts.into_iter().flatten().min()
    }

    /// Fills the table from the latest closes: the listed symbols, including the chart symbol
    /// in its listed place or first when unlisted, labelled with its description when it has one,
    /// under a column for each listed period. Each change is written in its sign's colour over
    /// that colour at 10% opacity, growing to 30% at the cutoff, with the date of the close it is
    /// measured from, or from the first close of a whole history, as its tooltip; a change without
    /// a value reads "No data".
    fn fill_table(&mut self) {
        let periods = table_periods(&self.periods, self.bare_periods);
        let changes = |latest: Option<&Close>, histories: [&[Close]; 2], first: Option<Close>| {
            periods
                .iter()
                .map(|&(_, period)| {
                    latest.and_then(|close| {
                        change(
                            close.value,
                            close.date,
                            period,
                            histories,
                            first,
                            self.original_calculation,
                        )
                    })
                })
                .collect::<Vec<_>>()
        };
        let mut rows = Vec::new();
        let mut chart_row = self.include_chart_symbol.then(|| {
            let label = match &self.chart_description {
                Some(description) => description.clone(),
                None if self.chart_symbol.is_empty() => "Chart".to_owned(),
                None => self.chart_symbol.clone(),
            };
            let long = self.long_bars();
            let latest = self.history.last().map(|&close| Close {
                date: if long {
                    close_date(&self.daily, close.date, None)
                } else {
                    close.date
                },
                ..close
            });
            let own = if long { &[][..] } else { &self.history[..] };
            let first = if self.daily_request().is_some() {
                self.daily.first()
            } else {
                own.first()
            };
            let first = first.copied().filter(|_| self.chart_whole());
            (
                label,
                changes(latest.as_ref(), [own, &self.daily[..]], first),
            )
        });
        let listed = self.compared_symbols();
        if self.original_calculation || !listed.contains(&self.chart_symbol.as_str()) {
            rows.extend(chart_row.take());
        }
        for symbol in listed {
            // The chart symbol's row stands for a listed copy of it.
            if self.include_chart_symbol && symbol == self.chart_symbol {
                rows.extend(chart_row.take());
                continue;
            }
            // A listed symbol has its row before any daily bars are supplied for it.
            let supplied = self.compared.iter().find(|other| other.symbol == symbol);
            let label = supplied
                .and_then(|supplied| supplied.description.as_deref())
                .unwrap_or(symbol);
            let closes = supplied.map_or(&[][..], |supplied| &supplied.closes[..]);
            let first = closes.first().copied().filter(|_| {
                !self.original_calculation && self.complete.contains(&daily_bars(symbol))
            });
            rows.push((
                label.to_owned(),
                changes(closes.last(), [closes, &[]], first),
            ));
        }
        let table = &mut self.table;
        table.title = if self.original_calculation {
            "Performance".into()
        } else {
            String::new()
        };
        table.omit_plus_sign = !self.original_calculation;
        table.rows.clear();
        table.cell_colors.clear();
        table.cell_text_colors.clear();
        table.cell_tooltips.clear();
        for (label, values) in rows {
            let mut tooltips = vec![if self.original_calculation {
                String::new()
            } else {
                label.clone()
            }];
            let mut cells = vec![StudyCell::Text(label)];
            let mut fills = vec![LABEL_FILL];
            let mut text_colors = vec![None];
            for value in values {
                let Some((change, date)) = value else {
                    cells.push(StudyCell::Text("No data".into()));
                    fills.push(MISSING_FILL);
                    text_colors.push(None);
                    tooltips.push(String::new());
                    continue;
                };
                let color = if change < 0.0 {
                    self.negative_color
                } else {
                    self.positive_color
                };
                let reached = (change.abs() / self.color_cutoff).min(1.0);
                cells.push(StudyCell::Percent(Some(change)));
                fills.push(color.gamma_multiply((0.1 + 0.2 * reached) as f32));
                text_colors.push(Some(color));
                tooltips.push(date.format("%d %b %Y").to_string());
            }
            table.rows.push(cells);
            table.cell_colors.push(fills);
            table.cell_text_colors.push(text_colors);
            table.cell_tooltips.push(tooltips);
        }
        self.table.columns = std::iter::once(if self.original_calculation {
            "Symbol".to_owned()
        } else {
            String::new()
        })
        .chain(periods.into_iter().map(|(label, _)| label))
        .collect();
        self.table.heading_colors = if self.original_calculation {
            Vec::new()
        } else {
            vec![LABEL_FILL; self.table.columns.len()]
        };
        self.table.position = self.table_position;
        self.table.width = share(self.table_width);
        self.table.height = share(self.table_height);
        self.oldest_target = self.oldest_start().or(self.oldest_target);
    }
}

impl Default for Performance {
    fn default() -> Self {
        Self::new()
    }
}

/// The daily bars of `symbol`, the chart symbol when empty.
fn daily_bars(symbol: &str) -> StudyDataRequest {
    StudyDataRequest {
        symbol: symbol.into(),
        timeframe: Some(Timeframe::Day1),
        metric: None,
    }
}

/// The UTC date and finite close of each bar. Bars out of time order count as none supplied,
/// since the period lookup is a binary search.
fn closes(bars: &[Bar], instrument: Option<&Instrument>) -> Vec<Close> {
    let mut days = ExchangeDays::default();
    days.set(instrument);
    let closes: Vec<_> = bars
        .iter()
        .filter(|bar| bar.close.is_finite())
        .map(|bar| Close {
            date: bar.time.date_naive(),
            value: bar.close,
            midnight: days.opens_at_midnight(bar),
        })
        .collect();
    if closes.is_sorted_by_key(|close| close.date) {
        closes
    } else {
        Vec::new()
    }
}

/// The date of the close of a chart bar longer than a day, dated `date`, whose next bar is
/// dated `next`: the last daily close from `date` up to `next`, or `date` without one.
fn close_date(daily: &[Close], date: NaiveDate, next: Option<NaiveDate>) -> NaiveDate {
    let end = next.map_or(daily.len(), |next| {
        daily.partition_point(|close| close.date < next)
    });
    daily[..end]
        .last()
        .map(|close| close.date)
        .filter(|day| *day >= date)
        .unwrap_or(date)
}

/// The trimmed description of `instrument`, or `None` when it has none or a blank one.
fn description(instrument: Option<&Instrument>) -> Option<String> {
    let description = instrument?.description.as_deref()?.trim();
    (!description.is_empty()).then(|| description.to_owned())
}

/// The percentage change to `close` on `date` from the latest close on or before the start of
/// `period` in either history, the second one's on the same date, and the date of that close;
/// `None` without such a close, from a zero close or when the change is not finite. `first`, the
/// first close of a history known to hold no older bars, starts a period that begins before every
/// close of both histories, when it lies on or before `date`.
fn change(
    close: f64,
    date: NaiveDate,
    period: Period,
    histories: [&[Close]; 2],
    first: Option<Close>,
    original: bool,
) -> Option<(f64, NaiveDate)> {
    let mut target = period.target(date, original)?;
    if !original && matches!(period, Period::YearToDate) {
        let first = target.succ_opt()?;
        let midnight = histories.iter().any(|history| {
            let at = history.partition_point(|close| close.date < first);
            history
                .get(at)
                .is_some_and(|close| close.date == first && close.midnight)
        });
        if midnight {
            if first == date {
                return Some((0.0, date));
            }
            target = first;
        }
    }
    // `max_by_key` keeps the last of equal dates.
    let reference = histories
        .into_iter()
        .filter_map(|history| {
            let at = history.partition_point(|close| close.date <= target);
            at.checked_sub(1).map(|at| history[at])
        })
        .max_by_key(|close| close.date)
        .or(first.filter(|first| first.date <= date))?;
    let change = 100.0 * (close - reference.value) / reference.value;
    (reference.value != 0.0 && change.is_finite()).then_some((change, reference.date))
}

/// The periods of a list such as "1W, 3M, YTD, 2Y", in any case: a positive count of days (D),
/// weeks (W), months (M) or years (Y), labelled by the count and the upper-case unit, or YTD.
/// With `bare_periods`, an omitted count means one unit. Entries it cannot read, and repeats
/// of a label, are skipped.
fn table_periods(list: &str, bare_periods: bool) -> Vec<(String, Period)> {
    let mut periods: Vec<(String, Period)> = Vec::new();
    for entry in list.split(',') {
        let entry = entry.trim().to_ascii_uppercase();
        let period = if entry == "YTD" {
            Some((entry, Period::YearToDate))
        } else {
            entry.chars().next_back().and_then(|unit| {
                let count = &entry[..entry.len() - unit.len_utf8()];
                let count = if count.is_empty() && bare_periods {
                    1
                } else {
                    count.parse::<u32>().ok().filter(|count| *count > 0)?
                };
                let period = match unit {
                    'D' => Period::Days(count.into()),
                    'W' => Period::Days(u64::from(count) * 7),
                    'M' => Period::Months(count),
                    'Y' => Period::Months(count.checked_mul(12)?),
                    _ => return None,
                };
                Some((format!("{count}{unit}"), period))
            })
        };
        if let Some(period) =
            period.filter(|(label, _)| periods.iter().all(|(seen, _)| seen != label))
        {
            periods.push(period);
        }
    }
    periods
}

/// A size input, in percent of the pane, as the table's share of it; 0 fits the cells.
pub(super) fn share(percent: f64) -> Option<f32> {
    (percent > 0.0).then_some((percent / 100.0) as f32)
}

/// The pane height that shows `table` whole at its text size: its rows under the title and
/// the headings, the 40 points the table leaves around itself, at most 420 points.
pub(super) fn table_pane_height(table: &StudyTable) -> f32 {
    let rows = table.rows.len() + 1 + usize::from(!table.title.is_empty());
    let content = 2.0 * table.text_size.points() * rows as f32;
    // Fitted tables use at most half the pane, so leave room for their full content.
    let minimum = if table.height.is_none() {
        2.0 * content
    } else {
        0.0
    };
    (content + 40.0).max(minimum).min(420.0)
}

impl Indicator for Performance {
    fn is_overlay(&self) -> bool {
        false
    }

    /// The table has no value axis: the six plots are hidden until the user shows them.
    fn scale(&self) -> crate::studies::StudyScale {
        crate::studies::StudyScale::None
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            height: Some(table_pane_height(&self.table)),
            ..Default::default()
        }
    }

    crate::studies::inputs::study_inputs!(self;
        original_calculation: toggle("Original calculation and table"),
        symbols: text("Symbol list"),
        include_chart_symbol: toggle("Include chart symbol"),
        periods: text("Timeframe list"),
        bare_periods: toggle("Bare units mean one"),
        positive_color: color("Positive colour"),
        negative_color: color("Negative colour"),
        color_cutoff: number("Colour intensity cutoff (%)", 0.01, f64::MAX),
        table_position: choice("Table position", TablePosition::ALL),
        table_width: number("Table width (%)", 0.0, 100.0),
        table_height: number("Table height (%)", 0.0, 100.0)
    ; {});

    fn name(&self) -> &str {
        "Performance"
    }
    fn desc(&self) -> &str {
        "Percentage change over standard calendar periods"
    }
    /// The instrument's description labels the chart symbol's row; a new one relabels the table
    /// without a recalculation of its own.
    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        let description = description(instrument);
        if description != self.chart_description {
            self.chart_description = description;
            self.fill_table();
        }
        self.days.set(instrument)
    }

    /// The chart symbol labels its row; a new one relabels the table without a recalculation.
    fn set_chart_symbol(&mut self, symbol: &str) -> bool {
        if symbol != self.chart_symbol {
            symbol.clone_into(&mut self.chart_symbol);
            self.fill_table();
        }
        false
    }

    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.timeframe = Some(timeframe);
        // Daily charts read their own bars; drop daily bars of an earlier interval.
        if self.daily_request().is_none() {
            self.daily.clear();
        }
    }

    /// The chart symbol's daily bars on every interval but one day, then the daily bars of
    /// each compared symbol on every interval.
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        self.daily_request()
            .into_iter()
            .chain(self.compared_symbols().into_iter().map(daily_bars))
            .collect()
    }

    /// The oldest period start of any row, for every request, as UTC because daily bars count by
    /// UTC date.
    fn data_start(&self, _: &StudyDataRequest) -> Option<DateTime<Utc>> {
        self.oldest_target
            .map(|target| target.and_time(NaiveTime::MIN).and_utc())
    }

    /// A period that starts before the first close of a history known to hold no older bars is
    /// measured from that close, unless the study keeps its original calculation.
    fn set_history_complete(&mut self, request: Option<&StudyDataRequest>, complete: bool) -> bool {
        let Some(request) = request else {
            return std::mem::replace(&mut self.chart_complete, complete) != complete;
        };
        match self.complete.iter().position(|known| known == request) {
            None if complete => self.complete.push(request.clone()),
            Some(at) if !complete => {
                self.complete.swap_remove(at);
            }
            _ => return false,
        }
        true
    }

    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        if from == 0 {
            let supplied = |request: &StudyDataRequest| {
                sources.iter().find(|source| source.request == *request)
            };
            self.daily = self
                .daily_request()
                .and_then(|request| supplied(&request))
                .map_or_else(Vec::new, |source| closes(source.bars, source.instrument));
            self.compared = self
                .compared_symbols()
                .into_iter()
                .map(|symbol| {
                    let source = supplied(&daily_bars(symbol));
                    Compared {
                        symbol: symbol.to_owned(),
                        description: source.and_then(|source| description(source.instrument)),
                        closes: source
                            .map_or_else(Vec::new, |source| closes(source.bars, source.instrument)),
                    }
                })
                .collect();
        }
        self.update(data, from);
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update_data(data, 0, &[]);
    }

    fn update(&mut self, data: &[Bar], mut from: usize) {
        let len = self.values.len();
        let long = self.long_bars();
        // A long bar's close date depends on the bar after it, so an append redoes the last bar.
        if long {
            from = from.min(len.saturating_sub(1));
        }
        let start = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        if start == 0 {
            self.history.clear();
        } else if start < len {
            self.history.truncate(self.before_last_history);
        }
        // The chart's own first close may only be pushed below, so it is read on each bar.
        let (daily, whole) = (self.daily_request().is_some(), self.chart_whole());
        loop {
            self.stepper
                .run(data, from, &mut self.values, |state, bar| {
                    let source = state.source;
                    state.source += 1;
                    if source + 1 == data.len() {
                        self.before_last_history = self.history.len();
                    }
                    let date = bar.time.date_naive();
                    state.intraday |= self.timeframe.is_some_and(|timeframe| {
                        timeframe.duration_ms() < Timeframe::Day1.duration_ms()
                    }) || state.previous_date == Some(date);
                    state.previous_date = Some(date);
                    if !bar.close.is_finite() {
                        return IndicatorValue::None;
                    }
                    let date = self.days.day(bar, !self.intraday);
                    self.history.push(Close {
                        date,
                        value: bar.close,
                        midnight: self.days.opens_at_midnight(bar),
                    });
                    let (closed, own) = if long {
                        let next = data.get(source + 1).map(|next| next.time.date_naive());
                        (close_date(&self.daily, date, next), &[][..])
                    } else {
                        (date, &self.history[..])
                    };
                    let first = if daily {
                        self.daily.first()
                    } else {
                        own.first()
                    };
                    let first = first.copied().filter(|_| whole);
                    for (line, (_, period)) in PERIODS.into_iter().enumerate() {
                        state.latest[line] = change(
                            bar.close,
                            closed,
                            period,
                            [own, &self.daily[..]],
                            first,
                            self.original_calculation,
                        )
                        .map(|(change, _)| change);
                    }
                    IndicatorValue::Multiple(
                        state.latest.map(|value| value.unwrap_or(f64::NAN)).to_vec(),
                    )
                });
            if self.intraday == self.stepper.state().intraday {
                break;
            }
            self.intraday = self.stepper.state().intraday;
            self.history.clear();
            from = 0;
        }
        self.fill_table();
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn table(&self) -> Option<&StudyTable> {
        Some(&self.table)
    }
    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Line,
            visible: false,
        }
    }
    fn value_format(&self) -> StudyFormat {
        StudyFormat::Percent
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
        PERIODS.map(|(label, _)| label.to_owned()).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use crate::model::Bar;
    use crate::studies::*;
    use chrono::{TimeZone, Utc};

    /// A new table fills its own pane below the candles, and can still move to the price pane.
    #[cfg(feature = "widget")]
    #[test]
    fn performance_opens_in_a_pane_of_its_own() {
        use crate::widget::{PaneId, test_frames};

        let mut chart = test_frames::chart(&[1.0, 4.0, 7.0], &[2.0, 5.0, 8.0]);
        let id = chart.add_indicator(Box::new(Performance::new()));
        let ctx = egui::Context::default();
        test_frames::shapes(&ctx, &mut chart, 0.0, Vec::new());
        let painted = test_frames::shapes(&ctx, &mut chart, 0.1, Vec::new());
        assert_eq!(chart.panes().len(), 2);
        let pane = chart.series_pane(id).unwrap();
        assert_ne!(pane, PaneId::MAIN);
        assert_eq!(chart.pane_series(pane), [id]);
        let heading_y = painted
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "1W" => Some(text.pos.y),
                _ => None,
            })
            .unwrap();
        let candle_bottom = test_frames::candle_ys(&painted, palette::UP)
            .into_iter()
            .reduce(f32::max)
            .unwrap();
        assert!(heading_y > candle_bottom);
        // Six rows and headings at 22 points per row, with 40 points around the table.
        assert!((chart.pane_height(pane).unwrap() - 194.0).abs() < 0.5);
        assert_eq!(
            chart.indicators().next().unwrap().1.scale(),
            StudyScale::None
        );
        assert!(chart.move_series_to_pane(id, PaneId::MAIN));
        assert_eq!(chart.panes().len(), 1);
        assert_eq!(chart.series_pane(id), Some(PaneId::MAIN));
    }

    /// Daily labels stay on their UTC dates, while YTD midnight uses each source's zone.
    #[test]
    fn daily_ytd_uses_each_sources_exchange_midnight() {
        use super::daily_bars;
        use crate::model::{Instrument, Timeframe};
        for (offset, hour, want, date) in [
            (0, 0, 10.0, "01 Jan 2025"),
            (-18_000, 5, 10.0, "01 Jan 2025"),
            (-18_000, 15, 21.0, "31 Dec 2024"),
        ] {
            let instrument = Instrument::new("OTHER")
                .with_time_zone(crate::model::TimezoneId::fixed_offset(offset).unwrap());
            let bars: Vec<_> = [
                (2024, 12, 31, 100.0),
                (2025, 1, 1, 110.0),
                (2025, 3, 1, 121.0),
            ]
            .into_iter()
            .map(|(y, m, d, c)| {
                Bar::new(
                    Utc.with_ymd_and_hms(y, m, d, hour, 0, 0).unwrap(),
                    c,
                    c,
                    c,
                    c,
                    1.0,
                )
            })
            .collect();
            for compared in [false, true] {
                let mut study = Performance::new();
                study.set_timeframe(Timeframe::Day1);
                // Deliberately use another chart zone for compared data.
                let chart_instrument = Instrument::new("CHART");
                study.set_instrument(Some(if compared {
                    &chart_instrument
                } else {
                    &instrument
                }));
                study
                    .set_input(
                        "symbols",
                        InputValue::Text(if compared {
                            "OTHER".into()
                        } else {
                            String::new()
                        }),
                    )
                    .unwrap();
                study
                    .set_input("include_chart_symbol", InputValue::Toggle(!compared))
                    .unwrap();
                study
                    .set_input("periods", InputValue::Text("YTD".into()))
                    .unwrap();
                let sources = [StudyData {
                    request: daily_bars("OTHER"),
                    bars: &bars,
                    clock: crate::model::BarClock::new(Timeframe::Day1),
                    instrument: Some(&instrument),
                    timeframe: Timeframe::Day1,
                    chart: None,
                }];
                study.update_data(&bars, 0, if compared { &sources } else { &[] });
                let table = study.table().unwrap();
                assert_eq!(
                    table.rows[0][1],
                    StudyCell::Percent(Some(want)),
                    "offset {offset}, hour {hour}, compared {compared}"
                );
                assert_eq!(table.cell_tooltips[0][1], date);
                // The chart's requested daily history also carries its own metadata.
                if !compared {
                    study.set_timeframe(Timeframe::Hour1);
                    let sources = [StudyData {
                        request: daily_bars(""),
                        bars: &bars,
                        clock: crate::model::BarClock::new(Timeframe::Day1),
                        instrument: Some(&instrument),
                        timeframe: Timeframe::Day1,
                        chart: None,
                    }];
                    study.update_data(&bars[2..], 0, &sources);
                    assert_eq!(
                        study.table().unwrap().rows[0][1],
                        StudyCell::Percent(Some(want))
                    );
                }
            }
        }
    }

    /// Calendar lookbacks use the last close on or before the target date, not bar counts, and
    /// a study saved before Performance had inputs shows the chart symbol alone over the six
    /// periods, fitted at the lower right, with falling changes in the red it had. Year to date
    /// starts from 1 January's close when its first bar opens at midnight, and from the latest
    /// earlier close otherwise.
    #[test]
    fn performance_uses_calendar_dates_and_missing_history() {
        let bar = |(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        };
        let bars: Vec<_> = [
            (2023, 9, 29, 80.0),
            (2023, 12, 29, 100.0),
            (2024, 2, 28, 120.0),
            (2024, 2, 29, 125.0),
            (2024, 3, 22, 150.0),
            (2024, 3, 31, 180.0),
        ]
        .map(bar)
        .to_vec();
        // A literal template saved before Performance had inputs.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Performance","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Performance.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let mut study = saved.create().expect("saved Performance");
        assert_eq!(study.settings(), saved.settings);
        assert!(study.inputs().iter().any(|input| input.id == "bare_periods" && input.value == InputValue::Toggle(false)));
        study.calculate(&bars);
        // March 24 -> March 22: 180/150-1 = 20%; February 29: 44%;
        // December 31 -> December 29: 80%; September 30 -> September 29: 125%.
        for (line, expected) in [
            Some(20.0),
            Some(44.0),
            Some(80.0),
            Some(125.0),
            Some(80.0),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            let got = study.values().value(line, bars.len() - 1);
            match expected {
                Some(expected) => assert!(
                    (got.unwrap() - expected).abs() < 1e-10,
                    "line {line}: {got:?}"
                ),
                None => assert_eq!(got, None, "line {line}"),
            }
        }
        let table = study.table().expect("Performance table");
        let mut chart_row = vec![StudyCell::Text("Chart".into())];
        chart_row
            .extend([20.0, 44.0, 80.0, 125.0, 80.0].map(|change| StudyCell::Percent(Some(change))));
        chart_row.push(StudyCell::Text("No data".into()));
        assert_eq!(
            table.columns,
            ["Symbol", "1W", "1M", "3M", "6M", "YTD", "1Y"]
        );
        assert_eq!(table.rows, [chart_row]);
        assert_eq!(
            (table.position, table.width, table.height),
            (TablePosition::BottomRight, None, None)
        );
        assert_eq!(
            study
                .inputs()
                .iter()
                .find(|input| input.id == "negative_color")
                .map(|input| &input.value),
            Some(&InputValue::Color(palette::DOWN))
        );
        #[cfg(feature = "widget")]
        {
            use crate::widget::{Chart, test_frames::shapes};
            study
                .set_input("original_calculation", InputValue::Toggle(false))
                .unwrap();
            let ctx = egui::Context::default();
            let mut chart = Chart::new(crate::model::BarData::from_bars(bars));
            let id = chart.add_indicator(study);
            let has = |painted: &[egui::Shape], wanted: &str| {
                painted.iter().any(
                    |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == wanted),
                )
            };
            let painted = shapes(&ctx, &mut chart, 0.0, Vec::new());
            for expected in ["Chart", "1W", "44.00%", "No data"] {
                assert!(has(&painted, expected), "missing table cell {expected}");
            }
            assert!(!has(&painted, "Symbol"));
            assert!(!has(&painted, "Performance"));
            let heading = painted
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "1W" => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .unwrap();
            assert!(painted.iter().any(|shape| matches!(shape, egui::Shape::Rect(rect) if rect.fill == super::LABEL_FILL && rect.rect.contains(heading))));
            assert_eq!(
                chart
                    .indicator_mut(id)
                    .unwrap()
                    .table()
                    .unwrap()
                    .cell_tooltips[0][0],
                "Chart"
            );
            // Resting the pointer on the 1M change shows the date of the close it starts from. A
            // new tooltip is laid out unseen on its first frame.
            assert!(!has(&painted, "29 Feb 2024"));
            let centre = painted.iter().find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "44.00%" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            });
            let moved = || vec![egui::Event::PointerMoved(centre.unwrap())];
            shapes(&ctx, &mut chart, 0.1, moved());
            let painted = shapes(&ctx, &mut chart, 0.2, moved());
            assert!(has(&painted, "29 Feb 2024"), "the date of the 1M close");
            chart.indicator_mut(id).unwrap().set_visible(false);
            let painted = shapes(&ctx, &mut chart, 1.0, Vec::new());
            assert!(!painted.iter().any(
                |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == "1W")
            ));
        }
        // Year to date starts at 1 January: from its close when the symbol trades then, from the
        // latest earlier close otherwise. 1 March closes at 121: from 1 January's 110,
        // 100 * 11 / 110 = 10; from 31 December's 100, 21.
        let trades_new_year = [
            (2024, 12, 31, 100.0),
            (2025, 1, 1, 110.0),
            (2025, 3, 1, 121.0),
        ];
        let closed_new_year = [(2024, 12, 31, 100.0), (2025, 3, 1, 121.0)];
        let mut opens_late = trades_new_year.map(bar);
        opens_late[1].time += chrono::Duration::hours(10);
        for (bars, ytd, from) in [
            (trades_new_year.map(bar).to_vec(), 10.0, "01 Jan 2025"),
            (closed_new_year.map(bar).to_vec(), 21.0, "31 Dec 2024"),
            (opens_late.to_vec(), 21.0, "31 Dec 2024"),
            (
                trades_new_year[..2].iter().copied().map(bar).collect(),
                0.0,
                "01 Jan 2025",
            ),
        ] {
            let mut study = Performance::new();
            study
                .set_input("symbols", InputValue::Text(String::new()))
                .unwrap();
            study
                .set_input("periods", InputValue::Text("YTD".into()))
                .unwrap();
            study.calculate(&bars);
            let table = study.table().unwrap();
            assert_eq!(
                (&table.rows[0][1], table.cell_tooltips[0][1].as_str()),
                (&StudyCell::Percent(Some(ytd)), from),
                "{from}"
            );
            assert_eq!(
                study.values().value(4, bars.len() - 1),
                Some(ytd),
                "plot, {from}"
            );
        }
        // Calendar carry: April's 31st is May 1; February's 31st is March 2 in a leap year.
        let start = Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap();
        let bars: Vec<_> = (0..517)
            .map(|day| {
                let time = start + chrono::Duration::days(day);
                Bar::new(time, 100.0, 100.0, 100.0, 100.0, 1.0)
            })
            .collect();
        for (end, dates) in [
            (517, ["Chart", "01 May 2024", "02 Mar 2024", "31 May 2023"]),
            (425, ["Chart", "29 Jan 2024", "29 Nov 2023", "01 Mar 2023"]),
        ] {
            let mut study = Performance::new();
            study
                .set_input("symbols", InputValue::Text(String::new()))
                .unwrap();
            study
                .set_input("periods", InputValue::Text("1M, 3M, 12M".into()))
                .unwrap();
            study.calculate(&bars[..end]);
            assert_eq!(study.table().unwrap().cell_tooltips[0], dates);
        }
        // A known intraday interval keeps the exchange clock even with one bar per UTC date.
        let mut study = Performance::new();
        study.set_timeframe(crate::model::Timeframe::Min1);
        study.set_instrument(Some(
            &crate::model::Instrument::new("CLOCK")
                .with_time_zone(crate::model::TimezoneId::fixed_offset(19_800).unwrap()),
        ));
        study
            .set_input("symbols", InputValue::Text(String::new()))
            .unwrap();
        study
            .set_input("periods", InputValue::Text("YTD".into()))
            .unwrap();
        let bars = [
            (2024, 12, 30, 100.0),
            (2024, 12, 31, 110.0),
            (2025, 1, 1, 121.0),
        ]
        .map(|(y, m, d, close)| {
            let time = Utc.with_ymd_and_hms(y, m, d, 18, 30, 0).unwrap();
            Bar::new(time, close, close, close, close, 1.0)
        });
        for (end, change) in [(2, 0.0), (3, 10.0)] {
            study.calculate(&bars[..end]);
            assert_eq!(study.values().value(4, end - 1), Some(change));
            assert_eq!(study.table().unwrap().cell_tooltips[0][1], "01 Jan 2025");
        }
    }

    /// A new period list survives reopening; older saves keep skipping bare units until enabled.
    #[test]
    fn performance_period_lists_keep_their_saved_meaning() {
        let bars = [
            (2023, 9, 29, 80.0),
            (2023, 12, 29, 100.0),
            (2024, 2, 28, 120.0),
            (2024, 2, 29, 125.0),
            (2024, 3, 22, 150.0),
            (2024, 3, 31, 180.0),
        ]
        .map(|(y, m, d, close)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                close,
                close,
                close,
                close,
                1.0,
            )
        });
        let older: StudyTemplate = serde_json::from_str(r#"{"name":"Performance","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Performance.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let mut fresh = Performance::default();
        fresh
            .set_input("symbols", InputValue::Text(String::new()))
            .unwrap();
        let raw = " d , W,M,y,YTD ";
        fresh
            .set_input("periods", InputValue::Text(raw.into()))
            .unwrap();
        let mut cases = vec![(StudyTemplate::from_study(&fresh), true, raw)];
        for (inputs, bare) in [
            (
                r#"[["original_calculation",{"Toggle":false}],["symbols",{"Text":""}],["periods",{"Text":"D,W,M,Y,YTD"}]]"#,
                false,
            ),
            (
                r#"[["original_calculation",{"Toggle":false}],["symbols",{"Text":""}],["bare_periods",{"Toggle":false}],["periods",{"Text":"D,W,M,Y,YTD"}]]"#,
                false,
            ),
            (
                r#"[["original_calculation",{"Toggle":false}],["symbols",{"Text":""}],["periods",{"Text":"D,W,M,Y,YTD"}],["bare_periods",{"Toggle":false}]]"#,
                false,
            ),
            (
                r#"[["original_calculation",{"Toggle":false}],["symbols",{"Text":""}],["bare_periods",{"Toggle":true}],["periods",{"Text":"D,W,M,Y,YTD"}]]"#,
                true,
            ),
            (
                r#"[["original_calculation",{"Toggle":false}],["symbols",{"Text":""}],["periods",{"Text":"D,W,M,Y,YTD"}],["bare_periods",{"Toggle":true}]]"#,
                true,
            ),
        ] {
            let mut saved = older.clone();
            saved.inputs = serde_json::from_str(inputs).unwrap();
            cases.push((saved, bare, "D,W,M,Y,YTD"));
        }
        for (saved, bare, raw) in cases {
            let settings = saved.settings.clone();
            let json = serde_json::to_string(&saved).unwrap();
            let saved: StudyTemplate = serde_json::from_str(&json).unwrap();
            let mut study = saved.create().unwrap();
            let kept_inputs: Vec<_> = study
                .inputs()
                .into_iter()
                .filter(|input| input.id != "bare_periods")
                .map(|input| (input.id, input.value))
                .collect();
            // Check two save cycles, then opt into bare periods and save that choice too.
            for (cycle, enabled) in [bare, bare, true, true].into_iter().enumerate() {
                if cycle == 2 {
                    study
                        .set_input("bare_periods", InputValue::Toggle(true))
                        .unwrap();
                }
                study.calculate(&bars);
                let table = study.table().unwrap();
                let (headings, changes, dates) = if enabled {
                    // 180 against 150, 150, 125 and 100 gives 20, 20, 44 and 80%.
                    (
                        vec!["", "1D", "1W", "1M", "1Y", "YTD"],
                        vec![Some(20.0), Some(20.0), Some(44.0), None, Some(80.0)],
                        vec![
                            "Chart",
                            "22 Mar 2024",
                            "22 Mar 2024",
                            "29 Feb 2024",
                            "",
                            "29 Dec 2023",
                        ],
                    )
                } else {
                    (
                        vec!["", "YTD"],
                        vec![Some(80.0)],
                        vec!["Chart", "29 Dec 2023"],
                    )
                };
                assert_eq!(table.columns, headings);
                assert_eq!(table.rows.len(), 1);
                let cells: Vec<_> = changes
                    .into_iter()
                    .map(|change| match change {
                        Some(change) => StudyCell::Percent(Some(change)),
                        None => StudyCell::Text("No data".into()),
                    })
                    .collect();
                assert_eq!(table.rows[0][1..], cells);
                assert_eq!(table.cell_tooltips[0], dates);
                assert_eq!(study.settings(), settings);
                let captured = StudyTemplate::from_study(study.as_ref());
                assert_eq!(
                    captured
                        .inputs
                        .iter()
                        .filter(|(id, _)| id != "bare_periods")
                        .cloned()
                        .collect::<Vec<_>>(),
                    kept_inputs
                );
                assert!(
                    captured
                        .inputs
                        .contains(&("bare_periods".into(), InputValue::Toggle(enabled)))
                );
                assert!(
                    captured
                        .inputs
                        .contains(&("periods".into(), InputValue::Text(raw.into())))
                );
                let json = serde_json::to_string(&captured).unwrap();
                let saved: StudyTemplate = serde_json::from_str(&json).unwrap();
                study = saved.create().unwrap();
            }
        }
    }

    /// On an intraday chart each period starts from the requested daily bars, the daily close
    /// winning on the same date, and from the chart's own bars when none are supplied or they
    /// are out of time order. Year to date reads zero on 1 January when a history opens at midnight.
    #[test]
    fn performance_takes_period_starts_from_daily_bars() {
        use crate::model::{BarClock, Timeframe};
        let bar = |(y, m, d, h, min, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        };
        let daily = [
            (2023, 3, 15, 0, 0, 50.0),
            (2023, 9, 15, 0, 0, 80.0),
            (2023, 12, 14, 0, 0, 90.0),
            (2023, 12, 29, 0, 0, 100.0),
            (2024, 2, 15, 0, 0, 125.0),
            (2024, 3, 8, 0, 0, 150.0),
            // Today's developing bar is never a period start.
            (2024, 3, 15, 0, 0, 999.0),
        ]
        .map(bar);
        let today = [
            (2024, 3, 15, 14, 30, 200.0),
            (2024, 3, 15, 14, 31, 210.0),
            (2024, 3, 15, 14, 32, 180.0),
        ]
        .map(bar);
        let week_before = [&[bar((2024, 3, 8, 20, 0, 160.0))][..], &today].concat();
        let request = StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        let from_daily = [20.0, 44.0, 100.0, 125.0, 80.0, 260.0].map(Some);
        let without_daily = [Some(12.5), None, None, None, None, None];
        let reversed: Vec<_> = daily.iter().rev().cloned().collect();
        // A midnight opening makes 1 January's year-to-date change zero, without reading
        // its developing close. A later opening still starts from the year before.
        let new_year = [(2024, 12, 31, 0, 0, 100.0), (2025, 1, 1, 0, 0, 999.0)].map(bar);
        let new_year_day = [(2025, 1, 1, 14, 30, 105.0), (2025, 1, 1, 14, 31, 110.0)].map(bar);
        let ytd_only = [None, None, None, None, Some(0.0), None];
        let late_new_year = [(2024, 12, 31, 0, 0, 100.0), (2025, 1, 1, 10, 0, 999.0)].map(bar);
        for (chart, supplied, expected) in [
            (today.to_vec(), &daily[..], from_daily),
            (week_before.clone(), &daily[..], from_daily),
            (week_before.clone(), &[][..], without_daily),
            (week_before, &reversed[..], without_daily),
            (new_year_day.to_vec(), &new_year[..], ytd_only),
            (
                new_year_day.to_vec(),
                &late_new_year[..],
                [None, None, None, None, Some(10.0), None],
            ),
        ] {
            let mut study = Performance::new();
            study
                .set_input("symbols", InputValue::Text(String::new()))
                .unwrap();
            study.set_timeframe(Timeframe::Min1);
            assert_eq!(study.data_requests(), vec![request.clone()]);
            let source = StudyData {
                request: request.clone(),
                bars: supplied,
                clock: BarClock::new(Timeframe::Day1),
                instrument: None,
                timeframe: Timeframe::Day1,
                chart: None,
            };
            study.update_data(&chart, 0, &[source]);
            for (line, expected) in expected.into_iter().enumerate() {
                let got = study.values().value(line, chart.len() - 1);
                match expected {
                    Some(expected) => assert!(
                        (got.unwrap() - expected).abs() < 1e-10,
                        "line {line}: {got:?}"
                    ),
                    None => assert_eq!(got, None, "line {line}"),
                }
            }
            study.set_timeframe(Timeframe::Day1);
            assert!(study.data_requests().is_empty());
        }
    }

    /// Long bars end on their last daily close and start periods from daily closes alone.
    /// Appending a bar bounds the previous bar again, as a fresh calculation does.
    #[test]
    fn performance_measures_long_bars_from_daily_closes() {
        use crate::model::{BarClock, Timeframe};

        let bar = |(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        };
        let daily = [
            (2023, 11, 29, 80.0),
            (2023, 12, 29, 100.0),
            (2024, 1, 29, 125.0),
            (2024, 1, 31, 120.0),
            (2024, 2, 22, 160.0),
            (2024, 2, 28, 190.0),
            (2024, 2, 29, 200.0),
        ]
        .map(bar);
        let monthly = [
            (2023, 11, 1, 80.0),
            (2023, 12, 1, 100.0),
            (2024, 1, 1, 120.0),
            (2024, 2, 1, 200.0),
        ]
        .map(bar);
        let weekly = [
            (2024, 2, 5, 140.0),
            (2024, 2, 12, 150.0),
            (2024, 2, 19, 170.0),
            (2024, 2, 26, 200.0),
        ]
        .map(bar);
        let new = |timeframe| {
            let mut study = Performance::new();
            study
                .set_input("symbols", InputValue::Text(String::new()))
                .unwrap();
            study
                .set_input(
                    "periods",
                    InputValue::Text("1W, 1M, 3M, 6M, YTD, 1Y".into()),
                )
                .unwrap();
            study.set_timeframe(timeframe);
            study
        };
        let request = StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        let changes = [Some(25.0), Some(60.0), Some(150.0), None, Some(100.0), None];
        let dates = [
            "Chart",
            "22 Feb 2024",
            "29 Jan 2024",
            "29 Nov 2023",
            "",
            "29 Dec 2023",
            "",
        ];
        for (timeframe, chart) in [(Timeframe::Month1, &monthly), (Timeframe::Week1, &weekly)] {
            for supplied in [&daily[..], &[][..]] {
                let mut study = new(timeframe);
                let source = StudyData {
                    request: request.clone(),
                    bars: supplied,
                    clock: BarClock::new(Timeframe::Day1),
                    instrument: None,
                    timeframe: Timeframe::Day1,
                    chart: None,
                };
                study.update_data(chart, 0, &[source]);
                let table = study.table().unwrap();
                for (cell, expected) in table.rows[0][1..].iter().zip(if supplied.is_empty() {
                    [None; 6]
                } else {
                    changes
                }) {
                    match expected {
                        Some(expected) => {
                            let StudyCell::Percent(Some(got)) = cell else {
                                panic!("a percentage: {cell:?}")
                            };
                            assert!(
                                (got - expected).abs() < 1e-10,
                                "{timeframe:?}: {got}, expected {expected}"
                            );
                        }
                        None => assert_eq!(*cell, StudyCell::Text("No data".into())),
                    }
                }
                assert_eq!(
                    table.cell_tooltips[0],
                    if supplied.is_empty() {
                        ["Chart", "", "", "", "", "", ""]
                    } else {
                        dates
                    }
                );
                assert_eq!(study.data_requests(), std::slice::from_ref(&request));
                if timeframe == Timeframe::Month1 && !supplied.is_empty() {
                    // January closes at 120; all three starts use December's daily close, 100.
                    for line in [0, 1, 4] {
                        assert!((study.values().value(line, 2).unwrap() - 20.0).abs() < 1e-10);
                    }
                    assert_eq!(study.values().value(2, 2), None);
                }
            }
        }
        let daily = [daily.as_slice(), &[bar((2024, 3, 1, 210.0))]].concat();
        let grown = [monthly.as_slice(), &[bar((2024, 3, 1, 210.0))]].concat();
        let sources = [StudyData {
            request,
            bars: &daily,
            clock: BarClock::new(Timeframe::Day1),
            instrument: None,
            timeframe: Timeframe::Day1,
            chart: None,
        }];
        let mut updated = new(Timeframe::Month1);
        updated.update_data(&monthly, 0, &sources);
        updated.update_data(&grown, monthly.len(), &sources);
        let mut fresh = new(Timeframe::Month1);
        fresh.update_data(&grown, 0, &sources);
        for line in 0..6 {
            for bar in 0..grown.len() {
                assert_eq!(
                    updated.values().value(line, bar),
                    fresh.values().value(line, bar),
                    "line {line}, bar {bar}"
                );
            }
        }
        assert!((updated.values().value(1, 3).unwrap() - 60.0).abs() < 1e-10);
    }

    /// The chart symbol and each listed symbol get a row under a column per listed period, each
    /// symbol measured from its own latest daily close and one without history showing "No data".
    /// Each change is written in its sign's colour over a faint fill of it that deepens up to the
    /// cutoff, with the date of the close it is measured from as its tooltip, and a row is
    /// labelled with its instrument's description when it has one. A listed chart symbol shares
    /// its row while it is included.
    #[test]
    fn performance_compares_symbols_over_the_listed_periods() {
        use crate::model::{BarClock, Instrument, Timeframe};
        use egui::Color32;
        let bar = |(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        };
        // The chart bars of `performance_uses_calendar_dates_and_missing_history`.
        let chart = [
            (2023, 9, 29, 80.0),
            (2023, 12, 29, 100.0),
            (2024, 2, 28, 120.0),
            (2024, 2, 29, 125.0),
            (2024, 3, 22, 150.0),
            (2024, 3, 31, 180.0),
        ]
        .map(bar);
        // MSFT's latest close is on March 28, three days before the chart's.
        let msft = [
            (2023, 3, 28, 50.0),
            (2023, 9, 28, 30.0),
            (2023, 12, 28, 40.0),
            (2024, 2, 28, 120.0),
            (2024, 3, 21, 48.0),
            (2024, 3, 22, 75.0),
            (2024, 3, 28, 60.0),
        ]
        .map(bar);
        let daily = |symbol: &str| StudyDataRequest {
            symbol: symbol.into(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        // GOOG is never supplied.
        fn supplied<'a>(bars: &'a [Bar], instrument: Option<&'a Instrument>) -> StudyData<'a> {
            StudyData {
                request: StudyDataRequest {
                    symbol: "MSFT".into(),
                    timeframe: Some(Timeframe::Day1),
                    metric: None,
                },
                bars,
                clock: BarClock::new(Timeframe::Day1),
                instrument,
                timeframe: Timeframe::Day1,
                chart: None,
            }
        }
        let source = supplied(&msft, None);
        let rows = |study: &Performance| -> Vec<(String, Vec<Option<f64>>)> {
            let table = study.table().unwrap();
            table
                .rows
                .iter()
                .map(|row| match &row[..] {
                    [StudyCell::Text(label), changes @ ..] => (
                        label.clone(),
                        changes
                            .iter()
                            .map(|cell| match cell {
                                StudyCell::Percent(Some(change)) => Some(*change),
                                StudyCell::Text(text) if text == "No data" => None,
                                _ => panic!("a change cell"),
                            })
                            .collect(),
                    ),
                    _ => panic!("a labelled row"),
                })
                .collect()
        };
        let columns = |study: &Performance| study.table().unwrap().columns.clone();
        let mut study = Performance::new();
        study.set_chart_symbol("AAPL");
        study.set_timeframe(Timeframe::Min1);
        let six = || InputValue::Text("1W, 1M, 3M, 6M, YTD, 1Y".into());
        study
            .set_input("symbols", InputValue::Text("GOOG, MSFT, GOOG".into()))
            .unwrap();
        study.set_input("periods", six()).unwrap();
        study
            .set_input("color_cutoff", InputValue::Number(40.0))
            .unwrap();
        assert_eq!(
            study.data_requests(),
            [daily(""), daily("GOOG"), daily("MSFT")]
        );
        study.update_data(&chart, 0, std::slice::from_ref(&source));
        assert_eq!(columns(&study), ["", "1W", "1M", "3M", "6M", "YTD", "1Y"]);
        // AAPL as in the first test. MSFT from March 28: 1W from March 21, 100 * 12 / 48 = 25
        // (from the chart's March 31 it would start on March 22: 100 * -15 / 75 = -20); 1M from
        // February 28, 100 * -60 / 120 = -50; 3M and YTD from December 28, 100 * 20 / 40 = 50;
        // 6M from September 28, 100 * 30 / 30 = 100; 1Y from 2023-03-28, 100 * 10 / 50 = 20.
        assert_eq!(
            rows(&study),
            [
                (
                    "AAPL".to_owned(),
                    vec![
                        Some(20.0),
                        Some(44.0),
                        Some(80.0),
                        Some(125.0),
                        Some(80.0),
                        None
                    ]
                ),
                ("GOOG".to_owned(), vec![None; 6]),
                (
                    "MSFT".to_owned(),
                    [25.0, -50.0, 50.0, 100.0, 50.0, 20.0].map(Some).to_vec()
                ),
            ]
        );
        // A change is written in its sign's colour over that colour at 10% plus 20% times the
        // change's share of the 40% cutoff: each channel times that, plus 0.5, rounded down.
        let table = study.table().unwrap();
        let grey = |alpha| Color32::from_rgba_unmultiplied(120, 123, 134, alpha);
        let tinted = |r, g, b, a| Color32::from_rgba_premultiplied(r, g, b, a);
        for (row, column, fill, text) in [
            // +20%, half the cutoff: 20% of the positive colour (8, 153, 129).
            (0, 1, tinted(2, 31, 26, 51), Some(palette::UP)),
            // +80%, beyond the cutoff: 30%.
            (0, 3, tinted(2, 46, 39, 77), Some(palette::UP)),
            // -50%, beyond the cutoff: 30% of the default negative colour (242, 55, 69).
            (
                2,
                2,
                tinted(73, 17, 21, 77),
                Some(Color32::from_rgb(242, 55, 69)),
            ),
            // No change: grey at 10% under the default text.
            (1, 1, grey(26), None),
            // A label: the same grey at 20%.
            (0, 0, grey(51), None),
        ] {
            assert_eq!(
                (
                    table.cell_colors[row][column],
                    table.cell_text_colors[row][column]
                ),
                (fill, text),
                "row {row}, column {column}"
            );
        }
        // The date of the close each change is measured from; none without a change.
        assert_eq!(
            table.cell_tooltips,
            [
                [
                    "AAPL",
                    "22 Mar 2024",
                    "29 Feb 2024",
                    "29 Dec 2023",
                    "29 Sep 2023",
                    "29 Dec 2023",
                    ""
                ],
                ["GOOG", "", "", "", "", "", ""],
                [
                    "MSFT",
                    "21 Mar 2024",
                    "28 Feb 2024",
                    "28 Dec 2023",
                    "28 Sep 2023",
                    "28 Dec 2023",
                    "28 Mar 2023"
                ],
            ]
        );
        // A row is labelled with the description its instrument gives: the chart's own, and a
        // compared symbol's from the source of its bars. A blank description keeps the ticker.
        let described =
            |symbol: &str, description: &str| Instrument::new(symbol).with_description(description);
        study.set_instrument(Some(&described("AAPL", "Apple Inc.")));
        assert_eq!(rows(&study)[0].0, "Apple Inc.");
        study.set_instrument(None);
        assert_eq!(rows(&study)[0].0, "AAPL");
        for (description, label) in [
            ("Microsoft Corporation", "Microsoft Corporation"),
            ("  ", "MSFT"),
        ] {
            let instrument = described("MSFT", description);
            study.update_data(&chart, 0, &[supplied(&msft, Some(&instrument))]);
            assert_eq!(rows(&study)[2].0, label);
        }
        // A new chart symbol relabels its row.
        study.set_chart_symbol("SPY");
        assert_eq!(rows(&study)[0].0, "SPY");
        // Removing a period removes its column.
        study
            .set_input("periods", InputValue::Text("1W, 1M, 6M, YTD, 1Y".into()))
            .unwrap();
        study.update_data(&chart, 0, std::slice::from_ref(&source));
        assert_eq!(columns(&study), ["", "1W", "1M", "6M", "YTD", "1Y"]);
        // Lower case reads; an unknown unit, a repeat and a zero count are skipped. MSFT's 5D
        // starts on March 23: 100 * -15 / 75 = -20; its 2Y on 2022-03-28, before its history.
        study
            .set_input(
                "periods",
                InputValue::Text("2y, ytd, 1X, 1w, 1W, 0M, 5D".into()),
            )
            .unwrap();
        study.update_data(&chart, 0, std::slice::from_ref(&source));
        assert_eq!(columns(&study), ["", "2Y", "YTD", "1W", "5D"]);
        assert_eq!(
            rows(&study)[2],
            (
                "MSFT".to_owned(),
                vec![None, Some(50.0), Some(25.0), Some(-20.0)]
            )
        );
        // -20%, half the cutoff: 20% of the negative colour.
        assert_eq!(
            study.table().unwrap().cell_colors[2][4],
            tinted(48, 11, 14, 51)
        );
        // Every request loads from MSFT's 2Y start, three days before the chart's 2022-03-31.
        assert_eq!(
            study.data_start(&daily("MSFT")),
            Some(Utc.with_ymd_and_hms(2022, 3, 28, 0, 0, 0).unwrap())
        );
        // Bare units use the same calendar anchors; canonical labels identify duplicates.
        for (list, headings, expected) in [
            (
                "D,W,M,Y,YTD",
                vec!["1D", "1W", "1M", "1Y", "YTD"],
                vec![Some(-20.0), Some(25.0), Some(-50.0), Some(20.0), Some(50.0)],
            ),
            (
                " d , w ,m, y, ytD ",
                vec!["1D", "1W", "1M", "1Y", "YTD"],
                vec![Some(-20.0), Some(25.0), Some(-50.0), Some(20.0), Some(50.0)],
            ),
            (
                "1D,d,01w,w,1W,M,01m,1m,y,1y,12m,7D,ytd,YtD,5d",
                vec!["1D", "1W", "1M", "1Y", "12M", "7D", "YTD", "5D"],
                vec![
                    Some(-20.0),
                    Some(25.0),
                    Some(-50.0),
                    Some(20.0),
                    Some(20.0),
                    Some(25.0),
                    Some(50.0),
                    Some(-20.0),
                ],
            ),
            ("M", vec!["1M"], vec![Some(-50.0)]),
            ("", vec![], vec![]),
            ("   ", vec![], vec![]),
            (",,  ", vec![], vec![]),
            (
                "X,1X,DD,YTDX,0D,0W,0M,0Y,-1D,1.5D,1 D,NaN,inf,Infinity,4294967296D,357913942Y,é,Ｄ,D",
                vec!["1D"],
                vec![Some(-20.0)],
            ),
            ("X,1X,DD,é,Ｄ", vec![], vec![]),
            (
                "+1D,01D,D,4294967295D,4294967295W,4294967295M,357913941Y,357913942Y",
                vec![
                    "1D",
                    "4294967295D",
                    "4294967295W",
                    "4294967295M",
                    "357913941Y",
                ],
                vec![Some(-20.0), None, None, None, None],
            ),
        ] {
            study
                .set_input("periods", InputValue::Text(list.into()))
                .unwrap();
            study.update_data(&chart, 0, std::slice::from_ref(&source));
            assert_eq!(columns(&study)[1..], headings, "{list}");
            assert_eq!(rows(&study)[2].1, expected, "{list}");
            assert_eq!(
                study
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == "periods")
                    .unwrap()
                    .value,
                InputValue::Text(list.into())
            );
            if list == "D,W,M,Y,YTD" {
                // 60 against 75, 48, 120, 50 and 40 gives -20, 25, -50, 20 and 50%.
                assert_eq!(
                    study.table().unwrap().cell_tooltips[2],
                    [
                        "MSFT",
                        "22 Mar 2024",
                        "21 Mar 2024",
                        "28 Feb 2024",
                        "28 Mar 2023",
                        "28 Dec 2023"
                    ]
                );
                assert_eq!(
                    study.data_start(&daily("MSFT")),
                    Some(Utc.with_ymd_and_hms(2023, 3, 28, 0, 0, 0).unwrap())
                );
            }
            if list.starts_with("+1D") {
                assert_eq!(
                    study.table().unwrap().cell_tooltips[2],
                    ["MSFT", "22 Mar 2024", "", "", "", ""]
                );
            }
        }
        study
            .set_input("include_chart_symbol", InputValue::Toggle(false))
            .unwrap();
        study.update_data(&chart, 0, std::slice::from_ref(&source));
        let labels: Vec<_> = rows(&study).into_iter().map(|(label, _)| label).collect();
        assert_eq!(labels, ["GOOG", "MSFT"]);
        for (id, value) in [
            ("table_position", InputValue::Choice(0)),
            ("table_width", InputValue::Number(50.0)),
            ("table_height", InputValue::Number(25.0)),
        ] {
            study.set_input(id, value).unwrap();
        }
        let table = study.table().unwrap();
        assert_eq!(
            (table.position, table.width, table.height),
            (TablePosition::TopLeft, Some(0.5), Some(0.25))
        );

        // With the chart symbol included, its row keeps its listed place with its own changes
        // and comes first only when the list lacks it. Without it, the listed AAPL is a row of its own, without daily bars or changes.
        let aapl = (
            "AAPL".to_owned(),
            vec![
                Some(20.0),
                Some(44.0),
                Some(80.0),
                Some(125.0),
                Some(80.0),
                None,
            ],
        );
        let msft_row = (
            "MSFT".to_owned(),
            [25.0, -50.0, 50.0, 100.0, 50.0, 20.0].map(Some).to_vec(),
        );
        for (symbols, include, expected) in [
            ("AAPL, MSFT", true, [aapl.clone(), msft_row.clone()]),
            ("MSFT, AAPL", true, [msft_row.clone(), aapl.clone()]),
            ("MSFT", true, [aapl, msft_row.clone()]),
            (
                "AAPL, MSFT",
                false,
                [("AAPL".to_owned(), vec![None; 6]), msft_row],
            ),
        ] {
            let mut study = Performance::new();
            study.set_chart_symbol("AAPL");
            study.set_timeframe(Timeframe::Min1);
            study
                .set_input("symbols", InputValue::Text(symbols.into()))
                .unwrap();
            study.set_input("periods", six()).unwrap();
            study
                .set_input("include_chart_symbol", InputValue::Toggle(include))
                .unwrap();
            study.update_data(&chart, 0, std::slice::from_ref(&source));
            assert_eq!(rows(&study), expected, "{symbols}, include {include}");
        }

        // A new study compares five symbols over seven periods in a table that fills the pane.
        // On a daily chart that never moves, every period with a close to start from is a change
        // of zero on the positive colour at 10%; the bars start on 2023-09-29, after the 12M and
        // 5Y starts, and no compared symbol is supplied.
        let flat = chart
            .clone()
            .map(|bar| Bar::new(bar.time, 100.0, 100.0, 100.0, 100.0, 1.0));
        let symbols = ["AAPL", "NASDAQ:AMZN", "EURUSD", "ES1!", "BTCUSD"];
        let mut study = Performance::new();
        assert_eq!(study.data_requests(), symbols.map(daily));
        study.calculate(&flat);
        assert_eq!(
            columns(&study),
            ["", "1W", "1M", "3M", "6M", "12M", "YTD", "5Y"]
        );
        let unchanged = [true, true, true, true, false, true, false].map(|has| has.then_some(0.0));
        let mut expected = vec![("Chart".to_owned(), unchanged.to_vec())];
        expected.extend(symbols.map(|symbol| (symbol.to_owned(), vec![None; 7])));
        assert_eq!(rows(&study), expected);
        let table = study.table().unwrap();
        assert_eq!(table.cell_colors[0][1], tinted(1, 15, 13, 26));
        assert_eq!(
            (table.position, table.width, table.height),
            (TablePosition::MiddleCenter, Some(1.0), Some(0.95))
        );
        assert_eq!(
            study
                .inputs()
                .iter()
                .find(|input| input.id == "negative_color")
                .map(|input| &input.value),
            Some(&InputValue::Color(Color32::from_rgb(242, 55, 69)))
        );
    }

    /// A period that starts before every close of a history known to hold no older bars is
    /// measured from its first close, dated by it: the chart's own bars on a daily chart, and a
    /// compared symbol's daily bars, each once its own history is whole. While older bars may
    /// still load, and under the original calculation, the change reads "No data".
    #[test]
    fn performance_measures_from_the_first_close_of_a_whole_history() {
        use crate::model::{BarClock, Timeframe};
        let bars = |days: std::ops::RangeInclusive<u32>, first: f64, middle: f64, last: f64| {
            let (start, end) = (*days.start(), *days.end());
            days.map(|day| {
                let close = if day == start {
                    first
                } else if day == end {
                    last
                } else {
                    middle
                };
                let time = Utc.with_ymd_and_hms(2025, 3, day, 0, 0, 0).unwrap();
                Bar::new(time, close, close, close, close, 1.0)
            })
            .collect::<Vec<_>>()
        };
        // NEW, the chart symbol, from 1 March; OLD's daily bars from 11 March.
        let chart = bars(1..=30, 80.0, 100.0, 120.0);
        let old = bars(11..=30, 26.0, 50.0, 65.0);
        let request = StudyDataRequest {
            symbol: "OLD".into(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        let sources = [StudyData {
            request: request.clone(),
            bars: &old,
            clock: BarClock::new(Timeframe::Day1),
            instrument: None,
            timeframe: Timeframe::Day1,
            chart: None,
        }];
        let mut study = Performance::new();
        study.set_chart_symbol("NEW");
        study
            .set_input("symbols", InputValue::Text("OLD".into()))
            .unwrap();
        study
            .set_input("periods", InputValue::Text("1W, 12M, YTD, 5Y".into()))
            .unwrap();
        // Each row's label, and each change with the date of the close it is measured from.
        let rows = |study: &mut Performance| {
            study.update_data(&chart, 0, &sources);
            let table = study.table().unwrap();
            table
                .rows
                .iter()
                .zip(&table.cell_tooltips)
                .map(|(cells, tooltips)| {
                    let [StudyCell::Text(label), changes @ ..] = &cells[..] else {
                        panic!("a labelled row")
                    };
                    let changes = changes.iter().zip(&tooltips[1..]).map(|(cell, date)| {
                        let change = match cell {
                            StudyCell::Percent(Some(change)) => Some(*change),
                            StudyCell::Text(text) if text == "No data" => None,
                            _ => panic!("a change cell"),
                        };
                        (change, date.clone())
                    });
                    (label.clone(), changes.collect::<Vec<_>>())
                })
                .collect::<Vec<_>>()
        };
        // 1W from 23 March, then 12M, YTD and 5Y from the first close or without a value.
        let row = |label: &str, week: f64, first: Option<(f64, &str)>| {
            let (change, date) = first.map_or((None, ""), |(change, date)| (Some(change), date));
            let mut changes = vec![(Some(week), "23 Mar 2025".to_owned())];
            changes.extend(std::iter::repeat_n((change, date.to_owned()), 3));
            (label.to_owned(), changes)
        };
        // 1W: 100 * (120 - 100) / 100 = 20 and 100 * (65 - 50) / 50 = 30. The other periods
        // start before both histories: from 1 March, 100 * (120 - 80) / 80 = 50; from 11 March,
        // 100 * (65 - 26) / 26 = 150.
        let (new_whole, old_whole) = (Some((50.0, "01 Mar 2025")), Some((150.0, "11 Mar 2025")));
        assert_eq!(
            rows(&mut study),
            [row("NEW", 20.0, None), row("OLD", 30.0, None)]
        );
        assert!(study.set_history_complete(None, true));
        assert!(!study.set_history_complete(None, true));
        assert_eq!(
            rows(&mut study),
            [row("NEW", 20.0, new_whole), row("OLD", 30.0, None)]
        );
        // The 1Y and YTD plots of the last bar, and the 1Y plot of the first, measured from itself.
        assert_eq!(
            [(5, 29), (4, 29), (5, 0)].map(|(line, bar)| study.values().value(line, bar)),
            [Some(50.0), Some(50.0), Some(0.0)]
        );
        assert!(study.set_history_complete(Some(&request), true));
        assert_eq!(
            rows(&mut study),
            [row("NEW", 20.0, new_whole), row("OLD", 30.0, old_whole)]
        );
        // Older chart bars may load again.
        assert!(study.set_history_complete(None, false));
        assert_eq!(
            rows(&mut study),
            [row("NEW", 20.0, None), row("OLD", 30.0, old_whole)]
        );
        // The original calculation keeps them without a value, as studies saved with it read.
        study.set_history_complete(None, true);
        study
            .set_input("original_calculation", InputValue::Toggle(true))
            .unwrap();
        assert_eq!(
            rows(&mut study),
            [row("NEW", 20.0, None), row("OLD", 30.0, None)]
        );
    }
}
