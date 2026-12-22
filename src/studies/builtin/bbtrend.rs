//! BBTrend
//!
//! John Bollinger's BBTrend compares a short and a long set of Bollinger Bands on the close to
//! measure the direction and strength of a trend: positive when the lower bands spread further
//! apart than the upper bands (an uptrend), negative in the opposite case.
//!
//! # Formula
//! ```text
//! lower, middle, upper = Bollinger Bands(close, length, multiplier), population deviation
//! BBTrend = (|lowerShort - lowerLong| - |upperShort - upperLong|) / middleShort * 100
//! ```
//! with conventional lengths 20 and 50 and multiplier 2. The first value is on the bar where the
//! longer band is complete.
//!
//! # Presentation
//! Columns: above zero, strong green while BBTrend rises or holds and light green while it eases;
//! below zero, strong red while it falls or holds and light red while it recovers. Exactly zero
//! and a first value, above or below zero, are light green (Easing above zero). Each stage's
//! colour is set in the Style tab.
//!
//! # Example
//! ```
//! # let bars: Vec<egui_charts::model::Bar> = (0..80).map(|i| { let p = 100.0 + (i as f64 * 0.3).sin() * 5.0; egui_charts::model::Bar::new(chrono::Utc::now(), p, p + 1.0, p - 1.0, p + 0.5, 1_000.0) }).collect();
//! use egui_charts::studies::{BBTrend, Indicator};
//!
//! let mut trend = BBTrend::new(20, 50, 2.0);
//! trend.calculate(&bars);
//! assert!(trend.values().value(0, 49).is_some());
//! ```

use super::{BollingerBands, clamp_param, over_finite_bars};
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
use egui::Color32;

/// Trend strength from a short and a long Bollinger Band.
#[derive(Clone, Debug)]
pub struct BBTrend {
    short_length: usize,
    long_length: usize,
    multiplier: f64,
    values: IndicatorValues,
    /// The colour of each stage, as [`Self::stage`] numbers them.
    colors: [Color32; 4],
    visible: bool,
}

impl BBTrend {
    /// Create a BBTrend from the lengths of its two bands and their deviation multiplier.
    /// The multiplier is clamped into 0.001 to `f64::MAX`, NaN to 0.001.
    pub fn new(short_length: usize, long_length: usize, multiplier: f64) -> Self {
        let (up, down) = (palette::TEAL, palette::RED);
        Self {
            short_length: short_length.max(1),
            long_length: long_length.max(1),
            multiplier: clamp_param(multiplier, 0.001, f64::MAX),
            values: IndicatorValues::new(),
            colors: [
                up.gamma_multiply_u8(191),
                up.gamma_multiply_u8(128),
                down.gamma_multiply_u8(191),
                down.gamma_multiply_u8(128),
            ],
            visible: true,
        }
    }

    /// The stage of `bar`: 0 rising or holding above zero, 1 easing above zero or exactly zero,
    /// 2 falling or holding below zero, 3 recovering below zero. A first value, with no value
    /// before it to compare, is stage 1 whatever its sign.
    fn stage(&self, bar: usize) -> Option<usize> {
        let value = self.values.value(0, bar)?;
        // Bars without a value, skipped as non-finite, do not count as the previous one.
        let Some(previous) = (0..bar).rev().find_map(|bar| self.values.value(0, bar)) else {
            return Some(1);
        };
        Some(if value == 0.0 {
            1
        } else if value > 0.0 {
            usize::from(value < previous)
        } else {
            2 + usize::from(value > previous)
        })
    }

    /// The values over `data`, every bar of which has a finite close.
    fn compute(&self, data: &[Bar]) -> IndicatorValues {
        let bands = |length| {
            let mut bands = BollingerBands::bands(length, self.multiplier);
            bands.calculate(data);
            bands
        };
        let (short, long) = (bands(self.short_length), bands(self.long_length));
        let (short, long) = (short.values(), long.values());
        (0..data.len())
            .map(|bar| {
                let line =
                    |values: &IndicatorValues, line| values.value(line, bar).unwrap_or(f64::NAN);
                IndicatorValue::Single(
                    ((line(short, 2) - line(long, 2)).abs()
                        - (line(short, 0) - line(long, 0)).abs())
                        / line(short, 1)
                        * 100.0,
                )
            })
            .collect()
    }
}

impl Default for BBTrend {
    fn default() -> Self {
        Self::new(20, 50, 2.0)
    }
}

impl Indicator for BBTrend {
    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Price
    }

    fn source(&self) -> Option<crate::studies::StudySource> {
        Some(crate::studies::StudySource::Price(
            crate::model::PriceSource::Close,
        ))
    }

    crate::studies::inputs::study_inputs!(self;
        short_length: length("Short BB Length", 1, usize::MAX),
        long_length: length("Long BB Length", 1, usize::MAX),
        multiplier: number("StdDev", 0.001, f64::MAX)
    ; {});

    fn plot_style(&self, _line: usize) -> crate::studies::PlotStyle {
        crate::studies::PlotStyle {
            color: self.colors[0],
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::Columns,
            visible: true,
        }
    }

    fn plot_color(&self, _line: usize, bar: usize) -> Option<Color32> {
        self.stage(bar).map(|stage| self.colors[stage])
    }

    fn plot_variants(&self, _line: usize) -> Vec<crate::studies::PlotVariant> {
        [
            "Easing above zero",
            "Falling below zero",
            "Easing below zero",
        ]
        .into_iter()
        .zip(&self.colors[1..])
        .map(|(name, &color)| crate::studies::PlotVariant::new(name, color))
        .collect()
    }

    fn plot_variant(&self, _line: usize, bar: usize) -> Option<usize> {
        self.stage(bar)?.checked_sub(1)
    }

    fn name(&self) -> &str {
        "BBTrend"
    }

    fn desc(&self) -> &str {
        "BBTrend - Trend strength from a short and a long Bollinger Band"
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
            usable_behind(self.short_length.max(self.long_length) - 1, |b| {
                b.close.is_finite()
            }),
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
        self.colors.to_vec()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (slot, color) in self.colors.iter_mut().zip(colors) {
            *slot = color;
        }
    }

    fn pane(&self) -> crate::studies::StudyPane {
        crate::studies::StudyPane {
            levels: vec![(0.0, palette::GRAY, "Zero")],
            ..Default::default()
        }
    }

    fn is_overlay(&self) -> bool {
        false
    }

    fn line_count(&self) -> usize {
        1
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
        vec![format!(
            "BBTrend({}, {}, {})",
            self.short_length, self.long_length, self.multiplier
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbtrend_automatic_precision_follows_symbol_and_restores_saved_choices() {
        use crate::model::Instrument;
        use crate::studies::{
            ConfiguredStudy, CustomIndicator, IndicatorFactory, StudySettings, StudyTemplate,
        };
        let instrument = Instrument::new("FX").with_tick_size(0.00001);
        let mut fresh = ConfiguredStudy::new(IndicatorFactory::new().create("BBTrend").unwrap());
        fresh.set_instrument(Some(&instrument));
        assert_eq!(fresh.precision(), Some(5));
        assert_eq!(fresh.settings().precision, None);
        assert_eq!(fresh.format_value(0.123456), "0.12346");
        for (tick, want) in [(1.0, "0"), (10.0, "0"), (0.00001, "0.12346")] {
            fresh.set_instrument(Some(&Instrument::new("X").with_tick_size(tick)));
            assert_eq!(fresh.format_value(0.123456), want);
        }
        fresh.set_instrument(None);
        assert_eq!(fresh.format_value(0.123456), "0.12");
        for precision in [Some(2), Some(0), None] {
            let mut settings = fresh.settings();
            settings.precision = precision;
            fresh.apply_settings(&[], settings).unwrap();
            fresh.set_instrument(Some(&instrument));
            assert_eq!(
                fresh.format_value(0.123456),
                match precision {
                    Some(2) => "0.12",
                    Some(0) => "0",
                    _ => "0.12346",
                }
            );
        }
        assert_eq!(fresh.format_value(f64::NAN), "-");
        assert_eq!(fresh.format_value(f64::INFINITY), "-");
        let round_trip = |study: &dyn Indicator, want: &str| {
            let mut saved = StudyTemplate::from_study(study);
            for _ in 0..2 {
                let text = serde_json::to_string(&saved).unwrap();
                saved = serde_json::from_str(&text).unwrap();
                let mut restored = saved.create().unwrap();
                restored.set_instrument(Some(&instrument));
                assert_eq!(restored.format_value(0.123456), want);
                assert_eq!(restored.settings().plots, study.settings().plots);
                assert_eq!(
                    restored.settings().plot_variants,
                    study.settings().plot_variants
                );
                assert_eq!(restored.settings().levels, study.settings().levels);
                assert_eq!(restored.is_visible(), study.is_visible());
                saved = StudyTemplate::from_study(restored.as_ref());
            }
        };
        round_trip(&fresh, "0.12346");
        round_trip(&BBTrend::default(), "0.12346");
        let mut settings = StudySettings::default();
        settings.plots.extend(fresh.settings().plots);
        fresh.apply_settings(&[], settings).unwrap();
        round_trip(&fresh, "0.12346");
        // Captured on origin/main db55164ca. Null and absent precision both meant two decimals.
        let text = r#"{"name":"BBTrend","inputs":[["short_length",{"Length":20}],["long_length",{"Length":50}],["multiplier",{"Number":2.0}],["source",{"Source":{"Price":"Close"}}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.BBTrend.html","plots":[{"color":[6,115,97,191],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":false,"price_line":false}],"fill_between_levels":false,"level_fill_color":[0,7,6,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[{"name":"Easing above zero","color":[4,77,65,128],"width":1.0},{"name":"Falling below zero","color":[181,40,52,191],"width":1.0},{"name":"Easing below zero","color":[121,27,35,128],"width":1.0}]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":false,"scale":"Independent"}"#;
        let old: serde_json::Value = serde_json::from_str(text).unwrap();
        for (precision, want) in [
            (Some(serde_json::json!(2)), "0.12"),
            (Some(serde_json::json!(3)), "0.123"),
            (Some(serde_json::json!(0)), "0"),
            (Some(serde_json::Value::Null), "0.12"),
            (None, "0.12"),
        ] {
            let mut json = old.clone();
            if let Some(value) = precision {
                json["settings"]["precision"] = value;
            } else {
                json["settings"]
                    .as_object_mut()
                    .unwrap()
                    .remove("precision");
            }
            let saved: StudyTemplate = serde_json::from_value(json).unwrap();
            let mut study = saved.create().unwrap();
            study.set_instrument(Some(&instrument));
            assert_eq!(study.format_value(0.123456), want);
            assert!(!study.is_visible());
            assert!(!study.settings().levels[0].visible);
            assert_eq!(study.settings().plots, saved.settings.plots);
            assert_eq!(study.settings().plot_variants, saved.settings.plot_variants);
            round_trip(study.as_ref(), want);
        }
        let mut null = old;
        null["settings"]["precision"] = serde_json::Value::Null;
        let saved: StudyTemplate = serde_json::from_value(null.clone()).unwrap();
        let mut study = saved.create().unwrap();
        let mut automatic = study.settings();
        automatic.precision = None;
        study.apply_settings(&[], automatic).unwrap();
        round_trip(study.as_ref(), "0.12346");
        let mut host = IndicatorFactory::new();
        host.register("BBTrend", || {
            Box::new(
                CustomIndicator::new("BBTrend", |_| Vec::new())
                    .with_value_format(crate::scales::StudyFormat::Fixed(4)),
            )
        });
        let mut host_saved = saved.clone();
        host_saved.inputs.clear();
        let mut replacement = host_saved.create_with(&host).unwrap();
        replacement.set_instrument(Some(&instrument));
        assert_eq!(replacement.format_value(0.123456), "0.1235");
        fresh.set_value_formatter(Some(std::sync::Arc::new(
            crate::scales::CustomPriceFormatter::new(|_| "host".into()),
        )));
        assert_eq!(fresh.format_value(0.123456), "host");
        #[cfg(feature = "ui")]
        {
            let mut chart = crate::widget::Chart::new(crate::model::BarData::new());
            chart.add_indicator(Box::new(BBTrend::default()));
            let mut layout = serde_json::to_value(chart.snapshot().unwrap()).unwrap();
            layout["studies"][0]["study"] = null;
            chart
                .restore(&serde_json::from_value(layout).unwrap())
                .unwrap();
            chart.set_instrument(Some(instrument));
            assert_eq!(
                chart.indicators().next().unwrap().1.format_value(0.123456),
                "0.12"
            );
        }
    }

    /// Above zero the column is strong while BBTrend rises and light otherwise; at or below zero
    /// it is strong while BBTrend falls and light otherwise, and a first value, above or below
    /// zero, is light green.
    #[test]
    fn columns_are_coloured_by_sign_and_direction() {
        let study = BBTrend {
            values: [1.0, 2.0, 1.5, -1.0, -2.0, -1.5, 0.0]
                .into_iter()
                .map(IndicatorValue::Single)
                .collect(),
            ..BBTrend::default()
        };
        let colors = study.colors();
        let slots: Vec<usize> = (0..7)
            .map(|bar| {
                let color = study.plot_color(0, bar).unwrap();
                colors.iter().position(|&c| c == color).unwrap()
            })
            .collect();
        assert_eq!(slots, [1, 0, 1, 2, 2, 3, 1]);

        let bars: Vec<_> = (0..5)
            .map(|i| {
                let close = 10.0 - i as f64;
                Bar::new(
                    chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                    close,
                    close,
                    close,
                    close,
                    1.0,
                )
            })
            .collect();
        let mut study = BBTrend::new(2, 4, 2.0);
        study.calculate(&bars);
        // Falling closes: short mean c+0.5, deviation 0.5; long mean c+1.5, deviation sqrt(1.25).
        // The absolute band differences subtract to -2, so BBTrend = -200 / short mean.
        assert_eq!(study.values().value(0, 2), None);
        for (bar, mean, stage, variant) in [(3, 7.5, 1, 0), (4, 6.5, 2, 1)] {
            assert!((study.values().value(0, bar).unwrap() - -200.0 / mean).abs() < 1e-9);
            assert_eq!(study.plot_color(0, bar), Some(colors[stage]));
            assert_eq!(study.plot_variant(0, bar), Some(variant));
        }
    }
}
