//! Signals read public study columns at the signal bar and its predecessor; Parabolic SAR also
//! reads the trend of its SAR on those bars, or with forecast stops the SAR its last closed bar
//! forecasts. A crossing requires a strict inequality now and the opposite inequality or equality
//! one bar ago.

use super::{StrategyFactory, number, number_input, set_input, timeframe};
use crate::model::{Bar, OrderSide, OrderType, PriceSource, StudySource, Timeframe};
use crate::strategies::{OrderSize, Strategy, StrategyContext, StrategyPlot};
use crate::studies::{
    ATR, BollingerBands, Indicator, InputKind, InputValue, KeltnerChannels, MACD, Momentum,
    ParabolicSAR, RSI, SMA, Stochastic, StudyInput, SuperTrend, TechnicalRatings,
};

#[derive(Clone, Copy)]
enum Rule {
    Bollinger,
    DirectedBollinger,
    Keltner,
    Macd,
    Momentum,
    Average,
    TwoAverages,
    Sar,
    Rsi,
    Stochastic,
    SuperTrend,
    Rating,
}

impl Rule {
    /// The usual ids of the long and the short entry.
    fn entries(self) -> [&'static str; 2] {
        match self {
            Self::Bollinger | Self::DirectedBollinger => ["BBandLE", "BBandSE"],
            Self::Keltner => ["KltChLE", "KltChSE"],
            Self::Macd => ["MacdLE", "MacdSE"],
            Self::Momentum => ["MomLE", "MomSE"],
            Self::Average => ["MACrossLE", "MACrossSE"],
            Self::TwoAverages => ["MA2CrossLE", "MA2CrossSE"],
            Self::Sar => ["ParLE", "ParSE"],
            Self::Rsi => ["RsiLE", "RsiSE"],
            Self::Stochastic => ["StochLE", "StochSE"],
            Self::SuperTrend => ["My Long Entry Id", "My Short Entry Id"],
            Self::Rating => ["long", "short"],
        }
    }
}

pub(super) fn register(factory: &mut StrategyFactory) {
    for (name, rule) in [
        ("Bollinger Bands", Rule::Bollinger),
        ("Bollinger Bands Directed", Rule::DirectedBollinger),
        ("Keltner Channels", Rule::Keltner),
        ("MACD", Rule::Macd),
        ("Momentum", Rule::Momentum),
        ("Price/Moving Average Cross", Rule::Average),
        ("Two Moving Average Cross", Rule::TwoAverages),
        ("Parabolic SAR", Rule::Sar),
        ("RSI", Rule::Rsi),
        ("Stochastic Slow", Rule::Stochastic),
        ("SuperTrend", Rule::SuperTrend),
        ("Technical Ratings", Rule::Rating),
    ] {
        factory.register(name, move || Box::new(StudyStrategy::new(rule)));
    }
}

struct StudyStrategy {
    rule: Rule,
    studies: Vec<Box<dyn Indicator>>,
    inputs: Vec<StudyInput>,
    signals: Vec<[Option<OrderType>; 2]>,
    plots: Vec<StrategyPlot>,
    timeframe: Option<Timeframe>,
    atr: Vec<Option<f64>>,
    /// The instrument's own bars of the Indicator timeframe and each chart bar's last closed one.
    calculation: (Vec<Bar>, Vec<Option<usize>>),
}

impl StudyStrategy {
    fn new(rule: Rule) -> Self {
        let study: Box<dyn Indicator> = match rule {
            Rule::Bollinger | Rule::DirectedBollinger => Box::new(BollingerBands::default()),
            Rule::Keltner => Box::new(KeltnerChannels::default()),
            Rule::Macd => Box::new(MACD::default()),
            Rule::Momentum => Box::new(Momentum::default()),
            Rule::Average => Box::new(SMA::default()),
            Rule::TwoAverages => Box::new(SMA::new(9)),
            Rule::Sar => Box::new(ParabolicSAR::default()),
            Rule::Rsi => Box::new(RSI::new(14)),
            Rule::Stochastic => Box::new(Stochastic::default()),
            Rule::SuperTrend => Box::new(SuperTrend::default()),
            // The usual rule set, as the "rules" input below declares.
            Rule::Rating => Box::new(TechnicalRatings::default().with_calculation(false, true)),
        };
        let mut studies = vec![study];
        if matches!(rule, Rule::TwoAverages) {
            studies.push(Box::new(SMA::new(26)));
        }
        let mut inputs = match rule {
            // Indices 0 and 1 keep their meaning for strategies saved with Long or Short.
            Rule::DirectedBollinger => vec![StudyInput::new(
                "direction",
                "Direction",
                InputValue::Choice(2),
                InputKind::Choice(vec!["Long only".into(), "Short only".into(), "Both".into()]),
            )],
            Rule::Rating => vec![StudyInput::new(
                "timeframe",
                "Indicator timeframe",
                InputValue::Timeframe(None),
                InputKind::Timeframe,
            )],
            // Held here, not in the study, so that setting one never moves another. The
            // factors take forecast-stop values in any order; `validate_inputs` checks the
            // study's bounds for stops after a reversal. New strategies use forecast stops, as
            // usual; index 0 keeps meaning stops after a reversal for saved inputs.
            Rule::Sar => {
                let mut inputs = ParabolicSAR::default().inputs();
                for input in &mut inputs {
                    input.kind = InputKind::Number(0.0, f64::MAX);
                }
                inputs.push(StudyInput::new(
                    "orders",
                    "Orders",
                    InputValue::Choice(1),
                    InputKind::Choice(vec!["Stop after reversal".into(), "Forecast stop".into()]),
                ));
                inputs
            }
            Rule::Rsi | Rule::Stochastic => {
                let (low, high) = if matches!(rule, Rule::Rsi) {
                    (30., 70.)
                } else {
                    (20., 80.)
                };
                vec![
                    number_input("oversold", "Oversold", low, 0., 100.),
                    number_input("overbought", "Overbought", high, 0., 100.),
                ]
            }
            _ => Vec::new(),
        };
        if matches!(rule, Rule::Macd | Rule::Rating) {
            inputs.push(StudyInput::new(
                "ema_seed",
                "EMA seed",
                InputValue::Choice(0),
                InputKind::Choice(vec!["Simple average".into(), "First value".into()]),
            ));
        }
        if matches!(rule, Rule::Rating) {
            inputs.push(StudyInput::new(
                "rules",
                "Rule set",
                InputValue::Choice(1),
                InputKind::Choice(vec![
                    "Falling ADX, EMA 13 trend, 25-bar cloud".into(),
                    "Rising ADX, EMA 50 trend, 26-bar cloud".into(),
                ]),
            ));
        }
        Self {
            rule,
            studies,
            inputs,
            signals: Vec::new(),
            plots: Vec::new(),
            timeframe: None,
            atr: Vec::new(),
            calculation: (Vec::new(), Vec::new()),
        }
    }

    /// Whether the setup of each working entry, long then short, is gone at this decision.
    /// Forming-bar decisions keep entries working until their bar closes.
    fn expired(
        &self,
        signals: [Option<OrderType>; 2],
        context: &StrategyContext<'_>,
        at: usize,
    ) -> [bool; 2] {
        if context.is_forming_bar() {
            return [false; 2];
        }
        match self.rule {
            // A band crossing holds for one bar: its entry works through the next bar only,
            // which matters only while a fill delay holds it.
            Rule::Bollinger | Rule::DirectedBollinger => signals.map(|signal| signal.is_none()),
            // A Keltner stop works until the source falls back through the basis.
            Rule::Keltner => {
                let bar = &context.bars()[at];
                let source = self
                    .source()
                    .compute(bar.open, bar.high, bar.low, bar.close);
                self.studies[0]
                    .values()
                    .value(0, at)
                    .map_or([false; 2], |basis| [source < basis, source > basis])
            }
            _ => [false; 2],
        }
    }

    /// The price the Keltner basis averages and its signals compare.
    fn source(&self) -> PriceSource {
        match self.studies[0].source() {
            Some(StudySource::Price(source)) => source,
            _ => PriceSource::Close,
        }
    }

    /// Whether Parabolic SAR keeps a stop at the next bar's forecast after every closed bar.
    fn forecast(&self) -> bool {
        matches!(self.rule, Rule::Sar)
            && self
                .inputs
                .iter()
                .any(|input| input.id == "orders" && input.value == InputValue::Choice(1))
    }
}

/// One `tick` beyond `price`, upwards for a long stop and downwards for a short one, or `price`
/// itself without a tick. A tick whose reciprocal is a whole number, such as 0.01, puts the
/// result on a multiple of it, so a later price quoted exactly one tick beyond reaches it.
fn tick_beyond(price: f64, tick: Option<f64>, up: bool) -> f64 {
    let Some(tick) = tick else {
        return price;
    };
    let stepped = if up { price + tick } else { price - tick };
    let per_unit = tick.recip().round();
    if per_unit >= 1.0 && (per_unit * tick - 1.0).abs() <= 1e-9 {
        let snapped = (stepped * per_unit).round() / per_unit;
        if snapped.is_finite() {
            return snapped;
        }
    }
    stepped
}

fn crosses(a: &[f64], b: &[f64], at: usize) -> bool {
    let Some(previous) = at.checked_sub(1) else {
        return false;
    };
    let (Some(&a), Some(&b), Some(&pa), Some(&pb)) =
        (a.get(at), b.get(at), a.get(previous), b.get(previous))
    else {
        return false;
    };
    [a, b, pa, pb].iter().all(|v| v.is_finite()) && a > b && pa <= pb
}

impl Strategy for StudyStrategy {
    fn study_inputs(&self) -> Vec<StudyInput> {
        if matches!(self.rule, Rule::Sar) {
            return self.inputs.clone();
        }
        let mut inputs = Vec::new();
        for (index, study) in self.studies.iter().enumerate() {
            for mut input in study.inputs() {
                // A strategy draws no study table, so its look and rows are not inputs here.
                if matches!(self.rule, Rule::Rating) && input.id.starts_with("table_") {
                    continue;
                }
                // The signals read only the RSI line, so the study's smoothing, bands and
                // divergence are not inputs here; `set_input` still passes them to the study.
                if matches!(self.rule, Rule::Rsi) && input.id != "period" {
                    continue;
                }
                // Average signals read the base line only; keep presentation smoothing out.
                if matches!(self.rule, Rule::Average | Rule::TwoAverages)
                    && input.id.starts_with("smoothing")
                {
                    continue;
                }
                if matches!(self.rule, Rule::TwoAverages) {
                    let prefix = if index == 0 { "fast" } else { "slow" };
                    input.id = format!("{prefix}.{}", input.id);
                    input.label = format!(
                        "{} {}",
                        if index == 0 { "Fast" } else { "Slow" },
                        input.label
                    );
                    // These are strategy defaults; all bounds and types come from the study.
                    input.default = InputValue::Length(if index == 0 { 9 } else { 26 });
                }
                inputs.push(input);
            }
        }
        inputs.extend(self.inputs.clone());
        inputs
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), &'static str> {
        if self.inputs.iter().any(|input| input.id == id) {
            set_input(&mut self.inputs, id, value)?;
            if matches!(id, "ema_seed" | "rules") {
                let first = self
                    .inputs
                    .iter()
                    .any(|input| input.id == "ema_seed" && input.value == InputValue::Choice(1));
                let alternative = self
                    .inputs
                    .iter()
                    .any(|input| input.id == "rules" && input.value == InputValue::Choice(1));
                let mut fresh: Box<dyn Indicator> = match self.rule {
                    Rule::Macd => Box::new(MACD::default().seeded_from_first(first)),
                    Rule::Rating => {
                        Box::new(TechnicalRatings::default().with_calculation(first, alternative))
                    }
                    _ => unreachable!("calculation modes belong to MACD and Technical Ratings"),
                };
                for input in self.studies[0].inputs() {
                    fresh
                        .set_input(&input.id, input.value)
                        .map_err(|_| "invalid strategy study input")?;
                }
                self.studies[0] = fresh;
            }
        } else if matches!(self.rule, Rule::TwoAverages) {
            let (prefix, id) = id.split_once('.').ok_or("unknown strategy input")?;
            let index = match prefix {
                "fast" => 0,
                "slow" => 1,
                _ => return Err("unknown strategy input"),
            };
            self.studies[index]
                .set_input(id, value)
                .map_err(|_| "invalid strategy study input")?;
        } else {
            self.studies[0]
                .set_input(id, value)
                .map_err(|_| "invalid strategy study input")?;
        }
        self.signals.clear();
        Ok(())
    }

    fn validate_inputs(&self) -> Result<(), &'static str> {
        if matches!(self.rule, Rule::Rsi | Rule::Stochastic)
            && number(&self.inputs, "oversold") >= number(&self.inputs, "overbought")
        {
            return Err("oversold must be below overbought");
        }
        if matches!(self.rule, Rule::Sar) && !self.forecast() {
            let factors = ["initial_af", "af_step", "max_af"].map(|id| number(&self.inputs, id));
            if !factors.iter().all(|factor| (0.001..=1.0).contains(factor)) {
                return Err(
                    "start, increment and max value must be from 0.001 to 1 for stops after a reversal",
                );
            }
            if factors[0] > factors[2] {
                return Err("start must not be above max value");
            }
        }
        if matches!(self.rule, Rule::Rating)
            && let (Some(chart), Some(interval)) =
                (self.timeframe, timeframe(&self.inputs, "timeframe"))
            && interval != chart
            && (chart.is_trade_based() || interval.is_trade_based())
        {
            return Err(
                "indicator timeframe must be the chart interval or a time interval on a time-based chart",
            );
        }
        Ok(())
    }

    fn default_order_size(&self) -> Option<OrderSize> {
        match self.rule {
            Rule::SuperTrend => Some(OrderSize::EquityFraction(0.15)),
            Rule::Rating => Some(OrderSize::EquityFraction(0.05)),
            _ => None,
        }
    }

    fn set_timeframe(&mut self, timeframe: Timeframe) {
        self.timeframe = Some(timeframe);
        self.signals.clear();
    }

    fn calculation_timeframe(&self) -> Option<Timeframe> {
        if !matches!(self.rule, Rule::Rating) {
            return None;
        }
        timeframe(&self.inputs, "timeframe").filter(|interval| Some(*interval) != self.timeframe)
    }

    fn set_calculation_bars(&mut self, bars: &[Bar], closed: &[Option<usize>]) {
        self.calculation = (bars.to_vec(), closed.to_vec());
        self.signals.clear();
    }

    fn prepare(&mut self, bars: &[Bar]) {
        if matches!(self.rule, Rule::Sar) {
            let input = |id: &str| number(&self.inputs, id);
            let (start, step, max) = (input("initial_af"), input("af_step"), input("max_af"));
            let forecast = self.forecast();
            let steps = if forecast {
                ParabolicSAR::forecasts(start, step, max, bars)
            } else {
                ParabolicSAR::new(start, step, max).steps(bars)
            };
            let (mut current, mut next) = (Vec::new(), Vec::new());
            for (bar, step) in bars.iter().zip(&steps) {
                let Some(step) = step else {
                    continue;
                };
                if step.current.is_finite() {
                    current.push((bar.time, step.current));
                }
                if step.next.is_finite() {
                    next.push((bar.time, step.next));
                }
            }
            self.plots = vec![
                StrategyPlot::new("sar", "Current SAR", current),
                StrategyPlot::new("forecast_sar", "Forecast SAR", next),
            ];
            self.signals = if forecast {
                steps
                    .into_iter()
                    .map(|bar| match bar {
                        // A stop against the trend at the forecast; `on_bar` cancels the other side.
                        Some(bar) if bar.up => [None, Some(OrderType::Stop(bar.next))],
                        Some(bar) => [Some(OrderType::Stop(bar.next)), None],
                        None => [None; 2],
                    })
                    .collect()
            } else {
                (0..bars.len())
                    .map(|i| {
                        let turn = i.checked_sub(1).and_then(|p| steps[p]).zip(steps[i]);
                        let stop = steps[i]
                            .map(|bar| bar.current)
                            .filter(|sar| sar.is_finite())
                            .map(OrderType::Stop);
                        [
                            stop.filter(|_| turn.is_some_and(|(a, b)| !a.up && b.up)),
                            stop.filter(|_| turn.is_some_and(|(a, b)| a.up && !b.up)),
                        ]
                    })
                    .collect()
            };
            return;
        }
        let calculation = self.calculation_timeframe().is_some();
        for study in &mut self.studies {
            study.calculate(if calculation {
                &self.calculation.0
            } else {
                bars
            });
        }
        self.atr = if matches!(self.rule, Rule::Rating) {
            let mut atr = ATR::new(14);
            atr.calculate(bars);
            (0..bars.len()).map(|i| atr.values().value(0, i)).collect()
        } else {
            Vec::new()
        };
        let close: Vec<_> = bars.iter().map(|bar| bar.close).collect();
        let source = self.source();
        let source: Vec<_> = bars
            .iter()
            .map(|bar| source.compute(bar.open, bar.high, bar.low, bar.close))
            .collect();
        let zero = vec![0.; bars.len()];
        let values = self.studies[0].values();
        let line = |column| values.line(column);
        self.signals = (0..bars.len())
            .map(|i| {
                let bar = &bars[i];
                let previous = i.checked_sub(1);
                let value = |column| values.value(column, i);
                let before = |column| previous.and_then(|i| values.value(column, i));
                let market = |condition: bool| condition.then_some(OrderType::Market);
                match self.rule {
                    // The crossed band is already passed, so the entry fills at the next price.
                    Rule::Bollinger | Rule::DirectedBollinger => [
                        market(crosses(&close, line(2), i)),
                        market(crosses(line(0), &close, i)),
                    ],
                    // The stops wait beyond the signal bar; `on_bar` adds the run's tick.
                    Rule::Keltner => [
                        crosses(&source, line(1), i).then_some(OrderType::Stop(bar.high)),
                        crosses(line(2), &source, i).then_some(OrderType::Stop(bar.low)),
                    ],
                    Rule::Macd => [
                        market(crosses(line(2), &zero, i)),
                        market(crosses(&zero, line(2), i)),
                    ],
                    Rule::Momentum => {
                        let momentum = value(0).zip(before(0));
                        [
                            market(momentum.is_some_and(|(now, prev)| now > 0. && now > prev)),
                            market(momentum.is_some_and(|(now, prev)| now < 0. && now < prev)),
                        ]
                    }
                    Rule::Average => [
                        market(crosses(&close, line(0), i)),
                        market(crosses(line(0), &close, i)),
                    ],
                    Rule::TwoAverages => {
                        let slow = self.studies[1].values().line(0);
                        [
                            market(crosses(line(0), slow, i)),
                            market(crosses(slow, line(0), i)),
                        ]
                    }
                    Rule::Sar => unreachable!("handled above"),
                    Rule::Rsi => {
                        let low = number(&self.inputs, "oversold");
                        let high = number(&self.inputs, "overbought");
                        let pair = value(0).zip(before(0));
                        [
                            market(pair.is_some_and(|(now, prev)| now > low && prev <= low)),
                            market(pair.is_some_and(|(now, prev)| now < high && prev >= high)),
                        ]
                    }
                    Rule::Stochastic => {
                        let low = number(&self.inputs, "oversold");
                        let high = number(&self.inputs, "overbought");
                        let pair = value(0).zip(value(1));
                        [
                            market(
                                crosses(line(0), line(1), i)
                                    && pair.is_some_and(|(k, d)| k < low && d < low),
                            ),
                            market(
                                crosses(line(1), line(0), i)
                                    && pair.is_some_and(|(k, d)| k > high && d > high),
                            ),
                        ]
                    }
                    Rule::SuperTrend => [
                        market(value(0).is_some() && before(1).is_some()),
                        market(value(1).is_some() && before(0).is_some()),
                    ],
                    // Strong Buy and Strong Sell, strictly beyond 0.5. Every such bar places the
                    // entry; the pyramiding limit keeps a held position from growing.
                    Rule::Rating => {
                        let rating = if calculation {
                            self.calculation
                                .1
                                .get(i)
                                .copied()
                                .flatten()
                                .and_then(|at| values.value(2, at))
                        } else {
                            value(2)
                        };
                        [
                            market(rating.is_some_and(|rating| rating > 0.5)),
                            market(rating.is_some_and(|rating| rating < -0.5)),
                        ]
                    }
                }
            })
            .collect();
    }

    fn plots(&self) -> Vec<StrategyPlot> {
        self.plots.clone()
    }

    fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
        if context.is_after_fill() {
            return;
        }
        let Some(at) = context.bars().len().checked_sub(1) else {
            return;
        };
        let Some(&signals) = self.signals.get(at) else {
            return;
        };
        // Forecast stops move at bar closes only, as the forecast needs the whole bar.
        if self.forecast() && context.is_forming_bar() {
            return;
        }
        let expired = self.expired(signals, context, at);
        let names = self.rule.entries();
        // Both (index 2) trades as Bollinger Bands does, in the loop below.
        if matches!(self.rule, Rule::DirectedBollinger)
            && let InputValue::Choice(direction @ 0..=1) = self.inputs[0].value
        {
            if signals[1 - direction].is_some() {
                context.cancel(names[direction]);
                if context.position() != 0. {
                    context.exit("Close", None, None, None);
                }
            }
            if let Some(order) = signals[direction] {
                let side = if direction == 0 {
                    OrderSide::Buy
                } else {
                    OrderSide::Sell
                };
                context.entry(names[direction], side, None, order);
            } else if expired[direction] {
                context.cancel(names[direction]);
            }
            return;
        }
        for (index, side) in [OrderSide::Buy, OrderSide::Sell].into_iter().enumerate() {
            if let Some(mut order) = signals[index] {
                if let (Rule::Keltner, OrderType::Stop(price)) = (self.rule, order) {
                    order =
                        OrderType::Stop(tick_beyond(price, context.price_increment(), index == 0));
                }
                context.cancel(names[1 - index]);
                context.entry(names[index], side, None, order);
            } else if expired[index] {
                context.cancel(names[index]);
            }
        }
        // One exit protects the side this bar enters, otherwise the open position.
        if matches!(self.rule, Rule::Rating)
            && let Some(atr) = self.atr.get(at).copied().flatten().filter(|atr| *atr > 0.0)
        {
            let position = context.position();
            let side = if signals[0].is_some() || (signals[1].is_none() && position > 0.0) {
                Some(OrderSide::Buy)
            } else if signals[1].is_some() || position < 0.0 {
                Some(OrderSide::Sell)
            } else {
                None
            };
            if let Some(side) = side {
                context.exit_trailing("sl/tp", side, Some(3.0 * atr), 5.0 * atr, 2.0 * atr);
            }
        }
    }
}
