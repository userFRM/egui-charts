use super::price_oscillator::{Mean, OscillatorAverage, percentage_oscillator};
use crate::model::Bar;
use crate::studies::IndicatorValues;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue};
use egui::Color32;

/// Percentage Volume Oscillator (PVO): the [`PriceOscillator`](super::PriceOscillator)
/// computed from volume instead of close.
///
/// - PVO = 100 * (MA(volume, short) - MA(volume, long)) / MA(volume, long).
/// - Signal = MA(PVO, signal length), computed only over the bars where the PVO is defined.
///   An exponential average is seeded with the mean of its first `signal` values; a simple one
///   is the mean of the last `signal` values.
/// - Histogram = PVO - signal.
///
/// MA is exponential by default; the oscillator's averages and the signal line each choose an
/// [`OscillatorAverage`] independently. With lengths 12, 26 and 9 a bar has no value before
/// bar 25, the PVO alone on bars 25 to 32, and all three lines from bar 33, under either
/// formula. A bar with a non-finite volume has no value and is skipped by the averages.
/// The pane draws a dashed zero line, as MACD does.
///
/// The histogram is teal above zero and red below, with lighter tints where it falls above zero
/// or rises below it. Each of the four states has its own colour in the Style tab; a flat or
/// first column counts as falling.
#[derive(Clone, Debug)]
pub struct PercentageVolumeOscillator {
    short_period: usize,
    long_period: usize,
    signal_period: usize,
    oscillator_average: OscillatorAverage,
    signal_average: OscillatorAverage,
    values: IndicatorValues,
    stepper: Stepper<[Mean; 3]>,
    /// Line, signal, then the histogram's four state colours.
    colors: Vec<Color32>,
    visible: bool,
}

impl PercentageVolumeOscillator {
    /// Create with `short_period`, `long_period`, `signal_period` in bars, each clamped to at
    /// least one.
    pub fn new(short_period: usize, long_period: usize, signal_period: usize) -> Self {
        Self {
            short_period: short_period.max(1),
            long_period: long_period.max(1),
            signal_period: signal_period.max(1),
            oscillator_average: OscillatorAverage::Exponential,
            signal_average: OscillatorAverage::Exponential,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: vec![
                palette::BLUE,   // PVO
                palette::ORANGE, // Signal
                palette::HISTOGRAM_TEAL,
                palette::LIGHT_TEAL,
                palette::HISTOGRAM_RED,
                palette::LIGHT_RED, // Histogram
            ],
            visible: true,
        }
    }

    /// Choose the formula of the short and long averages and of the signal line.
    pub fn with_averages(
        mut self,
        oscillator: OscillatorAverage,
        signal: OscillatorAverage,
    ) -> Self {
        self.oscillator_average = oscillator;
        self.signal_average = signal;
        self
    }

    /// Set the line, signal and histogram colours in the order of [`Indicator::colors`]: three to
    /// five colours paint every histogram column in the third, six give its four states in the
    /// order rising and falling above zero, falling and rising below it.
    pub fn with_colors(mut self, colors: Vec<Color32>) -> Self {
        self.set_colors(colors);
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for PercentageVolumeOscillator {
    fn default() -> Self {
        Self::new(12, 26, 9)
    }
}

impl Indicator for PercentageVolumeOscillator {
    crate::studies::inputs::study_inputs!(self;
        short_period: length("Short period", 1, usize::MAX),
        long_period: length("Long period", 1, usize::MAX),
        signal_period: length("Signal period", 1, usize::MAX),
        oscillator_average: choice("Oscillator MA", [OscillatorAverage::Exponential, OscillatorAverage::Simple]),
        signal_average: choice("Signal MA", [OscillatorAverage::Exponential, OscillatorAverage::Simple])
    ; {});

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        if line != 2 {
            return None;
        }
        super::macd::histogram_color(&self.values, bar, &self.colors[2..])
    }

    fn plot_variants(&self, line: usize) -> Vec<crate::studies::PlotVariant> {
        super::macd::histogram_variants(line, &self.colors[3..])
    }

    fn plot_variant(&self, line: usize, bar: usize) -> Option<usize> {
        super::macd::histogram_variant(&self.values, line, bar)
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: if line == 2 {
                crate::studies::PlotType::Columns
            } else {
                crate::studies::PlotType::Line
            },
            visible: true,
        }
    }

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Percent
    }

    fn name(&self) -> &str {
        "PVO"
    }

    fn desc(&self) -> &str {
        "Percentage Volume Oscillator - Percentage difference between volume EMAs"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if !bar.volume.is_finite() {
                    return IndicatorValue::None;
                }
                percentage_oscillator(
                    state,
                    bar.volume,
                    [self.short_period, self.long_period, self.signal_period],
                    [self.oscillator_average, self.signal_average],
                )
            });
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
        if colors.len() >= 3 {
            self.colors = colors;
            if self.colors.len() < 6 {
                self.colors.truncate(3);
            }
            self.colors.resize(6, self.colors[2]);
        } else {
            for (stored, color) in self.colors.iter_mut().zip(colors) {
                *stored = color;
            }
        }
    }

    fn set_color(&mut self, line: usize, color: Color32) {
        match line {
            0 | 1 => self.colors[line] = color,
            2 => self.colors[2..].fill(color),
            _ => {}
        }
    }

    fn is_overlay(&self) -> bool {
        false
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![(0.0, palette::MUTED.gamma_multiply_u8(128), "Zero Line")],
            ..Default::default()
        }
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
        3
    }

    fn draws_only_plots(&self) -> bool {
        true
    }

    fn line_names(&self) -> Vec<String> {
        vec![
            format!("PVO({},{})", self.short_period, self.long_period),
            format!("Signal({})", self.signal_period),
            "Histogram".to_string(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand SMA(2) volumes are 11.5,12,13.5 and SMA(3) are 11,12,38/3.
    /// PVO = 100*(short-long)/long gives 50/11,0,125/19. EMA(2) signal
    /// seeds at 25/11, then adds 2/3 of the step to 125/19, giving 1075/209.
    #[test]
    fn chosen_averages_apply_to_volume() {
        let data: Vec<Bar> = [10.0, 12.0, 11.0, 13.0, 14.0]
            .into_iter()
            .map(|v| Bar::new(chrono::Utc::now(), 100.0, 100.0, 100.0, 100.0, v))
            .collect();
        let mut pvo = PercentageVolumeOscillator::new(2, 3, 2)
            .with_averages(OscillatorAverage::Simple, OscillatorAverage::Exponential);
        pvo.calculate(&data);
        for (bar, expected) in [
            (2, [Some(50.0 / 11.0), None, None]),
            (3, [Some(0.0), Some(25.0 / 11.0), Some(-25.0 / 11.0)]),
            (
                4,
                [
                    Some(125.0 / 19.0),
                    Some(1075.0 / 209.0),
                    Some(300.0 / 209.0),
                ],
            ),
        ] {
            for (line, want) in expected.into_iter().enumerate() {
                let got = pvo.values().value(line, bar);
                match want {
                    Some(want) => assert!(
                        (got.unwrap() - want).abs() < 1e-12,
                        "line {line}, bar {bar}: {got:?}"
                    ),
                    None => assert_eq!(got, None, "line {line}, bar {bar}"),
                }
            }
        }
    }
}
