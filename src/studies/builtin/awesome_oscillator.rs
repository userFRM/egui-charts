//! Awesome Oscillator (AO) Indicator
//!
//! Developed by Bill Williams, the Awesome Oscillator measures market momentum
//! by comparing recent market momentum to a larger time frame.
//!
//! # Formula
//! AO = SMA(median_price, 5) - SMA(median_price, 34)
//! Where median_price = (high + low) / 2
//!
//! Drawn as columns: a bar at or below the one before it takes the falling colour, the others
//! the rising one. Histogram remains available with its own falling width.
//!
//! # Interpretation
//! - AO > 0: Bullish momentum
//! - AO < 0: Bearish momentum
//! - Zero line crossovers signal momentum shifts
//! - Twin peaks (divergence) signals
//! - Saucer signals (3-bar pattern)
//!
//! # Example
//! ```
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{AwesomeOscillator, Indicator};
//!
//! let mut ao = AwesomeOscillator::new(5, 34);
//! ao.calculate(&bars);
//! ```

use crate::model::Bar;
use crate::studies::stepper::update_window;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Awesome Oscillator indicator
#[derive(Clone, Debug)]
pub struct AwesomeOscillator {
    fast_period: usize,
    slow_period: usize,
    values: IndicatorValues,
    positive_color: Color32,
    negative_color: Color32,
    visible: bool,
}

impl AwesomeOscillator {
    /// Create a new Awesome Oscillator
    ///
    /// # Arguments
    /// * `fast_period` - Fast SMA period (typically 5)
    /// * `slow_period` - Slow SMA period (typically 34)
    pub fn new(fast_period: usize, slow_period: usize) -> Self {
        Self {
            fast_period: fast_period.max(1),
            slow_period: slow_period.max(1),
            values: IndicatorValues::new(),
            positive_color: crate::studies::palette::DEEP_TEAL,
            negative_color: crate::studies::palette::BRIGHT_RED,
            visible: true,
        }
    }

    /// Set colours for increasing and decreasing oscillator values
    pub fn with_colors(mut self, positive: Color32, negative: Color32) -> Self {
        self.positive_color = positive;
        self.negative_color = negative;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for AwesomeOscillator {
    fn default() -> Self {
        Self::new(5, 34)
    }
}

impl AwesomeOscillator {
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::new();

        if data.is_empty() {
            return values;
        }

        let min_period = self.slow_period.max(self.fast_period);

        // Calculate median prices (HL/2)
        let median_prices: Vec<f64> = data.iter().map(|b| (b.high + b.low) / 2.0).collect();

        for i in 0..data.len() {
            if i < min_period - 1 {
                values.push(IndicatorValue::None);
                continue;
            }

            // Calculate fast SMA of median prices
            let fast_start = i + 1 - self.fast_period;
            let fast_sma: f64 =
                median_prices[fast_start..=i].iter().sum::<f64>() / self.fast_period as f64;

            // Calculate slow SMA of median prices
            let slow_start = i + 1 - self.slow_period;
            let slow_sma: f64 =
                median_prices[slow_start..=i].iter().sum::<f64>() / self.slow_period as f64;

            // AO = Fast SMA - Slow SMA
            let ao = fast_sma - slow_sma;
            values.push(IndicatorValue::Single(ao));
        }
        values
    }
}

impl Indicator for AwesomeOscillator {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::HL2,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        fast_period: length("Fast period", 1, usize::MAX),
        slow_period: length("Slow period", 1, usize::MAX)
    ; {});

    fn plot_style(&self, _line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.positive_color,
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Columns,
            visible: true,
        }
    }

    fn plot_color(&self, _line: usize, bar: usize) -> Option<Color32> {
        self.values.value(0, bar)?;
        Some(if self.plot_variant(0, bar).is_some() {
            self.negative_color
        } else {
            self.positive_color
        })
    }

    fn plot_variants(&self, _line: usize) -> Vec<crate::studies::PlotVariant> {
        vec![crate::studies::PlotVariant::new(
            "Decreasing bars",
            self.negative_color,
        )]
    }

    fn plot_variant(&self, _line: usize, bar: usize) -> Option<usize> {
        let value = self.values.value(0, bar)?;
        let previous = self.values.value(0, bar.checked_sub(1)?)?;
        (value <= previous).then_some(0)
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn name(&self) -> &str {
        "AO"
    }

    fn desc(&self) -> &str {
        "Awesome Oscillator - Market momentum indicator"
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
            |_data, from| from.saturating_sub(self.fast_period.max(self.slow_period) - 1),
            |data| self.compute(data),
        );
        self.values = values;
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn alert_conditions(&self) -> Vec<String> {
        ["Changes to increasing bars", "Changes to decreasing bars"]
            .map(str::to_owned)
            .into()
    }

    /// Changes to increasing bars holds where the bar to bar change becomes positive (above 0 after
    /// a change at or below 0), and Changes to decreasing bars where it becomes negative (below 0
    /// after a change at or above 0). A flat bar is neither.
    fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
        let value = self.values.value(0, bar)?;
        let previous = self.values.value(0, bar.checked_sub(1)?)?;
        let before = self.values.value(0, bar.checked_sub(2)?)?;
        let (change, prior) = (value - previous, previous - before);
        match condition {
            0 => Some(change > 0.0 && prior <= 0.0),
            1 => Some(change < 0.0 && prior >= 0.0),
            _ => None,
        }
    }

    fn alert_condition_message(&self, condition: usize) -> Option<String> {
        match condition {
            0 => Some("Awesome Oscillator turned green".to_owned()),
            1 => Some("Awesome Oscillator turned red".to_owned()),
            _ => None,
        }
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.positive_color, self.negative_color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.positive_color = colors[0];
        }
        if colors.len() > 1 {
            self.negative_color = colors[1];
        }
    }

    fn is_overlay(&self) -> bool {
        false // AO is a separate column pane
    }

    fn line_count(&self) -> usize {
        1 // Single series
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
        vec![format!("AO({}, {})", self.fast_period, self.slow_period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two conditions follow the sign of the bar to bar change, so a flat bar is no change,
    /// and each starts its alert with a message naming the new colour.
    #[test]
    fn colour_change_alerts_follow_the_sign_of_the_bar_to_bar_change() {
        // Medians and, per condition (increasing, decreasing), the result on each bar. With Fast
        // 1 and Slow 2, AO is half the change of the median.
        type Row = ([f64; 6], [[Option<bool>; 6]; 2]);
        let rows: [Row; 2] = [
            // AO -, 0, 1, 1, 0, -1: changes +1, 0, -1, -1 from bar 2.
            (
                [100.0, 100.0, 102.0, 104.0, 104.0, 102.0],
                [
                    [None, None, None, Some(false), Some(false), Some(false)],
                    [None, None, None, Some(false), Some(true), Some(false)],
                ],
            ),
            // AO -, 0, -1, -1, 0, 1: changes -1, 0, +1, +1 from bar 2.
            (
                [104.0, 104.0, 102.0, 100.0, 100.0, 102.0],
                [
                    [None, None, None, Some(false), Some(true), Some(false)],
                    [None, None, None, Some(false), Some(false), Some(false)],
                ],
            ),
        ];
        for (medians, expected) in rows {
            let bars: Vec<_> = medians
                .into_iter()
                .enumerate()
                .map(|(i, m)| {
                    Bar::new(
                        chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64),
                        m,
                        m + 1.0,
                        m - 1.0,
                        m,
                        1.0,
                    )
                })
                .collect();
            let mut ao = AwesomeOscillator::new(1, 2);
            ao.calculate(&bars);
            for (condition, expected) in expected.iter().enumerate() {
                let actual: Vec<_> = (0..bars.len())
                    .map(|bar| ao.alert_condition(condition, bar))
                    .collect();
                assert_eq!(actual, expected, "{medians:?}, condition {condition}");
            }
            assert_eq!(ao.alert_condition(2, 4), None);
        }
        let ao = AwesomeOscillator::default();
        assert_eq!(
            ao.alert_condition_message(0).as_deref(),
            Some("Awesome Oscillator turned green")
        );
        assert_eq!(
            ao.alert_condition_message(1).as_deref(),
            Some("Awesome Oscillator turned red")
        );
        assert_eq!(ao.alert_condition_message(2), None);
    }
}
