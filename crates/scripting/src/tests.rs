//! Scripts against independent implementations: the native studies and `studies::helpers`,
//! hand computed values, and the update contract of `Indicator`.

use crate::{
    EntryKind, Limits, Profile, Reference, Script, ScriptError, TokenClass, examples, tokens,
};
use ecolor::Color32;
use egui_charts::model::{Bar, BarClock, Instrument, PriceSource, Timeframe};
use egui_charts::studies::{
    Calculation, ConfiguredStudy, CrossDirection, CustomIndicator, Indicator, IndicatorFactory,
    IndicatorValue, InputKind, InputValue, LabelPlacement, MACD, PlotType, RSI, Stochastic,
    StudyChart, StudyData, StudyDataRequest, StudyInput, StudyLabel, StudySegment, StudySource,
    StudyTemplate, StudyZone, helpers,
};
use std::collections::HashSet;
use std::time::Duration;

// `wasm-pack test --chrome` skips a suite left on its default, Node.js.
#[cfg(target_arch = "wasm32")]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

/// `n` one-minute bars from 2026-01-02 00:00 UTC of a xorshift random walk around 100.
fn bars(n: usize, seed: u64) -> Vec<Bar> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % 2001) as f64 / 1000.0 - 1.0
    };
    let start = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
        .unwrap()
        .to_utc();
    let mut close = 100.0;
    (0..n)
        .map(|i| {
            let open = close;
            close += next();
            let high = open.max(close) + next().abs() * 0.5;
            let low = open.min(close) - next().abs() * 0.5;
            let volume = 1000.0 + next() * 400.0;
            let time = start + chrono::Duration::minutes(i as i64);
            Bar::new(time, open, high, low, close, volume)
        })
        .collect()
}

/// [`bars`] with missing closes at bars 100, 101 and 2000.
fn with_gaps(n: usize, seed: u64) -> Vec<Bar> {
    let mut bars = bars(n, seed);
    for at in [100, 101, 2000] {
        if let Some(bar) = bars.get_mut(at) {
            bar.close = f64::NAN;
        }
    }
    bars
}

/// One-minute bars from 1970 with these opens and closes, high and low at the larger and the
/// smaller of the two.
fn opens_closes(prices: &[(f64, f64)]) -> Vec<Bar> {
    let bar = |(i, &(open, close)): (usize, &(f64, f64))| {
        let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
        Bar::new(time, open, open.max(close), open.min(close), close, 1.0)
    };
    prices.iter().enumerate().map(bar).collect()
}

/// Ask `study` again, as a host does once a frame, until its calculation no longer runs.
fn settle(study: &mut dyn Indicator, bars: &[Bar]) -> Option<Calculation> {
    while let Some(Calculation::Running(_)) = study.calculation() {
        std::thread::sleep(Duration::from_millis(1));
        study.update(bars, bars.len());
    }
    study.calculation()
}

/// Render frames of `chart`, a second apart from `time` on, until four pass in a row in which no
/// study calculates and the chart requests no history it had not requested before. `supply`
/// gives the bars of each new request it answers, which come with `instrument`; `answered` holds
/// the requests seen. At most 30 seconds.
fn settle_chart(
    ctx: &egui::Context,
    chart: &mut egui_charts::Chart,
    time: &mut f64,
    answered: &mut Vec<StudyDataRequest>,
    supply: &dyn Fn(&StudyDataRequest) -> Option<Vec<Bar>>,
    instrument: Option<&Instrument>,
) {
    let started = std::time::Instant::now();
    let mut quiet = 0;
    while quiet < 4 {
        *time += 1.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            time: Some(*time),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                chart.show(ui);
            });
        });
        output.drop_without_applying_deltas();
        let mut busy = (chart.indicators())
            .any(|(_, study)| matches!(study.calculation(), Some(Calculation::Running(_))));
        for request in chart.study_data_requests() {
            if !answered.contains(&request) {
                if let Some(bars) = supply(&request) {
                    chart.set_study_data(request.clone(), bars, instrument.cloned());
                    busy = true;
                }
                answered.push(request);
            }
        }
        quiet = if busy { 0 } else { quiet + 1 };
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the studies kept running"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn compile(source: &str) -> Script {
    Script::compile("Test", source, &IndicatorFactory::new())
        .unwrap_or_else(|error| panic!("{source}: {error}"))
}

/// A settled study of `script` calculated on `bars`.
fn calculated(script: &Script, bars: &[Bar]) -> CustomIndicator {
    let mut study = script.study();
    study.calculate(bars);
    settle(&mut study, bars);
    study
}

/// Whether two columns are equal bit for bit, every missing value equal to every other.
fn same(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan())
}

/// What a plot stores of `values`: missing for non-finite ones.
fn plotted(values: Vec<f64>) -> Vec<f64> {
    values
        .into_iter()
        .map(|value| if value.is_finite() { value } else { f64::NAN })
        .collect()
}

/// Done when 2 of #3631: scripts that restate built-in studies match them bar for bar.
#[test]
fn restated_studies_match_native_bar_for_bar() {
    let rsi = |period: usize, bars: &[Bar]| {
        let mut native = RSI::new(period);
        native.calculate(bars);
        native.values().line(0).to_vec()
    };
    let relative_strength = examples()[0].1;
    for fixture in [bars(3000, 1), with_gaps(3000, 1)] {
        let closes: Vec<f64> = fixture.iter().map(|bar| bar.close).collect();
        let mut rows: Vec<(String, Option<usize>, Vec<f64>)> = vec![
            (relative_strength.to_owned(), None, rsi(14, &fixture)),
            // Fails if the optimizer folds an input's default into the program.
            (relative_strength.to_owned(), Some(5), rsi(5, &fixture)),
        ];
        let mut macd = MACD::new(12, 26, 9);
        macd.calculate(&fixture);
        for (line, plot) in ["m", "s", "m - s"].into_iter().enumerate() {
            rows.push((
                format!(
                    "let m = ema(close, 12) - ema(close, 26);\nlet s = ema(m, 9);\n\
                     plot(\"x\", {plot});"
                ),
                None,
                macd.values().line(line).to_vec(),
            ));
        }
        // The native study leaves bars with a missing price out of its windows.
        if closes.iter().all(|close| close.is_finite()) {
            let mut stochastic = Stochastic::new(14, 3, 3);
            stochastic.calculate(&fixture);
            for (line, plot) in ["k", "sma(k, 3)"].into_iter().enumerate() {
                rows.push((
                    format!(
                        "let top = highest(high, 14);\nlet bottom = lowest(low, 14);\n\
                         let range = top - bottom;\n\
                         let fast = if bar_index < 13 {{ na }} else if range == 0.0 {{ 50.0 }} \
                         else {{ clamp(100.0 * (close - bottom) / range, 0.0, 100.0) }};\n\
                         let k = sma(fast, 3);\nplot(\"x\", {plot});"
                    ),
                    None,
                    stochastic.values().line(line).to_vec(),
                ));
            }
        }
        // The last length is far beyond the bars: a window allocated by its length up front
        // aborts the process.
        for n in [1, 2, 14, 1e12 as usize] {
            for (name, expected) in [
                ("sma", helpers::sma(&closes, n)),
                ("ema", helpers::ema_sma(&closes, n)),
                ("rma", helpers::rma(&closes, n)),
                ("wma", helpers::wma(&closes, n)),
                ("sum", helpers::sum(&closes, n)),
                ("stdev", helpers::stdev(&closes, n)),
                ("highest", helpers::highest(closes.iter().copied(), n)),
                ("lowest", helpers::lowest(closes.iter().copied(), n)),
                ("change", helpers::change(&closes, n)),
            ] {
                rows.push((format!("plot(\"x\", {name}(close, {n}));"), None, expected));
            }
        }
        let average = helpers::sma(&closes, 5);
        for (name, crossings) in [
            ("crossover", helpers::crossover(&closes, &average)),
            ("crossunder", helpers::crossunder(&closes, &average)),
        ] {
            rows.push((
                format!("plot(\"x\", if {name}(close, sma(close, 5)) {{ 1 }} else {{ 0 }});"),
                None,
                crossings
                    .into_iter()
                    .map(|c| f64::from(u8::from(c)))
                    .collect(),
            ));
        }
        for (source, length, expected) in rows {
            let mut study = compile(&source).study();
            if let Some(length) = length {
                study
                    .set_input("length", InputValue::Length(length))
                    .unwrap();
            }
            study.calculate(&fixture);
            settle(&mut study, &fixture);
            assert!(
                same(study.values().line(0), &plotted(expected)),
                "{source} with length {length:?}"
            );
        }
    }
}

/// A `study(...)` call is the study it names with the inputs it gives and otherwise those the
/// study declares, read at one line: bit for bit on every bar, whenever the call is first made.
#[test]
fn study_calls_equal_their_studies() {
    let fixture = bars(300, 1);
    let native = |name: &str, inputs: &[(&str, InputValue)], line: usize| {
        let mut study = ConfiguredStudy::new(IndicatorFactory::new().create(name).unwrap());
        for (id, value) in inputs {
            study.set_input(id, value.clone()).unwrap();
        }
        study.calculate(&fixture);
        study.values().line(line).to_vec()
    };
    let average = |name: &str| native(name, &[("period", InputValue::Length(10))], 0);
    let rsi = |period| native("RSI", &[("period", InputValue::Length(period))], 0);
    let minus = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a - b).collect();
    let chained = {
        let mut study = RSI::new(14);
        study.update_source(&fixture, 0, &average("EMA"));
        study.values().line(0).to_vec()
    };
    let mut host = IndicatorFactory::new();
    let mut defaults = StudyTemplate::from_study(host.create("RSI").unwrap().as_ref());
    defaults.inputs = vec![("period".into(), InputValue::Length(5))];
    host.set_defaults(&[defaults]).unwrap();
    for (source, expected) in [
        // Not the host's default of 5.
        (r#"plot("x", study("RSI"));"#, rsi(14)),
        (r#"plot("x", study("RSI", "period" = 4 + 1.0));"#, rsi(5)),
        (
            r#"plot("x", study("RSI", source = hl2));"#,
            native(
                "RSI",
                &[(
                    "source",
                    InputValue::Source(StudySource::Price(PriceSource::HL2)),
                )],
                0,
            ),
        ),
        (
            r#"plot("x", study("RSI", source = study("EMA", period = 10)));"#,
            chained.clone(),
        ),
        (
            r#"plot("x", study("MACD", fast_period = 5, oscillator_average = "Simple", output = "Signal"));"#,
            native(
                "MACD",
                &[
                    ("fast_period", InputValue::Length(5)),
                    ("oscillator_average", InputValue::Choice(1)),
                ],
                1,
            ),
        ),
        (
            r#"plot("x", study("BB", std_dev = 2.5, output = "BB Lower"));"#,
            native("BB", &[("std_dev", InputValue::Number(2.5))], 2),
        ),
        (
            r#"plot("x", study("BB", std_dev = 3, output = "BB Upper(20, 3)"));"#,
            native("BB", &[("std_dev", InputValue::Number(3.0))], 0),
        ),
        // The default title where the titles differ by their length alone.
        (
            r#"plot("x", study("GMMA", "periods [1]" = 6, output = "EMA(5)"));"#,
            native("GMMA", &[("periods [1]", InputValue::Length(6))], 1),
        ),
        // Two studies, and two sets of inputs at one call.
        (
            r#"plot("x", study("SMA", period = 10) - study("EMA", period = 10));"#,
            minus(&average("SMA"), &average("EMA")),
        ),
        (
            r#"fn r(n) { study("RSI", period = n) } plot("x", r(5) - r(14));"#,
            minus(&rsi(5), &rsi(14)),
        ),
        // A series stands for its value on the bar.
        (
            r#"series n = if bar_index < 150 { 5 } else { 14 }; plot("x", study("RSI", period = n));"#,
            [&rsi(5)[..150], &rsi(14)[150..]].concat(),
        ),
        // The bars before the first call have values too.
        (
            r#"plot("x", if bar_index < 200 { na } else { study("RSI")[150] });"#,
            [&[f64::NAN; 200][..], &rsi(14)[50..150]].concat(),
        ),
    ] {
        let script = Script::compile("Test", source, &host).unwrap();
        let study = calculated(&script, &fixture);
        assert!(
            same(study.values().line(0), &expected),
            "{source}: {:?}",
            script.last_error()
        );
    }
    // The output another study feeds the script.
    let script = compile(
        "input source = source(\"Source\", close);\nplot(\"x\", study(\"RSI\", source = source));",
    );
    let fed = average("EMA");
    let mut study = script.study();
    study.update_source(&fixture, 0, &fed);
    while let Some(Calculation::Running(_)) = study.calculation() {
        std::thread::sleep(Duration::from_millis(1));
        study.update_source(&fixture, fixture.len(), &fed);
    }
    assert!(
        same(study.values().line(0), &chained),
        "{:?}",
        script.last_error()
    );
}

/// A `bars` declaration requests its history and reads on each chart bar the latest of its bars
/// closed by then, on the latest chart bar the one still forming when the study does not wait for
/// it, after every change of the chart and of the history. A helper and a study source given its
/// field run over its own bars, and every update ends equal to a full calculation.
#[test]
fn other_histories_align_to_chart_bars() {
    let bar = |minutes: i64, close: f64| {
        let midnight = chrono::DateTime::from_timestamp_secs(1_767_312_000).unwrap();
        let time = midnight + chrono::Duration::minutes(minutes);
        Bar::new(time, close, close, close, close, 1.0)
    };
    fn request(timeframe: Timeframe) -> StudyDataRequest {
        StudyDataRequest {
            symbol: "SPY".into(),
            timeframe: Some(timeframe),
            metric: None,
        }
    }
    fn history(timeframe: Timeframe, bars: &[Bar], wait_for_close: bool) -> StudyData<'_> {
        StudyData {
            request: request(timeframe),
            bars,
            clock: BarClock::new(timeframe),
            instrument: None,
            timeframe,
            chart: Some(StudyChart {
                clock: BarClock::new(Timeframe::Min30),
                wait_for_close,
            }),
        }
    }
    let script = compile(
        "input of = symbol(\"Symbol\", \"SPY\");\ninput every = interval(\"Interval\", \"1h\");\n\
         bars h = history(of, every);\nplot(\"x\", h.close);\nplot(\"s\", sma(h.close, 2));\n\
         plot(\"m\", study(\"SMA\", period = 2, source = h.close));",
    );
    let mut study = script.study();
    assert_eq!(study.data_requests(), [request(Timeframe::Hour1)]);
    assert!(
        ConfiguredStudy::new(study.clone_box())
            .inputs()
            .iter()
            .any(|input| input.id == "wait_for_close")
    );
    // Chart bars at 23:30, 00:00, 00:30 and so on, under the hours from 00:00.
    let chart: Vec<_> = (-1..6).map(|at| bar(at * 30, 0.0)).collect();
    let days = [bar(-1440, 1.0), bar(0, 2.0)];
    let na = f64::NAN;
    // The means of the last two hours closed, (10 + 11) / 2 = 10.5 and so on.
    for (step, len, from, hours, wait, expected, averaged) in [
        (
            "the hour of 02:00 is open",
            6,
            0,
            Some(&[10.0, 11.0, 12.0][..]),
            true,
            vec![na, na, 10.0, 10.0, 11.0, 11.0],
            vec![na, na, na, na, 10.5, 10.5],
        ),
        (
            "no wait for it",
            6,
            0,
            Some(&[10.0, 11.0, 12.0][..]),
            false,
            vec![na, na, 10.0, 10.0, 11.0, 12.0],
            vec![na, na, na, na, 10.5, 11.5],
        ),
        // 02:00 is no longer the latest bar.
        (
            "02:30 appended",
            7,
            6,
            Some(&[10.0, 11.0, 12.0][..]),
            false,
            vec![na, na, 10.0, 10.0, 11.0, 11.0, 12.0],
            vec![na, na, na, na, 10.5, 10.5, 11.5],
        ),
        (
            "open hour changed",
            7,
            0,
            Some(&[10.0, 11.0, 12.5][..]),
            false,
            vec![na, na, 10.0, 10.0, 11.0, 11.0, 12.5],
            vec![na, na, na, na, 10.5, 10.5, 11.75],
        ),
        (
            "first hour changed",
            7,
            0,
            Some(&[9.5, 11.0, 12.5][..]),
            false,
            vec![na, na, 9.5, 9.5, 11.0, 11.0, 12.5],
            vec![na, na, na, na, 10.25, 10.25, 11.75],
        ),
        (
            "02:30 removed",
            6,
            6,
            Some(&[9.5, 11.0, 12.5][..]),
            false,
            vec![na, na, 9.5, 9.5, 11.0, 12.5],
            vec![na, na, na, na, 10.25, 11.75],
        ),
        // A replay moves the end of a history without a full recompute.
        (
            "02:00 no longer read",
            6,
            6,
            Some(&[9.5, 11.0][..]),
            false,
            vec![na, na, 9.5, 9.5, 11.0, 11.0],
            vec![na, na, na, na, 10.25, 10.25],
        ),
        ("history gone", 6, 0, None, false, vec![na; 6], vec![na; 6]),
    ] {
        let hours = hours.map(|closes: &[f64]| {
            let hours = closes.iter().zip(0..);
            hours
                .map(|(&close, hour)| bar(hour * 60, close))
                .collect::<Vec<_>>()
        });
        // The chart also supplies what other studies request.
        let mut histories = vec![history(Timeframe::Day1, &days, wait)];
        if let Some(hours) = &hours {
            histories.push(history(Timeframe::Hour1, hours, wait));
        }
        study.update_data(&chart[..len], from, &histories);
        settle(&mut study, &chart[..len]);
        let mut full = script.study();
        full.update_data(&chart[..len], 0, &histories);
        settle(&mut full, &chart[..len]);
        for (line, expected) in [expected, averaged.clone(), averaged].iter().enumerate() {
            let values = study.values().line(line);
            assert!(same(values, expected), "{step}, line {line}: {values:?}");
            assert!(
                same(values, full.values().line(line)),
                "{step}, line {line}"
            );
        }
    }
}

/// A helper given a field of a `bars` history, and a crossing given two fields of one, run over
/// the bars of that history, and so does a study whose source is a price of one: each chart bar
/// reads the result on the bar of the history that the field reads there, whether the study waits
/// for the interval to close or not. The chart's interval and time zone do not reach that study.
#[test]
fn history_fields_run_helpers_and_study_sources_on_their_own_bars() {
    let at = |day: i64, hour: i64| {
        let monday = chrono::DateTime::from_timestamp_secs(1_767_571_200).unwrap();
        monday + chrono::Duration::hours(day * 24 + hour)
    };
    // Four days, the last still forming.
    let mut days = opens_closes(&[(12.0, 10.0), (15.0, 20.0), (18.0, 15.0), (25.0, 30.0)]);
    for (bar, day) in days.iter_mut().zip(0..) {
        bar.time = at(day, 0);
    }
    // Hours on either side of each midnight, which read no day, then the days 0, 0, 1, 1, 2 and,
    // as the latest bar, 2 while it waits for the fourth day to close and 3 while it does not.
    let chart: Vec<_> = [(0, 22), (0, 23), (1, 22), (1, 23), (2, 0), (2, 23), (3, 0)]
        .into_iter()
        .map(|(day, hour)| Bar::new(at(day, hour), 1.0, 1.0, 1.0, 1.0, 1.0))
        .collect();
    let west = egui_charts::model::TimezoneId::fixed_offset(-5 * 3600).unwrap();
    let west = Instrument::new("MAIN").with_time_zone(west);
    let na = f64::NAN;
    // From the averages of the gains and of the losses over two days, after the third and the
    // fourth day.
    let (third, fourth) = (100.0 * 5.0 / (5.0 + 2.5), 100.0 * 10.0 / (10.0 + 1.25));
    for (expression, waiting, forming) in [
        (
            "day.close",
            [na, 10.0, 10.0, 20.0, 20.0, 15.0, 15.0],
            [na, 10.0, 10.0, 20.0, 20.0, 15.0, 30.0],
        ),
        // The mean of the last two daily closes, 15 on every hour that reads the second day.
        (
            "sma(day.close, 2)",
            [na, na, na, 15.0, 15.0, 17.5, 17.5],
            [na, na, na, 15.0, 15.0, 17.5, 22.5],
        ),
        (
            "study(\"SMA\", period = 2, source = day.close)",
            [na, na, na, 15.0, 15.0, 17.5, 17.5],
            [na, na, na, 15.0, 15.0, 17.5, 22.5],
        ),
        (
            "study(\"RSI\", period = 2, source = day.close)",
            [na, na, na, na, na, third, third],
            [na, na, na, na, na, third, fourth],
        ),
        // The mean of the week's daily closes, from the Monday that is Sunday in the chart's zone.
        (
            "study(\"VWAP\", anchor = \"Week\", source = day.close)",
            [na, 10.0, 10.0, 15.0, 15.0, 15.0, 15.0],
            [na, 10.0, 10.0, 15.0, 15.0, 15.0, 18.75],
        ),
        // The second and the fourth day close above their opens after one below.
        (
            "if crossover(day.close, day.open) { 1.0 } else { 0.0 }",
            [0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        ),
    ] {
        let script = compile(&format!(
            "bars day = history(\"\", \"1D\");\nplot(\"x\", {expression});"
        ));
        for (wait_for_close, expected) in [(true, waiting), (false, forming)] {
            let history = StudyData {
                request: StudyDataRequest {
                    symbol: String::new(),
                    timeframe: Some(Timeframe::Day1),
                    metric: None,
                },
                bars: &days,
                clock: BarClock::new(Timeframe::Day1),
                instrument: None,
                timeframe: Timeframe::Day1,
                chart: Some(StudyChart {
                    clock: BarClock::new(Timeframe::Hour1),
                    wait_for_close,
                }),
            };
            let mut study = script.study();
            study.set_timeframe(Timeframe::Hour1);
            study.set_instrument(Some(&west));
            study.update_data(&chart, 0, &[history]);
            settle(&mut study, &chart);
            let values = study.values().line(0);
            assert!(
                same(values, &expected),
                "{expression}, waiting {wait_for_close}: {values:?} {:?}",
                script.last_error()
            );
        }
    }
}

/// A study a script calls that reads other histories requests them through the script's study,
/// and its line equals that of the chart's own study with the same inputs on every bar, with Wait
/// for interval close on and off: after the first load, a tick and new bars of the chart, a date
/// one history has and the other lacks, a tick of a history and a correction of an earlier bar.
/// So does a study the call calculates on another interval or symbol. The values on chosen bars
/// are worked out by hand from the breadth, performance, RSI and average rules.
#[test]
fn native_history_calls_equal_the_chart_study() {
    use egui_charts::model::TimezoneId;
    use egui_charts::widget::SeriesId;
    // Hour `hour` of day `day` from Monday 5 January 2026 in UTC.
    let t = |day: i64, hour: i64| {
        let monday = chrono::DateTime::parse_from_rfc3339("2026-01-05T00:00:00Z").unwrap();
        monday.to_utc() + chrono::Duration::days(day) + chrono::Duration::hours(hour)
    };
    let bar = |time, close: f64| Bar::new(time, close, close, close, close, 1.0);
    let daily = |closes: &[f64]| -> Vec<Bar> {
        let days = closes.iter().enumerate();
        days.map(|(day, &close)| bar(t(day as i64, 0), close))
            .collect()
    };
    // The hours from `from` to `to`, (day, hour) both, closing at `close` of their day.
    let hours = |from: (i64, i64), to: (i64, i64), close: &dyn Fn(i64) -> f64| -> Vec<Bar> {
        (from.0 * 24 + from.1..=to.0 * 24 + to.1)
            .map(|hour| bar(t(0, hour), close(hour / 24)))
            .collect()
    };
    let line = |chart: &egui_charts::Chart, id: SeriesId| -> Vec<f64> {
        let (_, study) = chart.indicators().find(|(at, _)| *at == id).unwrap();
        study.values().line(0).to_vec()
    };
    // The chart's study on the bars of `anchors`, then the script's line on every bar.
    let check = |chart: &egui_charts::Chart,
                 (native, script): (SeriesId, SeriesId),
                 anchors: &[(usize, Option<f64>)],
                 what: &str| {
        let native = line(chart, native);
        for &(at, expected) in anchors {
            let value = Some(native[at]).filter(|value| !value.is_nan());
            assert_eq!(value, expected, "{what}: the chart's study on bar {at}");
        }
        let script = line(chart, script);
        assert!(
            same(&script, &native),
            "{what}\nscript {script:?}\nchart  {native:?}"
        );
    };
    let ctx = egui::Context::default();
    // The values of days 0 to 2, then of day 3 once the advancing history has it and of day 0
    // once its advancing count is corrected to 330: advancing 300, 200, 100 and 400, declining
    // 100, 100 and 200, unchanged 0, 3 and 1.
    for (name, days, day3, corrected) in [
        (
            "Advance/Decline Ratio",
            [300.0 / 100.0, 200.0 / 100.0, 100.0 / 200.0],
            400.0 / 200.0,
            330.0 / 100.0,
        ),
        // The adjusted line adds the signed root of (up - down) / (unchanged + 1) each day.
        (
            "Advance/Decline Line",
            [
                200f64.sqrt(),
                200f64.sqrt() + 5.0,
                200f64.sqrt() + 5.0 - 50f64.sqrt(),
            ],
            200f64.sqrt() + 5.0 - 50f64.sqrt() + 10.0,
            230f64.sqrt(),
        ),
        (
            "Cumulative Volume Index",
            [200.0, 300.0, 200.0],
            400.0,
            230.0,
        ),
    ] {
        for wait in [true, false] {
            let what = |step: &str| format!("{name}, wait {wait}, {step}");
            let mut chart = egui_charts::ChartBuilder::new()
                .with_symbol("MAIN")
                .with_timeframe(Timeframe::Hour1)
                .build();
            chart.set_data(SeriesId::MAIN, hours((0, 0), (2, 11), &|_| 1.0));
            let mut native = IndicatorFactory::new().create(name).unwrap();
            native
                .set_input("timeframe", InputValue::Timeframe(Some(Timeframe::Day1)))
                .unwrap();
            native
                .set_input("wait_for_close", InputValue::Toggle(wait))
                .unwrap();
            // Advancing, declining and, for the line, unchanged issues or volume.
            let requests = native.data_requests();
            let native = chart.add_indicator(native);
            let first = [
                [300.0, 200.0, 100.0],
                [100.0, 100.0, 200.0],
                [0.0, 3.0, 1.0],
            ];
            let supply = |asked: &StudyDataRequest| {
                let at = requests.iter().position(|request| request == asked)?;
                Some(daily(&first[at]))
            };
            let (mut time, mut answered) = (0.0, Vec::new());
            settle_chart(&ctx, &mut chart, &mut time, &mut answered, &supply, None);
            // A history the chart already holds for its own study.
            let source = format!(
                "plot(\"x\", study({name:?}, timeframe = \"1D\", wait_for_close = {wait}));"
            );
            let script = chart.add_indicator(Box::new(compile(&source).study()));
            let ids = (native, script);
            let mut settle = |chart: &mut egui_charts::Chart| {
                settle_chart(&ctx, chart, &mut time, &mut answered, &supply, None);
            };
            settle(&mut chart);
            // An hour reads the day before; the hour before midnight closes its day, and the
            // last hour reads the latest day closed by its open, or the forming day without
            // waiting.
            let last = |waited: f64, forming: f64| Some(if wait { waited } else { forming });
            let anchors = [
                (22, None),
                (23, Some(days[0])),
                (47, Some(days[1])),
                (58, Some(days[1])),
                (59, last(days[1], days[2])),
            ];
            check(&chart, ids, &anchors, &what("first load"));
            chart.update(SeriesId::MAIN, bar(t(2, 11), 2.0));
            settle(&mut chart);
            check(&chart, ids, &[], &what("tick"));
            chart.update(SeriesId::MAIN, bar(t(2, 12), 1.0));
            settle(&mut chart);
            check(&chart, ids, &[], &what("new bar"));
            for hour in hours((2, 13), (3, 5), &|_| 1.0) {
                chart.update(SeriesId::MAIN, hour);
            }
            let advancing = daily(&[300.0, 200.0, 100.0, 400.0]);
            chart.set_study_data(requests[0].clone(), advancing, None);
            settle(&mut chart);
            let anchors = [(71, Some(days[2])), (77, last(days[2], day3))];
            check(&chart, ids, &anchors, &what("a day of one history"));
            let declining = daily(&[100.0, 100.0, 250.0]);
            chart.set_study_data(requests[1].clone(), declining, None);
            settle(&mut chart);
            check(&chart, ids, &[], &what("history tick"));
            let advancing = daily(&[330.0, 200.0, 100.0, 400.0]);
            chart.set_study_data(requests[0].clone(), advancing, None);
            settle(&mut chart);
            check(&chart, ids, &[(23, Some(corrected))], &what("correction"));
        }
    }

    // A week's change on an hourly chart reads the daily closes of the chart's symbol, 100 to
    // 103 from 5 January, on the trading dates of its instrument: in UTC, and five hours west,
    // where the first five hours fall on 11 January, which has no close a week before.
    let west = Instrument::new("MAIN").with_time_zone(TimezoneId::fixed_offset(-5 * 3600).unwrap());
    for (zone, instrument) in [("UTC", None), ("UTC-5", Some(west))] {
        let what = |step: &str| format!("Performance in {zone}, {step}");
        let mut chart = egui_charts::ChartBuilder::new()
            .with_symbol("MAIN")
            .with_timeframe(Timeframe::Hour1)
            .build();
        chart.set_instrument(instrument.clone());
        chart.set_data(
            SeriesId::MAIN,
            hours((7, 0), (9, 23), &|day| 100.0 + day as f64),
        );
        let request = StudyDataRequest {
            symbol: "MAIN".into(),
            timeframe: Some(Timeframe::Day1),
            metric: None,
        };
        // The five compared symbols stay unanswered.
        let supply = |asked: &StudyDataRequest| {
            (*asked == request).then(|| daily(&[100.0, 101.0, 102.0, 103.0]))
        };
        let native = IndicatorFactory::new().create("Performance").unwrap();
        let native = chart.add_indicator(native);
        let (mut time, mut answered) = (0.0, Vec::new());
        settle_chart(
            &ctx,
            &mut chart,
            &mut time,
            &mut answered,
            &supply,
            instrument.as_ref(),
        );
        let source = "plot(\"x\", study(\"Performance\", output = \"1W\"));";
        let script = chart.add_indicator(Box::new(compile(source).study()));
        let ids = (native, script);
        let mut settle = |chart: &mut egui_charts::Chart| {
            settle_chart(
                &ctx,
                chart,
                &mut time,
                &mut answered,
                &supply,
                instrument.as_ref(),
            );
        };
        settle(&mut chart);
        let mut anchors = match instrument {
            None => vec![(0, Some(100.0 * (107.0 - 100.0) / 100.0))],
            Some(_) => vec![
                (0, None),
                (4, None),
                (5, Some(100.0 * (107.0 - 100.0) / 100.0)),
            ],
        };
        anchors.push((71, Some(100.0 * (109.0 - 102.0) / 102.0)));
        check(&chart, ids, &anchors, &what("first load"));
        chart.update(SeriesId::MAIN, bar(t(9, 23), 110.0));
        settle(&mut chart);
        let anchors = [(71, Some(100.0 * (110.0 - 102.0) / 102.0))];
        check(&chart, ids, &anchors, &what("tick"));
        // 15 January in both, a week after the last daily close.
        chart.update(SeriesId::MAIN, bar(t(10, 6), 111.0));
        settle(&mut chart);
        let anchors = [(72, Some(100.0 * (111.0 - 103.0) / 103.0))];
        check(&chart, ids, &anchors, &what("new bar"));
        let ticked = daily(&[100.0, 101.0, 102.0, 103.5]);
        chart.set_study_data(request.clone(), ticked, instrument.clone());
        settle(&mut chart);
        let anchors = [(72, Some(100.0 * (111.0 - 103.5) / 103.5))];
        check(&chart, ids, &anchors, &what("history tick"));
        let corrected = daily(&[100.0, 101.0, 104.0, 103.5]);
        chart.set_study_data(request.clone(), corrected, instrument.clone());
        settle(&mut chart);
        let anchors = [(71, Some(100.0 * (110.0 - 104.0) / 104.0))];
        check(&chart, ids, &anchors, &what("correction"));
    }

    // A study calculated on another interval or symbol: RSI(2) on daily closes 10, 20, 15 and 25
    // from 4 January, whose first value is 100 * 5 / (5 + 2.5) on 6 January and the next
    // 100 * 7.5 / (7.5 + 1.25), and SMA(2) on hourly closes 100 + h of another symbol.
    let rsi = |gain: f64, loss: f64| 100.0 * gain / (gain + loss);
    let days = |closes: &[f64]| -> Vec<Bar> {
        let days = closes.iter().enumerate();
        days.map(|(day, &close)| bar(t(day as i64 - 1, 0), close))
            .collect()
    };
    let other = |count: i64| -> Vec<Bar> {
        (0..count)
            .map(|hour| bar(t(0, hour), 100.0 + hour as f64))
            .collect()
    };
    let near = |chart: &egui_charts::Chart, id, anchors: &[(usize, Option<f64>)], what: &str| {
        let line = line(chart, id);
        for &(at, expected) in anchors {
            let value = Some(line[at]).filter(|value| !value.is_nan());
            let close = match (value, expected) {
                (Some(value), Some(expected)) => (value - expected).abs() < 1e-9,
                (value, expected) => value == expected,
            };
            assert!(close, "{what}: the chart's study on bar {at}: {value:?}");
        }
    };
    for wait in [true, false] {
        let what = |step: &str| format!("calculation inputs, wait {wait}, {step}");
        let last = |waited: f64, forming: f64| Some(if wait { waited } else { forming });
        let mut chart = egui_charts::ChartBuilder::new()
            .with_symbol("MAIN")
            .with_timeframe(Timeframe::Hour1)
            .build();
        chart.set_data(SeriesId::MAIN, hours((0, 0), (2, 11), &|_| 1.0));
        let daily = |request: &StudyDataRequest| request.timeframe == Some(Timeframe::Day1);
        let supply = |asked: &StudyDataRequest| {
            if daily(asked) {
                Some(days(&[10.0, 20.0, 15.0, 25.0]))
            } else {
                (asked.symbol == "OTHER").then(|| other(60))
            }
        };
        let mut ids = Vec::new();
        for (name, input, value, call) in [
            (
                "RSI",
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Day1)),
                "calculation_timeframe = \"1D\"",
            ),
            (
                "SMA",
                "calculation_symbol",
                InputValue::Symbol("OTHER".into()),
                "calculation_symbol = \"OTHER\"",
            ),
        ] {
            let mut native = ConfiguredStudy::new(IndicatorFactory::new().create(name).unwrap());
            native.set_input("period", InputValue::Length(2)).unwrap();
            native.set_input(input, value).unwrap();
            native
                .set_input("wait_for_close", InputValue::Toggle(wait))
                .unwrap();
            let native = chart.add_indicator(Box::new(native));
            let source = format!(
                "plot(\"x\", study({name:?}, period = 2, {call}, wait_for_close = {wait}));"
            );
            let script = chart.add_indicator(Box::new(compile(&source).study()));
            ids.push((native, script));
        }
        let (mut time, mut answered) = (0.0, Vec::new());
        let mut settle = |chart: &mut egui_charts::Chart| {
            settle_chart(&ctx, chart, &mut time, &mut answered, &supply, None);
        };
        settle(&mut chart);
        let requests = chart.study_data_requests();
        let request = |find: &dyn Fn(&StudyDataRequest) -> bool| {
            requests
                .iter()
                .find(|request| find(request))
                .cloned()
                .unwrap()
        };
        let (day, symbol) = (request(&daily), request(&|asked| asked.symbol == "OTHER"));
        let verify = |chart: &egui_charts::Chart, rsi_at: &[_], sma_at: &[_], step: &str| {
            near(chart, ids[0].0, rsi_at, &what(step));
            near(chart, ids[1].0, sma_at, &what(step));
            check(chart, ids[0], &[], &what(step));
            check(chart, ids[1], &[], &what(step));
        };
        // An hour reads the day closed by its close; the last hour the day closed by its open,
        // or the forming day without waiting. Another symbol's bar of the same hour, or none.
        let (first, second) = (rsi(5.0, 2.5), rsi(7.5, 1.25));
        let anchors = [
            (23, None),
            (47, Some(first)),
            (58, Some(first)),
            (59, last(first, second)),
        ];
        let averages = [(0, None), (1, Some(100.5)), (59, Some(158.5))];
        verify(&chart, &anchors, &averages, "first load");
        chart.update(SeriesId::MAIN, bar(t(2, 11), 2.0));
        settle(&mut chart);
        verify(&chart, &anchors, &averages, "tick");
        chart.update(SeriesId::MAIN, bar(t(2, 12), 1.0));
        settle(&mut chart);
        let anchors = [(59, Some(first)), (60, last(first, second))];
        verify(&chart, &anchors, &[(60, None)], "new bar");
        for hour in hours((2, 13), (3, 5), &|_| 1.0) {
            chart.update(SeriesId::MAIN, hour);
        }
        chart.set_study_data(day.clone(), days(&[10.0, 20.0, 15.0, 25.0, 35.0]), None);
        settle(&mut chart);
        let anchors = [(71, Some(second)), (77, last(second, rsi(8.75, 0.625)))];
        verify(&chart, &anchors, &[], "a day of the daily history");
        chart.set_study_data(day.clone(), days(&[10.0, 20.0, 15.0, 25.0, 45.0]), None);
        settle(&mut chart);
        let anchors = [(77, last(second, rsi(13.75, 0.625)))];
        verify(&chart, &anchors, &[], "daily history tick");
        chart.set_study_data(symbol, other(61), None);
        settle(&mut chart);
        verify(
            &chart,
            &[],
            &[(60, Some(159.5)), (61, None)],
            "an hour of the symbol",
        );
        chart.set_study_data(day, days(&[10.0, 12.0, 15.0, 25.0, 45.0]), None);
        settle(&mut chart);
        verify(&chart, &[(47, Some(100.0))], &[], "correction");
    }
}

/// Lower candles and execution-only updates give the same lines as the chart's studies, with
/// independent requests and execution sources when the script study is cloned onto another chart.
#[test]
fn volume_delta_calls_equal_the_chart_study_through_the_widget() {
    use egui_charts::model::{OrderSide, Tick};
    use egui_charts::widget::SeriesId;

    let start = "2026-01-02T00:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap();
    let candle = |minute, open: f64, close: f64, volume| {
        Bar::new(
            start + chrono::Duration::minutes(minute),
            open,
            open.max(close),
            open.min(close),
            close,
            volume,
        )
    };
    let candles = [
        candle(0, 10.0, 11.0, 5.0),
        candle(1, 11.0, 10.5, 3.0),
        candle(60, 10.5, 10.5, 4.0),
        candle(90, 10.5, 12.0, 6.0),
        candle(120, 12.0, 11.0, 2.0),
    ];
    let chart_bars: Vec<_> = [0, 60, 120]
        .map(|minute| candle(minute, 10.0, 11.0, 10.0))
        .into();
    let trades: Vec<_> = [
        (10, 10.0, 5.0, Some(OrderSide::Buy)),
        (20, 10.0, 3.0, Some(OrderSide::Sell)),
        (70, 11.0, 4.0, None),
        (80, 11.0, 1.0, Some(OrderSide::Sell)),
        (130, 10.0, 2.0, Some(OrderSide::Sell)),
        (150, 12.0, 5.0, Some(OrderSide::Buy)),
    ]
    .into_iter()
    .map(|(minute, price, size, side)| {
        Tick::new(start + chrono::Duration::minutes(minute), price, size, side)
    })
    .collect();
    let line = |chart: &egui_charts::Chart, id| {
        chart
            .indicators()
            .find(|(at, _)| *at == id)
            .unwrap()
            .1
            .values()
            .line(0)
            .to_vec()
    };
    let flows = |chart: &egui_charts::Chart, id| {
        chart
            .indicators()
            .find(|(at, _)| *at == id)
            .unwrap()
            .1
            .order_flow_inputs()
            .to_vec()
    };
    let ctx = egui::Context::default();
    for (name, ticks) in [
        ("Volume Delta", false),
        ("Cumulative Volume Delta", false),
        ("Up/Down Volume", false),
        ("Volume Delta", true),
        ("Cumulative Volume Delta", true),
    ] {
        for wait in [true, false] {
            let what = format!("{name}, ticks {ticks}, wait {wait}");
            let mut chart = egui_charts::ChartBuilder::new()
                .with_symbol("MAIN")
                .with_timeframe(Timeframe::Hour1)
                .build();
            chart.set_data(SeriesId::MAIN, chart_bars.clone());
            let args = if ticks {
                ", aggregation = \"Ticks\""
            } else {
                ""
            };
            let source = format!("plot(\"x\", study({name:?}{args}));");
            let script = compile(&source);
            assert_eq!(script.check(&chart_bars), Ok(()), "{what}");
            let mut study = ConfiguredStudy::new(Box::new(script.study()));
            study
                .set_input("wait_for_close", InputValue::Toggle(wait))
                .unwrap();
            let scripted = chart.add_indicator(Box::new(study));
            let (mut time, mut answered) = (0.0, Vec::new());
            let mut settle = |chart: &mut egui_charts::Chart| {
                settle_chart(&ctx, chart, &mut time, &mut answered, &|_| None, None);
            };
            settle(&mut chart);
            if ticks {
                assert_eq!(flows(&chart, scripted).len(), 1, "{what}");
            } else {
                let requests = chart.study_data_requests();
                assert_eq!(requests.len(), 1, "{what}: {requests:?}");
                assert_eq!(requests[0].timeframe, Some(Timeframe::Min1), "{what}");
            }
            let mut native = IndicatorFactory::new().create(name).unwrap();
            if ticks {
                native
                    .set_input("aggregation", InputValue::Choice(1))
                    .unwrap();
            }
            let native = chart.add_indicator(native);
            let check = |chart: &egui_charts::Chart, expected: &[f64], step| {
                let got = line(chart, scripted);
                let own = line(chart, native);
                assert!(
                    same(&own, expected),
                    "{what}, {step}: native {own:?}, expected {expected:?}"
                );
                assert!(
                    same(&got, &own),
                    "{what}, {step}: script {got:?}, native {own:?}"
                );
            };
            if ticks {
                let push = |chart: &egui_charts::Chart, trade: &Tick| {
                    for id in [native, scripted] {
                        for flow in flows(chart, id) {
                            flow.push_trade(&BarClock::new(Timeframe::Hour1), trade);
                        }
                    }
                };
                for trade in &trades[..5] {
                    push(&chart, trade);
                }
                for id in [native, scripted] {
                    chart.indicator_mut(id).unwrap();
                }
                settle(&mut chart);
                let cumulative = name == "Cumulative Volume Delta";
                check(
                    &chart,
                    &if cumulative {
                        [2.0, 5.0, 3.0]
                    } else {
                        [2.0, 3.0, -2.0]
                    },
                    "executions only",
                );
                push(&chart, &trades[5]);
                chart.update(SeriesId::MAIN, candle(120, 10.0, 12.0, 15.0));
                settle(&mut chart);
                check(
                    &chart,
                    &if cumulative {
                        [2.0, 5.0, 8.0]
                    } else {
                        [2.0, 3.0, 3.0]
                    },
                    "live execution",
                );

                let cloned = chart
                    .indicators()
                    .find(|(id, _)| *id == scripted)
                    .unwrap()
                    .1
                    .clone_box();
                let mut other = egui_charts::ChartBuilder::new()
                    .with_symbol("OTHER")
                    .with_timeframe(Timeframe::Hour1)
                    .build();
                other.set_data(SeriesId::MAIN, chart_bars.clone());
                let clone = other.add_indicator(cloned);
                settle(&mut other);
                let inputs = flows(&other, clone);
                assert_eq!(inputs.len(), 1);
                inputs[0].push_trade(
                    &BarClock::new(Timeframe::Hour1),
                    &Tick::new(start, 1.0, 99.0, Some(OrderSide::Buy)),
                );
                other.indicator_mut(clone).unwrap();
                settle(&mut other);
                assert_eq!(line(&other, clone)[0], 99.0, "{what}: independent clone");
                chart.indicator_mut(scripted).unwrap();
                settle(&mut chart);
                check(
                    &chart,
                    &if cumulative {
                        [2.0, 5.0, 8.0]
                    } else {
                        [2.0, 3.0, 3.0]
                    },
                    "other chart's executions",
                );
            } else {
                let request = chart
                    .study_data_requests()
                    .into_iter()
                    .find(|r| r.timeframe == Some(Timeframe::Min1))
                    .unwrap();
                chart.set_study_data(request.clone(), candles.to_vec(), None);
                settle(&mut chart);
                let (initial, ticked, corrected): (&[f64], &[f64], &[f64]) = match name {
                    "Volume Delta" => (&[2.0, 2.0, -2.0], &[2.0, 2.0, 1.0], &[4.0, 2.0, 1.0]),
                    "Cumulative Volume Delta" => {
                        (&[2.0, 4.0, 2.0], &[2.0, 4.0, 5.0], &[4.0, 6.0, 7.0])
                    }
                    _ => (&[5.0, 6.0, 0.0], &[5.0, 6.0, 2.0], &[7.0, 6.0, 2.0]),
                };
                check(&chart, initial, "candles supplied");
                chart.update(SeriesId::MAIN, candle(120, 10.0, 12.0, 10.0));
                settle(&mut chart);
                check(&chart, initial, "chart tick");
                let mut changed = candles.to_vec();
                changed[4] = candle(120, 12.0, 13.0, 2.0);
                changed.push(candle(121, 13.0, 12.5, 1.0));
                chart.set_study_data(request.clone(), changed.clone(), None);
                settle(&mut chart);
                check(&chart, ticked, "candle tick");
                changed[0].volume = 7.0;
                chart.set_study_data(request, changed, None);
                settle(&mut chart);
                check(&chart, corrected, "correction");
                chart.update(SeriesId::MAIN, candle(180, 10.0, 11.0, 10.0));
                settle(&mut chart);
                let mut appended = corrected.to_vec();
                appended.push(f64::NAN);
                check(&chart, &appended, "new chart bar without candles");
                if name == "Volume Delta" {
                    let cloned = chart
                        .indicators()
                        .find(|(id, _)| *id == scripted)
                        .unwrap()
                        .1
                        .clone_box();
                    let mut other = egui_charts::ChartBuilder::new()
                        .with_symbol("MAIN")
                        .with_timeframe(Timeframe::Day1)
                        .build();
                    other.set_data(SeriesId::MAIN, vec![chart_bars[0].clone()]);
                    other.add_indicator(cloned);
                    for _ in 0..2 {
                        settle(&mut other);
                        settle(&mut chart);
                    }
                    assert!(
                        other
                            .study_data_requests()
                            .iter()
                            .all(|r| r.timeframe == Some(Timeframe::Min5))
                    );
                    assert!(!other.study_data_requests().is_empty());
                    assert!(
                        chart
                            .study_data_requests()
                            .iter()
                            .all(|r| r.timeframe == Some(Timeframe::Min1))
                    );
                }
            }
            let before = line(&chart, scripted);
            for id in [native, scripted] {
                chart.indicator_mut(id).unwrap();
            }
            settle(&mut chart);
            check(&chart, &before, "full recalculation");
            // A fresh calculation also checks the script, which skips unchanged update calls.
            let fresh = chart
                .indicators()
                .find(|(id, _)| *id == scripted)
                .unwrap()
                .1
                .clone_box();
            let fresh = chart.add_indicator(fresh);
            settle(&mut chart);
            if ticks {
                for flow in flows(&chart, fresh) {
                    for trade in &trades {
                        flow.push_trade(&BarClock::new(Timeframe::Hour1), trade);
                    }
                }
                chart.indicator_mut(fresh).unwrap();
                settle(&mut chart);
            }
            let full = line(&chart, fresh);
            assert_eq!(full.len(), before.len(), "{what}: fresh calculation");
            for (bar, (full, before)) in full.iter().zip(&before).enumerate() {
                assert_eq!(full.to_bits(), before.to_bits(), "{what}: fresh bar {bar}");
            }
        }
    }
}

/// A run that requests a history the chart has not offered yet leaves the output before it in
/// place while the study runs, its values, colours, alert conditions, alert messages and drawings:
/// until a run has read the history, until the chart offers none, and for good when the run that
/// reads it stops. A tick while the requesting run is in flight changes none of that.
#[test]
fn discovery_keeps_the_last_published_output() {
    let source = r##"input target = symbol("Symbol", "");
input slow = bool("Slow", false);
// Longer than the call that starts the run waits for it.
if slow && bar_index == 0 { let i = 0; while i < 50000 { i += 1; } }
let value = study("SMA", period = 1, calculation_symbol = target);
if value > 100.0 { loop {} }
plot("x", value, color = if is_na(value) { "#FF0000" } else { "#00FF00" });
alert("Read", !is_na(value));
if !is_na(value) { raise_alert("At " + value); }
label("x", bar_index, value, "read");
segment("x", bar_index, value, bar_index, close);
zone("x", bar_index, bar_index, value + 1.0, value);
marker(bar_index, value, "up");"##;
    let closes = |first: f64| opens_closes(&[0.0, 1.0, 2.0].map(|i| (first + i, first + i)));
    let output = |study: &CustomIndicator| {
        let bars = 0..study.values().len();
        let colors: Vec<_> = bars.clone().map(|bar| study.plot_color(0, bar)).collect();
        let alert = |bar| (study.alert_condition(0, bar), study.alert_message(1, bar));
        let alerts: Vec<_> = bars.map(alert).collect();
        let (line, labels, markers) = (study.values().line(0), study.labels(), study.markers());
        let (segments, zones) = (study.price_segments(), study.zones());
        format!("{line:?} {colors:?} {alerts:?} {labels:?} {markers:?} {segments:?} {zones:?}")
    };
    // Whether the requesting run is slow and a tick arrives meanwhile, the first close of the
    // history where the chart holds it, the limit of a bar, which the run that reads the last
    // history passes, and the line at the end.
    let (long, short) = (Duration::from_secs(60), Duration::from_millis(50));
    for (slow, history, bar, expected) in [
        (false, Some(4.0), long, [4.0, 5.0, 6.0]),
        (false, None, long, [f64::NAN; 3]),
        (true, Some(4.0), long, [4.0, 5.0, 6.0]),
        (true, None, long, [f64::NAN; 3]),
        (false, Some(400.0), short, [1.0, 2.0, 3.0]),
    ] {
        let row = format!("slow {slow}, history {history:?}");
        let limits = Limits {
            bar,
            ..Limits::default()
        };
        let mut chart = closes(1.0);
        let mut study = calculated(&limited(source, limits), &chart);
        assert_eq!(study.values().line(0), [1.0, 2.0, 3.0], "{row}");
        let drawn = [
            study.labels().len(),
            study.markers().len(),
            study.price_segments().len(),
            study.zones().len(),
        ];
        assert_eq!(drawn, [3; 4], "{row}");
        assert_eq!(study.alert_message(1, 2), Some("At 3.0"), "{row}");
        let before = output(&study);
        let symbol = InputValue::Symbol("OTHER".into());
        study.set_input("target", symbol).unwrap();
        study.set_input("slow", InputValue::Toggle(slow)).unwrap();
        let held = history.map(closes);
        let clock = BarClock::new(Timeframe::Min1);
        let started = std::time::Instant::now();
        let mut from = 0;
        loop {
            // A chart offers a study the histories requested before the call that it holds.
            let requests = study.data_requests().into_iter();
            let offered = requests.zip(held.iter()).map(|(request, bars)| StudyData {
                request,
                bars,
                clock: clock.clone(),
                instrument: None,
                timeframe: Timeframe::Min1,
                chart: Some(StudyChart {
                    clock: clock.clone(),
                    wait_for_close: true,
                }),
            });
            study.update_data(&chart, from, &offered.collect::<Vec<_>>());
            let Some(Calculation::Running(_)) = study.calculation() else {
                break;
            };
            assert_eq!(output(&study), before, "{row}");
            assert!(started.elapsed() < Duration::from_secs(30), "{row}");
            std::thread::sleep(Duration::from_millis(1));
            from = chart.len();
            if slow && chart[2].close == 3.0 {
                from = 2;
                chart[2].close = 2.5;
            }
        }
        let line = study.values().line(0);
        assert!(same(line, &expected), "{row}: {line:?}");
        let calculation = study.calculation();
        let done = matches!(calculation, Some(Calculation::Done(_)));
        assert_eq!(done, bar == long, "{row}: {calculation:?}");
        assert!(done || output(&study) == before, "{row}");
    }
}

/// The math helpers follow `f64` and propagate missing values, and take precedence over the
/// engine's own `min`, `max` and `sign`, whose `max(NaN, 1.0)` is 1.
#[test]
fn math_helpers_follow_f64_and_propagate_missing_values() {
    let bar = Bar::new(
        chrono::DateTime::UNIX_EPOCH,
        100.0,
        100.0,
        100.0,
        100.0,
        1.0,
    );
    for (expression, expected) in [
        ("max(1.0, na)", f64::NAN),
        ("max(na, 1.0)", f64::NAN),
        ("min(na, 1.0)", f64::NAN),
        ("min(2, 1.5)", 1.5),
        ("sign(-0.5)", -1.0),
        ("sign(0.0)", 0.0),
        ("round(1.25, 1)", 1.3),
        ("clamp(5.0, 0.0, 1.0)", 1.0),
        ("pow(2, 10)", 1024.0),
        ("abs(close - 101.0)", 1.0),
    ] {
        let study = calculated(
            &compile(&format!("plot(\"x\", {expression});")),
            std::slice::from_ref(&bar),
        );
        assert!(
            same(study.values().line(0), &[expected]),
            "{expression}: {:?}",
            study.values().line(0)
        );
    }
}

/// Arrays and maps compare and write as Rhai's own `==` and `to_string` do, which the engine
/// replaces to keep the stack flat: item by item, nested ones included, with keys in order.
#[test]
fn arrays_and_maps_compare_and_write_as_rhai_does() {
    for (expression, expected) in [
        (r#"[1, [2.5, "a"]] == [1, [2.5, "a"]]"#, true),
        (r#"[1, [2.5, "a"]] != [1, [2.5, "b"]]"#, true),
        (r#"[1, "a"] == [1, 2]"#, false),
        ("#{a: [1], b: #{c: ()}} == #{b: #{c: ()}, a: [1]}", true),
        ("#{a: 1} == #{b: 1}", false),
        // Keys named as declarations stay keys when the bars run without the declarations.
        ("#{state: 1, display: 2}.len() == 2", true),
        (
            r#"`${[1, "a", [2.5, ()], #{b: [true], a: #{}}]}` == "[1, \"a\", [2.5, ()], #{\"a\": #{}, \"b\": [true]}]""#,
            true,
        ),
    ] {
        let source = format!("plot(\"x\", if {expression} {{ 1.0 }} else {{ 0.0 }});");
        let study = calculated(&compile(&source), &bars(1, 3));
        let expected = if expected { 1.0 } else { 0.0 };
        assert_eq!(study.values().line(0), [expected], "{expression}");
    }
}

/// The update contract `is_incremental` promises: appended bars, a changed last bar and a
/// change deep in history give the values of a fresh calculation, and an appended bar settles
/// within a second.
#[test]
fn updates_equal_full_calculations() {
    let mut rows: Vec<_> = examples()
        .iter()
        .map(|&(title, source)| (title, source, with_gaps(600, 2), 300))
        .collect();
    // The appended bar steps the call over the 20,000 bars it skipped.
    rows.push((
        "skipped call",
        "if bar_index < 20000 || bar_index == 40000 {\n    plot(\"x\", sma(close, 20000));\n}",
        bars(40_001, 2),
        40_000,
    ));
    for (title, source) in [
        // Colours and drawings, which a bar may make for an earlier one.
        (
            "colours and drawings",
            r##"display(overlay = true);
            plot("x", close, color = if close > close[1] { rgb(0, 200, 0) } else { na });
            plot("b", close, style = "bar_color", color = if close > open { "#2962FF" } else { na });
            plot("m", na, color = "#FF6D00");
            series hh = highest(high, 20);
            series ll = lowest(low, 20);
            if bar_index >= 20 && close > hh[1] {
                label("m", bar_index - 1, high[1], "Break");
                zone("m", bar_index - 5, bar_index, high, low);
            }
            if bar_index >= 20 && close < ll[1] {
                segment("m", bar_index - 20, low[20], bar_index, low);
                marker(bar_index, low, "down");
            }"##,
        ),
        ("study", r#"plot("x", study("RSI", period = 14));"#),
        (
            "chained study",
            r#"plot("x", study("RSI", source = study("EMA", period = 10)));"#,
        ),
        // Changes values it gave earlier bars.
        ("revising study", r#"plot("x", study("ZigZag"));"#),
        // As many studies as a script computes, the last for each value of the last bar.
        (
            "studies at the limit",
            r#"let s = 0.0; for n in 1..64 { s += study("SMA", period = n); }
            if bar_index == 599 { s += study("SMA", period = 100 + floor(close)); }
            plot("x", s);"#,
        ),
    ] {
        rows.push((title, source, bars(600, 2), 300));
    }
    for (title, source, fixture, start) in rows {
        let script = compile(source);
        let fresh = |bars: &[Bar]| calculated(&script, bars).values().columns().to_vec();
        let same_as_fresh = |study: &CustomIndicator, bars: &[Bar], step: &str| {
            let fresh = calculated(&script, bars);
            assert_eq!(study.values().len(), bars.len(), "{title}: {step}");
            for (line, expected) in fresh.values().columns().iter().enumerate() {
                assert!(
                    same(study.values().line(line), expected),
                    "{title}: {step}, plot {line}"
                );
                for bar in 0..bars.len() {
                    assert_eq!(
                        study.plot_color(line, bar),
                        fresh.plot_color(line, bar),
                        "{title}: {step}, plot {line}, bar {bar}"
                    );
                }
            }
            assert_eq!(study.labels(), fresh.labels(), "{title}: {step}");
            assert_eq!(
                study.price_segments(),
                fresh.price_segments(),
                "{title}: {step}"
            );
            assert_eq!(study.zones(), fresh.zones(), "{title}: {step}");
            // `IndicatorMarker` has no `PartialEq`.
            let markers = |study: &CustomIndicator| format!("{:?}", study.markers());
            assert_eq!(markers(study), markers(&fresh), "{title}: {step}");
        };
        assert!(
            fresh(&fixture)
                .iter()
                .all(|line| line.len() == fixture.len())
        );
        let mut bars = fixture[..start].to_vec();
        let mut study = calculated(&script, &bars);
        for bar in &fixture[start..] {
            bars.push(bar.clone());
            let started = std::time::Instant::now();
            study.update(&bars, bars.len() - 1);
            settle(&mut study, &bars);
            let took = started.elapsed();
            assert!(
                took < Duration::from_secs(1),
                "{title}: appended bar took {took:?}"
            );
        }
        same_as_fresh(&study, &bars, "appended");
        for close in [101.5, 98.25] {
            let last = bars.len() - 1;
            bars[last].close = close;
            study.update(&bars, last);
            settle(&mut study, &bars);
            same_as_fresh(&study, &bars, "last bar changed");
        }
        bars[150].close += 3.0;
        study.update(&bars, 150);
        settle(&mut study, &bars);
        same_as_fresh(&study, &bars, "bar 150 changed");
    }
}

/// Done when 4 of #3631 for compile errors: a refused script names its line and column. For a
/// declaration the column is the token after the offending literal, where Rhai places a custom
/// syntax error.
#[test]
fn scripts_are_refused_at_their_line_and_column() {
    let choices = (0..65).map(|i| format!("\"c{i}\"")).collect::<Vec<_>>();
    let choices = format!(
        "input c = choice(\"C\", \"c0\", [{}]);\nplot(\"x\", 1.0);",
        choices.join(", ")
    );
    let histories: String = (10..51)
        .map(|i| format!("bars b{i} = history(\"\", \"1D\");\n"))
        .collect();
    let alerts: String = (0..33)
        .map(|i| format!("alert(\"a{i}\", true);\n"))
        .chain(["plot(\"x\", 1.0);".into()])
        .collect();
    let long = format!(
        "alert(\"x\", true, \"{}\");\nplot(\"x\", 1.0);",
        "m".repeat(4001)
    );
    let mut factory = IndicatorFactory::new();
    let script = compile("plot(\"x\", close);");
    factory.register("Script", move || Box::new(script.study()));
    for (source, line, column, fragment) in [
        // The `)` where the operand belongs.
        ("plot(\"x\", close +);", 1, 18, "Unexpected ')'"),
        ("", 1, 1, "needs at least one plot"),
        // A reading is not an order, so the script still needs a plot.
        ("let p = position();", 1, 1, "needs at least one plot"),
        // The kind itself, the token after the `=`.
        (
            "input n = size(\"N\", 1, 0, 9);",
            1,
            11,
            "unknown input kind size",
        ),
        // The `=` after the id.
        (
            "input plot_offset = length(\"Offset\", 1, 0, 9);",
            1,
            19,
            "reserved by the chart",
        ),
        // The `;` after the declaration, once all its arguments are read.
        (
            "input n = length(\"N\", 0, 1, 9);",
            1,
            31,
            "default 0 outside",
        ),
        // The `,` after the repeated title.
        (
            "plot(\"x\", close);\nplot(\"x\", open);",
            2,
            9,
            "plot \"x\" is declared twice",
        ),
        // The first error, before a call that is refused too.
        (
            "plot(\"x\", clse + smaa(1));",
            1,
            11,
            "clse is not declared",
        ),
        // A branch no bar takes; the name of the call, counted by hand.
        (
            "if bar_index > 1000000 { smaa(close, 5); }\nplot(\"y\", close);",
            1,
            26,
            "no function smaa",
        ),
        // A method, after comments that end at a carriage return, which alone ends a line too.
        (
            "// one\r\nlet a = []; // two\rif false { a.psuh /* */ (1); }\nplot(\"x\", 1.0);",
            3,
            14,
            "no function psuh",
        ),
        // In the second expression of a string, after quotes that open none and a string that
        // ends in a function.
        (
            "let c = ['\"', '\\'']; fn f() { `${1}` }\n\
             let s = `a ${1} smab(1) ${#{b: 1}.b +\n  smaa(1)}`;\nplot(\"x\", 1.0);",
            3,
            3,
            "no function smaa",
        ),
        // A call in the caller's scope, the first error before an undeclared name.
        ("plot(\"x\", smaa!(clse, 5));", 1, 11, "no function smaa"),
        // The end of a range is no method, so the key of the same name does not define it.
        (
            "let m = #{n: 1};\nfor i in 0..n(2) {}\nplot(\"x\", m.n);",
            2,
            13,
            "no function n",
        ),
        // Nor does a variable that holds a function, which `f.call(1)` calls.
        (
            "fn g(x) { x }\nlet f = Fn(\"g\");\nplot(\"x\", f(1));",
            3,
            11,
            "no function f",
        ),
        // No clock, and no blocking of the thread, which the standard package's sleep does.
        ("plot(\"x\", timestamp());", 1, 11, "no function timestamp"),
        (
            "plot(\"x\", if bar_index == 20 { sleep(1); close } else { close });",
            1,
            32,
            "no function sleep",
        ),
        ("plot(\"x\", eval(\"1\"));", 1, 11, "eval"),
        ("import \"x\" as y;\nplot(\"x\", 1);", 1, 1, "import"),
        // A closure shares what it captures behind locks that sleep, and can hold itself.
        (
            "let a = [1];\nlet f = |x| { a.push(x); true };\nplot(\"x\", 1.0);",
            2,
            9,
            "anonymous functions",
        ),
        // Each step doubles a value that the size limits do not see into.
        (
            "fn g() { 1 } let f = Fn(\"g\"); for i in 0..20 { f = f.curry(f); }\nplot(\"x\", 1.0);",
            1,
            54,
            "curry",
        ),
        // A method, read on its own line after a comment that a lone carriage return ends.
        (
            "// c\rfn g() { 1 } let f = Fn(\"g\"); f = f.curry(f);\nplot(\"x\", 1.0);",
            2,
            37,
            "reserved keyword 'curry' is disabled",
        ),
        // The 65th choice, as the declaration walks its tokens again for each one.
        (
            choices.as_str(),
            1,
            choices.find("\"c64\"").unwrap() + 1,
            "at most 64 choices",
        ),
        // The token after the name.
        (
            "plot(\"x\", study(\"RS\", period = 14));",
            1,
            21,
            "no study \"RS\" is registered",
        ),
        (
            "plot(\"x\", study(RSI));",
            1,
            20,
            "the study's name is a string; got a name",
        ),
        (
            "plot(\"x\", study(\"RSI\" + \"a\"));",
            1,
            23,
            "Expecting ')'",
        ),
        // Values that would arrive later, and none to read.
        (
            "plot(\"x\", study(\"Script\"));",
            1,
            25,
            "study \"Script\" calculates on its own",
        ),
        (
            "plot(\"x\", study(\"Time Price Opportunity\"));",
            1,
            41,
            "has no line to read",
        ),
        // The `=` after the id.
        (
            "plot(\"x\", study(\"RSI\", perod = 14));",
            1,
            30,
            "study \"RSI\" has no input perod",
        ),
        (
            "plot(\"x\", study(\"RSI\", \"perods [0]\" = 5));",
            1,
            37,
            "study \"RSI\" has no input perods [0]",
        ),
        (
            "plot(\"x\", study(\"RSI\", period = 5, \"period\" = 6));",
            1,
            45,
            "input period is given twice",
        ),
        // The `)` after the title.
        (
            "plot(\"x\", study(\"RSI\", output = 3));",
            1,
            34,
            "output is a string; got an int",
        ),
        (
            "plot(\"x\", study(\"BB\", output = \"Lower\"));",
            1,
            39,
            "no output \"Lower\" with these inputs; it has \"BB Upper\", \"BB Middle\", \"BB Lower\"",
        ),
        // Every line of this study is an average, shown with its length.
        (
            "plot(\"x\", study(\"GMMA\", output = \"EMA\"));",
            1,
            39,
            "it has \"EMA(3)\", \"EMA(5)\"",
        ),
        (
            "bars h = hist(\"SPY\", \"1D\");\nplot(\"x\", h.close);",
            1,
            10,
            "expecting history(SYMBOL, INTERVAL)",
        ),
        (
            "bars h = history(spy, \"1D\");\nplot(\"x\", h.close);",
            1,
            21,
            "spy is not a symbol input declared above",
        ),
        (
            "bars h = history(\"SPY\", \"1X\");\nplot(\"x\", h.close);",
            1,
            29,
            "\"1X\" is no interval",
        ),
        (
            "input every = interval(\"Interval\", \"1X\");\nplot(\"x\", 1.0);",
            1,
            41,
            "\"1X\" is no interval",
        ),
        // The `;` after the 41st.
        (histories.as_str(), 41, 29, "at most 40 histories"),
        // An alert's name is read when the script compiles: the token after the `(`.
        (
            "let m = \"x\";\nalert(m, true);\nplot(\"x\", 1.0);",
            2,
            7,
            "a string in double quotes",
        ),
        (
            "alert('x', true);\nplot(\"x\", 1.0);",
            1,
            7,
            "a string in double quotes",
        ),
        (
            "alert(\"a\\\"b\", true);\nplot(\"x\", 1.0);",
            1,
            7,
            "without escapes",
        ),
        (
            "alert(\" \", true);\nplot(\"x\", 1.0);",
            1,
            7,
            "the name is empty",
        ),
        (
            "alert(\"Any raise_alert call\", true);\nraise_alert(\"x\");\nplot(\"x\", 1.0);",
            1,
            7,
            "names the condition of raise_alert",
        ),
        // `raise_alert(` is 12 characters, `"x"` 13 to 15 and the frequency starts at 18.
        (
            "raise_alert(\"x\", \"every\");\nplot(\"x\", 1.0);",
            1,
            18,
            "the frequency is \"all\", \"once_per_bar\" or \"once_per_bar_close\"",
        ),
        (
            "let f = \"all\";\nraise_alert(\"x\", f);\nplot(\"x\", 1.0);",
            2,
            18,
            "the frequency is \"all\", \"once_per_bar\" or \"once_per_bar_close\"",
        ),
        (
            "raise_alert(\"x\", \"all\");\nraise_alert(\"y\");\nplot(\"x\", 1.0);",
            2,
            1,
            "raise_alert calls give one frequency; an earlier call gives \"all\"",
        ),
        (
            "raise_alert(\"x\");\nraise_alert(\"y\", \"all\");\nplot(\"x\", 1.0);",
            2,
            18,
            "raise_alert calls give one frequency; an earlier call gives \"once_per_bar\"",
        ),
        // The `,` after `"all"`.
        (
            "raise_alert(\"x\", \"all\", 1);\nplot(\"x\", 1.0);",
            1,
            23,
            "raise_alert takes a message and a frequency",
        ),
        // The `)` where the condition belongs.
        (
            "alert(\"x\");\nplot(\"x\", 1.0);",
            1,
            10,
            "a name and a condition",
        ),
        // The 33rd name.
        (alerts.as_str(), 33, 7, "at most 32 alerts"),
        // So is its message: the token after the condition's `,`.
        (
            "let m = \"y\";\nalert(\"x\", true, m);\nplot(\"x\", 1.0);",
            2,
            18,
            "the message is a string",
        ),
        (
            "alert(\"x\", true, \"a\\\"b\");\nplot(\"x\", 1.0);",
            1,
            18,
            "the message is a string",
        ),
        (
            "alert(\"x\", true, \"a\" + \"b\");\nplot(\"x\", 1.0);",
            1,
            18,
            "the message is a string",
        ),
        (
            "alert(\"x\", true, \" \");\nplot(\"x\", 1.0);",
            1,
            18,
            "the message is empty",
        ),
        (long.as_str(), 1, 18, "at most 4000 characters"),
        (
            "alert(\"x\", true, \"a\");\nalert(\"x\", false, \"b\");\nplot(\"x\", 1.0);",
            2,
            19,
            "alert \"x\" already has another message",
        ),
        // The `,` where the call should end.
        (
            "alert(\"x\", true, \"m\", 1);\nplot(\"x\", 1.0);",
            1,
            21,
            "a name, a condition and a message",
        ),
        // An alert is no plot.
        ("alert(\"x\", true);", 1, 1, "needs at least one plot"),
        // The `;` after the call: bar colours repaint the price bars.
        (
            "plot(\"x\", close, style = \"bar_color\");",
            1,
            38,
            "display(overlay = true) comes before it",
        ),
        // The `;` after the declaration.
        (
            "input c = color(\"C\", \"red\");\nplot(\"x\", 1.0);",
            1,
            28,
            "the default of a color input is \"#RRGGBB\" or \"#RRGGBBAA\"; got \"red\"",
        ),
        (
            "input c = color(\"C\", \"#12345\");\nplot(\"x\", 1.0);",
            1,
            31,
            "the default of a color input",
        ),
        // A drawing's plot is read when the script compiles: the token after the `(`.
        (
            "plot(\"x\", close);\nlabel(\"Nope\", bar_index, close, \"t\");",
            2,
            7,
            "no plot \"Nope\" is declared",
        ),
        (
            "plot(\"x\", close);\nlet t = \"x\";\nzone(t, 0, bar_index, high, low);",
            3,
            6,
            "zone names its plot by a title in double quotes, without escapes",
        ),
    ] {
        let error = Script::compile("Test", source, &factory).unwrap_err();
        assert_eq!(
            (error.line, error.column, error.bar),
            (line, column, None),
            "{source:?}: {error}"
        );
        assert!(error.message.contains(fragment), "{source:?}: {error}");
    }
}

/// What a script may call compiles: its own functions, helpers, the functions and methods of
/// Rhai's values and the functions a map holds; and no text, comment or keyword before a `(` is
/// a call.
/// An error's span is the name or number at its line and column, counted in characters, or the
/// single character there, clamped to the text, with lines counted as the engine counts them.
#[test]
fn script_error_spans_cover_the_token_at_the_position() {
    let error = |line, column| ScriptError {
        message: String::new(),
        line,
        column,
        bar: None,
    };
    for (text, line, column, expected) in [
        ("let x = foo(1);", 1, 9, 8..11),
        // Two-byte characters before the line and before the column: `foo` starts at byte 25.
        ("let \u{e9} = 1;\nlet y = \u{e9} + foo;", 2, 13, 25..28),
        ("x + ;", 1, 5, 4..5),
        // No position.
        ("let x = 1;", 0, 0, 0..0),
        ("a\nb", 3, 1, 3..3),
        ("let x = 1;", 1, 40, 10..10),
        // A lone carriage return ends a comment and its line, here after a two-byte character.
        ("// \u{e9}\rlet x = foo(1);", 2, 9, 14..17),
        // A carriage return and line feed are one line break.
        ("// c\r\nlet x = foo(1);", 2, 9, 14..17),
        // In code a lone carriage return is a character of its line, and in a string too, where
        // two slashes start no comment.
        ("let a = 1;\rlet x = foo(1);", 1, 20, 19..22),
        ("let s = \"// c\rd\"; foo", 1, 19, 18..21),
        // A line ends before its carriage return and line feed, and before the carriage return
        // that ends its comment.
        ("let x = 1;\r\nfoo", 1, 40, 10..10),
        ("// c\rfoo", 1, 40, 4..4),
    ] {
        assert_eq!(
            error(line, column).span(text),
            expected,
            "{text:?} {line}:{column}"
        );
    }
    // Errors placed by the call check and by the engine, also after a comment that a lone
    // carriage return ends, which ends its line, and after a lone carriage return in code, which
    // does not.
    for text in [
        "plot(\"x\", nope(close));",
        "// c\rplot(\"x\", nope(close));",
        "// c\rplot(\"x\", nope);",
        "let a = 1;\rplot(\"x\", nope);",
    ] {
        let compiled = Script::compile("t", text, &IndicatorFactory::new()).unwrap_err();
        assert_eq!(&text[compiled.span(text)], "nope", "{text:?}: {compiled}");
    }
    // Runtime errors, whose message names the value read on the error's line, after a comment
    // that a lone carriage return ends, also inside a declaration the bars run without.
    for text in [
        "let d = close - open; // c\rplot(\"x\", d[1]);",
        "input n = length(\"N\", 1, 1, 9 // c\r);\nlet d = close - open; plot(\"x\", d[n]);",
    ] {
        let error = compile(text).check(&bars(30, 3)).unwrap_err();
        assert!(
            error.message.contains("series d = ..."),
            "{text:?}: {error}"
        );
        assert_eq!(&text[error.span(text)], "[", "{text:?}: {error}");
    }
}

#[test]
fn defined_calls_compile() {
    let source = r####"
        // smaa(close), it's a "note
        /* smaa(1) /* ` */ smaa(2) ' " */
        display(overlay = true);
        input n = length("smaa(n)", 2, 1, 9);
        input i = int("I", 1, 0, 2);
        input x = float("F", 1.0, 0.0, 2.0);
        input b = bool("B", true);
        input c = choice("C", "a", ["a", "b"]);
        input s = source("S", close);
        input t = text("T", "smaa(1)");
        input of = symbol("Symbol", "");
        input every = interval("Interval", "1D");
        bars h = history(of, every);
        state kept = 0;
        series d = (close - open);
        plot("smaa(x)", later(close));
        plot("y", (close + open) / 2);
        fill("smaa(x)", "y");

        is_na(d); nz(d); nz(d, 1); abs(d); sign(d); sqrt(d); exp(d); ln(d); log10(d); pow(d, 2);
        min(d, 1); max(d, 1); clamp(d, 0, 1); round(d); round(d, 1); floor(d); ceil(d);
        sma(d, 2); ema(d, 2); rma(d, 2); wma(d, 2); sum(d, 2); stdev(d, 2); highest(d, 2);
        lowest(d, 2); change(d); change(d, 1); crossover(d, 0); crossunder(d, 0);
        year(time); month(time); day(time); weekday(time); hour(time); minute(time);
        study("RSI", source = study ("EMA"))[1]; h.close[1];

        fn later(x) { nz (x) }
        fn int.twice() { this * 2 }
        fn scoped() { 1 }
        fn area() { this.w * 2 }
        fn big(x) { x > 1 }
        let z = 3;
        z.twice(); scoped!(); later
            /* the next line */ (z);

        let a = [1, 2];
        a.push(3); a.map(Fn("later")).filter(Fn("big")).len(); a?.sort(); a.index_of(1);
        let m = #{w: 2, plain: Fn("area"), "quoted": Fn("area")};
        m["indexed"] = area;
        m.plain(); m.quoted(); m.indexed(); m.keys(); m.contains("w"); m.remove("w");
        "text".to_upper ().sub_string(1).split("x"); "1".parse_int(); 1.5.to_int(); 'c'.to_upper();
        (0..2).contains(1); type_of(z); print(z); call(Fn("later"), 1); Fn("later").call(1);
        is_def_fn("later", 1); is_def_var("z"); is_shared(z); PI();

        let quotes = ['"', '\'', "say ""smaa(1)"" \"smaa(2)\" \\", "a\
            smaa(3)", #"a" smaa(4) \"#, ##"a"# smaa(5)"##];
        `smaa(6) ${if z > 1 { `in ${later(z)} smaa(7)` } else { #{q: 1}.q }} smaa(8) \${smaa(9)} ``x`;

        while (z < 0) { break (1); }
        do { z += 1; } until (z > 5);
        for (v, k) in (0..2) {}
        if !(z > 9) && z in (0..9) && z !in (3..4) && z != (2) {}
        switch (z) { 1if (z > 1) => 1, _ => 2 }
        try { throw (1); } catch (e) { return (2); }
    "####;
    let script = Script::compile("Test", source, &IndicatorFactory::new());
    assert!(script.is_ok(), "{script:?}");

    // The names of the orders and readings stay free for a script's own variables, inputs and
    // functions, and only a call of an order the script does not define makes it a strategy,
    // which needs no plot.
    for (source, orders) in [
        ("entry(\"L\", \"long\");", true),
        ("let entry = close; plot(\"x\", entry);", false),
        (
            "input price = source(\"Price\", close); plot(\"x\", price);",
            false,
        ),
        (
            "fn entry(a, b) { a + b } plot(\"x\", entry(close, 1.0));",
            false,
        ),
    ] {
        assert_eq!(compile(source).places_orders(), orders, "{source}");
    }
    let fixture = bars(30, 1);
    let own = compile("fn entry(a, b) { a + b } plot(\"x\", entry(close, 1.0));");
    let expected: Vec<_> = fixture.iter().map(|bar| bar.close + 1.0).collect();
    assert!(same(calculated(&own, &fixture).values().line(0), &expected));
}

/// The reference lists what a script compiles with: the studies a script can call, each input and
/// output as written, each helper and series as written, and a host study's text intact in both
/// formats.
#[test]
fn reference_names_compile_as_listed() {
    let host = "Host \"quoted\"";
    let mut factory = IndicatorFactory::new();
    factory.register(host, move || {
        let input = StudyInput::new(
            "smoothing length",
            "Smoothing",
            InputValue::Length(3),
            InputKind::Length(1, 9),
        );
        let bell = StudyInput::new(
            "bell\u{7}",
            "Bell",
            InputValue::Length(2),
            InputKind::Length(1, 9),
        );
        let none = |bars: &[Bar]| vec![IndicatorValue::None; bars.len()];
        let study = CustomIndicator::new(host, none)
            .with_inputs(vec![input, bell], move |bars, _, _, _| none(bars))
            .unwrap()
            .with_description("a *b* _c_ `d` \\ e\nf")
            .with_overlay(false)
            .with_line_names(vec!["Line \"one\"".into()]);
        Box::new(study)
    });
    let reference = Reference::new(&factory);
    let entries = reference.entries();

    let callable = |name: &String| {
        factory.create(name).is_some_and(|mut study| {
            study.calculate(&[]);
            study.line_count() > 0
                && study.calculation().is_none()
                && study.order_flow_inputs().is_empty()
        })
    };
    let mut expected: Vec<_> = factory.list().into_iter().filter(callable).collect();
    expected.sort();
    let studies: Vec<_> = entries
        .iter()
        .filter(|entry| entry.kind == EntryKind::Study)
        .collect();
    let names: Vec<_> = studies.iter().map(|study| study.name.clone()).collect();
    assert_eq!(names, expected);
    for (name, listed) in [
        ("RSI", true),
        ("Advance/Decline Line", true),
        ("Cumulative Volume Index", true),
        ("Volume Delta", true),
        ("Cumulative Volume Delta", true),
        ("Up/Down Volume", true),
        ("Time Price Opportunity", false),
        ("Book Size", false),
    ] {
        assert_eq!(names.iter().any(|listed| listed == name), listed, "{name}");
    }
    for study in &studies {
        let created = factory.create(&study.name).unwrap();
        let items = |kind| study.items.iter().filter(move |item| item.kind == kind);
        let ids: HashSet<_> = items(EntryKind::Input).map(|item| &item.name).collect();
        for input in created.inputs() {
            assert!(ids.contains(&input.id), "{}: {}", study.name, input.id);
        }
        let outputs: Vec<_> = items(EntryKind::Output).collect();
        assert_eq!(outputs.len(), created.line_names().len(), "{}", study.name);
        // Inputs that take no value from a script are listed by id alone.
        let given: Vec<_> = items(EntryKind::Input)
            .map(|item| {
                if item.signature.contains(" = ") {
                    item.signature.clone()
                } else {
                    format!("{} = 0", item.signature)
                }
            })
            .collect();
        let mut source = String::new();
        for chunk in given.chunks(60) {
            source += &format!("let v = study({:?}, {});\n", study.name, chunk.join(", "));
        }
        for output in outputs {
            source += &format!("let v = study({:?}, {});\n", study.name, output.signature);
        }
        source += "plot(\"x\", 1.0);";
        if let Err(error) = Script::compile("Test", &source, &factory) {
            panic!("{source}: {error}");
        }
    }
    // The script's study requests the histories of its compared symbols from the chart.
    let performance = studies.iter().find(|study| study.name == "Performance");
    let summary = &performance.unwrap().summary;
    assert!(!summary.contains("A call gives"), "{summary}");
    let call = compile("plot(\"x\", study(\"Performance\"));").check(&bars(30, 11));
    assert_eq!(call, Ok(()));

    for name in ["Volume Delta", "Cumulative Volume Delta", "Up/Down Volume"] {
        let entry = studies.iter().find(|study| study.name == name).unwrap();
        let lower = entry
            .items
            .iter()
            .find(|item| item.name == "lower_interval")
            .unwrap();
        assert_eq!(lower.signature, "lower_interval = \"1min\"", "{name}");
        assert!(!entry.summary.contains("A call gives"));
        for interval in ["", "1min", "5min"] {
            let source = format!("plot(\"x\", study({name:?}, lower_interval = {interval:?}));");
            assert_eq!(compile(&source).check(&bars(3, 11)), Ok(()));
        }
    }

    let fixture = bars(30, 11);
    for entry in entries
        .iter()
        .filter(|entry| matches!(entry.kind, EntryKind::Helper | EntryKind::Series))
    {
        let value = match entry.signature.split_once('(') {
            None => entry.signature.clone(),
            Some((name, parameters)) => {
                let arguments: Vec<_> = parameters
                    .trim_end_matches(')')
                    .split(", ")
                    .filter(|parameter| !parameter.is_empty())
                    .map(|parameter| match parameter {
                        "x" | "a" => "close",
                        "b" => "open",
                        "t" => "time",
                        "y" => "1.0",
                        "n" => "2",
                        "lo" => "0.0",
                        "hi" => "200.0",
                        "digits" => "1",
                        "id" => "\"o\"",
                        "side" => "\"long\"",
                        "options" => "#{}",
                        "profit" | "loss" | "activation" | "offset" => "1.0",
                        "name" | "message" => "\"m\"",
                        "frequency" => "\"all\"",
                        "condition" => "true",
                        "r" | "g" => "10",
                        "alpha" => "0.5",
                        "plot" => "\"x\"",
                        "bar" | "bar1" | "bar2" => "bar_index",
                        "price" | "price1" | "price2" | "top" | "bottom" => "close",
                        "text" => "\"t\"",
                        "placement" => "\"below\"",
                        "direction" => "\"up\"",
                        other => panic!("{}: no argument for {other}", entry.signature),
                    })
                    .collect();
                format!("{name}({})", arguments.join(", "))
            }
        };
        let script = compile(&format!("let v = {value}; plot(\"x\", 1.0);"));
        assert_eq!(script.check(&fixture), Ok(()), "{value}");
    }

    let markdown = reference.to_markdown();
    assert!(markdown.starts_with("# Script reference\n\n"), "{markdown}");
    for written in [
        "\n### Host \"quoted\"\n\n`study(\"Host \\\"quoted\\\"\")`, Custom. a \\*b\\* \\_c\\_ \\`d\\` \\\\ \
         e f. Drawn in a pane of its own.\n",
        "\n- `\"smoothing length\" = 3`: Smoothing: an int from 1 to 9.\n",
    ] {
        assert!(markdown.contains(written), "{written}");
    }
    let json = reference.to_json();
    let json = ::rhai::Engine::new_raw().parse_json(&json, true).unwrap();
    assert_eq!(json["format"].as_int(), Ok(1));
    let listed = json["entries"].clone().into_array().unwrap();
    assert_eq!(listed.len(), entries.len());
    let field = |entry: &::rhai::Dynamic, key: &str| {
        let entry = entry.clone().cast::<::rhai::Map>();
        entry[key].clone()
    };
    let text = |value: ::rhai::Dynamic| value.into_string().unwrap();
    for name in [
        "let", "const", "if", "else", "switch", "do", "while", "until", "loop", "for", "in",
        "continue", "break", "return", "throw", "try", "catch", "fn", "private", "true", "false",
        "this", "global",
    ] {
        let entry = entries.iter().find(|entry| entry.name == name).unwrap();
        assert_eq!(entry.kind, EntryKind::Keyword, "{name}");
        assert_eq!(entry.group, "Language");
        assert_eq!(entry.signature, name);
        assert!(!entry.summary.is_empty());
        assert!(markdown.contains(&format!("- `{name}`:")), "{name}");
        let entry = listed
            .iter()
            .find(|entry| text(field(entry, "name")) == name)
            .unwrap();
        assert_eq!(text(field(entry, "kind")), "keyword");
    }
    assert!(markdown.contains("\n## Keywords\n"));
    for (call, options, source) in [
        (
            "plot",
            &[
                ("color", "color = COLOR"),
                ("style", "style = STYLE"),
                ("offset", "offset = INT"),
            ][..],
            "plot(\"x\", close, color = \"#112233\", style = \"line\", offset = 0);",
        ),
        (
            "fill",
            &[("color", "color = COLOR"), ("inverted", "inverted = COLOR")],
            "plot(\"x\", close); fill(\"x\", 0.0, color = \"#112233\", inverted = \"#445566\");",
        ),
        (
            "display",
            &[
                ("overlay", "overlay = BOOL"),
                ("format", "format = FORMAT"),
                ("scale", "scale = SCALE"),
            ],
            "display(overlay = true, format = \"price\", scale = \"main\"); plot(\"x\", close);",
        ),
    ] {
        let entry = entries.iter().find(|entry| entry.name == call).unwrap();
        assert_eq!(entry.items.len(), options.len(), "{call}");
        let json = listed
            .iter()
            .find(|entry| text(field(entry, "name")) == call)
            .unwrap();
        let json = field(json, "items").into_array().unwrap();
        assert_eq!(json.len(), options.len());
        for ((name, signature), (item, json)) in options.iter().zip(entry.items.iter().zip(&json)) {
            assert_eq!(
                (item.name.as_str(), item.signature.as_str()),
                (*name, *signature)
            );
            assert_eq!(item.kind, EntryKind::Argument);
            assert_eq!(item.group, call);
            assert!(!item.summary.is_empty());
            assert!(
                markdown.contains(&format!("- `{signature}`:")),
                "{call}: {signature}"
            );
            assert_eq!(text(field(json, "name")), *name);
            assert_eq!(text(field(json, "kind")), "argument");
            assert_eq!(text(field(json, "signature")), *signature);
        }
        assert_eq!(compile(source).check(&fixture), Ok(()), "{source}");
    }
    let host = listed
        .iter()
        .find(|entry| text(field(entry, "name")) == host)
        .unwrap();
    assert_eq!(text(field(host, "kind")), "study");
    assert_eq!(
        text(field(host, "summary")),
        "a *b* _c_ `d` \\ e\nf. Drawn in a pane of its own."
    );
    let items = field(host, "items").into_array().unwrap();
    assert_eq!(text(field(&items[0], "name")), "smoothing length");
    assert_eq!(
        text(field(&items[0], "signature")),
        "\"smoothing length\" = 3"
    );
    assert_eq!(text(field(&items[1], "signature")), "\"bell\\u0007\" = 2");
    let output = items.last().unwrap();
    assert_eq!(
        (text(field(output, "kind")), text(field(output, "name"))),
        ("output".to_owned(), "Line \"one\"".to_owned())
    );
}

/// Completion offers what may stand before the cursor: names, the input kinds after
/// `input NAME =`, registry names in the string of `study("`, and the input ids and output titles
/// of the innermost study call; nothing in a comment, another string, after a dot or a number.
#[test]
fn completion_follows_the_cursor() {
    let reference = Reference::new(&IndicatorFactory::new());
    // Past the end of every text, so at its end.
    let end = usize::MAX;
    for (text, cursor, expected) in [
        ("plot(close)", 2, &["plot"][..]),
        // Inside the two bytes of the e with an acute accent, so before it.
        ("pl\u{e9}", 3, &["plot"]),
        ("pl", 0, &[]),
        ("plot ", end, &[]),
        ("", 0, &[]),
        ("study(\"RS", end, &["RSI", "RSI Divergence Indicator"]),
        ("study(\"RSI\"", end, &[]),
        ("study(\"RSI\", per", end, &["period"]),
        ("study(\"RSI\", \"per", end, &["period"]),
        ("f(study(\"RSI\"), per", end, &[]),
        (
            "study(\"RSI\", source = study(\"MACD\", fa",
            end,
            &["fast_period"],
        ),
        ("study(\"RSI\", period = sm", end, &["sma"]),
        ("study(\"BB\", output = \"BB L", end, &["BB Lower"]),
        ("ro", end, &["round"]),
        ("input n = le", end, &["length"]),
        ("// sm", end, &[]),
        ("/* x */ pl", end, &["plot"]),
        ("plot(\"sm", end, &[]),
        ("close.cl", end, &[]),
        ("2pl", end, &[]),
    ] {
        let found = reference.complete(text, cursor);
        let names: Vec<_> = found.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, expected, "{text:?} at {cursor}");
    }
    use EntryKind::*;
    for (text, expected) in [
        ("le", &[("let", Keyword)][..]),
        ("fo", &[("for", Keyword)]),
        ("input n = le", &[("length", InputKind)]),
        (
            "input len = length(\"Length\", 14, 1, 500); plot(\"x\", sma(close, le",
            &[("len", LocalInput), ("let", Keyword)],
        ),
        (
            "state persisted = 0; plot(\"x\", pe",
            &[("persisted", State)],
        ),
        (
            "series sr_fast = close; plot(\"x\", sr_",
            &[("sr_fast", Series)],
        ),
        (
            "bars day_data = history(\"\", \"1D\"); plot(\"x\", day_",
            &[("day_data", History)],
        ),
        (
            "let fast = close; plot(\"x\", fa",
            &[("fast", Variable), ("false", Keyword)],
        ),
        ("const fast = 1; fas", &[("fast", Variable)]),
        (
            "fn slope(s, n) { (s - s[n]) / n } plot(\"x\", slo",
            &[("slope", Function)],
        ),
        ("fn f(param) { par", &[("param", Variable)]),
        ("plot(\"x\", close, co", &[("color", Argument)]),
        ("plot(\"x\", close, st", &[("style", Argument)]),
        ("plot(\"x\", close, of", &[("offset", Argument)]),
        ("fill(\"x\", 0.0, co", &[("color", Argument)]),
        ("fill(\"x\", 0.0, in", &[("inverted", Argument)]),
        ("display(ov", &[("overlay", Argument)]),
        ("display(fo", &[("format", Argument)]),
        ("display(sc", &[("scale", Argument)]),
        ("let zz_future = 1; zz_f", &[("zz_future", Variable)]),
        ("// let zz_fake = 1;\nzz_f", &[]),
        ("\"let zz_fake = 1;\"; zz_f", &[]),
        ("##\"let zz_fake = 1;\"##; zz_f", &[]),
        ("/* /* let zz_fake = 1; */ */ zz_f", &[]),
        ("let zz_real = 1; // zz_r", &[]),
        ("let zz_real = 1; /* zz_r", &[]),
        ("let zz_real = 1; \"zz_r", &[]),
        ("let zz_real = 1; ##\"zz_r", &[]),
        ("let zz_real = 1; 'zz_r", &[]),
        ("let zz_real = 1; `zz_r", &[]),
        ("let zz_real = 1; `${zz_r", &[("zz_real", Variable)]),
        (
            "let zz_outer = 1; { let zz_inner = 2; zz_",
            &[("zz_inner", Variable), ("zz_outer", Variable)],
        ),
        (
            "let zz_outer = 1; { let zz_inner = 2; } zz_",
            &[("zz_outer", Variable)],
        ),
        (
            "if true { input zz_input = int(\"N\", 1, 0, 2); } zz_",
            &[("zz_input", LocalInput)],
        ),
        (
            "let zz_outer = 1; state zz_state = 0; fn f(zz_param) { zz_",
            &[("zz_param", Variable)],
        ),
        (
            "let zz_outer = 1; fn f(zz_param) { let zz_body = 2; } zz_",
            &[("zz_outer", Variable)],
        ),
        ("fn zz_rec(s) { zz_", &[("zz_rec", Function)]),
        ("fn zz_bad(a, 2) { zz_", &[]),
        ("fn zz_bad(a zz_b) { zz_", &[]),
        ("let sma = 1; sm", &[("sma", Variable)]),
        (
            "state zz_same = 0; { series zz_same = close; zz_",
            &[("zz_same", Series)],
        ),
        (
            "state zz_same = 0; { let zz_same = 2; zz_",
            &[("zz_same", Variable)],
        ),
        ("let zz_new = zz_n", &[]),
        ("let zz_new = 1; let zz_new = zz_n", &[("zz_new", Variable)]),
        ("let zz_n", &[]),
        (
            "let zz_old = if true { 1 } else { 2 }; zz_",
            &[("zz_old", Variable)],
        ),
        ("let zz_holder = #{zz_fake: 1}; zz_f", &[]),
        ("plot(\"x\", [1, 2][0], co", &[("color", Argument)]),
        ("plot(\"x\", f(1, 2), co", &[("color", Argument)]),
        ("plot(\"x\", #{a: 1, b: 2}, co", &[("color", Argument)]),
        (
            "plot(\"x\", close, color = close + cl",
            &[("close", Series), ("clamp", Helper)],
        ),
        ("plot(\"x\", close, color = \"#112233\", co", &[]),
        (
            "plot(\"x\", close, color = f(color = 1), st",
            &[("style", Argument)],
        ),
        ("display(format = \"price\", sc", &[("scale", Argument)]),
        ("fill(\"x\", 0, of", &[]),
        (
            "let zz_value = 1; study(\"RSI\", period = sma(close, zz_",
            &[("zz_value", Variable)],
        ),
        ("a..le", &[("let", Keyword)]),
        (
            "object.plot(\"x\", close, co",
            &[("const", Keyword), ("continue", Keyword)],
        ),
    ] {
        let found = reference.complete(text, end);
        let names: Vec<_> = found
            .iter()
            .map(|entry| (entry.name.as_str(), entry.kind))
            .collect();
        assert_eq!(names, expected, "{text:?}");
    }
    for (text, cursor) in [
        ("zz_future; let zz_future = 1;", 9),
        ("zz_future; fn zz_future() {}", 9),
        ("study(\"RSI\", period = sma(close, per), per", 35),
    ] {
        assert!(
            reference.complete(text, cursor).is_empty(),
            "{text:?} at {cursor}"
        );
    }
    for text in [
        "plot(\"x\", f(1, co",
        "plot(\"x\", close + co",
        "plot(\"x\", (co",
        "plot(\"x\", [1, co",
        "plot(\"x\", f(], co",
        "plot(\"x\", close, color = co",
        "display(format = #{color: 1, other: 2}, co",
    ] {
        assert!(
            reference
                .complete(text, end)
                .iter()
                .all(|entry| entry.kind != Argument),
            "{text}"
        );
    }
    let deep = format!("let zz_deep = 1; {}zz_d", "(".repeat(2048));
    let found = reference.complete(&deep, end);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].name.as_str(), found[0].kind),
        ("zz_deep", Variable)
    );
    let found = reference.complete("fn slope(s, n) {} slo", end);
    assert_eq!(found[0].signature, "fn slope(s, n)");
    assert!(reference.complete("zz_d", end).is_empty());
    // A host study whose name, input id and output title need escapes in a string: the text
    // typed is read with its escapes, and each suggestion writes the rest of its name escaped.
    let mut factory = IndicatorFactory::new();
    for name in ["Host \"quoted\"", "Host plain"] {
        factory.register(name, move || {
            // `InputKind` here names the entry kind.
            let kind = egui_charts::studies::InputKind::Length(1, 9);
            let length =
                |id: &str| StudyInput::new(id, "Length", InputValue::Length(3), kind.clone());
            let inputs = vec![length("smoothing length"), length("say \"when\"")];
            let none = |bars: &[Bar]| vec![IndicatorValue::None; bars.len()];
            let study = CustomIndicator::new(name, none)
                .with_inputs(inputs, move |bars, _, _, _| none(bars))
                .unwrap()
                .with_line_names(vec!["Line \"one\"".into()]);
            Box::new(study)
        });
    }
    let host = Reference::new(&factory);
    for (text, expected) in [
        ("study(\"Host \\\"qu", &["Host \\\"quoted\\\""][..]),
        ("study(\"Host \\", &["Host \\\"quoted\\\""]),
        ("study(\"\\x48ost \\\"", &["\\x48ost \\\"quoted\\\""]),
        ("study(\"Host \\q", &[]),
        ("study(\"Host \\\"quoted\\\"\", \"sa", &["say \\\"when\\\""]),
        (
            "study(\"Host \\\"quoted\\\"\", output = \"Li",
            &["Line \\\"one\\\""],
        ),
        ("study(\"Host plain\", sm", &[]),
    ] {
        let found = host.complete(text, end);
        let names: Vec<_> = found.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, expected, "{text:?}");
    }
}

/// The classified pieces of a text are its keywords, declarations, built-in names, numbers,
/// strings with their quotes and comments, in order and on character boundaries.
#[test]
fn tokens_cover_the_text_in_order() {
    use TokenClass::*;
    for (text, expected) in [
        (
            "input n = int(\"N\", 14, 1, 50);",
            &[
                ("input", Declaration),
                ("\"N\"", Text),
                ("14", Number),
                ("1", Number),
                ("50", Number),
            ][..],
        ),
        (
            "plot(\"x\", sma(close, 14)); // note",
            &[
                ("plot", Declaration),
                ("\"x\"", Text),
                ("sma", Builtin),
                ("close", Builtin),
                ("14", Number),
                ("// note", Comment),
            ],
        ),
        (
            "if x > 1.5 { let y = na; }",
            &[
                ("if", Keyword),
                ("1.5", Number),
                ("let", Keyword),
                ("na", Builtin),
            ],
        ),
        (
            "bars day = history(\"\", \"1D\"); plot(\"c\", day.close[1]);",
            &[
                ("bars", Declaration),
                ("\"\"", Text),
                ("\"1D\"", Text),
                ("plot", Declaration),
                ("\"c\"", Text),
                ("close", Builtin),
                ("1", Number),
            ],
        ),
        (
            "let e = \"\u{e9}\";",
            &[("let", Keyword), ("\"\u{e9}\"", Text)],
        ),
        // Unterminated, so to the end of the text.
        ("let s = \"open", &[("let", Keyword), ("\"open", Text)]),
        ("/* a\nb", &[("/* a\nb", Comment)]),
        ("", &[]),
    ] {
        let found = tokens(text);
        assert!(
            found
                .windows(2)
                .all(|pair| pair[0].0.end <= pair[1].0.start),
            "{text:?}: {found:?}"
        );
        assert!(
            found
                .iter()
                .all(|(range, _)| text.is_char_boundary(range.start)
                    && text.is_char_boundary(range.end)),
            "{text:?}: {found:?}"
        );
        let found: Vec<_> = found
            .into_iter()
            .map(|(range, class)| (&text[range], class))
            .collect();
        assert_eq!(found, expected, "{text:?}");
    }
}

/// A script as deep as the limits admit: the top level nests calls as deep as it may around a
/// function that calls itself `calls` times, each call nested in its body as deep as a function
/// may, and runs `bottom` in the last call.
fn deepest(calls: usize, bottom: &str) -> String {
    let nest = |depth, inner: &str| {
        (0..depth).fold(inner.to_owned(), |inner, _| format!("max(1, {inner})"))
    };
    format!(
        "fn f(n) {{ if n > 0 {{ {} }} else {{ {bottom} }} }} plot(\"x\", {});",
        nest(11, "f(n - 1)"),
        nest(28, &format!("f({calls})"))
    )
}

/// Done when 4 of #3631 for runtime errors: the bars before an error keep their values, the
/// error names its line, column and bar, and later bars are missing.
#[test]
fn run_errors_keep_the_bars_before_them() {
    let fixture = bars(1001, 3);
    // Needs under 6 MiB of stack in a debug build.
    let deep = deepest(40, "0");
    // Column 0 leaves the column unasserted where the engine, not the script, places it.
    for (source, column, bar, fragment) in [
        (deep.as_str(), 0, 0, "more than 32 deep"),
        // The `[` of the offset, counted by hand.
        (
            "plot(\"x\", if bar_index == 20 { close[-1] } else { close });",
            37,
            20,
            "history offset -1 is negative",
        ),
        // The same past a declaration the bars run without, which keeps its place.
        (
            "state s = 0; plot(\"x\", if bar_index == 20 { close[-1] } else { close });",
            50,
            20,
            "history offset -1 is negative",
        ),
        (
            "fn f(x) { f(x) } plot(\"x\", f(1));",
            0,
            0,
            "more than 32 deep",
        ),
        (
            "let s = \"a\"; for i in 0..20 { s += s; } plot(\"x\", 1.0);",
            0,
            0,
            "string",
        ),
        // The name compiles and its argument types are refused when the call runs.
        (
            "plot(\"x\", sma(\"text\", 5));",
            11,
            0,
            "no function sma takes (string, int)",
        ),
        (
            "let d = close - open; plot(\"x\", d[1]);",
            34,
            0,
            "series d = ...",
        ),
        ("plot(\"x\", \"text\");", 11, 0, "holds numbers; got string"),
        // The standard package's sleep blocks the thread, and this argument panics in it.
        (
            "plot(\"x\", if bar_index == 20 { call(Fn(\"sleep\"), 1e20); close } else { close });",
            0,
            20,
            "no function sleep",
        ),
        // An index adds a key without a size check; the state's declaration holds the map.
        (
            "state m = 0;\nif bar_index == 0 { m = #{}; }\nlet i = bar_index * 1;\n\
             m[\"k\" + i] = 1.0;\nplot(\"x\", close);",
            7,
            1000,
            "Size of object map",
        ),
        // The declaration is found after a quote that opens no string.
        (
            "let c = '\"'; state m = 0; if bar_index == 0 { m = #{}; } let i = bar_index * 1; \
             m[\"k\" + i] = 1.0; plot(\"x\", close);",
            20,
            1000,
            "Size of object map",
        ),
        // The same in one bar: the count of the running values holds a local map to the limit.
        (
            "let m = #{}; let i = 0; loop { m[\"k\" + i] = 1; i += 1; } plot(\"x\", 1.0);",
            0,
            0,
            "Size of object map",
        ),
        // The value at fault of a study call, and otherwise its name.
        (
            "plot(\"x\", if bar_index < 20 { close } else { study(\"RSI\", period = 0) });",
            68,
            20,
            "RSI input period takes an int from 1; got 0",
        ),
        (
            "series d = close - open; \
             plot(\"x\", if bar_index < 20 { close } else { study(\"RSI\", source = d) });",
            93,
            20,
            "cannot read the series d",
        ),
        (
            "plot(\"x\", if bar_index < 20 { close } else { study(\"Trade Rate\") });",
            52,
            20,
            "Trade Rate needs order flow a script cannot supply",
        ),
        (
            "plot(\"x\", if bar_index < 20 { close } else { study(\"Volume Delta\", lower_interval = 5) });",
            85,
            20,
            "Volume Delta input lower_interval takes an interval such as \"1min\" or \"5min\", or \"\" for the one the study picks; got 5",
        ),
        (
            "plot(\"x\", if bar_index < 20 { close } else { \
             study(\"RSI\", source = study(\"EMA\"), calculation_timeframe = \"1D\") });",
            52,
            20,
            "RSI reads other histories, so its input source takes a price",
        ),
        // With an input given the lines are known when the call runs.
        (
            "plot(\"x\", if bar_index < 20 { close } else { study(\"RSI\", period = 5, output = \"K\") });",
            52,
            20,
            "RSI has no output \"K\" with these inputs; it has \"RSI\"",
        ),
        // One study for each of the bars before.
        (
            "let s = study(\"SMA\", period = bar_index + 1); plot(\"x\", close);",
            15,
            64,
            "at most 64 studies",
        ),
        // A condition is true or false; the call's name.
        (
            "plot(\"x\", if bar_index < 20 { close } else { alert(\"Up\", close); close });",
            46,
            20,
            "alert \"Up\" takes true or false; got series",
        ),
        (
            "plot(\"x\", if bar_index < 20 { close } else { raise_alert(close); close });",
            46,
            20,
            "raise_alert takes a string; got series",
        ),
        // A colour expression, which a string written in the call does not start.
        (
            "plot(\"x\", close, color = if bar_index < 20 { \"#FF0000\" } else { \"red\" });",
            26,
            20,
            "the color of plot \"x\" is \"#RRGGBB\", \"#RRGGBBAA\", rgb(r, g, b), \
             rgba(r, g, b, alpha) or na; got \"red\"",
        ),
        (
            "plot(\"x\", close, color = if bar_index < 20 { na } else { 1.0 });",
            26,
            20,
            "got number",
        ),
        // A drawing's bar, text and words; the call's name.
        (
            "plot(\"x\", close); if bar_index == 20 { label(\"x\", bar_index - 21, close, \"t\"); }",
            40,
            20,
            "label bar -1 is before the first bar",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { label(\"x\", bar_index + 0.5, close, \"t\"); }",
            40,
            20,
            "label bar 20.5 is not a whole number",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { label(\"x\", bar_index + 10001, close, \"t\"); }",
            40,
            20,
            "label bar 10021 is more than 10000 bars after the bar calculated",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { label(\"x\", bar_index, close, \"t\", \"left\"); }",
            40,
            20,
            "label placement \"left\" is \"above\", \"below\", \"above_left\" or \"above_right\"",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { label(\"x\", bar_index, close, 5); }",
            40,
            20,
            "label text is a string; got int",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { marker(bar_index, close, \"sideways\"); }",
            40,
            20,
            "marker direction \"sideways\" is \"up\" or \"down\"",
        ),
        // Calls the compile check does not read as drawings: a method, and a call through a
        // function pointer, whose title is checked when it runs.
        (
            "plot(\"x\", close); if bar_index == 20 { \"x\".label(bar_index, close, \"t\"); }",
            0,
            20,
            "label draws only when called as label(...) in a script that defines no function label",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { \"x\".raise_alert(); }",
            0,
            20,
            "raise_alert raises only when called as raise_alert(...) in a script that defines no \
             function raise_alert",
        ),
        (
            "plot(\"x\", close); if bar_index == 20 { call(Fn(\"label\"), \"y\", bar_index, close, \"t\"); } \
             if false { label(\"x\", 0, close, \"t\"); }",
            0,
            20,
            "no plot \"y\" is declared",
        ),
        // A call keeps the bars it runs over, whether the chart supplies the history or not.
        (
            "bars h = history(\"\", \"1D\"); \
             plot(\"x\", sma(if bar_index == 20 { h.close } else { close }, 1));",
            39,
            20,
            "a call reads the same bars on every bar",
        ),
        // The dot, in a script whose history is missing.
        (
            "bars h = history(\"SPY\", \"1D\"); \
             plot(\"x\", if bar_index < 20 { close } else { h.foo });",
            78,
            20,
            "bars have no field foo; expected one of open, high, low, close, volume, hl2, hlc3, \
             ohlc4, time",
        ),
    ] {
        let script = compile(source);
        let error = script.check(&fixture).unwrap_err();
        assert_eq!((error.line, error.bar), (1, Some(bar)), "{source}: {error}");
        if column > 0 {
            assert_eq!(error.column, column, "{source}: {error}");
        }
        assert!(error.message.contains(fragment), "{source}: {error}");
        let study = calculated(&script, &fixture);
        let line = study.values().line(0);
        let closes: Vec<f64> = fixture[..bar].iter().map(|bar| bar.close).collect();
        assert_eq!(line.len(), fixture.len(), "{source}");
        assert!(same(&line[..bar], &closes), "{source}");
        assert!(line[bar..].iter().all(|value| value.is_nan()), "{source}");
        // A layout check builds a study and calculates it on no bars, which keeps the error.
        calculated(&script, &[]);
        assert_eq!(script.last_error(), Some(error), "{source}");
    }
}

#[test]
fn alert_conditions_follow_the_last_call_on_each_bar() {
    let prices = [(100.0, 101.0), (101.0, 102.0), (102.0, 99.0), (99.0, 103.0)];
    let script = compile(
        "alert(\"Up\", close > open);\n\
         if bar_index == 1 { alert(\"Up\", false); }\n\
         if bar_index >= 2 { alert(\"Late\", close > 100.0); }\n\
         plot(\"Close\", close);",
    );
    let conditions = |study: &CustomIndicator, bars: usize| -> Vec<Vec<Option<bool>>> {
        (0..2)
            .map(|condition| {
                (0..bars)
                    .map(|bar| study.alert_condition(condition, bar))
                    .collect()
            })
            .collect()
    };
    let (yes, no) = (Some(true), Some(false));
    let mut study = calculated(&script, &opens_closes(&prices));
    assert_eq!(study.alert_conditions(), ["Up", "Late"]);
    // Bar 1 calls Up with true, then false; Late runs from bar 2, where 99 is not above 100.
    assert_eq!(
        conditions(&study, 4),
        [vec![yes, no, no, yes], vec![None, None, no, yes]]
    );
    assert_eq!(study.alert_condition(2, 0), None);
    assert_eq!(study.alert_condition(0, 4), None);
    // A new bar, then the same bar as it forms further: each as a full calculation gives.
    for (bar, up, late) in [((103.0, 104.0), yes, yes), ((103.0, 102.0), no, yes)] {
        let bars = opens_closes(&[prices.as_slice(), &[bar]].concat());
        study.update(&bars, 4);
        settle(&mut study, &bars);
        let fresh = calculated(&script, &bars);
        assert_eq!(conditions(&study, 5), conditions(&fresh, 5), "{bar:?}");
        let last = (study.alert_condition(0, 4), study.alert_condition(1, 4));
        assert_eq!(last, (up, late), "{bar:?}");
    }
    // `alert` stays free as a name, and a script's own function is called.
    for (source, plot) in [
        (
            "let alert = close > open; plot(\"x\", if alert { 1.0 } else { 0.0 });",
            [1.0, 1.0, 0.0, 1.0],
        ),
        (
            "fn alert(m, c) { 7.0 } plot(\"x\", alert(\"m\", true));",
            [7.0; 4],
        ),
        (
            "input alert = bool(\"Alert\", true); let m = #{ alert: 2.0 }; plot(\"x\", m.alert);",
            [2.0; 4],
        ),
    ] {
        let study = calculated(&compile(source), &opens_closes(&prices));
        assert!(study.alert_conditions().is_empty(), "{source}");
        assert_eq!(study.values().line(0), plot, "{source}");
    }
}

/// Item 2 of "Remaining items for alerts declared in scripts" on #3631: the calls of `raise_alert`
/// raise one condition after the declared ones, which holds on the bars that call it and carries
/// the texts of a bar's calls, built from its values, one per line. A forming bar carries those of
/// its latest run, and a bar that fails carries none.
#[test]
fn raised_alerts_carry_the_messages_of_their_bar() {
    let prices = [(100.0, 101.0), (101.0, 100.5), (100.5, 102.5)];
    let script = compile(
        "if close > open { raise_alert(\"Up to \" + close); }\n\
         if bar_index == 2 { raise_alert(\"Before \" + close[1]); }\n\
         alert(\"Up\", close > open, \"{{ticker}} rose to {{close}}\");\n\
         plot(\"Close\", close);",
    );
    let messages = |study: &CustomIndicator, condition: usize| -> Vec<Option<String>> {
        (0..3)
            .map(|bar| study.alert_message(condition, bar).map(str::to_owned))
            .collect()
    };
    let some = |text: &str| Some(text.to_owned());
    let mut study = calculated(&script, &opens_closes(&prices));
    assert_eq!(study.alert_conditions(), ["Up", "Any raise_alert call"]);
    assert_eq!(
        study.alert_condition_message(0).as_deref(),
        Some("{{ticker}} rose to {{close}}")
    );
    assert_eq!(study.alert_condition_message(1), None);
    // An alert on the raised condition starts at its calls' frequency, once per bar by default.
    use egui_charts::model::AlertFrequency;
    assert_eq!(study.alert_condition_frequency(0), None);
    assert_eq!(
        study.alert_condition_frequency(1),
        Some(AlertFrequency::OncePerBar)
    );
    for (frequency, expected) in [
        ("all", AlertFrequency::EveryTime),
        ("once_per_bar", AlertFrequency::OncePerBar),
        ("once_per_bar_close", AlertFrequency::OncePerBarClose),
    ] {
        let source = format!("raise_alert(\"x\", \"{frequency}\");\nplot(\"x\", close);");
        let raised = compile(&source).study();
        assert_eq!(
            raised.alert_condition_frequency(0),
            Some(expected),
            "{frequency}"
        );
    }
    // Closes 101 above 100, 100.5 below 101, and 102.5 above 100.5 after a close of 100.5.
    assert_eq!(
        messages(&study, 1),
        [some("Up to 101.0"), None, some("Up to 102.5\nBefore 100.5")]
    );
    let raised: Vec<_> = (0..3).map(|bar| study.alert_condition(1, bar)).collect();
    assert_eq!(raised, [Some(true), None, Some(true)]);
    assert_eq!(messages(&study, 0), [None, None, None]);
    assert_eq!(study.alert_message(2, 0), None);
    assert_eq!(study.alert_message(1, 3), None);
    // The forming bar turns down.
    let bars = opens_closes(&[(100.0, 101.0), (101.0, 100.5), (100.5, 100.0)]);
    study.update(&bars, 2);
    settle(&mut study, &bars);
    assert_eq!(
        messages(&study, 1),
        [some("Up to 101.0"), None, some("Before 100.5")]
    );
    let failing = compile(
        "raise_alert(\"Bar \" + bar_index);\n\
         if bar_index == 1 { throw \"stop\"; }\n\
         plot(\"x\", close);",
    );
    let study = calculated(&failing, &opens_closes(&prices));
    assert_eq!(study.alert_conditions(), ["Any raise_alert call"]);
    assert_eq!(messages(&study, 0), [some("Bar 0.0"), None, None]);
}

/// Item 1 of "Remaining items for alerts declared in scripts" on #3631: a call gives its
/// condition a default message apart from its name, in double quotes or as a raw string, and a
/// message on a later call of a name changes no condition's number.
#[test]
fn alert_messages_stay_apart_from_condition_names() {
    let script = compile(
        r##"alert("Up", close > open);
alert("Wide", max(close, open) > 100.0, #"{"text": "{{close}}"}"#);
if bar_index == 1 { alert("Up", false, "{{ticker}} rose to {{close}}"); }
plot("Close", close);"##,
    );
    let study = calculated(&script, &opens_closes(&[(100.0, 101.0), (101.0, 102.0)]));
    assert_eq!(study.alert_conditions(), ["Up", "Wide"]);
    let message = |condition| study.alert_condition_message(condition);
    assert_eq!(message(0).as_deref(), Some("{{ticker}} rose to {{close}}"));
    assert_eq!(message(1).as_deref(), Some(r#"{"text": "{{close}}"}"#));
    assert_eq!(message(2), None);
    // Bar 1 calls Up with true, then false; the larger of 101 and 100, then of 102 and 101, is
    // above 100.
    let holds = |condition| [0, 1].map(|bar| study.alert_condition(condition, bar));
    assert_eq!(holds(0), [Some(true), Some(false)]);
    assert_eq!(holds(1), [Some(true), Some(true)]);
    let study = compile("alert(\"Up\", close > open);\nplot(\"Close\", close);").study();
    assert_eq!(study.alert_condition_message(0), None);
}

/// Items 1 and 2 of "Per-bar colours in scripts" on #3631: a plot's colour follows an expression
/// on each bar, the plot's own colour standing where it gives na, and the bar and background
/// colour styles paint nothing there.
#[test]
fn colours_follow_their_expressions_on_each_bar() {
    let prices = [(100.0, 101.0), (101.0, 102.0), (102.0, 99.0), (99.0, 103.0)];
    let script = compile(
        "display(overlay = true);\n\
         input up = color(\"Up\", \"#26A69A\");\n\
         plot(\"Close\", close, color = if close > open { up } else if bar_index == 2 { rgb(300, -5, 12.6) } else { na });\n\
         plot(\"Bars\", close, style = \"bar_color\", color = if close > open { \"#2962FF80\" } else { na });\n\
         plot(\"Shade\", 1.0, style = \"background_color\", color = rgba(255, 0, 0, 0.5));\n\
         plot(\"Fixed\", open, color = \"#FF9800\");",
    );
    let colors = |study: &CustomIndicator, line: usize| -> Vec<Option<Color32>> {
        let bars = study.values().len();
        (0..bars).map(|bar| study.plot_color(line, bar)).collect()
    };
    let up = Some(Color32::from_rgb(0x26, 0xA6, 0x9A));
    // Bar 2 falls: 300 is held to 255, -5 to 0, and 12.6 rounds to 13.
    let held = Some(Color32::from_rgb(255, 0, 13));
    let blue = Some(Color32::from_rgba_unmultiplied(0x29, 0x62, 0xFF, 0x80));
    let bars = opens_closes(&prices);
    let mut study = calculated(&script, &bars);
    assert_eq!(colors(&study, 0), [up, up, held, up]);
    assert_eq!(colors(&study, 1), [blue, blue, None, blue]);
    assert!(same(
        study.values().line(1),
        &[101.0, 102.0, f64::NAN, 103.0]
    ));
    // Half of 255 rounds to 128.
    let shade = Some(Color32::from_rgba_unmultiplied(255, 0, 0, 128));
    assert_eq!(colors(&study, 2), [shade; 4]);
    assert_eq!(study.values().line(2), [1.0; 4]);
    assert_eq!(colors(&study, 3), [None; 4]);
    assert_eq!(
        study.plot_style(3).color,
        Color32::from_rgb(0xFF, 0x98, 0x00)
    );
    assert_eq!(study.plot_style(1).plot_type, PlotType::BarColor);
    assert_eq!(study.plot_style(2).plot_type, PlotType::BackgroundColor);

    let mine = Some(Color32::from_rgb(1, 2, 3));
    (study.set_input("up", InputValue::Color(Color32::from_rgb(1, 2, 3)))).unwrap();
    study.update(&bars, 0);
    settle(&mut study, &bars);
    assert_eq!(colors(&study, 0), [mine, mine, held, mine]);
    // A falling bar after them has no colour, and no bar colour value.
    let bars = opens_closes(&[prices.as_slice(), &[(103.0, 102.0)]].concat());
    study.update(&bars, 4);
    settle(&mut study, &bars);
    assert_eq!(colors(&study, 0), [mine, mine, held, mine, None]);
    assert_eq!(colors(&study, 1), [blue, blue, None, blue, None]);
    assert!(study.values().line(1)[4].is_nan());
}

/// Item 3 of "Per-bar colours in scripts" on #3631: on a chart, a live tick repaints only the
/// newest bar of a plot, of the background and of the price bars, and the study ends as a full
/// calculation does; on a bar without a colour, the bar and background colour styles paint
/// nothing and a plot paints its own colour.
#[test]
fn chart_ticks_recolour_only_the_newest_bar() {
    use egui::{Context, Pos2, RawInput, Rect, Shape, Vec2};
    use egui_charts::{Chart, model::BarData, widget::SeriesId};

    let script = compile(
        "display(overlay = true);\n\
         plot(\"Columns\", close, style = \"columns\", color = if close > open { \"#00C853\" } else { na });\n\
         plot(\"Bars\", close, style = \"bar_color\", color = if close > open { \"#AA00FF\" } else { na });\n\
         plot(\"Shade\", close, style = \"background_color\", color = if close < open { \"#FF6D0040\" } else { na });",
    );
    let green = Color32::from_rgb(0x00, 0xC8, 0x53);
    // A column without a colour keeps the plot's own colour, blue for a script plot.
    let blue = Color32::from_rgb(0x29, 0x62, 0xFF);
    let purple = Color32::from_rgb(0xAA, 0x00, 0xFF);
    let orange = Color32::from_rgba_unmultiplied(0xFF, 0x6D, 0x00, 0x40);
    let sorted = |mut fills: Vec<Color32>| {
        fills.sort_by_key(|color| color.to_array());
        fills
    };
    // A rising bar paints its column and its body, a falling one its column and the background
    // behind it, and a flat one its column alone.
    let rising = sorted(vec![green, purple]);
    let falling = sorted(vec![blue, orange]);
    let flat = vec![blue];

    let ctx = Context::default();
    let mut time = 0.0;
    // The fills of the rectangles painted on each bar once the study has settled.
    let mut painted = |chart: &mut Chart| -> Vec<Vec<Color32>> {
        let mut shapes = Vec::new();
        for _ in 0..10_000 {
            time += 1.0 / 60.0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                chart.show(ui);
            });
            shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            let (_, study) = chart.indicators().next().unwrap();
            if !matches!(study.calculation(), Some(Calculation::Running(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let (_, study) = chart.indicators().next().unwrap();
        assert!(!matches!(
            study.calculation(),
            Some(Calculation::Running(_))
        ));
        let mapping = chart.get_chart_mapping();
        (0..chart.bars(SeriesId::MAIN).len())
            .map(|bar| {
                let x = mapping.idx_to_x(bar);
                sorted(
                    (shapes.iter())
                        .filter_map(|clipped| match &clipped.shape {
                            Shape::Rect(rect)
                                if [green, blue, purple, orange].contains(&rect.fill)
                                    && (rect.rect.center().x - x).abs() < 0.5 =>
                            {
                                Some(rect.fill)
                            }
                            _ => None,
                        })
                        .collect(),
                )
            })
            .collect()
    };
    let same_as_fresh = |chart: &Chart, step: &str| {
        let bars = chart.bars(SeriesId::MAIN);
        let fresh = calculated(&script, bars);
        let (_, study) = chart.indicators().next().unwrap();
        for line in 0..3 {
            assert!(
                same(study.values().line(line), fresh.values().line(line)),
                "{step}: plot {line}"
            );
            for bar in 0..bars.len() {
                assert_eq!(
                    study.plot_color(line, bar),
                    fresh.plot_color(line, bar),
                    "{step}: plot {line}, bar {bar}"
                );
            }
        }
    };

    let prices = [(100.0, 101.0), (101.0, 102.0), (102.0, 99.0), (99.0, 103.0)];
    let mut chart = Chart::new(BarData::from_bars(opens_closes(&prices)));
    chart.add_indicator(Box::new(script.study()));
    let mut expected = vec![
        rising.clone(),
        rising.clone(),
        falling.clone(),
        rising.clone(),
    ];
    assert_eq!(painted(&mut chart), expected);
    // The newest bar falls, a rising bar is appended, and that one falls, then closes flat.
    for (step, at, (open, close), colours) in [
        ("newest bar falls", 3, (99.0, 98.0), &falling),
        ("bar appended", 4, (98.0, 100.0), &rising),
        ("appended bar falls", 4, (98.0, 97.0), &falling),
        ("appended bar flat", 4, (98.0, 98.0), &flat),
    ] {
        let mut bar = opens_closes(&[(open, close)]).remove(0);
        bar.time += chrono::Duration::minutes(at as i64);
        chart.update(SeriesId::MAIN, bar);
        expected.truncate(at);
        expected.push(colours.clone());
        assert_eq!(painted(&mut chart), expected, "{step}");
        same_as_fresh(&chart, step);
    }
}

/// Labels, lines, bands and markers follow the calls that make them, on the bars they name: the
/// labels in order of their bar, and the drawings of a forming bar made again with each change.
#[test]
fn drawings_follow_their_calls() {
    let prices = [(100.0, 101.0), (101.0, 102.0), (102.0, 99.0), (99.0, 103.0)];
    let script = compile(
        "plot(\"Marks\", na, color = \"#FF6D00\");\n\
         plot(\"Close\", close);\n\
         if close < open { label(\"Marks\", bar_index - 1, high[1], \"Top\"); }\n\
         if bar_index == 3 {\n\
             label(\"Close\", bar_index, low, \"Low\", \"below\");\n\
             label(\"Marks\", 0, open[3], \"First \" + rgb(255, 0, 13));\n\
             segment(\"Marks\", 0, low[3], bar_index, high);\n\
             zone(\"Marks\", bar_index, 1, low[2], high[1]);\n\
             marker(bar_index, low, \"up\");\n\
         }\n\
         marker(bar_index, na, \"down\");\n\
         label(\"Marks\", na, close, \"none\");",
    );
    let label = |bar, price, text: &str, placement, plot| StudyLabel {
        bar,
        price,
        text: text.into(),
        placement,
        plot,
    };
    // Bar 2 falls from 102 to 99 and labels bar 1 at its high; bar 3 labels its low and bar 0's
    // open, which comes first, made last, with a colour written as text.
    let first = label(0, 100.0, "First #FF000DFF", LabelPlacement::Above, 0);
    let top = label(1, 102.0, "Top", LabelPlacement::Above, 0);
    let low = label(3, 99.0, "Low", LabelPlacement::Below, 1);
    let markers = |study: &CustomIndicator| -> Vec<(usize, f64, CrossDirection)> {
        let markers = study.markers().iter();
        markers
            .map(|marker| (marker.bar, marker.value, marker.direction))
            .collect()
    };
    let mut study = calculated(&script, &opens_closes(&prices));
    let made = vec![first, top, low];
    assert_eq!(study.labels(), made);
    // From bar 0's low to bar 3's high.
    let segment = StudySegment {
        start_bar: 0,
        start_price: 100.0,
        end_bar: 3,
        end_price: 103.0,
        plot: 0,
    };
    assert_eq!(study.price_segments(), [segment]);
    // Bars 3 and 1 in order, between bar 1's low and bar 2's high.
    let zone = StudyZone {
        bars: 1..4,
        top: 102.0,
        bottom: 101.0,
        plot: 0,
    };
    assert_eq!(study.zones(), std::slice::from_ref(&zone));
    assert_eq!(markers(&study), [(3, 99.0, CrossDirection::Up)]);
    // A new bar, then the same bar as it forms further: falling, it labels bar 3 at its high,
    // after the label bar 3 made itself, and rising again it takes that label back.
    let later = [
        made.clone(),
        vec![label(3, 103.0, "Top", LabelPlacement::Above, 0)],
    ]
    .concat();
    for (bar, labels) in [
        ((103.0, 104.0), &made),
        ((103.0, 102.0), &later),
        ((103.0, 104.0), &made),
    ] {
        let bars = opens_closes(&[prices.as_slice(), &[bar]].concat());
        study.update(&bars, 4);
        settle(&mut study, &bars);
        assert_eq!(study.labels(), *labels, "{bar:?}");
        assert_eq!(study.price_segments(), [segment], "{bar:?}");
        assert_eq!(study.zones(), std::slice::from_ref(&zone), "{bar:?}");
        assert_eq!(markers(&study), [(3, 99.0, CrossDirection::Up)], "{bar:?}");
    }
}

/// A script that draws says so before it runs, so the chart offers no input that would leave its
/// drawings behind: no Offset with any drawing, and no Symbol, Interval or Wait for interval close
/// with labels or lines. A name that no call of a helper uses draws nothing.
#[test]
fn drawing_scripts_answer_the_chart_contracts() {
    let bars = opens_closes(&[(100.0, 101.0), (101.0, 99.0)]);
    for (source, only_plots, other_bars) in [
        ("plot(\"x\", close);", true, true),
        // Colours move with their plot.
        (
            "display(overlay = true);\n\
             plot(\"b\", close, style = \"bar_color\", color = if close > open { \"#2962FF\" } else { na });",
            true,
            true,
        ),
        (
            "plot(\"x\", close);\nzone(\"x\", bar_index, bar_index, high, low);",
            false,
            true,
        ),
        (
            "plot(\"x\", close);\nmarker(bar_index, low, \"up\");",
            false,
            true,
        ),
        (
            "plot(\"x\", close);\nlabel(\"x\", bar_index, high, \"t\");",
            false,
            false,
        ),
        (
            "plot(\"x\", close);\nsegment(\"x\", 0, close, bar_index, close);",
            false,
            false,
        ),
        // The names stay free, and a script's own function is called.
        ("let label = close; plot(\"x\", label);", true, true),
        ("fn zone(a) { a * 2.0 } plot(\"x\", zone(1.0));", true, true),
        (
            "input marker = bool(\"M\", true); let m = #{ segment: 3.0 }; plot(\"x\", m.segment);",
            true,
            true,
        ),
        ("fn label(a) { a } plot(\"x\", label(close));", true, true),
    ] {
        let script = compile(source);
        assert_eq!(script.check(&bars), Ok(()), "{source}");
        let study = ConfiguredStudy::new(Box::new(script.study()));
        let answers = (study.draws_only_plots(), study.draws_on_other_bars());
        assert_eq!(answers, (only_plots, other_bars), "{source}");
        let ids: Vec<_> = study.inputs().into_iter().map(|input| input.id).collect();
        let offered = |id: &str| ids.iter().any(|offered| offered == id);
        assert_eq!(offered("plot_offset"), only_plots, "{source}");
        for id in [
            "calculation_symbol",
            "calculation_timeframe",
            "wait_for_close",
        ] {
            assert_eq!(offered(id), other_bars, "{source}: {id}");
        }
    }
}

fn limited(source: &str, limits: Limits) -> Script {
    compile(source).with_limits(limits)
}

fn stopped(calculation: Option<Calculation>) -> String {
    match calculation {
        Some(Calculation::Stopped(message)) => message,
        other => panic!("expected a stop, got {other:?}"),
    }
}

/// The one-bar limit stops the newest bar and reports its line and bar, for work in the bar
/// and in the callbacks of array functions, a stop the script catches included.
#[test]
fn one_bar_limit_stops_the_newest_bar_at_its_line() {
    let fixture = bars(50, 4);
    for (source, line) in [
        (
            "plot(\"x\", close);\nif bar_index == 49 { let i = 0; loop { i += 1; } }",
            2,
        ),
        // 4 million callbacks, each counted by Rhai from a copy of the count that it drops.
        (
            "plot(\"x\", close);\nfn never(y) { false } \
             fn inner(x) { let b = []; b.pad(2000, 0); b.filter(Fn(\"never\")).len() > 0 } \
             if bar_index == 49 { let a = []; a.pad(2000, 0); a.filter(Fn(\"inner\")); }",
            2,
        ),
        // A stop in a callback reaches the script as a catchable error and leaves no position.
        (
            "plot(\"x\", close);\nfn spin(x) { loop {} } \
             if bar_index == 49 { try { [1].map(Fn(\"spin\")); } catch {} }",
            0,
        ),
    ] {
        let script = limited(
            source,
            Limits {
                bar: Duration::from_millis(50),
                ..Limits::default()
            },
        );
        let mut study = script.study();
        study.calculate(&fixture[..49]);
        assert!(
            matches!(
                settle(&mut study, &fixture[..49]),
                Some(Calculation::Done(_))
            ),
            "{source}"
        );
        study.update(&fixture, 49);
        let message = stopped(settle(&mut study, &fixture));
        assert!(message.contains("for one bar"), "{source}: {message}");
        let error = script.last_error().expect("the stop is reported");
        assert_eq!(
            (error.line, error.bar),
            (line, Some(49)),
            "{source}: {error}"
        );
    }
    // A bar of too few operations for a check: the study it calls is checked itself.
    let script = limited(
        "plot(\"x\", close);\nplot(\"y\", study(\"RSI\"));",
        Limits {
            bar: Duration::ZERO,
            ..Limits::default()
        },
    );
    let error = script.check(&fixture[..1]).unwrap_err();
    assert_eq!((error.line, error.bar), (2, Some(0)), "{error}");
    assert!(error.message.contains("for one bar"), "{error}");
}

/// The full-recompute limit stops runs of short bars between bars, and runs of long bars inside
/// one.
#[test]
fn full_recompute_limit_stops_long_runs() {
    let limits = Limits {
        full: Duration::from_millis(10),
        ..Limits::default()
    };
    for (source, n) in [
        ("plot(\"x\", close * 2.0);", 100_000),
        (
            "let s = 0.0; for i in 0..1000 { s += i; } plot(\"x\", s);",
            10_000,
        ),
    ] {
        let script = limited(source, limits);
        let fixture = bars(n, 5);
        let mut study = script.study();
        study.calculate(&fixture);
        let message = stopped(settle(&mut study, &fixture));
        assert!(message.contains("full recompute"), "{source}: {message}");
        let error = script.last_error().expect("the stop is reported");
        assert!(
            error.bar.is_some_and(|bar| bar < n - 1),
            "{source}: {error}"
        );
    }
}

/// The memory cap counts series buffers, helper windows, the lines of studies, the values states
/// keep and the values a bar holds while it runs at every call level, and stops a script whose
/// buffers pass it at the declaration or call holding the most, or at the line running when the
/// bar's own values hold more.
#[test]
fn memory_cap_stops_scripts_whose_buffers_pass_it() {
    let mut source: String = (0..64).map(|i| format!("series s{i} = close;\n")).collect();
    source += "plot(\"x\", s0);";
    let fixture = bars(100_000, 6);
    // 100 windows of 1,000 values, counted when created; fails if a window counts only the
    // values it holds so far.
    let windows = "let s = 0.0;\nfor i in 0..100 { s += sma(close, 1000); }\nplot(\"x\", s);";
    // A state map that gains a key of 9,000 bytes on every bar.
    let kept = "state m = 0;\nif bar_index == 0 { m = #{}; }\nlet k = \"x\"; k.pad(9000, \"y\");\n\
                let i = bar_index * 1;\nm[k + i] = 1;\nplot(\"x\", close);";
    // A state whose arrays keep their room after `clear`, 144 KB more on every bar.
    let room = "state s = 0;\nstate n = 0;\nif n == 0 { s = []; s.pad(1000, []); }\n\
                s[n].pad(9000, 0);\ns[n].clear();\nn += 1;\nplot(\"x\", s.len());";
    // The same in one bar, held by a local array.
    let bar = "let s = []; s.pad(1000, []);\n\
               for j in 0..1000 { s[j].pad(9000, 0); s[j].clear(); }\nplot(\"x\", s.len());";
    // Strings cut short keep their room too, 8 KB each.
    let cut = "let v = [];\n\
               for j in 0..400 { let t = \"x\"; t.pad(8000, \"y\"); t.truncate(24); v.push(t); }\n\
               plot(\"x\", v.len());";
    // 4 MB at each call level, below the limit at each and above it from the third on; a stop
    // inside a function is reported at the call the bar is running.
    let levels = "fn hold(n) {\n\
                  let v = []; v.pad(256, []); for j in 0..256 { v[j].pad(1000, 0); v[j].clear(); }\n\
                  if n > 0 { hold(n - 1) + v.len() } else { v.len() }\n\
                  }\nplot(\"x\", hold(8));";
    // 64 studies of 1,000 values and a copy of each read, 1,024,000 bytes beside the bars.
    let studies = "let s = 0.0;\nfor i in 1..65 { s += study(\"SMA\", period = i); }\n\
                   plot(\"x\", s);";
    // A label of 9,000 bytes on every bar, kept by the study once its bar is done.
    let drawn = "plot(\"x\", close);\nlet t = \"x\"; t.pad(9000, \"y\");\n\
                 label(\"x\", bar_index, close, t);";
    // A map of 100 keys of about 10,000 bytes, which the size limits admit since they do not count
    // keys, and which counts 1,000,790 bytes.
    let map =
        "let k = \"x\"; k.pad(9990, \"y\");\nlet m = #{}; for i in 0..100 { m[k + i] = 1; }\n";
    // Two copies of the map at each call level, counted at the first read of each call; fails if a
    // call is counted only after a clock read.
    let deep = format!(
        "{map}fn down(n, a0, a1) {{ if n > 0 {{ down(n - 1, a0, a1) }} else {{ 0 }} }}\n\
         plot(\"x\", down(30, m, m));"
    );
    // Copies of the map bound after a block released 20 counted variables, each counted at the
    // next read; fails if they wait for a clock read while `spin` runs, or if they are taken for
    // the released variables.
    let released: String = (0..20).map(|i| format!("let a{i} = 0; ")).collect();
    let copies: String = (0..20).map(|i| format!("let b{i} = m; ")).collect();
    let bound = format!(
        "{map}{{ {released}a0 += a19; }}\n{copies}\n\
         fn spin(x) {{ let z = 0; while z < 100000000 {{ z += 1; }} z }}\nplot(\"x\", spin(0));"
    );
    // Calls written `f!()` run in their caller's scope: `hold` holds a state map of 2.5 MB, counted
    // once, under the limit, and `grow` grows it past the limit, counted while it runs, before it
    // empties it; the state's declaration holds the most. Fails at line 7 if a call counts its
    // caller's values again, and with no stop if it does not count those it grows.
    let shared = "state m = 0;\nlet k = \"x\"; k.pad(9990, \"y\");\n\
                  fn hold() { let z = 0; while z < 300 { z += 1; } m.len() }\n\
                  fn grow(x) { for i in 0..1000 { m[x + i] = 1; } let n = m.len(); m = #{}; n }\n\
                  m = #{}; for i in 0..250 { m[k + i] = 1; }\n\
                  let w = 0; while w < 300 { w += 1; }\n\
                  let h = hold!();\nplot(\"x\", h + grow!(k));";
    // The time limits are about 20 times what a row takes in a debug build, so a busy machine
    // stays clear of them and a row whose memory limit stops working fails in seconds.
    for (script, fixture, mib, line, full) in [
        (source.as_str(), &fixture[..], 16, 1, 10),
        (windows, &fixture[..1000], 1, 2, 10),
        (kept, &fixture[..1000], 1, 1, 10),
        (room, &fixture[..300], 64, 1, 10),
        (bar, &fixture[..1], 16, 2, 10),
        (cut, &fixture[..1], 2, 2, 10),
        (levels, &fixture[..1], 8, 5, 10),
        (studies, &fixture[..1000], 1, 2, 10),
        (drawn, &fixture[..1000], 8, 3, 25),
        (deep.as_str(), &fixture[..1], 16, 4, 10),
        (bound.as_str(), &fixture[..1], 16, 4, 10),
        (shared, &fixture[..1], 4, 1, 10),
    ] {
        let mut capped = limited(
            script,
            Limits {
                bar: Duration::from_secs(10),
                full: Duration::from_secs(full),
                memory: mib << 20,
            },
        )
        .study();
        capped.calculate(fixture);
        assert_eq!(
            stopped(settle(&mut capped, fixture)),
            format!("memory limit of {mib} MiB reached at line {line}")
        );
    }
    // Windows and studies over another history count its bars, 1,000 hours here, on a chart of
    // one bar, which reads the last of them; fails if they count the chart's bars. The history's
    // bars hold the most.
    let start = fixture[0].time;
    let mut hours = fixture[..1001].to_vec();
    for (bar, hour) in hours.iter_mut().zip(0..) {
        bar.time = start + chrono::Duration::hours(hour);
    }
    let (history, chart) = hours.split_at(1000);
    let histories = [StudyData {
        request: StudyDataRequest {
            symbol: String::new(),
            timeframe: Some(Timeframe::Hour1),
            metric: None,
        },
        bars: history,
        clock: BarClock::new(Timeframe::Hour1),
        instrument: None,
        timeframe: Timeframe::Hour1,
        chart: Some(StudyChart {
            clock: BarClock::new(Timeframe::Hour1),
            wait_for_close: true,
        }),
    }];
    for script in [
        "bars h = history(\"\", \"1h\");\nlet s = 0.0;\n\
         for i in 0..100 { s += sma(h.close, 1000); }\nplot(\"x\", s);",
        "bars h = history(\"\", \"1h\");\nlet s = 0.0;\n\
         for i in 1..65 { s += study(\"SMA\", period = i, source = h.close); }\nplot(\"x\", s);",
    ] {
        let limits = Limits {
            bar: Duration::from_secs(10),
            full: Duration::from_secs(10),
            memory: 1 << 20,
        };
        let mut capped = limited(script, limits).study();
        capped.update_data(chart, 0, &histories);
        assert_eq!(
            stopped(settle(&mut capped, chart)),
            "memory limit of 1 MiB reached at line 1",
            "{script}"
        );
    }
    // The default memory limit; 64 series on 100,000 bars take one to three minutes in a debug
    // build on a busy machine, past the default limit for a full recompute.
    let mut study = limited(
        &source,
        Limits {
            full: Duration::from_secs(600),
            ..Limits::default()
        },
    )
    .study();
    study.calculate(&fixture);
    assert!(matches!(
        settle(&mut study, &fixture),
        Some(Calculation::Done(_))
    ));
}

/// A stopped run keeps the previous output, and the study runs again on an input change, one made
/// while the run was stopping included, not on a tick.
#[test]
fn stopped_runs_keep_the_previous_output_until_inputs_change() {
    let script = limited(
        "input slow = bool(\"Slow\", false);\nif slow { loop {} }\nplot(\"x\", close - close[1]);",
        Limits {
            bar: Duration::from_millis(50),
            ..Limits::default()
        },
    );
    let mut fixture = bars(200, 7);
    let differences = |bars: &[Bar]| -> Vec<f64> {
        (0..bars.len())
            .map(|at| {
                if at == 0 {
                    f64::NAN
                } else {
                    bars[at].close - bars[at - 1].close
                }
            })
            .collect()
    };
    let mut study = calculated(&script, &fixture);
    assert!(same(study.values().line(0), &differences(&fixture)));
    let before = study.values().line(0).to_vec();

    study.set_input("slow", InputValue::Toggle(true)).unwrap();
    study.update(&fixture, 0);
    stopped(settle(&mut study, &fixture));
    assert!(same(study.values().line(0), &before));

    fixture[199].close += 1.0;
    study.update(&fixture, 199);
    stopped(settle(&mut study, &fixture));
    assert!(same(study.values().line(0), &before));

    study.set_input("slow", InputValue::Toggle(false)).unwrap();
    study.update(&fixture, 0);
    assert!(matches!(
        settle(&mut study, &fixture),
        Some(Calculation::Done(_))
    ));
    assert!(same(study.values().line(0), &differences(&fixture)));

    // A change made while a run that stops is in flight, or as its stop arrives, runs once it
    // stops, as typing a length in the settings dialog passes through values that stop.
    study.set_input("slow", InputValue::Toggle(true)).unwrap();
    study.update(&fixture, 0);
    study.set_input("slow", InputValue::Toggle(false)).unwrap();
    study.update(&fixture, 0);
    assert!(matches!(
        settle(&mut study, &fixture),
        Some(Calculation::Done(_))
    ));
}

/// History reads reach the first loaded bar, with no lookback limit.
#[test]
fn history_reads_reach_the_first_loaded_bar() {
    let fixture = bars(30_000, 8);
    let first = fixture[0].close;
    for (source, expected) in [
        ("plot(\"x\", close[bar_index]);", first),
        (
            "series d = close * 2.0; plot(\"y\", d[bar_index]);",
            first * 2.0,
        ),
        ("plot(\"z\", close[bar_index + 1]);", f64::NAN),
    ] {
        let study = calculated(&compile(source), &fixture);
        assert!(
            same(study.values().line(0), &vec![expected; fixture.len()]),
            "{source}"
        );
    }
}

/// The profile of a full recalculation counts each line's runtime operations, the helper call
/// and the plot here after a comment that a carriage return ends, once a bar, and charges the
/// arithmetic between them to the next one. An update of the last bar and a study of no bars
/// keep it, and the next full recalculation counts afresh.
#[test]
fn profile_counts_the_calls_on_each_line_of_a_full_recalculation() {
    let source = "// c\rlet a = sma(close, 5);\r\nlet b = 1.0 + 2.0;\nplot(\"x\", a);";
    let mut fixture = bars(100, 10);
    let script = compile(source).with_profiling(true);
    let mut study = calculated(&script, &fixture);
    let profile = script
        .profile()
        .expect("a profile of the full recalculation");
    let calls = |profile: &Profile| -> Vec<_> {
        (profile.lines().iter())
            .map(|&(line, calls, _)| (line, calls))
            .collect()
    };
    assert_eq!(calls(&profile), [(2, 100), (4, 100)]);
    // The line of a profile row is the line an error there would point into.
    let word = |line, column| {
        let at = ScriptError {
            message: String::new(),
            line,
            column,
            bar: None,
        };
        &source[at.span(source)]
    };
    assert_eq!((word(2, 9), word(4, 1)), ("sma", "plot"));
    assert!(
        profile
            .lines()
            .iter()
            .all(|&(.., time)| time > Duration::ZERO)
    );

    fixture[99].close += 1.0;
    study.update(&fixture, 99);
    settle(&mut study, &fixture);
    // A layout check builds a study and calculates it on no bars.
    calculated(&script, &[]);
    assert_eq!(script.profile().as_ref(), Some(&profile));
    fixture[0].close += 1.0;
    study.update(&fixture, 0);
    settle(&mut study, &fixture);
    let profile = script
        .profile()
        .expect("a profile of the second recalculation");
    assert_eq!(calls(&profile), [(2, 100), (4, 100)]);

    let unprofiled = compile(source);
    calculated(&unprofiled, &fixture);
    assert_eq!(unprofiled.profile(), None);
}

/// On the web a script runs on the page's thread, whose stack holds the deepest script until the
/// call limit stops it.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test::wasm_bindgen_test]
fn web_deepest_script_stops_at_the_call_limit() {
    let error = compile(&deepest(40, "0")).check(&bars(2, 3)).unwrap_err();
    assert_eq!(error.bar, Some(0), "{error}");
    assert!(error.message.contains("more than 6 deep"), "{error}");
    // A study calculates in the deepest call.
    let calls = crate::rhai::engine::MAX_CALL_LEVELS - 1;
    let checked = compile(&deepest(calls, "study(\"RSI\")[0]")).check(&bars(1, 3));
    assert!(checked.is_ok(), "{checked:?}");
}

/// On the web the stack also holds the deepest value the size limits admit in the deepest call the
/// call limit admits: compared, written, and written to JSON as deep there as a function may nest
/// an expression, which needs the most.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test::wasm_bindgen_test]
fn web_deepest_value_fits_in_the_deepest_call() {
    use crate::rhai::engine::{MAX_ARRAY_SIZE, MAX_CALL_LEVELS, MAX_MAP_SIZE};
    // One entry is left for the map the value is written to JSON in.
    let maps = MAX_MAP_SIZE - 1;
    // `#{}`, then `#{"x": ` and `}` for each map and `[` and `]` for each array.
    let written = 3 + 8 * maps + 2 * MAX_ARRAY_SIZE;
    let json = (0..11).fold("#{y: a}.to_json().len()".to_owned(), |inner, _| {
        format!("max(1, {inner})")
    });
    let bottom = format!(
        "let a = #{{}}; for i in 0..{maps} {{ a = #{{x: a}}; }} \
         for i in 0..{MAX_ARRAY_SIZE} {{ a = [a]; }} let b = a; \
         if a != b || `${{a}}`.len() != {written} {{ throw \"unequal or miswritten\"; }} {json}"
    );
    let checked = compile(&deepest(MAX_CALL_LEVELS - 1, &bottom)).check(&bars(1, 3));
    assert!(checked.is_ok(), "{checked:?}");
}

/// On the web a run proceeds in time slices over several calls instead of freezing the page.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test::wasm_bindgen_test]
fn web_time_slices_finish_over_several_frames() {
    let fixture = bars(100_000, 9);
    let mut study = compile(examples()[0].1).study();
    study.calculate(&fixture);
    let Some(Calculation::Running(mut done)) = study.calculation() else {
        panic!(
            "a long run returns before it ends: {:?}",
            study.calculation()
        );
    };
    assert!(study.values().is_empty());
    loop {
        study.update(&fixture, fixture.len());
        match study.calculation() {
            Some(Calculation::Running(now)) => {
                assert!(now > done, "{now} after {done}");
                done = now;
            }
            Some(Calculation::Done(_)) => break,
            other => panic!("{other:?}"),
        }
    }
    let mut native = RSI::new(14);
    native.calculate(&fixture);
    assert!(same(study.values().line(0), native.values().line(0)));
}

/// The valid bars of the backtester as a series: 1 for a bar of finite prices whose low and high
/// hold its open and close, 0 otherwise.
const VALID: &str = "series valid = if is_na(open) || is_na(high) || is_na(low) || is_na(close)
    || low > min(open, close) || high < max(open, close) { 0.0 } else { 1.0 };\n";

/// "Consecutive Up/Down" with its counts kept in states.
const CONSECUTIVE_STATES: &str = r#"input length = length("Consecutive closes", 3, 1, 1000);
state ups = 0;
state downs = 0;
if close > close[1] { ups += 1; } else { ups = 0; }
if close < close[1] { downs += 1; } else { downs = 0; }
if !after_fill() {
    if ups >= length { entry("Long", "long"); }
    if downs >= length { entry("Short", "short"); }
}"#;

fn backtest() -> egui_charts::strategies::Backtest {
    egui_charts::strategies::Backtest::new("Run", "TEST", Timeframe::Min1, 10_000.0)
}

/// Strategies restated as scripts trade as the library's strategies, and as a native trailing
/// exit, do on the same bars and settings, through reruns after fills and historical tick
/// decisions: the same orders, prices, quantities and input properties.
#[test]
fn script_strategies_match_library_strategies() {
    use egui_charts::model::{OrderSide, OrderType};
    use egui_charts::strategies::{
        BacktestSettings, Slippage, Strategy, StrategyContext, StrategyFactory,
    };
    /// Enters on a rise and protects the side as `exit_trailing` with these distances does.
    struct Trailing(OrderSide, Option<f64>);
    impl Strategy for Trailing {
        fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
            if context.is_after_fill() {
                return;
            }
            if let [.., previous, last] = context.bars()
                && last.close > previous.close
                && context.position() == 0.0
            {
                context.entry("In", self.0, None, OrderType::Market);
            }
            context.exit_trailing("Trail", self.0, self.1, 1.5, 0.5);
        }
    }
    let mut factory = StrategyFactory::new();
    factory.register("Trailing long", || {
        Box::new(Trailing(OrderSide::Buy, Some(2.0)))
    });
    factory.register("Trailing short", || {
        Box::new(Trailing(OrderSide::Sell, None))
    });
    let trailing = |side: &str, loss: &str| {
        format!(
            "if !after_fill() {{
                if close > close[1] && position() == 0.0 {{ entry(\"In\", \"{side}\"); }}
                exit_trailing(\"Trail\", \"{side}\", 1.5, 0.5{loss});
            }}"
        )
    };
    let (long, short) = (trailing("long", ", 2.0"), trailing("short", ""));
    let consecutive = format!(
        "input length = length(\"Consecutive closes\", 3, 1, 1000);\n{VALID}\
         series up = if close > close[1] {{ 1.0 }} else {{ 0.0 }};
         series down = if close < close[1] {{ 1.0 }} else {{ 0.0 }};
         let whole = sum(valid, length + 1) == length + 1;
         let rising = sum(up, length) == length;
         let falling = sum(down, length) == length;
         if !after_fill() && whole {{
             if rising {{ entry(\"Long\", \"long\"); }}
             if falling {{ entry(\"Short\", \"short\"); }}
         }}"
    );
    let channel = format!(
        "input length = length(\"Channel length\", 20, 1, 1000);\n{VALID}\
         let top = highest(high, length);
         let bottom = lowest(low, length);
         let whole = sum(valid, length) == length;
         if !after_fill() && whole {{
             entry(\"Long\", \"long\", #{{ stop: top }});
             entry(\"Short\", \"short\", #{{ stop: bottom }});
         }}"
    );
    let volatility = r#"input length = length("ATR length", 14, 1, 1000);
        input multiplier = float("ATR multiplier", 2.0, 0.0, 1000000.0);
        let range = if bar_index == 0 { high - low }
            else { max(max(high - low, abs(high - close[1])), abs(low - close[1])) };
        let atr = rma(range, length);
        if !after_fill() && !is_na(atr) {
            let distance = atr * multiplier;
            entry("Long", "long", #{ stop: close + distance });
            entry("Short", "short", #{ stop: close - distance });
        }"#;
    let mut after_fills = BacktestSettings::default();
    after_fills.recalculate_after_fills = true;
    let mut slipping = BacktestSettings::default();
    slipping.price_increment = 0.01;
    slipping.slippage = Slippage::Increments(3);
    let mut on_history = BacktestSettings::default();
    on_history.recalculate_on_history = true;
    let mut rows = vec![
        (
            "Trailing long",
            long.as_str(),
            bars(3000, 7),
            slipping,
            None,
        ),
        (
            "Trailing short",
            short.as_str(),
            bars(3000, 7),
            after_fills.clone(),
            None,
        ),
    ];
    for fixture in [bars(3000, 7), with_gaps(3000, 7)] {
        for settings in [
            BacktestSettings::default(),
            after_fills.clone(),
            on_history.clone(),
        ] {
            let name = "Consecutive Up/Down";
            rows.push((name, consecutive.as_str(), fixture.clone(), settings, None));
        }
    }
    // Reruns after fills restore the state before the bar, so no rise counts twice.
    rows.extend([
        (
            "Consecutive Up/Down",
            CONSECUTIVE_STATES,
            with_gaps(3000, 7),
            after_fills,
            None,
        ),
        (
            "Channel Breakout",
            channel.as_str(),
            bars(3000, 8),
            BacktestSettings::default(),
            None,
        ),
        // Stops twice the average range away rarely fill on this walk; half of it does.
        (
            "Volatility Expansion Close",
            volatility,
            bars(3000, 9),
            BacktestSettings::default(),
            Some(("multiplier", InputValue::Number(0.5))),
        ),
    ]);
    for (name, source, fixture, settings, input) in rows {
        let mut engine = backtest();
        engine.settings = settings;
        let mut native = factory.create(name).unwrap();
        let mut script = compile(source).strategy();
        if let Some((id, value)) = input {
            native.set_input(id, value.clone()).unwrap();
            script.set_input(id, value).unwrap();
        }
        let expected = engine.run(native.as_mut(), &fixture, &[]);
        let report = engine.run(&mut script, &fixture, &[]);
        assert!(
            expected.trades.iter().any(|trade| trade.exit.is_some()),
            "{name}"
        );
        // Debug text, since a missing value in a report differs from itself.
        let (report, expected) = (format!("{report:?}"), format!("{expected:?}"));
        assert!(report == expected, "{name}: {source}\n{report}\n{expected}");
    }
}

/// A script strategy continued bar by bar reports what a fresh run on the same bars reports, its
/// states kept from the decisions that set them, and through a corrected forming bar and back
/// what the library's strategy reports under the same calls.
#[test]
fn script_strategies_continue_as_fresh_runs() {
    use egui_charts::strategies::StrategyFactory;
    // The bars held count only while the position each decision read was open.
    let holding = "state held = 0;
        if position() > 0.0 { held += 1; } else { held = 0; }
        if position() == 0.0 && close > close[1] { entry(\"Long\", \"long\"); }
        if held >= 3 { exit_order(\"Out\"); }";
    let fixture = bars(300, 7);
    let mut continued = backtest();
    let mut script = compile(holding).strategy();
    for n in 200..=300 {
        continued.update(&mut script, &fixture[..n], &[]);
        let fresh = backtest().run(&mut compile(holding).strategy(), &fixture[..n - 1], &[]);
        assert!(fresh.trades.len() > 10);
        // Debug text, since a missing value in a report differs from itself.
        let (continued, fresh) = (
            format!("{:?}", continued.report()),
            format!("{:?}", Some(fresh)),
        );
        assert!(continued == fresh, "{n} bars\n{continued}\n{fresh}");
    }

    let fixture = bars(3000, 7);
    let mut corrected = fixture.clone();
    let last = corrected.last_mut().unwrap();
    last.close = last.open;
    let mut steps: Vec<&[Bar]> = (2000..=3000).map(|n| &fixture[..n]).collect();
    steps.extend([corrected.as_slice(), fixture.as_slice()]);
    let mut native = StrategyFactory::new()
        .create("Consecutive Up/Down")
        .unwrap();
    let mut script = compile(CONSECUTIVE_STATES).strategy();
    let (mut expected, mut run) = (backtest(), backtest());
    for engine in [&mut expected, &mut run] {
        engine.settings.recalculate_on_every_update = true;
    }
    for bars in steps {
        expected.update(native.as_mut(), bars, &[]);
        run.update(&mut script, bars, &[]);
        assert_eq!(run.report(), expected.report(), "{} bars", bars.len());
    }
    assert!(expected.report().unwrap().trades.len() > 10);
}

/// A decision that runs earlier bars again runs each with the readings it was last decided with,
/// so a state that reads them is rebuilt as it was: after a fill on a forming bar decided on
/// before, after a called study revised earlier bars, and for a declared history, which runs the
/// previous bar again.
#[test]
fn bars_run_again_keep_the_readings_they_were_decided_with() {
    let flat_count = "state flat = 0;
        if position() == 0.0 { flat += 1; }
        if after_fill() {
            if position() > 0.0 { exit_order(\"Out\", #{ qty: flat }); }
        } else if bar_index == 2 && position() == 0.0 {
            entry(\"Long\", \"long\", #{ qty: 10 });
        }";
    let minute = |i: i64, close: f64| {
        let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i);
        Bar::new(time, 100.0, close.max(100.0), 100.0, close, 1.0)
    };
    let mut live = backtest();
    live.settings.recalculate_on_every_update = true;
    live.settings.recalculate_after_fills = true;
    let mut strategy = compile(flat_count).strategy();
    // Bars 0 and 1 are decided flat and bar 2 last with the position open, so every exit closes
    // 2. The entry of bar 2 fills at the forming bar's open, 100, and each exit at the next price
    // the forming bar reaches: 100, then 101 and 102 on the next updates.
    let fills: Vec<Vec<_>> = [100.0, 101.0, 102.0]
        .into_iter()
        .map(|close| {
            let bars: Vec<_> = (0..3)
                .map(|i| minute(i, 100.0))
                .chain([minute(3, close)])
                .collect();
            (live.update(&mut strategy, &bars, &[]).iter())
                .map(|fill| (fill.order_id.clone(), fill.quantity, fill.price))
                .collect()
        })
        .collect();
    let out = |price| ("Out".to_owned(), 2.0, price);
    assert_eq!(
        fills,
        [
            vec![("Long".to_owned(), 10.0, 100.0), out(100.0)],
            vec![out(101.0)],
            vec![out(102.0)],
        ]
    );

    // The entry of bar 30 fills at bar 31's open, so bars 0 to 30 are decided flat and the exit
    // of bar 200 closes 31 of the 50, whatever the script declares and never reads.
    let held = "state flat = 0;
        if position() == 0.0 { flat += 1; }
        if bar_index == 30 && position() == 0.0 { entry(\"Long\", \"long\", #{ qty: 50 }); }
        if bar_index == 200 { exit_order(\"Out\", #{ qty: flat }); }";
    let fixture = bars(260, 7);
    for unread in [
        "",
        "let zz = study(\"ZigZag\");\n",
        "bars day = history(\"\", \"1D\");\n",
    ] {
        let report = backtest().run(
            &mut compile(&format!("{unread}{held}")).strategy(),
            &fixture,
            &[],
        );
        let closed: Vec<_> = (report.trades.iter())
            .filter(|trade| trade.exit.is_some())
            .map(|trade| trade.quantity)
            .collect();
        assert_eq!(closed, [31.0], "{unread}");
    }
}

/// Orders and readings reach the backtester as the script calls them, checked by hand on six
/// bars, and the texts of every order form reach its fills; an error or a limit ends the orders
/// and withholds the report with its line and bar.
#[test]
fn script_orders_and_readings_reach_the_backtest() {
    use egui_charts::strategies::Strategy;
    for call in [
        "study(\"Volume Delta\")",
        "study(\"Volume Delta\", aggregation = \"Ticks\")",
        "study(\"Cumulative Volume Delta\")",
        "study(\"Up/Down Volume\")",
    ] {
        let source = format!("if {call} > 0.0 {{ entry(\"Long\", \"long\"); }}");
        assert_eq!(
            compile(&source).strategy().validate_inputs(),
            Err("a strategy script cannot read other histories"),
            "{call}"
        );
    }

    // (open, high, low, close) of six one-minute bars.
    let ladder: Vec<_> = [
        (100.0, 100.0, 100.0, 100.0),
        (100.0, 101.0, 100.0, 101.0),
        (103.0, 105.0, 103.0, 104.0),
        (104.0, 107.0, 104.0, 106.0),
        (106.0, 106.0, 101.0, 101.0),
        (101.0, 101.0, 100.0, 100.0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (open, high, low, close))| {
        let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
        Bar::new(time, open, high, low, close, 0.0)
    })
    .collect();
    let momentum = "if close > close[1] && position() == 0.0 { entry(\"Long\", \"long\", \
                    #{ qty: equity() / 1000.0 }); } else if close < close[1] && position() > 0.0 \
                    { exit_order(\"Close\"); }";
    let stop = "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10, stop: 106.0 }); }";
    let cancelled = format!("{stop}\nif bar_index == 2 {{ cancel(\"Long\"); }}");
    let busy = "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); }\n\
                if bar_index == 3 { let i = 0; loop { i += 1; } }\n\
                if bar_index == 4 { exit_order(\"Close\"); }";
    let bar_limit = Limits {
        bar: Duration::from_millis(50),
        ..Limits::default()
    };
    let no_time = Limits {
        full: Duration::ZERO,
        ..Limits::default()
    };
    // The trades as entry price, quantity and the exit's price and profit, or the line and the
    // end of the error that withholds them.
    type Trades = Vec<(f64, f64, Option<(f64, f64)>)>;
    for (source, limits, expected) in [
        // Bar 1 rises with 10,000 flat: 10 fill at bar 2's open, 103; bar 4 falls, so the exit
        // fills at bar 5's open, 101.
        (
            momentum,
            Limits::default(),
            Ok::<Trades, (usize, &str)>(vec![(103.0, 10.0, Some((101.0, -20.0)))]),
        ),
        // Bar 2's path 103, 103, 105, 104 reaches the take profit 104 on the way up.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); \
             exit_relative(\"Bracket\", \"long\", 1.0, 50.0); }",
            Limits::default(),
            Ok(vec![(103.0, 10.0, Some((104.0, 10.0)))]),
        ),
        // Trailing starts at 104, 1 above the fill: bar 2's 105 trails the stop to 103, bar 3's
        // 107 to 105, which bar 4's path 106, 106, 101 reaches.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); \
             exit_trailing(\"Trail\", \"long\", 1.0, 2.0); }",
            Limits::default(),
            Ok(vec![(103.0, 10.0, Some((105.0, 20.0)))]),
        ),
        // The high 107 never reaches 113, so the fixed stop 1.5 below the fill, 101.5, closes.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); \
             exit_trailing(\"Trail\", \"long\", 10.0, 1.0, 1.5); }",
            Limits::default(),
            Ok(vec![(103.0, 10.0, Some((101.5, -15.0)))]),
        ),
        // A missing distance places nothing, as a missing price does.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); \
             exit_trailing(\"Trail\", \"long\", na, 2.0); }",
            Limits::default(),
            Ok(vec![(103.0, 10.0, None)]),
        ),
        // Bar 2's high 105 misses the stop; bar 3's path 104, 104, 107 crosses it.
        (stop, Limits::default(), Ok(vec![(106.0, 10.0, None)])),
        (&cancelled, Limits::default(), Ok(vec![])),
        // Lows 103, 104 and 101 stay above the limit; bar 5's path 101, 101, 100 reaches it.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10, limit: 100.5 }); }",
            Limits::default(),
            Ok(vec![(100.5, 10.0, None)]),
        ),
        (
            "entry(\"Long\", \"up\");",
            Limits::default(),
            Err((
                1,
                "column 1: side takes \"long\" or \"short\"; got \"up\", on bar 0",
            )),
        ),
        (
            "entry(\"Long\", \"long\", #{ size: 1 });",
            Limits::default(),
            Err((
                1,
                "column 1: entry takes the options qty, limit, stop, comment and alert_message; \
                 got size, on bar 0",
            )),
        ),
        (
            "entry(\"Long\", \"long\", #{ comment: 1 });",
            Limits::default(),
            Err((1, "column 1: comment takes a string; got int, on bar 0")),
        ),
        (
            "exit_relative(\"B\", \"long\", 1.0, 2.0, #{ qty: 1 });",
            Limits::default(),
            Err((
                1,
                "column 1: exit_relative takes the options comment and alert_message; got qty, \
                 on bar 0",
            )),
        ),
        (
            "entry(\"Long\", \"long\", #{ qty: true });",
            Limits::default(),
            Err((1, "column 1: qty takes a number; got bool, on bar 0")),
        ),
        (
            "exit_trailing(\"Trail\", \"long\", -1, 2.0);",
            Limits::default(),
            Err((
                1,
                "column 1: activation takes a distance of 0 or more; got -1, on bar 0",
            )),
        ),
        (
            "exit_trailing(\"Trail\", \"long\", exp(1000.0), 2.0);",
            Limits::default(),
            Err((
                1,
                "column 1: activation takes a distance of 0 or more; got inf, on bar 0",
            )),
        ),
        (
            "exit_trailing(\"Trail\", \"long\", 1.0, 0.0);",
            Limits::default(),
            Err((
                1,
                "column 1: offset takes a distance above 0; got 0, on bar 0",
            )),
        ),
        (
            "exit_trailing(\"Trail\", \"long\", 1.0, 2.0, -1.5);",
            Limits::default(),
            Err((
                1,
                "column 1: loss takes a distance above 0; got -1.5, on bar 0",
            )),
        ),
        // The 1429th call would make 7 * 1429 - 1 = 10002 bytes.
        (
            "entry(\"L\", \"long\");\nfor i in 0..2000 { raise_alert(\"abcdef\"); }",
            Limits::default(),
            Err((
                2,
                "column 20: raise_alert messages of one bar take at most 10000 bytes, on bar 0",
            )),
        ),
        // The backtester supplies no other histories.
        (
            "if study(\"Advance/Decline Ratio\") > 1.0 { entry(\"Long\", \"long\"); }",
            Limits::default(),
            Err((
                1,
                ": Advance/Decline Ratio needs other histories, which a strategy script cannot \
                 read, on bar 0",
            )),
        ),
        // The entry of bar 1 filled before the stop at bar 3, which withholds the report. The
        // column is that of the operation the clock was read at.
        (
            busy,
            bar_limit,
            Err((2, ": time limit of 50 ms for one bar reached, on bar 3")),
        ),
        (
            momentum,
            no_time,
            Err((
                0,
                "time limit of 0 ms for a full recompute reached, on bar 0",
            )),
        ),
    ] {
        let script = compile(source).with_limits(limits);
        assert!(script.places_orders(), "{source}");
        let report = backtest().run(&mut script.strategy(), &ladder, &[]);
        let trades: Trades = (report.trades.iter())
            .map(|trade| {
                let exit = trade.exit.as_ref().map(|exit| (exit.price, exit.profit));
                (trade.entry_price, trade.quantity, exit)
            })
            .collect();
        match expected {
            Ok(expected) => {
                assert_eq!(trades, expected, "{source}");
                assert_eq!(report.unavailable, None, "{source}");
                assert_eq!(script.last_error(), None, "{source}");
            }
            Err((line, end)) => {
                assert_eq!(trades, [], "{source}");
                assert!(report.equity.is_empty(), "{source}");
                let error = script.last_error().expect("the error is reported");
                assert_eq!(report.unavailable, Some(error.to_string()), "{source}");
                assert_eq!(error.line, line, "{source}: {error}");
                assert!(error.to_string().ends_with(end), "{source}: {error}");
            }
        }
    }

    // The fills as order id, comment, alert message, price and minute, in a live run whose bar 5
    // forms; every fill is on bars 2 to 4.
    type Fills = Vec<(String, Option<String>, Option<String>, f64, i64)>;
    let fill = |id: &str, comment: Option<&str>, message: Option<&str>, price: f64, minute: i64| {
        let text = |text: Option<&str>| text.map(str::to_owned);
        (id.to_owned(), text(comment), text(message), price, minute)
    };
    let enter = "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10 }); }\n";
    let long = fill("Long", None, None, 103.0, 2);
    for (source, expected) in [
        // The bracket fills at 104 on bar 2's path 103, 103, 105, 104, as in the table above.
        (
            "if bar_index == 1 { entry(\"Long\", \"long\", #{ qty: 10, comment: \"Buy\", \
             alert_message: \"Bought {{ticker}}\" }); exit_relative(\"Bracket\", \"long\", 1.0, \
             50.0, #{ comment: \"Target\", alert_message: \"Took profit\" }); }"
                .to_owned(),
            vec![
                fill("Long", Some("Buy"), Some("Bought {{ticker}}"), 103.0, 2),
                fill("Bracket", Some("Target"), Some("Took profit"), 104.0, 2),
            ],
        ),
        // A market exit fills at bar 4's open.
        (
            format!(
                "{enter}if bar_index == 3 {{ exit_order(\"Close\", #{{ comment: \"Out\", \
                 alert_message: \"Sold\" }}); }}"
            ),
            vec![
                long.clone(),
                fill("Close", Some("Out"), Some("Sold"), 106.0, 4),
            ],
        ),
        (
            format!(
                "{enter}if bar_index == 1 {{ exit_trailing(\"Trail\", \"long\", 1.0, 2.0, \
                 #{{ comment: \"Trail\" }}); }}"
            ),
            vec![long.clone(), fill("Trail", Some("Trail"), None, 105.0, 4)],
        ),
        (
            format!(
                "{enter}if bar_index == 1 {{ exit_trailing(\"Trail\", \"long\", 10.0, 1.0, 1.5, \
                 #{{ alert_message: \"Stopped\" }}); }}"
            ),
            vec![long, fill("Trail", None, Some("Stopped"), 101.5, 4)],
        ),
    ] {
        let mut strategy = compile(&source).strategy();
        let fills: Fills = (backtest().update(&mut strategy, &ladder, &[]).iter())
            .map(|fill| {
                let minute = (fill.time - ladder[0].time).num_minutes();
                let (comment, message) = (fill.comment.clone(), fill.alert_message.clone());
                (fill.order_id.clone(), comment, message, fill.price, minute)
            })
            .collect();
        assert_eq!(fills, expected, "{source}");
    }

    // With a decision after each fill, the entry fills at bar 2's open, 103, and the decision
    // right after it reruns bar 1 at that price, placing a take profit at 104, which the path to
    // 105 reaches.
    let price_exit = compile(
        "if bar_index == 1 { if after_fill() { exit_order(\"Out\", #{ profit: price() + 1.0 }); \
         } else { entry(\"Long\", \"long\", #{ qty: 10 }); } }",
    );
    let mut engine = backtest();
    engine.settings.recalculate_after_fills = true;
    let report = engine.run(&mut price_exit.strategy(), &ladder, &[]);
    let [trade] = report.trades.as_slice() else {
        panic!("{:?}", report.trades);
    };
    let exit = trade.exit.as_ref().map(|exit| (exit.price, exit.profit));
    assert_eq!((trade.entry_price, exit), (103.0, Some((104.0, 10.0))));

    // In a study the orders are checked and ignored, and the readings are those of a flat
    // account.
    let script = compile("plot(\"Position\", position());\nentry(\"Long\", \"long\");");
    assert!(script.places_orders());
    assert_eq!(script.check(&ladder), Ok(()));
    let study = calculated(&script, &ladder);
    assert_eq!(study.values().line(0), [0.0; 6]);

    // A strategy script needs no plot, and its study then calculates a row without a line for
    // every bar, so that the chart updates it from its last bar.
    let plotless = compile("entry(\"Long\", \"long\");");
    let study = calculated(&plotless, &ladder);
    assert!(matches!(study.calculation(), Some(Calculation::Done(_))));
    assert_eq!(plotless.last_error(), None);
    assert_eq!(
        (study.values().len(), study.values().columns().len()),
        (6, 0)
    );
}

/// A strategy script's alert calls raise strategy alerts in a live run beside its fills: on a bar
/// whose last call of a message gives true, once however many decisions of the bar hold it, for
/// the decided bar alone when a decision runs earlier bars again, and none from the bar of a
/// runtime error on; its raise_alert messages after them, at their frequency.
#[test]
fn script_alert_calls_raise_strategy_alerts_once_per_bar() {
    // (open, close) of six one-minute bars, the high and low at the ends of the body.
    let ladder: Vec<_> = [
        (100.0, 100.0),
        (100.0, 101.0),
        (101.0, 103.0),
        (103.0, 102.0),
        (102.0, 104.0),
        (104.0, 104.0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (open, close))| {
        let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
        Bar::new(time, open, open.max(close), open.min(close), close, 1.0)
    })
    .collect();
    // For n of 2 to 6 three updates: the first n bars, the last forming, the same again, then
    // with the forming close half a point further from its open.
    let updates: Vec<Vec<Bar>> = (2..=ladder.len())
        .flat_map(|n| {
            let mut revised = ladder[..n].to_vec();
            let last = revised.last_mut().unwrap();
            last.close += if last.close >= last.open { 0.5 } else { -0.5 };
            (last.high, last.low) = (last.high.max(last.close), last.low.min(last.close));
            [ladder[..n].to_vec(), ladder[..n].to_vec(), revised]
        })
        .collect();
    // "Holding" is undecided while flat, which alerts as false.
    let holding = "if bar_index == 2 { entry(\"Long\", \"long\", #{ qty: 1 }); }\n\
                   alert(\"Up close\", close > open);\n\
                   if position() > 0.0 { alert(\"Holding\", true); }";
    // The limit is below every low, so nothing fills.
    let waiting = "entry(\"Long\", \"long\", #{ qty: 1, limit: 1.0 });\n\
                   alert(\"Up close\", close > open);";
    let messaged = waiting.replace(
        "alert(\"Up close\", close > open)",
        "alert(\"Rising\", close > open, \"Up close\")",
    );
    // The raised messages alert after the declared conditions of their decision.
    let raised = format!("{messaged}\nraise_alert(\"Close \" + close);");
    let raised_all = format!("{messaged}\nraise_alert(\"Close \" + close, \"all\");");
    let raised_at_close =
        format!("{messaged}\nraise_alert(\"Close \" + close, \"once_per_bar_close\");");
    let failing = "alert(\"Up close\", close > open);\n\
                   if bar_index == 2 { entry(\"Long\", \"up\"); }";
    let dip = "if bar_index == 2 && position() == 0.0 {\n\
                   entry(\"Long\", \"long\", #{ qty: 1, limit: 101.75 });\n\
               }\n\
               alert(\"Holding\", position() > 0.0);";
    const UP: &str = "Up close";
    const HELD: &str = "Holding";
    // Each alert as the update that returns it, numbered from 1, the minute of its bar, its price
    // and its message.
    type Raised = &'static [(usize, i64, f64, &'static str)];
    // Only closed bars decide, at their close. The entry of bar 2 fills at bar 3's open, 103.
    let closed_only: Raised = &[
        (4, 1, 101.0, UP),
        (7, 2, 103.0, UP),
        (10, 3, 102.0, HELD),
        (13, 4, 104.0, UP),
        (13, 4, 104.0, HELD),
    ];
    // Each changed forming bar decides too, at its latest close, and only the first decision of a
    // bar that holds a condition alerts. Bar 5 opens and closes at 104 and turns up at 104.5.
    let each_update: Raised = &[
        (1, 1, 101.0, UP),
        (4, 2, 103.0, UP),
        (10, 4, 104.0, UP),
        (15, 5, 104.5, UP),
    ];
    // The first decision of each bar raises its message, update 3's "Close 101.5" none, as bar 1
    // already alerted at 101.
    let per_bar: Raised = &[
        (1, 0, 100.0, "Close 100.0"),
        (1, 1, 101.0, UP),
        (1, 1, 101.0, "Close 101.0"),
        (4, 2, 103.0, UP),
        (4, 2, 103.0, "Close 103.0"),
        (7, 3, 102.0, "Close 102.0"),
        (10, 4, 104.0, UP),
        (10, 4, 104.0, "Close 104.0"),
        (13, 5, 104.0, "Close 104.0"),
        (15, 5, 104.5, UP),
    ];
    // Every decision raises its message, update 4's "Close 101.0" too, though update 1 sent the
    // same text on bar 1.
    let every_call: Raised = &[
        (1, 0, 100.0, "Close 100.0"),
        (1, 1, 101.0, UP),
        (1, 1, 101.0, "Close 101.0"),
        (3, 1, 101.5, "Close 101.5"),
        (4, 1, 101.0, "Close 101.0"),
        (4, 2, 103.0, UP),
        (4, 2, 103.0, "Close 103.0"),
        (6, 2, 103.5, "Close 103.5"),
        (7, 2, 103.0, "Close 103.0"),
        (7, 3, 102.0, "Close 102.0"),
        (9, 3, 101.5, "Close 101.5"),
        (10, 3, 102.0, "Close 102.0"),
        (10, 4, 104.0, UP),
        (10, 4, 104.0, "Close 104.0"),
        (12, 4, 104.5, "Close 104.5"),
        (13, 4, 104.0, "Close 104.0"),
        (13, 5, 104.0, "Close 104.0"),
        (15, 5, 104.5, UP),
        (15, 5, 104.5, "Close 104.5"),
    ];
    // Only the decision of each closed bar raises its message.
    let closed_bars: Raised = &[
        (1, 0, 100.0, "Close 100.0"),
        (1, 1, 101.0, UP),
        (4, 1, 101.0, "Close 101.0"),
        (4, 2, 103.0, UP),
        (7, 2, 103.0, "Close 103.0"),
        (10, 3, 102.0, "Close 102.0"),
        (10, 4, 104.0, UP),
        (13, 4, 104.0, "Close 104.0"),
        (15, 5, 104.5, UP),
    ];
    // Bar 2's decision stops at the error after its alert call ran.
    let errored: Raised = &[(4, 1, 101.0, UP)];
    // The limit fills at 101.75 while bar 3 falls to 101.5. The decision after the fill leaves
    // the forming bar out, so it decides bar 2 again and runs bars 0 to 2 again, and only bar 2
    // alerts, at the fill's price.
    let after_fill: Raised = &[
        (9, 2, 101.75, HELD),
        (9, 3, 101.5, HELD),
        (10, 4, 104.0, HELD),
        (13, 5, 104.0, HELD),
    ];
    let long = |price| vec![("Long".to_owned(), 1.0, price, 3)];
    let wrong_side = Some("got \"up\", on bar 2");
    let minute = |time: chrono::DateTime<chrono::Utc>| time.timestamp() / 60;
    for (source, every_update, after_fills, expected, filled, failure) in [
        (holding, false, false, closed_only, long(103.0), None),
        (waiting, true, false, each_update, vec![], None),
        (raised.as_str(), true, false, per_bar, vec![], None),
        (raised_all.as_str(), true, false, every_call, vec![], None),
        (
            raised_at_close.as_str(),
            true,
            false,
            closed_bars,
            vec![],
            None,
        ),
        (messaged.as_str(), true, false, each_update, vec![], None),
        (failing, false, false, errored, vec![], wrong_side),
        (dip, true, true, after_fill, long(101.75), None),
    ] {
        let mut live = backtest();
        live.settings.recalculate_on_every_update = every_update;
        live.settings.recalculate_after_fills = after_fills;
        let mut strategy = compile(source).strategy();
        let (mut alerts, mut fills) = (Vec::new(), Vec::new());
        for (update, bars) in updates.iter().enumerate() {
            let new = live.update(&mut strategy, bars, &[]);
            fills.extend(new.iter().map(|fill| {
                let at = minute(fill.time);
                (fill.order_id.clone(), fill.quantity, fill.price, at)
            }));
            alerts.extend(live.new_alerts().iter().map(|alert| {
                let at = minute(alert.time);
                (update + 1, at, alert.price, alert.message.clone())
            }));
        }
        let alerts: Vec<_> = (alerts.iter())
            .map(|(update, at, price, message)| (*update, *at, *price, message.as_str()))
            .collect();
        assert_eq!(alerts, expected, "{source}");
        assert_eq!(fills, filled, "{source}");
        let unavailable = live.report().unwrap().unavailable.clone();
        match failure {
            Some(end) => assert!(
                unavailable.is_some_and(|text| text.ends_with(end)),
                "{source}"
            ),
            None => assert_eq!(unavailable, None, "{source}"),
        }
    }
}
