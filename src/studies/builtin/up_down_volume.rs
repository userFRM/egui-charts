//! Volume classified by the direction of host-supplied lower-timeframe candles.
//!
//! A rising candle contributes to up volume; a falling candle to down volume. When open
//! equals close, a close above the previous intrabar close counts as up, one below it as down,
//! and one at it takes the side of the intrabar before; a first intrabar at its open counts as
//! up. Up volume is positive, down volume negative and delta their sum. Missing intrabar
//! history has no value; the parent candle's volume is never substituted for it. The Timeframe
//! input chooses the candles' interval, read as chosen when it is no longer than the
//! chart's; a longer or trade-based one is not read, and the study shows a table saying so.
//! While no loaded chart bar has volume, the pane says that the symbol's data has no volume.

use super::lower_interval;
use crate::model::LineStyle;
use crate::model::{Bar, BarClock, Timeframe};
use crate::scales::StudyFormat;
use crate::studies::palette;
use crate::studies::{
    Indicator, IndicatorValues, InputValue, PlotStyle, PlotType, StudyData, StudyDataRequest,
    StudyInput, StudyTable,
};
use egui::Color32;

/// Up and down volume from intrabars supplied by the host, in a separate pane.
#[derive(Clone, Debug)]
pub struct UpDownVolume {
    clock: BarClock,
    /// The chosen lower interval and whether it is in use.
    lower: lower_interval::Choice,
    values: IndicatorValues,
    colors: [Color32; 3],
    visible: bool,
    /// Shown while the chosen lower interval is not read.
    notice: Option<StudyTable>,
    /// Shown while no chart bar has volume.
    volume: lower_interval::NoVolume,
}

impl UpDownVolume {
    /// One-minute intrabars on a one-minute chart until the chart supplies its interval.
    /// A new study keeps one minute as its Timeframe for when Use custom timeframe is on.
    /// Hosts answer [`Indicator::data_requests`] through the chart or `update_data`.
    pub fn new() -> Self {
        Self {
            clock: BarClock::new(Timeframe::Min1),
            lower: lower_interval::Choice::holding(Timeframe::Min1),
            values: IndicatorValues::new(),
            colors: [
                palette::GREEN.gamma_multiply_u8(102),
                palette::DOWN.gamma_multiply_u8(102),
                palette::GRAY,
            ],
            visible: true,
            notice: None,
            volume: lower_interval::NoVolume::default(),
        }
    }

    fn lower_timeframe(&self) -> Option<Timeframe> {
        lower_interval::lower_timeframe(&self.clock, self.lower.in_use())
    }
    fn calculate_intrabars(&mut self, data: &[Bar], intrabars: &[Bar], from: usize) {
        let from = from.min(self.values.len()).min(data.len());
        if from == 0 || intrabars.is_empty() {
            self.values = IndicatorValues::missing(data.len());
        } else {
            self.values.truncate(from);
            self.values
                .resize(data.len(), crate::studies::IndicatorValue::None);
        }
        if intrabars.is_empty() {
            return;
        }
        let Some(lower) = self.lower_timeframe() else {
            return;
        };
        let ranges = lower_interval::nest(&self.clock, lower, data, intrabars, from);
        let mut sides = lower_interval::Sides::new(intrabars);
        for (i, range) in (from..).zip(ranges) {
            if !range.is_empty() && data[i].close.is_finite() {
                let flow = sides.flow(range);
                for (line, value) in [flow.up, flow.down, flow.up + flow.down]
                    .into_iter()
                    .enumerate()
                {
                    self.values.set_value(line, i, value);
                }
            }
        }
    }
}

impl Default for UpDownVolume {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for UpDownVolume {
    fn name(&self) -> &str {
        "Up/Down Volume"
    }
    fn desc(&self) -> &str {
        "Up and down volume from lower-timeframe candles supplied by the host"
    }
    fn inputs(&self) -> Vec<StudyInput> {
        self.lower.inputs(&self.clock).to_vec()
    }
    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        if !self.lower.set(id, &value) {
            return Err(crate::studies::StudyError::rejected(&self.inputs(), id));
        }
        self.notice = lower_interval::notice(self.name(), &self.clock, self.lower.in_use());
        self.calculate_intrabars(&[], &[], 0);
        Ok(())
    }
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        self.lower_timeframe()
            .map(lower_interval::request)
            .into_iter()
            .collect()
    }
    fn update_data(&mut self, data: &[Bar], from: usize, sources: &[StudyData<'_>]) {
        self.volume.update("Up/Down Volume", data, from);
        let from = from.min(self.values.len()).min(data.len());
        let intrabars = match self.lower_timeframe() {
            Some(lower) => {
                match lower_interval::reply(&lower_interval::request(lower), from, sources) {
                    Some(bars) => bars,
                    None => return,
                }
            }
            None => &[],
        };
        self.calculate_intrabars(data, intrabars, from);
    }
    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.set_bar_clock(&self.clock.for_timeframe(timeframe));
    }
    fn set_bar_clock(&mut self, clock: &BarClock) -> bool {
        let changed = self.clock != *clock;
        self.clock = clock.clone();
        self.notice = lower_interval::notice(self.name(), &self.clock, self.lower.in_use());
        changed
    }
    fn calculate(&mut self, data: &[Bar]) {
        self.volume.update("Up/Down Volume", data, 0);
        self.calculate_intrabars(data, &[], 0);
    }
    fn is_incremental(&self) -> bool {
        true
    }
    fn is_overlay(&self) -> bool {
        false
    }
    fn value_format(&self) -> StudyFormat {
        StudyFormat::Volume
    }
    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: 1.0,
            pattern: LineStyle::Solid,
            plot_type: if line == 2 {
                PlotType::Dashes
            } else {
                PlotType::Columns
            },
            visible: true,
        }
    }
    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        (line == 2)
            .then(|| {
                self.values.value(2, bar).map(|delta| {
                    let [r, g, b, _] =
                        self.colors[usize::from(delta <= 0.0)].to_srgba_unmultiplied();
                    Color32::from_rgb(r, g, b)
                })
            })
            .flatten()
    }
    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn table(&self) -> Option<&StudyTable> {
        self.volume.notice().or(self.notice.as_ref())
    }
    fn colors(&self) -> Vec<Color32> {
        self.colors.to_vec()
    }
    fn set_colors(&mut self, colors: Vec<Color32>) {
        for (old, new) in self.colors.iter_mut().zip(colors) {
            *old = new;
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
        ["Up Volume", "Down Volume", "Delta"]
            .map(String::from)
            .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use crate::model::Bar;
    use crate::studies::*;
    use chrono::{TimeZone, Utc};

    /// Candle direction, doji ties across parent bars and missing intrabar history stay distinct.
    #[test]
    fn up_down_volume_uses_host_intrabar_directions() {
        use crate::model::{BarClock, Timeframe};
        use crate::studies::{StudyData, StudyDataRequest};
        let requested_interval = |study: &dyn Indicator| {
            study
                .data_requests()
                .first()
                .and_then(|request| request.timeframe)
        };
        let update = |study: &mut dyn Indicator, data: &[Bar], timeframe, bars: &[Bar]| {
            study.update_data(
                data,
                0,
                &[StudyData {
                    request: StudyDataRequest {
                        metric: None,
                        symbol: String::new(),
                        timeframe: Some(timeframe),
                    },
                    bars,
                    clock: BarClock::new(timeframe),
                    instrument: None,
                    timeframe,
                    chart: None,
                }],
            );
        };
        let mut study = ConfiguredStudy::new(
            IndicatorFactory::new()
                .create("Up/Down Volume")
                .expect("Up/Down Volume study"),
        );
        study.set_timeframe(Timeframe::Day1);
        assert_eq!(requested_interval(&study), Some(Timeframe::Min5));
        study.set_bar_clock(&BarClock::new(Timeframe::Min5));
        assert_eq!(requested_interval(&study), Some(Timeframe::Min1));
        study.set_bar_clock(&BarClock::new(Timeframe::Ms100));
        assert_eq!(requested_interval(&study), None);
        study.set_bar_clock(&BarClock::new(Timeframe::Min5));
        let bars: Vec<_> = [0, 5, 10, 15]
            .into_iter()
            .map(|m| {
                Bar::new(
                    Utc.timestamp_opt(m * 60, 0).unwrap(),
                    10.0,
                    10.0,
                    10.0,
                    10.0,
                    999.0,
                )
            })
            .collect();
        let intrabars: Vec<_> = [
            (0, 10.0, 11.0, 10.0),
            (1, 11.0, 10.0, 20.0),
            (2, 10.0, 10.0, 30.0),
            (5, 9.0, 9.0, 40.0),
            (6, 9.0, 9.0, 50.0),
            (15, 12.0, 13.0, 0.0),
        ]
        .into_iter()
        .map(|(m, o, c, v)| {
            Bar::new(
                Utc.timestamp_opt(m * 60, 0).unwrap(),
                o,
                o.max(c),
                o.min(c),
                c,
                v,
            )
        })
        .collect();
        update(&mut study, &bars, Timeframe::Min1, &intrabars);
        // First parent: up=10, down=-20-30 (the doji at the previous close stays falling),
        // delta=-40. Next: -40-50=-90.
        for (i, want) in [
            [Some(10.0), Some(-50.0), Some(-40.0)],
            [Some(0.0), Some(-90.0), Some(-90.0)],
            [None; 3],
            [Some(0.0); 3],
        ]
        .into_iter()
        .enumerate()
        {
            for (line, expected) in want.into_iter().enumerate() {
                assert_eq!(
                    study.values().value(line, i),
                    expected,
                    "bar {i}, line {line}"
                );
            }
        }
        // A stale interval is unavailable; malformed snapshots leave the accepted values intact.
        update(&mut study, &bars, Timeframe::Min5, &intrabars);
        assert_eq!(study.values().value(0, 0), None);
        update(&mut study, &bars, Timeframe::Min1, &intrabars);
        for invalid in [
            {
                let mut invalid = intrabars.clone();
                invalid[1].time = invalid[0].time;
                invalid
            },
            {
                let mut invalid = intrabars.clone();
                invalid[0].volume = -1.0;
                invalid
            },
            {
                let mut invalid = intrabars.clone();
                invalid[0].open = f64::NAN;
                invalid
            },
        ] {
            update(&mut study, &bars, Timeframe::Min1, &invalid);
            assert_eq!(study.values().value(2, 0), Some(-40.0));
        }
        let mut corrected = intrabars;
        corrected[0].volume = 15.0;
        update(&mut study, &bars, Timeframe::Min1, &corrected);
        assert_eq!(study.values().value(2, 0), Some(-35.0));
        update(&mut study, &bars, Timeframe::Min1, &[]);
        assert_eq!(study.values().value(0, 0), None);
        // Custom intervals must nest their intrabars without rounding long bars to dates; a chart
        // of whole days reads five-minute candles, as a daily chart does.
        for (seconds, lower) in [
            (90, Timeframe::Sec1),
            (90_000, Timeframe::Hour1),
            (172_800, Timeframe::Min5),
        ] {
            let timeframe = Timeframe::Custom(std::num::NonZeroU64::new(seconds).unwrap());
            study.set_timeframe(timeframe);
            assert_eq!(requested_interval(&study), Some(lower));
            let bar = |second| {
                Bar::new(
                    Utc.timestamp_opt(second, 0).unwrap(),
                    1.0,
                    2.0,
                    1.0,
                    2.0,
                    1.0,
                )
            };
            let seconds = seconds as i64;
            update(
                &mut study,
                &[bar(0), bar(seconds)],
                lower,
                &[0, seconds - lower.duration_ms() / 1000, seconds].map(bar),
            );
            assert_eq!(study.values().value(0, 0), Some(2.0));
            assert_eq!(study.values().value(0, 1), Some(1.0));
        }
        // On a five-minute chart a chosen lower interval no longer than the chart's is read as
        // chosen, also when it equals the chart's or does not divide it. A longer or trade-based
        // one is read neither as chosen nor replaced, and the study's table says so. Unset, the
        // study reads one-minute candles, which its input names.
        study.set_bar_clock(&BarClock::new(Timeframe::Min5));
        let custom = |s| Timeframe::Custom(std::num::NonZeroU64::new(s).unwrap());
        for (chosen, wanted, notice) in [
            (Some(Timeframe::Sec30), Some(Timeframe::Sec30), None),
            (Some(Timeframe::Min5), Some(Timeframe::Min5), None),
            (Some(custom(180)), Some(custom(180)), None),
            (
                Some(Timeframe::Hour1),
                None,
                Some("1h is not used: choose 5min or shorter"),
            ),
            (
                Some(Timeframe::Ticks(std::num::NonZeroU64::MIN)),
                None,
                Some("1t is not used: choose 5min or shorter"),
            ),
            (None, Some(Timeframe::Min1), None),
        ] {
            study
                .set_input("lower_interval", InputValue::Timeframe(chosen))
                .unwrap();
            assert_eq!(requested_interval(&study), wanted, "{chosen:?}");
            let shown = study.table().map(|table| {
                assert_eq!(table.title, "Up/Down Volume");
                table.rows.clone()
            });
            assert_eq!(
                shown,
                notice.map(|text| vec![vec![StudyCell::Text(text.into())]]),
                "{chosen:?}"
            );
        }
        assert!(matches!(
            study.inputs()[0].kind,
            InputKind::AutoTimeframe(Some(Timeframe::Min1))
        ));
        study
            .set_input(
                "lower_interval",
                InputValue::Timeframe(Some(Timeframe::Sec30)),
            )
            .unwrap();
        let candle = |s: i64, o: f64, c: f64, v: f64| {
            Bar::new(
                Utc.timestamp_opt(s, 0).unwrap(),
                o,
                o.max(c),
                o.min(c),
                c,
                v,
            )
        };
        // 0:00 rises (+7), 0:30 falls (-3); the doji at 5:00 closes below 10, so it falls (-5).
        let half_minutes = [
            candle(0, 10.0, 11.0, 7.0),
            candle(30, 11.0, 10.0, 3.0),
            candle(300, 9.0, 9.0, 5.0),
        ];
        update(&mut study, &bars, Timeframe::Sec30, &half_minutes);
        for (i, want) in [
            [Some(7.0), Some(-3.0), Some(4.0)],
            [Some(0.0), Some(-5.0), Some(-5.0)],
        ]
        .into_iter()
        .enumerate()
        {
            for (line, expected) in want.into_iter().enumerate() {
                assert_eq!(
                    study.values().value(line, i),
                    expected,
                    "bar {i}, line {line}"
                );
            }
        }
        // The automatic interval's candles no longer answer the request.
        update(&mut study, &bars, Timeframe::Min1, &corrected);
        assert_eq!(study.values().value(2, 0), None);
        // A chosen daily interval on weekly bars west of UTC: candles stamped 00:00 UTC belong to
        // the week of their date. Weeks open at local Monday midnight, 05:00 UTC on 5 and 12
        // January 1970; Sunday the 11th falls (-4), Monday the 12th rises (+10).
        study.set_bar_clock(
            &BarClock::new(Timeframe::Week1)
                .with_timezone(crate::model::TimezoneId::fixed_offset(-5 * 3_600).unwrap()),
        );
        study
            .set_input(
                "lower_interval",
                InputValue::Timeframe(Some(Timeframe::Day1)),
            )
            .unwrap();
        assert_eq!(requested_interval(&study), Some(Timeframe::Day1));
        let weeks = [4, 11].map(|d| candle(d * 86_400 + 5 * 3_600, 1.0, 1.0, 999.0));
        let days = [
            candle(10 * 86_400, 2.0, 1.0, 4.0),
            candle(11 * 86_400, 1.0, 2.0, 10.0),
        ];
        update(&mut study, &weeks, Timeframe::Day1, &days);
        for (i, want) in [[0.0, -4.0, -4.0], [10.0, 0.0, 10.0]]
            .into_iter()
            .enumerate()
        {
            for (line, expected) in want.into_iter().enumerate() {
                assert_eq!(
                    study.values().value(line, i),
                    Some(expected),
                    "week {i}, line {line}"
                );
            }
        }
        #[cfg(feature = "widget")]
        {
            use crate::model::{BarData, Instrument};
            use crate::widget::{Chart, test_frames::frame};
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_timeframe(Timeframe::Min5);
            chart.set_symbol("OLD");
            chart.set_instrument(Some(Instrument::new("OLD")));
            chart.add_indicator(Box::new(UpDownVolume::new()));
            chart.set_symbol("NEW");
            chart.set_instrument(Some(Instrument::new("NEW")));
            let request = chart.study_data_requests().pop().unwrap();
            assert_eq!(request.symbol, "NEW");
            chart.set_study_data(request, vec![bars[0].clone()], Some(Instrument::new("NEW")));
            frame(&egui::Context::default(), &mut chart, 0.0, Vec::new());
            assert_eq!(
                chart.indicators().next().unwrap().1.values().value(0, 0),
                Some(999.0)
            );
        }
    }
}
