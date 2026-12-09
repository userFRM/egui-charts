use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Zero-mean close-to-close volatility, without subtracting the mean log return.
///
/// Each log return `r = ln(close / previous_close)` is divided by the calendar days `d` since
/// the previous usable bar, so hourly bars count as a 24th of a day and a Monday bar after a
/// Friday as three days:
/// `sqrt(mean(r^2 / d)) * sqrt(trading_days) * 100`, a percentage annualized over the days per
/// year, 252 by default. A full `period` of returns from positive closes is required before a
/// value exists; a return between bars with equal or decreasing times has no value, and
/// neither has any window that holds it.
#[derive(Clone, Debug)]
pub struct ZeroTrendVol {
    period: usize,
    /// Days per year the result is annualized over (252 for stocks, 365 for crypto), whatever
    /// the bar interval. Studies saved with bars per year for intraday bars keep that value and
    /// read higher by the square root of their bars per day until it is set back to days.
    trading_days: f64,
    values: IndicatorValues,
    colors: Vec<Color32>,
    visible: bool,
}

impl ZeroTrendVol {
    /// Create a zero-trend study over `period` log returns, clamped into 1 to 10000.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.clamp(1, 10_000),
            trading_days: 252.0,
            values: IndicatorValues::new(),
            colors: vec![palette::LIGHT_BLUE],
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

impl Default for ZeroTrendVol {
    fn default() -> Self {
        Self::new(10)
    }
}

impl ZeroTrendVol {
    /// The values over `data`, every bar of which has finite inputs.
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let terms: Vec<_> = data
            .windows(2)
            .map(|bars| {
                let days = (bars[1].time - bars[0].time).num_milliseconds() as f64 / 86_400_000.0;
                if bars[0].close > 0.0 && bars[1].close > 0.0 && days > 0.0 {
                    let r = (bars[1].close / bars[0].close).ln();
                    r * r / days
                } else {
                    f64::NAN
                }
            })
            .collect();
        (0..data.len())
            .map(|i| {
                if i < self.period {
                    return IndicatorValue::None;
                }
                let window = &terms[i - self.period..i];
                if window.iter().any(|t| !t.is_finite()) {
                    return IndicatorValue::None;
                }
                let mean = window.iter().sum::<f64>() / self.period as f64;
                IndicatorValue::Single(mean.sqrt() * self.trading_days.sqrt() * 100.0)
            })
            .collect()
    }
}

impl Indicator for ZeroTrendVol {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Period", 1, 10_000),
        trading_days: number("Trading days per year", 1.0, 366.0, 1.0)
    ; changed, previous => {
        if changed == "trading_days" {
            super::close_to_close_vol::whole_days(&mut self.trading_days, previous)?;
        }
    });

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Percent
    }

    fn name(&self) -> &str {
        "Zero-Trend Vol"
    }

    fn desc(&self) -> &str {
        "Zero-Trend Close-to-Close Volatility - Annualised percentage"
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
            usable_behind(self.period, |b| b.close.is_finite()),
            |data| over_finite_bars(data, |b| b.close.is_finite(), |data| self.compute(data)),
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
        vec![format!("Zero-Trend Vol({})", self.period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(hours: &[i64], closes: &[f64]) -> Vec<Bar> {
        hours
            .iter()
            .zip(closes)
            .map(|(&h, &c)| {
                let at = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::hours(h);
                Bar::new(at, c, c, c, c, 1.0)
            })
            .collect()
    }

    /// Each squared log return over the calendar days since the previous usable bar, averaged
    /// and annualized over 252 days: daily bars across a weekend, hourly bars, a bar without a
    /// close (then the second close corrected to 105), and equal or decreasing times, which give
    /// no value to any window holding them. Expected values evaluated independently from the
    /// definition.
    #[test]
    fn zero_trend_annualizes_by_calendar_days_across_gaps_ties_and_corrections() {
        let closes = vec![100.0, 110.0, 104.0, 99.0, 108.0];
        let ties = vec![100.0, 110.0, 104.0, 99.0, 108.0, 101.0];
        let gap = |second| vec![100.0, second, f64::NAN, 104.0, 99.0];
        let cases = [
            (
                "Thu Fri Mon Tue Wed",
                vec![0, 24, 96, 120, 144],
                closes.clone(),
                None,
                2,
                vec![
                    None,
                    None,
                    Some(112.99208000883348),
                    Some(66.18272866505016),
                    Some(112.2419536304671),
                ],
            ),
            (
                "hourly",
                vec![0, 1, 2, 3, 4],
                closes,
                None,
                2,
                vec![
                    None,
                    None,
                    Some(608.1422312094313),
                    Some(410.5455098673982),
                    Some(549.8710282555485),
                ],
            ),
            (
                "bar without a close",
                vec![0, 24, 48, 72, 96],
                gap(110.0),
                None,
                3,
                vec![None, None, None, None, Some(104.83859906778162)],
            ),
            (
                "second close corrected",
                vec![0, 24, 48, 72, 96],
                gap(110.0),
                Some(gap(105.0)),
                3,
                vec![None, None, None, None, Some(63.85357478229938)],
            ),
            (
                "equal times",
                vec![0, 24, 24, 48, 72, 96],
                ties.clone(),
                None,
                2,
                vec![
                    None,
                    None,
                    None,
                    None,
                    Some(112.2419536304671),
                    Some(123.27766595375444),
                ],
            ),
            (
                "time going back",
                vec![0, 24, 12, 48, 72, 96],
                ties,
                None,
                2,
                vec![
                    None,
                    None,
                    None,
                    None,
                    Some(107.60413059584579),
                    Some(123.27766595375444),
                ],
            ),
        ];
        for (case, hours, closes, corrected, period, expected) in cases {
            let mut study = ZeroTrendVol::new(period).with_trading_days(252.0);
            study.calculate(&bars(&hours, &closes));
            if let Some(corrected) = corrected {
                study.update(&bars(&hours, &corrected), 1);
            }
            assert_eq!(study.values().len(), expected.len(), "{case}");
            for (i, want) in expected.into_iter().enumerate() {
                let got = study.values().value(0, i);
                match (got, want) {
                    (Some(got), Some(want)) => assert!(
                        (got - want).abs() <= 1e-9_f64.max(want * 1e-12),
                        "{case} bar {i}: {got} != {want}"
                    ),
                    _ => assert_eq!(got, want, "{case} bar {i}"),
                }
            }
        }
    }
}
