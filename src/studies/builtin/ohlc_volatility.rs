use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// OHLC volatility using the Garman-Klass intraday variance and optional overnight gaps.
///
/// With the default closed fraction of zero, each bar contributes
/// `V = GK = 0.5 * ln(H/L)^2 - (2 * ln(2) - 1) * ln(C/O)^2`.
/// A positive `closed_fraction = f` combines the close-to-open gap with that variance:
/// `V = 0.12 * ln(O/previous_close)^2 / f + 0.88 * GK / (1 - f)`.
/// The supplied fraction applies to every bar, independently of its time spacing.
///
/// Each bar's `V` is divided by the days since the previous finite OHLC bar, so hourly bars and
/// bars after a weekend or holiday count as the share of days they cover. The result is
/// `sqrt(max(mean(V / days), 0)) * sqrt(trading_days) * 100`, a percentage annualized over the
/// supplied days per year. Every term needs the previous bar, so the first value is on bar
/// `period`.
#[derive(Clone, Debug)]
pub struct OhlcVolatility {
    period: usize,
    /// Days per year the result is annualized over (252 for stocks, 365 for crypto), whatever the
    /// bar interval. Studies saved with bars per year for intraday bars keep that value and read
    /// higher by the square root of their bars per day until it is set back to days.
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

    /// Set the trading days per year the volatility is annualized over, clamped into 1 to 366
    /// and rounded to the nearest whole day (halves away from zero), NaN to 1.
    pub fn with_trading_days(mut self, days: f64) -> Self {
        self.trading_days = super::clamp_param(days, 1.0, 366.0).round();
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

        let coeff = 2.0 * 2.0_f64.ln() - 1.0;
        let fraction = self.closed_fraction;

        // Each bar's variance per day: its term over the days since the previous bar.
        let mut terms = Vec::with_capacity(data.len());
        terms.push(f64::NAN);
        for pair in data.windows(2) {
            let (previous, bar) = (&pair[0], &pair[1]);
            let days = (bar.time - previous.time).num_milliseconds() as f64 / 86_400_000.0;
            let mut term = if bar.low > 0.0 && bar.open > 0.0 && days > 0.0 {
                let hl = (bar.high / bar.low).ln();
                let co = (bar.close / bar.open).ln();
                0.5 * hl * hl - coeff * co * co
            } else {
                f64::NAN
            };
            if fraction > 0.0 {
                let gap = (bar.open / previous.close).ln();
                term = 0.12 * gap * gap / fraction + 0.88 * term / (1.0 - fraction);
            }
            let daily = term / days;
            terms.push(if daily.is_finite() { daily } else { f64::NAN });
        }

        // Rolling average over period, then sqrt and annualize
        for i in 0..data.len() {
            if i < self.period {
                values.push(IndicatorValue::None);
                continue;
            }

            let window = &terms[i + 1 - self.period..=i];
            let valid: Vec<f64> = window.iter().filter(|x| !x.is_nan()).copied().collect();
            let avg = valid.iter().sum::<f64>() / valid.len() as f64;
            if !avg.is_finite() {
                values.push(IndicatorValue::None);
                continue;
            }
            // sqrt of average daily variance, annualized, as percentage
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
        trading_days: number("Trading days per year", 1.0, 366.0, 1.0),
        closed_fraction: number("Market closed fraction", 0.0, 0.999)
    ; changed, previous => {
        if changed == "trading_days" {
            super::close_to_close_vol::whole_days(&mut self.trading_days, previous)?;
        }
    });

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
            usable_behind(self.period, |b| {
                b.open.is_finite() && b.high.is_finite() && b.low.is_finite() && b.close.is_finite()
            }),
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
    use crate::studies::InputValue;

    fn at(hours: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::hours(hours)
    }

    fn bars(hours: &[i64], prices: &[(f64, f64, f64, f64)]) -> Vec<Bar> {
        hours
            .iter()
            .zip(prices)
            .map(|(&h, &(o, high, l, c))| Bar::new(at(h), o, high, l, c, 1.0))
            .collect()
    }

    fn configured(period: usize, days: f64, fraction: f64) -> OhlcVolatility {
        let mut study = OhlcVolatility::new(period).with_trading_days(days);
        study
            .set_input("closed_fraction", InputValue::Number(fraction))
            .unwrap();
        study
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

    const PRICES: [(f64, f64, f64, f64); 5] = [
        (100.0, 104.0, 98.0, 103.0),
        (103.0, 108.0, 101.0, 102.0),
        (102.0, 105.0, 99.0, 102.0),
        (102.0, 107.0, 100.0, 106.0),
        (108.0, 111.0, 105.0, 109.0),
    ];

    /// Each bar's Garman-Klass term over the days since the previous usable bar, averaged,
    /// annualized over the days per year; expected values evaluated independently at 60 digits.
    /// The first value needs `period` terms after the first bar, whatever the bar spacing.
    #[test]
    fn ohlc_annualizes_over_the_days_per_year_across_gaps_ties_and_corrections() {
        let daily = [0, 24, 48, 72, 96];
        // Hourly bars, then Thursday, Friday, Monday, Tuesday and Wednesday.
        for (hours, period, expected) in [
            (
                [0, 1, 2, 3, 4],
                3,
                [
                    None,
                    None,
                    None,
                    Some(337.7001575260121),
                    Some(316.2034936940791),
                ],
            ),
            (
                [0, 24, 96, 120, 144],
                2,
                [
                    None,
                    None,
                    Some(59.24279437317932),
                    Some(53.76630595834416),
                    Some(63.77971299687372),
                ],
            ),
        ] {
            let mut study = OhlcVolatility::new(period);
            study.calculate(&bars(&hours, &PRICES));
            assert_values(&study, &expected);
        }

        // A bar closing at its open, and an unusable bar the next bar's term reaches over.
        let mut data = bars(&daily, &PRICES);
        data[2].open = f64::NAN;
        for (days, as_saved, corrected) in [
            (252.0, 62.014090766500395, 71.25187131442944),
            (365.0, 74.63396979041369, 85.75164040080092),
        ] {
            let mut study = OhlcVolatility::new(3).with_trading_days(days);
            study.calculate(&data);
            assert_values(&study, &[None, None, None, None, Some(as_saved)]);
            let mut changed = data.clone();
            (changed[1].high, changed[1].low, changed[1].close) = (110.0, 100.0, 108.0);
            study.update(&changed, 1);
            assert_values(&study, &[None, None, None, None, Some(corrected)]);
        }
    }

    /// Weighted gap and intraday terms over daily bars from a Friday to the next Wednesday,
    /// evaluated independently at 60 digits. Appended bars seed the previous close before the
    /// first value, and a fraction too small to divide by gives no value instead of infinity.
    #[test]
    fn closed_fraction_weights_overnight_gaps() {
        let prices = [
            (100.0, 104.0, 98.0, 103.0),
            (105.0, 108.0, 101.0, 102.0),
            (101.0, 105.0, 99.0, 104.0),
            (104.0, 107.0, 100.0, 106.0),
            (108.0, 111.0, 105.0, 109.0),
        ];
        let data = bars(&[0, 72, 96, 120, 144], &prices);
        for (fraction, last) in [
            (0.0, [59.31939159569917, 65.19520751218829]),
            (0.25, [64.94273460523033, 71.88301477419266]),
            (0.999, [1759.7038462290975, 1934.0140436997958]),
        ] {
            let expected = [None, None, None, Some(last[0]), Some(last[1])];
            let mut live = configured(3, 252.0, fraction);
            for len in 0..=data.len() {
                live.update(&data[..len], len.saturating_sub(1));
                assert_values(&live, &expected[..len]);
            }
        }
        let flat = |hours, price| Bar::new(at(hours), price, price, price, price, 1.0);
        for (fraction, expected) in [
            (0.25, Some(6.603282955984631)),
            (0.999, Some(3.3032935378795325)),
            (f64::from_bits(1), None),
        ] {
            let mut study = configured(1, 1.0, fraction);
            study.calculate(&[flat(0, 100.0), flat(24, 110.0)]);
            assert_values(&study, &[None, expected]);
        }
    }
}
