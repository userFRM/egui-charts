use crate::model::Bar;
use crate::studies::palette;
use crate::studies::{Indicator, IndicatorValue, IndicatorValues};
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

/// Highest chosen high price and lowest chosen low price, closes by default, over the inclusive
/// last 364 days, drawn on the price pane. Older saves retain the bars' highs and lows.
/// Bars before 52 weeks of history have no value, regardless of the bar interval.
#[derive(Clone, Debug)]
pub struct Week52HighLowLevels {
    high_source: Source,
    low_source: Source,
    values: IndicatorValues,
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
            state: State::default(),
            colors: vec![palette::BLUE, palette::PINK],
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
        "52-Week High/Low - Chosen price extremes within the last 364 days"
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }
    fn update(&mut self, data: &[Bar], from: usize) {
        let sources = [self.high_source, self.low_source];
        self.state.run(
            data,
            from,
            &mut self.values,
            sources,
            |bar| sources.iter().all(|source| source.price(bar).is_finite()),
            |_, high, low| IndicatorValue::Multiple(vec![high, low]),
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
        for (kept, color) in self.colors.iter_mut().zip(colors) {
            *kept = color;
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

    /// Close defaults and independent high/low inputs retain the inclusive calendar window.
    #[test]
    fn sources_choose_closes_or_extremes() {
        let new = StudyTemplate::from_study(&Week52HighLowLevels::default())
            .create()
            .unwrap();
        for id in ["high_source", "low_source"] {
            assert_eq!(
                new.inputs().iter().find(|i| i.id == id).map(|i| &i.value),
                Some(&InputValue::Choice(0))
            );
        }
        let start: DateTime<Utc> = "2024-01-01T00:00:00Z".parse().unwrap();
        let bars = [
            (0, 10.0, 20.0, 5.0, 12.0),
            (364, 11.0, 15.0, 8.0, 14.0),
            (365, 13.0, 16.0, 9.0, 13.0),
        ]
        .map(|(day, open, high, low, close)| {
            Bar::new(start + Duration::days(day), open, high, low, close, 1.0)
        });
        for (high, low, expected) in [
            (0, 0, [[14.0, 12.0], [14.0, 13.0]]),
            (1, 1, [[20.0, 5.0], [16.0, 8.0]]),
            (1, 0, [[20.0, 12.0], [16.0, 13.0]]),
        ] {
            let mut study = Week52HighLowLevels::default();
            study
                .set_input("high_source", InputValue::Choice(high))
                .unwrap();
            study
                .set_input("low_source", InputValue::Choice(low))
                .unwrap();
            study.calculate(&bars);
            assert_eq!(study.values().value(0, 0), None);
            for (at, pair) in expected.into_iter().enumerate() {
                for (line, value) in pair.into_iter().enumerate() {
                    assert_eq!(study.values().value(line, at + 1), Some(value));
                }
            }
        }
    }
}
