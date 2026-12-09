//! Lunar phases: the instants of new and full moon, and a study that marks them on the chart.
//!
//! The instants follow Jean Meeus, "Astronomical Algorithms" (2nd ed., 1998), chapter 49: a mean
//! phase from the lunation number `k`, corrected by the periodic terms of the Sun's and the
//! Moon's anomalies, the Moon's argument of latitude and the planetary arguments. The result is in
//! dynamical time and is converted to UTC with the ΔT polynomials of Espenak and Meeus.
//!
//! # Time basis, range and accuracy
//!
//! Times are UTC instants, like [`Bar::time`]. [`lunar_phases`] answers for 1900-01-01 up to but
//! excluding 2100-01-01; a request outside it is cut to that range. Meeus gives the periodic
//! terms to a few seconds, and ΔT in that range is known to a few seconds, so a phase is within
//! about one minute of the published almanac time. The calculation reads no data and does not
//! depend on how a request is split: the phases of two adjacent intervals are those of their union.
//!
//! # Study
//!
//! The study marks a phase on the bar whose interval contains it: from the bar's time up to the
//! next bar's time, and for the last bar up to its own length again. A phase before the first bar
//! or after the last bar's interval, and a phase of a bar without finite prices, is not marked; a
//! phase in a gap between bars, such as a weekend, belongs to the bar before it. A bar of more
//! than a lunar half-month holds only its first phase of each kind. Lines, in order: new moon,
//! a circle above its bar holding the bar's high, full moon, a circle below its bar holding the
//! bar's low, then Waxing Moon and Waning Moon, two background colour plots that tint each bar's
//! column of the pane. A bar takes the state after the last phase before the end of its interval,
//! waxing after a new moon and waning after a full moon, with its close as the value; a bar whose
//! interval ends after 2100-01-01 or before the first phase of 1900 is not tinted. Because which
//! bars are marked and tinted depends on the bar times alone, paging more history in, scrolling
//! or restoring the study never repeats or moves a phase. On a chart interval of a month or
//! longer, the study draws nothing and shows a notice instead.
//!
//! # Example
//! ```
//! use chrono::{TimeZone, Utc};
//! use egui_charts::studies::{MoonPhase, lunar_phases};
//!
//! // The new moon of the total solar eclipse of 2024-04-08 was at 18:21 UTC.
//! let from = Utc.with_ymd_and_hms(2024, 4, 1, 0, 0, 0).unwrap();
//! let to = Utc.with_ymd_and_hms(2024, 4, 30, 0, 0, 0).unwrap();
//! let phases = lunar_phases(from, to);
//! assert_eq!(phases[0].phase, MoonPhase::New);
//! let almanac = Utc.with_ymd_and_hms(2024, 4, 8, 18, 21, 0).unwrap();
//! assert!((phases[0].time - almanac).num_seconds().abs() < 60);
//! assert_eq!(phases[1].phase, MoonPhase::Full);
//! let _study = egui_charts::studies::LunarPhases::new();
//! ```

use super::over_finite_bars;
use crate::model::Bar;
use crate::studies::palette;
use crate::studies::stepper::{update_window, usable_behind};
use crate::studies::{Indicator, IndicatorValues};
use chrono::{DateTime, TimeZone, Utc};
use egui::Color32;

/// A phase of the Moon with a published instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MoonPhase {
    /// The Moon passes between the Earth and the Sun.
    New,
    /// The Moon is opposite the Sun.
    Full,
}

/// One new or full moon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LunarPhase {
    /// Which phase.
    pub phase: MoonPhase,
    /// The instant, in UTC, rounded to the millisecond.
    pub time: DateTime<Utc>,
}

/// Julian day of the Unix epoch.
const UNIX_EPOCH_JD: f64 = 2_440_587.5;
/// Mean length of the Gregorian year in days, which locates a date among the lunations.
const GREGORIAN_YEAR_DAYS: f64 = 365.2425;
/// Longer than any interval between a new and a full moon, under 15 days 15 hours over the
/// supported range, so the phases from this long before a bar include the last one before it.
const PHASE_GAP: chrono::TimeDelta = chrono::TimeDelta::days(16);

/// The end of the range [`lunar_phases`] answers for, 2100-01-01 UTC, itself excluded.
fn range_end() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2100, 1, 1, 0, 0, 0).unwrap()
}

/// ΔT, dynamical time minus UT in seconds, at the decimal `year`: the polynomials of Espenak and
/// Meeus for 1900 to 2150.
fn delta_t(year: f64) -> f64 {
    let poly = |t: f64, c: &[f64]| c.iter().rev().fold(0.0, |acc, c| acc * t + c);
    match year {
        y if y < 1920.0 => poly(
            y - 1900.0,
            &[-2.79, 1.494119, -0.0598939, 0.0061966, -0.000197],
        ),
        y if y < 1941.0 => poly(y - 1920.0, &[21.20, 0.84493, -0.0761, 0.0020936]),
        y if y < 1961.0 => poly(y - 1950.0, &[29.07, 0.407, -1.0 / 233.0, 1.0 / 2547.0]),
        y if y < 1986.0 => poly(y - 1975.0, &[45.45, 1.067, -1.0 / 260.0, -1.0 / 718.0]),
        y if y < 2005.0 => poly(
            y - 2000.0,
            &[
                63.86,
                0.3345,
                -0.060374,
                0.0017275,
                0.000651814,
                0.00002373599,
            ],
        ),
        y if y < 2050.0 => poly(y - 2000.0, &[62.92, 0.32217, 0.005589]),
        y => -20.0 + 32.0 * ((y - 1820.0) / 100.0).powi(2) - 0.5628 * (2150.0 - y),
    }
}

/// The instant of the phase of lunation `k` (an integer for a new moon, a half-integer for a full
/// moon) as a Julian day in UT, after Meeus chapter 49.
fn phase_jd(k: f64) -> f64 {
    let t = k / 1236.85;
    let (t2, t3, t4) = (t * t, t * t * t, t * t * t * t);
    let full = k.fract() != 0.0;
    let jde = 2_451_550.097_66 + 29.530_588_861 * k + 0.000_154_37 * t2 - 0.000_000_150 * t3
        + 0.000_000_000_73 * t4;
    let e = 1.0 - 0.002_516 * t - 0.000_007_4 * t2;
    let rad = f64::to_radians;
    // The Sun's mean anomaly, the Moon's mean anomaly and argument of latitude, and the longitude
    // of the Moon's ascending node, in radians.
    let m = rad(2.5534 + 29.105_356_70 * k - 0.000_001_4 * t2 - 0.000_000_11 * t3);
    let mp = rad(
        201.5643 + 385.816_935_28 * k + 0.010_758_2 * t2 + 0.000_012_38 * t3 - 0.000_000_058 * t4,
    );
    let f = rad(
        160.7108 + 390.670_502_84 * k - 0.001_611_8 * t2 - 0.000_002_27 * t3 + 0.000_000_011 * t4,
    );
    let omega = rad(124.7746 - 1.563_755_88 * k + 0.002_067_2 * t2 + 0.000_002_15 * t3);
    // Coefficient, power of E, then the multiples of M', M and F in the argument. The first four
    // coefficients differ between the phases.
    let (c0, c1, c2, c3) = if full {
        (-0.40614, 0.17302, 0.01614, 0.01043)
    } else {
        (-0.40720, 0.17241, 0.01608, 0.01039)
    };
    let (c4, c5, c6) = if full {
        (0.00734, -0.00515, 0.00209)
    } else {
        (0.00739, -0.00514, 0.00208)
    };
    #[rustfmt::skip]
    let terms: [(f64, i32, f64, f64, f64); 24] = [
        (c0, 0, 1.0, 0.0, 0.0),
        (c1, 1, 0.0, 1.0, 0.0),
        (c2, 0, 2.0, 0.0, 0.0),
        (c3, 0, 0.0, 0.0, 2.0),
        (c4, 1, 1.0, -1.0, 0.0),
        (c5, 1, 1.0, 1.0, 0.0),
        (c6, 2, 0.0, 2.0, 0.0),
        (-0.00111, 0, 1.0, 0.0, -2.0),
        (-0.00057, 0, 1.0, 0.0, 2.0),
        (0.00056, 1, 2.0, 1.0, 0.0),
        (-0.00042, 0, 3.0, 0.0, 0.0),
        (0.00042, 1, 0.0, 1.0, 2.0),
        (0.00038, 1, 0.0, 1.0, -2.0),
        (-0.00024, 1, 2.0, -1.0, 0.0),
        (-0.00007, 0, 1.0, 2.0, 0.0),
        (0.00004, 0, 2.0, 0.0, -2.0),
        (0.00004, 0, 0.0, 3.0, 0.0),
        (0.00003, 0, 1.0, 1.0, -2.0),
        (0.00003, 0, 2.0, 0.0, 2.0),
        (-0.00003, 0, 1.0, 1.0, 2.0),
        (0.00003, 0, 1.0, -1.0, 2.0),
        (-0.00002, 0, 1.0, -1.0, -2.0),
        (-0.00002, 0, 3.0, 1.0, 0.0),
        (0.00002, 0, 4.0, 0.0, 0.0),
    ];
    let mut correction = -0.00017 * omega.sin();
    for (c, e_power, a, b, d) in terms {
        correction += c * e.powi(e_power) * (a * mp + b * m + d * f).sin();
    }
    // Planetary arguments in degrees: constant, per lunation, and per T squared.
    #[rustfmt::skip]
    let planetary: [(f64, f64, f64, f64); 14] = [
        (299.77, 0.107408, -0.009173, 0.000325),
        (251.88, 0.016321, 0.0, 0.000165),
        (251.83, 26.651886, 0.0, 0.000164),
        (349.42, 36.412478, 0.0, 0.000126),
        (84.66, 18.206239, 0.0, 0.000110),
        (141.74, 53.303771, 0.0, 0.000062),
        (207.14, 2.453732, 0.0, 0.000060),
        (154.84, 7.306860, 0.0, 0.000056),
        (34.52, 27.261239, 0.0, 0.000047),
        (207.19, 0.121824, 0.0, 0.000042),
        (291.34, 1.844379, 0.0, 0.000040),
        (161.72, 24.198154, 0.0, 0.000037),
        (239.56, 25.513099, 0.0, 0.000035),
        (331.55, 3.592518, 0.0, 0.000023),
    ];
    for (base, per_lunation, per_t2, amplitude) in planetary {
        correction += amplitude * rad(base + per_lunation * k + per_t2 * t2).sin();
    }
    let jde = jde + correction;
    let year = 2000.0 + (jde - 2_451_545.0) / GREGORIAN_YEAR_DAYS;
    jde - delta_t(year) / 86_400.0
}

/// The new and full moons in `from..to`, in time order, over 1900-01-01 to 2100-01-01 UTC; see the
/// module documentation for the time basis and accuracy.
pub fn lunar_phases(from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<LunarPhase> {
    let from = from.max(Utc.with_ymd_and_hms(1900, 1, 1, 0, 0, 0).unwrap());
    let to = to.min(range_end());
    // A lunation near a `from` beyond the range could fall outside the representable times.
    if from >= to {
        return Vec::new();
    }
    let at = |ms: f64| Utc.timestamp_millis_opt(ms.round() as i64).unwrap();
    // Lunations are counted in halves, the new moons at the even ones; start a lunation early.
    let year = 1970.0 + from.timestamp() as f64 / 86_400.0 / GREGORIAN_YEAR_DAYS;
    let mut half = ((year - 2000.0) * 12.3685 * 2.0).floor() as i64 - 2;
    let mut phases = Vec::new();
    loop {
        let jd = phase_jd(half as f64 / 2.0);
        let time = at((jd - UNIX_EPOCH_JD) * 86_400_000.0);
        if time >= to {
            return phases;
        }
        if time >= from {
            let phase = if half % 2 == 0 {
                MoonPhase::New
            } else {
                MoonPhase::Full
            };
            phases.push(LunarPhase { phase, time });
        }
        half += 1;
    }
}

/// Moon Phases: a circle above the bar holding each new moon and below the bar holding each full
/// moon, and each bar tinted as the moon waxes or wanes.
#[derive(Clone, Debug)]
pub struct LunarPhases {
    values: IndicatorValues,
    new_color: Color32,
    full_color: Color32,
    waxing_color: Color32,
    waning_color: Color32,
    visible: bool,
    /// Shown, with no marks or tints, while the chart interval is a month or longer.
    notice: Option<crate::studies::StudyTable>,
}

impl LunarPhases {
    /// Create the study.
    pub fn new() -> Self {
        Self {
            values: IndicatorValues::new(),
            // Opaque colours that stand out from both the light and the dark chart background.
            new_color: palette::BLUE,
            full_color: palette::GRAY,
            // Faint tints in the colours of the circles that start them.
            waxing_color: palette::BLUE.gamma_multiply_u8(13),
            waning_color: palette::GRAY.gamma_multiply_u8(13),
            visible: true,
            notice: None,
        }
    }

    /// The values over `data`, every bar of which has a finite high and low.
    fn compute(data: &[Bar]) -> IndicatorValues {
        let mut values = IndicatorValues::missing(data.len());
        if !data.is_empty() {
            // All four columns exist, so a bar with one phase still has a value per line.
            values.set_value(3, 0, f64::NAN);
        }
        let [.., before, last] = data else {
            return values;
        };
        let end = last.time + (last.time - before.time);
        let first = data[0].time;
        let phases = lunar_phases(first.checked_sub_signed(PHASE_GAP).unwrap_or(first), end);
        for &LunarPhase { phase, time } in phases.iter().filter(|p| p.time >= first) {
            let bar = data.partition_point(|b| b.time <= time) - 1;
            let (line, price) = match phase {
                MoonPhase::New => (0, data[bar].high),
                MoonPhase::Full => (1, data[bar].low),
            };
            if values.value(line, bar).is_none() {
                values.set_value(line, bar, price);
            }
        }
        // A bar takes the state after the last phase before the end of its interval, which past
        // the supported range is unknown.
        let (mut seen, supported) = (0, range_end());
        for (bar, b) in data.iter().enumerate() {
            let until = data.get(bar + 1).map_or(end, |next| next.time);
            if until > supported {
                break;
            }
            seen += phases[seen..].iter().take_while(|p| p.time < until).count();
            if let Some(latest) = seen.checked_sub(1).map(|i| phases[i].phase) {
                let line = match latest {
                    MoonPhase::New => 2,
                    MoonPhase::Full => 3,
                };
                values.set_value(line, bar, b.close);
            }
        }
        values
    }
}

impl Default for LunarPhases {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for LunarPhases {
    fn name(&self) -> &str {
        "Moon Phases"
    }

    fn desc(&self) -> &str {
        "Moon Phases - New and full moons marked beside the bars that hold them, and each bar \
         tinted as the moon waxes or wanes"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        if self.notice.is_some() {
            let mut values = IndicatorValues::missing(data.len());
            if !data.is_empty() {
                // All four columns exist, as in `compute`, so the legend keeps its lines.
                values.set_value(3, 0, f64::NAN);
            }
            self.values = values;
            return;
        }
        let mut values = std::mem::take(&mut self.values);
        let finite = |b: &Bar| b.high.is_finite() && b.low.is_finite();
        // The last usable bar before the change owns the phases up to the first changed bar, and
        // the bar before it gives the length of the last bar.
        let from = usable_behind(1, finite)(data, from.min(values.len()).min(data.len()));
        update_window(&mut values, data, from, usable_behind(1, finite), |data| {
            over_finite_bars(data, finite, Self::compute)
        });
        self.values = values;
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
        use crate::studies::PlotType::{BackgroundColor, Circles};
        let (color, width, plot_type) = match line {
            0 => (self.new_color, 2.0, Circles),
            1 => (self.full_color, 2.0, Circles),
            2 => (self.waxing_color, 1.0, BackgroundColor),
            _ => (self.waning_color, 1.0, BackgroundColor),
        };
        crate::studies::PlotStyle {
            color,
            width,
            pattern: crate::model::LineStyle::Solid,
            plot_type,
            visible: true,
        }
    }

    fn plot_color_only(&self, line: usize) -> bool {
        // A tint has only a colour to choose.
        line >= 2
    }

    fn plot_shape_side(&self, line: usize) -> crate::studies::ShapeSide {
        // New moons sit above their bar and full moons below it, beyond the price they hold.
        match line {
            0 => crate::studies::ShapeSide::Above,
            1 => crate::studies::ShapeSide::Below,
            _ => crate::studies::ShapeSide::Centred,
        }
    }

    fn plot_circles_beside(&self, line: usize) -> bool {
        line < 2
    }

    fn set_bar_clock(&mut self, clock: &crate::model::BarClock) -> bool {
        let long = clock.timeframe().is_some_and(|interval| {
            interval.duration_ms() >= crate::model::Timeframe::Month1.duration_ms()
        });
        if long == self.notice.is_some() {
            return false;
        }
        self.notice = long.then(|| crate::studies::StudyTable {
            title: "Moon Phases".to_owned(),
            columns: vec!["Interval".to_owned()],
            rows: vec![vec![crate::studies::StudyCell::Text(
                "Moon phases show on intervals shorter than 1M".into(),
            )]],
            ..Default::default()
        });
        true
    }

    fn table(&self) -> Option<&crate::studies::StudyTable> {
        self.notice.as_ref()
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn colors(&self) -> Vec<Color32> {
        vec![
            self.new_color,
            self.full_color,
            self.waxing_color,
            self.waning_color,
        ]
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        let own = [
            &mut self.new_color,
            &mut self.full_color,
            &mut self.waxing_color,
            &mut self.waning_color,
        ];
        for (own, color) in own.into_iter().zip(colors) {
            *own = color;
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

    fn line_names(&self) -> Vec<String> {
        ["New Moon", "Full Moon", "Waxing Moon", "Waning Moon"]
            .map(String::from)
            .to_vec()
    }

    fn legend_lines(&self) -> Vec<usize> {
        // The tints hold the close, which the legend would only repeat.
        vec![0, 1]
    }

    fn alert_outputs(&self) -> Vec<(usize, String)> {
        // The tints only colour the background.
        self.line_names().into_iter().take(2).enumerate().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    /// The phases agree with the minute of published almanac times, and with the example of Meeus
    /// chapter 49, the new moon of 1977-02-18 at 03:37:42 in dynamical time, at the edges of the
    /// supported range too.
    #[test]
    fn phases_match_published_times() {
        use MoonPhase::{Full, New};
        let published = [
            (New, utc(1977, 2, 18, 3, 36)),
            (New, utc(2000, 1, 6, 18, 14)),
            (Full, utc(2000, 1, 21, 4, 40)),
            (New, utc(2024, 1, 11, 11, 57)),
            (Full, utc(2024, 1, 25, 17, 54)),
            (Full, utc(2024, 3, 25, 7, 0)),
            (New, utc(2024, 4, 8, 18, 21)),
            (Full, utc(2024, 4, 23, 23, 49)),
        ];
        for (phase, expected) in published {
            let found = lunar_phases(
                expected - chrono::Duration::days(1),
                expected + chrono::Duration::days(1),
            );
            assert_eq!(found.len(), 1, "{expected}");
            assert_eq!(found[0].phase, phase, "{expected}");
            // The almanac gives the minute, which the phase is within.
            assert!(
                (found[0].time - expected).num_seconds().abs() <= 60,
                "{expected}"
            );
        }
        // Adjacent intervals give the phases of their union.
        let cut = utc(2024, 2, 10, 0, 0);
        let mut split = lunar_phases(utc(2024, 1, 1, 0, 0), cut);
        split.extend(lunar_phases(cut, utc(2024, 4, 1, 0, 0)));
        assert_eq!(
            split,
            lunar_phases(utc(2024, 1, 1, 0, 0), utc(2024, 4, 1, 0, 0))
        );
        assert!(lunar_phases(utc(1899, 1, 1, 0, 0), utc(1900, 1, 1, 0, 0)).is_empty());
        assert!(lunar_phases(utc(2100, 1, 1, 0, 0), utc(2101, 1, 1, 0, 0)).is_empty());
        assert!(lunar_phases(DateTime::<Utc>::MAX_UTC, DateTime::<Utc>::MAX_UTC).is_empty());
    }

    /// The study marks a phase on the bar holding it, new moons at the high and full moons at the
    /// low, and tints the bars waxing from the bar holding a new moon to the bar before the one
    /// holding the next full moon and waning from there, the bars before the first phase in the
    /// state of the phase before them. A series with earlier bars loaded in front or later bars
    /// cut off marks and tints the same bars, once each, and each tint can be recoloured.
    #[test]
    fn study_marks_each_phase_once_and_tints_the_bars_between() {
        // Weekday bars from 2024-01-08; the new moon of Thursday 11 January at 11:57 and the full
        // moon of Thursday 25 January at 17:54 fall on their own bars, after the full moon of
        // 27 December 2023 at 00:33 and before the new moon of 9 February at 22:59.
        let bars: Vec<Bar> = (0..24)
            .map(|i| utc(2024, 1, 8, 0, 0) + chrono::Duration::days(i))
            .filter(|t| t.weekday().number_from_monday() <= 5)
            .map(|t| Bar::new(t, 10.0, 12.0, 8.0, 11.0, 1.0))
            .collect();
        let mut study = LunarPhases::new();
        study.calculate(&bars);
        let marked =
            |study: &LunarPhases, bars: &[Bar], line: usize| -> Vec<(DateTime<Utc>, f64)> {
                bars.iter()
                    .enumerate()
                    .filter_map(|(i, b)| study.values().value(line, i).map(|v| (b.time, v)))
                    .collect()
            };
        assert_eq!(marked(&study, &bars, 0), [(utc(2024, 1, 11, 0, 0), 12.0)]);
        assert_eq!(marked(&study, &bars, 1), [(utc(2024, 1, 25, 0, 0), 8.0)]);
        // A bar's interval ends at the next bar, so 24 January ends before the full moon and
        // 31 January before the new moon; the tints hold the close.
        let coloured =
            |first: usize, last: usize| bars[first..=last].iter().map(|b| (b.time, 11.0));
        assert_eq!(
            marked(&study, &bars, 2),
            coloured(3, 12).collect::<Vec<_>>()
        );
        assert_eq!(
            marked(&study, &bars, 3),
            coloured(0, 2).chain(coloured(13, 17)).collect::<Vec<_>>()
        );
        let mut tail = LunarPhases::new();
        tail.calculate(&bars[2..]);
        for line in 0..4 {
            // Its first bar, 10 January, still follows the full moon of 27 December.
            let mut expected = marked(&study, &bars, line);
            expected.retain(|&(time, _)| time >= bars[2].time);
            assert_eq!(marked(&tail, &bars[2..], line), expected);
        }
        // A later bar moves the end of the last bar's interval, not the marks.
        let mut longer = bars.clone();
        longer.push(Bar::new(utc(2024, 2, 1, 0, 0), 10.0, 12.0, 8.0, 11.0, 1.0));
        study.update(&longer, bars.len());
        let mut fresh = LunarPhases::new();
        fresh.calculate(&longer);
        for line in 0..4 {
            assert_eq!(marked(&study, &longer, line), marked(&fresh, &longer, line));
        }
        let tint = |color| crate::studies::PlotStyle {
            color,
            width: 1.0,
            pattern: crate::model::LineStyle::Solid,
            plot_type: crate::studies::PlotType::BackgroundColor,
            visible: true,
        };
        study.set_color(2, Color32::from_rgb(1, 2, 3));
        assert_eq!(study.plot_style(2), tint(Color32::from_rgb(1, 2, 3)));
        assert_eq!(
            study.plot_style(3),
            tint(palette::GRAY.gamma_multiply_u8(13))
        );
    }

    /// On a chart interval of a month or longer the study marks and tints nothing and shows a
    /// notice; on a shorter one it draws, and switching back brings the marks back.
    #[test]
    fn study_draws_nothing_on_monthly_and_longer_intervals() {
        use crate::model::{BarClock, Timeframe};
        let bars: Vec<Bar> = (0..24)
            .map(|i| utc(2022 + i / 12, 1 + (i % 12) as u32, 1, 0, 0))
            .map(|t| Bar::new(t, 10.0, 12.0, 8.0, 11.0, 1.0))
            .collect();
        let drawn = |study: &LunarPhases| {
            (0..4).any(|line| (0..bars.len()).any(|bar| study.values().value(line, bar).is_some()))
        };
        for (interval, supported) in [
            (Timeframe::Month1, false),
            (
                Timeframe::Months(std::num::NonZeroU32::new(3).unwrap()),
                false,
            ),
            (
                Timeframe::Weeks(std::num::NonZeroU32::new(5).unwrap()),
                false,
            ),
            (Timeframe::Week1, true),
            (Timeframe::Day1, true),
        ] {
            let mut study = LunarPhases::new();
            study.set_bar_clock(&BarClock::new(interval));
            study.calculate(&bars);
            assert_eq!(drawn(&study), supported, "{interval:?}");
            assert_eq!(study.table().is_none(), supported, "{interval:?}");
        }
        let mut study = LunarPhases::new();
        assert!(study.set_bar_clock(&BarClock::new(Timeframe::Month1)));
        study.calculate(&bars);
        assert_eq!(
            study.table().map(|table| &table.rows[0][0]),
            Some(&crate::studies::StudyCell::Text(
                "Moon phases show on intervals shorter than 1M".into()
            ))
        );
        assert!(study.set_bar_clock(&BarClock::new(Timeframe::Day1)));
        study.calculate(&bars);
        assert!(drawn(&study) && study.table().is_none());
    }
}
