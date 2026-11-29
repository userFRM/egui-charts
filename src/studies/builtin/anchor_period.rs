//! Calendar periods of exchange trading days, at whose start anchored studies restart.

use super::vwap::trading_day;
use crate::model::{Bar, Instrument, SessionWindow, TimezoneId};
use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, Offset, TimeZone, Utc};

/// A calendar period of trading days.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnchorPeriod {
    /// Each trading day.
    #[default]
    Session,
    /// Each ISO week, Monday to Sunday.
    Week,
    /// Each calendar month.
    Month,
    /// Each calendar quarter: January to March, April to June, July to September, October to December.
    Quarter,
    /// Each calendar year.
    Year,
    /// Each decade, 2020 to 2029 for example.
    Decade,
    /// Each century, 2000 to 2099 for example.
    Century,
}

impl AnchorPeriod {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Week => "Week",
            Self::Month => "Month",
            Self::Quarter => "Quarter",
            Self::Year => "Year",
            Self::Decade => "Decade",
            Self::Century => "Century",
        }
    }

    /// Identifies the period that holds trading day `day`.
    pub(super) fn key(self, day: NaiveDate) -> (i32, u32) {
        match self {
            Self::Session => (day.year(), day.ordinal()),
            Self::Week => (day.iso_week().year(), day.iso_week().week()),
            Self::Month => (day.year(), day.month()),
            Self::Quarter => (day.year(), (day.month() - 1) / 3),
            Self::Year => (day.year(), 0),
            Self::Decade => (day.year().div_euclid(10), 0),
            Self::Century => (day.year().div_euclid(100), 0),
        }
    }

    /// The number of the period holding trading day `day`, counted on one grid for all time so
    /// that `n` consecutive periods can be grouped by `index / n`: days since the common era, ISO
    /// weeks from Monday 1970-01-05, months, quarters, years, decades or centuries.
    pub(super) fn index(self, day: NaiveDate) -> i64 {
        let year = i64::from(day.year());
        match self {
            Self::Session => i64::from(day.num_days_from_ce()),
            Self::Week => (day - NaiveDate::from_ymd_opt(1970, 1, 5).unwrap())
                .num_days()
                .div_euclid(7),
            Self::Month => year * 12 + i64::from(day.month0()),
            Self::Quarter => year * 4 + i64::from(day.month0() / 3),
            Self::Year => year,
            Self::Decade => year.div_euclid(10),
            Self::Century => year.div_euclid(100),
        }
    }
}

/// The exchange time zone and trading session supplied by the chart instrument; UTC
/// without session windows until one is supplied.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ExchangeDays(Option<(TimezoneId, Vec<SessionWindow>)>);

impl ExchangeDays {
    /// Takes the instrument's time zone and session. Returns whether they changed.
    pub(super) fn set(&mut self, instrument: Option<&Instrument>) -> bool {
        let next = instrument.map(|instrument| {
            (
                instrument.time_zone.clone().unwrap_or_else(TimezoneId::utc),
                instrument
                    .session
                    .as_ref()
                    .map_or_else(Vec::new, |s| s.windows.clone()),
            )
        });
        let changed = self.0 != next;
        self.0 = next;
        changed
    }

    /// The trading day of each bar, counted as `VolumeWeightedAvgPrice` counts them: the UTC
    /// date when no two consecutive bars share one (bars of a day or longer), otherwise the
    /// exchange date, a session window that spans midnight opening the next trading day.
    pub(super) fn of(&self, data: &[Bar]) -> Vec<NaiveDate> {
        let daily = data
            .windows(2)
            .all(|pair| pair[0].time.date_naive() != pair[1].time.date_naive());
        data.iter().map(|bar| self.day(bar, daily)).collect()
    }

    /// Whether `bar` opens at 00:00 in its exchange time zone, independently of its date label.
    pub(super) fn opens_at_midnight(&self, bar: &Bar) -> bool {
        let zone = self
            .0
            .as_ref()
            .map_or_else(TimezoneId::utc, |(zone, _)| zone.clone());
        let utc = bar.time.naive_utc();
        let local = utc
            .checked_add_offset(zone.offset_from_utc_datetime(&utc).fix())
            .unwrap_or(utc);
        local.time() == NaiveTime::MIN
    }

    /// Trading day with the caller's already established daily/intraday classification.
    pub(super) fn day(&self, bar: &Bar, daily: bool) -> NaiveDate {
        if daily {
            return bar.time.date_naive();
        }
        let (zone, windows) = self.0.as_ref().map_or(
            (crate::model::TimezoneId::utc(), &[][..]),
            |(zone, windows)| (zone.clone(), windows.as_slice()),
        );
        trading_day(bar.time, &zone, windows)
    }

    /// When regular trading before trading day `next` last closes: the latest close of a session
    /// window at or before the first instant of `next`, or that instant when no window closes in
    /// the week before it. `next` starts at its exchange midnight, or the evening before at the
    /// earliest open of a window that spans midnight, as [`day`](Self::day) counts it, and at UTC
    /// midnight for `daily`, which has no windows.
    pub(super) fn close_before(&self, next: NaiveDate, daily: bool) -> Option<DateTime<Utc>> {
        let midnight = |date: NaiveDate| date.and_time(NaiveTime::MIN);
        if daily {
            return Some(midnight(next).and_utc());
        }
        let (zone, windows) = self
            .0
            .as_ref()
            .map_or((TimezoneId::utc(), &[][..]), |(zone, windows)| {
                (zone.clone(), windows.as_slice())
            });
        let instant = |local| crate::model::local_instant(zone.clone(), local);
        let spanning_open = windows
            .iter()
            .filter(|w| w.close <= w.open && w.open > NaiveTime::MIN)
            .map(|w| w.open)
            .min();
        let start = match spanning_open {
            Some(open) => instant(next.pred_opt()?.and_time(open))?,
            None => instant(midnight(next))?,
        };
        let mut latest = None;
        for back in 1..=7 {
            let date = next.checked_sub_days(Days::new(back))?;
            for window in windows.iter().filter(|w| w.days.contains(&date.weekday())) {
                // A window from 00:00 to 00:00 lies within its opening day.
                let close = if window.open == NaiveTime::MIN && window.close == NaiveTime::MIN {
                    midnight(date.succ_opt()?)
                } else {
                    date.and_time(window.close)
                };
                latest = latest.max(instant(close).filter(|close| *close <= start));
            }
        }
        Some(latest.unwrap_or(start))
    }
}

#[cfg(all(test, feature = "timezones"))]
mod tests {
    use super::*;
    use crate::model::Session;
    use chrono::{NaiveTime, Weekday};

    /// The instrument's zone and session move intraday bars to the exchange trading day,
    /// while bars a day or longer keep their UTC date.
    #[test]
    fn trading_days_follow_the_instrument_session() {
        let hour = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
        let chicago = Instrument::new("CHICAGO")
            .with_time_zone(TimezoneId::named("America/Chicago").unwrap())
            .with_session(Session::new([SessionWindow::new(
                [Weekday::Mon, Weekday::Tue],
                hour(17),
                hour(16),
            )]));
        let new_york = Instrument::new("NEW YORK")
            .with_time_zone(TimezoneId::named("America/New_York").unwrap());
        let bars =
            |times: [&str; 2]| times.map(|t| Bar::new(t.parse().unwrap(), 1.0, 1.0, 1.0, 1.0, 1.0));
        let date = |d: &str| d.parse::<NaiveDate>().unwrap();
        for (instrument, bar, expected) in [
            (
                Some(&new_york),
                bars(["2024-01-02T05:00:00Z"; 2])[0].clone(),
                true,
            ),
            (
                Some(&chicago),
                bars(["2026-03-02T23:00:00Z"; 2])[0].clone(),
                false,
            ),
            (
                Some(&new_york),
                bars(["2024-01-02T00:00:00Z"; 2])[0].clone(),
                false,
            ),
        ] {
            let mut days = ExchangeDays::default();
            days.set(instrument);
            assert_eq!(days.opens_at_midnight(&bar), expected);
        }
        // 15:00 and 17:00 in Chicago on Monday 2 March 2026; daily bars at 00:00 UTC.
        let intraday = bars(["2026-03-02T21:00:00Z", "2026-03-02T23:00:00Z"]);
        let daily = bars(["2024-01-04T00:00:00Z", "2024-01-05T00:00:00Z"]);
        for (instrument, data, want) in [
            (None, &intraday, ["2026-03-02", "2026-03-02"]),
            (Some(&chicago), &intraday, ["2026-03-02", "2026-03-03"]),
            (Some(&new_york), &daily, ["2024-01-04", "2024-01-05"]),
        ] {
            let mut days = ExchangeDays::default();
            assert_eq!(days.set(instrument), instrument.is_some());
            assert_eq!(
                days.of(data),
                want.map(date),
                "{:?}",
                instrument.map(|i| &i.symbol)
            );
        }
    }
}
