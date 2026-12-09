//! Seasonality
//!
//! Projects each month from how the same calendar month moved in earlier years: the month's
//! historical average percentage change, applied to the previous month's close, marks where
//! the month would close if it behaved like an average year.
//!
//! # Calculation
//! The change of a month is `(close of its last bar - close of the last bar before it) / |close
//! of the last bar before it| * 100`, so a month on negative prices keeps the sign of its move.
//! For every bar of month `m` in year `y`, over the changes of month `m` in the complete years
//! from the starting year to `y - 1`:
//!
//! - Average = mean of the changes
//! - Standard deviation = sample standard deviation of the changes, dividing by one less than
//!   their number; a single change has none
//! - Months = number of changes
//! - Expected = previous month's close + |previous month's close| * Average / 100
//!
//! The values are constant within a month, so the Expected and Previous close lines draw a box
//! over the month from the previous close to the projected close, filled in the positive
//! colour when the average change is zero or more and in the negative colour otherwise. New
//! boxes use 10% to 50% opacity up to the cutoff, dashed sign-coloured borders by default and
//! signed two-decimal average captions when the visible box fits them. Older saves retain
//! their historical bands and open-left remaining-month projection. A month
//! without a previous close or without a change in an earlier year has no value.
//!
//! On every interval but one month the study requests the chart symbol's monthly bars, from the
//! December before the starting year, and measures the months from their closes; until they
//! hold a completed month it reads the chart's bars. Months are calendar months of a monthly,
//! daily or longer bar's UTC date, the date a feed gives such a bar, and of an intraday bar's
//! trading day in the exchange's time zone.
//!
//! The heatmap lists the change of each completed month by year, a year's row appearing with its
//! first completed month, and each calendar month's average, sample standard deviation and
//! percentage positive over those changes, an unchanged month counting as positive; the month in
//! progress is left out. Projections use only earlier years. The final projection extends
//! through the remaining calendar-month slots of the time axis, without adding bars to the source
//! history.
//!
//! A new study shows the heatmap in a pane of its own and keeps the Expected and Previous close
//! lines and the boxes on the price chart; moved to the price pane, it draws everything there.
//! Average, Standard deviation and Months stay off the chart, and the data window lists them for
//! the inspected month as a percentage, a two-decimal number and a count, such as `15.00%`,
//! `7.07` and `2`.
//!
//! Month and Average cells use the change's sign colour, from 10% opacity at no change to 50% at
//! the cutoff and beyond. Positive cells take the same ramp by their distance from 50%, in the
//! Positive colour from 50% up and the Negative colour below it. Standard deviation cells are
//! grey at 20% opacity. Older saved studies keep cells that run from transparent at no change to
//! opaque at the cutoff, with untinted standard deviations. Month cells are signed percentages;
//! the summary rows read without a sign, such as `6.67%`, `15.28` and `67%`.
//!
//! # Inputs
//! Starting year defaults to 2015. Ignored months accepts comma-separated YYYY-MM entries,
//! excluded from averages, deviations, percentages and projections and shown as Skipped.
//! Positive colour and Negative colour, `#089981` and `#F23745` by default, set rising and
//! falling cells, price line segments and monthly boxes. Older saved historical bands keep
//! their own Style tab colours.
//! Colour intensity cutoff (%) defaults to 10. Show averages, Show standard deviation and
//! Show percent positive default to on. Table position defaults to bottom centre; Table
//! width (%) and Table height (%) default to 100 and 95 of the study's pane; 0 fits the cells
//! and rows.
//!
//! # Example
//! ```
//! use chrono::{TimeZone, Utc};
//! use egui_charts::model::Bar;
//! use egui_charts::studies::{Indicator, Seasonality};
//!
//! // Month-end closes: January 2023 rises 10% from December 2022.
//! let bars: Vec<Bar> = [(2022, 12, 100.0), (2023, 1, 110.0), (2023, 12, 200.0), (2024, 1, 201.0)]
//!     .into_iter()
//!     .map(|(y, m, c)| Bar::new(Utc.with_ymd_and_hms(y, m, 28, 0, 0, 0).unwrap(), c, c, c, c, 1.0))
//!     .collect();
//! let mut study = Seasonality::new();
//! study.calculate(&bars);
//! // January 2024 projects 10% over the December 2023 close.
//! assert!((study.values().value(0, 3).unwrap() - 220.0).abs() < 1e-9);
//! assert_eq!(study.values().value(1, 3), Some(200.0));
//! assert_eq!(study.values().value(4, 3), Some(1.0));
//! ```

use super::anchor_period::ExchangeDays;
use super::performance::{LABEL_FILL, share};
use crate::model::LineStyle;
use crate::model::{Bar, Instrument, Timeframe};
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, PlotStyle, PlotType, StudyCell, StudyData,
    StudyDataRequest, StudyProjection, StudyTable, TablePosition,
};
use chrono::{Datelike, Months, NaiveDate, NaiveTime};
use egui::Color32;
use std::collections::BTreeMap;

/// Behind a month without a change or one excluded from the calculation.
const EMPTY_FILL: Color32 = Color32::from_rgba_unmultiplied_const(120, 123, 134, 128);

/// Monthly projection from the average change of the same month in earlier years. The
/// projection is drawn on the price chart and the heatmap in the study's own pane.
#[derive(Clone, Debug)]
pub struct Seasonality {
    start_year: i32,
    /// Year and month pairs left out of the calculation, as typed.
    ignored_months: String,
    /// `ignored_months` read as (year, zero-based month).
    ignored: Vec<(i32, u32)>,
    values: IndicatorValues,
    stepper: Stepper<State>,
    history: [Vec<(i32, f64)>; 12],
    year_counts: BTreeMap<i32, usize>,
    before_last_history: [usize; 12],
    before_last_year: Option<i32>,
    table: StudyTable,
    projection: Vec<StudyProjection>,
    /// Complete monthly boxes; false retains saved legacy bands.
    month_boxes: bool,
    /// Cached captions in projection order.
    projection_texts: Vec<String>,
    /// One per line: Expected, Previous close, Average, Standard deviation, Months.
    colors: [Color32; 5],
    /// Colour of a rising or unchanged month's line, box and cells.
    positive_color: Color32,
    /// Colour of a falling month's line, box and cells.
    negative_color: Color32,
    /// The change, in percent, from which a cell or box takes its full colour.
    color_cutoff: f64,
    /// Cells from transparent to opaque at the cutoff and untinted deviations, as saved
    /// before the 10% to 50% ramp.
    original_cells: bool,
    show_averages: bool,
    show_std_dev: bool,
    show_positive: bool,
    table_position: TablePosition,
    /// The table's width in percent of the pane, 0 to fit its cells.
    table_width: f64,
    /// The table's height in percent of the pane, 0 to fit its rows.
    table_height: f64,
    visible: bool,
    /// The chart's interval, from `set_timeframe`; `None` until a chart sets one.
    timeframe: Option<Timeframe>,
    /// The instrument's time zone and session, which date intraday bars.
    days: ExchangeDays,
    /// The instrument's price decimals, which the price lines keep while the other lines use
    /// their own units.
    price_precision: Option<usize>,
    /// Month and close of each requested monthly bar, in time order; empty without them.
    monthly: Vec<((i32, u32), f64)>,
    /// The completed months of `monthly` the history and values were calculated from.
    completed: Vec<((i32, u32), f64)>,
}

#[derive(Clone, Debug)]
struct State {
    source: usize,
    latest_source: Option<usize>,
    month: Option<((i32, u32), f64)>,
    /// Bars with a close in `month`.
    month_bars: usize,
    previous_close: Option<f64>,
    row: [f64; 5],
}

impl Default for State {
    fn default() -> Self {
        Self {
            source: 0,
            latest_source: None,
            month: None,
            month_bars: 0,
            previous_close: None,
            row: [f64::NAN; 5],
        }
    }
}

impl Seasonality {
    /// Seasonality from 2015 on.
    pub fn new() -> Self {
        let gray = palette::GRAY;
        Self {
            start_year: 2015,
            ignored_months: String::new(),
            ignored: Vec::new(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            history: Default::default(),
            year_counts: BTreeMap::new(),
            before_last_history: [0; 12],
            before_last_year: None,
            table: StudyTable {
                title: "Seasonality".into(),
                columns: [
                    "Year", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
                    "Nov", "Dec",
                ]
                .map(String::from)
                .to_vec(),
                rows: Vec::new(),
                ..Default::default()
            },
            projection: Vec::new(),
            month_boxes: true,
            projection_texts: Vec::new(),
            colors: [palette::UP, gray, gray, gray, gray],
            positive_color: palette::UP,
            negative_color: Color32::from_rgb(242, 55, 69),
            color_cutoff: 10.0,
            original_cells: false,
            show_averages: true,
            show_std_dev: true,
            show_positive: true,
            table_position: TablePosition::BottomCenter,
            table_width: 100.0,
            table_height: 95.0,
            visible: true,
            timeframe: None,
            days: ExchangeDays::default(),
            price_precision: None,
            monthly: Vec::new(),
            completed: Vec::new(),
        }
    }

    /// Counts the changes of months from `year` on.
    pub fn with_start_year(mut self, year: i32) -> Self {
        self.start_year = year;
        self
    }

    /// Colours of rising or unchanged months and of falling months: their price lines,
    /// monthly boxes and cells. Older saved historical bands retain their Style colours.
    pub fn with_colors(mut self, positive: Color32, negative: Color32) -> Self {
        self.colors[0] = positive;
        self.positive_color = positive;
        self.negative_color = negative;
        self
    }

    /// Select the presentation stored by templates and settings snapshots.
    pub(in crate::studies) fn set_month_boxes(&mut self, enabled: bool) {
        self.month_boxes = enabled;
    }

    /// The chart symbol's monthly bars, on every interval but one month, whose own bars are
    /// monthly. None before a chart sets the interval.
    fn monthly_request(&self) -> Option<StudyDataRequest> {
        self.timeframe
            // A custom 30-day interval lasts as long as `Month1` but is not calendar months.
            .filter(|timeframe| match timeframe {
                Timeframe::Month1 => false,
                Timeframe::Months(count) => count.get() != 1,
                _ => true,
            })
            .map(|_| StudyDataRequest {
                symbol: String::new(),
                timeframe: Some(Timeframe::Month1),
                metric: None,
            })
    }
}

/// Match the time axis: interpolate within history, extrapolate the last distinct spacing.
fn month_end_index(data: &[Bar], end: chrono::DateTime<chrono::Utc>) -> f64 {
    let right = data
        .partition_point(|bar| bar.time < end)
        .min(data.len() - 1);
    let left = data[..right]
        .iter()
        .rposition(|bar| bar.time < data[right].time)
        .unwrap_or(right);
    let step = if left == right {
        1.0
    } else {
        (data[right].time - data[left].time).as_seconds_f64() / (right - left) as f64
    };
    right as f64 + (end - data[right].time).as_seconds_f64() / step
}

/// Whether the chart's bars are shorter than a day, which dates them by the exchange's trading
/// day rather than their UTC date. Unknown intervals count as a day or longer.
fn intraday(timeframe: Option<Timeframe>) -> bool {
    timeframe.is_some_and(|timeframe| timeframe.duration_ms() < Timeframe::Day1.duration_ms())
}

/// The year and zero-based month of a chart bar: of its exchange trading day on intraday charts,
/// of its UTC date when `daily`.
fn month_of(days: &ExchangeDays, daily: bool, bar: &Bar) -> (i32, u32) {
    let day = days.day(bar, daily);
    (day.year(), day.month0())
}

/// A month's change in percent from the previous month's close, divided by the close's
/// magnitude so a month on negative prices keeps the sign of its move. A previous close of 0
/// gives an infinite or undefined change, which the callers leave out.
fn month_change(base: f64, last: f64) -> f64 {
    // Same operations as `last / base - 1.0` for a positive close, so its values are unchanged.
    (last / base.abs() - base.signum()) * 100.0
}

impl Default for Seasonality {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads comma-separated YYYY-MM entries as years and zero-based months; empty entries do
/// not exclude anything.
fn ignored_months(list: &str) -> Result<Vec<(i32, u32)>, String> {
    let mut months = Vec::new();
    for entry in list
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let month = entry
            .split_once('-')
            .filter(|(year, month)| {
                year.len() == 4
                    && month.len() == 2
                    && year
                        .bytes()
                        .chain(month.bytes())
                        .all(|b| b.is_ascii_digit())
            })
            .and_then(|(year, month)| {
                let month: u32 = month.parse().ok()?;
                (1..=12)
                    .contains(&month)
                    .then(|| (year.parse().ok(), month - 1))
            })
            .and_then(|(year, month)| Some((year?, month)))
            .ok_or_else(|| {
                format!("cannot read {entry:?}: write each month as YYYY-MM, such as 2020-03")
            })?;
        months.push(month);
    }
    Ok(months)
}

impl Indicator for Seasonality {
    fn is_overlay(&self) -> bool {
        false
    }

    fn plots_on_price(&self) -> bool {
        true
    }

    /// The plots are prices on every pane.
    fn scale(&self) -> crate::studies::StudyScale {
        crate::studies::StudyScale::Main
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            height: Some(super::performance::table_pane_height(&self.table)),
            ..Default::default()
        }
    }

    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    /// The interval decides whether monthly bars are requested and how chart bars are dated.
    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.timeframe = Some(timeframe);
        // Monthly charts read their own bars; drop monthly bars of an earlier interval.
        if self.monthly_request().is_none() {
            self.monthly.clear();
        }
    }

    /// The instrument's time zone and session date intraday bars; its price decimals stay with
    /// the price lines. Returns whether the dating changed.
    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        self.price_precision = instrument
            .and_then(crate::scales::instrument_price_precision)
            .map(usize::from);
        self.days.set(instrument)
    }

    /// The chart symbol's monthly bars on every interval but one month.
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        self.monthly_request().into_iter().collect()
    }

    /// The month before the starting year, whose close the first January change is measured
    /// from.
    fn data_start(&self, _: &StudyDataRequest) -> Option<chrono::DateTime<chrono::Utc>> {
        self.start_year
            .checked_sub(1)
            .and_then(|year| NaiveDate::from_ymd_opt(year, 12, 1))
            .map(|day| day.and_time(NaiveTime::MIN).and_utc())
    }

    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        self.monthly.clear();
        if let Some(source) = self
            .monthly_request()
            .and_then(|request| sources.iter().find(|source| source.request == request))
        {
            for bar in source.bars.iter().filter(|bar| bar.close.is_finite()) {
                let date = bar.time.date_naive();
                let key = (date.year(), date.month0());
                match self.monthly.last_mut() {
                    Some((last, close)) if *last == key => *close = bar.close,
                    _ => self.monthly.push((key, bar.close)),
                }
            }
            // Months out of time order count as none supplied.
            if !self.monthly.is_sorted_by_key(|(key, _)| *key) {
                self.monthly.clear();
            }
        }
        self.update(data, from);
    }

    crate::studies::inputs::study_inputs!(self;
        start_year: integer("Starting year", 0, 9999),
        ignored_months: text("Ignored months", |text, _| ignored_months(text).map(drop)),
        positive_color: color("Positive colour"),
        negative_color: color("Negative colour"),
        color_cutoff: number("Colour intensity cutoff (%)", 0.01, f64::MAX),
        original_cells: toggle("Original cell colours") if original_cells in Vec::new(),
        show_averages: toggle("Show averages"),
        show_std_dev: toggle("Show standard deviation"),
        show_positive: toggle("Show percent positive"),
        table_position: choice("Table position", TablePosition::ALL),
        table_width: number("Table width (%)", 0.0, 100.0),
        table_height: number("Table height (%)", 0.0, 100.0)
    ; changed, previous => {
        if changed == "ignored_months" {
            match ignored_months(&self.ignored_months) {
                Ok(months) => self.ignored = months,
                Err(reason) => {
                    // The input macro has already assigned the refused text.
                    if let crate::studies::InputValue::Text(text) = previous {
                        self.ignored_months = text;
                    }
                    return Err(crate::studies::StudyError::InvalidInput {
                        id: changed.into(),
                        reason,
                    });
                }
            }
        }
    });

    fn name(&self) -> &str {
        "Seasonality"
    }

    fn desc(&self) -> &str {
        "Seasonality - Monthly projection from the average change of the month in past years"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update_data(data, 0, &[]);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let len = self.values.len();
        let daily = !intraday(self.timeframe);
        // The month in progress is the later of the last monthly bar's and the last chart bar's.
        let current = (self.monthly.last().map(|(month, _)| *month))
            .max(data.last().map(|bar| month_of(&self.days, daily, bar)));
        let complete = self
            .monthly
            .partition_point(|(month, _)| Some(*month) < current);
        // A month completing, or the first monthly bars, recalculates every bar.
        let changed = self.monthly[..complete] != self.completed[..];
        if changed {
            self.completed.clear();
            self.completed.extend_from_slice(&self.monthly[..complete]);
        }
        if !changed && len > 0 && from == len && data.len() == len {
            return;
        }
        let start = if !changed && len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        if start == 0 {
            for history in &mut self.history {
                history.clear();
            }
            self.year_counts.clear();
            for pair in self.completed.windows(2) {
                let ((year, month), change) = (pair[1].0, month_change(pair[0].1, pair[1].1));
                if year >= self.start_year && change.is_finite() {
                    self.history[month as usize].push((year, change));
                }
            }
        } else if start < len {
            for (history, &len) in self.history.iter_mut().zip(&self.before_last_history) {
                history.truncate(len);
            }
            if let Some(year) = self.before_last_year {
                let count = self.year_counts.get_mut(&year).unwrap();
                *count -= 1;
                if *count == 0 {
                    self.year_counts.remove(&year);
                }
            }
        }
        self.before_last_year = None;
        // Monthly bars give the history and the closes; otherwise the chart's bars do.
        let monthly = !self.completed.is_empty();
        self.stepper
            .run(data, start, &mut self.values, |state, bar| {
                let source = state.source;
                state.source += 1;
                let last = source + 1 == data.len();
                if last {
                    self.before_last_history = self.history.each_ref().map(Vec::len);
                    self.before_last_year = None;
                }
                if !bar.close.is_finite() {
                    return IndicatorValue::None;
                }
                state.latest_source = Some(source);
                let key = month_of(&self.days, daily, bar);
                if key.0 >= self.start_year {
                    *self.year_counts.entry(key.0).or_default() += 1;
                    if last {
                        self.before_last_year = Some(key.0);
                    }
                }
                let new_month = state.month.is_none_or(|(other, _)| other != key);
                state.month_bars = if new_month { 1 } else { state.month_bars + 1 };
                if let Some((done, last)) = state.month.filter(|(other, _)| *other != key)
                    && !monthly
                {
                    let change = state.previous_close.map(|base| month_change(base, last));
                    if let Some(change) =
                        change.filter(|c| c.is_finite() && done.0 >= self.start_year)
                    {
                        self.history[done.1 as usize].push((done.0, change));
                    }
                    state.previous_close = Some(last);
                }
                state.month = Some((key, bar.close));
                if new_month {
                    state.row = [f64::NAN; 5];
                    // The close of the last month completed before this one.
                    let base = if monthly {
                        let before = self.completed.partition_point(|(month, _)| *month < key);
                        before.checked_sub(1).map(|at| self.completed[at].1)
                    } else {
                        state.previous_close
                    };
                    if let Some(base) = base {
                        let past: Vec<f64> = self.history[key.1 as usize]
                            .iter()
                            .filter(|&&(year, _)| {
                                year < key.0 && !self.ignored.contains(&(year, key.1))
                            })
                            .map(|&(_, change)| change)
                            .collect();
                        if !past.is_empty() {
                            let n = past.len() as f64;
                            let average = past.iter().sum::<f64>() / n;
                            let deviation = if past.len() > 1 {
                                (past.iter().map(|c| (c - average).powi(2)).sum::<f64>()
                                    / (n - 1.0))
                                    .sqrt()
                            } else {
                                f64::NAN
                            };
                            state.row = [
                                base * (1.0 + base.signum() * average / 100.0),
                                base,
                                average,
                                deviation,
                                n,
                            ];
                        }
                    }
                }
                IndicatorValue::Multiple(state.row.to_vec())
            });
        if !data.is_empty() {
            self.values.set_value(4, 0, f64::NAN);
        }
        let state = self.stepper.state();
        // A year's row appears with its first completed month, of the monthly bars or of the
        // chart's bars, whose last month is in progress.
        let mut years: BTreeMap<i32, [Option<f64>; 12]> = if monthly {
            (self.completed.iter())
                .map(|((year, _), _)| *year)
                .filter(|year| *year >= self.start_year)
                .map(|year| (year, [None; 12]))
                .collect()
        } else {
            (self.year_counts.iter())
                .filter(|&(&year, &count)| {
                    state.month.is_none_or(|((current, _), _)| current != year)
                        || count != state.month_bars
                })
                .map(|(&year, _)| (year, [None; 12]))
                .collect()
        };
        let fill = |value: f64, full: f64| {
            let reached = (value.abs() / full).min(1.0);
            let opacity = if self.original_cells {
                reached
            } else {
                0.1 + 0.4 * reached
            };
            (if value < 0.0 {
                self.negative_color
            } else {
                self.positive_color
            })
            .gamma_multiply(opacity as f32)
        };
        let mut summaries = [Vec::new(), Vec::new(), Vec::new()];
        let mut summary_colors = [Vec::new(), Vec::new(), Vec::new()];
        for (month, history) in self.history.iter().enumerate() {
            for &(year, change) in history {
                years.entry(year).or_insert([None; 12])[month] = Some(change);
            }
            let changes = || {
                history
                    .iter()
                    .copied()
                    .filter(|&(year, _)| !self.ignored.contains(&(year, month as u32)))
            };
            let n = changes().count() as f64;
            let mean = changes().map(|(_, change)| change).sum::<f64>() / n;
            let deviation = if n > 1.0 {
                (changes()
                    .map(|(_, change)| (change - mean).powi(2))
                    .sum::<f64>()
                    / (n - 1.0))
                    .sqrt()
            } else {
                f64::NAN
            };
            let positive =
                changes().filter(|(_, change)| *change >= 0.0).count() as f64 / n * 100.0;
            // A percentage, a plain number and a whole percentage, all without a sign.
            for (index, (value, decimals, percent)) in
                [(mean, 2, true), (deviation, 2, false), (positive, 0, true)]
                    .into_iter()
                    .enumerate()
            {
                let value = value.is_finite().then_some(value);
                summaries[index].push(StudyCell::Number {
                    value,
                    decimals,
                    percent,
                });
                summary_colors[index].push(match (index, value) {
                    (_, None) => EMPTY_FILL,
                    (0, Some(value)) => fill(value, self.color_cutoff),
                    (1, Some(_)) if self.original_cells => Color32::TRANSPARENT,
                    (1, Some(_)) => LABEL_FILL,
                    (_, Some(value)) => fill(value - 50.0, 50.0),
                });
            }
        }
        self.table.rows.clear();
        self.table.cell_colors.clear();
        for (year, changes) in years {
            let mut row = vec![StudyCell::Text(year.to_string())];
            let mut colors = vec![LABEL_FILL];
            for (month, change) in changes.into_iter().enumerate() {
                let (cell, color) = match change {
                    Some(_) if self.ignored.contains(&(year, month as u32)) => {
                        (StudyCell::Text("Skipped".into()), EMPTY_FILL)
                    }
                    Some(change) => (
                        StudyCell::Percent(Some(change)),
                        fill(change, self.color_cutoff),
                    ),
                    None => (StudyCell::Percent(None), EMPTY_FILL),
                };
                row.push(cell);
                colors.push(color);
            }
            self.table.rows.push(row);
            self.table.cell_colors.push(colors);
        }
        for (((label, shown), cells), colors) in [
            ("Average", self.show_averages),
            ("Standard deviation", self.show_std_dev),
            ("Positive", self.show_positive),
        ]
        .into_iter()
        .zip(summaries)
        .zip(summary_colors)
        {
            if shown {
                self.table.rows.push(
                    std::iter::once(StudyCell::Text(label.into()))
                        .chain(cells)
                        .collect(),
                );
                self.table
                    .cell_colors
                    .push(std::iter::once(LABEL_FILL).chain(colors).collect());
            }
        }
        self.table.position = self.table_position;
        self.table.width = share(self.table_width);
        self.table.height = share(self.table_height);
        self.projection.clear();
        self.projection_texts.clear();
        if self.month_boxes {
            for &year in self.year_counts.keys() {
                for month in 1..=12 {
                    let Some(first_day) = NaiveDate::from_ymd_opt(year, month, 1) else {
                        continue;
                    };
                    // The month's bars trade after the close before its first day, as dated.
                    let (Some(start), Some(end)) = (
                        self.days.close_before(first_day, daily),
                        first_day
                            .checked_add_months(Months::new(1))
                            .and_then(|next| self.days.close_before(next, daily)),
                    ) else {
                        continue;
                    };
                    let first = data.partition_point(|bar| bar.time < start);
                    let last = data.partition_point(|bar| bar.time < end);
                    let Some((i, expected, base, average)) = (first..last).find_map(|i| {
                        let expected = self.values.value(0, i)?;
                        let base = self.values.value(1, i)?;
                        let average = self.values.value(2, i)?;
                        (expected.is_finite() && base.is_finite() && average.is_finite())
                            .then_some((i, expected, base, average))
                    }) else {
                        continue;
                    };
                    let to = month_end_index(data, end);
                    if to.is_finite() && to > i as f64 {
                        self.projection.push(StudyProjection {
                            bars: i as f64..to,
                            top: expected.max(base),
                            bottom: expected.min(base),
                            plot: 0,
                        });
                        let average = if average == 0.0 { 0.0 } else { average };
                        self.projection_texts.push(format!("{average:+.2}%"));
                    }
                }
            }
        } else if let Some(i) = self.stepper.state().latest_source
            && let (Some(expected), Some(base)) = (self.values.value(0, i), self.values.value(1, i))
            && let Some(end) = self
                .days
                .day(&data[i], daily)
                .with_day(1)
                .and_then(|day| day.checked_add_months(Months::new(1)))
                .and_then(|day| self.days.close_before(day, daily))
        {
            let to = month_end_index(data, end);
            if to.is_finite() && to > i as f64 {
                self.projection.push(StudyProjection {
                    bars: i as f64..to,
                    top: expected.max(base),
                    bottom: expected.min(base),
                    plot: 0,
                });
            }
        }
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn table(&self) -> Option<&StudyTable> {
        Some(&self.table)
    }

    fn projections(&self) -> &[StudyProjection] {
        &self.projection
    }

    fn settings(&self) -> crate::studies::StudySettings {
        let mut settings = crate::studies::settings::declared_settings(self);
        settings.seasonality_month_boxes = self.month_boxes;
        settings
    }

    fn projection_text(&self, projection: &StudyProjection) -> Option<&str> {
        if !self.month_boxes || !projection.bars.start.is_finite() {
            return None;
        }
        let i = self
            .projection
            .binary_search_by(|band| band.bars.start.total_cmp(&projection.bars.start))
            .ok()?;
        let band = self.projection.get(i)?;
        if band.bars != projection.bars
            || band.top != projection.top
            || band.bottom != projection.bottom
            || band.plot != projection.plot
        {
            return None;
        }
        self.projection_texts.get(i).map(String::as_str)
    }

    fn projections_closed(&self) -> bool {
        self.month_boxes
    }

    fn projection_fill_color(&self, projection: &StudyProjection) -> Color32 {
        let average = self
            .values
            .value(2, projection.bars.start as usize)
            .unwrap_or(0.0);
        let opacity = (0.1 + 0.4 * (average.abs() / self.color_cutoff).min(1.0)) * 255.0;
        // Percentage arithmetic can put a half-byte tie just below it; retain old saves' rounding.
        let opacity = if self.month_boxes {
            opacity + 8.0 * f64::EPSILON * opacity
        } else {
            opacity
        };
        let alpha = opacity.round() as u8;
        (if average < 0.0 {
            self.negative_color
        } else {
            self.positive_color
        })
        .gamma_multiply_u8(alpha)
    }

    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: if line < 2 {
                LineStyle::Dashed
            } else {
                LineStyle::Solid
            },
            plot_type: PlotType::StepLine,
            visible: line < 2,
        }
    }

    /// Average, Standard deviation and Months are readouts of lines hidden by default, which
    /// the data window lists.
    fn legend_visible(&self, line: usize) -> bool {
        line < self.colors.len()
    }

    /// The status line lists the Expected and Previous close prices.
    fn legend_lines(&self) -> Vec<usize> {
        vec![0, 1]
    }

    /// Prices for Expected and Previous close, a percentage for Average, a plain two-decimal
    /// number for Standard deviation and a whole count for Months.
    fn format_plot_value(&self, line: usize, value: f64) -> String {
        use crate::scales::StudyFormat;
        match line {
            2 => StudyFormat::Percent.format(value, Some(2)),
            3 => StudyFormat::Fixed(2).format(value, None),
            4 => StudyFormat::Fixed(0).format(value, None),
            _ => self.format_value(value),
        }
    }

    /// The instrument's price decimals, so a chart passes every line to `format_plot_value`.
    fn precision(&self) -> Option<usize> {
        self.price_precision
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        if line != 0 && !(self.month_boxes && line == 1) {
            return None;
        }
        Some(if self.values.value(2, bar)? < 0.0 {
            self.negative_color
        } else {
            self.positive_color
        })
    }

    fn fills(&self) -> Vec<crate::studies::StudyFill> {
        if self.month_boxes {
            return Vec::new();
        }
        let tint =
            |color: Color32| Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 51);
        vec![crate::studies::StudyFill {
            first: crate::studies::FillBoundary::Plot(0),
            second: crate::studies::FillBoundary::Plot(1),
            color: tint(self.positive_color),
            inverted_color: Some(tint(self.negative_color)),
        }]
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

    // Monthly projections cannot follow source bars onto another symbol or interval.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }

    fn line_names(&self) -> Vec<String> {
        [
            "Expected",
            "Previous close",
            "Average",
            "Standard deviation",
            "Months",
        ]
        .map(String::from)
        .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Bar;
    use crate::studies::*;
    use chrono::{TimeZone, Utc};

    /// The heatmap has its own pane while the projection box and both price plots stay above it.
    #[cfg(feature = "widget")]
    #[test]
    fn seasonality_heatmap_has_its_pane_and_projects_on_the_price_pane() {
        use crate::model::BarData;
        use crate::widget::{Chart, PaneId, test_frames};

        let mut close = 100.0;
        let bars: Vec<Bar> = (0..39)
            .map(|i| {
                let month = i % 12 + 1;
                close *= if month % 2 == 1 { 1.06 } else { 0.97 };
                Bar::new(
                    Utc.with_ymd_and_hms(2021 + i / 12, month as u32, 1, 0, 0, 0)
                        .unwrap(),
                    close,
                    close,
                    close,
                    close,
                    1.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars.clone()));
        let id = chart.add_indicator(Box::new(Seasonality::new()));
        let ctx = egui::Context::default();
        test_frames::shapes(&ctx, &mut chart, 0.0, Vec::new());
        let painted = test_frames::shapes(&ctx, &mut chart, 0.1, Vec::new());
        assert_eq!(chart.panes().len(), 2);
        let pane = chart.series_pane(id).unwrap();
        assert_ne!(pane, PaneId::MAIN);
        let heading_y = painted
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Year" => Some(text.pos.y),
                _ => None,
            })
            .unwrap();
        let study = chart.indicators().next().unwrap().1;
        let fill = study.projection_fill_color(study.projections().last().unwrap());
        let projection = painted
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
                _ => None,
            })
            .expect("the remaining-month projection is painted");
        assert!(projection.bottom() < heading_y);
        let previous_close: Vec<_> = painted
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::LineSegment { points, .. }
                    if points.iter().all(|point| {
                        (point.y
                            - chart
                                .get_chart_mapping()
                                .price_to_y(study.values().value(1, 38).unwrap()))
                        .abs()
                            < 0.5
                    }) =>
                {
                    Some(points)
                }
                _ => None,
            })
            .collect();
        assert!(!previous_close.is_empty());
        assert!(
            previous_close
                .iter()
                .all(|points| points.iter().all(|point| point.y < heading_y))
        );
        // Four years and three summary rows: 22 * (7 + 2) + 40.
        assert!((chart.pane_height(pane).unwrap() - 238.0).abs() < 0.5);
        // A table fitted to its rows needs no more pane than that.
        let mut fitted = Chart::new(BarData::from_bars(bars));
        let mut fitted_study = Seasonality::new();
        fitted_study
            .set_input("table_height", InputValue::Number(0.0))
            .unwrap();
        let fitted_id = fitted.add_indicator(Box::new(fitted_study));
        test_frames::shapes(&egui::Context::default(), &mut fitted, 0.0, Vec::new());
        let fitted_pane = fitted.series_pane(fitted_id).unwrap();
        assert!((fitted.pane_height(fitted_pane).unwrap() - 238.0).abs() < 0.5);
        assert_eq!(study.scale(), StudyScale::None);
        let mut options = chart.chart_options().clone();
        options.crosshair.mode = crate::config::CrosshairMode::Magnet;
        options.crosshair.horz_line_color = Color32::GOLD;
        options.crosshair.horz_line_style = crate::model::LineStyle::Solid;
        options.crosshair.vert_line_visible = false;
        chart.set_chart_options(options);
        let pointer = egui::pos2(projection.left(), heading_y - 35.0);
        let hovered = test_frames::shapes(
            &ctx,
            &mut chart,
            0.2,
            vec![egui::Event::PointerMoved(pointer)],
        );
        assert!(
            hovered.iter().any(|shape| matches!(shape,
                egui::Shape::LineSegment { points, stroke }
                if stroke.color == Color32::GOLD
                    && points.iter().all(|point| (point.y - pointer.y).abs() < 0.5)
            )),
            "the heatmap crosshair must not snap to price plots drawn in another pane"
        );
        assert!(chart.move_series_to_pane(id, PaneId::MAIN));
        assert_eq!(chart.panes().len(), 1);
        let study = chart.indicators().next().unwrap().1;
        assert!(study.is_overlay());
        assert_eq!(study.scale(), StudyScale::Main);
    }

    fn heatmap_bars() -> Vec<Bar> {
        [
            (2020, 12, 100.0),
            (2021, 1, 112.0),
            (2021, 3, 114.24),
            (2022, 1, 110.8128),
            (2022, 3, 115.245312),
            (2023, 1, 149.8189056),
            // February 2023 is in progress, so January 2023 is complete.
            (2023, 2, 149.8189056),
        ]
        .into_iter()
        .map(|(year, month, close)| {
            Bar::new(
                Utc.with_ymd_and_hms(year, month, 28, 0, 0, 0).unwrap(),
                close,
                close,
                close,
                close,
                1.0,
            )
        })
        .collect()
    }

    fn monthly_box_bars() -> Vec<Bar> {
        [
            (2022, 12, 28, 100.0),
            (2023, 1, 28, 101.0),
            (2023, 2, 28, 111.1),
            (2023, 12, 28, 200.0),
            (2024, 1, 1, 201.0),
            (2024, 1, 28, 202.0),
            (2024, 2, 1, 210.0),
            (2024, 2, 28, 220.0),
            (2024, 3, 1, 220.0),
        ]
        .into_iter()
        .map(|(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        })
        .collect()
    }

    /// User colours reach the cells, falling line and remaining-month box through settings,
    /// and a template round trip retains them. Cells run from 10% to 50% of their colour, while
    /// saved studies keep theirs.
    #[test]
    fn seasonality_cells_take_the_change_colours_through_settings_and_templates() {
        let bars = heatmap_bars();
        let mut study = ConfiguredStudy::new(Box::new(Seasonality::new()));
        study.calculate(&bars);
        let table = study.table().unwrap();
        let fills = &table.cell_colors;
        assert_eq!(fills.len(), table.rows.len());
        assert!(fills.iter().all(|row| row.len() == table.columns.len()));
        // January 2021 rose 12%, past the cutoff: half the positive colour. January 2022 fell
        // 3%, three tenths of the cutoff: 0.1 + 0.4 * 0.3 = 22% of the negative colour.
        assert_eq!(fills[1][1].to_array(), [4, 77, 65, 128]);
        assert_eq!(fills[2][1].to_array(), [53, 12, 15, 56]);
        // Both Marches rose, so 100% positive, 50 from 50%: half the positive colour.
        assert_eq!(fills[6][3].to_array(), [4, 77, 65, 128]);
        let grey = Color32::from_rgba_unmultiplied(120, 123, 134, 51);
        assert_eq!(fills[0][0], grey);
        let empty = Color32::from_rgba_unmultiplied(120, 123, 134, 128);
        assert_eq!(fills[0][1], empty);
        assert_eq!(fills[5][3], grey);

        assert_eq!(
            (table.position, table.width, table.height),
            (TablePosition::BottomCenter, Some(1.0), Some(0.95))
        );
        for (id, value) in [
            ("start_year", InputValue::Integer(2015)),
            ("positive_color", InputValue::Color(palette::UP)),
            (
                "negative_color",
                InputValue::Color(Color32::from_rgb(242, 55, 69)),
            ),
        ] {
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .map(|input| &input.value),
                Some(&value),
                "{id}"
            );
        }

        // The Expected plot's Style colour is not the positive colour.
        let mut settings = study.settings();
        settings.plots[0].color = Color32::RED;
        study
            .apply_settings(
                &[
                    ("positive_color".into(), InputValue::Color(Color32::GOLD)),
                    ("negative_color".into(), InputValue::Color(palette::BLUE)),
                    ("ignored_months".into(), InputValue::Text("2021-01".into())),
                ],
                settings,
            )
            .unwrap();
        study.calculate(&bars);
        let text = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
        let saved: StudyTemplate = serde_json::from_str(&text).unwrap();
        let mut restored = saved.create().unwrap();
        for study in [&mut study as &mut dyn Indicator, restored.as_mut()] {
            // Through March 2022, whose one earlier March rose 2%: 18% of the positive colour.
            study.calculate(&bars[..5]);
            assert_eq!(
                study
                    .projection_fill_color(study.projections().last().unwrap())
                    .to_array(),
                [46, 39, 0, 46]
            );
            study.calculate(&bars);
            let table = study.table().unwrap();
            // January 2022 fell 3%, January 2023 rose 30%.
            assert_eq!(table.cell_colors[2][1].to_array(), [9, 22, 56, 56]);
            assert_eq!(table.cell_colors[3][1].to_array(), [128, 108, 0, 128]);
            assert_eq!(table.cell_colors[1][1], empty);
            assert_eq!(table.rows[1][1], StudyCell::Text("Skipped".into()));
            assert_eq!(study.plot_color(0, 4), Some(Color32::GOLD));
            assert_eq!(study.plot_color(0, 5), Some(palette::BLUE));
            assert_eq!(
                study
                    .projection_fill_color(study.projections().last().unwrap())
                    .to_array(),
                [9, 22, 56, 56]
            );
            assert_eq!(study.settings().plots[0].color, Color32::RED);
        }

        // Literal settings accepted on origin/main before monthly box captions existed.
        let bars = monthly_box_bars();
        for text in [
            r#"{"name":"Seasonality","inputs":[["start_year",{"Integer":2015}],["ignored_months",{"Text":""}],["positive_color",{"Color":[8,153,129,255]}],["negative_color",{"Color":[242,54,69,255]}],["color_cutoff",{"Number":10.0}],["show_averages",{"Toggle":true}],["show_std_dev",{"Toggle":true}],["show_positive",{"Toggle":true}],["table_position",{"Choice":7}],["table_width",{"Number":100.0}],["table_height",{"Number":95.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Dotted","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":3,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,0,0,0],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[18,25,36,77],"inverted_color":[29,12,4,89],"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"None"}"#,
            r#"{"name":"Seasonality","inputs":[["start_year",{"Integer":2015}],["ignored_months",{"Text":""}],["positive_color",{"Color":[8,153,129,255]}],["negative_color",{"Color":[242,54,69,255]}],["color_cutoff",{"Number":10.0}],["show_averages",{"Toggle":true}],["show_std_dev",{"Toggle":true}],["show_positive",{"Toggle":true}],["table_position",{"Choice":7}],["table_width",{"Number":100.0}],["table_height",{"Number":95.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Dotted","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":3,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,0,0,0],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[18,25,36,77],"inverted_color":[29,12,4,89],"visible":false,"independent":true}],"gradients":[]},"visible":true,"scale":"None"}"#,
            r#"{"name":"Seasonality","inputs":[["start_year",{"Integer":2015}],["positive_color",{"Color":[8,153,129,255]}],["negative_color",{"Color":[242,54,69,255]}],["color_cutoff",{"Number":10.0}],["table_position",{"Choice":7}],["table_width",{"Number":100.0}],["table_height",{"Number":95.0}],["source",{"Source":{"Price":"Close"}}]],"settings":{"plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Dotted","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":3,"hidden_intervals":[]},"visible":true,"scale":"Main"}"#,
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let mut restored = saved.create().unwrap();
            for _ in 0..2 {
                restored.calculate(&bars[..8]);
                // Saved cells keep their ramp: both Januaries rose 1%, a tenth of the cutoff,
                // and their zero deviation has no tint.
                let cells = &restored.table().unwrap().cell_colors;
                assert_eq!(cells[3][1].to_array(), [1, 15, 13, 26]);
                assert_eq!(cells[4][1], Color32::TRANSPARENT);
                assert_eq!(restored.projections().len(), 1);
                assert_eq!(restored.projections()[0].bars.start, 7.0);
                assert_eq!(
                    restored
                        .projection_fill_color(&restored.projections()[0])
                        .a(),
                    127
                );
                assert_eq!(restored.plot_color(1, 6), None);
                assert_eq!(restored.settings().plots, saved.settings.plots);
                let style = restored.settings().fills[0];
                let old = saved.settings.fills.first();
                assert_eq!(style.color.a(), old.map_or(51, |fill| fill.color.a()));
                assert_eq!(style.visible, old.is_none_or(|fill| fill.visible));
                if let Some(old) = old {
                    assert_eq!(style, *old);
                }
                assert_eq!(restored.fills().is_empty(), !style.visible);
                assert!(!restored.projections_closed());
                assert_eq!(restored.projection_text(&restored.projections()[0]), None);
                restored = StudyTemplate::from_study(restored.as_ref())
                    .create()
                    .unwrap();
            }
        }
        let mut fresh = ConfiguredStudy::new(Box::new(Seasonality::new()));
        fresh.calculate(&bars);
        let text = serde_json::to_string(&StudyTemplate::from_study(&fresh)).unwrap();
        let saved: StudyTemplate = serde_json::from_str(&text).unwrap();
        let mut restored = saved.create().unwrap();
        restored.calculate(&bars);
        assert_eq!(restored.projections().len(), 2);
        assert!(restored.fills().is_empty());
        assert!(restored.projections_closed());
        assert_eq!(
            restored.projection_text(&restored.projections()[0]),
            Some("+1.00%")
        );
        assert_eq!(
            restored.projection_text(&restored.projections()[1]),
            Some("+10.00%")
        );
        let before = fresh.snapshot_settings();
        let mut legacy = fresh.settings();
        legacy.seasonality_month_boxes = false;
        fresh
            .apply_settings(
                &[
                    ("positive_color".into(), InputValue::Color(Color32::GOLD)),
                    ("color_cutoff".into(), InputValue::Number(2.0)),
                ],
                legacy,
            )
            .unwrap();
        fresh.calculate(&bars);
        assert!(fresh.projections().is_empty());
        fresh.restore_settings(&before).unwrap();
        fresh.calculate(&bars);
        assert_eq!(fresh.projections().len(), 2);
        assert_eq!(
            fresh.projection_text(&fresh.projections()[0]),
            Some("+1.00%")
        );
        assert_eq!(fresh.projection_fill_color(&fresh.projections()[0]).a(), 36);
        assert_eq!(fresh.plot_color(1, 4), Some(palette::UP));
        let mut refused = fresh.settings();
        refused.seasonality_month_boxes = false;
        assert!(
            fresh
                .apply_settings(
                    &[("ignored_months".into(), InputValue::Text("bad".into()))],
                    refused
                )
                .is_err()
        );
        fresh.calculate(&bars);
        assert_eq!(fresh.projections().len(), 2);
        assert_eq!(fresh.settings(), before.settings);
        let mut nested =
            ConfiguredStudy::new(Box::new(ConfiguredStudy::new(Box::new(Seasonality::new()))));
        let mut legacy = nested.settings();
        legacy.seasonality_month_boxes = false;
        nested.apply_settings(&[], legacy).unwrap();
        nested.calculate(&bars[..8]);
        assert_eq!(nested.projections().len(), 1);
        assert!(!nested.projections_closed());
        let saved = StudyTemplate::from_study(&nested);
        assert!(!saved.settings.seasonality_month_boxes);
        assert!(!saved.create().unwrap().projections_closed());
        // A host constructor may reuse this registered name without being the built-in.
        let mut factory = IndicatorFactory::new();
        factory.register("Seasonality", || {
            Box::new(
                CustomIndicator::new("Seasonality", |bars| {
                    vec![IndicatorValue::Multiple(vec![1.0; 5]); bars.len()]
                })
                .with_line_count(5),
            )
        });
        let host = factory.create("Seasonality").unwrap();
        let mut host = StudyTemplate::from_study(host.as_ref())
            .create_with(&factory)
            .unwrap();
        let mut settings = host.settings();
        settings.seasonality_month_boxes = true;
        host.apply_settings(&[], settings).unwrap();
        host.calculate(&bars);
        assert!(!host.projections_closed());
        assert_eq!(host.values().value(0, 4), Some(1.0));
    }

    /// Row switches, exclusions and the cutoff affect the calculated heatmap; malformed
    /// exclusions leave its input, values and table intact.
    #[test]
    fn seasonality_inputs_hide_rows_skip_months_and_refuse_malformed_lists() {
        struct Case {
            input: Option<(&'static str, InputValue)>,
            labels: &'static [&'static str],
            average: Option<f64>,
            jan_sd: Option<f64>,
            mar_sd: Option<f64>,
            skipped: bool,
            negative: [u8; 4],
            projection: [u8; 4],
        }
        let defaults = || Case {
            input: None,
            labels: &["Average", "Standard deviation", "Positive"],
            average: Some(13.0),
            jan_sd: Some(16.522711641858304),
            mar_sd: Some(std::f64::consts::SQRT_2),
            skipped: false,
            negative: [53, 12, 15, 56],
            projection: [2, 43, 36, 71],
        };
        let bars = heatmap_bars();
        for case in [
            defaults(),
            Case {
                input: Some(("show_averages", InputValue::Toggle(false))),
                labels: &["Standard deviation", "Positive"],
                average: None,
                ..defaults()
            },
            Case {
                input: Some(("show_std_dev", InputValue::Toggle(false))),
                labels: &["Average", "Positive"],
                jan_sd: None,
                mar_sd: None,
                ..defaults()
            },
            Case {
                input: Some(("show_positive", InputValue::Toggle(false))),
                labels: &["Average", "Standard deviation"],
                ..defaults()
            },
            Case {
                input: Some(("ignored_months", InputValue::Text("2023-01".into()))),
                average: Some(4.5),
                jan_sd: Some(10.606601717798213),
                skipped: true,
                ..defaults()
            },
            Case {
                input: Some((
                    "ignored_months",
                    InputValue::Text("2021-01, 2022-03".into()),
                )),
                average: Some(13.5),
                jan_sd: Some(23.33452377915607),
                mar_sd: None,
                projection: [53, 12, 15, 56],
                ..defaults()
            },
            Case {
                input: Some(("color_cutoff", InputValue::Number(30.0))),
                negative: [34, 8, 10, 36],
                projection: [1, 25, 21, 41],
                ..defaults()
            },
        ] {
            let mut study = Seasonality::new();
            if let Some((id, value)) = case.input {
                study.set_input(id, value).unwrap();
            }
            study.calculate(&bars);
            let table = study.table().unwrap();
            let labels: Vec<_> = table.rows[4..]
                .iter()
                .map(|row| match &row[0] {
                    StudyCell::Text(label) => label.as_str(),
                    _ => panic!("a row label"),
                })
                .collect();
            assert_eq!(labels, case.labels);
            for (label, column, expected) in [
                ("Average", 1, case.average),
                ("Standard deviation", 1, case.jan_sd),
                ("Standard deviation", 3, case.mar_sd),
            ] {
                let got = table
                    .rows
                    .iter()
                    .find(|row| row[0] == StudyCell::Text(label.into()))
                    .and_then(|row| match row[column] {
                        StudyCell::Number { value, .. } => value,
                        _ => panic!("a summary number"),
                    });
                match expected {
                    Some(expected) => assert!(
                        (got.unwrap() - expected).abs() < 1e-9,
                        "{label}, column {column}"
                    ),
                    None => assert_eq!(got, None, "{label}, column {column}"),
                }
            }
            if case.skipped {
                assert_eq!(table.rows[3][1], StudyCell::Text("Skipped".into()));
                assert_eq!(
                    table.rows[6][1],
                    StudyCell::Number {
                        value: Some(50.0),
                        decimals: 0,
                        percent: true
                    }
                );
                // No distance from 50%: a tenth of the positive colour.
                assert_eq!(table.cell_colors[6][1].to_array(), [1, 15, 13, 26]);
            } else {
                let StudyCell::Percent(Some(change)) = table.rows[3][1] else {
                    panic!("January change")
                };
                assert!((change - 30.0).abs() < 1e-9);
            }
            assert_eq!(table.cell_colors[2][1].to_array(), case.negative);
            assert_eq!(
                study
                    .projection_fill_color(study.projections().last().unwrap())
                    .to_array(),
                case.projection
            );
        }
        let mut study = Seasonality::new();
        study
            .set_input(
                "ignored_months",
                InputValue::Text("2021-01, 2022-01, 2023-01".into()),
            )
            .unwrap();
        study.calculate(&bars);
        let table = study.table().unwrap();
        for row in &table.rows[4..] {
            assert!(matches!(row[1], StudyCell::Number { value: None, .. }));
        }
        assert_eq!(study.values().value(4, 5), None);
        assert!(
            study
                .projections()
                .iter()
                .all(|band| band.bars.start != 5.0)
        );
        assert!(
            study
                .projections()
                .iter()
                .any(|band| band.bars.start == 4.0)
        );
        study
            .set_input(
                "ignored_months",
                InputValue::Text("2021-01,, 2021-01,".into()),
            )
            .unwrap();
        study.calculate(&bars);
        let before = study.table().unwrap().clone();
        let values = study.values().clone();
        for text in [
            "2023-13",
            "2023",
            "March 2023",
            "23-01",
            "2023-1",
            "2023-00",
            "2023/01",
            "-2023-01",
        ] {
            assert!(
                matches!(study.set_input("ignored_months", InputValue::Text(text.into())), Err(StudyError::InvalidInput { id, .. }) if id == "ignored_months")
            );
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|input| input.id == "ignored_months")
                    .unwrap()
                    .value,
                InputValue::Text("2021-01,, 2021-01,".into())
            );
            assert_eq!(study.table().unwrap(), &before);
            for line in 0..5 {
                for bar in 0..bars.len() {
                    assert_eq!(study.values().value(line, bar), values.value(line, bar));
                }
            }
        }
        for (id, value) in [
            ("table_position", InputValue::Choice(0)),
            ("table_width", InputValue::Number(50.0)),
            ("table_height", InputValue::Number(25.0)),
        ] {
            study.set_input(id, value).unwrap();
        }
        study.calculate(&bars);
        let table = study.table().unwrap();
        assert_eq!(
            (table.position, table.width, table.height),
            (TablePosition::TopLeft, Some(0.5), Some(0.25))
        );
    }

    /// Table cells and summaries count completed months only, a year's row appearing with its
    /// first; projections use earlier years only.
    #[test]
    fn seasonality_heatmap_and_remaining_month_use_calendar_changes() {
        let bars: Vec<_> = [
            (2022, 12, 28, 100.0),
            (2023, 1, 28, 110.0),
            (2023, 2, 28, 99.0),
            (2023, 12, 28, 200.0),
            (2024, 1, 15, 210.0),
        ]
        .into_iter()
        .map(|(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        })
        .collect();
        let mut study = ConfiguredStudy::new(Box::new(Seasonality::new()));
        study.set_bar_clock(&crate::model::BarClock::new(crate::model::Timeframe::Day1));
        study.calculate(&bars);
        let negative: Vec<_> = [
            (2022, 12, 28, -100.0),
            (2023, 1, 28, -90.0),
            (2023, 2, 28, -100.0),
            (2023, 12, 28, -100.0),
            (2024, 1, 28, -90.0),
            (2024, 2, 10, -100.0),
        ]
        .into_iter()
        .map(|(y, m, d, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        })
        .collect();
        let unchanged: Vec<_> = [
            (2020, 12, 100.0),
            (2021, 1, 100.0),
            (2021, 12, 200.0),
            (2022, 1, 210.0),
            (2022, 12, 300.0),
            (2023, 1, 336.0),
        ]
        .into_iter()
        .map(|(y, m, c)| {
            Bar::new(
                Utc.with_ymd_and_hms(y, m, 28, 0, 0, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        })
        .collect();
        // The month in progress, January 2024 or 2023 or February 2024, is in no cell and no
        // summary, and a year whose only month it is has no row. January changes of 0% and 5%
        // are positive.
        for (data, years, rows) in [
            (
                bars.as_slice(),
                ["2022", "2023"].as_slice(),
                [
                    ("2023", 1, Some(10.0)),
                    ("2023", 2, Some(-10.0)),
                    ("Average", 1, Some(10.0)),
                    ("Standard deviation", 1, None),
                    ("Standard deviation", 2, None),
                    ("Positive", 1, Some(100.0)),
                    ("2022", 12, None),
                ]
                .as_slice(),
            ),
            (
                unchanged.as_slice(),
                ["2020", "2021", "2022"].as_slice(),
                [
                    ("2021", 1, Some(0.0)),
                    ("2022", 1, Some(5.0)),
                    ("Average", 1, Some(2.5)),
                    ("Positive", 1, Some(100.0)),
                ]
                .as_slice(),
            ),
            // A rise from -100 to -90 is +10% and a fall from -90 to -100 is -11.11%.
            (
                &negative[..5],
                ["2022", "2023"].as_slice(),
                [
                    ("2023", 1, Some(10.0)),
                    ("2023", 2, Some(-100.0 / 9.0)),
                    ("Average", 1, Some(10.0)),
                    ("Positive", 1, Some(100.0)),
                    ("Positive", 2, Some(0.0)),
                ]
                .as_slice(),
            ),
            (
                &negative[..],
                ["2022", "2023", "2024"].as_slice(),
                [
                    ("2024", 1, Some(10.0)),
                    ("2024", 2, None),
                    ("Average", 2, Some(-100.0 / 9.0)),
                ]
                .as_slice(),
            ),
        ] {
            study.calculate(data);
            let table = study.table().expect("Seasonality heatmap");
            let labels: Vec<_> = table.rows[..table.rows.len() - 3]
                .iter()
                .map(|row| row[0].clone())
                .collect();
            let years: Vec<_> = years
                .iter()
                .map(|&year| StudyCell::Text(year.into()))
                .collect();
            assert_eq!(labels, years);
            let percent = |label: &str, month| {
                let row = table
                    .rows
                    .iter()
                    .find(|row| row.first() == Some(&StudyCell::Text(label.into())))
                    .unwrap();
                match row[month] {
                    StudyCell::Percent(value) | StudyCell::Number { value, .. } => value,
                    _ => panic!("a numeric cell"),
                }
            };
            for &(label, month, expected) in rows {
                match expected {
                    Some(expected) => assert!(
                        (percent(label, month).unwrap() - expected).abs() < 1e-9,
                        "{label}"
                    ),
                    None => assert_eq!(percent(label, month), None, "{label}"),
                }
            }
        }
        // Each box starts at the previous close and moves the way its caption reads.
        let january: [(f64, f64, &str); 1] = [(-100.0, -90.0, "+10.00%")];
        let february: [(f64, f64, &str); 2] =
            [(-100.0, -90.0, "+10.00%"), (-90.0, -100.0, "-11.11%")];
        for (data, boxes) in [
            (&negative[..5], january.as_slice()),
            (&negative[..], february.as_slice()),
        ] {
            study.calculate(data);
            assert_eq!(study.projections().len(), boxes.len());
            for (band, &(base, expected, caption)) in study.projections().iter().zip(boxes) {
                assert!((band.top - expected.max(base)).abs() < 1e-9);
                assert!((band.bottom - expected.min(base)).abs() < 1e-9);
                assert_eq!(study.projection_text(band), Some(caption));
            }
        }
        study.calculate(&bars);
        let zone = study
            .projections()
            .last()
            .expect("remaining month projection");
        assert_eq!(zone.bars.start, 4.0);
        // The last two bars are 18 days apart. February 1 is 17/18 of a slot after January 15.
        assert!((zone.bars.end - (4.0 + 17.0 / 18.0)).abs() < 1e-10);
        assert!((zone.top - 220.0).abs() < 1e-9);
        assert_eq!(zone.bottom, 200.0);
        let mut history = monthly_box_bars();
        let check = |study: &dyn Indicator, jan: f64, feb: f64, captions: [&str; 2]| {
            assert_eq!(study.projections().len(), 2);
            for (band, (range, base, expected), caption) in study
                .projections()
                .iter()
                .zip([(4.0..6.0, 200.0, jan), (6.0..8.0, 202.0, feb)])
                .zip(captions)
                .map(|((band, values), caption)| (band, values, caption))
            {
                assert_eq!(band.bars, range);
                assert!((band.top - expected.max(base)).abs() < 1e-9);
                assert!((band.bottom - expected.min(base)).abs() < 1e-9);
                assert_eq!(study.projection_text(band), Some(caption));
            }
        };
        let mut monthly = ConfiguredStudy::new(Box::new(Seasonality::new()));
        monthly.calculate(&history[..8]);
        monthly.update(&history, 8);
        check(&monthly, 202.0, 222.2, ["+1.00%", "+10.00%"]);
        monthly.update(&history, history.len());
        check(&monthly, 202.0, 222.2, ["+1.00%", "+10.00%"]);
        // Replacing a value-bearing opening tick removes its geometry and cached caption.
        monthly.calculate(&history[..5]);
        assert_eq!(monthly.projections().len(), 1);
        let opening = history[4].clone();
        history[4] = Bar::whitespace(opening.time);
        monthly.update(&history[..5], 4);
        assert!(monthly.projections().is_empty());
        monthly.update(&history[..6], 5);
        assert_eq!(monthly.projections()[0].bars.start, 5.0);
        assert_eq!(
            monthly.projection_text(&monthly.projections()[0]),
            Some("+1.00%")
        );
        history[4] = opening;
        monthly.update(&history, 4);
        check(&monthly, 202.0, 222.2, ["+1.00%", "+10.00%"]);
        history[8] = Bar::whitespace(history[8].time);
        monthly.update(&history, 8);
        check(&monthly, 202.0, 222.2, ["+1.00%", "+10.00%"]);
        history[8] = Bar::new(history[8].time, 220.0, 220.0, 220.0, 220.0, 1.0);
        monthly.update(&history, 8);
        check(&monthly, 202.0, 222.2, ["+1.00%", "+10.00%"]);
        history[1] = Bar::new(history[1].time, 102.0, 102.0, 102.0, 102.0, 1.0);
        monthly.update(&history, 1);
        check(&monthly, 204.0, 220.02156862745096, ["+2.00%", "+8.92%"]);
        let stale = monthly.projections()[0].clone();
        monthly.calculate(&history[..4]);
        assert!(monthly.projections().is_empty());
        assert_eq!(monthly.projection_text(&stale), None);
        // A positive average applied to a negative previous close projects above it.
        let mut negative_base = monthly_box_bars();
        for bar in &mut negative_base[3..] {
            bar.open = -bar.open;
            bar.high = -bar.high;
            bar.low = -bar.low;
            bar.close = -bar.close;
        }
        monthly.calculate(&negative_base);
        assert!((monthly.projections()[0].top + 198.0).abs() < 1e-9);
        assert_eq!(monthly.projections()[0].bottom, -200.0);
        assert_eq!(
            monthly.projection_text(&monthly.projections()[0]),
            Some("+1.00%")
        );
        assert_eq!(monthly.plot_color(1, 4), Some(palette::UP));
        // Equal-valued adjacent months still have distinct calendar boxes, including leap February.
        for bar in &mut history {
            bar.open = 100.0;
            bar.high = 100.0;
            bar.low = 100.0;
            bar.close = 100.0;
        }
        monthly.calculate(&history);
        assert_eq!(
            monthly
                .projections()
                .iter()
                .map(|band| band.bars.clone())
                .collect::<Vec<_>>(),
            [4.0..6.0, 6.0..8.0]
        );
        assert!(monthly.projections().iter().all(|band| band.top == 100.0
            && band.bottom == 100.0
            && monthly.projection_text(band) == Some("+0.00%")));
        history[6] = Bar::whitespace(history[6].time);
        history[7] = Bar::whitespace(history[7].time);
        monthly.calculate(&history);
        assert_eq!(monthly.projections()[0].bars, 4.0..6.0);
        assert!(
            monthly
                .projections()
                .iter()
                .all(|band| band.bars.start != 6.0)
        );
        #[cfg(feature = "widget")]
        {
            use crate::chart::{coords::ChartMapping, indicators::hit_test_indicator};
            use crate::model::BarData;
            use crate::studies::ChartState;
            use egui::{Rect, pos2, vec2};

            let mut bars = bars;
            bars.extend(
                (16..=31).map(|day| {
                    Bar::whitespace(Utc.with_ymd_and_hms(2024, 1, day, 0, 0, 0).unwrap())
                }),
            );
            study.calculate(&bars);
            let mut state = ChartState::new(BarData::from_bars(bars));
            state.time_scale_mut().set_width(80.0);
            state.time_scale_mut().set_bar_spacing(8.0);
            state.time_scale_mut().set_right_offset(0.0);
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(80.0, 200.0));
            for overlay in [true, false] {
                study.set_overlay(overlay);
                state.fit_price_scale([&study as &dyn Indicator]);
                let price = state.price_scale().map(Default::default(), 0.0, 200.0);
                assert!(price.range().min <= 200.0 && price.range().max >= 220.0);
                if !overlay {
                    assert_eq!(study.scale(), StudyScale::None);
                    continue;
                }
                let coords = ChartMapping::new(rect, 8.0, 12, 20, 0.0, price);
                assert!(
                    hit_test_indicator(
                        pos2(coords.idx_to_x(16), price.price_to_y(210.0)),
                        &study,
                        0,
                        12..21,
                        &coords,
                        |value| price.price_to_y(value),
                        crate::chart::rendering::PlotLayer::Foreground,
                    )
                    .is_some(),
                    "the remaining-month band must be selectable in whitespace"
                );
            }
        }
    }

    /// Away from a monthly chart the study requests the chart symbol's monthly bars from the
    /// December before its starting year and measures months from them, leaving out the month
    /// in progress; without them it dates the chart's bars by the exchange's trading day.
    #[test]
    fn seasonality_reads_monthly_bars_and_dates_chart_bars_by_exchange() {
        use crate::model::{BarClock, TimezoneId};

        let bar = |time: &str, close: f64| {
            Bar::new(time.parse().unwrap(), close, close, close, close, 1.0)
        };
        let request = StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Month1),
            metric: None,
        };
        let mut study = Seasonality::new();
        study.set_timeframe(Timeframe::Min1);
        assert_eq!(study.data_requests(), [request.clone()]);
        assert_eq!(
            study.data_start(&request),
            "2014-12-01T00:00:00Z".parse().ok()
        );
        let monthly = [
            bar("2020-12-01T00:00:00Z", 100.0),
            bar("2021-01-01T00:00:00Z", 110.0),
            bar("2021-12-01T00:00:00Z", 200.0),
            bar("2022-01-01T00:00:00Z", 240.0),
            bar("2022-12-01T00:00:00Z", 300.0),
            // January 2023 is in progress.
            bar("2023-01-01T00:00:00Z", 330.0),
        ];
        let minutes = [
            bar("2023-01-09T15:00:00Z", 330.0),
            bar("2023-01-09T15:01:00Z", 330.0),
        ];
        study.update_data(
            &minutes,
            0,
            &[StudyData {
                request: request.clone(),
                bars: &monthly,
                clock: BarClock::new(Timeframe::Month1),
                instrument: None,
                timeframe: Timeframe::Month1,
                chart: None,
            }],
        );
        // December 2022 closed at 300 and the Januaries of 2021 and 2022 rose 10% and 20%.
        let values: Vec<_> = (0..5).map(|line| study.values().value(line, 1)).collect();
        for (value, expected) in values.iter().zip([345.0, 300.0, 15.0, 50f64.sqrt(), 2.0]) {
            assert!(
                value.is_some_and(|value| (value - expected).abs() < 1e-9),
                "{values:?}"
            );
        }
        let table = study.table().unwrap();
        let labels: Vec<_> = table.rows.iter().map(|row| row[0].clone()).collect();
        let expected: Vec<_> = [
            "2020",
            "2021",
            "2022",
            "Average",
            "Standard deviation",
            "Positive",
        ]
        .map(|label| StudyCell::Text(label.into()))
        .into();
        assert_eq!(labels, expected);
        for (row, change) in [(1, 10.0), (2, 20.0)] {
            assert!(
                matches!(table.rows[row][1], StudyCell::Percent(Some(value))
                    if (value - change).abs() < 1e-9),
                "{:?}",
                table.rows[row]
            );
        }
        // A monthly chart reads its own bars; a 30-day interval does not follow the calendar.
        study.set_timeframe(Timeframe::Month1);
        assert!(study.data_requests().is_empty());
        study.set_timeframe(Timeframe::Custom(
            std::num::NonZeroU64::new(30 * 86_400).unwrap(),
        ));
        assert_eq!(study.data_requests(), [request]);

        // Hourly bars of an exchange nine hours east of UTC: 16:00 UTC on 31 January is
        // already 1 February there.
        let mut study = Seasonality::new();
        study.set_timeframe(Timeframe::Hour1);
        let redated = study.set_instrument(Some(
            &Instrument::new("TOKYO").with_time_zone(TimezoneId::fixed_offset(9 * 3600).unwrap()),
        ));
        study.calculate(&[
            bar("2023-12-29T03:00:00Z", 100.0),
            bar("2024-01-31T05:00:00Z", 105.0),
            bar("2024-01-31T16:00:00Z", 110.0),
            bar("2024-02-29T05:00:00Z", 99.0),
            bar("2024-03-01T01:00:00Z", 99.0),
        ]);
        let row = &study.table().unwrap().rows[1];
        assert_eq!(row[0], StudyCell::Text("2024".into()));
        for (month, change) in [(1, 5.0), (2, 99.0 / 1.05 - 100.0)] {
            assert!(
                matches!(row[month], StudyCell::Percent(Some(value))
                    if (value - change).abs() < 1e-9),
                "{row:?}"
            );
        }
        assert!(redated);
    }

    /// The data window lists Average, Standard deviation and Months, which stay off the chart,
    /// in their own units, and the summary rows read without a sign.
    #[cfg(feature = "widget")]
    #[test]
    fn seasonality_readouts_and_summaries_use_their_units() {
        use crate::model::BarData;
        use crate::widget::{Chart, test_frames};

        let bars: Vec<Bar> = [
            (2020, 12, 100.0),
            (2021, 1, 110.0),
            (2021, 12, 100.0),
            (2022, 1, 120.0),
            (2022, 12, 100.0),
            (2023, 1, 90.0),
            (2023, 2, 90.0),
        ]
        .into_iter()
        .map(|(year, month, close)| {
            Bar::new(
                Utc.with_ymd_and_hms(year, month, 28, 0, 0, 0).unwrap(),
                close,
                close,
                close,
                close,
                1.0,
            )
        })
        .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_instrument(Some(Instrument::new("X").with_tick_size(0.001)));
        chart.add_indicator(Box::new(Seasonality::new()));
        let ctx = egui::Context::default();
        test_frames::shapes(&ctx, &mut chart, 0.0, Vec::new());
        let painted = test_frames::shapes(&ctx, &mut chart, 0.1, Vec::new());
        // January 2023 projects 15% over December's 100 from Januaries of +10% and +20%.
        let readouts: Vec<_> = chart
            .study_values_at(5)
            .into_iter()
            .filter(|row| row.study == "Seasonality")
            .map(|row| (row.plot, row.formatted))
            .collect();
        let expected: Vec<_> = [
            ("Expected", "115.000"),
            ("Previous close", "100.000"),
            ("Average", "15.00%"),
            ("Standard deviation", "7.07"),
            ("Months", "2"),
        ]
        .map(|(plot, text)| (plot.to_owned(), Some(text.to_owned())))
        .into();
        assert_eq!(readouts, expected);
        let study = chart.indicators().next().unwrap().1;
        assert!((2..5).all(|line| !study.plot_style(line).visible));
        assert_eq!(study.legend_lines(), [0, 1]);
        // The January summaries of +10%, +20% and -10%.
        let texts: Vec<_> = painted
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        for summary in ["6.67%", "15.28", "67%"] {
            assert!(texts.contains(&summary), "{summary} in {texts:?}");
        }
    }
}
