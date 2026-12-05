use crate::model::{Bar, LineStyle};
use crate::studies::palette;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues, PlotStyle, PlotType};
use chrono::Duration;
use egui::Color32;
use std::collections::VecDeque;

/// The bar price a 52-week extreme is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Close,
    High,
    Low,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::High => "High",
            Self::Low => "Low",
        }
    }
    fn price(self, bar: &Bar) -> f64 {
        match self {
            Self::Close => bar.close,
            Self::High => bar.high,
            Self::Low => bar.low,
        }
    }
}

/// High source choices in saved order.
const HIGH_SOURCES: [Source; 2] = [Source::Close, Source::High];
/// Low source choices in saved order.
const LOW_SOURCES: [Source; 2] = [Source::Close, Source::Low];
/// Colour of both 52-week levels, `#5D606B`.
const LEVEL_GREY: Color32 = Color32::from_rgb(93, 96, 107);

/// Close position in the high-low range over the inclusive last 364 days.
///
/// `(close - lowest_low) / (highest_high - lowest_low) * 100`, or 50 for a flat range.
/// Bars before 52 weeks of history have no value, regardless of the bar interval.
#[derive(Clone, Debug)]
pub struct Week52HighLow {
    values: IndicatorValues,
    state: State,
    colors: Vec<Color32>,
    visible: bool,
}

impl Week52HighLow {
    /// Create a 52-week high/low percentage study.
    pub fn new() -> Self {
        Self {
            values: IndicatorValues::new(),
            state: State::default(),
            colors: vec![palette::PINK],
            visible: true,
        }
    }
}

impl Default for Week52HighLow {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for Week52HighLow {
    fn value_format(&self) -> crate::scales::StudyFormat {
        crate::scales::StudyFormat::Percent
    }

    fn name(&self) -> &str {
        "52W HL%"
    }

    fn desc(&self) -> &str {
        "52-Week High/Low Percentage - Close position within the last 364 days"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        self.state.run(
            data,
            from,
            &mut self.values,
            [Source::High, Source::Low],
            |bar| [bar.high, bar.low, bar.close].iter().all(|x| x.is_finite()),
            |bar, high, low| {
                IndicatorValue::Single(if high == low {
                    50.0
                } else {
                    (bar.close - low) / (high - low) * 100.0
                })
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
        vec!["52W HL%".to_string()]
    }
}

/// The current 52-week high and low as two horizontal levels across the chart: the highest
/// chosen high price and the lowest chosen low price, closes by default, over the inclusive
/// last 364 days up to the latest bar with usable prices. Every bar holds those two levels, and
/// a new extreme moves them on every bar. Older saves retain the bars' highs and lows and their
/// own plot styles. Before 52 weeks of history, regardless of the bar interval, no bar has a value.
#[derive(Clone, Debug)]
pub struct Week52HighLowLevels {
    high_source: Source,
    low_source: Source,
    values: IndicatorValues,
    /// Each bar's own window extremes, from which the current pair is read.
    rolling: IndicatorValues,
    /// The pair every bar of `values` holds, if any.
    current: Option<[f64; 2]>,
    state: State,
    colors: Vec<Color32>,
    visible: bool,
}

impl Week52HighLowLevels {
    /// Create a 52-week high and low study.
    pub fn new() -> Self {
        Self {
            high_source: Source::Close,
            low_source: Source::Close,
            values: IndicatorValues::new(),
            rolling: IndicatorValues::new(),
            current: None,
            state: State::default(),
            colors: vec![LEVEL_GREY; 2],
            visible: true,
        }
    }
}

impl Default for Week52HighLowLevels {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for Week52HighLowLevels {
    crate::studies::inputs::study_inputs!(self;
        high_source: choice("High source", HIGH_SOURCES),
        low_source: choice("Low source", LOW_SOURCES)
    ; {});

    fn name(&self) -> &str {
        "52W High/Low"
    }

    fn desc(&self) -> &str {
        "52-Week High/Low - Current chosen price extremes of the last 364 days"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }
    fn update(&mut self, data: &[Bar], from: usize) {
        let sources = [self.high_source, self.low_source];
        let usable = |bar: &Bar| sources.iter().all(|source| source.price(bar).is_finite());
        self.state.run(
            data,
            from,
            &mut self.rolling,
            sources,
            usable,
            |_, high, low| IndicatorValue::Multiple(vec![high, low]),
        );
        // The window of the latest bar with usable prices sets both levels on every bar.
        let current = data
            .iter()
            .rposition(usable)
            .and_then(|at| Some([self.rolling.value(0, at)?, self.rolling.value(1, at)?]));
        let bits = |pair: Option<[f64; 2]>| pair.map(|pair| pair.map(f64::to_bits));
        if bits(current) != bits(self.current) {
            self.current = current;
            self.values.clear();
        }
        self.values.truncate(data.len());
        while self.values.len() < data.len() {
            self.values
                .push_lines(self.current.as_ref().map_or(&[][..], |pair| &pair[..]));
        }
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
        for (kept, color) in self.colors.iter_mut().zip(colors) {
            *kept = color;
        }
    }

    fn plot_style(&self, line: usize) -> PlotStyle {
        PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(LEVEL_GREY),
            width: 2.0,
            pattern: LineStyle::Dotted,
            plot_type: PlotType::Line,
            visible: true,
        }
    }

    fn is_overlay(&self) -> bool {
        true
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
        vec!["52W High".to_string(), "52W Low".to_string()]
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    processed: usize,
    first: Option<chrono::DateTime<chrono::Utc>>,
    extremes: [VecDeque<usize>; 2],
}

impl State {
    fn run(
        &mut self,
        data: &[Bar],
        from: usize,
        values: &mut IndicatorValues,
        prices: [Source; 2],
        usable: impl Fn(&Bar) -> bool,
        output: impl Fn(&Bar, f64, f64) -> IndicatorValue,
    ) {
        let len = values.len();
        let from = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            *self = Self::default();
            0
        };
        values.truncate(from);
        // Commit completed bars only. Revisions of the developing bar leave the queues intact.
        for at in self.processed..data.len() {
            let bar = &data[at];
            let last = at + 1 == data.len();
            let value = if usable(bar) {
                let first = self.first.unwrap_or(bar.time);
                let mut range = [prices[0].price(bar), prices[1].price(bar)];
                for (line, queue) in self.extremes.iter_mut().enumerate() {
                    let expired = |i: usize| bar.time - data[i].time > Duration::weeks(52);
                    let price = |i: usize| prices[line].price(&data[i]);
                    let better = |a: f64, b: f64| if line == 0 { a > b } else { a < b };
                    if !last {
                        while queue.front().is_some_and(|&i| expired(i)) {
                            queue.pop_front();
                        }
                        while queue.back().is_some_and(|&i| !better(price(i), price(at))) {
                            queue.pop_back();
                        }
                        queue.push_back(at);
                    }
                    // Include the bar exactly 52 weeks before this one.
                    let start = queue.partition_point(|&i| expired(i));
                    if let Some(&i) = queue.get(start)
                        && better(price(i), range[line])
                    {
                        range[line] = price(i);
                    }
                }
                if !last {
                    self.first = Some(first);
                }
                if bar.time - first >= Duration::weeks(52) {
                    output(bar, range[0], range[1])
                } else {
                    IndicatorValue::None
                }
            } else {
                IndicatorValue::None
            };
            if at >= from {
                values.push(value);
            }
            if !last {
                self.processed = at + 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{InputValue, StudyTemplate};
    use chrono::{DateTime, Utc};

    /// Every bar holds the current window extremes of the chosen sources, drawn as dotted grey
    /// levels; a new extreme moves the whole level and trailing whitespace keeps it.
    #[test]
    fn levels_span_the_chart_at_the_current_extremes() {
        let template = StudyTemplate::from_study(&Week52HighLowLevels::default());
        let level = PlotStyle {
            color: Color32::from_rgb(93, 96, 107),
            width: 2.0,
            pattern: LineStyle::Dotted,
            plot_type: PlotType::Line,
            visible: true,
        };
        assert_eq!(template.settings.plots, vec![level; 2]);
        let new = template.create().unwrap();
        for id in ["high_source", "low_source"] {
            assert_eq!(
                new.inputs().iter().find(|i| i.id == id).map(|i| &i.value),
                Some(&InputValue::Choice(0))
            );
        }
        let start: DateTime<Utc> = "2024-01-01T00:00:00Z".parse().unwrap();
        let bar = |(day, open, high, low, close)| {
            Bar::new(start + Duration::days(day), open, high, low, close, 1.0)
        };
        let assert_pair = |study: &Week52HighLowLevels, len: usize, pair: [f64; 2]| {
            assert_eq!(study.values().len(), len);
            for at in 0..len {
                for (line, value) in pair.into_iter().enumerate() {
                    assert_eq!(study.values().value(line, at), Some(value), "bar {at}");
                }
            }
        };
        for (high, low, calculated, appended) in [
            (0, 0, [14.0, 13.0], [14.0, 13.0]),
            (1, 1, [16.0, 8.0], [30.0, 8.0]),
            (1, 0, [16.0, 13.0], [30.0, 13.0]),
        ] {
            let mut bars = vec![
                bar((0, 10.0, 20.0, 5.0, 12.0)),
                bar((364, 11.0, 15.0, 8.0, 14.0)),
                bar((365, 13.0, 16.0, 9.0, 13.0)),
            ];
            let mut study = Week52HighLowLevels::default();
            study
                .set_input("high_source", InputValue::Choice(high))
                .unwrap();
            study
                .set_input("low_source", InputValue::Choice(low))
                .unwrap();
            study.calculate(&bars);
            assert_pair(&study, 3, calculated);
            bars.push(bar((366, 13.0, 30.0, 9.0, 13.0)));
            study.update(&bars, 3);
            assert_pair(&study, 4, appended);
            bars.push(Bar::whitespace(start + Duration::days(367)));
            study.update(&bars, 4);
            assert_pair(&study, 5, appended);
        }
    }
}
