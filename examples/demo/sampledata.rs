//! Deterministic sample-data generation and the symbol catalog.
//!
//! Historical backfill gives every symbol a reproducible synthetic
//! price series seeded from its name. Switching symbols therefore yields a
//! stable, distinct chart rather than random noise that changes each frame.

use chrono::{DateTime, Utc};
use egui_charts::model::{Bar, Instrument, SymbolType};

pub(crate) const SAMPLE_LOGO: &str = "bytes://demo/sample-logo.svg";
pub(crate) const SAMPLE_LOGO_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="32" cy="32" r="32" fill="#455a64"/><rect x="16" y="34" width="8" height="14" rx="1" fill="#fff"/><rect x="28" y="24" width="8" height="24" rx="1" fill="#fff"/><rect x="40" y="16" width="8" height="32" rx="1" fill="#fff"/></svg>"##;

/// The continuous contract: `INDEXFZ2026` until its roll, `INDEXFH2027` after it.
pub const CONTINUOUS_FUTURES: &str = "INDEXF1!";

/// The March contract's premium over the December one at the roll, in price ticks: without
/// back adjustment the continuous contract's prices step up by this much at the roll.
pub const ROLL_TICKS: i64 = 2_000;

/// The New York time of the futures' daily settlement, 15:00 Central time.
pub const SETTLEMENT_TIME: chrono::NaiveTime = chrono::NaiveTime::from_hms_opt(16, 0, 0).unwrap();

/// A tradable instrument the demo knows how to render, including the seed and
/// starting price used to synthesize its bars.
pub struct DemoSymbol {
    pub symbol: &'static str,
    pub company_name: &'static str,
    pub exchange: &'static str,
    pub start_price: f64,
    pub seed: u64,
}

impl DemoSymbol {
    /// The instrument catalog backing both the symbol-search dialog and the
    /// deterministic series generator.
    pub fn catalog() -> &'static [DemoSymbol] {
        &[
            DemoSymbol {
                symbol: "TOKENA",
                company_name: "Sample token A / US Dollar",
                exchange: "Crypto",
                start_price: 42_500.0,
                seed: 1,
            },
            DemoSymbol {
                symbol: "TOKENB",
                company_name: "Sample token B / US Dollar",
                exchange: "Crypto",
                start_price: 2_300.0,
                seed: 7,
            },
            DemoSymbol {
                symbol: "STOCKA",
                company_name: "Sample stock A",
                exchange: "Stocks",
                start_price: 189.0,
                seed: 13,
            },
            DemoSymbol {
                symbol: "STOCKB",
                company_name: "Sample stock B",
                exchange: "Stocks",
                start_price: 415.0,
                seed: 23,
            },
            DemoSymbol {
                symbol: "STOCKC",
                company_name: "Sample stock C",
                exchange: "Stocks",
                start_price: 880.0,
                seed: 29,
            },
            DemoSymbol {
                symbol: "STOCKD",
                company_name: "Sample stock D",
                exchange: "Stocks",
                start_price: 175.0,
                seed: 37,
            },
            DemoSymbol {
                symbol: "INDEXA",
                company_name: "Sample index A",
                exchange: "Index",
                start_price: 5_100.0,
                seed: 41,
            },
            DemoSymbol {
                symbol: "FOREXA",
                company_name: "Sample currency A / US Dollar",
                exchange: "Forex",
                start_price: 1.08,
                seed: 53,
            },
            DemoSymbol {
                symbol: "INDEXFZ2026",
                company_name: "Sample index A futures, December 2026",
                exchange: "Futures",
                start_price: 5_100.0,
                seed: 59,
            },
            DemoSymbol {
                symbol: "INDEXFH2027",
                company_name: "Sample index A futures, March 2027",
                exchange: "Futures",
                start_price: 5_120.0,
                seed: 61,
            },
            DemoSymbol {
                symbol: CONTINUOUS_FUTURES,
                company_name: "Sample index A futures, continuous",
                exchange: "Futures",
                start_price: 5_120.0,
                seed: 67,
            },
            // Neutral name for published screenshots: no real ticker with made-up prices.
            DemoSymbol {
                symbol: "SAMPLE",
                company_name: "Synthetic ETF sample",
                exchange: "Synthetic",
                start_price: 735.0,
                seed: 1,
            },
        ]
    }

    /// Look up an instrument by ticker, falling back to the first entry so the
    /// demo always has something to draw.
    pub fn find(symbol: &str) -> &'static DemoSymbol {
        let cat = Self::catalog();
        cat.iter()
            .find(|s| s.symbol.eq_ignore_ascii_case(symbol))
            .unwrap_or(&cat[0])
    }

    /// The tickers of earlier releases of the demo, which saved layouts, watchlists, alerts and
    /// drawings may still name, with the ticker that replaced each.
    pub(crate) const FORMER: [(&'static str, &'static str); 10] = [
        ("BTCUSD", "TOKENA"),
        ("ETHUSD", "TOKENB"),
        ("AAPL", "STOCKA"),
        ("MSFT", "STOCKB"),
        ("NVDA", "STOCKC"),
        ("TSLA", "STOCKD"),
        ("SPX", "INDEXA"),
        ("EURUSD", "FOREXA"),
        ("ESZ2026", "INDEXFZ2026"),
        ("ESH2027", "INDEXFH2027"),
    ];

    /// `text` with each former ticker in it replaced by the current one. `text` is a symbol, a
    /// spread over symbols or a caption; symbols are runs of the characters a `SymbolExpression`
    /// reads as a symbol, so only whole symbols are replaced.
    pub fn current(text: &str) -> String {
        let symbol_char = |c: char| c.is_alphanumeric() || matches!(c, '.' | ':' | '_' | '!');
        let mut current = String::with_capacity(text.len());
        for run in text.split_inclusive(|c: char| !symbol_char(c)) {
            let symbol = run.trim_end_matches(|c: char| !symbol_char(c));
            current.push_str(
                Self::FORMER
                    .iter()
                    .find(|(former, _)| *former == symbol)
                    .map_or(symbol, |(_, new)| new),
            );
            current.push_str(&run[symbol.len()..]);
        }
        current
    }

    /// Points a chart saved before the instruments were renamed at the current ones: its symbol,
    /// its drawings document and the symbol inputs and captions of its studies.
    pub fn rename_former(snapshot: &mut egui_charts::widget::ChartSnapshot) {
        snapshot.symbol = Self::current(&snapshot.symbol);
        if let Some(serde_json::Value::String(symbol)) = snapshot
            .drawings
            .as_mut()
            .and_then(|drawings| drawings.get_mut("symbol"))
        {
            *symbol = Self::current(symbol);
        }
        for saved in &mut snapshot.studies {
            for (_, value) in &mut saved.study.inputs {
                if let egui_charts::studies::InputValue::Symbol(symbol) = value {
                    *symbol = Self::current(symbol);
                }
            }
            saved.caption = Self::current(&saved.caption);
        }
    }

    fn kind(&self) -> SymbolType {
        match self.exchange {
            "Crypto" => SymbolType::Crypto,
            "Index" => SymbolType::Index,
            "Forex" => SymbolType::Forex,
            "Futures" => SymbolType::Futures,
            "Synthetic" => SymbolType::Fund,
            _ => SymbolType::Stock,
        }
    }

    /// The quantity step a catalog symbol trades in: ten-thousandths of a token for crypto,
    /// whole units otherwise. `None` for a symbol outside the catalog.
    pub fn quantity_step(symbol: &str) -> Option<f64> {
        let spec = Self::catalog().iter().find(|s| s.symbol == symbol)?;
        Some(if spec.kind() == SymbolType::Crypto {
            0.0001
        } else {
            1.0
        })
    }

    /// Whether the symbol trades in US equity hours and pays a dividend: the stocks and the fund.
    pub fn has_hours(symbol: &str) -> bool {
        matches!(
            Self::find(symbol).kind(),
            SymbolType::Stock | SymbolType::Fund
        )
    }

    /// The trading hours of a catalog symbol in [`us_equity_zone`]; `None` for symbols that trade
    /// around the clock.
    pub fn session(symbol: &str) -> Option<egui_charts::model::Session> {
        match Self::find(symbol).kind() {
            SymbolType::Stock | SymbolType::Fund => Some(us_equity_session()),
            SymbolType::Futures => Some(futures_session()),
            _ => None,
        }
    }

    /// The exchange session provider of a catalog symbol in [`us_equity_zone`]; `None` for
    /// symbols that trade around the clock.
    pub fn hours(symbol: &str) -> Option<&'static egui_charts::model::ExchangeSessionProvider> {
        match Self::find(symbol).kind() {
            SymbolType::Stock | SymbolType::Fund => Some(us_equity_hours()),
            SymbolType::Futures => Some(futures_hours()),
            _ => None,
        }
    }

    /// The catalog as `Instrument` rows for the symbol-search dialog.
    pub fn symbols() -> Vec<Instrument> {
        Self::catalog().iter().map(Self::instrument).collect()
    }

    /// The entry as an `Instrument`, with its description, exchange, currency and type.
    pub fn instrument(&self) -> Instrument {
        let kind = self.kind();
        let mut instrument = Instrument::new(self.symbol)
            .with_description(self.company_name)
            .with_exchange(self.exchange)
            .with_currency("USD")
            .with_symbol_type(kind);
        if self.symbol == "SAMPLE" {
            instrument = instrument.with_logo(SAMPLE_LOGO);
        }
        if kind == SymbolType::Futures {
            instrument = instrument.with_root("INDEXF");
        }
        instrument
    }
}

/// US equity hours: weekdays, regular 09:30 to 16:00 and extended 04:00 to 09:30 and 16:00 to
/// 20:00, in New York time.
pub fn us_equity_session() -> egui_charts::model::Session {
    use chrono::{
        NaiveTime,
        Weekday::{Fri, Mon, Thu, Tue, Wed},
    };
    use egui_charts::model::{Session, SessionWindow};
    let window = |open: (u32, u32), close: (u32, u32)| {
        SessionWindow::new(
            [Mon, Tue, Wed, Thu, Fri],
            NaiveTime::from_hms_opt(open.0, open.1, 0).unwrap(),
            NaiveTime::from_hms_opt(close.0, close.1, 0).unwrap(),
        )
    };
    Session::new([window((9, 30), (16, 0))])
        .with_extended_windows([window((4, 0), (9, 30)), window((16, 0), (20, 0))])
}

/// Index futures hours: weekdays, regular 09:30 to 16:15 and electronic 18:00 to 09:30 (opening
/// the previous evening, Sunday to Thursday) and 16:15 to 17:00, in New York time, closed from
/// 17:00 to 18:00 daily and over the weekend.
pub fn futures_session() -> egui_charts::model::Session {
    use chrono::{
        NaiveTime,
        Weekday::{Fri, Mon, Thu, Tue, Wed},
    };
    use egui_charts::model::{Session, SessionWindow};
    let window = |open: (u32, u32), close: (u32, u32)| {
        SessionWindow::new(
            [Mon, Tue, Wed, Thu, Fri],
            NaiveTime::from_hms_opt(open.0, open.1, 0).unwrap(),
            NaiveTime::from_hms_opt(close.0, close.1, 0).unwrap(),
        )
    };
    Session::new([window((9, 30), (16, 15))])
        .with_extended_windows([window((18, 0), (9, 30)), window((16, 15), (17, 0))])
}

/// The exchange zone of the demo's sessions, which follows daylight saving.
pub fn us_equity_zone() -> egui_charts::model::TimezoneId {
    egui_charts::model::TimezoneId::named("America/New_York").expect("America/New_York is known")
}

/// The hours of [`us_equity_session`] in [`us_equity_zone`], built once.
pub fn us_equity_hours() -> &'static egui_charts::model::ExchangeSessionProvider {
    static HOURS: std::sync::OnceLock<egui_charts::model::ExchangeSessionProvider> =
        std::sync::OnceLock::new();
    HOURS.get_or_init(|| {
        egui_charts::model::ExchangeSessionProvider::new(
            us_equity_zone(),
            Some(us_equity_session()),
        )
    })
}

/// The hours of [`futures_session`] in [`us_equity_zone`], built once.
pub fn futures_hours() -> &'static egui_charts::model::ExchangeSessionProvider {
    static HOURS: std::sync::OnceLock<egui_charts::model::ExchangeSessionProvider> =
        std::sync::OnceLock::new();
    HOURS.get_or_init(|| {
        egui_charts::model::ExchangeSessionProvider::new(us_equity_zone(), Some(futures_session()))
    })
}

/// The latest open stretch before `time` ends here. Closed nights and weekends are skipped
/// by local calendar arithmetic, so quote lookups can start at this bound.
pub fn latest_open_end(symbol: &str, time: DateTime<Utc>, extended_hours: bool) -> DateTime<Utc> {
    use chrono::{Datelike, Duration, TimeZone};
    let (Some(hours), Some(session)) = (DemoSymbol::hours(symbol), DemoSymbol::session(symbol))
    else {
        return time;
    };
    let previous = time - Duration::nanoseconds(1);
    if hours.is_open(previous, extended_hours) {
        return time;
    }
    let zone = us_equity_zone();
    let local = previous.with_timezone(&zone);
    let mut day = local.date_naive();
    loop {
        let close = session
            .windows
            .iter()
            .chain(session.extended_windows.iter().filter(|_| extended_hours))
            .filter(|window| window.days.contains(&day.weekday()))
            .map(|window| day.and_time(window.close))
            .filter(|close| *close <= local.naive_local())
            .max();
        if let Some(close) = close {
            return zone
                .from_local_datetime(&close)
                .single()
                .expect("the session close exists")
                .to_utc();
        }
        day -= Duration::days(1);
    }
}

/// The continuous contract's roll instant: the latest electronic open, 18:00 New York time on
/// Sunday to Thursday, at or before `now - 24 h`.
pub fn roll_date(now: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::{Datelike, Duration, NaiveTime, TimeZone, Weekday};
    let zone = us_equity_zone();
    let target = now - Duration::hours(24);
    let open = NaiveTime::from_hms_opt(18, 0, 0).unwrap();
    let mut day = target.with_timezone(&zone).date_naive();
    for _ in 0..7 {
        if matches!(
            day.weekday(),
            Weekday::Sun | Weekday::Mon | Weekday::Tue | Weekday::Wed | Weekday::Thu
        ) {
            let instant = zone
                .from_local_datetime(&day.and_time(open))
                .single()
                .expect("the electronic open exists")
                .to_utc();
            if instant <= target {
                return instant;
            }
        }
        day -= Duration::days(1);
    }
    unreachable!("a week always holds an electronic open")
}

/// An ex-dividend instant inside the live history: one to three trading days before the clock,
/// with a distinct minute after the regular open taken from each symbol's seed.
pub fn dividend_date(symbol: &str, now: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::{Datelike, Duration, TimeZone};
    let seed = DemoSymbol::find(symbol).seed;
    let session = us_equity_session();
    let regular = &session.windows[0];
    let zone = us_equity_zone();
    let mut day = now.with_timezone(&zone).date_naive();
    let mut days = 1 + seed % 3;
    while days > 0 {
        day -= Duration::days(1);
        if regular.days.contains(&day.weekday()) {
            days -= 1;
        }
    }
    zone.from_local_datetime(&day.and_time(regular.open))
        .single()
        .expect("the regular open exists")
        .to_utc()
        + Duration::minutes((seed % (regular.close - regular.open).num_minutes() as u64) as i64)
}

/// The synthetic dividend's price factor, taken from the symbol's seed.
pub fn dividend_factor(symbol: &str) -> f64 {
    1.0 - 0.01 * (1 + DemoSymbol::find(symbol).seed % 3) as f64
}

/// Twenty-six years of daily OHLCV before the recent minute archive. No executions are made.
/// The last close meets the first minute's open; prices and volume are stable per symbol/date.
pub fn daily_history(symbol: &str, before: DateTime<Utc>) -> Vec<Bar> {
    use chrono::{Duration, Months, NaiveTime};
    let spec = DemoSymbol::find(symbol);
    let end = before.date_naive();
    let start = end.checked_sub_months(Months::new(26 * 12)).unwrap();
    let mut day = end;
    let mut close = spec.start_price;
    let tick = if close < 10.0 { 0.0001 } else { 0.01 };
    let mut bars = Vec::new();
    while day > start {
        day -= Duration::days(1);
        let time = day.and_time(NaiveTime::MIN).and_utc();
        let mut seed = (time.timestamp().div_euclid(86_400) as u64)
            .wrapping_add(spec.seed)
            .wrapping_mul(0x9e3779b97f4a7c15);
        seed = (seed ^ (seed >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let open = (close * (1.0 + ((seed % 101) as f64 - 50.0) / 10_000.0) / tick)
            .round()
            .max(1.0)
            * tick;
        bars.push(Bar::new(
            time,
            open,
            (open.max(close) * 1.003 / tick).ceil() * tick,
            (open.min(close) * 0.997 / tick).floor().max(1.0) * tick,
            close,
            (4_000_000 + seed % 8_000_001) as f64,
        ));
        close = open;
    }
    bars.reverse();
    bars
}

/// As [`session_calendar_history`], using [`us_equity_session`] for exchange-session calendars.
#[cfg(test)]
pub fn calendar_history(
    daily: &[Bar],
    minutes: &[Bar],
    clock: egui_charts::model::BarClock,
) -> Vec<Bar> {
    session_calendar_history(daily, minutes, clock, &us_equity_session())
}

/// Approximate UTC offset of `clock`'s display timezone (exact on the probe date, within one
/// hour of any DST shift), so `clock.bar_open(date 12:00 UTC - offset)` lands near local noon on
/// `date` and matches the bar of `date` on `clock` for every timezone and daily-or-longer clock.
pub(crate) fn session_clock_offset(
    clock: &egui_charts::model::BarClock,
    session: &egui_charts::model::Session,
) -> chrono::TimeDelta {
    use chrono::{Datelike, Duration, NaiveDate, TimeZone};

    let zone = us_equity_zone();
    let regular = &session.windows[0];
    let instrument = Instrument::new("")
        .with_time_zone(zone.clone())
        .with_session(session.clone());
    let open_for = |day: NaiveDate| {
        let at = zone
            .from_local_datetime(&day.and_time(regular.open))
            .single()
            .expect("the regular open exists")
            .to_utc();
        egui_charts::data::resample_with_session(
            &[Bar::new(at, 1.0, 1.0, 1.0, 1.0, 0.0)],
            egui_charts::model::Timeframe::Min1,
            clock.clone(),
            &instrument,
            true,
        )
        .expect("single session bar")[0]
            .time
    };
    let probe = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
    let rem = open_for(probe).timestamp().rem_euclid(86_400);
    if rem > 12 * 3600 {
        return Duration::seconds(86_400 - rem);
    }
    if rem < 10 * 3600 {
        return Duration::seconds(-rem);
    }
    // Only UTC-12..UTC-10 and UTC+12..UTC+14 share `rem` in 10:00..12:00 UTC. Walk forward until
    // the two 24-hour-apart candidates straddle a bar boundary, then match the real session open.
    let neg = Duration::seconds(-rem);
    let pos = Duration::seconds(86_400 - rem);
    let mut day = probe;
    for _ in 0..370 {
        if regular.days.contains(&day.weekday()) {
            let noon = day.and_hms_opt(12, 0, 0).unwrap().and_utc();
            if clock.bar_open(noon - neg) != clock.bar_open(noon - pos) {
                return if clock.bar_open(noon - pos) == open_for(day) {
                    pos
                } else {
                    neg
                };
            }
        }
        day += Duration::days(1);
    }
    neg
}

/// Combine the coarse archive with recent minutes on the requested calendar.
/// Split synthetic days follow open, low, high, close at 0, 1/4, 3/4 and 1 of their span,
/// with uniform volume, so a shifted calendar boundary consumes only its share of a UTC day.
/// Session calendars place coarse daily samples in `session`'s regular exchange window in
/// [`us_equity_zone`] and the recent minutes in the bar of their trading date.
pub fn session_calendar_history(
    daily: &[Bar],
    minutes: &[Bar],
    clock: egui_charts::model::BarClock,
    session: &egui_charts::model::Session,
) -> Vec<Bar> {
    use chrono::{Datelike, Duration, TimeZone};
    let regular = &session.windows[0];
    let zone = us_equity_zone();
    let mut result: Vec<Bar> = Vec::new();
    let mut push = |bar: Bar| {
        if let Some(last) = result.last_mut().filter(|last| last.time == bar.time) {
            last.high = last.high.max(bar.high);
            last.low = last.low.min(bar.low);
            last.close = bar.close;
            last.volume += bar.volume;
        } else {
            result.push(bar);
        }
    };
    if clock.has_session() {
        let minute = egui_charts::model::Timeframe::Min1;
        let offset = session_clock_offset(&clock, session);
        let first_minute = minutes
            .first()
            .map_or(DateTime::<Utc>::MAX_UTC, |minute| minute.time);
        for (index, bar) in daily.iter().enumerate() {
            let day = bar.time.date_naive();
            if !regular.days.contains(&day.weekday()) {
                continue;
            }
            let open = zone
                .from_local_datetime(&day.and_time(regular.open))
                .single()
                .expect("the regular open exists")
                .to_utc();
            let close = zone
                .from_local_datetime(&day.and_time(regular.close))
                .single()
                .expect("the regular close exists")
                .to_utc();
            let end = (day.and_hms_opt(0, 0, 0).unwrap().and_utc() + Duration::days(1))
                .min(
                    daily
                        .get(index + 1)
                        .map_or(DateTime::<Utc>::MAX_UTC, |next| next.time),
                )
                .min(first_minute)
                .min(close);
            if end <= bar.time.max(open) {
                continue;
            }
            // Place each weekday archive bar on the bar of its trading date on `clock`, rather
            // than splitting across display-timezone midnight.
            let mut whole = bar.clone();
            whole.time = clock.bar_open(day.and_hms_opt(12, 0, 0).unwrap().and_utc() - offset);
            push(whole);
        }
        let instrument = Instrument::new("")
            .with_time_zone(zone)
            .with_session(session.clone());
        let recent =
            egui_charts::data::resample_with_session(minutes, minute, clock, &instrument, true)
                .expect("nested minute history");
        for bar in recent {
            push(bar);
        }
        return result;
    }
    for (index, bar) in daily.iter().enumerate() {
        let end = (bar
            .time
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            + Duration::days(1))
        .min(
            daily
                .get(index + 1)
                .map_or(DateTime::<Utc>::MAX_UTC, |next| next.time),
        )
        .min(
            minutes
                .first()
                .map_or(DateTime::<Utc>::MAX_UTC, |minute| minute.time),
        );
        let start = bar.time;
        let span = (end - start).num_milliseconds();
        if span <= 0 {
            continue;
        }
        let points = [
            (0, bar.open),
            (span / 4, bar.low),
            (span * 3 / 4, bar.high),
            (span, bar.close),
        ];
        let price = |at: i64| {
            let pair = points.windows(2).find(|pair| at <= pair[1].0).unwrap();
            pair[0].1
                + (pair[1].1 - pair[0].1) * (at - pair[0].0) as f64 / (pair[1].0 - pair[0].0) as f64
        };
        let mut from = start;
        while from < end {
            let slot = clock.bar_open(from);
            let mut to = end;
            if clock.bar_open(end - Duration::milliseconds(1)) != slot {
                let (mut lo, mut hi) = (from.timestamp_millis(), end.timestamp_millis());
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    if clock.bar_open(DateTime::from_timestamp_millis(mid).unwrap()) == slot {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                to = DateTime::from_timestamp_millis(hi).unwrap();
            }
            if from == start && to == end {
                let mut whole = bar.clone();
                whole.time = slot;
                push(whole);
            } else {
                let a = (from - start).num_milliseconds();
                let b = (to - start).num_milliseconds();
                let (open, close) = (price(a), price(b));
                let mut high = open.max(close);
                let mut low = open.min(close);
                for &(at, value) in &points {
                    if a <= at && at <= b {
                        high = high.max(value);
                        low = low.min(value);
                    }
                }
                push(Bar::new(
                    slot,
                    open,
                    high,
                    low,
                    close,
                    bar.volume * (b - a) as f64 / span as f64,
                ));
            }
            from = to;
        }
    }
    let minute = egui_charts::model::Timeframe::Min1;
    for bar in egui_charts::data::resample(minutes, minute, clock).expect("nested minute history") {
        push(bar);
    }
    result
}

/// Derive a displayed session and dividend basis from the unchanged source history.
///
/// Symbols with [`DemoSymbol::hours`] show only the bars inside the selected session. When a
/// `dividend` instant is supplied and `adjusted` is on, earlier OHLC prices are reduced by
/// [`dividend_factor`]; volumes and timestamps do not change.
pub fn session_bars(
    symbol: &str,
    source: &[Bar],
    session: egui_charts::ui::timeframe_toolbar::SessionType,
    adjusted: bool,
    dividend: Option<DateTime<Utc>>,
) -> Vec<Bar> {
    use egui_charts::ui::timeframe_toolbar::SessionType;

    let Some(hours) = DemoSymbol::hours(symbol) else {
        return source.to_vec();
    };
    let factor = dividend_factor(symbol);
    source
        .iter()
        .filter(|bar| {
            session == SessionType::Full24x7 || hours.is_open(bar.time, session == SessionType::ETH)
        })
        .map(|bar| {
            let mut bar = bar.clone();
            if adjusted && dividend.is_some_and(|dividend| bar.time < dividend) {
                bar.open *= factor;
                bar.high *= factor;
                bar.low *= factor;
                bar.close *= factor;
            }
            bar
        })
        .collect()
}

/// Count the supplied bars in a lookback ending at the latest fixture timestamp.
/// Session gaps and the selected interval determine the count, including YTD.
pub fn visible_bars_for_range(range: egui_charts::model::DateRange, bars: &[Bar]) -> usize {
    let Some(last) = bars.last() else {
        return 0;
    };
    let start = range_start(range, last.time);
    bars.len() - start.map_or(0, |start| bars.partition_point(|bar| bar.time < start))
}

/// Inclusive start of a range preset, or no bound for all available history.
pub fn range_start(
    range: egui_charts::model::DateRange,
    end: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    use chrono::{Datelike, Duration, Months, TimeZone};
    use egui_charts::model::DateRange;
    match range {
        DateRange::Day1 => Some(end - Duration::days(1)),
        DateRange::Day5 => Some(end - Duration::days(5)),
        DateRange::Month1 => end.checked_sub_months(Months::new(1)),
        DateRange::Month3 => end.checked_sub_months(Months::new(3)),
        DateRange::Month6 => end.checked_sub_months(Months::new(6)),
        DateRange::YTD => Utc.with_ymd_and_hms(end.year(), 1, 1, 0, 0, 0).single(),
        DateRange::Year1 => end.checked_sub_months(Months::new(12)),
        DateRange::Year5 => end.checked_sub_months(Months::new(60)),
        DateRange::All => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_charts::model::DateRange;
    use egui_charts::ui::timeframe_toolbar::SessionType;

    #[test]
    fn synthetic_fixture_preserves_sessions_adjustments_and_ranges() {
        for times in [
            [
                "2026-01-23T09:00:00Z",
                "2026-01-23T14:30:00Z",
                "2026-01-23T21:30:00Z",
                "2026-01-24T14:30:00Z",
                "2026-01-26T14:30:00Z",
            ],
            [
                "2026-03-06T09:00:00Z",
                "2026-03-06T14:30:00Z",
                "2026-03-06T21:30:00Z",
                "2026-03-07T14:30:00Z",
                "2026-03-09T13:30:00Z",
            ],
            [
                "2026-10-30T08:00:00Z",
                "2026-10-30T13:30:00Z",
                "2026-10-30T20:30:00Z",
                "2026-10-31T13:30:00Z",
                "2026-11-02T14:30:00Z",
            ],
        ] {
            let source: Vec<_> = times
                .iter()
                .map(|time| Bar::new(time.parse().unwrap(), 100.0, 102.0, 99.0, 101.0, 640.0))
                .collect();
            let dividend = times[4].parse().unwrap();
            for (session, indices) in [
                (SessionType::RTH, vec![1, 4]),
                (SessionType::ETH, vec![0, 1, 2, 4]),
                (SessionType::Full24x7, vec![0, 1, 2, 3, 4]),
            ] {
                let raw = session_bars("SAMPLE", &source, session, false, Some(dividend));
                let adjusted = session_bars("SAMPLE", &source, session, true, Some(dividend));
                assert_eq!(
                    raw,
                    indices
                        .iter()
                        .map(|i| source[*i].clone())
                        .collect::<Vec<_>>()
                );
                assert_eq!(raw[0].close * 0.98, adjusted[0].close);
                assert_eq!(raw.last().unwrap().close, adjusted.last().unwrap().close);
                for (raw, adjusted) in raw.iter().zip(&adjusted) {
                    assert_eq!((raw.time, raw.volume), (adjusted.time, adjusted.volume));
                }
            }
            // Stocks keep the same hours with a dividend of their own; continuous markets are untouched.
            let stock = session_bars("STOCKB", &source, SessionType::RTH, true, Some(dividend));
            assert_eq!(stock.len(), 2);
            assert!((stock[0].close - 101.0 * 0.97).abs() < 1e-9);
            assert_eq!(
                session_bars("TOKENA", &source, SessionType::RTH, true, Some(dividend)),
                source
            );
            for (range, count) in [
                (DateRange::Day1, 1),
                (DateRange::Day5, 5),
                (DateRange::Month1, 5),
                (DateRange::All, 5),
            ] {
                assert_eq!(visible_bars_for_range(range, &source), count);
            }
            assert_eq!(visible_bars_for_range(DateRange::All, &[]), 0);
        }
    }

    /// Each symbol has its own instant, with bars on both sides even across a weekend or DST.
    #[test]
    fn ex_dates_have_distinct_offsets_inside_the_live_history() {
        for (now, dates) in [
            (
                "2026-10-24T15:00:00Z",
                [
                    "2026-10-22T13:43:00Z",
                    "2026-10-21T13:53:00Z",
                    "2026-10-21T13:59:00Z",
                    "2026-10-22T14:07:00Z",
                    "2026-10-22T13:31:00Z",
                ],
            ),
            (
                "2026-03-11T15:00:00Z",
                [
                    "2026-03-09T13:43:00Z",
                    "2026-03-06T14:53:00Z",
                    "2026-03-06T14:59:00Z",
                    "2026-03-09T14:07:00Z",
                    "2026-03-09T13:31:00Z",
                ],
            ),
            (
                "2026-11-03T15:00:00Z",
                [
                    "2026-10-30T13:43:00Z",
                    "2026-10-29T13:53:00Z",
                    "2026-10-29T13:59:00Z",
                    "2026-10-30T14:07:00Z",
                    "2026-10-30T13:31:00Z",
                ],
            ),
        ] {
            let now = now.parse().unwrap();
            for (symbol, date) in ["STOCKA", "STOCKB", "STOCKC", "STOCKD", "SAMPLE"]
                .into_iter()
                .zip(dates)
            {
                let date = date.parse::<DateTime<Utc>>().unwrap();
                assert_eq!(dividend_date(symbol, now), date, "{symbol} at {now}");
                assert!(now - chrono::Duration::days(6) < date && date < now);
                assert!(us_equity_hours().is_open(date, false));
            }
        }
    }

    #[test]
    fn quote_bounds_skip_closed_time_across_dst() {
        for (time, regular, extended) in [
            (
                "2026-03-09T08:00:00Z",
                "2026-03-06T21:00:00Z",
                "2026-03-07T01:00:00Z",
            ),
            (
                "2026-03-09T13:30:00Z",
                "2026-03-06T21:00:00Z",
                "2026-03-09T13:30:00Z",
            ),
            (
                "2026-03-09T20:00:00Z",
                "2026-03-09T20:00:00Z",
                "2026-03-09T20:00:00Z",
            ),
            (
                "2026-03-10T00:00:00Z",
                "2026-03-09T20:00:00Z",
                "2026-03-10T00:00:00Z",
            ),
            (
                "2026-11-02T09:00:00Z",
                "2026-10-30T20:00:00Z",
                "2026-10-31T00:00:00Z",
            ),
            (
                "2026-11-02T14:30:00Z",
                "2026-10-30T20:00:00Z",
                "2026-11-02T14:30:00Z",
            ),
            (
                "2026-11-02T21:00:00Z",
                "2026-11-02T21:00:00Z",
                "2026-11-02T21:00:00Z",
            ),
            (
                "2026-11-03T03:00:00Z",
                "2026-11-02T21:00:00Z",
                "2026-11-03T01:00:00Z",
            ),
            (
                "2026-10-24T15:00:00Z",
                "2026-10-23T20:00:00Z",
                "2026-10-24T00:00:00Z",
            ),
        ] {
            let time = time.parse().unwrap();
            assert_eq!(
                latest_open_end("SAMPLE", time, false),
                regular.parse::<DateTime<Utc>>().unwrap()
            );
            assert_eq!(
                latest_open_end("SAMPLE", time, true),
                extended.parse::<DateTime<Utc>>().unwrap()
            );
        }
    }
}
