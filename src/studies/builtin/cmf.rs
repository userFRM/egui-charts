//! Chaikin Money Flow (CMF) Indicator
//!
//! CMF measures the amount of Money Flow Volume over a specific period,
//! providing a bounded oscillator between -1 and +1.
//!
//! # Formula
//! CMF = Sum(Money Flow Volume, period) / Sum(Volume, period)
//! Where Money Flow Volume = Money Flow Multiplier * Volume
//! And Money Flow Multiplier = ((Close - Low) - (High - Close)) / (High - Low)
//! A bar whose window holds no volume has no value.
//! While no loaded bar has volume, the pane shows a notice that the symbol's data has no volume.
//!
//! # Interpretation
//! - CMF > 0: Buying pressure (accumulation)
//! - CMF < 0: Selling pressure (distribution)
//! - CMF near +1: Strong accumulation
//! - CMF near -1: Strong distribution
//!
//! The line takes one colour; a host can give values below zero their own with `with_colors`,
//! which the Style tab shows as Below zero.
//!
//! # Example
//! ```
//! # let bars: Vec<egui_charts::model::Bar> = (0..60).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{ChaikinMoneyFlow, Indicator};
//!
//! let mut cmf = ChaikinMoneyFlow::new(20);
//! cmf.calculate(&bars);
//! ```

use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues, StudyCell, StudyTable};
use egui::Color32;

/// Chaikin Money Flow indicator
#[derive(Clone, Debug)]
pub struct ChaikinMoneyFlow {
    period: usize,
    values: IndicatorValues,
    first_volume: Option<usize>,
    notice: Option<StudyTable>,
    positive_color: Color32,
    negative_color: Color32,
    visible: bool,
}

impl ChaikinMoneyFlow {
    /// Create a CMF over `period` bars (typically 20), drawn in one colour.
    ///
    /// # Arguments
    /// * `period` - Length (typically 20 or 21)
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            values: IndicatorValues::new(),
            first_volume: None,
            notice: None,
            positive_color: palette::DARK_GREEN,
            negative_color: palette::DARK_GREEN,
            visible: true,
        }
    }

    /// Draw values at or above zero in `positive` and values below zero in `negative`. The Style
    /// tab shows `negative` as Below zero.
    pub fn with_colors(mut self, positive: Color32, negative: Color32) -> Self {
        self.positive_color = positive;
        self.negative_color = negative;
        self
    }
}

/// Construct with the conventional default parameters.
impl Default for ChaikinMoneyFlow {
    fn default() -> Self {
        Self::new(20)
    }
}

impl ChaikinMoneyFlow {
    /// The values over `data`, every bar of which has finite inputs.
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::new();
        if data.is_empty() {
            return values;
        }

        // Calculate Money Flow Volume for each bar
        let mut mfv: Vec<f64> = Vec::with_capacity(data.len());
        let mut volumes: Vec<f64> = Vec::with_capacity(data.len());

        for bar in data {
            let high_low = bar.high - bar.low;

            if high_low > 0.0 {
                let mfm = (2.0 * bar.close - bar.high - bar.low) / high_low;
                mfv.push(mfm * bar.volume);
            } else {
                mfv.push(0.0);
            }
            volumes.push(bar.volume);
        }

        // Calculate CMF for each period
        for i in 0..data.len() {
            if i < self.period - 1 {
                values.push(IndicatorValue::None);
                continue;
            }

            let start = i + 1 - self.period;
            let sum_mfv: f64 = mfv[start..=i].iter().sum();
            let sum_vol: f64 = volumes[start..=i].iter().sum();

            // Money flow over no volume is undefined, not balanced.
            values.push(if sum_vol > 0.0 {
                IndicatorValue::Single(sum_mfv / sum_vol)
            } else {
                IndicatorValue::None
            });
        }

        values
    }
}

impl Indicator for ChaikinMoneyFlow {
    crate::studies::inputs::study_inputs!(self;
        period: length("Length", 1, usize::MAX)
    ; {});

    fn name(&self) -> &str {
        "CMF"
    }

    fn desc(&self) -> &str {
        "Chaikin Money Flow - Measures buying/selling pressure over period"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        let from = from.min(self.values.len()).min(data.len());
        // A volume in the unchanged prefix still counts; otherwise search the changed bars.
        if self.first_volume.is_none_or(|at| at >= from) {
            self.first_volume = data[from..]
                .iter()
                .position(|bar| bar.volume.is_finite() && bar.volume > 0.0)
                .map(|at| at + from);
        }
        let wanted = !data.is_empty() && self.first_volume.is_none();
        if wanted != self.notice.is_some() {
            self.notice = wanted.then(|| StudyTable {
                title: "CMF".to_owned(),
                columns: vec!["Volume".to_owned()],
                rows: vec![vec![StudyCell::Text(
                    "This symbol's data has no volume".into(),
                )]],
                ..StudyTable::default()
            });
        }
        let mut values = std::mem::take(&mut self.values);
        update_window(
            &mut values,
            data,
            from,
            usable_behind(self.period - 1, |b| {
                b.high.is_finite()
                    && b.low.is_finite()
                    && b.close.is_finite()
                    && b.volume.is_finite()
            }),
            |data| {
                over_finite_bars(
                    data,
                    |b| {
                        b.high.is_finite()
                            && b.low.is_finite()
                            && b.close.is_finite()
                            && b.volume.is_finite()
                    },
                    |data| self.compute(data),
                )
            },
        );
        self.values = values;
    }

    fn table(&self) -> Option<&StudyTable> {
        self.notice.as_ref()
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![self.positive_color, self.negative_color]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(&color) = colors.first() {
            self.positive_color = color;
            self.negative_color = colors.get(1).copied().unwrap_or(color);
        }
    }

    /// Below zero keeps following the line colour while the two match.
    fn set_color(&mut self, line: usize, color: Color32) {
        match line {
            0 if self.negative_color == self.positive_color => self.set_colors(vec![color]),
            0 => self.positive_color = color,
            1 => self.negative_color = color,
            _ => {}
        }
    }

    fn plot_color(&self, _line: usize, bar: usize) -> Option<Color32> {
        (self.values.value(0, bar)? < 0.0).then_some(self.negative_color)
    }

    fn plot_variants(&self, _line: usize) -> Vec<crate::studies::PlotVariant> {
        vec![crate::studies::PlotVariant::new(
            "Below zero",
            self.negative_color,
        )]
    }

    fn plot_variant(&self, _line: usize, bar: usize) -> Option<usize> {
        (self.values.value(0, bar)? < 0.0).then_some(0)
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![(0.0, palette::GRAY, "Zero")],
            ..Default::default()
        }
    }

    fn is_overlay(&self) -> bool {
        false // CMF is a separate oscillator pane
    }

    fn line_count(&self) -> usize {
        1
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
        vec![format!("CMF({})", self.period)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::test_support::make_range_bar;

    /// The notice describes the loaded history, including live corrections, rather than a
    /// single empty rolling window.
    #[test]
    fn history_without_volume_shows_a_notice() {
        use crate::studies::StudyCell;
        let mut data = vec![
            Bar {
                volume: 0.0,
                ..make_range_bar(12.0, 10.0, 11.5)
            };
            200
        ];
        let mut cmf = ChaikinMoneyFlow::default();
        cmf.calculate(&data);
        assert_eq!(
            cmf.table().unwrap().rows,
            [vec![StudyCell::Text(
                "This symbol's data has no volume".into()
            )]]
        );
        data.push(Bar {
            volume: 1000.0,
            ..data[0].clone()
        });
        cmf.update(&data, 200);
        assert_eq!(cmf.table(), None);
        data[200].volume = 0.0;
        cmf.update(&data, 200);
        assert!(cmf.table().is_some());
        cmf.calculate(&data[..200]);
        assert!(cmf.table().is_some());
        for volume in [f64::NAN, -1.0] {
            data[0].volume = volume;
            cmf.calculate(&data);
            assert!(cmf.table().is_some());
        }
        cmf.calculate(&[]);
        assert_eq!(cmf.table(), None);
    }

    /// Money flow over a window without volume is undefined, not balanced: 20 bars with volume, 20 without,
    /// then one with volume again.
    #[test]
    fn a_window_without_volume_has_no_value() {
        let bar = |close: f64, volume: f64| Bar {
            volume,
            ..make_range_bar(12.0, 10.0, close)
        };
        let data: Vec<Bar> = (0..41)
            .map(|i| match i {
                0..20 => bar(11.5, 1000.0),
                20..40 => bar(11.5, 0.0),
                _ => bar(10.5, 1000.0),
            })
            .collect();
        let mut cmf = ChaikinMoneyFlow::new(20);
        cmf.calculate(&data);
        assert_eq!(cmf.table(), None);
        let expected = |i: usize| match i {
            0..19 => None,
            19..39 => Some(0.5),
            39 => None,
            _ => Some(-0.5),
        };
        for i in 0..data.len() {
            assert_eq!(cmf.values().value(0, i), expected(i), "bar {i}");
        }
    }

    /// The chart paints values below zero in the colour given to `with_colors` or saved as Below
    /// zero, while default, factory, recoloured and older saved studies keep one line colour.
    #[cfg(feature = "widget")]
    #[test]
    fn sign_colours_paint_below_zero_and_defaults_stay_one_colour() {
        use crate::model::BarData;
        use crate::studies::{ConfiguredStudy, IndicatorFactory, InputValue, StudyTemplate};
        use crate::widget::{Chart, SeriesId, test_frames::shapes};
        use chrono::{TimeZone, Utc};
        use egui::Shape;
        use egui::epaint::ColorMode;

        let data: Vec<Bar> = [11.5, 11.5, 10.5, 10.5, 11.5, 11.5]
            .into_iter()
            .enumerate()
            .map(|(day, close)| {
                let time = Utc
                    .timestamp_opt(1_700_000_000 + day as i64 * 86_400, 0)
                    .unwrap();
                Bar::new(time, close, 12.0, 10.0, close, 1000.0)
            })
            .collect();
        // CMF(1) is (2 * close - high - low) / (high - low).
        let mut cmf = ChaikinMoneyFlow::new(1);
        cmf.calculate(&data);
        assert_eq!(
            (0..6)
                .map(|bar| cmf.values().value(0, bar))
                .collect::<Vec<_>>(),
            [0.5, 0.5, -0.5, -0.5, 0.5, 0.5].map(Some)
        );
        let [a, b, c] = [
            Color32::from_rgb(10, 200, 10),
            Color32::from_rgb(200, 10, 10),
            Color32::from_rgb(10, 10, 200),
        ];
        let green = palette::DARK_GREEN;
        let boxed = |study: ChaikinMoneyFlow| -> Box<dyn Indicator> { Box::new(study) };
        let mut factory = IndicatorFactory::new().create("CMF").unwrap();
        factory.set_input("period", InputValue::Length(1)).unwrap();
        // Saved before the line had a below-zero state, with the line colour edited to `c`.
        let older: StudyTemplate = serde_json::from_str(
            r#"{"name":"CMF","inputs":[["period",{"Length":1}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}],["closes_only",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChaikinMoneyFlow.html","plots":[{"color":[10,10,200,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[4,10,4,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let saved = StudyTemplate::from_study(&ConfiguredStudy::new(boxed(
            ChaikinMoneyFlow::new(1).with_colors(a, b),
        )));
        let saved: StudyTemplate =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let rows = vec![
            (
                "with colours",
                boxed(ChaikinMoneyFlow::new(1).with_colors(a, b)),
                false,
                [a, b],
            ),
            (
                "default",
                boxed(ChaikinMoneyFlow::new(1)),
                false,
                [green; 2],
            ),
            ("factory", factory, false, [green; 2]),
            ("recoloured", boxed(ChaikinMoneyFlow::new(1)), true, [c; 2]),
            ("older save", older.create().unwrap(), false, [c; 2]),
            ("saved colours", saved.create().unwrap(), false, [a, b]),
        ];
        let mut failures = Vec::new();
        for (row, study, recolour, [above, below]) in rows {
            let mut chart = Chart::new(BarData::from_bars(data.clone()));
            assert!(chart.set_series_visible(SeriesId::MAIN, false));
            let id = chart.add_indicator(study);
            if recolour {
                chart.indicator_mut(id).unwrap().set_color(0, c);
            }
            let paths: Vec<(Color32, Vec<f32>)> =
                shapes(&egui::Context::default(), &mut chart, 0.0, Vec::new())
                    .into_iter()
                    .filter_map(|shape| match shape {
                        Shape::Path(path) if path.points.len() > 1 => match path.stroke.color {
                            ColorMode::Solid(color) if [a, b, c, green].contains(&color) => {
                                Some((color, path.points.iter().map(|point| point.y).collect()))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
            let ys = || paths.iter().flat_map(|(_, ys)| ys.iter().copied());
            let high = ys().fold(f32::INFINITY, f32::min);
            let low = ys().fold(f32::NEG_INFINITY, f32::max);
            let reaches = |color, y| paths.iter().any(|(c, ys)| *c == color && ys.contains(&y));
            let runs_along = |color, y| {
                paths
                    .iter()
                    .any(|(c, ys)| *c == color && ys.windows(2).any(|pair| pair == [y, y]))
            };
            let painted = reaches(above, high)
                && reaches(below, low)
                && if above == below {
                    paths.iter().all(|(color, _)| *color == above)
                } else {
                    !runs_along(above, low) && !runs_along(below, high)
                };
            if !painted {
                failures.push((row, paths));
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
}
