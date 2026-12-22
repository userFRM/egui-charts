use super::smoothing::Smoothing;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// How [`KlingerOscillator`] weighs each bar's volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum KlingerMethod {
    /// The bar's volume, positive when its typical price, (high + low + close) / 3, is unchanged
    /// or higher than the previous bar's, and negative when it is lower. Typical prices within
    /// 1e-10 of each other count as unchanged, and the first bar counts as lower.
    #[default]
    SignedVolume,
    /// Stephen J. Klinger's 1997 volume force. Studies saved before the Method input existed
    /// restore with it.
    VolumeForce,
}

impl KlingerMethod {
    /// The label study inputs show for this choice.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SignedVolume => "Signed volume",
            Self::VolumeForce => "Volume force",
        }
    }
}

/// Klinger Volume Oscillator: the short minus the long exponential average of each bar's
/// weighted volume, with an exponential average of the result as its signal line.
///
/// With [`KlingerMethod::SignedVolume`], the default, a bar's volume counts positive when its
/// typical price, (high + low + close) / 3, is unchanged or higher than the previous bar's and
/// negative when it is lower. Typical prices within 1e-10 of each other count as unchanged, and
/// the first bar counts as lower, so the oscillator starts on bar `long - 1`.
///
/// With [`KlingerMethod::VolumeForce`], volume is weighted by the volume force of Stephen J.
/// Klinger, "Identifying Trends With Volume Analysis", Technical Analysis of Stocks & Commodities,
/// V.15:12 (December 1997). The trend is up when a bar's high + low + close is above the previous
/// bar's sum, down when it is below, and unchanged when the sums are equal. `dm` is the bar's
/// range and `cm` the cumulative range of the current trend: the previous `cm` plus `dm` while
/// the trend continues, the previous bar's `dm` plus `dm` when it changes. The volume force is
/// `volume * |2 * (dm / cm - 1)| * trend * 100`. There is no trend, and so no volume force,
/// until a bar's sum first differs from the bar before. On that first trend bar `cm` is the
/// bar's `dm`, and a bar with `cm = 0` has a volume force of 0.
///
/// Each exponential average starts at the mean of its first `n` inputs. A bar with a non-finite
/// high, low, close or volume has no value and is skipped. Values are `None` until the
/// oscillator exists, then `[oscillator, signal]`, with the signal NaN until it exists.
#[derive(Clone, Debug)]
pub struct KlingerOscillator {
    /// Short EMA period (typically 34)
    short_period: usize,
    /// Long EMA period (typically 55)
    long_period: usize,
    /// Signal line period (typically 13)
    signal_period: usize,
    volume_method: KlingerMethod,
    values: IndicatorValues,
    stepper: Stepper<State>,
    /// Colors: [Klinger, Signal]
    colors: Vec<Color32>,
    visible: bool,
}

#[derive(Clone, Debug, Default)]
struct State {
    previous: Option<[f64; 3]>,
    trend: f64,
    cm: f64,
    ema: [Smoothing; 3],
}

impl KlingerOscillator {
    /// Create with short EMA 34, long EMA 55 and signal EMA 13.
    pub fn new() -> Self {
        Self {
            short_period: 34,
            long_period: 55,
            signal_period: 13,
            volume_method: KlingerMethod::default(),
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: vec![
                palette::BLUE,       // Klinger
                palette::DARK_GREEN, // Signal
            ],
            visible: true,
        }
    }

    /// Set the short, long and signal EMA periods in bars, each at least one.
    pub fn with_periods(mut self, short: usize, long: usize, signal: usize) -> Self {
        self.short_period = short.max(1);
        self.long_period = long.max(1);
        self.signal_period = signal.max(1);
        self
    }

    /// Set how each bar's volume is weighed; [`KlingerMethod::SignedVolume`] by default.
    pub fn with_method(mut self, method: KlingerMethod) -> Self {
        self.volume_method = method;
        self
    }

    /// Set plot colors in the order returned by [`Indicator::line_names`].
    pub fn with_colors(mut self, colors: Vec<Color32>) -> Self {
        self.colors = colors;
        self
    }
}

impl Default for KlingerOscillator {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for KlingerOscillator {
    crate::studies::inputs::study_inputs!(self;
        short_period: length("Short period", 1, usize::MAX),
        long_period: length("Long period", 1, usize::MAX),
        signal_period: length("Signal period", 1, usize::MAX),
        volume_method: choice("Method", [KlingerMethod::SignedVolume, KlingerMethod::VolumeForce])
    ; {});

    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Volume
    }

    fn name(&self) -> &str {
        "Klinger"
    }

    fn desc(&self) -> &str {
        "Klinger Volume Oscillator - Long-term money flow trend"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let method = self.volume_method;
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if ![bar.high, bar.low, bar.close, bar.volume]
                    .iter()
                    .all(|x| x.is_finite())
                {
                    return IndicatorValue::None;
                }
                let previous = state.previous.replace([bar.high, bar.low, bar.close]);
                let input = match method {
                    KlingerMethod::SignedVolume => {
                        let typical = |[high, low, close]: [f64; 3]| (high + low + close) / 3.0;
                        // An unchanged typical price, within the usual 1e-10, counts as rising;
                        // the first bar has none to compare with and counts as falling.
                        let rising = previous.is_some_and(|previous| {
                            typical([bar.high, bar.low, bar.close]) - typical(previous) >= -1e-10
                        });
                        if rising { bar.volume } else { -bar.volume }
                    }
                    KlingerMethod::VolumeForce => {
                        let Some(previous) = previous else {
                            return IndicatorValue::None;
                        };
                        let sum = bar.high + bar.low + bar.close;
                        let previous_sum = previous[0] + previous[1] + previous[2];
                        let trend = if sum > previous_sum {
                            1.0
                        } else if sum < previous_sum {
                            -1.0
                        } else {
                            state.trend
                        };
                        if trend == 0.0 {
                            return IndicatorValue::None;
                        }
                        let dm = bar.high - bar.low;
                        state.cm = if state.trend == 0.0 {
                            dm
                        } else if trend == state.trend {
                            state.cm + dm
                        } else {
                            previous[0] - previous[1] + dm
                        };
                        state.trend = trend;
                        if state.cm == 0.0 {
                            0.0
                        } else {
                            bar.volume * (2.0 * (dm / state.cm - 1.0)).abs() * trend * 100.0
                        }
                    }
                };
                let short = state.ema[0].next(
                    input,
                    self.short_period,
                    2.0 / (self.short_period as f64 + 1.0),
                );
                let long = state.ema[1].next(
                    input,
                    self.long_period,
                    2.0 / (self.long_period as f64 + 1.0),
                );
                let kvo = short - long;
                let signal = state.ema[2].next(
                    kvo,
                    self.signal_period,
                    2.0 / (self.signal_period as f64 + 1.0),
                );
                if kvo.is_nan() {
                    IndicatorValue::None
                } else {
                    IndicatorValue::Multiple(vec![kvo, signal])
                }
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
        if colors.len() >= 2 {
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

    fn line_count(&self) -> usize {
        2
    }

    fn draws_only_plots(&self) -> bool {
        true
    }

    fn line_names(&self) -> Vec<String> {
        vec![
            format!("KVO({},{})", self.short_period, self.long_period),
            format!("Signal({})", self.signal_period),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn make_bar(high: f64, low: f64, close: f64, volume: f64) -> Bar {
        Bar {
            time: Utc::now(),
            open: (high + low) / 2.0,
            high,
            low,
            close,
            volume,
            colors: None,
            payload: None,
        }
    }

    /// Pins [`KlingerMethod::VolumeForce`]: expected values follow Stephen J. Klinger,
    /// "Identifying Trends With Volume Analysis", Technical Analysis of Stocks & Commodities,
    /// V.15:12 (December 1997), computed independently with this file's EMA seeding (the mean of
    /// the first `n` inputs).
    #[test]
    fn matches_klingers_definition() {
        let mut data: Vec<Bar> = (0..80)
            .map(|i| {
                let close = 100.0 + ((7 * i) % 11) as f64 * 0.5 + 0.25 * i as f64;
                make_bar(
                    close + 1.0 + (i % 3) as f64 * 0.5,
                    close - 1.0 - (i % 2) as f64 * 0.5,
                    close,
                    1000.0 + 250.0 * (i % 4) as f64,
                )
            })
            .collect();
        // No range on bars 0 and 1 gives cm = 0 on the first trend bar; bar 40 repeats the prices of
        // bar 39, whose trend is up, so equal sums must keep that trend.
        for bar in &mut data[..2] {
            bar.high = bar.close;
            bar.low = bar.close;
        }
        data[40] = Bar {
            volume: data[40].volume,
            ..data[39].clone()
        };

        // (KVO, signal) for bars 55 to 79; the trend flips many times along the series.
        let expected = [
            (-7848.617481565998, f64::NAN),
            (-4339.64602772666, f64::NAN),
            (-6205.425115696111, f64::NAN),
            (-1752.73323152573, f64::NAN),
            (-4040.127175139147, f64::NAN),
            (-6200.828960250648, f64::NAN),
            (-2795.50613638723, f64::NAN),
            (-5050.879964616739, f64::NAN),
            (-9170.953041291119, f64::NAN),
            (-5461.165195491776, f64::NAN),
            (-6452.141418963016, f64::NAN),
            (-9929.238900876226, f64::NAN),
            (-5248.866838205729, -5730.471499056624),
            (-6125.694142781424, -5786.931876731596),
            (-1845.4547310008347, -5223.863713055774),
            (-4086.5283414884398, -5061.387231403298),
            (-7313.215017025366, -5383.076915063593),
            (-3092.9035000634976, -5055.9092843492945),
            (-4119.682994057504, -4922.162671450468),
            (-6919.806629935592, -5207.540379805487),
            (-1342.7450352586602, -4655.42675915594),
            (-2503.1976252211534, -4347.965454308113),
            (-4561.556968612778, -4378.478527780208),
            (818.4952172891135, -3636.05370705602),
            (-1382.6286621873223, -3314.135843503349),
        ];

        let mut klinger = KlingerOscillator::new().with_method(KlingerMethod::VolumeForce);
        klinger.calculate(&data);

        let values = klinger.values().to_rows();
        assert_eq!(values.len(), 80);
        assert!(
            values[..55]
                .iter()
                .all(|v| matches!(v, IndicatorValue::None))
        );
        let close = |x: f64, y: f64| (x.is_nan() && y.is_nan()) || (x - y).abs() <= 1e-9 * y.abs();
        for (offset, &(kvo, signal)) in expected.iter().enumerate() {
            let bar = 55 + offset;
            match &values[bar] {
                IndicatorValue::Multiple(v) => {
                    assert_eq!(v.len(), 2, "bar {bar}");
                    assert!(close(v[0], kvo), "bar {bar} KVO: {} != {kvo}", v[0]);
                    assert!(
                        close(v[1], signal),
                        "bar {bar} signal: {} != {signal}",
                        v[1]
                    );
                }
                other => panic!("bar {bar}: expected two lines, got {other:?}"),
            }
        }
        assert_eq!(klinger.line_count(), 2);

        // A bar with a non-finite price has no value; the study carries on after it.
        data[60].high = f64::NAN;
        klinger.calculate(&data);
        assert!(matches!(
            klinger.values().to_rows()[60],
            IndicatorValue::None
        ));
        assert!(klinger.values().to_rows()[61..].iter().all(|v| matches!(
            v,
            IndicatorValue::Multiple(l) if l[0].is_finite()
        )));

        // One bar short of 55 volume force values: no oscillator yet.
        klinger.calculate(&data[..55]);
        assert!(
            klinger
                .values()
                .to_rows()
                .iter()
                .all(|v| matches!(v, IndicatorValue::None))
        );
    }

    #[test]
    fn signed_volume_counts_unchanged_typical_prices_as_rising() {
        let data = [
            make_bar(0.6, 0.2, 0.4, 2.0),
            make_bar(0.7, 0.1, 0.4, 4.0),
            make_bar(0.7, 0.1, 0.3, 6.0),
            make_bar(0.7, 0.1, 0.3, 8.0),
        ];
        let mut klinger = KlingerOscillator::new().with_periods(1, 2, 1);
        klinger.calculate(&data);

        let rows = klinger.values().to_rows();
        assert!(matches!(rows[0], IndicatorValue::None));
        let expected = [3.0, -7.0 / 3.0, 35.0 / 9.0];
        for (offset, &want) in expected.iter().enumerate() {
            let bar = 1 + offset;
            match &rows[bar] {
                IndicatorValue::Multiple(values) => {
                    assert_eq!(values.len(), 2, "bar {bar}");
                    for (line, &got) in values.iter().enumerate() {
                        assert!(
                            (got - want).abs() <= 1e-12 * want.abs(),
                            "bar {bar} line {line}: {got} != {want}"
                        );
                    }
                }
                other => panic!("bar {bar}: expected two lines, got {other:?}"),
            }
        }
    }
}
