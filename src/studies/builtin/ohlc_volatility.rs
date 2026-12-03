use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// OHLC volatility using the Garman-Klass intraday variance and optional overnight gaps.
///
/// With the default closed fraction of zero, each bar contributes
/// `GK = 0.5 * ln(H/L)^2 - (2 * ln(2) - 1) * ln(C/O)^2`.
/// A positive `closed_fraction = f` combines the close-to-open gap with that variance:
/// `V = 0.12 * ln(O/previous_close)^2 / f + 0.88 * GK / (1 - f)`.
/// The supplied fraction applies to every bar, independently of its time spacing.
///
/// The result is `sqrt(max(mean(V), 0)) * sqrt(trading_days) * 100`, a percentage
/// annualized over the supplied bars per year. A positive fraction needs one extra finite
/// OHLC bar to seed the previous close before the first full window can be displayed.
#[derive(Clone, Debug)]
pub struct OhlcVolatility {
    period: usize,
    /// Trading days per year the result is annualized over, one bar per day (252 for stocks, 365
    /// for crypto); bars shorter than a day need the bars in a year instead
    trading_days: f64,
    /// Share of each bar's period spent closed, from 0 to 0.999.
    /// Zero retains the intraday estimate; a positive share includes the previous close.
    closed_fraction: f64,
    values: IndicatorValues,
    colors: Vec<Color32>,
    visible: bool,
}

impl OhlcVolatility {
    /// Create with a lookback of `period` bars, clamped to at least 1.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            trading_days: 252.0,
            closed_fraction: 0.0,
            values: IndicatorValues::new(),
            colors: vec![Color32::from_rgb(255, 82, 82)], // Violet
            visible: true,
        }
    }

    /// Set the bars per year the volatility is annualized over, clamped into 0 to
    /// `f64::MAX`, NaN to 0.
    pub fn with_trading_days(mut self, days: f64) -> Self {
        self.trading_days = super::clamp_param(days, 0.0, f64::MAX);
        self
    }
}

impl Default for OhlcVolatility {
    fn default() -> Self {
        Self::new(10)
    }
}

impl OhlcVolatility {
    /// The values over `data`, every bar of which has finite inputs.
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::new();
        if data.is_empty() {
            return values;
        }

        let ln2 = 2.0_f64.ln();
        let coeff = 2.0 * ln2 - 1.0;

        let weighted = self.closed_fraction > 0.0;
        // Quotients retain small relative moves; log differences handle extreme price ratios.
        let log_ratio = |numerator: f64, denominator: f64| {
            let ratio = numerator / denominator;
            if ratio.is_finite() && ratio > 0.0 {
                ratio.ln()
            } else {
                numerator.ln() - denominator.ln()
            }
        };

        // Calculate per-bar Garman-Klass values
        let mut gk_values = Vec::with_capacity(data.len());

        for (i, bar) in data.iter().enumerate() {
            if weighted {
                if i == 0
                    || bar.open <= 0.0
                    || bar.high <= 0.0
                    || bar.low <= 0.0
                    || bar.close <= 0.0
                    || data[i - 1].close <= 0.0
                {
                    gk_values.push(f64::NAN);
                    continue;
                }
                let hl = log_ratio(bar.high, bar.low);
                let co = log_ratio(bar.close, bar.open);
                let gap = log_ratio(bar.open, data[i - 1].close);
                let gk = 0.5 * hl * hl - coeff * co * co;
                let variance = 0.12 * gap * gap / self.closed_fraction
                    + 0.88 * gk / (1.0 - self.closed_fraction);
                gk_values.push(if variance.is_finite() {
                    variance
                } else {
                    f64::NAN
                });
            } else if bar.low > 0.0 && bar.open > 0.0 {
                let hl = (bar.high / bar.low).ln();
                let co = (bar.close / bar.open).ln();
                let gk = 0.5 * hl * hl - coeff * co * co;
                gk_values.push(gk);
            } else {
                gk_values.push(f64::NAN);
            }
        }

        // Rolling average over period, then sqrt and annualize
        let first = self.period - 1 + usize::from(weighted);
        for i in 0..data.len() {
            if i < first {
                values.push(IndicatorValue::None);
                continue;
            }

            let window = &gk_values[i + 1 - self.period..=i];
            let valid: Vec<f64> = window.iter().filter(|x| !x.is_nan()).copied().collect();

            if valid.is_empty() {
                values.push(IndicatorValue::None);
                continue;
            }

            let avg = valid.iter().sum::<f64>() / valid.len() as f64;
            if weighted && !avg.is_finite() {
                values.push(IndicatorValue::None);
                continue;
            }
            // sqrt of average GK, annualized, as percentage
            let vol = if avg >= 0.0 {
                avg.sqrt() * self.trading_days.sqrt() * 100.0
            } else {
                0.0
            };

            values.push(IndicatorValue::Single(vol));
        }

        values
    }
}

impl Indicator for OhlcVolatility {
    crate::studies::inputs::study_inputs!(self;
        period: length("Period", 1, usize::MAX),
        trading_days: number("Trading days per year", 0.0, f64::MAX),
        closed_fraction: number("Market closed fraction", 0.0, 0.999)
    ; {});

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Percent
    }

    fn name(&self) -> &str {
        "GK Vol"
    }

    fn desc(&self) -> &str {
        "Garman-Klass OHLC Volatility - Efficient volatility estimator using OHLC"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let mut values = std::mem::take(&mut self.values);
        update_window(
            &mut values,
            data,
            from,
            usable_behind(
                self.period - 1 + usize::from(self.closed_fraction > 0.0),
                |b| {
                    b.open.is_finite()
                        && b.high.is_finite()
                        && b.low.is_finite()
                        && b.close.is_finite()
                },
            ),
            |data| {
                over_finite_bars(
                    data,
                    |b| {
                        b.open.is_finite()
                            && b.high.is_finite()
                            && b.low.is_finite()
                            && b.close.is_finite()
                    },
                    |data| self.compute(data),
                )
            },
        );
        self.values = values;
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
        vec![format!("GK Vol({})", self.period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{IndicatorFactory, InputKind, InputValue, StudyError, StudyTemplate};

    /// Four usable bars with open, high, low and close apart and a bar that closes at its open, an
    /// unusable bar between the second and the third, then the second bar's high and close
    /// corrected. Expected values come from the Garman-Klass definition over the last three
    /// usable bars, evaluated independently, annualized over 252 and 365 bars.
    #[test]
    fn ohlc_annualizes_over_the_bars_per_year_across_gaps_ties_and_corrections() {
        let bars = |second: (f64, f64, f64, f64)| -> Vec<Bar> {
            let bar = |(o, h, l, c)| Bar::new(chrono::DateTime::UNIX_EPOCH, o, h, l, c, 1.0);
            vec![
                bar((100.0, 104.0, 98.0, 103.0)),
                bar(second),
                bar((f64::NAN, 105.0, 99.0, 102.0)),
                bar((102.0, 105.0, 99.0, 102.0)),
                bar((102.0, 107.0, 100.0, 106.0)),
            ]
        };
        for (days, as_saved, corrected) in [
            (252.0, 68.93275599968585, 77.34860413688467),
            (365.0, 82.96058468746685, 93.08905948841814),
        ] {
            let mut study = OhlcVolatility::new(3).with_trading_days(days);
            study.calculate(&bars((103.0, 108.0, 101.0, 102.0)));
            assert_eq!(study.values().value(0, 2), None, "{days}: unusable bar");
            let got = study.values().value(0, 4).unwrap();
            assert!((got - as_saved).abs() < 1e-9, "{days}: {got}");
            study.update(&bars((103.0, 110.0, 100.0, 108.0)), 1);
            let got = study.values().value(0, 4).unwrap();
            assert!((got - corrected).abs() < 1e-9, "{days} corrected: {got}");
        }
    }

    fn fixture() -> Vec<Bar> {
        [
            (100.0, 104.0, 98.0, 103.0),
            (105.0, 108.0, 101.0, 102.0),
            (101.0, 105.0, 99.0, 104.0),
            (104.0, 107.0, 100.0, 106.0),
            (108.0, 111.0, 105.0, 109.0),
        ]
        .into_iter()
        .zip([0, 3, 4, 5, 6]) // Friday to Monday does not change the supplied fraction.
        .map(|((o, h, l, c), day)| {
            Bar::new(
                "2026-11-20T00:00:00Z"
                    .parse::<chrono::DateTime<_>>()
                    .unwrap()
                    + chrono::TimeDelta::days(day),
                o,
                h,
                l,
                c,
                1.0,
            )
        })
        .collect()
    }

    fn configured(period: usize, days: f64, fraction: f64) -> OhlcVolatility {
        let mut study = OhlcVolatility::new(period).with_trading_days(days);
        study
            .set_input("closed_fraction", InputValue::Number(fraction))
            .unwrap();
        study
    }

    fn bits(study: &dyn Indicator) -> Vec<Option<u64>> {
        (0..study.values().len())
            .map(|i| study.values().value(0, i).map(f64::to_bits))
            .collect()
    }

    fn assert_values(study: &dyn Indicator, expected: &[Option<f64>]) {
        assert_eq!(study.values().len(), expected.len());
        for (i, want) in expected.iter().enumerate() {
            let got = study.values().value(0, i);
            match (got, want) {
                (Some(got), Some(want)) => assert!(
                    (got - want).abs() <= 1e-9_f64.max(want.abs() * 1e-12),
                    "bar {i}: {got} != {want}"
                ),
                _ => assert_eq!(got, *want, "bar {i}"),
            }
        }
    }

    fn assert_fresh(study: &OhlcVolatility, data: &[Bar]) {
        let mut fresh = study.clone();
        fresh.calculate(data);
        assert_eq!(bits(study), bits(&fresh));
    }

    /// Decimal logarithms evaluated independently at 60 digits supply the percentage oracles.
    /// Prefixes and corrections must retain the seed close, including across unavailable bars.
    #[test]
    fn closed_fraction_weights_overnight_gaps_and_tracks_updates() {
        let bars = fixture();
        for (fraction, last_three, changed_open, changed_close) in [
            (
                0.0,
                [
                    Some(63.15862042802444),
                    Some(67.78155536849641),
                    Some(65.1952075121883),
                ],
                [68.43186465148258, 65.87105535865946],
                [68.93094130803965, 65.1952075121883],
            ),
            (
                0.25,
                [None, Some(74.69237388735999), Some(71.88301477419267)],
                [75.62941476603899, 72.85619722406037],
                [84.06510571385387, 80.44120130229459],
            ),
            (
                0.999,
                [None, Some(2010.7375886318155), Some(1934.0140436997958)],
                [2030.0310439993639, 1954.065175599907],
                [2044.9134583640555, 1934.098382250115],
            ),
        ] {
            let expected = [None, None, last_three[0], last_three[1], last_three[2]];
            let mut live = configured(3, 252.0, fraction);
            for len in 0..=bars.len() {
                let mut fresh = configured(3, 252.0, fraction);
                fresh.calculate(&bars[..len]);
                live.update(&bars[..len], len.saturating_sub(1));
                assert_values(&fresh, &expected[..len]);
                assert_eq!(bits(&live), bits(&fresh));
            }
            if fraction == 0.0 {
                let mut omitted = OhlcVolatility::new(3);
                omitted.calculate(&bars);
                assert_eq!(bits(&live), bits(&omitted));
            }
            let mut changed = bars.clone();
            changed[3].open = 105.0;
            live.update(&changed[..4], 3);
            assert_values(&live, &[None, None, expected[2], Some(changed_open[0])]);
            assert_fresh(&live, &changed[..4]);
            live.update(&changed, 4);
            assert_values(
                &live,
                &[
                    None,
                    None,
                    expected[2],
                    Some(changed_open[0]),
                    Some(changed_open[1]),
                ],
            );
            assert_fresh(&live, &changed);
            changed = bars.clone();
            changed[1].close = 107.0;
            live.update(&changed, 1);
            assert_values(
                &live,
                &[
                    None,
                    None,
                    (fraction == 0.0).then_some(64.39057971327115),
                    Some(changed_close[0]),
                    Some(changed_close[1]),
                ],
            );
            assert_fresh(&live, &changed);

            let missing_time = bars[2].time - chrono::TimeDelta::hours(12);
            let mut unavailable = vec![Bar::whitespace(missing_time)];
            for field in 0..4 {
                for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    let mut bad = bars[2].clone();
                    bad.time = missing_time;
                    match field {
                        0 => bad.open = value,
                        1 => bad.high = value,
                        2 => bad.low = value,
                        _ => bad.close = value,
                    }
                    unavailable.push(bad);
                }
            }
            for bad in unavailable {
                let mut data = bars.clone();
                data.insert(2, bad);
                let want = [None, None, None, expected[2], expected[3], expected[4]];
                live.calculate(&[]);
                for len in 0..=data.len() {
                    live.update(&data[..len], len.saturating_sub(1));
                    assert_values(&live, &want[..len]);
                    assert_fresh(&live, &data[..len]);
                }
                data[2] = bars[2].clone();
                data[2].time = missing_time;
                live.update(&data, 2);
                assert_fresh(&live, &data);
                data.pop();
                live.update(&data, data.len());
                assert_fresh(&live, &data);
                data.push(bars[4].clone());
                live.update(&data, data.len() - 1);
                assert_fresh(&live, &data);
                let mut earlier = bars[0].clone();
                earlier.time -= chrono::TimeDelta::days(1);
                data.insert(0, earlier);
                live.update(&data, 0);
                assert_fresh(&live, &data);
                live.update(&data, data.len());
                assert_fresh(&live, &data);
                live.update(&[], 0);
                assert!(live.values().is_empty());
                live.update(&bars, bars.len());
                assert_values(&live, &expected);
            }
            for scale in [1e-200, 1.0, 1e200] {
                let mut scaled = bars.clone();
                for bar in &mut scaled {
                    bar.open *= scale;
                    bar.high *= scale;
                    bar.low *= scale;
                    bar.close *= scale;
                    bar.volume = f64::NAN;
                }
                live.calculate(&scaled);
                assert_values(&live, &expected);
            }
        }
        let mut live = configured(3, 252.0, 0.25);
        live.calculate(&bars);
        for fraction in [0.0, 0.25] {
            live.set_input("closed_fraction", InputValue::Number(fraction))
                .unwrap();
            assert!(live.values().is_empty());
            live.update(&bars, 4);
            assert_fresh(&live, &bars);
            assert_values(
                &live,
                if fraction == 0.0 {
                    &[
                        None,
                        None,
                        Some(63.15862042802444),
                        Some(67.78155536849641),
                        Some(65.1952075121883),
                    ]
                } else {
                    &[
                        None,
                        None,
                        None,
                        Some(74.69237388735999),
                        Some(71.88301477419267),
                    ]
                },
            );
        }
        for (days, end) in [
            (0.0, [0.0, 0.0]),
            (365.0, [89.89228588827211, 86.511221672205]),
        ] {
            let mut study = configured(3, days, 0.25);
            study.calculate(&bars);
            assert_values(&study, &[None, None, None, Some(end[0]), Some(end[1])]);
        }
        let flat = |price| Bar::new(bars[0].time, price, price, price, price, 1.0);
        for (period, fraction, data, expected) in [
            (1, 0.0, vec![flat(100.0)], vec![Some(0.0)]),
            (0, 0.25, vec![flat(100.0)], vec![None]),
            (usize::MAX, 0.25, bars.clone(), vec![None; 5]),
            (usize::MAX, 0.0, bars.clone(), vec![None; 5]),
            (
                1,
                0.0,
                vec![flat(100.0), flat(110.0)],
                vec![Some(0.0), Some(0.0)],
            ),
            (
                1,
                0.25,
                vec![flat(100.0), flat(110.0)],
                vec![None, Some(6.603282955984631)],
            ),
            (
                1,
                0.999,
                vec![flat(100.0), flat(110.0)],
                vec![None, Some(3.303293537879532)],
            ),
            (
                1,
                f64::from_bits(1),
                vec![flat(100.0), flat(100.0)],
                vec![None, Some(0.0)],
            ),
            (
                1,
                f64::from_bits(1),
                vec![flat(100.0), flat(110.0)],
                vec![None, None],
            ),
            (
                2,
                1e-311,
                vec![flat(100.0), flat(110.0), flat(121.0)],
                vec![None; 3],
            ),
        ] {
            let mut study = configured(period, 1.0, fraction);
            study.calculate(&data);
            assert_values(&study, &expected);
        }
        for field in 0..4 {
            for price in [0.0, -1.0] {
                let mut bad = flat(100.0);
                match field {
                    0 => bad.open = price,
                    1 => bad.high = price,
                    2 => bad.low = price,
                    _ => bad.close = price,
                }
                let data = [flat(100.0), bad, flat(110.0), flat(110.0)];
                let mut study = configured(1, 1.0, 0.25);
                study.calculate(&data);
                assert_values(
                    &study,
                    &[
                        None,
                        None,
                        if field == 3 {
                            None
                        } else {
                            Some(6.603282955984631)
                        },
                        Some(0.0),
                    ],
                );
                study = configured(2, 1.0, 0.25);
                study.calculate(&[data[0].clone(), data[1].clone(), data[1].clone()]);
                assert_values(&study, &[None, None, None]);
            }
        }
        let negative = Bar::new(bars[0].time, 100.0, 100.0, 100.0, 110.0, 1.0);
        for (period, expected) in [
            (1, vec![None, Some(0.0), Some(6.603282955984631)]),
            (2, vec![None, None, Some(1.102223177929725)]),
        ] {
            let mut study = configured(period, 1.0, 0.25);
            study.calculate(&[flat(100.0), negative.clone(), flat(121.0)]);
            assert_values(&study, &expected);
        }
        let extreme = 100.0 * 0.48_f64.sqrt() * 600.0 * 10.0_f64.ln();
        for data in [[flat(1e-300), flat(1e300)], [flat(1e300), flat(1e-300)]] {
            let mut study = configured(1, 1.0, 0.25);
            study.calculate(&data);
            assert_values(&study, &[None, Some(extreme)]);
        }
        let mut overflow = configured(1, f64::MAX, 1e-310);
        overflow.calculate(&[flat(100.0), flat(110.0)]);
        assert_values(&overflow, &[None, None]);
    }

    #[test]
    fn closed_fraction_accepts_only_finite_values_in_its_range() {
        let mut study = OhlcVolatility::new(3);
        let input = study
            .inputs()
            .into_iter()
            .find(|input| input.id == "closed_fraction")
            .unwrap();
        assert_eq!(input.label, "Market closed fraction");
        assert_eq!(input.default, InputValue::Number(0.0));
        assert_eq!(input.value, input.default);
        assert!(matches!(input.kind, InputKind::Number(0.0, 0.999)));
        for value in [-0.0, 0.0, f64::from_bits(1), 0.001, 0.25, 0.999] {
            study.calculate(&fixture());
            study
                .set_input("closed_fraction", InputValue::Number(value))
                .unwrap();
            assert!(study.values().is_empty());
            let got = study
                .inputs()
                .into_iter()
                .find(|i| i.id == "closed_fraction")
                .unwrap();
            assert_eq!(got.value, InputValue::Number(value));
            assert_eq!(got.default, InputValue::Number(0.0));
        }
        study.calculate(&fixture());
        let before = bits(&study);
        for value in [
            -0.001,
            1.0,
            f64::MAX,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ]
        .map(InputValue::Number)
        .into_iter()
        .chain([InputValue::Length(1)])
        {
            assert!(
                matches!(study.set_input("closed_fraction", value), Err(StudyError::InvalidInput { id, .. }) if id == "closed_fraction")
            );
            assert_eq!(bits(&study), before);
            assert_eq!(
                study
                    .inputs()
                    .into_iter()
                    .find(|i| i.id == "closed_fraction")
                    .unwrap()
                    .value,
                InputValue::Number(0.999)
            );
        }
        assert!(matches!(
            study.set_input("unknown", InputValue::Number(0.25)),
            Err(StudyError::UnknownInput(_))
        ));
    }

    #[test]
    fn closed_fraction_restores_explicit_values_and_older_templates() {
        // Literal format written before the fraction input existed.
        let older = r#"{
            "name":"GK Vol",
            "inputs":[["period",{"Length":3}],["trading_days",{"Number":365.0}]],
            "settings":{"plots":[{"color":[1,2,3,255],"width":2.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true}],"precision":4,"hidden_intervals":[]},
            "visible":false
        }"#;
        let empty = r#"{"name":"GK Vol","inputs":[],"settings":{"plots":[{"color":[1,2,3,255],"width":2.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true}],"precision":4,"hidden_intervals":[]},"visible":false}"#;
        let mut explicit: StudyTemplate = serde_json::from_str(r#"{
            "name":"GK Vol",
            "inputs":[["period",{"Length":3}],["trading_days",{"Number":365.0}],["closed_fraction",{"Number":0.25}]],
            "settings":{"plots":[{"color":[1,2,3,255],"width":2.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true}],"precision":4,"hidden_intervals":[]},
            "visible":false
        }"#).unwrap();
        let mut host = IndicatorFactory::new();
        let mut defaults = explicit.clone();
        defaults.inputs.last_mut().unwrap().1 = InputValue::Number(0.5);
        host.set_defaults(&[defaults]).unwrap();
        for (factory, fresh_fraction) in [(IndicatorFactory::new(), 0.0), (host, 0.5)] {
            assert_eq!(
                factory
                    .create("GK Vol")
                    .unwrap()
                    .inputs()
                    .iter()
                    .find(|i| i.id == "closed_fraction")
                    .unwrap()
                    .value,
                InputValue::Number(fresh_fraction)
            );
            for (saved, fraction, period, days) in [
                (
                    serde_json::from_str::<StudyTemplate>(older).unwrap(),
                    0.0,
                    3,
                    365.0,
                ),
                (
                    serde_json::from_str::<StudyTemplate>(empty).unwrap(),
                    0.0,
                    10,
                    252.0,
                ),
                (explicit.clone(), 0.25, 3, 365.0),
            ] {
                let mut restored = saved.create_with(&factory).unwrap();
                // Older saves omit metadata whose effective defaults restoration materializes.
                let mut expected_settings = saved.settings.clone();
                expected_settings.user_edit_enabled = Some(true);
                expected_settings.plot_variants = vec![Vec::new()];
                for (id, value) in [
                    ("period", InputValue::Length(period)),
                    ("trading_days", InputValue::Number(days)),
                    ("closed_fraction", InputValue::Number(fraction)),
                ] {
                    let input = restored.inputs().into_iter().find(|i| i.id == id).unwrap();
                    assert_eq!(input.value, value);
                    if id == "closed_fraction" && fraction == 0.0 {
                        assert_eq!(input.default, InputValue::Number(0.0));
                    }
                }
                assert_eq!(restored.settings(), expected_settings);
                assert!(!restored.user_visible());
                restored.calculate(&fixture());
                if period == 10 {
                    assert_values(restored.as_ref(), &[None; 5]);
                } else if fraction > 0.0 {
                    assert_values(
                        restored.as_ref(),
                        &[
                            None,
                            None,
                            None,
                            Some(89.89228588827211),
                            Some(86.511221672205),
                        ],
                    );
                } else {
                    let mut legacy = OhlcVolatility::new(3).with_trading_days(365.0);
                    legacy.calculate(&fixture());
                    assert_eq!(bits(restored.as_ref()), bits(&legacy));
                    assert_values(
                        restored.as_ref(),
                        &[
                            None,
                            None,
                            Some(76.01141145127832),
                            Some(81.57511451336715),
                            Some(78.46244438647601),
                        ],
                    );
                }
                let json =
                    serde_json::to_string(&StudyTemplate::from_study(restored.as_ref())).unwrap();
                let roundtrip: StudyTemplate = serde_json::from_str(&json).unwrap();
                let mut recreated = roundtrip.create_with(&factory).unwrap();
                recreated.calculate(&fixture());
                assert_eq!(bits(recreated.as_ref()), bits(restored.as_ref()));
                assert_eq!(recreated.settings(), expected_settings);
                assert!(!recreated.user_visible());
                assert_eq!(
                    recreated
                        .inputs()
                        .iter()
                        .find(|i| i.id == "closed_fraction")
                        .unwrap()
                        .value,
                    InputValue::Number(fraction)
                );
            }
        }
        for fraction in [-0.001, 1.0] {
            explicit.inputs.last_mut().unwrap().1 = InputValue::Number(fraction);
            assert!(
                matches!(explicit.create(), Err(StudyError::InvalidInput { id, .. }) if id == "closed_fraction")
            );
        }
    }
}
