use super::smoothing::{SMOOTHING_COLORS, Smoothed, SmoothingType};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::Stepper;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;
use std::collections::VecDeque;

/// Rank Correlation Index (Spearman) - rank correlation of prices vs time index
/// over a rolling window, scaled to [-100, 100].
///
/// The pane draws dashed levels at 80, 0 and -80 and fills the band between the outer two. The
/// smoothing inputs add an average of the index, with bands for the band type, as they do for
/// RSI. [`Default`] is a lookback of 10 with a 14-bar SMA of the index; [`new`](Self::new) stays
/// without the average, so its values remain single numbers.
/// The first value is on bar `length`, the bar after the first full window; the average starts
/// from it.
#[derive(Clone, Debug)]
pub struct RankCorrelationIndex {
    period: usize,
    smoothing: SmoothingType,
    smoothing_length: usize,
    smoothing_deviation: f64,
    /// Wait for the next bar after the first full window; the ribbon reads that window too.
    late_start: bool,
    values: IndicatorValues,
    stepper: Stepper<Rolling>,
    colors: Vec<Color32>,
    visible: bool,
}

/// The closes of the last `period` bars with a finite close, and the average of the index.
#[derive(Clone, Debug, Default)]
struct Rolling {
    window: VecDeque<f64>,
    smoothed: Smoothed,
}

impl RankCorrelationIndex {
    /// Create with a lookback of `period` bars, raised to at least 1. A lookback of 1 has no
    /// value on any bar, as a single close has no rank correlation.
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            smoothing: SmoothingType::None,
            smoothing_length: 14,
            smoothing_deviation: 2.0,
            late_start: true,
            values: IndicatorValues::new(),
            stepper: Stepper::default(),
            colors: [palette::LIGHT_BLUE]
                .into_iter()
                .chain(SMOOTHING_COLORS)
                .collect(),
            visible: true,
        }
    }

    /// Read from the first full window, one bar before the standalone study starts.
    pub(super) fn with_first_window(mut self) -> Self {
        self.late_start = false;
        self
    }

    /// Fill average ranks for ties, reusing the sorting and output buffers.
    fn rank(closes: &VecDeque<f64>, indexed: &mut Vec<(usize, f64)>, ranks: &mut [f64]) {
        indexed.clear();
        indexed.extend(closes.iter().copied().enumerate());
        indexed.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let mut i = 0;
        while i < indexed.len() {
            let mut end = i + 1;
            while end < indexed.len() && indexed[end].1 == indexed[i].1 {
                end += 1;
            }
            let rank = (i + end + 1) as f64 / 2.0;
            for &(at, _) in &indexed[i..end] {
                ranks[at] = rank;
            }
            i = end;
        }
    }
}

impl Default for RankCorrelationIndex {
    fn default() -> Self {
        Self {
            smoothing: SmoothingType::Sma,
            ..Self::new(10)
        }
    }
}

impl Indicator for RankCorrelationIndex {
    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        period: length("RCI Length", 1, usize::MAX),
        smoothing: choice("Smoothing", SmoothingType::ALL),
        smoothing_length: length("Smoothing length", 1, usize::MAX)
            if smoothing in SmoothingType::WITH_LENGTH,
        smoothing_deviation: number("BB StdDev", 0.001, 50.0, 0.5)
            if smoothing in SmoothingType::WITH_BANDS
    ; {});

    fn name(&self) -> &str {
        "RCI"
    }

    fn desc(&self) -> &str {
        "Rank Correlation Index - Spearman rank correlation of price and time [-100, 100]"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let (period, kind, length, deviation, late_start) = (
            self.period,
            self.smoothing,
            self.smoothing_length,
            self.smoothing_deviation,
            self.late_start,
        );
        let (mut indexed, mut ranks) = (Vec::new(), Vec::new());
        self.stepper
            .run(data, from, &mut self.values, |state, bar| {
                if !bar.close.is_finite() {
                    return IndicatorValue::None;
                }
                let full = state.window.len() == period;
                state.window.push_back(bar.close);
                if full {
                    state.window.pop_front();
                } else if late_start || state.window.len() < period {
                    return IndicatorValue::None;
                }
                ranks.resize(period, 0.0);
                Self::rank(&state.window, &mut indexed, &mut ranks);
                let n = period as f64;
                let mean = (n + 1.0) / 2.0;
                let covariance: f64 = ranks
                    .iter()
                    .enumerate()
                    .map(|(i, rank)| (i as f64 + 1.0 - mean) * (rank - mean))
                    .sum();
                let variance: f64 = ranks.iter().map(|rank| (rank - mean).powi(2)).sum();
                if variance == 0.0 {
                    return IndicatorValue::None;
                }
                // Spearman is Pearson correlation of the ranks, including ties.
                let spearman = covariance / (variance * n * (n * n - 1.0) / 12.0).sqrt();
                // Scale to [-100, 100]
                let index = (spearman * 100.0).clamp(-100.0, 100.0);
                state
                    .smoothed
                    .next(kind, length, deviation, index, bar.volume)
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
        for (slot, color) in self.colors.iter_mut().zip(colors) {
            *slot = color;
        }
    }

    fn fills(&self) -> Vec<crate::studies::StudyFill> {
        self.smoothing.fills()
    }

    fn level_fill_color(&self) -> Color32 {
        self.colors[0].gamma_multiply_u8(26)
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            height: None,
            // Fitted to the values: the bands of the average can pass either end of the index.
            range: None,
            levels: vec![
                (80.0, palette::MUTED, "Upper Band"),
                (0.0, palette::MUTED, "Middle Band"),
                (-80.0, palette::MUTED, "Lower Band"),
            ],
            fill_between_levels: true,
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
        let mut names = vec![format!("RCI({})", self.period)];
        names.extend(self.smoothing.line_names("RCI-based MA"));
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::InputValue;

    #[test]
    fn rci_opens_light_blue_and_keeps_saved_line_and_band_colours() {
        use crate::studies::{IndicatorFactory, StudyTemplate};
        for study in [
            Box::new(RankCorrelationIndex::new(10)) as Box<dyn Indicator>,
            Box::new(RankCorrelationIndex::default()),
            IndicatorFactory::new().create("RCI").unwrap(),
        ] {
            assert_eq!(study.colors()[0], Color32::from_rgb(33, 150, 243));
            assert_eq!(
                study.level_fill_color(),
                Color32::from_rgba_premultiplied(3, 15, 25, 26)
            );
            assert_eq!(study.colors()[1], Color32::from_rgb(253, 216, 53));
        }
        // Captured on origin/main db55164ca, with all three guides and the old blue band.
        let text = r#"{"name":"RCI","inputs":[["period",{"Length":10}],["smoothing",{"Choice":0}],["smoothing_length",{"Length":14}],["smoothing_deviation",{"Number":2.0}],["source",{"Source":{"Price":"Close"}}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.RankCorrelationIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[4,10,26,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let old: serde_json::Value = serde_json::from_str(text).unwrap();
        for (line, fill) in [
            (
                Color32::from_rgb(41, 98, 255),
                Some(Color32::from_rgba_premultiplied(4, 10, 26, 26)),
            ),
            (
                Color32::from_rgb(200, 10, 30),
                Some(Color32::from_rgba_premultiplied(5, 20, 10, 40)),
            ),
            (Color32::from_rgb(41, 98, 255), None),
        ] {
            let mut json = old.clone();
            json["settings"]["plots"][0]["color"] = serde_json::to_value(line).unwrap();
            if let Some(fill) = fill {
                json["settings"]["level_fill_color"] = serde_json::to_value(fill).unwrap();
            } else {
                json["settings"]
                    .as_object_mut()
                    .unwrap()
                    .remove("level_fill_color");
            }
            let mut saved: StudyTemplate = serde_json::from_value(json).unwrap();
            for _ in 0..2 {
                let study = saved.create().unwrap();
                assert_eq!(study.plot_style(0).color, line);
                assert_eq!(
                    study.level_fill_color(),
                    fill.unwrap_or(Color32::TRANSPARENT)
                );
                assert!(study.settings().fill_between_levels);
                saved = StudyTemplate::from_study(study.as_ref());
            }
        }
    }

    /// Bars whose open, high and low lie away from the close the index reads.
    fn bars(closes: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &close)| {
                let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
                Bar::new(time, close - 0.5, close + 2.0, close - 1.0, close, 1.0)
            })
            .collect()
    }

    /// The index starts one bar after its first full window of three closes, then its two-value
    /// average with bands 1.5 deviations away, by hand. Tied closes share their average rank,
    /// so 2, 2, 1 ranks 2.5, 2.5, 1 against times 1, 2, 3: the covariance is -1.5 and the
    /// variances are 1.5 and 2, giving -1.5 / sqrt(3), or `-r` = -50 * sqrt(3) once scaled.
    /// The bar without a close has no value and leaves both windows as they were, so the first
    /// value is on bar 4 over 2, 2, 1 (`-r`), then 2, 1, 3 (50) and 1, 3, 5
    /// (100). The average of two values is their midpoint and their population deviation half
    /// their distance. Correcting the close of bar 4 from 1 to 4 makes the windows 2, 2, 4 (`r`),
    /// 2, 4, 3 (50) and 4, 3, 5 (50), and the average and bands follow from that bar on.
    #[test]
    fn the_average_and_bands_follow_the_index_through_ties_a_gap_and_a_correction() {
        let r = 50.0 * 3.0f64.sqrt();
        let band = |a: f64, b: f64| {
            let (average, reach) = ((a + b) / 2.0, 1.5 * (a - b).abs() / 2.0);
            [
                Some(b),
                Some(average),
                Some(average + reach),
                Some(average - reach),
            ]
        };
        let mut study = RankCorrelationIndex::new(3);
        for (id, value) in [
            ("smoothing", InputValue::Choice(2)),
            ("smoothing_length", InputValue::Length(2)),
            ("smoothing_deviation", InputValue::Number(1.5)),
        ] {
            study.set_input(id, value).unwrap();
        }
        let mut closes = [1.0, 2.0, 2.0, f64::NAN, 1.0, 3.0, 5.0];
        study.calculate(&bars(&closes));
        let saved = [
            (1, [None; 4]),
            (2, [None; 4]),
            (3, [None; 4]),
            (4, [Some(-r), None, None, None]),
            (5, band(-r, 50.0)),
            (6, band(50.0, 100.0)),
        ];
        closes[4] = 4.0;
        let mut corrected = study.clone();
        corrected.update(&bars(&closes), 4);
        let rows = [
            (4, [Some(r), None, None, None]),
            (5, band(r, 50.0)),
            (6, band(50.0, 50.0)),
        ];
        for (study, rows) in [
            (&study, &saved[..]),
            (&corrected, &saved[..3]),
            (&corrected, &rows[..]),
        ] {
            for &(bar, want) in rows {
                for (line, want) in want.into_iter().enumerate() {
                    let got = study.values().value(line, bar);
                    let equal = match (got, want) {
                        (Some(got), Some(want)) => (got - want).abs() < 1e-9,
                        (got, want) => got == want,
                    };
                    assert!(equal, "bar {bar}, line {line}: {got:?}, not {want:?}");
                }
            }
        }
    }

    /// An RCI Length of 1 is accepted, and as a single close has no rank correlation, the
    /// index, its average and its bands are missing on every bar. A length of 0 is refused.
    #[test]
    fn rci_length_one_is_accepted_and_leaves_every_value_missing() {
        let mut study = RankCorrelationIndex::default();
        assert!(study.set_input("period", InputValue::Length(0)).is_err());
        for (id, value) in [
            ("period", InputValue::Length(1)),
            ("smoothing", InputValue::Choice(2)),
            ("smoothing_length", InputValue::Length(1)),
        ] {
            study.set_input(id, value).unwrap();
        }
        study.calculate(&bars(&[10.0, 12.0, 11.0, 13.0, 13.0]));
        for bar in 0..5 {
            for line in 0..4 {
                assert_eq!(
                    study.values().value(line, bar),
                    None,
                    "bar {bar}, line {line}"
                );
            }
        }
    }
}
