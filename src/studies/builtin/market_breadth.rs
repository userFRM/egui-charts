//! Market breadth from host-supplied issue counts and volumes.
//!
//! The ratio divides advancing by declining issues. On each date the line adds the signed
//! square root of (advancing minus declining issues) / (unchanged issues + 1). The volume index
//! adds advancing minus declining volume. Counts and volumes are read from each bar's close.
//! Missing or non-finite inputs and zero ratio denominators have no value and leave totals
//! unchanged. One-sided dates carry the other series' latest value; dates without either series
//! hold the latest closed breadth value. Cumulative Volume Index offers an Exchange input for
//! NYSE, NASDAQ, AMEX, NYSE Arca, US total and Dow Jones; hosts map their keys to data sources.

use crate::model::Bar;
use crate::studies::palette;
use crate::studies::{
    Indicator, IndicatorValues, InputKind, InputValue, StudyData, StudyDataRequest, StudyInput,
};
use egui::Color32;

/// Advancing issues divided by declining issues.
pub type AdvanceDeclineRatio = MarketBreadth<true, false>;
/// Running total of the signed square root of net advances / (unchanged issues + 1).
pub type AdvanceDeclineLine = MarketBreadth<false, false>;
/// Running total of advancing volume minus declining volume.
pub type CumulativeVolumeIndex = MarketBreadth<false, true>;

/// Exchanges in saved order, with default advancing and declining volume keys the host maps.
const EXCHANGES: [(&str, &str, &str); 6] = [
    ("NYSE", "ADVANCING_VOLUME", "DECLINING_VOLUME"),
    (
        "NASDAQ",
        "ADVANCING_VOLUME_NASDAQ",
        "DECLINING_VOLUME_NASDAQ",
    ),
    ("AMEX", "ADVANCING_VOLUME_AMEX", "DECLINING_VOLUME_AMEX"),
    (
        "NYSE Arca",
        "ADVANCING_VOLUME_ARCA",
        "DECLINING_VOLUME_ARCA",
    ),
    ("US total", "ADVANCING_VOLUME_US", "DECLINING_VOLUME_US"),
    ("Dow Jones", "ADVANCING_VOLUME_DJ", "DECLINING_VOLUME_DJ"),
];

/// A ratio or cumulative difference of two market series. `RATIO` selects the ratio and its name.
/// `VOLUME` chooses volume-series default symbols and, without `RATIO`, the volume-index name, so
/// with both `true` the study is the "Advance/Decline Ratio" of the volume series. Hosts map the
/// default symbol keys to their own source, or replace them using the typed inputs. Calculations
/// require [`Indicator::update_data`]. The line also requests `UNCHANGED_ISSUES`. Cumulative Volume
/// Index's Exchange input selects default volume keys, keeping custom symbol pairs. NYSE uses
/// `ADVANCING_VOLUME` and `DECLINING_VOLUME`; the other exchanges append `_NASDAQ`, `_AMEX`,
/// `_ARCA`, `_US` or `_DJ`, respectively.
/// Older templates keep the original two-series calculation and missing one-sided dates through
/// the Original calculation input; new studies use the adjusted line and carry one-sided dates.
#[derive(Clone, Debug)]
pub struct MarketBreadth<const RATIO: bool, const VOLUME: bool> {
    advancing_symbol: String,
    declining_symbol: String,
    unchanged_symbol: String,
    exchange: usize,
    original_calculation: bool,
    timeframe: Option<crate::model::Timeframe>,
    clock: Option<crate::model::BarClock>,
    wait_for_close: bool,
    values: IndicatorValues,
    periods: Vec<(chrono::DateTime<chrono::Utc>, Option<f64>)>,
    color: Color32,
    visible: bool,
}

impl<const RATIO: bool, const VOLUME: bool> Default for MarketBreadth<RATIO, VOLUME> {
    fn default() -> Self {
        Self {
            advancing_symbol: if VOLUME {
                EXCHANGES[0].1
            } else {
                "ADVANCING_ISSUES"
            }
            .into(),
            declining_symbol: if VOLUME {
                EXCHANGES[0].2
            } else {
                "DECLINING_ISSUES"
            }
            .into(),
            unchanged_symbol: "UNCHANGED_ISSUES".into(),
            exchange: 0,
            original_calculation: false,
            timeframe: None,
            clock: None,
            wait_for_close: true,
            values: IndicatorValues::new(),
            periods: Vec::new(),
            color: palette::BLUE,
            visible: true,
        }
    }
}

impl<const RATIO: bool, const VOLUME: bool> Indicator for MarketBreadth<RATIO, VOLUME> {
    fn name(&self) -> &str {
        if RATIO {
            "Advance/Decline Ratio"
        } else if VOLUME {
            "Cumulative Volume Index"
        } else {
            "Advance/Decline Line"
        }
    }
    fn desc(&self) -> &str {
        "Market breadth from host-supplied advancing and declining series"
    }
    fn value_format(&self) -> crate::scales::StudyFormat {
        if VOLUME && !RATIO {
            crate::scales::StudyFormat::Volume
        } else {
            crate::scales::StudyFormat::Fixed(2)
        }
    }
    fn inputs(&self) -> Vec<StudyInput> {
        let defaults = Self::default();
        let mut inputs = vec![
            StudyInput::new(
                "advancing_symbol",
                "Advancing symbol",
                InputValue::Symbol(self.advancing_symbol.clone()),
                InputKind::Symbol,
            )
            .with_default(InputValue::Symbol(defaults.advancing_symbol)),
            StudyInput::new(
                "declining_symbol",
                "Declining symbol",
                InputValue::Symbol(self.declining_symbol.clone()),
                InputKind::Symbol,
            )
            .with_default(InputValue::Symbol(defaults.declining_symbol)),
        ];
        if !RATIO && !VOLUME {
            inputs.push(
                StudyInput::new(
                    "unchanged_symbol",
                    "Unchanged symbol",
                    InputValue::Symbol(self.unchanged_symbol.clone()),
                    InputKind::Symbol,
                )
                .with_default(InputValue::Symbol(defaults.unchanged_symbol)),
            );
        }
        if VOLUME && !RATIO {
            inputs.push(
                StudyInput::new(
                    "exchange",
                    "Exchange",
                    InputValue::Choice(self.exchange),
                    InputKind::Choice(EXCHANGES.map(|(label, ..)| label.to_owned()).to_vec()),
                )
                .with_default(InputValue::Choice(0)),
            );
        }
        inputs.extend([
            StudyInput::new(
                "original_calculation",
                "Original calculation",
                InputValue::Toggle(self.original_calculation),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
            StudyInput::new(
                "timeframe",
                "Interval",
                InputValue::Timeframe(self.timeframe),
                InputKind::Timeframe,
            )
            .with_default(InputValue::Timeframe(None)),
            StudyInput::new(
                "wait_for_close",
                "Wait for interval close",
                InputValue::Toggle(self.wait_for_close),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(true)),
        ]);
        inputs
    }
    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        if !schema.accepts(&value) {
            return Err(crate::studies::StudyError::invalid_input(id));
        }
        match (id, value) {
            ("advancing_symbol", InputValue::Symbol(value)) => self.advancing_symbol = value,
            ("declining_symbol", InputValue::Symbol(value)) => self.declining_symbol = value,
            ("unchanged_symbol", InputValue::Symbol(value)) => self.unchanged_symbol = value,
            ("exchange", InputValue::Choice(at)) => {
                if at != self.exchange
                    && EXCHANGES
                        .iter()
                        .any(|(_, a, d)| self.advancing_symbol == *a && self.declining_symbol == *d)
                {
                    self.advancing_symbol = EXCHANGES[at].1.into();
                    self.declining_symbol = EXCHANGES[at].2.into();
                }
                self.exchange = at;
            }
            ("original_calculation", InputValue::Toggle(value)) => {
                self.original_calculation = value
            }
            ("timeframe", InputValue::Timeframe(value)) => self.timeframe = value,
            ("wait_for_close", InputValue::Toggle(value)) => self.wait_for_close = value,
            _ => return Err(crate::studies::StudyError::invalid_input(id)),
        }
        self.values.clear();
        Ok(())
    }
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        [&self.advancing_symbol, &self.declining_symbol]
            .into_iter()
            .chain(
                (!RATIO && !VOLUME && !self.original_calculation).then_some(&self.unchanged_symbol),
            )
            .map(|symbol| StudyDataRequest {
                metric: None,
                symbol: symbol.clone(),
                timeframe: self.timeframe,
            })
            .collect()
    }
    fn set_bar_clock(&mut self, clock: &crate::model::BarClock) -> bool {
        let changed = self.clock.as_ref() != Some(clock);
        self.clock = Some(clock.clone());
        changed
    }
    fn calculate(&mut self, data: &[Bar]) {
        self.values = IndicatorValues::missing(data.len());
        self.periods.clear();
    }
    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        let from = from.min(self.values.len()).min(data.len());
        let requests = self.data_requests();
        let Some(advancing) = sources.iter().find(|source| source.request == requests[0]) else {
            self.calculate(data);
            return;
        };
        let Some(declining) = sources.iter().find(|source| source.request == requests[1]) else {
            self.calculate(data);
            return;
        };
        let unchanged = if !RATIO && !VOLUME && !self.original_calculation {
            let Some(source) = sources.iter().find(|source| source.request == requests[2]) else {
                self.calculate(data);
                return;
            };
            Some(source)
        } else {
            None
        };
        // Older saves pair each advancing bar with a declining bar on that date.
        if self.original_calculation {
            if from == 0 {
                let mut total = 0.0;
                self.periods = advancing
                    .bars
                    .iter()
                    .map(|bar| {
                        let value = (|| {
                            let other = declining
                                .bar_on(&advancing.clock, bar.time)
                                .map(|at| declining.bars[at].close)?;
                            if !bar.close.is_finite()
                                || !other.is_finite()
                                || (RATIO && other == 0.0)
                            {
                                return None;
                            }
                            let value = if RATIO {
                                bar.close / other
                            } else {
                                total + bar.close - other
                            };
                            if !value.is_finite() {
                                return None;
                            }
                            if !RATIO {
                                total = value;
                            }
                            Some(value)
                        })();
                        (advancing.clock.bar_open(bar.time), value)
                    })
                    .collect();
            }
            let from = from.saturating_sub(1);
            self.values.truncate(from);
            let clock = self.clock.as_ref().unwrap_or(&advancing.clock);
            for (at, bar) in data.iter().enumerate().skip(from) {
                let unpaired =
                    advancing.bar_at(bar.time).is_none() && declining.bar_at(bar.time).is_some();
                let value = if unpaired {
                    None
                } else {
                    advancing.closed_on(clock, self.wait_for_close, bar.time, at + 1 == data.len())
                }
                .and_then(|at| self.periods[at].1)
                .unwrap_or(f64::NAN);
                self.values.push_lines(&[value]);
            }
            return;
        }
        let key = |bar: &Bar| advancing.clock.bar_open(bar.time);
        // Nonzero from guarantees unchanged requested histories; only chart bars need updating.
        if from == 0 {
            let mut dates: Vec<_> = advancing
                .bars
                .iter()
                .chain(declining.bars)
                .map(key)
                .collect();
            dates.sort_unstable();
            dates.dedup();
            let mut total = 0.0;
            self.periods = dates
                .into_iter()
                .map(|date| {
                    let latest = |bars: &[Bar]| {
                        let at = bars.partition_point(|bar| key(bar) <= date);
                        at.checked_sub(1)
                            .map(|at| bars[at].close)
                            .filter(|v| v.is_finite())
                    };
                    let value = (|| {
                        let up = latest(advancing.bars)?;
                        let down = latest(declining.bars)?;
                        let value = if RATIO {
                            if down == 0.0 {
                                return None;
                            }
                            up / down
                        } else if let Some(unchanged) = unchanged {
                            let quotient = (up - down) / (latest(unchanged.bars)? + 1.0);
                            if !quotient.is_finite() {
                                return None;
                            }
                            total + quotient.signum() * quotient.abs().sqrt()
                        } else {
                            total + up - down
                        };
                        if !value.is_finite() {
                            return None;
                        }
                        if !RATIO {
                            total = value;
                        }
                        Some(value)
                    })();
                    (date, value)
                })
                .collect();
        }
        // The former last chart bar becomes historical when another bar is appended.
        let from = from.saturating_sub(1);
        self.values.truncate(from);
        let clock = self.clock.as_ref().unwrap_or(&advancing.clock);
        for (at, bar) in data.iter().enumerate().skip(from) {
            let closed = |source: &StudyData<'_>| {
                source
                    .closed_on(clock, self.wait_for_close, bar.time, at + 1 == data.len())
                    .map(|at| key(&source.bars[at]))
            };
            let value = closed(advancing)
                .max(closed(declining))
                .and_then(|date| {
                    self.periods
                        .binary_search_by_key(&date, |(date, _)| *date)
                        .ok()
                })
                .and_then(|at| self.periods[at].1)
                .unwrap_or(f64::NAN);
            self.values.push_lines(&[value]);
        }
    }
    fn is_incremental(&self) -> bool {
        true
    }
    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn colors(&self) -> Vec<Color32> {
        vec![self.color]
    }
    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(color) = colors.first() {
            self.color = *color;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BarClock, Timeframe};
    use chrono::{DateTime, Duration};

    /// Cachegrind subtracts loading 20,000 auxiliary bars from twenty live-bar updates. The
    /// two-million-instruction ceiling allows lookup overhead but catches a source-history scan.
    #[test]
    #[ignore = "instruction-count workload"]
    fn breadth_live_updates_reuse_auxiliary_history() {
        if std::env::var_os("BREADTH_UPDATES").is_none() {
            let instructions = |updates: &str| {
                let output = std::process::Command::new("valgrind")
                    .args([
                        "--tool=cachegrind",
                        "--cache-sim=no",
                        "--branch-sim=no",
                        "--cachegrind-out-file=/dev/null",
                    ])
                    .arg(std::env::current_exe().unwrap())
                    .args([
                        "--ignored",
                        "--exact",
                        "studies::builtin::market_breadth::tests::breadth_live_updates_reuse_auxiliary_history",
                    ])
                    .env("BREADTH_UPDATES", updates)
                    .env("RUST_TEST_THREADS", "1")
                    .env("MALLOC_MMAP_THRESHOLD_", "131072")
                    .output()
                    .expect("this ignored workload requires Cachegrind");
                let log = String::from_utf8_lossy(&output.stderr);
                assert!(output.status.success(), "{log}");
                log.lines()
                    .find_map(|line| {
                        line.split_once("I refs:")
                            .map(|(_, count)| count.trim().replace(',', "").parse::<u64>().unwrap())
                    })
                    .expect("Cachegrind instruction count")
            };
            let zero = instructions("0");
            let twenty = instructions("20");
            let per_update = (twenty - zero) / 20;
            assert!(
                per_update < 2_000_000,
                "live update: {per_update} instructions"
            );
            return;
        }
        let bars: Vec<_> = (0..20_000)
            .map(|i| {
                Bar::new(
                    DateTime::UNIX_EPOCH + Duration::days(i),
                    10.0,
                    10.0,
                    10.0,
                    10.0,
                    1.0,
                )
            })
            .collect();
        let mut study = AdvanceDeclineRatio::default();
        let sources: Vec<_> = study
            .data_requests()
            .into_iter()
            .map(|request| StudyData {
                request,
                bars: &bars,
                clock: BarClock::new(Timeframe::Day1),
                instrument: None,
                timeframe: Timeframe::Day1,
                chart: None,
            })
            .collect();
        study.set_bar_clock(&BarClock::new(Timeframe::Day1));
        study.update_data(&bars, 0, &sources);
        let repetitions: usize = std::env::var("BREADTH_UPDATES").unwrap().parse().unwrap();
        for _ in 0..repetitions {
            study.update_data(std::hint::black_box(&bars), bars.len() - 1, &sources);
            std::hint::black_box(study.values());
        }
        assert_eq!(study.values().value(0, bars.len() - 1), Some(1.0));
    }

    /// Exchange edits select host keys after symbol edits, retaining custom sources and old saves.
    #[test]
    fn cumulative_volume_index_exchanges_choose_their_keys() {
        let mut study =
            crate::studies::ConfiguredStudy::new(Box::new(CumulativeVolumeIndex::default()));
        let keys = |study: &dyn Indicator| {
            study
                .data_requests()
                .into_iter()
                .map(|r| r.symbol)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&study), ["ADVANCING_VOLUME", "DECLINING_VOLUME"]);
        let inputs = study.inputs();
        let exchange = inputs.iter().find(|i| i.id == "exchange").unwrap();
        assert_eq!(exchange.value, InputValue::Choice(0));
        let InputKind::Choice(labels) = &exchange.kind else {
            panic!("Exchange choices")
        };
        assert_eq!(
            labels,
            &[
                "NYSE",
                "NASDAQ",
                "AMEX",
                "NYSE Arca",
                "US total",
                "Dow Jones"
            ]
        );
        let settings = study.settings();
        let mut edits: Vec<_> = inputs.into_iter().map(|i| (i.id, i.value)).collect();
        edits.iter_mut().find(|(id, _)| id == "exchange").unwrap().1 = InputValue::Choice(1);
        study.apply_settings(&edits, settings.clone()).unwrap();
        assert_eq!(
            keys(&study),
            ["ADVANCING_VOLUME_NASDAQ", "DECLINING_VOLUME_NASDAQ"]
        );
        for (id, value) in [
            ("advancing_symbol", InputValue::Symbol("MY_UP".into())),
            ("declining_symbol", InputValue::Symbol("MY_DOWN".into())),
            ("exchange", InputValue::Choice(4)),
        ] {
            study.set_input(id, value).unwrap();
        }
        assert_eq!(keys(&study), ["MY_UP", "MY_DOWN"]);
        // Explicit sources stay explicit when a saved exchange names another preset.
        for (id, key) in [
            ("advancing_symbol", "ADVANCING_VOLUME"),
            ("declining_symbol", "DECLINING_VOLUME"),
        ] {
            study.set_input(id, InputValue::Symbol(key.into())).unwrap();
        }
        let restored = crate::studies::StudyTemplate::from_study(&study)
            .create()
            .unwrap();
        assert_eq!(
            keys(restored.as_ref()),
            ["ADVANCING_VOLUME", "DECLINING_VOLUME"]
        );
        let defaults: Vec<_> = study
            .inputs()
            .into_iter()
            .map(|i| (i.id, i.default))
            .collect();
        study.apply_settings(&defaults, settings).unwrap();
        assert_eq!(keys(&study), ["ADVANCING_VOLUME", "DECLINING_VOLUME"]);
        for (study, unchanged) in [
            (
                Box::new(AdvanceDeclineRatio::default()) as Box<dyn Indicator>,
                false,
            ),
            (Box::new(AdvanceDeclineLine::default()), true),
        ] {
            assert!(!study.inputs().iter().any(|i| i.id == "exchange"));
            assert_eq!(
                study.inputs().iter().any(|i| i.id == "unchanged_symbol"),
                unchanged
            );
            assert_eq!(study.data_requests().len(), if unchanged { 3 } else { 2 });
        }
    }

    /// Guards #4086 and #3568: closed values hold between breadth dates, and one-sided dates
    /// carry the other series' latest value.
    #[test]
    fn breadth_carries_one_sided_dates_and_holds_closed_values() {
        let bars = |values: &[Option<f64>]| {
            values
                .iter()
                .enumerate()
                .filter_map(|(at, value)| {
                    let value = (*value)?;
                    Some(Bar::new(
                        DateTime::UNIX_EPOCH + Duration::days(at as i64),
                        value,
                        value,
                        value,
                        value,
                        999.0,
                    ))
                })
                .collect::<Vec<_>>()
        };
        let chart = bars(&[Some(1.0); 5]);
        for (name, advancing, declining, expected) in [
            (
                "Advance/Decline Ratio",
                [Some(10.0), Some(14.0), Some(8.0), None, Some(5.0)],
                [Some(4.0), Some(7.0), Some(0.0), Some(3.0), Some(10.0)],
                [Some(2.5), Some(2.0), None, Some(8.0 / 3.0), Some(0.5)],
            ),
            (
                "Advance/Decline Line",
                [Some(10.0), Some(14.0), Some(8.0), None, Some(5.0)],
                [Some(4.0), Some(7.0), Some(0.0), Some(3.0), Some(10.0)],
                [
                    Some(std::f64::consts::SQRT_2),
                    Some(4.059964873437686),
                    Some(5.474178435810781),
                    Some(7.0553172658949705),
                    Some(6.0553172658949705),
                ],
            ),
            (
                "Cumulative Volume Index",
                [Some(30.0), Some(70.0), Some(50.0), None, Some(20.0)],
                [Some(10.0), Some(20.0), Some(0.0), Some(5.0), Some(5.0)],
                [
                    Some(20.0),
                    Some(70.0),
                    Some(120.0),
                    Some(165.0),
                    Some(180.0),
                ],
            ),
            (
                "Advance/Decline Line",
                [Some(10.0), Some(14.0), Some(8.0), None, Some(5.0)],
                [Some(4.0), Some(7.0), Some(0.0), None, Some(10.0)],
                [
                    Some(std::f64::consts::SQRT_2),
                    Some(4.059964873437686),
                    Some(5.474178435810781),
                    Some(5.474178435810781),
                    Some(4.474178435810781),
                ],
            ),
        ] {
            for stamp in [0, 6] {
                let mut study = crate::studies::IndicatorFactory::new()
                    .create(name)
                    .unwrap();
                let requests = study.data_requests();
                let mut advancing = bars(&advancing);
                let mut declining = bars(&declining);
                let mut unchanged = bars(&[Some(2.0), Some(0.0), Some(3.0), Some(1.0), Some(4.0)]);
                for bar in &mut unchanged {
                    bar.time += Duration::hours(stamp * 3);
                }
                for bar in &mut advancing {
                    bar.time += Duration::hours(stamp);
                }
                for bar in &mut declining {
                    bar.time += Duration::hours(stamp * 2);
                }
                let sources: Vec<_> = requests
                    .into_iter()
                    .zip([&advancing, &declining, &unchanged])
                    .map(|(request, bars)| StudyData {
                        request,
                        bars,
                        clock: BarClock::new(Timeframe::Day1),
                        instrument: None,
                        timeframe: Timeframe::Day1,
                        chart: None,
                    })
                    .collect();
                study.calculate(&chart);
                assert!((0..chart.len()).all(|at| study.values().value(0, at).is_none()));
                study.set_bar_clock(&BarClock::new(Timeframe::Day1));
                study.update_data(&chart, 0, &sources);
                let actual: Vec<_> = (0..chart.len())
                    .map(|at| study.values().value(0, at))
                    .collect();
                let check = |actual: &[Option<f64>], expected: &[Option<f64>]| {
                    for (at, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                        match (actual, expected) {
                            (Some(a), Some(e)) => {
                                assert!((a - e).abs() < 1e-12, "{name} bar {at}: {a} != {e}")
                            }
                            _ => assert_eq!(actual, expected, "{name} bar {at}"),
                        }
                    }
                };
                check(&actual, &expected);
                let half_days: Vec<_> = (0..11)
                    .map(|at| {
                        Bar::new(
                            DateTime::UNIX_EPOCH + Duration::hours(at * 12),
                            1.0,
                            1.0,
                            1.0,
                            1.0,
                            1.0,
                        )
                    })
                    .collect();
                study.set_bar_clock(&BarClock::new("12h".parse().unwrap()));
                study.update_data(&half_days, 0, &sources);
                // Daily values become available on the second half-day. Dates with neither
                // series hold the latest closed value; one-sided dates carry the missing side.
                let aligned = [
                    None,
                    expected[0],
                    expected[0],
                    expected[1],
                    expected[1],
                    expected[2],
                    expected[2],
                    expected[3],
                    expected[3],
                    expected[4],
                    expected[4],
                ];
                let actual: Vec<_> = (0..11).map(|at| study.values().value(0, at)).collect();
                check(&actual, &aligned);
                study.update_data(&half_days[..10], 0, &sources);
                check(&[study.values().value(0, 9)], &[expected[3]]);
                study
                    .set_input("wait_for_close", InputValue::Toggle(false))
                    .unwrap();
                study.update_data(&half_days[..9], 0, &sources);
                check(&[study.values().value(0, 8)], &[expected[4]]);
                assert_eq!(study.values().value(0, 0), None);
            }
        }
    }
}
