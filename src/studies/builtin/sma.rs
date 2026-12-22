//! Simple Moving Average (SMA) indicator.
//!
//! The SMA is the most fundamental moving average, computed as the
//! unweighted arithmetic mean of the closing prices over the last `N`
//! periods. It is an overlay indicator drawn directly on the price chart.
//!
//! # Formula
//!
//! ```text
//! SMA(t) = (Close[t] + Close[t-1] + ... + Close[t-N+1]) / N
//! ```
//!
//! A bar without a finite close, such as a missing value of the study it reads, has no value
//! and is left out of every window, so each window holds the last `N` finite closes.
//!
//! # Interpretation
//!
//! - Price above SMA: bullish bias.
//! - Price below SMA: bearish bias.
//! - Popular periods: 20 (short-term), 50 (medium-term), 200 (long-term).
//! - SMA crossovers (e.g. 50/200 "golden cross") are widely-used signals.
//!
//! # Default colour
//!
//! Blue from [`palette::BLUE`](crate::studies::palette::BLUE).
//!
//! # Example
//!
//! ```rust
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{SMA, Indicator, IndicatorValue};
//!
//! let mut sma = SMA::new(20);
//! sma.calculate(&bars);
//! // The first 19 values are warmup.
//! assert!(sma.values().to_rows()[..19].iter().all(|v| matches!(v, IndicatorValue::None)));
//! assert!(matches!(sma.values().to_rows()[19], IndicatorValue::Single(_)));
//! ```

use super::smoothing::{SMOOTHING_COLORS, Smoothed, SmoothingType};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{Stepper, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;
use std::collections::VecDeque;

type SmoothedSma = Stepper<(VecDeque<f64>, Smoothed)>;

/// Simple Moving Average indicator.
///
/// Computes the arithmetic mean of closing prices over the last `period`
/// finite closes. This is an overlay indicator (drawn on the price chart).
#[derive(Clone, Debug)]
pub struct SMA {
    period: usize,
    values: IndicatorValues,
    smoothed: Option<Box<SmoothedSma>>,
    color: Color32,
    smoothing: SmoothingType,
    smoothing_length: usize,
    smoothing_deviation: f64,
    smoothing_colors: [Color32; 3],
    visible: bool,
}

impl SMA {
    /// Create a new SMA indicator.
    ///
    /// # Arguments
    /// * `period` -- The number of bars in the averaging window (e.g. 20, 50, 200).
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            values: IndicatorValues::new(),
            smoothed: None,
            color: palette::BLUE,
            smoothing: SmoothingType::None,
            smoothing_length: 14,
            smoothing_deviation: 2.0,
            smoothing_colors: SMOOTHING_COLORS,
            visible: true,
        }
    }

    /// Set a custom line colour (builder pattern).
    pub fn with_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for SMA {
    fn default() -> Self {
        Self::new(9)
    }
}

/// The mean of the last `period` finite closes up to bar `i`, NaN when bar `i` has no finite
/// close or fewer than `period` finite closes exist. Out of line so the loop over windows
/// without missing values keeps its code.
#[cold]
#[inline(never)]
fn mean_of_last_finite(data: &[Bar], i: usize, period: usize) -> f64 {
    if !data[i].close.is_finite() {
        return f64::NAN;
    }
    let start = usable_behind(period - 1, |bar| bar.close.is_finite())(data, i);
    let closes = data[start..=i]
        .iter()
        .map(|bar| bar.close)
        .filter(|close| close.is_finite());
    if closes.clone().count() < period {
        return f64::NAN;
    }
    closes.sum::<f64>() / period as f64
}

impl Indicator for SMA {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    fn offset_range(&self) -> std::ops::RangeInclusive<i32> {
        -500..=500
    }

    // The smoothing average and its bands stay on the bars they are calculated on.
    fn moves_with_offset(&self, line: usize) -> bool {
        line == 0
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("Length", 1, usize::MAX),
        smoothing: choice("Smoothing", SmoothingType::ALL),
        smoothing_length: length("Smoothing length", 1, usize::MAX)
            if smoothing in SmoothingType::WITH_LENGTH,
        smoothing_deviation: number("BB StdDev", 0.001, 50.0, 0.5)
            if smoothing in SmoothingType::WITH_BANDS
    ; changed => {
        if changed == "smoothing" {
            self.values.clear();
        }
    });

    fn name(&self) -> &str {
        "SMA"
    }

    fn desc(&self) -> &str {
        "Simple Moving Average - Avg price over N periods"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        if self.smoothing == SmoothingType::None {
            self.smoothed = None;
            let period = self.period;
            self.values.truncate(from.min(data.len()));
            for i in self.values.len()..data.len() {
                self.values.push(if i + 1 < period {
                    IndicatorValue::None
                } else {
                    // Summed afresh each bar so long series do not accumulate rounding drift.
                    let sum = data[i + 1 - period..=i]
                        .iter()
                        .map(|b| b.close)
                        .sum::<f64>();
                    IndicatorValue::Single(if sum.is_finite() {
                        sum / period as f64
                    } else {
                        mean_of_last_finite(data, i, period)
                    })
                });
            }
            return;
        }
        let (period, kind, length, deviation) = (
            self.period,
            self.smoothing,
            self.smoothing_length,
            self.smoothing_deviation,
        );
        self.smoothed.get_or_insert_with(Default::default).run(
            data,
            from,
            &mut self.values,
            |(window, smoothed), bar| {
                // A bar without a finite close has no value and stays out of the window.
                if !bar.close.is_finite() {
                    return IndicatorValue::None;
                }
                window.push_back(bar.close);
                if window.len() > period {
                    window.pop_front();
                }
                if window.len() < period {
                    return IndicatorValue::None;
                }
                // Sum each window in source order to avoid accumulated rounding drift.
                let mean = window.iter().sum::<f64>() / period as f64;
                if !mean.is_finite() {
                    return IndicatorValue::None;
                }
                smoothed.next(kind, length, deviation, mean, bar.volume)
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
        let [average, upper, lower] = self.smoothing_colors;
        vec![self.color, average, upper, lower]
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        let [average, upper, lower] = self.smoothing_colors;
        crate::studies::PlotStyle {
            color: [self.color, average, upper, lower]
                .get(line)
                .copied()
                .unwrap_or(Color32::WHITE),
            width: self.line_style(line).width,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Line,
            visible: true,
        }
    }

    fn fills(&self) -> Vec<crate::studies::StudyFill> {
        self.smoothing.fills()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.color = colors[0];
            for (slot, color) in self.smoothing_colors.iter_mut().zip(&colors[1..]) {
                *slot = *color;
            }
        }
    }

    fn is_overlay(&self) -> bool {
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

    fn line_count(&self) -> usize {
        1 + self.smoothing.lines()
    }

    fn line_names(&self) -> Vec<String> {
        let mut names = vec![format!("SMA({})", self.period)];
        names.extend(self.smoothing.line_names("SMA-based MA"));
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    /// Each bar averages the last `period` finite closes and a bar without one has no value; a
    /// full calculation, appends one bar at a time and a correction of a bar agree, with
    /// smoothing off and on.
    #[test]
    fn means_of_the_last_period_finite_closes() {
        use crate::studies::InputValue;
        let nan = f64::NAN;
        type Row<'a> = (
            usize,
            &'a [f64],
            &'a [Option<f64>],
            (usize, f64),
            &'a [Option<f64>],
        );
        let rows: [Row; 3] = [
            (
                5,
                &[11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0],
                &[None, None, None, None, Some(13.0), Some(14.0), Some(15.0)],
                (6, 22.0),
                &[None, None, None, None, Some(13.0), Some(14.0), Some(16.0)],
            ),
            (
                3,
                &[1.0, 2.0, 3.0, nan, 5.0, 6.0],
                &[
                    None,
                    None,
                    Some(2.0),
                    None,
                    Some(10.0 / 3.0),
                    Some(14.0 / 3.0),
                ],
                (3, 4.0),
                &[None, None, Some(2.0), Some(3.0), Some(4.0), Some(5.0)],
            ),
            (
                2,
                &[1.0, nan, 2.0, 5.0],
                &[None, None, Some(1.5), Some(3.5)],
                (1, 3.0),
                &[None, Some(2.0), Some(2.5), Some(3.5)],
            ),
        ];
        let start = Utc::now();
        let bar = |i: usize, c: f64| {
            let time = start + Duration::minutes(i as i64);
            if c.is_nan() {
                Bar::whitespace(time)
            } else {
                Bar::new(time, c, c, c, c, 1.0)
            }
        };
        for (period, closes, want, (fixed, close), want_after) in rows {
            let bars: Vec<Bar> = closes.iter().enumerate().map(|(i, &c)| bar(i, c)).collect();
            let mut corrected = bars.clone();
            corrected[fixed] = bar(fixed, close);
            for smoothing in [None, Some(InputValue::Choice(1))] {
                let new = || {
                    let mut sma = SMA::new(period);
                    if let Some(kind) = smoothing.clone() {
                        sma.set_input("smoothing", kind).unwrap();
                    }
                    sma
                };
                let line = |sma: &SMA| -> Vec<Option<f64>> {
                    (0..closes.len())
                        .map(|i| sma.values().value(0, i))
                        .collect()
                };
                let case = format!("period {period}, closes {closes:?}, smoothing {smoothing:?}");
                let mut full = new();
                full.calculate(&bars);
                assert_eq!(line(&full), want, "calculate: {case}");
                let mut live = new();
                for k in 0..bars.len() {
                    live.update(&bars[..=k], k);
                }
                assert_eq!(line(&live), want, "appends: {case}");
                live.update(&corrected, fixed);
                assert_eq!(line(&live), want_after, "correction of bar {fixed}: {case}");
            }
        }
    }
}
