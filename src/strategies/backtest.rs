//! The strategy trait, the context it trades through and the engine that runs it over bars.

use std::{borrow::Cow, cell::Cell};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

#[path = "live.rs"]
mod live;
#[cfg(feature = "ui")]
pub(crate) use live::same_bars;
pub use live::{StrategyAlert, StrategyFill};

use crate::data::{StudyChart, StudyData, StudyDataRequest};
use crate::model::range_bar::price_path;
use crate::model::same_currency;
use crate::model::{
    Bar, BarClock, BarData, ChartType, EquityRange, OrderSide, OrderType, StrategyExit,
    StrategyReport, StrategyTrade, Timeframe,
};
use crate::model::{rounding_tolerance, trailed, trailing_stop};

/// The default entry size, converted to units at the execution price. Equity and cash sizes
/// round down to a whole number of [`BacktestSettings::liquidation_increment`] steps, and an
/// entry they size at zero is rejected. Fixed sizes and quantities a strategy passes are used
/// as they are.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum OrderSize {
    /// A fixed number of units.
    Fixed(f64),
    /// A fraction of current marked equity, such as 0.1 for 10%.
    EquityFraction(f64),
    /// An amount in the account currency.
    Cash(f64),
}

/// Commission charged once on the entire quantity of a fill, including a reversal.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Commission {
    /// A fraction of absolute fill value, such as 0.001 for 0.1%.
    Fraction(f64),
    /// An amount per unit filled, in the account currency.
    PerUnit(f64),
    /// An amount per filled order, in the account currency.
    PerOrder(f64),
}

/// Adverse execution adjustment for market and stop fills. Limits never slip.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Slippage {
    /// A number of ticks, each of `tick_size` price units.
    Ticks {
        /// Number of ticks.
        ticks: u32,
        /// Price units per tick.
        tick_size: f64,
    },
    /// A finite fraction of absolute price, from zero (inclusive) to one (exclusive).
    Fraction(f64),
    /// A number of ticks, each one [`BacktestSettings::price_increment`], so that a tick stays
    /// one increment when the increment changes.
    Increments(u32),
}

impl Slippage {
    pub(crate) fn validate_fraction(self) -> Result<(), &'static str> {
        if let Self::Fraction(rate) = self
            && !(0.0..1.0).contains(&rate)
        {
            return Err("Slippage fraction must be at least 0 and less than 1");
        }
        Ok(())
    }
}

/// Account and execution assumptions of a [`Backtest`].
///
/// Leverage below one or non-finite counts as one. Negative or non-finite commission amounts
/// count as zero, as do invalid tick sizes. An invalid slippage fraction makes the report
/// unavailable. Invalid entry sizes are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(default)]
pub struct BacktestSettings {
    /// Starting account value in the account currency, 1,000,000 by default. Must be finite.
    pub initial_capital: f64,
    /// The account currency of capital, profits, fees and equity, such as "EUR". `None` or an
    /// empty code uses [`Backtest::instrument_currency`]; another currency converts the run's
    /// amounts at [`Backtest::exchange_rates`].
    pub currency: Option<String>,
    /// Annual risk-free fraction passed to the report's performance metrics, 0.02 by default.
    pub risk_free_rate: f64,
    /// Size used by entries that do not supply their own quantity.
    pub order_size: OrderSize,
    /// Maximum simultaneously open entries in one direction. Zero counts as one: a strategy can
    /// always open one position, and an opposite entry still reverses it.
    pub pyramiding: usize,
    /// Fee paid on each fill and allocated to trades by quantity.
    pub commission: Commission,
    /// Adverse market and stop execution adjustment, zero ticks of
    /// [`price_increment`](Self::price_increment) by default.
    pub slippage: Slippage,
    /// Fallback leverage when a side has no explicit funding fraction. Values below one use one.
    /// Existing leveraged runs without a side override retain whole-position liquidation at
    /// the deficit boundary. Explicit funding uses partial liquidation at observed path points.
    pub leverage: f64,
    /// Fraction of long exposure funded by equity; zero disables funding checks for longs.
    /// `None` uses `1 / leverage`. Invalid fractions use that fallback too.
    pub long_funding: Option<f64>,
    /// Fraction of short exposure funded by equity, independently of longs.
    /// `None` or an invalid fraction uses `1 / leverage`; zero disables short funding checks.
    pub short_funding: Option<f64>,
    /// Require a limit to trade through by one `price_increment` before filling at its limit, or
    /// at the open of a bar that opens at or beyond that threshold. An order that can first fill
    /// at a price already at or beyond the threshold, as after a delay or a triggered stop, fills
    /// there.
    /// Applies to entries, triggered stop-limits and profit-taking exits, without slippage.
    pub require_limit_cross: bool,
    /// Smallest price increment for limit verification and [`Slippage::Increments`]. Must be
    /// positive and finite.
    pub price_increment: f64,
    /// Unit step of the instrument's quantities. Equity and cash order sizes round down to a
    /// whole number of steps. The minimum liquidation is truncated to it before closing four
    /// times that size; a deficit on a position smaller than one step closes the whole position,
    /// since truncation could not reach it. Hosts derive this from the instrument's quantity
    /// precision. Defaults to one unit. A step that is not positive and finite leaves order sizes
    /// unrounded.
    pub liquidation_increment: f64,
    /// Try working orders again on the closing tick of the bar they were placed on: market orders
    /// fill there and priced orders fill if the close satisfies them.
    pub fill_on_close: bool,
    /// Further price points a new order waits before it can fill, modelling execution latency.
    /// Zero fills at the next price point. Delayed orders cannot fill on the closing tick.
    /// Requesting a working order again with the same quantity, kind and prices leaves it as it
    /// is, its delay included; a request that changes any of them restarts the delay.
    pub order_delay: u32,
    /// Decide again after every fill, at its execution price, without exposing future bars.
    pub recalculate_after_fills: bool,
    /// Decide on changes of the forming bar in [`Backtest::update`], retaining intrabar fills.
    /// Historical decisions are controlled separately by `recalculate_on_history`.
    pub recalculate_on_every_update: bool,
    /// Decide at each historical OHLC point, with only the developing candle visible.
    /// Finer fill bars contribute four points each. Unavailable on transformed chart types.
    /// Their volumes become visible as each finer bar closes.
    pub recalculate_on_history: bool,
    /// Chart price basis. Heikin Ashi decisions are derived from supplied original OHLC.
    /// Other transformed types accept host-prepared bars and cannot use historical tick decisions.
    pub chart_type: ChartType,
    /// On smoothed candles, fill and mark equity using original OHLC instead of derived prices.
    pub original_price_fills: bool,
    /// First eligible chart-bar open. Earlier bars warm studies and strategy state without trading.
    pub start_time: Option<DateTime<Utc>>,
    /// End of the run. Chart bars that have not closed by then are left out: they are not decided
    /// on, filled or marked, and [`Strategy::prepare`] does not receive them; trades still open
    /// stay open. An execution bar closes when the next bar opens, so the newest one is left out.
    /// `None` runs to the newest supplied bar. [`Backtest::update`] ignores it.
    pub end_time: Option<DateTime<Utc>>,
}

impl Default for BacktestSettings {
    fn default() -> Self {
        Self {
            initial_capital: 1_000_000.0,
            currency: None,
            risk_free_rate: 0.02,
            order_size: OrderSize::Fixed(1.0),
            pyramiding: 1,
            commission: Commission::Fraction(0.0),
            slippage: Slippage::Increments(0),
            leverage: 1.0,
            long_funding: None,
            short_funding: None,
            require_limit_cross: false,
            price_increment: 0.01,
            liquidation_increment: 1.0,
            fill_on_close: false,
            order_delay: 0,
            recalculate_after_fills: false,
            recalculate_on_every_update: false,
            recalculate_on_history: false,
            chart_type: ChartType::Candles,
            original_price_fills: false,
            start_time: None,
            end_time: None,
        }
    }
}

fn nonnegative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// A currency code, unless it is absent or empty.
fn currency_code(code: Option<&str>) -> Option<&str> {
    code.filter(|code| !code.is_empty())
}

impl BacktestSettings {
    /// Decimals of [`price_increment`](Self::price_increment) by the rule of
    /// `scales::instrument_price_precision`, such as 2 for 0.01, or `None` when it is not positive
    /// and finite.
    pub(crate) fn price_decimals(&self) -> Option<u8> {
        let mut instrument = crate::model::Instrument::new("");
        instrument.tick_size = Some(self.price_increment);
        crate::scales::instrument_price_precision(&instrument)
    }

    fn side_funding(&self, side: OrderSide) -> Option<f64> {
        match side {
            OrderSide::Buy => self.long_funding,
            OrderSide::Sell => self.short_funding,
        }
        .filter(|value| value.is_finite() && *value >= 0.0)
    }

    /// `units` rounded down to a whole number of
    /// [`liquidation_increment`](Self::liquidation_increment) steps. Without a positive finite
    /// step, or when the number of steps is not finite, `units` stays as it is.
    fn whole_steps(&self, units: f64) -> f64 {
        let step = self.liquidation_increment;
        let steps = units / step;
        if !step.is_finite() || step <= 0.0 || !steps.is_finite() {
            return units;
        }
        // A size on a whole step can divide to just below it: 0.3 / 0.1 is 2.9999999999999996.
        // Times the step it can come out just above the size (3 * 0.1 is 0.30000000000000004),
        // more than a full-equity size can pay for, so the size itself is kept.
        let whole = steps.ceil();
        if whole - steps <= rounding_tolerance(whole, 4.0 * f64::EPSILON) {
            (whole * step).min(units)
        } else {
            steps.floor() * step
        }
    }

    pub(crate) fn funding(&self, side: OrderSide) -> f64 {
        self.side_funding(side)
            .unwrap_or_else(|| 1.0 / self.leverage())
    }

    /// Whether a deficit on `side` closes the whole position where equity crosses margin: the
    /// liquidation rule kept for runs with leverage above one and no funding fraction for that
    /// side. A funding fraction closes four times the shortfall instead.
    fn whole_position_margin(&self, side: OrderSide) -> bool {
        self.side_funding(side).is_none() && self.leverage() != 1.0
    }

    /// The margin-call rule on `side`, as the report properties and the tester name it.
    pub(crate) fn margin_calls(&self, side: OrderSide) -> &'static str {
        if self.funding(side) == 0.0 {
            "Off"
        } else if self.whole_position_margin(side) {
            "Whole position at the margin crossing"
        } else {
            "Four times the shortfall at price points"
        }
    }

    /// How many of `bars`, oldest first, close by [`Self::end_time`]; all of them without one.
    pub(crate) fn bars_before_end(&self, timeframe: Timeframe, bars: &[Bar]) -> usize {
        self.end_time.map_or(bars.len(), |end| {
            (0..bars.len())
                .take_while(|&index| {
                    bar_end(timeframe, &bars[index], bars.get(index + 1))
                        .is_some_and(|close| close <= end)
                })
                .count()
        })
    }

    fn fee(&self, quantity: f64, price: f64) -> f64 {
        match self.commission {
            Commission::Fraction(rate) => quantity * price.abs() * nonnegative(rate),
            Commission::PerUnit(amount) => quantity * nonnegative(amount),
            Commission::PerOrder(amount) => nonnegative(amount),
        }
    }

    fn slipped(&self, price: f64, side: OrderSide) -> f64 {
        let amount = match self.slippage {
            Slippage::Ticks { ticks, tick_size } => f64::from(ticks) * nonnegative(tick_size),
            Slippage::Fraction(rate) => {
                let amount = price.abs() * rate;
                // At the subnormal boundary the adjustment can round back up to the whole price.
                if price > 0.0 && side == OrderSide::Sell && amount == price {
                    return 0.0f64.next_up();
                }
                amount
            }
            Slippage::Increments(ticks) => f64::from(ticks) * nonnegative(self.price_increment),
        };
        price + sign(side) * amount
    }

    fn leverage(&self) -> f64 {
        if self.leverage.is_finite() {
            self.leverage.max(1.0)
        } else {
            1.0
        }
    }

    /// The pyramiding limit in effect: zero allows one entry, as one does.
    fn pyramiding(&self) -> usize {
        self.pyramiding.max(1)
    }
}

/// Account and order properties a strategy is usually tested with, as
/// [`Strategy::default_properties`] declares them. `None` leaves that setting to the host and the
/// user. Each field has the meaning and units of the [`BacktestSettings`] field of the same name.
///
/// ```
/// use egui_charts::strategies::{
///     BacktestSettings, Commission, Slippage, Strategy, StrategyContext, StrategyProperties,
/// };
///
/// struct Breakout;
///
/// impl Strategy for Breakout {
///     fn default_properties(&self) -> StrategyProperties {
///         let mut properties = StrategyProperties::default();
///         properties.commission = Some(Commission::Fraction(0.0005));
///         properties.slippage = Some(Slippage::Increments(3));
///         properties.pyramiding = Some(2);
///         properties
///     }
///
///     fn on_bar(&mut self, _: &mut StrategyContext<'_>) {}
/// }
///
/// // The strategy tester applies them on selection; a host running backtests itself applies
/// // them to its settings.
/// let mut settings = BacktestSettings::default();
/// Breakout.default_properties().apply(&mut settings);
/// assert_eq!(settings.commission, Commission::Fraction(0.0005));
/// assert_eq!(settings.slippage, Slippage::Increments(3));
/// assert_eq!(settings.pyramiding, 2);
/// assert_eq!(settings.initial_capital, 1_000_000.0);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct StrategyProperties {
    /// Starting account value in the account currency.
    pub initial_capital: Option<f64>,
    /// Account currency code, such as "EUR"; an empty code uses the instrument currency.
    pub currency: Option<String>,
    /// Size of entries that do not supply their own quantity.
    pub order_size: Option<OrderSize>,
    /// Maximum simultaneously open entries in one direction; zero counts as one.
    pub pyramiding: Option<usize>,
    /// Fee paid on each fill.
    pub commission: Option<Commission>,
    /// Adverse market and stop execution adjustment.
    pub slippage: Option<Slippage>,
    /// Long margin: the fraction of long exposure funded by equity, such as 0.25 for 25%.
    pub long_funding: Option<f64>,
    /// Short margin: the fraction of short exposure funded by equity.
    pub short_funding: Option<f64>,
}

impl StrategyProperties {
    /// Sets each declared property in `settings` and leaves the others as they are. Values are
    /// set as declared; the strategy tester also drops the ones its form refuses.
    pub fn apply(&self, settings: &mut BacktestSettings) {
        let Self {
            initial_capital,
            currency,
            order_size,
            pyramiding,
            commission,
            slippage,
            long_funding,
            short_funding,
        } = self.clone();
        if let Some(initial_capital) = initial_capital {
            settings.initial_capital = initial_capital;
        }
        if currency.is_some() {
            settings.currency = currency;
        }
        if let Some(order_size) = order_size {
            settings.order_size = order_size;
        }
        if let Some(pyramiding) = pyramiding {
            settings.pyramiding = pyramiding;
        }
        if let Some(commission) = commission {
            settings.commission = commission;
        }
        if let Some(slippage) = slippage {
            settings.slippage = slippage;
        }
        if long_funding.is_some() {
            settings.long_funding = long_funding;
        }
        if short_funding.is_some() {
            settings.short_funding = short_funding;
        }
    }
}

/// A series a strategy computes for its decisions, such as a trailing stop, for a host to draw
/// beside the run's fills: one point per bar on which it has a value, at the bar's open time,
/// oldest first.
///
/// ```
/// use egui_charts::strategies::StrategyPlot;
///
/// let time = chrono::DateTime::UNIX_EPOCH;
/// let plot = StrategyPlot::new("stop", "Trailing stop", vec![(time, 99.5)]);
/// assert_eq!(plot.points, [(time, 99.5)]);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StrategyPlot {
    /// Identifies the series within its strategy, the same in every run.
    pub id: String,
    /// Caption for the series, such as "Current SAR".
    pub name: String,
    /// Bar open times and values, oldest first, at most one per bar. Bars without a value have no
    /// point.
    pub points: Vec<(DateTime<Utc>, f64)>,
}

impl StrategyPlot {
    /// The series `id`, captioned `name`, with these points.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        points: Vec<(DateTime<Utc>, f64)>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            points,
        }
    }
}

/// A trading strategy that decides on closed bars and, when enabled, live ticks.
///
/// # Example
///
/// ```
/// use egui_charts::model::{Bar, OrderSide, OrderType, Timeframe};
/// use egui_charts::strategies::{Backtest, Strategy, StrategyContext};
///
/// /// Long while the close is above the previous close, flat otherwise.
/// struct Momentum;
///
/// impl Strategy for Momentum {
///     fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
///         let [.., previous, bar] = context.bars() else {
///             return;
///         };
///         if bar.close > previous.close && context.position() == 0.0 {
///             context.entry("Long", OrderSide::Buy, 10.0, OrderType::Market);
///         } else if bar.close < previous.close && context.position() > 0.0 {
///             context.exit("Close", None, None, None);
///         }
///     }
/// }
///
/// let bar = |minute: i64, price: f64| {
///     let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(minute);
///     Bar::new(time, price, price, price, price, 0.0)
/// };
/// let bars = vec![bar(0, 100.0), bar(1, 101.0), bar(2, 103.0), bar(3, 102.0), bar(4, 101.0)];
/// let report = Backtest::new("Momentum", "AAPL", Timeframe::Min1, 10_000.0).run(&mut Momentum, &bars, &[]);
/// // Bought at the next open after the rise to 101, sold at the next open after the fall to 102.
/// assert_eq!(report.trades.len(), 1);
/// assert_eq!(report.trades[0].entry_price, 103.0);
/// assert_eq!(report.trades[0].exit.as_ref().map(|exit| exit.profit), Some(-20.0));
/// assert_eq!(report.equity.len(), bars.len() + 1);
/// ```
pub trait Strategy {
    /// Named strategy inputs, copied to the report's properties before the run.
    fn inputs(&self) -> Vec<(String, String)> {
        self.study_inputs()
            .into_iter()
            .map(|input| {
                use crate::studies::{InputKind, InputValue};
                let value = match input.value {
                    InputValue::Length(value) => value.to_string(),
                    InputValue::Integer(value) => value.to_string(),
                    InputValue::Number(value) => value.to_string(),
                    InputValue::Toggle(value) => value.to_string(),
                    InputValue::Choice(index) => match input.kind {
                        InputKind::Choice(choices) => {
                            choices.get(index).cloned().unwrap_or_default()
                        }
                        _ => index.to_string(),
                    },
                    InputValue::TimeOfDay(time) => time.format("%H:%M").to_string(),
                    InputValue::Text(value)
                    | InputValue::Symbol(value)
                    | InputValue::TimeZone(value) => value,
                    InputValue::Timeframe(value) => {
                        value.map_or_else(|| "Chart interval".into(), |tf| tf.to_string())
                    }
                    value => format!("{value:?}"),
                };
                (input.label, value)
            })
            .collect()
    }

    /// Editable calculation inputs, including defaults and accepted bounds.
    fn study_inputs(&self) -> Vec<crate::studies::StudyInput> {
        Vec::new()
    }

    /// Changes a calculation input. Call `prepare` again before using cached calculations.
    /// Implementations reject unknown ids, wrong types and values outside their schema. Check
    /// rules that join several inputs in [`validate_inputs`](Self::validate_inputs).
    fn set_input(
        &mut self,
        id: &str,
        value: crate::studies::InputValue,
    ) -> Result<(), &'static str> {
        let _ = (id, value);
        Err("strategy has no editable inputs")
    }

    /// Checks the inputs together once all of them are set, such as two levels where one must
    /// stay below the other. [`set_input`](Self::set_input) checks each input on its own, so the
    /// inputs can be set in any order. [`optimise`](crate::strategies::optimise) skips a
    /// combination this refuses and the strategy tester does not run it; [`Backtest::run`] does
    /// not call it. Accepts every combination by default.
    fn validate_inputs(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// The order size this strategy is usually tested with, such as a fraction of equity, or
    /// `None` for the default [`BacktestSettings::order_size`]. The default
    /// [`default_properties`](Self::default_properties) declares it, which the strategy tester
    /// applies on selection; [`Backtest::run`] reads only its settings. Returns `None` by default.
    fn default_order_size(&self) -> Option<OrderSize> {
        None
    }

    /// The account and order properties this strategy is usually tested with, such as its
    /// commission, slippage, pyramiding or margin. The strategy tester applies the declared ones
    /// when the strategy is selected, as one settings step, and the user can still change them;
    /// [`Backtest::run`] reads only its settings, and [`StrategyProperties::apply`] sets them
    /// there. Returns [`default_order_size`](Self::default_order_size) alone by default.
    fn default_properties(&self) -> StrategyProperties {
        StrategyProperties {
            order_size: self.default_order_size(),
            ..Default::default()
        }
    }

    /// Receives the interval of the bars this strategy will see. [`Backtest::run`],
    /// [`Backtest::run_async`] and [`Backtest::update`] pass it before preparing;
    /// [`optimise`](crate::strategies::optimise) and the strategy tester pass it before
    /// [`validate_inputs`](Self::validate_inputs) and read
    /// [`calculation_timeframe`](Self::calculation_timeframe) after it. Does nothing by default.
    fn set_timeframe(&mut self, timeframe: Timeframe) {
        let _ = timeframe;
    }

    /// The interval of the instrument's own bars this strategy reads besides the chart bars, or
    /// `None` for the chart bars alone. Read it after [`set_timeframe`](Self::set_timeframe) and
    /// setting the inputs; supply those bars in [`Backtest::calculation_bars`]. Returns `None`
    /// by default.
    fn calculation_timeframe(&self) -> Option<Timeframe> {
        None
    }

    /// Receives valid calculation bars, oldest first, and for each chart bar the index of the
    /// last calculation bar closed by its close, or `None` before the first closes. Before
    /// preparation, [`Backtest`] supplies [`Backtest::calculation_bars`] on its instrument's
    /// [`bar_clock`](Backtest::bar_clock), converted to Heikin Ashi when decisions use them.
    /// `bars` is empty when the host supplied none. Read them only through `closed` to avoid
    /// looking ahead. During historical tick recalculation a forming chart bar reads only
    /// calculation bars closed by its open; live forming decisions use the host's current bars.
    /// Does nothing by default.
    fn set_calculation_bars(&mut self, bars: &[Bar], closed: &[Option<usize>]) {
        let _ = (bars, closed);
    }

    /// The other histories this strategy reads besides the chart bars, such as another symbol's
    /// daily bars, under its current inputs, in the order [`set_data`](Self::set_data) receives
    /// them. An empty symbol is the chart's symbol and an absent interval the chart's interval.
    /// Read it after [`set_timeframe`](Self::set_timeframe) and setting the inputs; supply the bars
    /// in [`Backtest::data`]. Returns none by default.
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        Vec::new()
    }

    /// Receives one history for each of [`data_requests`](Self::data_requests), in their order,
    /// before preparation, dated on the chart's bars with interval close awaited. Read a bar's
    /// history only through [`StudyData::closed_at`] to avoid looking ahead: at a closed chart
    /// bar, `closed_at(bar.time, false)` is the last bar closed by that bar's close; a forming
    /// one reads only bars closed by its open, which `closed_at(bar.time, false)` gives with
    /// [`chart`](StudyData::chart) set to `None`. A history [`Backtest::data`] does not answer
    /// has no bars. Does nothing by default.
    fn set_data(&mut self, data: &[StudyData<'_>]) {
        let _ = data;
    }

    /// Computes what the strategy needs from the whole run once, before the first bar, such as
    /// its studies. A value at a bar must depend only on that bar and earlier ones, as a study's
    /// does, or the run looks ahead. Reset any decision state here so a corrected history can
    /// start a fresh run. Does nothing by default.
    fn prepare(&mut self, bars: &[Bar]) {
        let _ = bars;
    }

    /// Refreshes calculations for appended bars, a changed forming bar or a masked historical
    /// tick, preserving decision state from `on_bar`. The default calls `prepare`; override it if
    /// `prepare` resets that state. Like `prepare`, calculations must use only the prefix through
    /// each bar.
    fn prepare_update(&mut self, bars: &[Bar]) {
        self.prepare(bars);
    }

    /// The series computed by the last [`prepare`](Self::prepare) or
    /// [`prepare_update`](Self::prepare_update), on the bars it received, for a host to draw.
    /// A point depends only on its bar and earlier ones, as calculations must. The strategy
    /// tester keeps the points of the run's time range and sends them in
    /// `StrategyTesterAction::Plots`. Returns none by default.
    fn plots(&self) -> Vec<StrategyPlot> {
        Vec::new()
    }

    /// Decides on the bar that just closed, the last of [`StrategyContext::bars`], by placing and
    /// cancelling orders. With fill recalculation enabled this also runs immediately after a fill;
    /// use the context's price and fill flag rather than reading an unfinished bar. Live updates
    /// also call this on forming-bar changes when enabled; `is_forming_bar` identifies them.
    /// Historical tick decisions use this callback with a developing candle too. Calls before
    /// the start time warm the strategy's state, but cannot place orders.
    fn on_bar(&mut self, context: &mut StrategyContext<'_>);

    /// Whether a cooperative run should hand control back to its caller before the next bar, for
    /// a strategy whose decisions took long since it last answered `true`.
    /// [`Backtest::run_async`] and [`Backtest::update_closed_async`], and through them the
    /// strategy tester, yield every 256 chart or finer bars and also before a bar for which this
    /// returns `true`; [`Backtest::run`] and [`Backtest::update`] never ask. Returns `false` by
    /// default.
    fn should_yield(&mut self) -> bool {
        false
    }

    /// Whether the last [`on_bar`](Self::on_bar) left its decision unfinished, such as a script
    /// still running on a thread of its own, having placed and cancelled no order. The run then
    /// calls `on_bar` again with the same context until this returns `false`. Before calling it
    /// again for a closed bar's decision, [`Backtest::run_async`] and
    /// [`Backtest::update_closed_async`], and through them the strategy tester, hand control back
    /// to their caller, so the window keeps drawing and taking input while the strategy decides;
    /// other decisions, and [`Backtest::run`] and [`Backtest::update`], call it again at once.
    /// Returns `false` by default.
    fn is_deciding(&self) -> bool {
        false
    }

    /// Why the strategy stopped deciding before the run ended, such as a limit it reached, or
    /// `None` while it decides. Once a decision ends with this set, the run cancels the
    /// strategy's working orders and keeps none it places later, so none of them fills on
    /// later bars or live updates. [`Backtest::run`], [`Backtest::run_async`], [`Backtest::update`]
    /// and [`Backtest::update_closed_async`] read it once a run or update ends and then withhold
    /// the report's trades, equity and margin data with this reason in
    /// [`StrategyReport::unavailable`](crate::model::StrategyReport::unavailable), as for
    /// missing exchange rates, so that a report never reads as complete when its strategy
    /// stopped. [`prepare`](Self::prepare) starts a fresh run, which clears it. Returns `None`
    /// by default.
    fn failure(&self) -> Option<String> {
        None
    }
}

/// The id of a strategy order with the comment and alert message its fills carry. Every order
/// call of [`StrategyContext`] takes one where it takes an id, and a `&str` or `String` converts
/// into an id without texts, so `context.entry("Long", ..)` places the same order as before.
///
/// ```
/// use egui_charts::model::{Bar, OrderSide, OrderType, Timeframe};
/// use egui_charts::strategies::{
///     Backtest, OrderTag, Strategy, StrategyAlertFrequency, StrategyContext,
/// };
///
/// struct Breakout;
///
/// impl Strategy for Breakout {
///     fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
///         if context.position() == 0.0 {
///             let tag = OrderTag::new("Long")
///                 .with_comment("Breakout")
///                 .with_alert_message("Bought the breakout");
///             context.entry(tag, OrderSide::Buy, 1.0, OrderType::Market);
///         } else {
///             context.alert("Holding the breakout", StrategyAlertFrequency::OncePerBar);
///         }
///     }
/// }
///
/// let time = |minute: i64| chrono::DateTime::from_timestamp(minute * 60, 0).unwrap();
/// let bars: Vec<_> = (0..3)
///     .map(|minute| Bar::new(time(minute), 100.0, 101.0, 99.0, 100.0, 1.0))
///     .collect();
/// let mut run = Backtest::new("Breakout", "SYM", Timeframe::Min1, 10_000.0);
/// // The last bar is still forming: the first bar's entry fills as the second opens.
/// let fills = run.update(&mut Breakout, &bars, &[]);
/// assert_eq!(fills[0].comment.as_deref(), Some("Breakout"));
/// assert_eq!(fills[0].alert_message.as_deref(), Some("Bought the breakout"));
/// assert_eq!(run.new_alerts()[0].message, "Holding the breakout");
/// assert_eq!(run.new_alerts()[0].time, bars[1].time);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OrderTag {
    /// The order's id, as [`StrategyContext::cancel`] and [`StrategyFill::order_id`] name it.
    pub id: String,
    /// Text the order's fills carry in [`StrategyFill::comment`].
    pub comment: Option<String>,
    /// Text the order's fills carry in [`StrategyFill::alert_message`], which an alert on the
    /// fills shows when it has no message of its own.
    pub alert_message: Option<String>,
}

impl OrderTag {
    /// An id without texts.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    /// The tag with `comment`.
    pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
        self.comment = Some(comment.into());
        self
    }

    /// The tag with `alert_message`.
    pub fn with_alert_message(mut self, alert_message: impl Into<String>) -> Self {
        self.alert_message = Some(alert_message.into());
        self
    }
}

impl From<&str> for OrderTag {
    fn from(id: &str) -> Self {
        Self::new(id)
    }
}

impl From<String> for OrderTag {
    fn from(id: String) -> Self {
        Self::new(id)
    }
}

impl From<&String> for OrderTag {
    fn from(id: &String) -> Self {
        Self::new(id.as_str())
    }
}

/// How often [`StrategyContext::alert`] notifies on one bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum StrategyAlertFrequency {
    /// On any decision of the bar, forming or closed, and after its fills.
    #[default]
    OncePerBar,
    /// Only on the decision of the closed bar, never on a forming bar or after a fill.
    OncePerBarClose,
}

/// What a [`Strategy`] sees at a decision: the bars up to it and the open position. It places
/// and cancels working orders by id.
///
/// An order placed with the id of a working order replaces it, keeping its original place
/// among orders reached at the same point; an identical request leaves the working order as it
/// is. Working orders stay until they fill or are cancelled. A quantity must be positive and
/// finite and a price finite; an order with any other is ignored. Each order call takes an id or
/// an [`OrderTag`] with a comment and an alert message for the order's fills; placing an order
/// again with only other texts keeps it working with the new texts.
pub struct StrategyContext<'a> {
    bars: &'a [Bar],
    position: f64,
    orders: &'a mut Vec<Working>,
    /// The alert requests of this decision.
    alerts: &'a mut Vec<(String, StrategyAlertFrequency)>,
    price: f64,
    equity: f64,
    after_fill: bool,
    forming: bool,
    trading: bool,
    tick: u64,
    order_delay: u32,
    price_increment: f64,
    bar_clock: Option<&'a BarClock>,
}

impl std::fmt::Debug for StrategyContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrategyContext")
            .field("bars", &self.bars.len())
            .field("position", &self.position)
            .field("price", &self.price)
            .field("equity", &self.equity)
            .finish_non_exhaustive()
    }
}

impl StrategyContext<'_> {
    /// Chart bars through this decision, oldest first. Live tick decisions include the forming
    /// bar. Historical tick decisions and their fill callbacks include a candle containing only
    /// prices reached so far; other intrabar fill callbacks exclude the unfinished bar.
    /// See [`Self::is_forming_bar`].
    pub fn bars(&self) -> &[Bar] {
        self.bars
    }

    /// Open time of the daily bar of [`Backtest::bar_clock`] that holds the latest bar: on a
    /// clock with a session the bar of its trading date, so a session that crosses midnight UTC
    /// stays one day; the bar's UTC date without a clock. `None` before the first bar.
    pub(crate) fn trading_day(&self) -> Option<DateTime<Utc>> {
        let time = self.bars.last()?.time;
        let day = (self.bar_clock).map_or_else(
            || BarClock::new(Timeframe::Day1),
            |clock| clock.for_timeframe(Timeframe::Day1),
        );
        Some(day.instant_open(time))
    }

    /// The open position: positive when long, negative when short, 0 when flat.
    pub fn position(&self) -> f64 {
        self.position
    }

    /// The latest close on a bar decision, or the execution price immediately after a fill.
    pub fn price(&self) -> f64 {
        self.price
    }

    /// Account equity after fill commission, in the account currency, marked at the selected
    /// execution candle's close on bar decisions and at [`Self::price`] on fill callbacks.
    /// Original-price execution can use a different close from the strategy's smoothed decision candle.
    pub fn equity(&self) -> f64 {
        self.equity
    }

    /// Whether this is a recalculation immediately after a fill rather than a closed bar.
    pub fn is_after_fill(&self) -> bool {
        self.after_fill
    }

    /// Whether the current decision belongs to a forming live or simulated historical bar.
    /// Historical tick fill callbacks include its developing candle; other intrabar fills exclude it.
    pub fn is_forming_bar(&self) -> bool {
        self.forming
    }

    /// The run's [`BacktestSettings::price_increment`], or `None` when it is not positive and
    /// finite.
    #[cfg_attr(not(feature = "studies"), allow(dead_code))]
    pub(crate) fn price_increment(&self) -> Option<f64> {
        Some(self.price_increment).filter(|tick| tick.is_finite() && *tick > 0.0)
    }

    /// Places an entry of `quantity` on `side`. Against an open position on the other side it
    /// closes that position first, then opens `quantity` on `side`; on the same side it adds.
    /// Pass `None` to use the settings' order size, calculated when the order fills. Trailing stop
    /// entries are ignored; [`exit_trailing`](Self::exit_trailing) trails exits.
    pub fn entry(
        &mut self,
        id: impl Into<OrderTag>,
        side: OrderSide,
        quantity: impl Into<Option<f64>>,
        order_type: OrderType,
    ) {
        let finite = match order_type {
            OrderType::Market => true,
            OrderType::Limit(price) | OrderType::Stop(price) => price.is_finite(),
            OrderType::StopLimit { stop, limit } => stop.is_finite() && limit.is_finite(),
            OrderType::TrailingStop { .. } => false,
        };
        if finite {
            self.place(id.into(), quantity.into(), Kind::Entry(side, order_type));
        }
    }

    /// Places an exit that reduces the open position by `quantity`, or closes it with `None`. It
    /// fills at the `take_profit` limit or the `stop_loss` stop, whichever the price reaches
    /// first, or at market without either. An exit only reduces the position open when it is
    /// placed or, placed while flat, the position the next entry opens; once that position is
    /// closed or reversed, the exit is cancelled.
    pub fn exit(
        &mut self,
        id: impl Into<OrderTag>,
        quantity: Option<f64>,
        take_profit: Option<f64>,
        stop_loss: Option<f64>,
    ) {
        if take_profit.into_iter().chain(stop_loss).all(f64::is_finite) {
            let side = exit_side(self.position);
            self.place(
                id.into(),
                quantity,
                Kind::Exit(take_profit, stop_loss, side),
            );
        }
    }

    /// Cancels the working order with this id, if any.
    pub fn cancel(&mut self, id: &str) {
        self.orders.retain(|order| order.id != id);
    }

    /// Brackets entries on `side` at positive price distances from their average fill price.
    /// The bracket can precede its entry and protects it on its execution bar, including gaps
    /// and slippage. Adding an entry moves the bracket with the position's average price.
    /// It closes the whole position, then protects any queued entries on that side. Without
    /// a queued entry it is cancelled when the position closes or reverses.
    pub fn exit_relative(
        &mut self,
        id: impl Into<OrderTag>,
        side: OrderSide,
        take_profit: f64,
        stop_loss: f64,
    ) {
        if [take_profit, stop_loss]
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
        {
            self.place(
                id.into(),
                None,
                Kind::RelativeExit(take_profit, stop_loss, side),
            );
        }
    }

    /// Protects entries on `side` with a trailing stop and an optional fixed stop at
    /// `stop_loss` distance from the position's average fill price. Trailing starts when price
    /// reaches `activation` distance in its favour, then follows the best price at `offset`.
    /// Both fill and slip as stops along the bar path; the nearer stop fills first.
    /// Like [`Self::exit_relative`], this closes the whole position, can precede its entry and
    /// protects it on its execution bar. Closing or reversing cancels it unless an entry on
    /// `side` is still working. A new request keeps the best price; closing forgets it.
    /// `activation` must be finite and nonnegative, `offset` finite and positive, and any
    /// `stop_loss` finite and positive. Other requests are ignored.
    pub fn exit_trailing(
        &mut self,
        id: impl Into<OrderTag>,
        side: OrderSide,
        stop_loss: Option<f64>,
        activation: f64,
        offset: f64,
    ) {
        if activation.is_finite()
            && activation >= 0.0
            && offset.is_finite()
            && offset > 0.0
            && stop_loss.is_none_or(|loss| loss.is_finite() && loss > 0.0)
        {
            self.place(
                id.into(),
                None,
                Kind::TrailingExit {
                    stop_loss,
                    activation,
                    offset,
                    side,
                },
            );
        }
    }

    /// Raises an alert with `message` in a live run, also on a bar where the strategy places no
    /// order. [`Backtest::new_alerts`] returns it after the update, and
    /// `services::AlertEngine::strategy_alerts` delivers it to the run's strategy-fill alerts. A
    /// message notifies at most once per bar, however many decisions of the bar raise it: with
    /// [`StrategyAlertFrequency::OncePerBar`] the first decision that raises it notifies, with
    /// [`StrategyAlertFrequency::OncePerBarClose`] only the decision of the closed bar. Alerts are
    /// ignored before [`BacktestSettings::start_time`], with an empty message, in [`Backtest::run`]
    /// and the other historical runs, and when no bar precedes the decision.
    pub fn alert(&mut self, message: impl Into<String>, frequency: StrategyAlertFrequency) {
        self.alerts.push((message.into(), frequency));
    }

    fn place(&mut self, tag: OrderTag, quantity: Option<f64>, kind: Kind) {
        if !self.trading {
            return;
        }
        if quantity.is_some_and(|quantity| !quantity.is_finite() || quantity <= 0.0) {
            return;
        }
        let order = Working {
            id: tag.id,
            comment: tag.comment,
            alert_message: tag.alert_message,
            quantity,
            kind,
            deferred: (self.after_fill || self.forming).then_some(self.tick),
            delay: self.order_delay,
            triggered: None,
            active: None,
            best: None,
        };
        match self
            .orders
            .iter_mut()
            .find(|working| working.id == order.id)
        {
            Some(working)
                if working.quantity == order.quantity
                    && (working.kind == order.kind || working.triggered == Some(order.kind)) =>
            {
                // New texts do not make a new request: the order keeps its place, delay and trigger.
                working.comment = order.comment;
                working.alert_message = order.alert_message;
            }
            Some(working) => {
                let best = match (working.kind, order.kind) {
                    (Kind::TrailingExit { side: a, .. }, Kind::TrailingExit { side: b, .. })
                        if a == b =>
                    {
                        working.best
                    }
                    _ => None,
                };
                *working = Working { best, ..order };
            }
            None => self.orders.push(order),
        }
    }
}

/// A working order of a backtest.
#[derive(Clone, Debug, PartialEq)]
struct Working {
    id: String,
    /// The texts the order's fills carry, see [`OrderTag`].
    comment: Option<String>,
    alert_message: Option<String>,
    /// `None` for an exit of the whole position or an entry using the default size.
    quantity: Option<f64>,
    kind: Kind,
    /// Orders created after a fill or on a forming-bar decision wait for a subsequent price point.
    deferred: Option<u64>,
    /// Price points still to pass before the order can fill.
    delay: u32,
    /// The stop-limit request this order came from, once its stop has triggered.
    triggered: Option<Kind>,
    /// Tick where the order starts working after its stop triggered or after it waited, already
    /// reached, at the point it was placed or its delay ended. A limit already reached there
    /// never traded through its threshold while working.
    active: Option<u64>,
    /// A trailing exit's best price since activation, absent before it starts.
    best: Option<f64>,
}

/// How an execution at a reached price point is priced.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pricing {
    /// The point, moved by slippage.
    Slips,
    /// The limit after a crossing, or the point of a gap when limits must be crossed.
    Verified,
    /// The point: the order first became fillable there, so no crossing took place.
    Market,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Entry(OrderSide, OrderType),
    /// Take profit, stop loss and the exit's side, `None` until a position opens for it to reduce.
    Exit(Option<f64>, Option<f64>, Option<OrderSide>),
    /// Distances from the position's average fill price and the entry side to protect.
    RelativeExit(f64, f64, OrderSide),
    /// Fixed stop distance, activation distance, trail offset and the entry side to protect.
    TrailingExit {
        stop_loss: Option<f64>,
        activation: f64,
        offset: f64,
        side: OrderSide,
    },
}

/// An entry's quantity that is still open.
#[derive(Clone, Debug, PartialEq)]
struct Lot {
    entry: String,
    side: OrderSide,
    quantity: f64,
    entry_quantity: f64,
    time: DateTime<Utc>,
    price: f64,
    fees: f64,
}

/// Runs a [`Strategy`] over bars and reports the result as a [`StrategyReport`].
///
/// The strategy decides on each bar once it closes. Its orders fill no earlier than the next
/// bar, along that bar's price path: from the open to the extreme nearer the open (the high when
/// both are as near within a few ulps), then to the other extreme, then to the close. A market
/// order fills at the open. A limit, stop or stop-limit order fills where the path reaches it, at
/// its limit or stop price, or at the open when the bar opened beyond it; a triggered stop-limit
/// order works on as a limit order from its stop. Orders the path reaches at the same point fill
/// in the order they were first placed. An exit with a take profit and a stop loss fills whichever
/// the path reaches first. A trailing exit follows the best price after its activation level
/// is reached and fills as a stop when the path returns to its offset.
/// With `settings.fill_on_close`, orders are tried again at the close of
/// the bar they were placed on, where market orders fill and priced orders fill if the close
/// satisfies them. `settings.order_delay` holds new orders back for that many further price points.
///
/// Each entry is a trade, closed by exits and opposite entries first in first out; each partial
/// exit is its own trade with its share of the entry. A trade's label names its entry and exit
/// orders, such as "Long / Take profit", or the entry alone while open. Profit is the price
/// difference times the quantity, converted at the exit's exchange rate when the account currency
/// differs from the instrument's, less its allocated fees. Each trade records that rate in
/// [`StrategyTrade::exchange_rate`], and an open trade the latest rate, so its excursions convert
/// at it. Without a start time, the equity curve holds the initial capital one interval before
/// the first bar, then the account value at each bar's close, stamped with the bar's time. With a
/// start time it begins there and subsequent marks use chart-bar closing times. Fills use the
/// times of their chart or finer bars. Close fills on trade-based bars use the last source time,
/// which stays fixed as bars arrive.
/// Each mark has an [`EquityRange`] recording the account extremes and largest fall and rise
/// along the path its fills walk, including finer bars and the chart close.
///
/// Bars are oldest first, in strictly increasing time order. A bar without finite prices, or
/// whose high and low do not contain its open and close, fills no orders and has no equity
/// value or range.
/// Settings apply sizing, pyramiding, costs and funding at each execution; a funding deficit
/// liquidates along the path. Optional finer bars determine fills within each chart bar.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Backtest {
    /// What the report calls the run.
    pub name: String,
    /// The instrument the bars are of.
    pub symbol: String,
    /// The bar interval.
    pub timeframe: Timeframe,
    /// Account and execution assumptions, also recorded in the report's properties.
    pub settings: BacktestSettings,
    /// Currency of the instrument's prices, such as
    /// [`Instrument::currency`](crate::model::Instrument::currency). The report is in it when
    /// `settings.currency` is unset; when that names another currency, amounts convert at
    /// [`Self::exchange_rates`]. `None` converts nothing.
    pub instrument_currency: Option<String>,
    /// The host's answer to [`Self::exchange_rate_request`]: units of the account currency per
    /// unit of `instrument_currency`, each point's close applying from its time until the next
    /// point, in any order; of points with one time, the last applies. Used only while the
    /// currencies differ. A run that needs a rate where none applies, or where it is not finite
    /// and positive, reports [`StrategyReport::unavailable`] instead of trades and equity.
    pub exchange_rates: Vec<Bar>,
    /// The host's answer to [`Strategy::calculation_timeframe`]: the instrument's own bars of that
    /// interval, in any order, stamped as [`Self::bar_clock`] places them. A strategy that names
    /// an interval receives no bars without them.
    pub calculation_bars: Vec<Bar>,
    /// The host's answers to [`Strategy::data_requests`], in any order. A strategy reading a
    /// history no answer matches receives it without bars.
    pub data: Vec<StrategyData>,
    /// The instrument's calendar, including its zone and exchange session, used to place chart
    /// and calculation bars. Each chart bar reads only calculation bars closed by its close.
    /// The clock's interval is ignored. `None` uses UTC boundaries without a session.
    pub bar_clock: Option<BarClock>,
    live: Option<Box<live::LiveState>>,
}

/// A history a strategy reads besides the chart bars: the host's answer to one of
/// [`Strategy::data_requests`], kept in [`Backtest::data`].
///
/// ```
/// use egui_charts::data::StudyDataRequest;
/// use egui_charts::model::{Bar, BarClock, Timeframe};
/// use egui_charts::strategies::{Backtest, StrategyData};
///
/// let request = StudyDataRequest {
///     symbol: "SPY".into(),
///     timeframe: Some(Timeframe::Day1),
///     metric: None,
/// };
/// let time = "2026-01-05T00:00:00Z".parse()?;
/// let bars = vec![Bar::new(time, 100.0, 101.0, 99.0, 100.5, 1_000.0)];
/// let mut backtest = Backtest::new("Run", "AAPL", Timeframe::Hour1, 10_000.0);
/// backtest.data.push(StrategyData::new(request, bars, BarClock::new(Timeframe::Day1)));
/// assert_eq!(backtest.data[0].bars.len(), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StrategyData {
    /// The request this answers, as [`Strategy::data_requests`] or the strategy tester's history
    /// request names it. An empty symbol or absent interval is the backtest's own.
    pub request: StudyDataRequest,
    /// The history's bars, in any order; bars with a non-finite price are left out.
    pub bars: Vec<Bar>,
    /// The calendar of the history's instrument, including its zone and exchange session, which
    /// places its bars and their closes. Its interval is ignored.
    pub clock: BarClock,
}

impl StrategyData {
    /// The answer to `request`: its `bars` on the calendar `clock`.
    pub fn new(request: StudyDataRequest, bars: Vec<Bar>, clock: BarClock) -> Self {
        Self {
            request,
            bars,
            clock,
        }
    }
}

/// `request` with an empty symbol as `symbol` and an absent interval as `timeframe`.
pub(crate) fn resolved_request(
    request: &StudyDataRequest,
    symbol: &str,
    timeframe: Timeframe,
) -> StudyDataRequest {
    StudyDataRequest {
        symbol: if request.symbol.is_empty() {
            symbol.to_owned()
        } else {
            request.symbol.clone()
        },
        timeframe: Some(request.timeframe.unwrap_or(timeframe)),
        metric: request.metric.clone(),
    }
}

impl Backtest {
    /// A backtest that fills market orders at the next bar's open.
    pub fn new(
        name: impl Into<String>,
        symbol: impl Into<String>,
        timeframe: Timeframe,
        initial_capital: f64,
    ) -> Self {
        Self {
            name: name.into(),
            symbol: symbol.into(),
            timeframe,
            live: None,
            instrument_currency: None,
            exchange_rates: Vec::new(),
            calculation_bars: Vec::new(),
            data: Vec::new(),
            bar_clock: None,
            settings: BacktestSettings {
                initial_capital,
                ..Default::default()
            },
        }
    }

    /// The exchange rates to supply in [`Self::exchange_rates`]: from the instrument's currency
    /// into `settings.currency`, when both are known and differ.
    ///
    /// ```
    /// use egui_charts::data::StudyDataRequest;
    /// use egui_charts::model::Timeframe;
    /// use egui_charts::strategies::Backtest;
    ///
    /// let mut backtest = Backtest::new("Run", "AAPL", Timeframe::Day1, 10_000.0);
    /// backtest.instrument_currency = Some("USD".into());
    /// assert_eq!(backtest.exchange_rate_request(), None);
    /// backtest.settings.currency = Some("EUR".into());
    /// assert_eq!(
    ///     backtest.exchange_rate_request(),
    ///     Some(StudyDataRequest::exchange_rate("USD", "EUR"))
    /// );
    /// ```
    pub fn exchange_rate_request(&self) -> Option<StudyDataRequest> {
        self.conversion()
            .map(|(from, to)| StudyDataRequest::exchange_rate(from, to))
    }

    /// Runs `strategy` over `bars` and reports its trades, equity and assumptions.
    ///
    /// Supply original OHLC even when `ChartType::Heikin` is selected: the engine derives
    /// decision candles and selects original or derived execution prices independently.
    /// `lower` supplies finer bars of the same symbol. Valid bars are walked in time order inside
    /// each chart bar; a chart bar without any falls back to its own path. Decisions and equity
    /// remain on the chart interval unless historical tick decisions are enabled. Finer prices
    /// apply to regular candles and original-price execution; derived-price fills use their own
    /// candle path. Pass `&[]` to use chart bars alone.
    ///
    /// A strategy naming a [`calculation_timeframe`](Strategy::calculation_timeframe) receives
    /// [`Self::calculation_bars`] with each chart bar's last closed one before preparation, and
    /// one naming [`data_requests`](Strategy::data_requests) receives [`Self::data`].
    ///
    /// With a start time, `prepare` still receives every bar that closes by the end time, or none
    /// with historical tick decisions, whose calculations refresh through `prepare_update`.
    /// Chart bars opening before the start cannot trade. Equity starts at the requested time and
    /// subsequent points use chart-bar closes, so the starting value and first close have
    /// distinct timestamps. A final execution bar without a known end labels its equity mark one
    /// nanosecond after its last source time. With an end time, chart bars that close after it are
    /// left out, as [`BacktestSettings::end_time`] describes.
    ///
    /// # Panics
    ///
    /// Panics if the starting capital is not finite.
    pub fn run(&self, strategy: &mut dyn Strategy, bars: &[Bar], lower: &[Bar]) -> StrategyReport {
        finish_now(self.run_inner(strategy, bars, lower, false))
    }

    /// Runs the same fills as [`Self::run`], yielding between batches of 256 chart or finer bars.
    ///
    /// Poll from an executor or once per frame. Dropping the future cancels the run. Strategy
    /// preparation and individual callbacks remain synchronous, so hosts should keep them bounded,
    /// except a closed bar's decision that a strategy leaves unfinished through
    /// [`Strategy::is_deciding`], which yields until it ends.
    ///
    /// # Panics
    ///
    /// Panics if the starting capital is not finite.
    pub async fn run_async(
        &self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
        lower: &[Bar],
    ) -> StrategyReport {
        self.run_inner(strategy, bars, lower, true).await
    }

    async fn run_inner(
        &self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
        lower: &[Bar],
        cooperative: bool,
    ) -> StrategyReport {
        let settings = &self.settings;
        let mut report = self.new_report(strategy, lower.len());
        if let Err(reason) = settings.slippage.validate_fraction() {
            report.unavailable = Some(reason.into());
            return report;
        }
        let prices = bars;
        let candles = (settings.chart_type == ChartType::Heikin)
            .then(|| crate::model::BarData::from_bars(bars.to_vec()).to_heikin_ashi());
        let bars = candles.as_ref().map_or(bars, |data| data.bars.as_slice());
        let last = settings.bars_before_end(self.timeframe, bars);
        let mut lower: Vec<_> = lower.iter().filter(|bar| valid_bar(bar)).collect();
        lower.sort_by_key(|bar| bar.time);
        lower.dedup_by_key(|bar| bar.time);
        strategy.set_timeframe(self.timeframe);
        let calculation = self.supply_calculation(strategy, &bars[..last]);
        self.supply_data(strategy);
        strategy.prepare(
            if settings.recalculate_on_history && !settings.chart_type.transforms_data() {
                &[]
            } else {
                &bars[..last]
            },
        );
        let rates = self.rates();
        let mut run = Run {
            orders: Vec::new(),
            lots: Vec::new(),
            trades: Vec::new(),
            realized: 0.0,
            rejected: 0,
            settings,
            strategy,
            calculation,
            history: Cow::Borrowed(&[]),
            prices,
            trading: false,
            tick: 0,
            open_tick: 0,
            fills: None,
            alerts: None,
            raised: Vec::new(),
            requested: Vec::new(),
            forming: false,
            margin_calls: Vec::new(),
            peak_margin: 0.0,
            range: None,
            rate: if rates.is_some() { f64::NAN } else { 1.0 },
            rates,
            unconverted: Cell::new(false),
            bar_clock: self.bar_clock.as_ref(),
        };
        run.start_equity(self.timeframe, &bars[..last], &mut report);
        let mut processed = cooperative.then_some(0);
        for index in 0..last {
            run.closed_bar_inner(bars, index, &lower, &mut report, true, &mut processed)
                .await;
        }
        run.report_trades(&mut report);
        if run.unconverted.get() {
            self.withhold(&mut report);
        }
        if let Some(failure) = run.strategy.failure() {
            self.withhold(&mut report);
            report.unavailable = Some(failure);
        }
        report
    }

    /// Supplies [`Self::data`] for the strategy's [`Strategy::data_requests`], dated on the
    /// chart's bars with interval close awaited.
    fn supply_data(&self, strategy: &mut dyn Strategy) {
        let requests = strategy.data_requests();
        if requests.is_empty() {
            return;
        }
        let clock = self
            .bar_clock
            .clone()
            .unwrap_or_else(|| BarClock::new(self.timeframe));
        let chart = StudyChart {
            clock: clock.for_timeframe(self.timeframe),
            wait_for_close: true,
        };
        let histories: Vec<_> = requests
            .iter()
            .map(|request| {
                let resolved = resolved_request(request, &self.symbol, self.timeframe);
                let answer = (self.data.iter()).find(|data| {
                    resolved_request(&data.request, &self.symbol, self.timeframe) == resolved
                });
                let mut bars: Vec<Bar> = answer.map_or_else(Vec::new, |answer| {
                    (answer.bars.iter())
                        .filter(|bar| valid_bar(bar))
                        .cloned()
                        .collect()
                });
                bars.sort_by_key(|bar| bar.time);
                bars.dedup_by_key(|bar| bar.time);
                let timeframe = resolved.timeframe.unwrap_or(self.timeframe);
                let clock = answer.map_or_else(
                    || BarClock::new(timeframe),
                    |answer| answer.clock.for_timeframe(timeframe),
                );
                (bars, clock, timeframe)
            })
            .collect();
        let data: Vec<_> = (requests.into_iter().zip(&histories))
            .map(|(request, (bars, clock, timeframe))| StudyData {
                request,
                bars,
                clock: clock.clone(),
                instrument: None,
                timeframe: *timeframe,
                chart: Some(chart.clone()),
            })
            .collect();
        strategy.set_data(&data);
    }

    /// Maps chart closes and historical opens using the instrument's schedule alone.
    fn supply_calculation(
        &self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
    ) -> Option<HistoricalCalculation> {
        let timeframe = strategy.calculation_timeframe()?;
        let clock = self
            .bar_clock
            .clone()
            .unwrap_or_else(|| BarClock::new(self.timeframe));
        let (chart, own) = (
            clock.for_timeframe(self.timeframe),
            clock.for_timeframe(timeframe),
        );
        let mut calculation: Vec<Bar> = self
            .calculation_bars
            .iter()
            .filter(|bar| valid_bar(bar))
            .cloned()
            .collect();
        calculation.sort_by_key(|bar| bar.time);
        calculation.dedup_by_key(|bar| bar.time);
        if self.settings.chart_type == ChartType::Heikin {
            calculation = BarData::from_bars(calculation).to_heikin_ashi().bars;
        }
        let opens: Vec<_> = calculation
            .iter()
            .map(|bar| own.bar_open(bar.time))
            .collect();
        // Trade-based bars have no scheduled close.
        let timed = !self.timeframe.is_trade_based() && !timeframe.is_trade_based();
        let closed: Vec<_> = bars
            .iter()
            .map(|bar| {
                let next = chart
                    .next_trading_open(chart.bar_open(bar.time))
                    .filter(|_| timed)?;
                let until = own.instant_open(chart.bar_start(next));
                opens.partition_point(|open| *open < until).checked_sub(1)
            })
            .collect();
        strategy.set_calculation_bars(&calculation, &closed);
        (self.settings.recalculate_on_history && !self.settings.chart_type.transforms_data()).then(
            || HistoricalCalculation {
                bars: calculation,
                closed,
                opened: bars
                    .iter()
                    .map(|bar| {
                        if !timed {
                            return None;
                        }
                        let until = own.instant_open(chart.bar_start(chart.bar_open(bar.time)));
                        opens.partition_point(|open| *open < until).checked_sub(1)
                    })
                    .collect(),
            },
        )
    }

    fn new_report(&self, strategy: &dyn Strategy, lower_count: usize) -> StrategyReport {
        let settings = &self.settings;
        assert!(
            settings.initial_capital.is_finite(),
            "starting capital must be finite"
        );
        let mut report = StrategyReport::new(
            &self.name,
            &self.symbol,
            self.timeframe,
            settings.initial_capital,
        );
        report.currency = self.account_currency().map(str::to_owned);
        report.price_decimals = settings.price_decimals();
        report.risk_free_rate = settings.risk_free_rate;
        let size = match settings.order_size {
            OrderSize::Fixed(value) => format!("Fixed units: {value}"),
            OrderSize::EquityFraction(value) => format!("Equity fraction: {value}"),
            OrderSize::Cash(value) => format!("Cash: {value}"),
        };
        let commission = match settings.commission {
            Commission::Fraction(value) => format!("Fraction: {}", nonnegative(value)),
            Commission::PerUnit(value) => format!("Per unit: {}", nonnegative(value)),
            Commission::PerOrder(value) => format!("Per order: {}", nonnegative(value)),
        };
        let slippage = match settings.slippage {
            Slippage::Fraction(value) => format!("Fraction: {value}"),
            Slippage::Ticks { ticks, tick_size } => {
                format!("{ticks} ticks of {}", nonnegative(tick_size))
            }
            Slippage::Increments(ticks) => {
                format!("{ticks} ticks of {}", nonnegative(settings.price_increment))
            }
        };
        report.properties = vec![
            ("Order size".into(), size),
            ("Pyramiding".into(), settings.pyramiding().to_string()),
            ("Commission".into(), commission),
            ("Slippage".into(), slippage),
            ("Leverage".into(), settings.leverage().to_string()),
            (
                "Long funding fraction".into(),
                settings.funding(OrderSide::Buy).to_string(),
            ),
            (
                "Short funding fraction".into(),
                settings.funding(OrderSide::Sell).to_string(),
            ),
            (
                "Long margin calls".into(),
                settings.margin_calls(OrderSide::Buy).into(),
            ),
            (
                "Short margin calls".into(),
                settings.margin_calls(OrderSide::Sell).into(),
            ),
            (
                "Verify limit crossing".into(),
                settings.require_limit_cross.to_string(),
            ),
            (
                "Price increment".into(),
                settings.price_increment.to_string(),
            ),
            (
                "Liquidation unit step".into(),
                settings.liquidation_increment.to_string(),
            ),
            (
                "Order execution delay".into(),
                settings.order_delay.to_string(),
            ),
            (
                "Historical tick decisions".into(),
                settings.recalculate_on_history.to_string(),
            ),
            (
                "Decision chart type".into(),
                settings.chart_type.to_string(),
            ),
            (
                "Original-price execution".into(),
                settings.original_price_fills.to_string(),
            ),
            ("Fill on close".into(), settings.fill_on_close.to_string()),
            (
                "Recalculate after fills".into(),
                settings.recalculate_after_fills.to_string(),
            ),
            (
                "Recalculate on every update".into(),
                settings.recalculate_on_every_update.to_string(),
            ),
        ];
        report.properties.push((
            "Start time".into(),
            settings
                .start_time
                .map_or_else(|| "All supplied history".into(), |time| time.to_rfc3339()),
        ));
        report.properties.push((
            "End time".into(),
            settings
                .end_time
                .map_or_else(|| "Newest supplied bar".into(), |time| time.to_rfc3339()),
        ));
        report
            .properties
            .push(("Lower-interval bars".into(), lower_count.to_string()));
        report.properties.extend(
            strategy
                .inputs()
                .into_iter()
                .map(|(name, value)| (format!("Input: {name}"), value)),
        );
        report
    }

    /// `settings.currency`, or the instrument's when that is unset.
    fn account_currency(&self) -> Option<&str> {
        currency_code(self.settings.currency.as_deref())
            .or_else(|| currency_code(self.instrument_currency.as_deref()))
    }

    /// The instrument's and the account's currencies while amounts convert between them.
    fn conversion(&self) -> Option<(&str, &str)> {
        let from = currency_code(self.instrument_currency.as_deref())?;
        let to = currency_code(self.settings.currency.as_deref())?;
        (!same_currency(from, to)).then_some((from, to))
    }

    /// The exchange rates in time order while amounts convert. The sort is stable, so of the
    /// points of one time the last supplied is found.
    fn rates(&self) -> Option<Vec<Bar>> {
        self.conversion()?;
        let mut rates = self.exchange_rates.clone();
        rates.sort_by_key(|rate| rate.time);
        Some(rates)
    }

    /// Replaces the trades, equity and margin data of a run that needed a rate where none applied
    /// with the reason. Its properties stay.
    fn withhold(&self, report: &mut StrategyReport) {
        if let Some((from, to)) = self.conversion() {
            report.unavailable = Some(format!(
                "Exchange rates from {from} to {to} are unavailable"
            ));
        }
        report.trades.clear();
        report.equity.clear();
        report.margin.clear();
        report.peak_margin.clear();
        report.margin_calls.clear();
        report.equity_ranges.clear();
    }
}

fn finish_now<T>(future: impl std::future::Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::future::Future::poll(future.as_mut(), &mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => unreachable!("synchronous execution never yields"),
    }
}

async fn execution_step(processed: &mut Option<usize>, strategy: &mut dyn Strategy) {
    if let Some(processed) = processed {
        if strategy.should_yield() || processed.is_multiple_of(256) {
            yield_now().await;
        }
        *processed += 1;
    }
}

async fn yield_now() {
    let mut yielded = false;
    std::future::poll_fn(|context| {
        if yielded {
            std::task::Poll::Ready(())
        } else {
            yielded = true;
            context.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await;
}

/// Calendar months have calendar boundaries; execution bars end at the next chart open.
fn bar_end(timeframe: Timeframe, bar: &Bar, next: Option<&Bar>) -> Option<DateTime<Utc>> {
    match timeframe {
        Timeframe::Month1 => bar.time.checked_add_months(chrono::Months::new(1)),
        Timeframe::Months(count) => bar
            .time
            .checked_add_months(chrono::Months::new(count.get())),
        _ if timeframe.is_trade_based() => next.map(|bar| bar.time),
        _ => bar.time.checked_add_signed(timeframe.duration()),
    }
}

pub(crate) fn valid_bar(bar: &Bar) -> bool {
    [bar.open, bar.high, bar.low, bar.close]
        .iter()
        .all(|price| price.is_finite())
        && bar.low <= bar.open.min(bar.close)
        && bar.high >= bar.open.max(bar.close)
}

/// The side of an exit from `position`, `None` while flat.
fn exit_side(position: f64) -> Option<OrderSide> {
    if position > 0.0 {
        Some(OrderSide::Sell)
    } else if position < 0.0 {
        Some(OrderSide::Buy)
    } else {
        None
    }
}

fn sign(side: OrderSide) -> f64 {
    match side {
        OrderSide::Buy => 1.0,
        OrderSide::Sell => -1.0,
    }
}

struct HistoricalCalculation {
    bars: Vec<Bar>,
    closed: Vec<Option<usize>>,
    opened: Vec<Option<usize>>,
}

struct Run<'a> {
    orders: Vec<Working>,
    /// Open entries, oldest first, all on one side.
    lots: Vec<Lot>,
    trades: Vec<StrategyTrade>,
    /// Realized price profits less every commission paid, including open entries' fees.
    realized: f64,
    rejected: usize,
    settings: &'a BacktestSettings,
    strategy: &'a mut dyn Strategy,
    calculation: Option<HistoricalCalculation>,
    history: Cow<'a, [Bar]>,
    prices: &'a [Bar],
    trading: bool,
    tick: u64,
    /// The tick of the last bar open, which tells a gap from a price reached during the bar.
    open_tick: u64,
    fills: Option<&'a mut Vec<StrategyFill>>,
    /// Alerts of a live run, collected like `fills`; `None` in historical runs.
    alerts: Option<&'a mut Vec<StrategyAlert>>,
    /// The bar time and message of each alert raised on the two newest bars, so a message
    /// notifies once per bar across decisions and live updates.
    raised: Vec<(DateTime<Utc>, String)>,
    /// The alert requests of the current decision.
    requested: Vec<(String, StrategyAlertFrequency)>,
    forming: bool,
    /// Time and quantity of each filled margin call.
    margin_calls: Vec<(DateTime<Utc>, f64)>,
    /// Largest margin used since the last equity mark.
    peak_margin: f64,
    /// Equity movements reached along the current bar, retained across live updates.
    range: Option<EquityRange>,
    /// Exchange rates in time order while amounts convert into the account currency.
    rates: Option<Vec<Bar>>,
    /// Units of the account currency per unit of the instrument's at the current price point:
    /// 1 without conversion, NaN where no rate applies.
    rate: f64,
    /// Whether an amount needed a rate where none applied.
    unconverted: Cell<bool>,
    bar_clock: Option<&'a BarClock>,
}

impl<'a> Run<'a> {
    fn prepare_history_update(&mut self) {
        if let Some(calculation) = &mut self.calculation {
            let index = self.history.len() - 1;
            let closed = calculation.closed[index];
            // Finished host candles stay hidden until the historical chart candle closes.
            if self.forming {
                calculation.closed[index] = calculation.opened[index];
            }
            self.strategy
                .set_calculation_bars(&calculation.bars, &calculation.closed);
            calculation.closed[index] = closed;
        }
        self.strategy.prepare_update(&self.history);
    }

    fn start_equity(&self, timeframe: Timeframe, bars: &[Bar], report: &mut StrategyReport) {
        if let Some(first) = bars.iter().find(|bar| {
            self.settings
                .start_time
                .is_none_or(|start| bar.time >= start)
        }) {
            let interval = timeframe.duration().max(TimeDelta::milliseconds(1));
            let before = first.time.checked_sub_signed(interval);
            let time = self
                .settings
                .start_time
                .unwrap_or(before.unwrap_or(DateTime::<Utc>::MIN_UTC));
            report.equity.push((time, self.settings.initial_capital));
            report.margin.push((time, 0.0));
            report.peak_margin.push((time, 0.0));
            let capital = self.settings.initial_capital;
            report
                .equity_ranges
                .push(EquityRange::new(capital, capital, 0.0, 0.0));
        }
    }

    async fn closed_bar_inner(
        &mut self,
        bars: &'a [Bar],
        index: usize,
        lower: &[&Bar],
        report: &mut StrategyReport,
        walk: bool,
        processed: &mut Option<usize>,
    ) {
        execution_step(processed, &mut *self.strategy).await;
        self.forming = false;
        if walk {
            self.range = None;
        }
        let timeframe = report.timeframe;
        let bar = &bars[index];
        self.trading = self
            .settings
            .start_time
            .is_none_or(|start| bar.time >= start);
        let historical = self.settings.recalculate_on_history
            && !self.settings.chart_type.transforms_data()
            && walk
            && valid_bar(bar);
        if !self.trading && !historical {
            self.history = Cow::Borrowed(&bars[..=index]);
            self.decide_closed(bar.close, processed).await;
            return;
        }
        let end = bar_end(timeframe, bar, bars.get(index + 1));
        if historical {
            if self.history.len() != index || !matches!(self.history, Cow::Owned(_)) {
                self.history = Cow::Owned(bars[..index].to_vec());
            }
            self.history.to_mut().push(Bar::new(
                bar.time, bar.open, bar.open, bar.open, bar.open, 0.0,
            ));
        } else {
            self.history = Cow::Borrowed(&bars[..index]);
        }
        let execution = if self.settings.chart_type == ChartType::Heikin
            && self.settings.original_price_fills
        {
            &self.prices[index]
        } else {
            bar
        };
        let valid = valid_bar(bar) && valid_bar(&self.prices[index]);
        let lower = if self.settings.chart_type == ChartType::Heikin
            && !self.settings.original_price_fills
        {
            &[][..]
        } else {
            lower
        };
        let from = lower.partition_point(|lower| lower.time < bar.time);
        let to = lower.partition_point(|lower| end.is_none_or(|end| lower.time < end));
        let last_price_time = if from < to {
            lower[to - 1].time
        } else {
            bar.time
        };
        if valid && walk {
            if from < to {
                for (offset, lower) in lower[from..to].iter().enumerate() {
                    execution_step(processed, &mut *self.strategy).await;
                    if historical {
                        self.history_ticks(lower, (offset + 1 == to - from).then_some(bar));
                    } else {
                        self.fill_bar(lower);
                    }
                }
            } else if historical {
                self.history_ticks(bar, Some(bar));
            } else {
                self.fill_bar(execution);
            }
        }
        if !historical {
            self.history = Cow::Borrowed(&bars[..=index]);
            if self.settings.recalculate_on_history && !self.settings.chart_type.transforms_data() {
                self.prepare_history_update();
            }
            self.decide_closed(bar.close, processed).await;
        }
        if !self.trading {
            return;
        }
        if valid && self.settings.fill_on_close {
            // Execution bars have no fixed end; keep fill times stable as history grows.
            let close_time = if timeframe.is_trade_based() {
                last_price_time
            } else if from < to || self.settings.start_time.is_some() {
                end.unwrap_or(last_price_time)
            } else {
                bar.time
            };
            self.fill_close(execution.close, close_time);
        }
        let mark_time = if self.settings.start_time.is_some() {
            // A final execution bar has no known end; keep its mark after its last price.
            end.unwrap_or_else(|| {
                last_price_time
                    .checked_add_signed(TimeDelta::nanoseconds(1))
                    .unwrap_or(last_price_time)
            })
        } else {
            bar.time
        };
        // A trade-based mark's stamp is known only when the next bar closes; convert at its price.
        self.set_rate(last_price_time);
        let (equity, range) = if valid {
            let equity = self.equity(execution.close);
            // Include the chart close even when finer bars ended at a different price.
            self.reach_equity(execution.close);
            (
                equity,
                self.range
                    .take()
                    .unwrap_or(EquityRange::new(equity, equity, 0.0, 0.0)),
            )
        } else {
            self.range = None;
            (
                f64::NAN,
                EquityRange::new(f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            )
        };
        report.equity.push((mark_time, equity));
        report.equity_ranges.push(range);
        let (margin, peak) = if valid {
            let margin = self.margin_used(execution.close);
            (margin, self.peak_margin.max(margin))
        } else {
            (f64::NAN, f64::NAN)
        };
        report.margin.push((mark_time, margin));
        report.peak_margin.push((mark_time, peak));
        self.peak_margin = 0.0;
    }

    fn report_trades(&self, report: &mut StrategyReport) {
        report
            .properties
            .retain(|(name, _)| name != "Rejected orders");
        report
            .properties
            .push(("Rejected orders".into(), self.rejected.to_string()));
        report.trades = self.trades.clone();
        report.margin_calls = self.margin_calls.clone();
        report.trades.extend(self.lots.iter().map(|lot| {
            let mut trade = StrategyTrade::new(lot.side, lot.quantity, lot.time, lot.price);
            trade.exchange_rate = self.rate;
            trade.label = Some(lot.entry.clone());
            trade.fees = lot.fees;
            trade
        }));
    }

    fn position(&self) -> f64 {
        self.lots.iter().fold(0.0, |position, lot| {
            position + sign(lot.side) * lot.quantity
        })
    }

    fn equity(&self, price: f64) -> f64 {
        let open = self
            .lots
            .iter()
            .map(|lot| sign(lot.side) * (price - lot.price) * lot.quantity)
            .sum::<f64>();
        // A flat account needs no exchange rate.
        let open = if self.lots.is_empty() {
            open
        } else {
            self.convert(open)
        };
        self.settings.initial_capital + self.realized + open
    }

    /// Applies the exchange rate in force at `time`: the close of the last point at or before
    /// it, when finite and positive.
    fn set_rate(&mut self, time: DateTime<Utc>) {
        if let Some(rates) = &self.rates {
            let at = rates.partition_point(|rate| rate.time <= time);
            self.rate = at
                .checked_sub(1)
                .map(|at| rates[at].close)
                .filter(|rate| rate.is_finite() && *rate > 0.0)
                .unwrap_or(f64::NAN);
        }
    }

    /// `amount` of the instrument's currency in the account currency at the current rate.
    fn convert(&self, amount: f64) -> f64 {
        if self.rate.is_nan() {
            self.unconverted.set(true);
        }
        amount * self.rate
    }

    /// The commission on a fill in the account currency; fixed amounts are already in it.
    fn fee(&self, quantity: f64, price: f64) -> f64 {
        let fee = self.settings.fee(quantity, price);
        if matches!(self.settings.commission, Commission::Fraction(_)) {
            self.convert(fee)
        } else {
            fee
        }
    }

    /// Absolute position market value times the funding fraction of its side, zero while flat.
    fn margin_used(&self, price: f64) -> f64 {
        self.lots.first().map_or(0.0, |lot| {
            let fraction = self.settings.funding(lot.side);
            // An unfunded side uses no margin, so it needs no exchange rate between its marks.
            if fraction == 0.0 {
                return 0.0;
            }
            self.convert(self.position().abs() * price.abs() * fraction)
        })
    }

    /// Include the margin at this observed market price in the current bar's peak.
    fn note_margin(&mut self, price: f64) {
        self.peak_margin = self.peak_margin.max(self.margin_used(price));
    }

    /// Count the next account value reached along the fill path, including both sides of costs.
    fn reach_equity(&mut self, price: f64) {
        let equity = self.equity(price);
        self.range = Some(match self.range {
            None => EquityRange::new(equity, equity, 0.0, 0.0),
            Some(range) => EquityRange::new(
                range.low.min(equity),
                range.high.max(equity),
                range.fall.max(range.high - equity),
                range.rise.max(equity - range.low),
            ),
        });
    }

    fn decide(&mut self, price: f64, after_fill: bool) {
        self.offer(price, after_fill);
        while self.strategy.is_deciding() {
            self.offer(price, after_fill);
        }
        self.settle(price, after_fill);
    }

    /// [`Self::decide`] for a closed bar, handing control back to a cooperative run's caller
    /// while the strategy's decision is unfinished.
    async fn decide_closed(&mut self, price: f64, processed: &mut Option<usize>) {
        self.offer(price, false);
        while self.strategy.is_deciding() {
            if processed.is_some() {
                yield_now().await;
            }
            self.offer(price, false);
        }
        self.settle(price, false);
    }

    /// Offers the strategy the decision at `price`.
    fn offer(&mut self, price: f64, after_fill: bool) {
        let position = self.position();
        let mark = if !after_fill
            && self.settings.chart_type == ChartType::Heikin
            && self.settings.original_price_fills
        {
            self.prices[self.history.len() - 1].close
        } else {
            price
        };
        let equity = self.equity(mark);
        self.strategy.on_bar(&mut StrategyContext {
            bars: &self.history,
            position,
            orders: &mut self.orders,
            alerts: &mut self.requested,
            price,
            equity,
            after_fill,
            forming: self.forming,
            trading: self.trading,
            tick: self.tick,
            order_delay: self.settings.order_delay,
            price_increment: self.settings.price_increment,
            bar_clock: self.bar_clock,
        });
    }

    /// Raises the alerts of the finished decision and clears the orders of a failed strategy.
    fn settle(&mut self, price: f64, after_fill: bool) {
        let at_close = !after_fill && !self.forming;
        match (self.alerts.as_deref_mut(), self.history.last()) {
            (Some(alerts), Some(bar)) if self.trading => {
                let time = bar.time;
                // Only the bar before the newest can still be decided again, by a fill callback.
                let keep = (self.history.len().checked_sub(2))
                    .map_or(time, |before| self.history[before].time);
                self.raised.retain(|(raised, _)| *raised >= keep);
                for (message, frequency) in self.requested.drain(..) {
                    if message.is_empty()
                        || (frequency == StrategyAlertFrequency::OncePerBarClose && !at_close)
                        || (self.raised.iter())
                            .any(|(raised, text)| *raised == time && *text == message)
                    {
                        continue;
                    }
                    self.raised.push((time, message.clone()));
                    alerts.push(StrategyAlert {
                        sequence: 0,
                        time,
                        price,
                        message,
                    });
                }
            }
            _ => self.requested.clear(),
        }
        // A strategy that stopped deciding leaves no order working, so nothing of it fills later.
        if self.strategy.failure().is_some() {
            self.orders.clear();
        }
    }

    fn fill_bar(&mut self, bar: &Bar) {
        self.open_bar();
        let [open, near, far, close] = price_path(bar);
        for (start, end) in [(open, near), (near, far), (far, close)] {
            self.fill_along(start, end, bar.time);
        }
    }

    fn history_ticks(&mut self, bar: &Bar, final_candle: Option<&Bar>) {
        self.forming = true;
        let mut previous = bar.open;
        for (point, price) in price_path(bar).into_iter().enumerate() {
            let complete = final_candle.filter(|_| point == 3);
            let price = complete.map_or(price, |bar| bar.close);
            if point == 0 {
                self.open_bar();
            }
            if self.trading {
                self.fill_segment(previous, price, bar.time, point != 0);
                self.note_margin(price);
                if point != 0 {
                    self.pass_delays();
                }
            }
            let candle = self.history.to_mut().last_mut().expect("current candle");
            candle.high = candle.high.max(price);
            candle.low = candle.low.min(price);
            candle.close = price;
            if let Some(complete) = complete {
                candle.clone_from(complete);
            } else if point == 3 {
                candle.volume += bar.volume;
            }
            self.forming = complete.is_none();
            self.prepare_history_update();
            self.decide(price, false);
            previous = price;
        }
    }

    /// Reach the first price point of a bar.
    fn open_bar(&mut self) {
        self.tick += 1;
        self.open_tick = self.tick;
        self.pass_delays();
    }

    /// Count a reached price point against delayed orders. An order whose delay ends here then
    /// waits for the next point like a newly placed one.
    fn pass_delays(&mut self) {
        for order in &mut self.orders {
            if order.delay > 0 {
                order.delay -= 1;
                if order.delay == 0 {
                    order.deferred = Some(self.tick);
                }
            }
        }
    }

    /// First point reached by a limit, kept separate from its execution price.
    fn limit_trigger(&self, side: OrderSide, limit: f64, start: f64, end: f64) -> Option<f64> {
        if !self.settings.require_limit_cross {
            return OrderType::Limit(limit).fill_price(side, start, end);
        }
        let distance = self.settings.price_increment;
        let trigger = limit - sign(side) * distance;
        if !distance.is_finite() || distance <= 0.0 || !trigger.is_finite() {
            return None;
        }
        // Decimal tick arithmetic can put the threshold a few ulps beyond the quoted price.
        let tolerance = rounding_tolerance(limit.abs().max(trigger.abs()), 4.0 * f64::EPSILON);
        let reached = |price| {
            sign(side) * (price - limit) < 0.0 && sign(side) * (price - trigger) <= tolerance
        };
        if reached(start) {
            Some(start)
        } else if reached(end) {
            Some(trigger.clamp(start.min(end), start.max(end)))
        } else {
            None
        }
    }

    fn average_price(&self) -> f64 {
        let quantity = self.position().abs();
        self.lots
            .iter()
            .map(|lot| lot.price * (lot.quantity / quantity))
            .sum()
    }

    /// Limit price of an order that crossed its verification threshold, or the better market
    /// price of a gap: a bar's open at or beyond that threshold, or a later point beyond it.
    fn verified_price(&self, order: &Working, mark: f64) -> f64 {
        if !self.settings.require_limit_cross {
            return mark;
        }
        let (side, limit) = match order.kind {
            Kind::Entry(side, OrderType::Limit(limit)) => (side, limit),
            Kind::Exit(Some(limit), _, Some(side)) => (side, limit),
            Kind::RelativeExit(profit, _, side) => (
                if side == OrderSide::Buy {
                    OrderSide::Sell
                } else {
                    OrderSide::Buy
                },
                self.average_price() + sign(side) * profit,
            ),
            _ => return mark,
        };
        let trigger = limit - sign(side) * self.settings.price_increment;
        let tolerance = rounding_tolerance(limit.abs().max(trigger.abs()), 4.0 * f64::EPSILON);
        if self.tick == self.open_tick || sign(side) * (mark - trigger) < -tolerance {
            mark
        } else {
            limit
        }
    }

    /// First point an order reaches on the segment and how an execution there is priced, before
    /// any wait for a later point. Stop-limit triggers are not executions.
    fn reach(&self, order: &Working, start: f64, end: f64) -> Option<(f64, Pricing)> {
        match order.kind {
            Kind::RelativeExit(profit, loss, side) => {
                let quantity = self.position();
                if quantity * sign(side) <= 0.0 {
                    return None;
                }
                let average = self.average_price();
                let exit = Working {
                    id: String::new(),
                    comment: None,
                    alert_message: None,
                    quantity: None,
                    kind: Kind::Exit(
                        Some(average + sign(side) * profit),
                        Some(average - sign(side) * loss),
                        exit_side(quantity),
                    ),
                    deferred: None,
                    delay: 0,
                    triggered: None,
                    active: None,
                    best: None,
                };
                self.reach(&exit, start, end)
            }
            Kind::TrailingExit {
                stop_loss,
                activation,
                offset,
                side,
            } => {
                let quantity = self.position();
                if quantity * sign(side) <= 0.0 {
                    return None;
                }
                let (average, s) = (self.average_price(), sign(side));
                let trail = trailed(order.best, average + s * activation, s, [start])
                    .map(|best| trailing_stop(best, s, offset))
                    .filter(|level| level.is_finite());
                let fixed = stop_loss.map(|loss| average - s * loss);
                // Both are stops on the exit side; the nearer one is reached first.
                let stop = match (trail, fixed) {
                    (Some(a), Some(b)) => {
                        if s * (a - b) > 0.0 {
                            a
                        } else {
                            b
                        }
                    }
                    (a, b) => a.or(b)?,
                };
                let exit = Working {
                    id: String::new(),
                    comment: None,
                    alert_message: None,
                    quantity: None,
                    kind: Kind::Exit(None, Some(stop), exit_side(quantity)),
                    deferred: None,
                    delay: 0,
                    triggered: None,
                    active: None,
                    best: None,
                };
                self.reach(&exit, start, end)
            }
            Kind::Entry(side, order_type) => (match order_type {
                OrderType::Limit(limit) => self.limit_trigger(side, limit, start, end),
                _ => order_type.fill_price(side, start, end),
            })
            .map(|price| {
                (
                    price,
                    if matches!(order_type, OrderType::Market | OrderType::Stop(_)) {
                        Pricing::Slips
                    } else {
                        Pricing::Verified
                    },
                )
            }),
            Kind::Exit(take_profit, stop_loss, side) => {
                let side = side?;
                if take_profit.is_none() && stop_loss.is_none() {
                    Some((start, Pricing::Slips))
                } else {
                    // The stop first, so it wins a tie.
                    [
                        (stop_loss.map(OrderType::Stop), Pricing::Slips),
                        (take_profit.map(OrderType::Limit), Pricing::Verified),
                    ]
                    .into_iter()
                    .filter_map(|(order_type, pricing)| {
                        let price = match order_type? {
                            OrderType::Limit(limit) => self.limit_trigger(side, limit, start, end),
                            order_type => order_type.fill_price(side, start, end),
                        };
                        price.map(|price| (price, pricing))
                    })
                    .min_by(|(a, _), (b, _)| (a - start).abs().total_cmp(&(b - start).abs()))
                }
            }
        }
    }

    /// Trigger price and how the execution is priced. Stop-limit triggers are not executions.
    fn fill_price(&self, order: &Working, start: f64, end: f64) -> Option<(f64, Pricing)> {
        if order.delay > 0 {
            return None;
        }
        let reached = self.reach(order, start, end)?;
        // A limit that first becomes fillable at a point never traded through its threshold.
        let first_fillable = |(price, pricing): (f64, Pricing)| {
            let market = pricing == Pricing::Verified;
            (price, if market { Pricing::Market } else { pricing })
        };
        if order.deferred == Some(self.tick) && reached.0 == start {
            // A newly placed marketable order waits for the next price point, avoiding a
            // strategy repeatedly entering and exiting on the same tick.
            if start == end {
                return None;
            }
            self.reach(order, end, end).map(first_fillable)
        } else if order.active == Some(self.tick) && reached.0 == start {
            Some(first_fillable(reached))
        } else {
            Some(reached)
        }
    }

    /// First point where equity would fall below market-value margin on this linear segment.
    fn margin_call(&self, start: f64, end: f64) -> Option<f64> {
        if self.lots.is_empty() {
            return None;
        }
        let fraction = self.settings.funding(self.lots[0].side);
        if fraction == 0.0 {
            return None;
        }
        let available = |price: f64| self.equity(price) - self.margin_used(price);
        if !self.legacy_margin() {
            return [start, end]
                .into_iter()
                .find(|price| available(*price) < 0.0 && self.liquidation_size(*price) > 0.0);
        }
        let mut from = start;
        // Absolute market value changes slope at zero.
        for to in [
            if start.min(end) < 0.0 && start.max(end) > 0.0 {
                0.0
            } else {
                end
            },
            end,
        ] {
            let a = available(from);
            let b = available(to);
            if a < 0.0 {
                return Some(from);
            }
            if b < 0.0 {
                return Some(from + (to - from) * (a / (a - b)));
            }
            from = to;
        }
        None
    }

    fn legacy_margin(&self) -> bool {
        self.settings.whole_position_margin(self.lots[0].side)
    }

    fn liquidation_size(&self, price: f64) -> f64 {
        let held = self.position().abs();
        if self.legacy_margin() {
            return held;
        }
        let fraction = self.settings.funding(self.lots[0].side);
        let required = self.margin_used(price);
        let deficit = required - self.equity(price);
        let step = self.settings.liquidation_increment;
        if !step.is_finite() || step <= 0.0 {
            return held;
        }
        // A fully funded fractional position sits at zero available funds give or take rounding.
        if held < step && deficit > rounding_tolerance(required, 1e-9) {
            return held;
        }
        let needed = deficit / fraction / self.convert(price.abs());
        let count = needed / step;
        let units = if count.is_finite() {
            count.floor() * step
        } else {
            needed
        };
        (units * 4.0).clamp(0.0, held)
    }

    /// Fills orders and margin calls in price order along a bar segment.
    fn fill_along(&mut self, start: f64, end: f64, time: DateTime<Utc>) {
        self.fill_segment(start, end, time, true);
        self.note_margin(end);
        self.pass_delays();
    }

    /// Move to the next price point of a segment. An order still waiting at the point it leaves,
    /// and reached there, starts working at the new point whatever executes there: a limit it
    /// reaches at that point never traded through its threshold.
    fn next_tick(&mut self, start: f64, end: f64) {
        let waited = self.tick;
        self.tick += 1;
        for index in 0..self.orders.len() {
            let order = &self.orders[index];
            if order.delay == 0
                && order.deferred == Some(waited)
                && self
                    .reach(order, start, end)
                    .is_some_and(|(price, _)| price == start)
            {
                self.orders[index].active = Some(self.tick);
            }
        }
    }

    /// Moves working trailing exits with the favourable extreme of a linear path step.
    fn trail(&mut self, from: f64, to: f64) {
        let position = self.position();
        if position == 0.0 {
            return;
        }
        let average = self.average_price();
        for order in &mut self.orders {
            if let Kind::TrailingExit {
                activation, side, ..
            } = order.kind
                && order.delay == 0
                && position * sign(side) > 0.0
            {
                let s = sign(side);
                order.best = trailed(order.best, average + s * activation, s, [from, to]);
            }
        }
    }

    fn fill_segment(&mut self, mut start: f64, end: f64, time: DateTime<Utc>, advance: bool) {
        self.set_rate(time);
        self.note_margin(start);
        let mut at_end = !advance;
        loop {
            self.reach_equity(start);
            let mut next: Option<(usize, f64, Pricing)> = None;
            for (index, order) in self.orders.iter().enumerate() {
                if let Some((price, pricing)) = self.fill_price(order, start, end)
                    && next.is_none_or(|(_, best, _)| (price - start).abs() < (best - start).abs())
                {
                    next = Some((index, price, pricing));
                }
            }
            // An order at the boundary can avert a deficit; an existing deficit wins a tie.
            if let Some(price) = self.margin_call(start, end)
                && next.is_none_or(|(_, best, _)| {
                    (price - start).abs() < (best - start).abs()
                        || (price == start && self.equity(start) < self.margin_used(start))
                })
            {
                if price != start {
                    self.next_tick(start, end);
                    at_end = price == end;
                }
                self.trail(start, price);
                start = price;
                self.reach_equity(price);
                let held = self.position().abs();
                let quantity = self.liquidation_size(price);
                self.fill(
                    Working {
                        id: "Margin call".into(),
                        comment: None,
                        alert_message: None,
                        quantity: Some(quantity),
                        kind: Kind::Exit(None, None, exit_side(self.position())),
                        deferred: None,
                        delay: 0,
                        triggered: None,
                        active: None,
                        best: None,
                    },
                    price,
                    Pricing::Slips,
                    time,
                );
                if self.position().abs() == held {
                    self.reach_equity(end);
                    return;
                }
                self.margin_calls.push((time, quantity));
                continue;
            }
            let Some((index, price, pricing)) = next else {
                if !at_end {
                    // Equal OHLC prices still denote successive points in the bar.
                    self.next_tick(start, end);
                    self.trail(start, end);
                    start = end;
                    at_end = true;
                    continue;
                }
                // A closing fill can activate a trail without another path step.
                self.trail(start, start);
                return;
            };
            if price != start {
                self.next_tick(start, end);
                at_end = price == end;
            }
            self.trail(start, price);
            start = price;
            self.reach_equity(price);
            if let Kind::Entry(side, OrderType::StopLimit { limit, .. }) = self.orders[index].kind {
                self.orders[index].triggered = Some(self.orders[index].kind);
                self.orders[index].kind = Kind::Entry(side, OrderType::Limit(limit));
                self.orders[index].deferred = None;
                self.orders[index].active = Some(self.tick);
                continue;
            }
            let order = self.orders.remove(index);
            self.fill(order, price, pricing, time);
        }
    }

    /// Execute eligible orders on the closing tick without inventing another tick.
    fn fill_close(&mut self, price: f64, time: DateTime<Utc>) {
        self.fill_segment(price, price, time, false);
    }

    fn fill(&mut self, order: Working, mark: f64, pricing: Pricing, time: DateTime<Utc>) {
        self.note_margin(mark);
        let side = match order.kind {
            Kind::Entry(side, _) => side,
            Kind::RelativeExit(_, _, side) | Kind::TrailingExit { side, .. } => {
                if side == OrderSide::Buy {
                    OrderSide::Sell
                } else {
                    OrderSide::Buy
                }
            }
            Kind::Exit(.., Some(side)) => side,
            Kind::Exit(.., None) => return,
        };
        let price = match pricing {
            Pricing::Slips => self.settings.slipped(mark, side),
            Pricing::Verified => self.verified_price(&order, mark),
            Pricing::Market => mark,
        };
        let held = self.position().abs();
        let texts = self.fills.as_ref().map(|_| {
            (
                order.id.clone(),
                order.comment.clone(),
                order.alert_message.clone(),
            )
        });
        let filled_quantity;
        match order.kind {
            Kind::Entry(..) => {
                let reversing = self.lots.first().is_some_and(|lot| lot.side != side);
                if !reversing && self.lots.len() >= self.settings.pyramiding() {
                    return;
                }
                let quantity = order
                    .quantity
                    .unwrap_or_else(|| match self.settings.order_size {
                        OrderSize::Fixed(value) => value,
                        OrderSize::EquityFraction(value) => self
                            .settings
                            .whole_steps(self.equity(mark) * value / self.convert(price.abs())),
                        OrderSize::Cash(value) => {
                            self.settings.whole_steps(value / self.convert(price.abs()))
                        }
                    });
                let filled = quantity + if reversing { held } else { 0.0 };
                let fee = self.fee(filled, price);
                let after = quantity + if reversing { 0.0 } else { held };
                let equity = self.equity(mark) + self.convert(sign(side) * (mark - price) * filled);
                let funding = self.settings.funding(side);
                let needed = self.convert(after * mark.abs() * funding) + fee;
                if !quantity.is_finite()
                    || quantity <= 0.0
                    || !price.is_finite()
                    || !needed.is_finite()
                    || !equity.is_finite()
                    || (funding != 0.0 && needed > equity)
                {
                    self.rejected += 1;
                    return;
                }
                filled_quantity = filled;
                self.realized -= fee;
                if reversing {
                    self.close(f64::INFINITY, &order.id, price, fee, filled, time);
                }
                self.lots.push(Lot {
                    entry: order.id,
                    side,
                    quantity,
                    entry_quantity: quantity,
                    time,
                    price,
                    fees: fee * (quantity / filled),
                });
            }
            Kind::Exit(..) | Kind::RelativeExit(..) | Kind::TrailingExit { .. } => {
                let quantity = order.quantity.unwrap_or(held).min(held);
                if quantity <= 0.0 {
                    return;
                }
                let fee = self.fee(quantity, price);
                if !price.is_finite() || !fee.is_finite() {
                    return;
                }
                filled_quantity = quantity;
                self.realized -= fee;
                self.close(
                    order.quantity.unwrap_or(f64::INFINITY),
                    &order.id,
                    price,
                    fee,
                    quantity,
                    time,
                );
                if let Kind::RelativeExit(_, _, side) | Kind::TrailingExit { side, .. } = order.kind
                    && self.orders.iter().any(|working| {
                        matches!(working.kind, Kind::Entry(entry_side, _) if entry_side == side)
                    })
                {
                    self.orders.push(Working { best: None, ..order });
                }
            }
        }
        self.note_margin(mark);
        let position = self.position();
        if let Some(fills) = &mut self.fills {
            let (order_id, comment, alert_message) = texts.unwrap_or_default();
            fills.push(StrategyFill {
                sequence: 0,
                time,
                order_id,
                side,
                price,
                price_decimals: self.settings.price_decimals(),
                quantity: filled_quantity,
                position,
                comment,
                alert_message,
            });
        }
        let pending = [OrderSide::Buy, OrderSide::Sell].map(|side| {
            self.orders
                .iter()
                .any(|order| matches!(order.kind, Kind::Entry(entry_side, _) if entry_side == side))
        });
        self.orders.retain_mut(|order| match &mut order.kind {
            Kind::Exit(.., side) => {
                *side = side.or(exit_side(position));
                side.is_none_or(|side| side.reduces(position))
            }
            Kind::Entry(..) => true,
            Kind::RelativeExit(_, _, side) => {
                position * sign(*side) > 0.0 || pending[usize::from(*side == OrderSide::Sell)]
            }
            Kind::TrailingExit { side, .. } => {
                let open = position * sign(*side) > 0.0;
                if !open {
                    order.best = None;
                }
                open || pending[usize::from(*side == OrderSide::Sell)]
            }
        });
        if self.settings.recalculate_after_fills {
            if self.forming && matches!(self.history, Cow::Owned(_)) {
                let candle = self.history.to_mut().last_mut().expect("current candle");
                candle.high = candle.high.max(mark);
                candle.low = candle.low.min(mark);
                candle.close = mark;
                self.prepare_history_update();
            }
            self.decide(price, true);
        }
    }

    /// Close FIFO lots, sharing entry and exit commissions by quantity without charging again.
    fn close(
        &mut self,
        mut quantity: f64,
        exit: &str,
        price: f64,
        fee: f64,
        filled_quantity: f64,
        time: DateTime<Utc>,
    ) {
        let exit_quantity = quantity;
        while quantity > 0.0
            && let Some(lot) = self.lots.first_mut()
        {
            let closed = quantity.min(lot.quantity);
            let entry_fee = if lot.quantity - closed <= rounding_tolerance(lot.entry_quantity, 1e-9)
            {
                lot.fees
            } else {
                lot.fees * (closed / lot.quantity)
            };
            let fees = entry_fee + fee * (closed / filled_quantity);
            // `lot` borrows the lots, so convert through the fields `Self::convert` reads.
            let gross = sign(lot.side) * (price - lot.price) * closed * self.rate;
            if self.rate.is_nan() {
                self.unconverted.set(true);
            }
            let mut trade = StrategyTrade::new(lot.side, closed, lot.time, lot.price);
            trade.exchange_rate = self.rate;
            trade.exit = Some(StrategyExit::new(time, price, gross - fees + 0.0));
            trade.fees = fees;
            trade.label = Some(format!("{} / {exit}", lot.entry));
            self.trades.push(trade);
            self.realized += gross;
            quantity -= closed;
            lot.quantity -= closed;
            lot.fees -= entry_fee;
            if quantity.is_finite() && quantity <= rounding_tolerance(exit_quantity, 1e-9) {
                quantity = 0.0;
            }
            if lot.quantity <= rounding_tolerance(lot.entry_quantity, 1e-9) {
                self.lots.remove(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_fraction_slippage_keeps_a_positive_sell_at_the_subnormal_boundary() {
        let settings = BacktestSettings {
            slippage: Slippage::Fraction(1.0f64.next_down()),
            ..Default::default()
        };
        assert_eq!(
            settings.slipped(f64::MIN_POSITIVE, OrderSide::Sell),
            0.0f64.next_up()
        );
    }

    // Hand calculations: long equity is 100 * price, short equity is 20,000 - 100 * price.
    #[test]
    fn equity_ranges_follow_the_fill_path() {
        fn long(bar: usize, c: &mut StrategyContext<'_>) {
            match bar {
                0 => c.entry("A", OrderSide::Buy, 100.0, OrderType::Market),
                1 => c.exit("X", None, None, None),
                _ => {}
            }
        }
        fn short(bar: usize, c: &mut StrategyContext<'_>) {
            match bar {
                0 => c.entry("A", OrderSide::Sell, 100.0, OrderType::Market),
                1 => c.exit("X", None, None, None),
                _ => {}
            }
        }
        let bar = |time, (o, h, l, c)| Bar::new(time, o, h, l, c, 0.0);
        let level = (100.0, 100.0, 100.0, 100.0);
        let flat = EquityRange::new(10_000.0, 10_000.0, 0.0, 0.0);
        let half = hour(1) + TimeDelta::minutes(30);
        for (name, script, held, lower, range, drawdown, fraction) in [
            (
                "long falls 30% and closes level",
                long as fn(usize, &mut StrategyContext<'_>),
                (100.0, 100.0, 70.0, 100.0),
                vec![],
                EquityRange::new(7000.0, 10_000.0, 3000.0, 3000.0),
                3000.0,
                0.3,
            ),
            (
                "long high before low",
                long,
                (100.0, 120.0, 70.0, 100.0),
                vec![],
                EquityRange::new(7000.0, 12_000.0, 5000.0, 3000.0),
                5000.0,
                5000.0 / 12_000.0,
            ),
            (
                "short low before high",
                short,
                (100.0, 130.0, 80.0, 100.0),
                vec![],
                EquityRange::new(7000.0, 12_000.0, 5000.0, 3000.0),
                5000.0,
                5000.0 / 12_000.0,
            ),
            (
                "finer bars set a long path",
                long,
                (100.0, 120.0, 70.0, 100.0),
                vec![
                    bar(hour(1), (100.0, 100.0, 70.0, 80.0)),
                    bar(half, (80.0, 120.0, 80.0, 100.0)),
                ],
                EquityRange::new(7000.0, 12_000.0, 3000.0, 5000.0),
                3000.0,
                0.3,
            ),
            (
                "finer bars set a short path",
                short,
                (100.0, 130.0, 80.0, 100.0),
                vec![
                    bar(hour(1), (100.0, 130.0, 100.0, 120.0)),
                    bar(half, (120.0, 120.0, 80.0, 100.0)),
                ],
                EquityRange::new(7000.0, 12_000.0, 3000.0, 5000.0),
                3000.0,
                0.3,
            ),
        ] {
            let bars = [bar(hour(0), level), bar(hour(1), held), bar(hour(2), level)];
            let mut engine = Backtest::new("Ranges", "TEST", Timeframe::Hour1, 10_000.0);
            engine.settings.long_funding = Some(0.0);
            engine.settings.short_funding = Some(0.0);
            let report = engine.run(&mut Script(script), &bars, &lower);
            assert_eq!(report.equity_ranges, [flat, flat, range, flat], "{name}");
            let p = report.performance();
            assert_eq!(
                (
                    p.max_drawdown,
                    p.intrabar_max_drawdown,
                    p.intrabar_max_drawdown_fraction
                ),
                (Some(0.0), Some(drawdown), Some(fraction)),
                "{name}"
            );
            let run_up = if lower.is_empty() { 3000.0 } else { 5000.0 };
            assert_eq!(
                (
                    p.max_run_up,
                    p.max_run_up_fraction,
                    p.intrabar_max_run_up,
                    p.intrabar_max_run_up_fraction
                ),
                (Some(0.0), Some(0.0), Some(run_up), Some(run_up / 10_000.0)),
                "{name}"
            );
            assert_eq!(
                p.intrabar_max_drawdown_initial_capital_fraction,
                Some(drawdown / 10_000.0),
                "{name}"
            );
        }
    }

    #[test]
    fn historical_ticks_mask_unseen_prices_refresh_calculations_and_wait_for_the_next_point() {
        #[derive(Default)]
        struct Observe {
            prepared: Option<Bar>,
            decisions: Vec<(Bar, bool)>,
            fills: Vec<Bar>,
        }
        impl Strategy for Observe {
            fn prepare(&mut self, bars: &[Bar]) {
                assert!(
                    bars.is_empty(),
                    "preparation must not expose the completed candle"
                );
                self.decisions.clear();
                self.fills.clear();
            }
            fn prepare_update(&mut self, bars: &[Bar]) {
                self.prepared = bars.last().cloned();
            }
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                if context.is_after_fill() {
                    let candle = context.bars().last().unwrap().clone();
                    assert_eq!(self.prepared.as_ref(), Some(&candle));
                    assert!(context.is_forming_bar());
                    self.fills.push(candle);
                    return;
                }
                let candle = context.bars().last().unwrap().clone();
                assert_eq!(self.prepared.as_ref(), Some(&candle));
                assert_eq!(context.price(), candle.close);
                self.decisions.push((candle, context.is_forming_bar()));
                match self.decisions.len() {
                    1 => context.entry("Open", OrderSide::Buy, 1.0, OrderType::Market),
                    2 => context.exit("Close", None, None, None),
                    _ => {}
                }
            }
        }
        let source = [Bar::new(hour(0), 100.0, 102.0, 97.0, 101.0, 10.0)];
        let lower = [
            Bar::new(hour(0), 100.0, 101.0, 99.0, 100.0, 4.0),
            Bar::new(
                hour(0) + TimeDelta::minutes(30),
                100.0,
                102.0,
                97.0,
                101.0,
                6.0,
            ),
        ];
        let low_first = [Bar::new(hour(0), 100.0, 107.0, 98.0, 101.0, 10.0)];
        let flat = [Bar::new(hour(0), 100.0, 100.0, 100.0, 100.0, 10.0)];
        for (source, finer, expected) in [
            (
                &source[..],
                &[][..],
                vec![
                    (100.0, 100.0, 100.0),
                    (102.0, 100.0, 102.0),
                    (102.0, 97.0, 97.0),
                    (102.0, 97.0, 101.0),
                ],
            ),
            (
                &source[..],
                &lower[..],
                vec![
                    (100.0, 100.0, 100.0),
                    (101.0, 100.0, 101.0),
                    (101.0, 99.0, 99.0),
                    (101.0, 99.0, 100.0),
                    (101.0, 99.0, 100.0),
                    (102.0, 99.0, 102.0),
                    (102.0, 97.0, 97.0),
                    (102.0, 97.0, 101.0),
                ],
            ),
            (
                &low_first[..],
                &[][..],
                vec![
                    (100.0, 100.0, 100.0),
                    (100.0, 98.0, 98.0),
                    (107.0, 98.0, 107.0),
                    (107.0, 98.0, 101.0),
                ],
            ),
            (&flat[..], &[][..], vec![(100.0, 100.0, 100.0); 4]),
        ] {
            let entry = expected[1].2;
            let exit = expected[2].2;
            let mut engine = Backtest::new("Ticks", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.recalculate_on_history = true;
            engine.settings.recalculate_after_fills = true;
            let mut strategy = Observe::default();
            let report = engine.run(&mut strategy, source, finer);
            assert_eq!(strategy.decisions.len(), expected.len());
            assert_eq!(
                strategy.fills,
                [
                    strategy.decisions[1].0.clone(),
                    strategy.decisions[2].0.clone()
                ]
            );
            for (index, ((bar, forming), (high, low, close))) in
                strategy.decisions.iter().zip(expected).enumerate()
            {
                assert_eq!(
                    (bar.open, bar.high, bar.low, bar.close),
                    (100.0, high, low, close)
                );
                let last = index + 1 == strategy.decisions.len();
                assert_eq!(*forming, !last);
                let volume = if last {
                    10.0
                } else if !finer.is_empty() && index >= 3 {
                    4.0
                } else {
                    0.0
                };
                assert_eq!(bar.volume, volume);
            }
            let trade = &report.trades[0];
            assert_eq!(trade.entry_price, entry);
            assert_eq!(trade.exit.as_ref().unwrap().price, exit);
            let mut strategy = Observe::default();
            let mut future = std::pin::pin!(engine.run_async(&mut strategy, source, finer));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            let asynchronous = loop {
                if let std::task::Poll::Ready(report) =
                    std::future::Future::poll(future.as_mut(), &mut context)
                {
                    break report;
                }
            };
            assert_eq!(asynchronous, report);
        }
        struct AtLow;
        impl Strategy for AtLow {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                if context.position() == 0.0 {
                    context.entry("Low", OrderSide::Buy, 1.0, OrderType::Limit(50.0));
                }
            }
        }
        let gapped_source = [Bar::new(hour(0), 100.0, 110.0, 50.0, 60.0, 10.0)];
        let gapped = [
            Bar::new(hour(0), 100.0, 110.0, 50.0, 100.0, 4.0),
            Bar::new(
                hour(0) + TimeDelta::minutes(30),
                60.0,
                60.0,
                60.0,
                60.0,
                6.0,
            ),
        ];
        // The high occurs before entry at the low. One unit then uses 100 at the finer close,
        // before the next finer bar gaps to 60; the chart path alone holds it only from 50 to 60.
        for (finer, peak) in [(&[][..], 60.0), (&gapped[..], 100.0)] {
            let mut engine = Backtest::new("Ticks", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.recalculate_on_history = true;
            let report = engine.run(&mut AtLow, &gapped_source, finer);
            assert_eq!(report.margin.last(), Some(&(hour(0), 60.0)));
            assert_eq!(report.peak_margin.last(), Some(&(hour(0), peak)));
        }

        struct ClosedOnly(usize);
        impl Strategy for ClosedOnly {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                assert!(!context.is_forming_bar());
                self.0 += 1;
            }
        }
        for chart_type in [
            ChartType::Heikin,
            ChartType::Renko,
            ChartType::Kagi,
            ChartType::LineBreak,
            ChartType::PointAndFigure,
            ChartType::Range,
        ] {
            let mut engine = Backtest::new("Transformed", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.chart_type = chart_type;
            engine.settings.recalculate_on_history = true;
            let mut strategy = ClosedOnly(0);
            engine.run(&mut strategy, &source, &[]);
            assert_eq!(strategy.0, 1, "{chart_type}");
        }
    }

    #[test]
    fn smoothed_decisions_keep_original_and_synthetic_execution_prices_separate() {
        struct Hold([f64; 3]);
        impl Strategy for Hold {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                if context.is_after_fill() {
                    return;
                }
                let expected = [104.0, 122.0, 126.25];
                assert_eq!(context.equity(), self.0[context.bars().len() - 1]);
                assert_eq!(
                    context.bars().last().unwrap().close,
                    expected[context.bars().len() - 1]
                );
                match context.bars().len() {
                    1 => context.entry("In", OrderSide::Buy, 1.0, OrderType::Market),
                    2 => context.exit("Out", None, None, None),
                    _ => {}
                }
            }
        }
        let bars = [
            Bar::new(hour(0), 100.0, 112.0, 96.0, 108.0, 1.0),
            Bar::new(hour(1), 120.0, 128.0, 116.0, 124.0, 1.0),
            Bar::new(hour(2), 125.0, 132.0, 120.0, 128.0, 1.0),
        ];
        // Derived opens: (100+108)/2=104, (104+104)/2=104, (104+122)/2=113.
        for (original, on_close, entry, exit, profit, equity) in [
            (false, false, 104.0, 113.0, 9.0, [1000.0, 1018.0, 1009.0]),
            (true, false, 120.0, 125.0, 5.0, [1000.0, 1004.0, 1005.0]),
            (false, true, 104.0, 122.0, 18.0, [1000.0, 1018.0, 1018.0]),
            (true, true, 108.0, 124.0, 16.0, [1000.0, 1016.0, 1016.0]),
        ] {
            let mut engine = Backtest::new("Candles", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.chart_type = ChartType::Heikin;
            engine.settings.original_price_fills = original;
            engine.settings.fill_on_close = on_close;
            let mut strategy = Hold(equity);
            let report = engine.run(&mut strategy, &bars, &[]);
            let trade = &report.trades[0];
            assert_eq!(trade.entry_price, entry);
            assert_eq!(trade.exit.as_ref().unwrap().price, exit);
            assert_eq!(trade.exit.as_ref().unwrap().profit, profit);
            assert_eq!(report.equity.last().unwrap().1, 1000.0 + profit);
            let mut live_bars = bars.to_vec();
            live_bars.push(Bar::new(hour(3), 128.0, 128.0, 128.0, 128.0, 1.0));
            for count in 1..=live_bars.len() {
                engine.update(&mut strategy, &live_bars[..count], &[]);
                assert_eq!(
                    engine.report(),
                    Some(&engine.run(&mut Hold(equity), &live_bars[..count - 1], &[]))
                );
            }
        }
        let mut invalid = bars;
        invalid[1] = Bar::new(hour(1), 105.0, 101.0, 99.0, 100.0, 1.0);
        for original in [false, true] {
            let mut engine = Backtest::new("Invalid source", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.chart_type = ChartType::Heikin;
            engine.settings.original_price_fills = original;
            let report = engine.run(
                &mut Script(|index, context| {
                    if index == 0 {
                        context.entry("In", OrderSide::Buy, 1.0, OrderType::Market);
                    }
                }),
                &invalid,
                &[],
            );
            assert_eq!(report.trades[0].entry_time, hour(2));
            assert_eq!(
                report.trades[0].entry_price,
                if original { 125.0 } else { 102.625 }
            );
            assert!(
                report.equity[2].1.is_nan(),
                "smoothing cannot validate a bad source bar"
            );
        }
    }

    #[test]
    fn short_smaller_than_the_liquidation_step_is_liquidated() {
        fn short(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", OrderSide::Sell, None, OrderType::Market);
            }
        }
        fn long(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", OrderSide::Buy, None, OrderType::Market);
            }
        }
        let run = |script, capital, order_size, prices: &[f64]| {
            let bars: Vec<_> = prices
                .iter()
                .enumerate()
                .map(|(i, &p)| Bar::new(hour(i as i64), p, p, p, p, 0.0))
                .collect();
            // Default settings: full funding, unit step one.
            let mut engine = Backtest::new("Funding", "TEST", Timeframe::Hour1, capital);
            engine.settings.order_size = order_size;
            engine.run(&mut Script(script), &bars, &[])
        };
        // At 48000 equity is 10000 - 0.25 * 8000 = 8000 against 0.25 * 48000 = 12000 required.
        let report = run(
            short,
            10_000.0,
            OrderSize::Fixed(0.25),
            &[40_000.0, 40_000.0, 48_000.0, 120_000.0],
        );
        let exit = report.trades[0]
            .exit
            .as_ref()
            .map(|exit| (exit.time, exit.price, exit.profit));
        assert_eq!(exit, Some((hour(2), 48_000.0, -2000.0)));
        assert_eq!(report.equity.last().map(|(_, value)| *value), Some(8000.0));

        // 1000 / 1234.7 units fully funded: available funds at 1252 are -1.1e-13, not a deficit.
        let report = run(
            long,
            1000.0,
            OrderSize::Fixed(1000.0 / 1234.7),
            &[1234.7, 1234.7, 1252.0],
        );
        assert!(report.trades[0].exit.is_none());

        // One step or more keeps truncation. 100 short from 10: at 10.01 the shortfall is
        // (1001 - 999) / 10.01 = 0.2 units, which truncates to none; at 10.06 it is
        // (1006 - 994) / 10.06 = 1.19 units, which truncates to one, so four close.
        let report = run(
            short,
            1000.0,
            OrderSize::Fixed(100.0),
            &[10.0, 10.0, 10.01, 10.06],
        );
        let exit = report.trades[0].exit.as_ref().unwrap();
        assert_eq!(
            (report.trades[0].quantity, exit.time, exit.price),
            (4.0, hour(3), 10.06)
        );
    }

    #[test]
    fn heikin_decisions_continue_after_a_whitespace_bar() {
        fn buy(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 2 {
                context.entry("A", OrderSide::Buy, 1.0, OrderType::Market);
            }
        }
        let bars = [
            Bar::new(hour(0), 100.0, 112.0, 96.0, 108.0, 1.0),
            Bar::whitespace(hour(1)),
            Bar::new(hour(2), 120.0, 128.0, 116.0, 124.0, 1.0),
            Bar::new(hour(3), 125.0, 132.0, 120.0, 128.0, 1.0),
        ];
        // As the chart draws them, the candle after the gap continues from the first one:
        // open (104 + 104) / 2 = 104, close 122, so the last open is (104 + 122) / 2 = 113
        // and its close (125 + 132 + 120 + 128) / 4 = 126.25. Original prices: 125 to 128.
        for (original, entry, equity) in [(false, 113.0, 1013.25), (true, 125.0, 1003.0)] {
            let mut engine = Backtest::new("Candles", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.chart_type = ChartType::Heikin;
            engine.settings.original_price_fills = original;
            let report = engine.run(&mut Script(buy), &bars, &[]);
            assert_eq!(report.trades.first().map(|t| t.entry_price), Some(entry));
            assert_eq!(report.equity.last().map(|(_, value)| *value), Some(equity));
            // The live path derives its candles the same way; the last bar is still forming.
            let mut live_bars = bars.to_vec();
            live_bars.push(Bar::new(hour(4), 128.0, 128.0, 128.0, 128.0, 1.0));
            let mut strategy = Script(buy);
            for count in 1..=live_bars.len() {
                engine.update(&mut strategy, &live_bars[..count], &[]);
            }
            let live = engine.report().unwrap();
            assert_eq!(live.trades.first().map(|t| t.entry_price), Some(entry));
            assert_eq!(live.equity.last().map(|(_, value)| *value), Some(equity));
        }
    }

    #[test]
    fn refreshing_a_working_order_keeps_it_working_after_its_delay() {
        fn stop_105(_: usize, context: &mut StrategyContext<'_>) {
            context.entry("A", OrderSide::Buy, 1.0, OrderType::Stop(105.0));
        }
        fn renamed_stop_105(bar: usize, context: &mut StrategyContext<'_>) {
            let tag = OrderTag::new("A").with_comment(format!("Requested at bar {bar}"));
            context.entry(tag, OrderSide::Buy, 1.0, OrderType::Stop(105.0));
        }
        fn stop_103(_: usize, context: &mut StrategyContext<'_>) {
            context.entry("A", OrderSide::Buy, 1.0, OrderType::Stop(103.0));
        }
        fn moving_stop(bar: usize, context: &mut StrategyContext<'_>) {
            let stop = 105.0 + bar as f64 / 100.0;
            context.entry("A", OrderSide::Buy, 1.0, OrderType::Stop(stop));
        }
        fn stop_limit(_: usize, context: &mut StrategyContext<'_>) {
            let (stop, limit) = (105.0, 104.0);
            let order = OrderType::StopLimit { stop, limit };
            context.entry("A", OrderSide::Buy, 1.0, order);
        }
        let flat = |at: i64| Bar::new(hour(at), 100.0, 100.0, 100.0, 100.0, 0.0);
        let gap = || {
            vec![
                flat(0),
                flat(1),
                flat(2),
                Bar::new(hour(3), 107.0, 108.0, 106.0, 107.0, 0.0),
            ]
        };
        let mut channel = crate::strategies::StrategyFactory::new()
            .create("Channel Breakout")
            .unwrap();
        channel
            .set_input("length", crate::studies::InputValue::Length(2))
            .unwrap();
        for (strategy, delay, history, bars, expected) in [
            // First requested at the first close, the stop has passed its four points by the
            // second close; the last bar opens through it at 107.
            (
                &mut Script(stop_105) as &mut dyn Strategy,
                4,
                false,
                gap(),
                Some((hour(3), 107.0)),
            ),
            // Other texts at every close keep the order working: as the first row, it fills at
            // the last bar's open.
            (
                &mut Script(renamed_stop_105),
                4,
                false,
                gap(),
                Some((hour(3), 107.0)),
            ),
            // First requested at the first open, the stop has passed its one point long before
            // the second bar rises from 99 through 103.
            (
                &mut Script(stop_103),
                1,
                true,
                vec![flat(0), Bar::new(hour(1), 100.0, 106.0, 99.0, 105.0, 0.0)],
                Some((hour(1), 103.0)),
            ),
            // The built-in breakout requests the same stops at the two-bar high and low, 101
            // and 99, at every close from the second. They pass their four points in the third
            // bar, and the fourth rises from 100.5 to 101 before it falls to 99.
            (
                channel.as_mut(),
                4,
                false,
                (0..4)
                    .map(|at| Bar::new(hour(at), 100.5, 101.0, 99.0, 100.5, 0.0))
                    .collect(),
                Some((hour(3), 101.0)),
            ),
            // A stop that changes at every close restarts its delay: requested at the third
            // close, it spends all four points of the last bar waiting.
            (&mut Script(moving_stop), 4, false, gap(), None),
            // Triggered at 105 in the second bar, which closes above the limit. Requested again,
            // the order stays triggered and fills as the third bar, below the stop, reaches 104.
            (
                &mut Script(stop_limit),
                0,
                false,
                vec![
                    flat(0),
                    Bar::new(hour(1), 100.0, 106.0, 100.0, 104.5, 0.0),
                    Bar::new(hour(2), 104.5, 104.5, 103.0, 104.0, 0.0),
                ],
                Some((hour(2), 104.0)),
            ),
        ] {
            let mut engine = Backtest::new("Delay", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.order_delay = delay;
            engine.settings.recalculate_on_history = history;
            let report = engine.run(strategy, &bars, &[]);
            let observed = report
                .trades
                .first()
                .map(|trade| (trade.entry_time, trade.entry_price));
            assert_eq!(observed, expected);
        }
    }

    /// Places the orders of a script on the bars it names.
    struct Script(fn(usize, &mut StrategyContext<'_>));

    impl Strategy for Script {
        fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
            if context.position() == 0.0 {
                assert!(context.position().is_sign_positive());
            }
            (self.0)(context.bars().len() - 1, context);
        }
    }

    /// A [`Script`] that asks a cooperative run to yield before every bar.
    struct Yielding(Script);

    impl Strategy for Yielding {
        fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
            self.0.on_bar(context);
        }

        fn should_yield(&mut self) -> bool {
            true
        }
    }

    /// A [`Script`] that reports it stopped deciding.
    struct Stopped(Script);

    impl Strategy for Stopped {
        fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
            self.0.on_bar(context);
        }

        fn failure(&self) -> Option<String> {
            Some("Stopped at its limit".into())
        }
    }

    fn hour(hour: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + TimeDelta::hours(hour)
    }

    fn script(bar: usize, context: &mut StrategyContext<'_>) {
        use OrderSide::{Buy, Sell};
        match bar {
            0 => {
                context.entry("Long", Buy, 10.0, OrderType::Market);
                context.exit("Bracket", None, Some(105.0), Some(98.0));
            }
            2 => {
                let stop_limit = OrderType::StopLimit {
                    stop: 102.0,
                    limit: 102.5,
                };
                context.entry("Short", Sell, 5.0, stop_limit);
                context.entry("Long2", Buy, 4.0, OrderType::Limit(97.0));
            }
            3 => context.entry("Long2", Buy, 4.0, OrderType::Limit(100.0)),
            4 => {
                context.entry("Add", Buy, 2.0, OrderType::Market);
                context.exit("Part", Some(5.0), None, None);
            }
            5 => {
                context.exit("Flat", Some(100.0), None, None);
                context.entry("Last", Buy, 1.0, OrderType::Market);
            }
            6 => {
                context.exit("Guard", None, Some(110.0), Some(90.0));
                context.entry("Flip", Sell, 1.0, OrderType::Market);
            }
            7 => context.exit("Cover", None, Some(96.0), Some(103.0)),
            8 => {
                context.entry("Long3", Buy, 1.0, OrderType::Market);
                context.exit("Target", None, Some(104.0), Some(90.0));
            }
            9 => context.exit("Out", None, None, None),
            10 => context.entry("Long4", Buy, 1.0, OrderType::Market),
            11 => {
                context.entry("Reverse", Sell, 1.0, OrderType::Stop(103.0));
                context.exit("Stop", None, Some(108.0), Some(103.0));
            }
            _ => {}
        }
    }

    /// The script with the long's exit placed before the stop and reverse entry on bar 11.
    fn stop_first(bar: usize, context: &mut StrategyContext<'_>) {
        if bar == 11 {
            context.exit("Stop", None, Some(108.0), Some(103.0));
        }
        script(bar, context);
    }

    // Worked by hand from the path rule documented on `Backtest`.
    #[test]
    fn run_fills_along_the_bar_path_and_pairs_trades_first_in_first_out() {
        let bars: Vec<_> = [
            (100.0, 101.0, 99.0, 100.0),
            // Low first: the bracket's stop at 98 and take profit at 105 are not reached.
            (101.0, 103.0, 100.0, 102.0),
            // High first: the take profit at 105 fills before the low reaches the stop.
            (102.0, 106.0, 97.0, 105.0),
            // The short's stop triggers at 102 on the way down, its limit fills at 102.5 on the
            // way up; the replaced buy limit at 97 is not reached.
            (104.0, 105.0, 101.0, 103.0),
            // Gap below the buy limit at 100: fills at the open, closing the short first. The
            // replaced limit at 97 would fill on the way down.
            (98.0, 100.0, 95.0, 99.0),
            // At the open, Add fills, then Part closes Long2's 4 and 1 of Add.
            (99.0, 101.0, 98.0, 100.0),
            // At the open, Flat closes only the remaining 1 of Add, then Last opens.
            (100.0, 101.0, 99.0, 100.5),
            // At the open, Flip closes Last and opens a short. Guard, placed for Last, is
            // cancelled rather than closing the short at once.
            (100.0, 101.0, 99.0, 100.0),
            // Low first: the short's take profit at 96 fills before the high reaches its stop.
            (100.0, 105.0, 96.0, 97.0),
            // Long3 opens; Target, placed while flat, protects it.
            (97.0, 98.0, 96.0, 97.5),
            // Out closes Long3, which cancels Target.
            (98.0, 99.0, 97.0, 98.0),
            // Long4 opens above Target's take profit at 104 and stays open.
            (105.0, 106.0, 104.5, 105.5),
            // Low first: at 103 Reverse closes Long4 and opens a short, which cancels Stop, so
            // neither its stop at 103 nor its take profit at 108 closes the short.
            (105.0, 108.5, 102.0, 102.5),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (open, high, low, close))| Bar::new(hour(i as i64), open, high, low, close, 0.0))
        .collect();
        let mut backtest = Backtest::new("Script", "TEST", Timeframe::Hour1, 10_000.0);
        backtest.settings.pyramiding = usize::MAX;
        let report = backtest.run(&mut Script(script), &bars, &[]);

        let trade = |side,
                     quantity,
                     entry: i64,
                     entry_price,
                     exit: Option<(i64, f64, f64)>,
                     label: &str| {
            let mut trade = StrategyTrade::new(side, quantity, hour(entry), entry_price);
            trade.exit =
                exit.map(|(time, price, profit)| StrategyExit::new(hour(time), price, profit));
            trade.label = Some(label.to_owned());
            trade
        };
        use OrderSide::{Buy, Sell};
        assert_eq!(
            report.trades,
            [
                trade(
                    Buy,
                    10.0,
                    1,
                    101.0,
                    Some((2, 105.0, 40.0)),
                    "Long / Bracket"
                ),
                trade(Sell, 5.0, 3, 102.5, Some((4, 98.0, 22.5)), "Short / Long2"),
                trade(Buy, 4.0, 4, 98.0, Some((5, 99.0, 4.0)), "Long2 / Part"),
                trade(Buy, 1.0, 5, 99.0, Some((5, 99.0, 0.0)), "Add / Part"),
                trade(Buy, 1.0, 5, 99.0, Some((6, 100.0, 1.0)), "Add / Flat"),
                trade(Buy, 1.0, 6, 100.0, Some((7, 100.0, 0.0)), "Last / Flip"),
                trade(Sell, 1.0, 7, 100.0, Some((8, 96.0, 4.0)), "Flip / Cover"),
                trade(Buy, 1.0, 9, 97.0, Some((10, 98.0, 1.0)), "Long3 / Out"),
                trade(
                    Buy,
                    1.0,
                    11,
                    105.0,
                    Some((12, 103.0, -2.0)),
                    "Long4 / Reverse"
                ),
                trade(Sell, 1.0, 12, 103.0, None, "Reverse"),
            ]
        );
        let equity = [
            10_000.0, 10_000.0, 10_010.0, 10_040.0, 10_037.5, 10_066.5, 10_067.5, 10_068.0,
            10_067.5, 10_071.5, 10_072.0, 10_072.5, 10_073.0, 10_071.0,
        ];
        let times = std::iter::once(hour(-1)).chain((0..13).map(hour));
        assert_eq!(report.equity, times.zip(equity).collect::<Vec<_>>());
        assert_eq!(report.equity_curve(), report.equity);
        // Closed profits: 40 + 22.5 + 4 + 0 + 1 + 0 + 4 + 1 - 2 = 70.5.
        let metrics = report.performance();
        assert_eq!(
            (
                metrics.all.closed_trades,
                metrics.all.open_trades,
                metrics.skipped_trades
            ),
            (9, 1, 0)
        );
        assert_eq!(
            (metrics.all.winning_trades, metrics.all.losing_trades),
            (6, 1)
        );
        assert_eq!(
            (
                metrics.all.net_profit,
                metrics.all.gross_profit,
                metrics.all.gross_loss
            ),
            (70.5, 72.5, 2.0)
        );
        assert_eq!(metrics.all.win_rate, Some(6.0 / 9.0));
        assert_eq!(metrics.all.profit_factor, Some(36.25));

        // Without the later bars the run sees and does the same up to its last bar.
        let first = backtest.run(&mut Script(script), &bars[..4], &[]);
        assert_eq!(first.equity, report.equity[..5]);
        assert_eq!(first.trades[0], report.trades[0]);
        assert_eq!(first.trades[1], trade(Sell, 5.0, 3, 102.5, None, "Short"));

        // Placing the long's exit first only changes which of the two closes the long at 103.
        let stop_first = backtest.run(&mut Script(stop_first), &bars, &[]);
        assert_eq!(stop_first.equity, report.equity);
        let mut trades = report.trades.clone();
        trades[8].label = Some("Long4 / Stop".to_owned());
        assert_eq!(stop_first.trades, trades);

        // On close, the first market entry fills at the close of the bar it was placed on.
        let mut on_close = backtest.clone();
        on_close.settings.fill_on_close = true;
        let on_close = on_close.run(&mut Script(script), &bars, &[]);
        assert_eq!(
            on_close.trades[0],
            trade(
                Buy,
                10.0,
                0,
                100.0,
                Some((2, 105.0, 50.0)),
                "Long / Bracket"
            )
        );

        fn decimals(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => {
                    context.entry("A", Buy, 0.1, OrderType::Market);
                    context.entry("B", Buy, 0.2, OrderType::Market);
                }
                1 => context.exit("X", Some(0.3), None, None),
                _ => {}
            }
        }
        fn thirds(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, 0.3, OrderType::Market),
                1 => context.entry("B", Buy, 0.5, OrderType::Market),
                2 => context.exit("X1", Some(0.1), None, None),
                3 => context.exit("X2", Some(0.1), None, None),
                4 => context.exit("X3", Some(0.1), None, None),
                _ => {}
            }
        }
        fn tenths(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, 1.0, OrderType::Market),
                1..=10 => context.exit("X", Some(0.1), None, None),
                11 => assert_eq!(context.position(), 0.0),
                _ => {}
            }
        }
        fn pyramided_scale_out(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => {
                    context.entry("A", Buy, 1.4, OrderType::Market);
                    context.entry("B", Buy, 3.2, OrderType::Market);
                }
                1..=14 => context.exit("X", Some(0.1), None, None),
                15..=78 => context.exit("X", Some(0.05), None, None),
                79 => assert_eq!(context.position(), 0.0),
                _ => {}
            }
        }
        fn decimal_tie(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("L", Buy, 1.0, OrderType::Market);
                context.exit("B", None, Some(1.2), Some(1.1));
            }
        }
        fn invalid_range(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("L", Buy, 1.0, OrderType::Limit(104.0));
            }
        }
        fn short_breakeven(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("S", Sell, 1.0, OrderType::Market),
                1 => context.exit("X", None, None, None),
                _ => {}
            }
        }
        fn low_first_stop(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("L", Buy, 1.0, OrderType::Market),
                1 => context.exit("B", None, Some(104.0), Some(98.0)),
                _ => {}
            }
        }
        fn short_stop(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("S", Sell, 1.0, OrderType::Market),
                1 => context.exit("B", None, Some(97.0), Some(101.0)),
                _ => {}
            }
        }
        fn stop_limit_gap(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry(
                    "G",
                    Buy,
                    1.0,
                    OrderType::StopLimit {
                        stop: 102.0,
                        limit: 103.0,
                    },
                );
            }
        }
        fn replaced_first(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, 1.0, OrderType::Market);
                context.entry("B", Buy, 1.0, OrderType::Market);
                context.exit("X", Some(1.0), None, None);
                context.entry("A", Buy, 2.0, OrderType::Market);
            }
        }
        // Decimal lots close at their entry price: two breakevens, flat equity and no open lot.
        // Thirds realise 3 * 0.1 * (102 - 100) = 0.6, all winners. B keeps 0.5 at 104,
        // so its mark at 102 is -1 and final equity is 9999.6. No fourth closed trade.
        // Decimal tie: high first closes 1 long at 1.2 from 1.15, profit 0.05, one winner.
        // Invalid open and close bars do not fill or value the account. The next valid bar
        // opens the long at 103, with no closed trades or realised profit and equity 10000.
        for (script, prices, expected, equity, closed, open, wins, profit) in [
            (
                decimals as fn(usize, &mut StrategyContext<'_>),
                vec![(100.0, 100.0, 100.0, 100.0); 4],
                vec![
                    trade(Buy, 0.1, 1, 100.0, Some((2, 100.0, 0.0)), "A / X"),
                    trade(Buy, 0.2, 1, 100.0, Some((2, 100.0, 0.0)), "B / X"),
                ],
                vec![10_000.0; 5],
                2,
                0,
                0,
                0.0,
            ),
            (
                thirds,
                [100.0, 100.0, 104.0, 102.0, 102.0, 102.0]
                    .into_iter()
                    .map(|p| (p, p, p, p))
                    .collect(),
                vec![
                    trade(Buy, 0.1, 1, 100.0, Some((3, 102.0, 0.2)), "A / X1"),
                    trade(Buy, 0.1, 1, 100.0, Some((4, 102.0, 0.2)), "A / X2"),
                    trade(Buy, 0.1, 1, 100.0, Some((5, 102.0, 0.2)), "A / X3"),
                    trade(Buy, 0.5, 2, 104.0, None, "B"),
                ],
                vec![
                    10_000.0, 10_000.0, 10_000.0, 10_001.2, 9999.6, 9999.6, 9999.6,
                ],
                3,
                1,
                3,
                0.6,
            ),
            (
                // 1 - 10 * 0.1 = 0: ten breakevens, flat equity and no open lot.
                tenths,
                vec![(100.0, 100.0, 100.0, 100.0); 12],
                (2..=11)
                    .map(|exit| trade(Buy, 0.1, 1, 100.0, Some((exit, 100.0, 0.0)), "A / X"))
                    .collect(),
                vec![10_000.0; 13],
                10,
                0,
                0,
                0.0,
            ),
            (
                // 1.4 - 14 * 0.1 = 0, 3.2 - 64 * 0.05 = 0: 78 breakevens and flat equity.
                pyramided_scale_out,
                vec![(100.0, 100.0, 100.0, 100.0); 80],
                (2..=79)
                    .map(|exit| {
                        let (quantity, label) = if exit <= 15 {
                            (0.1, "A / X")
                        } else {
                            (0.05, "B / X")
                        };
                        trade(Buy, quantity, 1, 100.0, Some((exit, 100.0, 0.0)), label)
                    })
                    .collect(),
                vec![10_000.0; 81],
                78,
                0,
                0,
                0.0,
            ),
            (
                decimal_tie,
                vec![
                    (1.15, 1.16, 1.14, 1.15),
                    (1.15, 1.16, 1.14, 1.15),
                    (1.15, 1.2, 1.1, 1.15),
                ],
                vec![trade(Buy, 1.0, 1, 1.15, Some((2, 1.2, 0.05)), "L / B")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_000.05],
                1,
                0,
                1,
                0.05,
            ),
            (
                invalid_range,
                vec![
                    (100.0, 101.0, 99.0, 100.0),
                    (105.0, 101.0, 99.0, 100.0),
                    (100.0, 101.0, 99.0, 102.0),
                    (103.0, 104.0, 102.0, 103.0),
                ],
                vec![trade(Buy, 1.0, 3, 103.0, None, "L")],
                vec![10_000.0, 10_000.0, f64::NAN, f64::NAN, 10_000.0],
                0,
                1,
                0,
                0.0,
            ),
            // A short closed at entry breaks even: positive zero profit, flat equity.
            (
                short_breakeven,
                vec![(100.0, 100.0, 100.0, 100.0); 3],
                vec![trade(Sell, 1.0, 1, 100.0, Some((2, 100.0, 0.0)), "S / X")],
                vec![10_000.0; 4],
                1,
                0,
                0,
                0.0,
            ),
            // Low first: the long's raised stop wins before its target. Profit = 98 - 90 = 8.
            (
                low_first_stop,
                vec![(90.0, 90.0, 90.0, 90.0); 2]
                    .into_iter()
                    .chain([(100.0, 105.0, 97.0, 100.0)])
                    .collect(),
                vec![trade(Buy, 1.0, 1, 90.0, Some((2, 98.0, 8.0)), "L / B")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_008.0],
                1,
                0,
                1,
                8.0,
            ),
            // High first: the short's lowered stop wins before its target. Profit = 110 - 101 = 9.
            (
                short_stop,
                vec![(110.0, 110.0, 110.0, 110.0); 2]
                    .into_iter()
                    .chain([(100.0, 102.0, 96.0, 100.0)])
                    .collect(),
                vec![trade(Sell, 1.0, 1, 110.0, Some((2, 101.0, 9.0)), "S / B")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_009.0],
                1,
                0,
                1,
                9.0,
            ),
            // Empty and one-bar runs cannot fill next-bar orders.
            (decimals, vec![], vec![], vec![], 0, 0, 0, 0.0),
            (
                decimals,
                vec![(100.0, 100.0, 100.0, 100.0)],
                vec![],
                vec![10_000.0; 2],
                0,
                0,
                0,
                0.0,
            ),
            // A NaN bar keeps the limit pending, just like an invalid range.
            (
                invalid_range,
                vec![
                    (100.0, 101.0, 99.0, 100.0),
                    (100.0, f64::NAN, 99.0, 100.0),
                    (103.0, 104.0, 102.0, 103.0),
                ],
                vec![trade(Buy, 1.0, 2, 103.0, None, "L")],
                vec![10_000.0, 10_000.0, f64::NAN, 10_000.0],
                0,
                1,
                0,
                0.0,
            ),
            // A gap triggers the stop but cannot fill above the limit. The next bar fills
            // at 103 and marks at 104: one open lot, equity +1 and no realised profit.
            (
                stop_limit_gap,
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (105.0, 106.0, 104.0, 105.0),
                    (104.0, 105.0, 102.0, 104.0),
                ],
                vec![trade(Buy, 1.0, 2, 103.0, None, "G")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_001.0],
                0,
                1,
                0,
                0.0,
            ),
            // Replaced A still precedes B and X. X closes 1 of A on the entry bar;
            // the other 1 of A and 1 of B remain, with flat equity and a breakeven close.
            (
                replaced_first,
                vec![(100.0, 100.0, 100.0, 100.0); 2],
                vec![
                    trade(Buy, 1.0, 1, 100.0, Some((1, 100.0, 0.0)), "A / X"),
                    trade(Buy, 1.0, 1, 100.0, None, "A"),
                    trade(Buy, 1.0, 1, 100.0, None, "B"),
                ],
                vec![10_000.0; 3],
                1,
                2,
                0,
                0.0,
            ),
        ] {
            let source: Vec<_> = prices
                .into_iter()
                .enumerate()
                .map(|(i, (open, high, low, close))| {
                    Bar::new(hour(i as i64), open, high, low, close, 0.0)
                })
                .collect();
            let report = backtest.run(&mut Script(script), &source, &[]);
            assert_eq!(report.trades.len(), expected.len());
            for (mut actual, expected) in report.trades.iter().cloned().zip(expected) {
                assert!((actual.quantity - expected.quantity).abs() < 1e-15);
                actual.quantity = expected.quantity;
                if let (Some(actual), Some(expected)) = (&mut actual.exit, &expected.exit) {
                    assert!((actual.profit - expected.profit).abs() < 1e-15);
                    if actual.profit == 0.0 {
                        assert!(actual.profit.is_sign_positive());
                    }
                    actual.profit = expected.profit;
                }
                assert_eq!(actual, expected);
            }
            assert_eq!(report.equity.len(), equity.len());
            let skipped = equity.iter().filter(|value| value.is_nan()).count();
            for ((time, actual), (expected_time, expected)) in report
                .equity
                .iter()
                .zip((-1..source.len() as i64).map(hour).zip(equity))
            {
                assert_eq!(*time, expected_time);
                assert!(*actual == expected || (actual.is_nan() && expected.is_nan()));
            }
            assert_eq!(report.performance().skipped_equity_points, skipped);
            assert_eq!(report.comparison(&source).skipped_bars, skipped);
            let metrics = report.performance();
            assert_eq!(
                (
                    metrics.all.closed_trades,
                    metrics.all.open_trades,
                    metrics.all.winning_trades,
                    metrics.all.losing_trades
                ),
                (closed, open, wins, 0)
            );
            assert!((metrics.all.net_profit - profit).abs() < 1e-15);
            assert_eq!(
                metrics.all.win_rate,
                (closed > 0).then(|| wins as f64 / closed as f64)
            );
            assert_eq!(metrics.all.profit_factor, None);
            #[cfg(feature = "csv")]
            assert!(!report.trades_csv().contains(",-0"));
        }

        fn sized(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, None, OrderType::Market),
                1 => context.exit("X", None, None, None),
                _ => {}
            }
        }
        fn override_size(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, 4.0, OrderType::Market);
            } else if bar == 1 {
                context.exit("X", None, None, None);
            }
        }
        fn repeat(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, None, OrderType::Market),
                1 => context.exit("X", None, None, None),
                2 => context.entry("B", Buy, None, OrderType::Market),
                _ => {}
            }
        }
        fn stack_in_time(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, None, OrderType::Market),
                1 => context.entry("B", Buy, None, OrderType::Market),
                _ => {}
            }
        }
        fn stack(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
                context.entry("B", Buy, None, OrderType::Market);
            } else if bar == 1 {
                context.entry("C", Buy, None, OrderType::Market);
            }
        }
        fn both_ways(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => {
                    context.entry("A", Buy, None, OrderType::Market);
                    context.entry("B", Buy, None, OrderType::Market);
                }
                1 => {
                    context.entry("C", Sell, None, OrderType::Market);
                    context.entry("D", Sell, None, OrderType::Market);
                }
                2 => context.exit("X", None, None, None),
                _ => {}
            }
        }
        fn hold(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
            }
        }
        fn hold_short(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Sell, None, OrderType::Market);
            }
        }
        fn split(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, 1.0, OrderType::Market);
                context.entry("B", Buy, 3.0, OrderType::Market);
            } else if bar == 1 {
                context.exit("X", Some(2.0), None, None);
            }
        }
        fn reverse(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, 2.0, OrderType::Market),
                1 => context.entry("B", Sell, 3.0, OrderType::Market),
                2 => context.exit("X", None, None, None),
                _ => {}
            }
        }
        fn stops(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Stop(105.0));
                context.exit("X", None, None, Some(95.0));
            }
        }
        fn limits(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Limit(100.0));
                context.exit("X", None, Some(110.0), None);
            }
        }
        fn market_then_limit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("M", Buy, 1.0, OrderType::Market);
                context.entry("A", Buy, 2.0, OrderType::Limit(100.0));
            }
        }
        fn limit_and_stop(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, 2.0, OrderType::Limit(100.0));
                context.entry("S", Buy, 1.0, OrderType::Stop(99.75));
            }
        }
        fn two_limits(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("L", Buy, 1.0, OrderType::Limit(100.0));
                context.entry("A", Buy, 2.0, OrderType::Limit(100.0));
            }
        }
        fn short_limits(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Sell, None, OrderType::Limit(100.0));
                context.exit("X", None, Some(90.0), None);
            }
        }
        fn verified_stop_limit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry(
                    "A",
                    Buy,
                    None,
                    OrderType::StopLimit {
                        stop: 105.0,
                        limit: 104.0,
                    },
                );
            }
        }
        fn threshold_stop_limit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry(
                    "A",
                    Buy,
                    None,
                    OrderType::StopLimit {
                        stop: 105.75,
                        limit: 106.0,
                    },
                );
            }
        }
        fn verified_relative_exit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
                context.exit_relative("X", Buy, 10.0, 5.0);
            }
        }
        fn trailing(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
                context.exit_trailing("X", Buy, Some(5.0), 4.0, 3.0);
            }
        }
        fn trailing_short(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Sell, None, OrderType::Market);
                context.exit_trailing("X", Sell, Some(5.0), 4.0, 3.0);
            }
        }
        fn trailing_at_close(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
                context.exit_trailing("X", Buy, None, 0.0, 3.0);
            }
        }
        fn trailing_again(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => {
                    context.entry("A", Buy, None, OrderType::Market);
                    context.exit_trailing("X", Buy, None, 2.0, 1.0);
                }
                1 => {
                    context.exit_trailing("X", Buy, None, 2.0, 0.5);
                    context.entry("B", Buy, None, OrderType::Limit(100.0));
                }
                _ => {}
            }
        }
        fn decimal_buy_limit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Buy, None, OrderType::Limit(1.2));
                context.exit("X", None, Some(1.5), None);
            }
        }
        fn decimal_sell_limit(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Sell, None, OrderType::Limit(1.1));
                context.exit("X", None, Some(0.9), None);
            }
        }
        fn recalculate(bar: usize, context: &mut StrategyContext<'_>) {
            if context.is_after_fill() {
                assert_eq!(
                    context.bars().len(),
                    1,
                    "current bar must not leak future prices"
                );
                if context.position() > 0.0 {
                    assert_eq!(context.price(), 100.0);
                    assert_eq!(context.equity(), 1000.0);
                    context.exit("X", None, Some(context.price() + 5.0), Some(98.0));
                } else {
                    assert_eq!(context.price(), 105.0);
                }
            } else if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
            }
        }
        fn cycle(bar: usize, context: &mut StrategyContext<'_>) {
            if context.is_after_fill() {
                if context.position() > 0.0 {
                    context.exit("X", None, None, None);
                } else {
                    context.entry("A", Buy, None, OrderType::Market);
                }
            } else if bar == 0 {
                context.entry("A", Buy, None, OrderType::Market);
            }
        }
        fn sized_short(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry("A", Sell, None, OrderType::Market);
            } else if bar == 1 {
                context.exit("X", None, None, None);
            }
        }
        fn stop_limits(bar: usize, context: &mut StrategyContext<'_>) {
            if bar == 0 {
                context.entry(
                    "A",
                    Buy,
                    None,
                    OrderType::StopLimit {
                        stop: 105.0,
                        limit: 106.0,
                    },
                );
                context.exit("X", None, Some(110.0), None);
            }
        }
        fn boundary_stop(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, None, OrderType::Market),
                1 => context.exit("X", None, None, Some(100.0)),
                _ => {}
            }
        }
        let terms = BacktestSettings {
            initial_capital: 1000.0,
            currency: Some("USD".into()),
            risk_free_rate: 0.03,
            order_size: OrderSize::Fixed(2.0),
            ..Default::default()
        };
        let flat = |prices: &[f64]| prices.iter().map(|&p| (p, p, p, p)).collect::<Vec<_>>();
        let fee_trade = |side, quantity, entry, entry_price, exit, fees, label| {
            let mut result = trade(side, quantity, entry, entry_price, exit, label);
            result.fees = fees;
            result
        };
        let at_rate = |mut trade: StrategyTrade, rate| {
            trade.exchange_rate = rate;
            trade
        };
        // An exchange rate point: its close applies from its hour.
        let rate = |at: i64, value: f64| Bar::new(hour(at), value, value, value, value, 0.0);
        let converted = BacktestSettings {
            initial_capital: 190.0,
            currency: Some("EUR".into()),
            order_size: OrderSize::Cash(180.0),
            commission: Commission::Fraction(0.01),
            ..terms.clone()
        };
        let converted_prices = vec![
            (100.0, 100.0, 100.0, 100.0),
            (100.0, 105.0, 100.0, 105.0),
            (110.0, 110.0, 110.0, 110.0),
        ];
        // All amounts are in account units. For example, 2 units from 100 to 110 earn 20;
        // a 1% fee costs 2 + 2.2, and two ticks of 0.5 reduce that gross profit to 16.
        // At 2x leverage, 15 long from 100 have equity 15p-500 and margin 7.5p:
        // the call is at p=200/3, equity=500, even if the bar later recovers to 100.
        // At 2x leverage 15 units at 100 use 750. At half funding a deficit of 50 at 60
        // buys 50 / 0.5 / 60 units of funding: truncate to 1, close 4, leave 11 * 70 / 2 = 385.
        type MarginRow = (&'static str, [f64; 4], [f64; 4], &'static [(i64, f64)]);
        let margins: [MarginRow; 7] = [
            (
                "leverage alone closes the whole position at the margin crossing",
                [0.0, 0.0, 750.0, 0.0],
                [0.0, 0.0, 750.0, 750.0],
                &[(2, 15.0)],
            ),
            (
                "funding at that leverage closes four times the shortfall at a price point",
                [0.0, 0.0, 750.0, 385.0],
                [0.0, 0.0, 750.0, 750.0],
                &[(2, 4.0)],
            ),
            (
                "intrabar long margin call",
                [0.0, 0.0, 750.0, 0.0],
                [0.0, 0.0, 750.0, 787.5],
                &[(2, 15.0)],
            ),
            (
                "intrabar short margin call",
                [0.0, 0.0, 500.0, 0.0],
                [0.0, 0.0, 500.0, 2000.0 / 3.0],
                &[(2, 10.0)],
            ),
            (
                "zero long funding disables both entry and liquidation checks",
                [0.0; 4],
                [0.0; 4],
                &[],
            ),
            (
                // Two units at 105 use 2 * 105 * 0.9 = 189 EUR. Before the next bar's exit,
                // its 0.8 rate funds 2 * 110 * 0.8 = 176 EUR.
                "an account currency converts sizing, funding, fees and profit at each fill's rate",
                [0.0, 0.0, 189.0, 0.0],
                [0.0, 0.0, 189.0, 176.0],
                &[],
            ),
            (
                // The rate changes before the gap: 10 * 68 * 0.5 * 0.8 = 272 before the call;
                // six units remain, using 6 * 68 * 0.5 * 0.8 = 163.2 at the close.
                "a converted funding deficit sells the units the rate in force needs",
                [0.0, 0.0, 450.0, 163.2],
                [0.0, 0.0, 450.0, 272.0],
                &[(2, 4.0)],
            ),
        ];
        let mut margin_rows = 0;
        let mut run_properties = Vec::new();
        for (name, script, settings, prices, expected, equity, rejected) in [
            (
                "leverage alone closes the whole position at the margin crossing",
                hold as fn(usize, &mut StrategyContext<'_>),
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 60.0, 70.0),
                ],
                vec![trade(
                    Buy,
                    15.0,
                    1,
                    100.0,
                    Some((2, 200.0 / 3.0, -500.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 500.0],
                0,
            ),
            (
                "funding at that leverage closes four times the shortfall at a price point",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    long_funding: Some(0.5),
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 60.0, 70.0),
                ],
                vec![
                    trade(
                        Buy,
                        4.0,
                        1,
                        100.0,
                        Some((2, 60.0, -160.0)),
                        "A / Margin call",
                    ),
                    trade(Buy, 11.0, 1, 100.0, None, "A"),
                ],
                vec![1000.0, 1000.0, 1000.0, 510.0],
                0,
            ),
            (
                "long funding is independent of short funding",
                hold as fn(usize, &mut StrategyContext<'_>),
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    long_funding: Some(0.5),
                    short_funding: Some(1.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 15.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, 1150.0],
                0,
            ),
            (
                "short funding rejects an unaffordable entry",
                hold_short,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    long_funding: Some(0.5),
                    short_funding: Some(1.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "short funding is independent of long funding",
                hold_short,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    long_funding: Some(1.0),
                    short_funding: Some(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 90.0]),
                vec![trade(Sell, 15.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, 1150.0],
                0,
            ),
            (
                "zero long funding disables both entry and liquidation checks",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(25.0),
                    long_funding: Some(0.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 10.0]),
                vec![trade(Buy, 25.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, -1250.0],
                0,
            ),
            (
                "funding above full exposure restricts size",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(8.0),
                    long_funding: Some(1.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 100.0]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "limit touches do not pass verification on entry or exit",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (101.0, 102.0, 100.0, 101.0),
                    (101.0, 102.0, 99.75, 101.0),
                    (109.0, 110.0, 108.0, 109.0),
                    (109.0, 110.25, 108.0, 109.0),
                ],
                vec![trade(Buy, 2.0, 2, 100.0, Some((4, 110.0, 20.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1002.0, 1018.0, 1020.0],
                0,
            ),
            (
                "long deficit closes four times the truncated funding shortage",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(40.0),
                    long_funding: Some(0.2),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 90.0]),
                vec![
                    trade(
                        Buy,
                        24.0,
                        1,
                        100.0,
                        Some((2, 90.0, -240.0)),
                        "A / Margin call",
                    ),
                    trade(Buy, 16.0, 1, 100.0, None, "A"),
                ],
                vec![1000.0, 1000.0, 1000.0, 600.0],
                0,
            ),
            (
                "short deficit uses its own funding and retains the surviving lot",
                hold_short,
                BacktestSettings {
                    order_size: OrderSize::Fixed(10.0),
                    long_funding: Some(0.2),
                    short_funding: Some(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 140.0]),
                vec![
                    trade(
                        Sell,
                        4.0,
                        1,
                        100.0,
                        Some((2, 140.0, -160.0)),
                        "A / Margin call",
                    ),
                    trade(Sell, 6.0, 1, 100.0, None, "A"),
                ],
                vec![1000.0, 1000.0, 1000.0, 600.0],
                0,
            ),
            (
                "short limits verify above entry and below the profit exit",
                short_limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (99.0, 100.0, 98.0, 99.0),
                    (99.0, 100.25, 98.0, 99.0),
                    (91.0, 92.0, 90.0, 91.0),
                    (91.0, 92.0, 89.75, 91.0),
                ],
                vec![trade(Sell, 2.0, 2, 100.0, Some((4, 90.0, 20.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1002.0, 1018.0, 1020.0],
                0,
            ),
            (
                "verified limits keep the better price of a gap through them",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (95.0, 96.0, 94.0, 95.0),
                    (115.0, 116.0, 114.0, 115.0),
                ],
                vec![trade(Buy, 2.0, 1, 95.0, Some((2, 115.0, 40.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1040.0],
                0,
            ),
            (
                "verified limit gap to the threshold fills at the open",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    // Opens one increment through the buy limit and never trades above 99.75.
                    (99.75, 99.75, 99.5, 99.75),
                    // Opens one increment through the take profit and never trades below 110.25.
                    (110.25, 110.5, 110.25, 110.25),
                ],
                vec![trade(Buy, 2.0, 1, 99.75, Some((2, 110.25, 21.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1021.0],
                0,
            ),
            (
                "verified_limit_reaching_its_threshold_after_open_fills_there: delay",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (99.0, 99.75, 98.0, 98.5)],
                vec![trade(Buy, 2.0, 1, 99.75, None, "A")],
                vec![1000.0, 1000.0, 997.5],
                0,
            ),
            (
                "verified_limit_reaching_its_threshold_after_open_fills_there: equal points",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    ..terms.clone()
                },
                // The path repeats the open at the low, so the delay ends on the same price.
                vec![(100.0, 100.0, 100.0, 100.0), (99.75, 100.5, 99.75, 100.0)],
                vec![trade(Buy, 2.0, 1, 99.75, None, "A")],
                vec![1000.0, 1000.0, 1000.5],
                0,
            ),
            (
                "verified_limit_reaching_its_threshold_after_open_fills_there: triggered stop",
                threshold_stop_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (105.0, 105.75, 104.75, 105.5)],
                vec![trade(Buy, 2.0, 1, 105.75, None, "A")],
                vec![1000.0, 1000.0, 999.5],
                0,
            ),
            (
                "delayed limit crossed after its delay ends fills at the limit",
                limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    ..terms.clone()
                },
                // The delay ends at the open of 101 and the next segment falls through 99.75.
                vec![(100.0, 100.0, 100.0, 100.0), (101.0, 104.0, 99.5, 101.0)],
                vec![trade(Buy, 2.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1002.0],
                0,
            ),
            (
                "verified_limit_reaching_its_threshold_after_open_fills_there: market first",
                market_then_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    pyramiding: 2,
                    ..terms.clone()
                },
                // Both delays end at the open of 99, where the limit is already marketable, and
                // both orders first fill at the high of 99.75, the limit's threshold.
                vec![(100.0, 100.0, 100.0, 100.0), (99.0, 99.75, 98.0, 98.5)],
                vec![
                    trade(Buy, 1.0, 1, 99.75, None, "M"),
                    trade(Buy, 2.0, 1, 99.75, None, "A"),
                ],
                vec![1000.0, 1000.0, 996.25],
                0,
            ),
            (
                "verified_limit_reaching_its_threshold_after_open_fills_there: stop first",
                limit_and_stop,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    pyramiding: 2,
                    ..terms.clone()
                },
                // The limit is marketable when its delay ends at the open of 99 and cannot fill
                // at the high of 100.5; the stop executes at 99.75 on the way up, the limit's
                // first fillable point, which is its threshold.
                vec![(100.0, 100.0, 100.0, 100.0), (99.0, 100.5, 97.0, 98.0)],
                vec![
                    trade(Buy, 1.0, 1, 99.75, None, "S"),
                    trade(Buy, 2.0, 1, 99.75, None, "A"),
                ],
                vec![1000.0, 1000.0, 994.75],
                0,
            ),
            (
                "delayed limits crossed together after their delay ends fill at the limit",
                two_limits,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    order_delay: 1,
                    pyramiding: 2,
                    ..terms.clone()
                },
                // Both delays end at the open of 101, outside the threshold, and both limits
                // trade through 99.75 on the way down, where the first one executes.
                vec![(100.0, 100.0, 100.0, 100.0), (101.0, 104.0, 99.5, 101.0)],
                vec![
                    trade(Buy, 1.0, 1, 100.0, None, "L"),
                    trade(Buy, 2.0, 1, 100.0, None, "A"),
                ],
                vec![1000.0, 1000.0, 1003.0],
                0,
            ),
            (
                "order delay waits for further price points",
                hold,
                BacktestSettings {
                    order_delay: 2,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 110.0, 90.0, 105.0)],
                vec![trade(Buy, 2.0, 1, 90.0, None, "A")],
                vec![1000.0, 1000.0, 1030.0],
                0,
            ),
            (
                "order delay counts historical tick points",
                hold,
                BacktestSettings {
                    order_delay: 2,
                    recalculate_on_history: true,
                    ..terms.clone()
                },
                // Requested at the first open and again at each later decision of that bar, it
                // passes the two extremes and fills at the close.
                vec![(100.0, 102.0, 100.0, 101.0), (100.0, 110.0, 90.0, 105.0)],
                vec![trade(Buy, 2.0, 0, 101.0, None, "A")],
                vec![1000.0, 1000.0, 1008.0],
                0,
            ),
            (
                "order delay holds an order back from its closing tick",
                hold,
                BacktestSettings {
                    fill_on_close: true,
                    order_delay: 1,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 110.0, 90.0, 105.0)],
                vec![trade(Buy, 2.0, 1, 110.0, None, "A")],
                vec![1000.0, 1000.0, 990.0],
                0,
            ),
            (
                "stop limit verifies its limit after triggering",
                verified_stop_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 106.0, 99.0, 105.0),
                    (105.0, 106.0, 104.0, 105.0),
                    (105.0, 106.0, 103.75, 105.0),
                ],
                vec![trade(Buy, 2.0, 3, 104.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, 1000.0, 1002.0],
                0,
            ),
            (
                "no closing delay fills a marketable limit without another tick",
                limits,
                BacktestSettings {
                    fill_on_close: true,
                    ..terms.clone()
                },
                vec![(101.0, 102.0, 99.0, 100.0)],
                vec![trade(Buy, 2.0, 0, 100.0, None, "A")],
                vec![1000.0, 1000.0],
                0,
            ),
            (
                "reversal checks funding for the destination side",
                reverse,
                BacktestSettings {
                    long_funding: Some(0.2),
                    short_funding: Some(4.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0, 100.0]),
                vec![trade(Buy, 2.0, 1, 100.0, Some((3, 100.0, 0.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1020.0, 1000.0],
                1,
            ),
            (
                "pyramiding funds the whole exposure",
                stack,
                BacktestSettings {
                    order_size: OrderSize::Fixed(8.0),
                    pyramiding: 3,
                    long_funding: Some(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![
                    trade(Buy, 8.0, 1, 100.0, None, "A"),
                    trade(Buy, 8.0, 1, 100.0, None, "B"),
                ],
                vec![1000.0, 1000.0, 1000.0, 1160.0],
                1,
            ),
            (
                "zero short funding also disables liquidation",
                hold_short,
                BacktestSettings {
                    order_size: OrderSize::Fixed(25.0),
                    short_funding: Some(0.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 200.0]),
                vec![trade(Sell, 25.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, -1500.0],
                0,
            ),
            (
                "relative profit exits use the same verification threshold",
                verified_relative_exit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.25,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 110.0, 99.0, 109.0),
                    (109.0, 110.25, 108.0, 109.0),
                ],
                vec![trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 20.0)), "A / X")],
                vec![1000.0, 1000.0, 1018.0, 1020.0],
                0,
            ),
            (
                "invalid side funding preserves the shared leverage fallback",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    long_funding: Some(f64::NAN),
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 105.0, 50.0, 100.0),
                ],
                vec![trade(
                    Buy,
                    15.0,
                    1,
                    100.0,
                    Some((2, 200.0 / 3.0, -500.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 500.0],
                0,
            ),
            (
                "decimal buy verification requires the whole price increment",
                decimal_buy_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.1,
                    ..terms.clone()
                },
                vec![
                    (1.2, 1.2, 1.2, 1.2),
                    (1.3, 1.4, 1.11, 1.3),
                    (1.3, 1.4, 1.1, 1.3),
                    (1.4, 1.6, 1.3, 1.4),
                ],
                vec![trade(Buy, 2.0, 2, 1.2, Some((3, 1.5, 0.6)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1000.2, 1000.6],
                0,
            ),
            (
                "decimal sell verification requires the whole price increment",
                decimal_sell_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 0.1,
                    ..terms.clone()
                },
                vec![
                    (1.1, 1.1, 1.1, 1.1),
                    (1.0, 1.19, 0.9, 1.0),
                    (1.0, 1.2, 0.9, 1.0),
                    (0.9, 1.0, 0.8, 0.9),
                ],
                vec![trade(Sell, 2.0, 2, 1.1, Some((3, 0.9, 0.4)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1000.2, 1000.4],
                0,
            ),
            (
                "verification never fills on a touch even below price precision",
                decimal_buy_limit,
                BacktestSettings {
                    require_limit_cross: true,
                    price_increment: 1e-16,
                    ..terms.clone()
                },
                flat(&[1.2, 1.2, 1.2f64.next_down()]),
                vec![trade(Buy, 2.0, 2, 1.2f64.next_down(), None, "A")],
                vec![1000.0; 4],
                0,
            ),
            (
                "liquidation unit scaling does not overflow",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(40.0),
                    long_funding: Some(0.2),
                    liquidation_increment: f64::MIN_POSITIVE,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 90.0]),
                vec![
                    trade(
                        Buy,
                        80.0 / 3.0,
                        1,
                        100.0,
                        Some((2, 90.0, -800.0 / 3.0)),
                        "A / Margin call",
                    ),
                    trade(Buy, 40.0 / 3.0, 1, 100.0, None, "A"),
                ],
                vec![1000.0, 1000.0, 1000.0, 600.0],
                0,
            ),
            (
                "fixed size",
                sized as fn(usize, &mut StrategyContext<'_>),
                terms.clone(),
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 20.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1020.0],
                0,
            ),
            // 1000 / 100.1 = 9.99 units round down to 9 whole units.
            (
                "cash size rounds down to whole units",
                sized,
                BacktestSettings {
                    order_size: OrderSize::Cash(1000.0),
                    ..terms.clone()
                },
                flat(&[100.1, 100.1, 102.1]),
                vec![trade(Buy, 9.0, 1, 100.1, Some((2, 102.1, 18.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1018.0],
                0,
            ),
            (
                "equity size rounds down to whole units",
                sized,
                BacktestSettings {
                    initial_capital: 10_000.0,
                    order_size: OrderSize::EquityFraction(0.1),
                    ..terms.clone()
                },
                flat(&[100.1, 100.1, 102.1]),
                vec![trade(Buy, 9.0, 1, 100.1, Some((2, 102.1, 18.0)), "A / X")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_018.0],
                0,
            ),
            (
                "equity size rounds down to the quantity step",
                sized,
                BacktestSettings {
                    initial_capital: 10_000.0,
                    order_size: OrderSize::EquityFraction(0.1),
                    liquidation_increment: 0.01,
                    ..terms.clone()
                },
                flat(&[100.1, 100.1, 102.1]),
                vec![trade(Buy, 9.99, 1, 100.1, Some((2, 102.1, 19.98)), "A / X")],
                vec![10_000.0, 10_000.0, 10_000.0, 10_019.98],
                0,
            ),
            // 30 / 100 / 0.1 is 2.9999999999999996, three steps up to division noise.
            (
                "cash size on a whole step keeps that step",
                sized,
                BacktestSettings {
                    order_size: OrderSize::Cash(30.0),
                    liquidation_increment: 0.1,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 0.3, 1, 100.0, Some((2, 110.0, 3.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1003.0],
                0,
            ),
            (
                "full equity on a whole step is accepted",
                sized,
                BacktestSettings {
                    initial_capital: 30.0,
                    order_size: OrderSize::EquityFraction(1.0),
                    liquidation_increment: 0.1,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 0.3, 1, 100.0, Some((2, 110.0, 3.0)), "A / X")],
                vec![30.0, 30.0, 30.0, 33.0],
                0,
            ),
            (
                "cash size below one step is rejected",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Cash(50.0),
                    ..terms.clone()
                },
                flat(&[100.1, 100.1, 102.1]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "equity size",
                sized,
                BacktestSettings {
                    order_size: OrderSize::EquityFraction(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 5.0, 1, 100.0, Some((2, 110.0, 50.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1050.0],
                0,
            ),
            (
                "current equity size",
                repeat,
                BacktestSettings {
                    order_size: OrderSize::EquityFraction(0.5),
                    liquidation_increment: 0.1,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 120.0, 100.0, 110.0]),
                vec![
                    trade(Buy, 5.0, 1, 100.0, Some((2, 120.0, 100.0)), "A / X"),
                    trade(Buy, 5.5, 3, 100.0, None, "B"),
                ],
                vec![1000.0, 1000.0, 1000.0, 1100.0, 1100.0, 1155.0],
                0,
            ),
            // At the second fill equity is 1000+5*(120-100)=1100, so half buys 550/120 = 4.58 in
            // steps of 0.01.
            (
                "equity sizing marks existing lots",
                stack_in_time,
                BacktestSettings {
                    order_size: OrderSize::EquityFraction(0.5),
                    pyramiding: 2,
                    leverage: 2.0,
                    liquidation_increment: 0.01,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 120.0]),
                vec![
                    trade(Buy, 5.0, 1, 100.0, None, "A"),
                    trade(Buy, 4.58, 2, 120.0, None, "B"),
                ],
                vec![1000.0, 1000.0, 1000.0, 1100.0],
                0,
            ),
            (
                "cash cannot size at zero",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Cash(200.0),
                    ..terms.clone()
                },
                flat(&[100.0, 0.0, 0.0]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "quantity override",
                override_size,
                terms.clone(),
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 4.0, 1, 100.0, Some((2, 110.0, 40.0)), "A / X")],
                vec![1000.0, 1000.0, 1000.0, 1040.0],
                0,
            ),
            (
                "default pyramiding",
                stack,
                terms.clone(),
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 2.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, 1020.0],
                0,
            ),
            (
                "two entries",
                stack,
                BacktestSettings {
                    pyramiding: 2,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![
                    trade(Buy, 2.0, 1, 100.0, None, "A"),
                    trade(Buy, 2.0, 1, 100.0, None, "B"),
                ],
                vec![1000.0, 1000.0, 1000.0, 1040.0],
                0,
            ),
            // Zero allows one entry per direction, as one does: B and D are not filled, and C
            // reverses A at 110, earning 2 * (110 - 100), before X closes C at 100 for 2 * 10.
            (
                "zero pyramiding allows one entry per direction",
                both_ways,
                BacktestSettings {
                    pyramiding: 0,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0, 100.0]),
                vec![
                    trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 20.0)), "A / C"),
                    trade(Sell, 2.0, 2, 110.0, Some((3, 100.0, 20.0)), "C / X"),
                ],
                vec![1000.0, 1000.0, 1000.0, 1020.0, 1040.0],
                0,
            ),
            (
                "fraction commission",
                sized,
                BacktestSettings {
                    commission: Commission::Fraction(0.01),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![fee_trade(
                    Buy,
                    2.0,
                    1,
                    100.0,
                    Some((2, 110.0, 15.8)),
                    4.2,
                    "A / X",
                )],
                vec![1000.0, 1000.0, 998.0, 1015.8],
                0,
            ),
            (
                "unit commission",
                sized,
                BacktestSettings {
                    commission: Commission::PerUnit(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![fee_trade(
                    Buy,
                    2.0,
                    1,
                    100.0,
                    Some((2, 110.0, 18.0)),
                    2.0,
                    "A / X",
                )],
                vec![1000.0, 1000.0, 999.0, 1018.0],
                0,
            ),
            (
                "order commission",
                sized,
                BacktestSettings {
                    commission: Commission::PerOrder(2.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![fee_trade(
                    Buy,
                    2.0,
                    1,
                    100.0,
                    Some((2, 110.0, 16.0)),
                    4.0,
                    "A / X",
                )],
                vec![1000.0, 1000.0, 998.0, 1016.0],
                0,
            ),
            (
                "fees shared across FIFO lots",
                split,
                BacktestSettings {
                    commission: Commission::PerOrder(4.0),
                    pyramiding: 2,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![
                    fee_trade(Buy, 1.0, 1, 100.0, Some((2, 110.0, 4.0)), 6.0, "A / X"),
                    fee_trade(
                        Buy,
                        1.0,
                        1,
                        100.0,
                        Some((2, 110.0, 20.0 / 3.0)),
                        10.0 / 3.0,
                        "B / X",
                    ),
                    fee_trade(Buy, 2.0, 1, 100.0, None, 8.0 / 3.0, "B"),
                ],
                vec![1000.0, 1000.0, 992.0, 1028.0],
                0,
            ),
            (
                "reversal is one fill",
                reverse,
                BacktestSettings {
                    commission: Commission::PerOrder(4.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0, 100.0]),
                vec![
                    fee_trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 14.4)), 5.6, "A / B"),
                    fee_trade(Sell, 3.0, 2, 110.0, Some((3, 100.0, 23.6)), 6.4, "B / X"),
                ],
                vec![1000.0, 1000.0, 996.0, 1012.0, 1038.0],
                0,
            ),
            (
                "tick slippage",
                sized,
                BacktestSettings {
                    slippage: Slippage::Ticks {
                        ticks: 2,
                        tick_size: 0.5,
                    },
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 2.0, 1, 101.0, Some((2, 109.0, 16.0)), "A / X")],
                vec![1000.0, 1000.0, 998.0, 1016.0],
                0,
            ),
            (
                "fraction slippage",
                sized,
                BacktestSettings {
                    slippage: Slippage::Fraction(0.01),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 2.0, 1, 101.0, Some((2, 108.9, 15.8)), "A / X")],
                vec![1000.0, 1000.0, 998.0, 1015.8],
                0,
            ),
            (
                "stop slippage",
                stops,
                BacktestSettings {
                    slippage: Slippage::Ticks {
                        ticks: 2,
                        tick_size: 0.5,
                    },
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 110.0, 99.0, 108.0),
                    (108.0, 109.0, 90.0, 100.0),
                ],
                vec![trade(Buy, 2.0, 1, 106.0, Some((2, 94.0, -24.0)), "A / X")],
                vec![1000.0, 1000.0, 1004.0, 976.0],
                0,
            ),
            (
                "limits never slip",
                limits,
                BacktestSettings {
                    slippage: Slippage::Fraction(0.1),
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (101.0, 103.0, 99.0, 102.0),
                    (108.0, 111.0, 107.0, 110.0),
                ],
                vec![trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 20.0)), "A / X")],
                vec![1000.0, 1000.0, 1004.0, 1020.0],
                0,
            ),
            (
                "insufficient margin",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(11.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "commission enters buying power",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(10.0),
                    commission: Commission::PerOrder(1.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![],
                vec![1000.0; 4],
                1,
            ),
            (
                "leverage",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![trade(Buy, 15.0, 1, 100.0, None, "A")],
                vec![1000.0, 1000.0, 1000.0, 1150.0],
                0,
            ),
            (
                "stop at the margin boundary averts a call",
                boundary_stop,
                BacktestSettings {
                    order_size: OrderSize::Fixed(20.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (101.0, 102.0, 90.0, 100.0),
                ],
                vec![trade(Buy, 20.0, 1, 100.0, Some((2, 100.0, 0.0)), "A / X")],
                vec![1000.0; 4],
                0,
            ),
            (
                "an existing margin deficit wins a stop tie",
                boundary_stop,
                BacktestSettings {
                    order_size: OrderSize::Fixed(20.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 90.0]),
                vec![trade(
                    Buy,
                    20.0,
                    1,
                    100.0,
                    Some((2, 90.0, -200.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 800.0],
                0,
            ),
            (
                "intrabar long margin call",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 105.0, 50.0, 100.0),
                ],
                vec![trade(
                    Buy,
                    15.0,
                    1,
                    100.0,
                    Some((2, 200.0 / 3.0, -500.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 500.0],
                0,
            ),
            (
                "intrabar short margin call",
                hold_short,
                BacktestSettings {
                    order_size: OrderSize::Fixed(10.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 150.0, 95.0, 100.0),
                ],
                vec![trade(
                    Sell,
                    10.0,
                    1,
                    100.0,
                    Some((2, 400.0 / 3.0, -1000.0 / 3.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 2000.0 / 3.0],
                0,
            ),
            (
                "gap margin call",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(15.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 50.0]),
                vec![trade(
                    Buy,
                    15.0,
                    1,
                    100.0,
                    Some((2, 50.0, -750.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 250.0],
                0,
            ),
            // Rescaling prices by 1e-200 and units by 1e200 preserves every cash amount.
            (
                "margin crossings do not multiply tiny prices",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(5e200),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (1e-198, 1e-198, 1e-198, 1e-198),
                    (1e-198, 1e-198, 1e-198, 1e-198),
                    (1e-198, 1.05e-198, -1e-198, 1e-198),
                ],
                vec![trade(
                    Buy,
                    5e200,
                    1,
                    1e-198,
                    Some((2, -200.0 / 3.0 * 1e-200, -2500.0 / 3.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 500.0 / 3.0],
                0,
            ),
            (
                "negative price margin call",
                hold,
                BacktestSettings {
                    order_size: OrderSize::Fixed(5.0),
                    leverage: 2.0,
                    ..terms.clone()
                },
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 105.0, -100.0, 100.0),
                ],
                vec![trade(
                    Buy,
                    5.0,
                    1,
                    100.0,
                    Some((2, -200.0 / 3.0, -2500.0 / 3.0)),
                    "A / Margin call",
                )],
                vec![1000.0, 1000.0, 1000.0, 500.0 / 3.0],
                0,
            ),
            (
                "short slippage",
                sized_short,
                BacktestSettings {
                    slippage: Slippage::Ticks {
                        ticks: 2,
                        tick_size: 0.5,
                    },
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 90.0]),
                vec![trade(Sell, 2.0, 1, 99.0, Some((2, 91.0, 16.0)), "A / X")],
                vec![1000.0, 1000.0, 998.0, 1016.0],
                0,
            ),
            (
                "stop-limit never slips",
                stop_limits,
                BacktestSettings {
                    slippage: Slippage::Fraction(0.1),
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 110.0, 99.0, 108.0)],
                vec![trade(Buy, 2.0, 1, 105.0, Some((1, 110.0, 10.0)), "A / X")],
                vec![1000.0, 1000.0, 1010.0],
                0,
            ),
            (
                "tiny quantity retains order fees",
                sized,
                BacktestSettings {
                    order_size: OrderSize::Fixed(1e-300),
                    commission: Commission::PerOrder(1.0),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 110.0]),
                vec![fee_trade(
                    Buy,
                    1e-300,
                    1,
                    100.0,
                    Some((2, 110.0, -2.0)),
                    2.0,
                    "A / X",
                )],
                vec![1000.0, 1000.0, 999.0, 998.0],
                0,
            ),
            (
                "recalculation waits for the next point",
                cycle,
                BacktestSettings {
                    recalculate_after_fills: true,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 101.0, 98.0, 100.0)],
                vec![
                    trade(Buy, 2.0, 1, 100.0, Some((1, 101.0, 2.0)), "A / X"),
                    trade(Buy, 2.0, 1, 98.0, Some((1, 100.0, 4.0)), "A / X"),
                ],
                vec![1000.0, 1000.0, 1006.0],
                0,
            ),
            (
                "flat bars retain successive fill points",
                cycle,
                BacktestSettings {
                    recalculate_after_fills: true,
                    ..terms.clone()
                },
                flat(&[100.0, 100.0]),
                vec![
                    trade(Buy, 2.0, 1, 100.0, Some((1, 100.0, 0.0)), "A / X"),
                    trade(Buy, 2.0, 1, 100.0, Some((1, 100.0, 0.0)), "A / X"),
                ],
                vec![1000.0; 3],
                0,
            ),
            (
                "recalculate after fills",
                recalculate,
                BacktestSettings {
                    recalculate_after_fills: true,
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 110.0, 99.0, 108.0)],
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 105.0, 10.0)), "A / X")],
                vec![1000.0, 1000.0, 1010.0],
                0,
            ),
            (
                // The closing fill at 100 activates a zero-distance trail at 97. The next
                // open gaps through it at 96: two units close for a loss of 8.
                "a closing fill activates its trailing exit before the next opening gap",
                trailing_at_close,
                BacktestSettings {
                    fill_on_close: true,
                    ..terms.clone()
                },
                flat(&[100.0, 96.0]),
                vec![trade(Buy, 2.0, 0, 100.0, Some((1, 96.0, -8.0)), "A / X")],
                vec![1000.0, 1000.0, 992.0],
                0,
            ),
            (
                // Activation 104 is not reached on bar 1. Bar 2 reaches 107, then falls to
                // the trailing stop 107 - 3 = 104: two units gain 8.
                "a trailing exit starts at its activation distance and trails inside the bar",
                trailing,
                terms.clone(),
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 103.0, 99.0, 99.5),
                    (99.5, 107.0, 99.0, 103.0),
                ],
                vec![trade(Buy, 2.0, 1, 100.0, Some((2, 104.0, 8.0)), "A / X")],
                vec![1000.0, 1000.0, 999.0, 1008.0],
                0,
            ),
            (
                // Short at 99.5 after slippage, fixed stop at 104.5, slipped buy at 105.
                "a short trailing exit's fixed stop is measured from the slipped fill and slips",
                trailing_short,
                BacktestSettings {
                    slippage: Slippage::Ticks {
                        ticks: 2,
                        tick_size: 0.25,
                    },
                    ..terms.clone()
                },
                vec![(100.0, 100.0, 100.0, 100.0), (100.0, 106.0, 99.0, 101.0)],
                vec![trade(Sell, 2.0, 1, 99.5, Some((1, 105.0, -11.0)), "A / X")],
                vec![1000.0, 1000.0, 989.0],
                0,
            ),
            (
                // Best 110 survives the new offset: A closes at 109.5. B's queued limit
                // fills at 100, below its fresh activation 102, and stays open.
                "a trailing exit keeps its best price when requested again and forgets it on close",
                trailing_again,
                terms.clone(),
                vec![
                    (100.0, 100.0, 100.0, 100.0),
                    (100.0, 110.0, 100.0, 109.75),
                    (109.75, 109.75, 99.0, 100.0),
                ],
                vec![
                    trade(Buy, 2.0, 1, 100.0, Some((2, 109.5, 19.0)), "A / X"),
                    trade(Buy, 2.0, 2, 100.0, None, "B"),
                ],
                vec![1000.0, 1000.0, 1019.5, 1019.0],
                0,
            ),
            (
                // 180 EUR buys 180 / (100 * 0.9) = 2 units. The entry fee is 2 * 100 * 1% * 0.9
                // = 1.8 and needs 2 * 100 * 0.9 + 1.8 = 181.8 of 190. At 105 equity is 188.2 +
                // 10 * 0.9 = 197.2 against a margin of 189. The exit at 110 converts at 0.8: fee
                // 1.76, profit 20 * 0.8 - 3.56 = 12.44, equity 202.44.
                "an account currency converts sizing, funding, fees and profit at each fill's rate",
                sized,
                converted.clone(),
                converted_prices.clone(),
                vec![at_rate(
                    fee_trade(Buy, 2.0, 1, 100.0, Some((2, 110.0, 12.44)), 3.56, "A / X"),
                    0.8,
                )],
                vec![190.0, 190.0, 197.2, 202.44],
                0,
            ),
            (
                // At 68 and 0.8, equity 500 - 32 * 10 * 0.8 = 244 funds half of
                // 10 * 68 * 0.8 = 544: a deficit of 28, or 28 / 0.5 / 54.4 = 1.03 units,
                // truncated to 1 and quadrupled to 4. They lose 32 * 4 * 0.8 = 102.4.
                "a converted funding deficit sells the units the rate in force needs",
                hold,
                BacktestSettings {
                    initial_capital: 500.0,
                    currency: Some("EUR".into()),
                    order_size: OrderSize::Fixed(10.0),
                    long_funding: Some(0.5),
                    ..terms.clone()
                },
                flat(&[100.0, 100.0, 68.0]),
                vec![
                    at_rate(
                        trade(
                            Buy,
                            4.0,
                            1,
                            100.0,
                            Some((2, 68.0, -102.4)),
                            "A / Margin call",
                        ),
                        0.8,
                    ),
                    at_rate(trade(Buy, 6.0, 1, 100.0, None, "A"), 0.8),
                ],
                vec![500.0, 500.0, 500.0, 244.0],
                0,
            ),
        ] {
            let source: Vec<_> = prices
                .into_iter()
                .enumerate()
                .map(|(i, (o, h, l, c))| Bar::new(hour(i as i64), o, h, l, c, 0.0))
                .collect();
            let mut engine =
                Backtest::new("Terms", "TEST", Timeframe::Hour1, settings.initial_capital);
            assert_eq!(
                engine.settings.risk_free_rate, 0.02,
                "the default a host can override"
            );
            engine.settings = settings;
            engine.instrument_currency = Some("USD".into());
            engine.exchange_rates = vec![rate(0, 0.9), rate(2, 0.8)];
            let report = engine.run(&mut Script(script), &source, &[]);
            run_properties.push((name, report.properties.clone()));
            let mut asynchronous_strategy = Script(script);
            let mut future =
                std::pin::pin!(engine.run_async(&mut asynchronous_strategy, &source, &[]));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            let mut batches = 0;
            let asynchronous = loop {
                match std::future::Future::poll(future.as_mut(), &mut context) {
                    std::task::Poll::Ready(report) => break report,
                    std::task::Poll::Pending => batches += 1,
                }
            };
            assert!(batches > 0, "asynchronous fills must yield");
            assert_eq!(
                serde_json::to_value(&asynchronous).unwrap(),
                serde_json::to_value(&report).unwrap()
            );
            // A strategy that asks before every bar hands control back once a bar, with the same
            // fills.
            let mut yielding = Yielding(Script(script));
            let mut future = std::pin::pin!(engine.run_async(&mut yielding, &source, &[]));
            let mut batches = 0;
            let yielded = loop {
                match std::future::Future::poll(future.as_mut(), &mut context) {
                    std::task::Poll::Ready(report) => break report,
                    std::task::Poll::Pending => batches += 1,
                }
            };
            assert_eq!(batches, source.len(), "{name}");
            assert_eq!(
                serde_json::to_value(&yielded).unwrap(),
                serde_json::to_value(&report).unwrap()
            );
            // A strategy that stopped withholds the report of a run and of a live run, and its
            // orders never fill.
            let mut live = engine.clone();
            let fills = live.update(&mut Stopped(Script(script)), &source, &[]);
            assert!(fills.is_empty(), "{name}: {fills:?}");
            let ran = engine.run(&mut Stopped(Script(script)), &source, &[]);
            for withheld in [&ran, live.report().unwrap()] {
                assert_eq!(
                    withheld.unavailable.as_deref(),
                    Some("Stopped at its limit"),
                    "{name}"
                );
                assert!(
                    withheld.trades.is_empty() && withheld.equity.is_empty(),
                    "{name}"
                );
            }

            assert_eq!(report.currency, engine.settings.currency, "{name}");
            assert_eq!(report.risk_free_rate, 0.03, "{name}");
            assert!(
                report
                    .properties
                    .contains(&("Rejected orders".into(), rejected.to_string())),
                "{name}"
            );
            assert_eq!(report.trades.len(), expected.len(), "{name}");
            for (mut actual, expected) in report.trades.iter().cloned().zip(expected) {
                assert!(
                    (actual.quantity - expected.quantity).abs() < 1e-10,
                    "{name}"
                );
                assert!((actual.fees - expected.fees).abs() < 1e-10, "{name}");
                actual.quantity = expected.quantity;
                actual.fees = expected.fees;
                if let (Some(a), Some(e)) = (&mut actual.exit, &expected.exit) {
                    assert!((a.price - e.price).abs() < 1e-10, "{name}");
                    assert!((a.profit - e.profit).abs() < 1e-10, "{name}");
                    a.price = e.price;
                    a.profit = e.profit;
                }
                assert_eq!(actual, expected, "{name}");
            }
            assert_eq!(report.equity.len(), equity.len(), "{name}");
            for ((time, actual), (expected_time, expected)) in report
                .equity
                .iter()
                .zip((-1..source.len() as i64).map(hour).zip(equity))
            {
                assert_eq!(*time, expected_time, "{name}");
                assert!(
                    (actual - expected).abs() < 1e-10,
                    "{name}: {actual} != {expected}"
                );
            }
            let times =
                |curve: &[(DateTime<Utc>, f64)]| curve.iter().map(|p| p.0).collect::<Vec<_>>();
            assert_eq!(times(&report.margin), times(&report.equity), "{name}");
            assert_eq!(times(&report.peak_margin), times(&report.equity), "{name}");
            if let Some((_, margin, peak, calls)) = margins.iter().find(|row| row.0 == name) {
                margin_rows += 1;
                for (curve, expected) in [(&report.margin, margin), (&report.peak_margin, peak)] {
                    assert_eq!(curve.len(), expected.len(), "{name}");
                    for (&(_, actual), expected) in curve.iter().zip(expected) {
                        assert!(
                            (actual - expected).abs() < 1e-9,
                            "{name}: {actual} != {expected}"
                        );
                    }
                }
                assert_eq!(report.margin_calls.len(), calls.len(), "{name}");
                for (&(time, actual), &(bar, expected)) in report.margin_calls.iter().zip(*calls) {
                    assert_eq!(time, hour(bar), "{name}");
                    assert!((actual - expected).abs() < 1e-10, "{name}");
                }
                let p = report.performance();
                let largest = peak.iter().copied().fold(0.0, f64::max);
                assert!((p.largest_margin.unwrap() - largest).abs() < 1e-9, "{name}");
                assert_eq!(p.margin_calls, Some(calls.len()), "{name}");
                assert_eq!(
                    p.liquidated_quantity,
                    Some(calls.iter().map(|c| c.1).sum()),
                    "{name}"
                );
                assert_eq!(
                    p.largest_liquidation,
                    calls.iter().map(|c| c.1).reduce(f64::max),
                    "{name}"
                );
            }
            let p = report.performance();
            assert_eq!(
                p.intrabar_max_drawdown.is_some(),
                p.max_drawdown.is_some(),
                "{name}"
            );
            assert!(p.intrabar_max_drawdown >= p.max_drawdown, "{name}");
        }

        assert_eq!(margin_rows, margins.len());
        // A run that needs a rate where none applies says so instead of reporting figures. A
        // flat account needs none; rates apply in time order, the last of one time winning.
        let source: Vec<_> = converted_prices
            .into_iter()
            .enumerate()
            .map(|(i, (o, h, l, c))| Bar::new(hour(i as i64), o, h, l, c, 0.0))
            .collect();
        for (rates, available) in [
            (vec![], false),
            (vec![rate(2, 0.8)], false),
            (vec![rate(0, 0.9), rate(1, 0.0)], false),
            (vec![rate(1, 0.9), rate(2, 0.8)], true),
            (vec![rate(2, 0.8), rate(0, 0.9)], true),
            (vec![rate(0, 0.0), rate(0, 0.9), rate(2, 0.8)], true),
        ] {
            let mut engine = Backtest::new("Terms", "TEST", Timeframe::Hour1, 190.0);
            engine.settings = converted.clone();
            engine.instrument_currency = Some("USD".into());
            engine.exchange_rates = rates.clone();
            let report = engine.run(&mut Script(sized), &source, &[]);
            assert_eq!(report.currency.as_deref(), Some("EUR"), "{rates:?}");
            if available {
                assert_eq!(report.unavailable, None, "{rates:?}");
                let last = report.equity.last().unwrap().1;
                assert!((last - 202.44).abs() < 1e-10, "{rates:?}: {last}");
            } else {
                assert_eq!(
                    report.unavailable.as_deref(),
                    Some("Exchange rates from USD to EUR are unavailable"),
                    "{rates:?}"
                );
                assert!(
                    report.trades.is_empty()
                        && report.equity.is_empty()
                        && report.margin.is_empty()
                        && report.peak_margin.is_empty()
                        && report.margin_calls.is_empty()
                        && report.equity_ranges.is_empty(),
                    "{rates:?}"
                );
            }
        }

        // Intrabar equity converts at every observed price of a held position, so a rate unusable
        // at one finer bar withholds the run even on a side funded at zero, which uses no margin.
        let quarter = |part: i64| hour(2) + TimeDelta::minutes(15 * part);
        let point = |time, value: f64| Bar::new(time, value, value, value, value, 0.0);
        let held: Vec<_> = (0..3).map(|bar| point(hour(bar), 100.0)).collect();
        let finer: Vec<_> = (0..4).map(|part| point(quarter(part), 100.0)).collect();
        let mut engine = Backtest::new("Terms", "TEST", Timeframe::Hour1, 1000.0);
        engine.settings = BacktestSettings {
            currency: Some("EUR".into()),
            long_funding: Some(0.0),
            ..terms.clone()
        };
        engine.instrument_currency = Some("USD".into());
        engine.exchange_rates = vec![rate(0, 0.9), point(quarter(1), 0.0), point(quarter(2), 0.8)];
        let report = engine.run(&mut Script(hold), &held, &finer);
        assert_eq!(
            report.unavailable.as_deref(),
            Some("Exchange rates from USD to EUR are unavailable")
        );
        assert!(report.equity_ranges.is_empty() && report.margin.is_empty());

        let [whole, partial] = [
            "leverage alone closes the whole position at the margin crossing",
            "funding at that leverage closes four times the shortfall at a price point",
        ]
        .map(|run| {
            run_properties
                .iter()
                .find(|(name, _)| *name == run)
                .unwrap()
                .1
                .clone()
        });
        assert_ne!(
            whole, partial,
            "runs that liquidate differently list different properties"
        );
        assert!(whole.contains(&(
            "Long margin calls".into(),
            "Whole position at the margin crossing".into()
        )));
        assert!(partial.contains(&(
            "Long margin calls".into(),
            "Four times the shortfall at price points".into()
        )));

        struct History {
            prepared: usize,
            averages: Vec<f64>,
            decisions: Vec<usize>,
            entry_bar: usize,
        }
        impl Strategy for History {
            fn inputs(&self) -> Vec<(String, String)> {
                vec![("Length".into(), "2".into())]
            }
            fn prepare(&mut self, bars: &[Bar]) {
                self.prepared = bars.len();
                self.averages = bars
                    .windows(2)
                    .map(|pair| (pair[0].close + pair[1].close) / 2.0)
                    .collect();
            }
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                let index = context.bars().len() - 1;
                self.decisions.push(index);
                if index <= self.entry_bar {
                    if index == 1 {
                        assert_eq!(self.averages[0], 104.0, "warm-up bar feeds the study");
                    }
                    context.entry("A", Buy, 2.0, OrderType::Market);
                    context.exit("X", None, Some(110.0), Some(95.0));
                }
            }
        }
        let source = vec![
            Bar::new(hour(0), 100.0, 100.0, 100.0, 100.0, 0.0),
            Bar::new(hour(1), 100.0, 111.0, 94.0, 108.0, 0.0),
            Bar::new(hour(2), 108.0, 108.0, 108.0, 108.0, 0.0),
        ];
        let first = Bar::new(hour(1), 100.0, 111.0, 99.0, 110.0, 0.0);
        let second = Bar::new(
            hour(1) + TimeDelta::minutes(30),
            110.0,
            110.0,
            94.0,
            108.0,
            0.0,
        );
        let mut later_target = trade(Buy, 2.0, 1, 100.0, Some((1, 110.0, 20.0)), "A / X");
        later_target.exit.as_mut().unwrap().time += TimeDelta::minutes(30);
        // Chart path: 100 -> 94 -> 111 -> 108 stops at 95, losing 2*(100-95)=10.
        // Finer path: 100 -> 99 -> 111 reaches the 110 target first, earning 2*10=20.
        // A start at 01:00 warms on 00:00, decides at 01:00, and buys at 02:00 for 108.
        // An end at 02:00 excludes bar 2, closing at 03:00, so that entry never fills.
        for (name, lower, start, end, entry_bar, expected, times, decisions) in [
            (
                "chart path",
                vec![],
                None,
                None,
                0,
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 95.0, -10.0)), "A / X")],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "finer path",
                vec![first.clone(), second.clone()],
                None,
                None,
                0,
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 110.0, 20.0)), "A / X")],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "only fills use finer timestamps",
                vec![
                    Bar::new(hour(1), 100.0, 101.0, 99.0, 100.0, 0.0),
                    Bar::new(
                        hour(1) + TimeDelta::minutes(30),
                        100.0,
                        111.0,
                        99.0,
                        108.0,
                        0.0,
                    ),
                ],
                None,
                None,
                0,
                vec![later_target],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "finer bars are ordered",
                vec![second.clone(), first.clone()],
                None,
                None,
                0,
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 110.0, 20.0)), "A / X")],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "uncovered bar falls back",
                vec![Bar::new(hour(2), 108.0, 108.0, 108.0, 108.0, 0.0)],
                None,
                None,
                0,
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 95.0, -10.0)), "A / X")],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "invalid finer bar falls back",
                vec![Bar::new(hour(1), 100.0, f64::NAN, 99.0, 100.0, 0.0)],
                None,
                None,
                0,
                vec![trade(Buy, 2.0, 1, 100.0, Some((1, 95.0, -10.0)), "A / X")],
                vec![hour(-1), hour(0), hour(1), hour(2)],
                vec![0, 1, 2],
            ),
            (
                "start warms studies",
                vec![],
                Some(hour(1)),
                None,
                1,
                vec![trade(Buy, 2.0, 2, 108.0, None, "A")],
                vec![hour(1), hour(2), hour(3)],
                vec![0, 1, 2],
            ),
            (
                "start between chart bars",
                vec![first.clone(), second.clone()],
                Some(hour(0) + TimeDelta::minutes(30)),
                None,
                1,
                vec![trade(Buy, 2.0, 2, 108.0, None, "A")],
                vec![hour(0) + TimeDelta::minutes(30), hour(2), hour(3)],
                vec![0, 1, 2],
            ),
            (
                "start after history",
                vec![first, second],
                Some(hour(3)),
                None,
                3,
                vec![],
                vec![],
                vec![0, 1, 2],
            ),
            (
                "end keeps later bars out of the run",
                vec![],
                Some(hour(1)),
                Some(hour(2)),
                1,
                vec![],
                vec![hour(1), hour(2)],
                vec![0, 1],
            ),
        ] {
            let mut strategy = History {
                prepared: 0,
                averages: vec![],
                decisions: vec![],
                entry_bar,
            };
            let mut engine = Backtest::new("History", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.start_time = start;
            engine.settings.end_time = end;
            let report = engine.run(&mut strategy, &source, &lower);
            assert_eq!(strategy.prepared, decisions.len(), "{name}");
            assert_eq!(strategy.decisions, decisions, "{name}");
            strategy.decisions.clear();
            let mut future = std::pin::pin!(engine.run_async(&mut strategy, &source, &lower));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(std::future::Future::poll(future.as_mut(), &mut context).is_pending());
            let std::task::Poll::Ready(asynchronous) =
                std::future::Future::poll(future.as_mut(), &mut context)
            else {
                panic!("{name}: these chart and finer bars fit in one execution batch");
            };
            assert_eq!(asynchronous, report, "{name}");
            assert_eq!(report.trades, expected, "{name}");
            assert_eq!(
                report
                    .equity
                    .iter()
                    .map(|(time, _)| *time)
                    .collect::<Vec<_>>(),
                times,
                "{name}"
            );
            let expected_last = expected
                .first()
                .and_then(|trade| trade.exit.as_ref())
                .map_or(1000.0, |exit| 1000.0 + exit.profit);
            if let Some((_, last)) = report.equity.last() {
                assert_eq!(*last, expected_last, "{name}");
            }
            #[cfg(feature = "csv")]
            {
                let csv = report.summary_csv(&report.performance(), &report.comparison(&source));
                for setting in ["Initial capital", "Currency", "Risk-free rate"] {
                    assert_eq!(
                        csv.lines()
                            .filter(|row| row.starts_with(&format!("properties,{setting},")))
                            .count(),
                        1,
                        "{name}: {setting} must appear once"
                    );
                }
            }
            assert!(
                report
                    .properties
                    .contains(&("Input: Length".into(), "2".into()))
            );
            for setting in [
                "Order size",
                "Pyramiding",
                "Commission",
                "Slippage",
                "Leverage",
                "Fill on close",
                "Recalculate after fills",
                "Start time",
                "End time",
                "Lower-interval bars",
                "Rejected orders",
            ] {
                assert!(
                    report.properties.iter().any(|(key, _)| key == setting),
                    "{name}: missing {setting}"
                );
            }
            if let Some(start) = start {
                assert!(report.trades.iter().all(|trade| trade.entry_time >= start));
                assert!(report.equity.iter().all(|(time, _)| *time >= start));
                assert_eq!(report.equity_curve(), report.equity, "{name}");
            }
        }

        fn stop_then_close(bar: usize, context: &mut StrategyContext<'_>) {
            match bar {
                0 => context.entry("A", Buy, 2.0, OrderType::Stop(105.0)),
                1 => context.exit("X", None, None, None),
                _ => {}
            }
        }
        // An on-close exit follows a finer intrabar entry in real time, rather than
        // inheriting the chart open's timestamp and becoming an invalid backwards trade.
        for (lower, entry_time, exit_time) in [
            (vec![], hour(1), hour(1)),
            (
                vec![
                    Bar::new(hour(1), 100.0, 101.0, 99.0, 100.0, 0.0),
                    Bar::new(
                        hour(1) + TimeDelta::minutes(30),
                        100.0,
                        111.0,
                        99.0,
                        108.0,
                        0.0,
                    ),
                ],
                hour(1) + TimeDelta::minutes(30),
                hour(2),
            ),
        ] {
            let mut engine = Backtest::new("On close", "TEST", Timeframe::Hour1, 1000.0);
            engine.settings.fill_on_close = true;
            let report = engine.run(&mut Script(stop_then_close), &source, &lower);
            assert_eq!(report.performance().all.closed_trades, 1);
            assert_eq!(report.trades[0].entry_time, entry_time);
            let exit = report.trades[0].exit.as_ref().unwrap();
            assert_eq!(exit.time, exit_time);
            assert_eq!(exit.profit, 6.0);
        }

        // The last execution bar has no next open. Its provisional mark is one clock tick
        // after its last source time, so the starting capital and every close stay ordered.
        for (count, lower, times) in [
            (
                1,
                vec![],
                vec![hour(0), hour(0) + TimeDelta::nanoseconds(1)],
            ),
            (
                2,
                vec![Bar::new(
                    hour(1) + TimeDelta::minutes(30),
                    100.0,
                    100.0,
                    100.0,
                    100.0,
                    0.0,
                )],
                vec![
                    hour(0),
                    hour(1),
                    hour(1) + TimeDelta::minutes(30) + TimeDelta::nanoseconds(1),
                ],
            ),
        ] {
            let source: Vec<_> = (0..count)
                .map(|i| Bar::new(hour(i), 100.0, 100.0, 100.0, 100.0, 0.0))
                .collect();
            let mut engine = Backtest::new(
                "Execution",
                "TEST",
                Timeframe::Ticks(std::num::NonZeroU64::new(1).unwrap()),
                1000.0,
            );
            engine.settings = BacktestSettings {
                start_time: Some(hour(0)),
                fill_on_close: true,
                commission: Commission::PerOrder(1.0),
                ..terms.clone()
            };
            let report = engine.run(&mut Script(hold), &source, &lower);
            assert_eq!(
                report
                    .equity
                    .iter()
                    .map(|(time, _)| *time)
                    .collect::<Vec<_>>(),
                times
            );
            assert_eq!(report.equity_curve(), report.equity);
            assert_eq!(report.performance().max_drawdown, Some(1.0));
            assert_eq!(report.equity.last().unwrap().1, 999.0);
            assert_eq!(report.trades[0].fees, 1.0);
        }
    }
}
