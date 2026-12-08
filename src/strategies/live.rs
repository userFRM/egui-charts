//! Incremental execution over host-supplied closed and forming bars.

use super::*;

/// One executed order, including an entry, an exit or a margin liquidation.
/// A reversal is one fill whose quantity includes closing the previous position.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StrategyFill {
    /// Increasing identifier within this live run, starting at one. Retained across rebuilds.
    pub sequence: u64,
    /// Source bar time, or the finer bar time for a historical magnified execution.
    pub time: DateTime<Utc>,
    /// Identifier placed through the strategy context, or `"Margin call"` for liquidation.
    pub order_id: String,
    /// Executed order side.
    pub side: OrderSide,
    /// Execution price, including applicable slippage.
    pub price: f64,
    /// Decimals of the run's [`BacktestSettings::price_increment`], as
    /// [`StrategyReport::price_decimals`](crate::model::StrategyReport::price_decimals) gives
    /// them, such as 2 for 0.01, or `None` for an increment that is not positive and finite. A
    /// fill alert's default message writes `price` with at least these.
    pub price_decimals: Option<u8>,
    /// Total executed units, always positive.
    pub quantity: f64,
    /// Signed position immediately after this fill, before any fill callback orders execute.
    pub position: f64,
    /// The comment of the order's [`OrderTag`], `None` without one and for a margin call.
    pub comment: Option<String>,
    /// The alert message of the order's [`OrderTag`], `None` without one and for a margin call.
    pub alert_message: Option<String>,
}

impl StrategyFill {
    /// [`price`](Self::price) as a fill alert's default message writes it: with at least
    /// [`price_decimals`](Self::price_decimals), up to 12, and more where the price has them,
    /// without binary rounding digits, such as `100.12` for an open of 100.1 with two increments
    /// of 0.01 of slippage.
    pub fn price_text(&self) -> String {
        StrategyReport::price_text_with(self.price, self.price_decimals)
    }
}

/// An alert a strategy raised through [`StrategyContext::alert`] in a live run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct StrategyAlert {
    /// Increasing identifier within this live run, starting at one and counted apart from the
    /// fills' [`StrategyFill::sequence`]. Retained across rebuilds.
    pub sequence: u64,
    /// Open time of the bar the decision belongs to, the last of [`StrategyContext::bars`].
    pub time: DateTime<Utc>,
    /// [`StrategyContext::price`] at the call.
    pub price: f64,
    /// The message as the strategy gave it.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LiveState {
    bars: Vec<Bar>,
    lower: Vec<Bar>,
    settings: BacktestSettings,
    inputs: Vec<(String, String)>,
    report: StrategyReport,
    processed: usize,
    forming: Option<(DateTime<Utc>, f64)>,
    sequence: u64,
    alert_sequence: u64,
    /// The bar times and messages of the alerts raised on the newest bars, see `Run::raised`.
    raised: Vec<(DateTime<Utc>, String)>,
    /// The alerts of the latest update.
    alerts: Vec<StrategyAlert>,
    orders: Vec<Working>,
    lots: Vec<Lot>,
    trades: Vec<StrategyTrade>,
    realized: f64,
    rejected: usize,
    tick: u64,
    margin_calls: Vec<(DateTime<Utc>, f64)>,
    peak_margin: f64,
    range: Option<EquityRange>,
    instrument_currency: Option<String>,
    exchange_rates: Vec<Bar>,
    calculation_bars: Vec<Bar>,
    bar_clock: Option<BarClock>,
    rate: f64,
    unconverted: bool,
}

// Compare bits so unchanged invalid feed values do not cause an endless rebuild.
fn same_bar(a: &Bar, b: &Bar) -> bool {
    a.time == b.time
        && [a.open, a.high, a.low, a.close, a.volume].map(f64::to_bits)
            == [b.open, b.high, b.low, b.close, b.volume].map(f64::to_bits)
}

pub(crate) fn same_bars(a: &[Bar], b: &[Bar]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_bar(a, b))
}

fn same_lower(a: &[Bar], b: &[Bar], before: Option<DateTime<Utc>>) -> bool {
    let historical = |bar: &&Bar| before.is_none_or(|at| bar.time < at);
    let mut a = a.iter().filter(historical);
    let mut b = b.iter().filter(historical);
    loop {
        match (a.next(), b.next()) {
            (Some(a), Some(b)) if same_bar(a, b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

impl Backtest {
    /// The current live report, available after the first [`Self::update`] or [`Self::update_closed_async`].
    /// With tick recalculation, trades include forming-bar fills; equity marks are closed bars.
    /// [`Self::run`] remains an independent historical calculation and does not change this state.
    pub fn report(&self) -> Option<&StrategyReport> {
        self.live.as_ref().map(|live| &live.report)
    }

    /// The alerts the strategy raised through [`StrategyContext::alert`] during the latest
    /// [`Self::update`] or [`Self::update_closed_async`], oldest first. Like the fills, the first
    /// update holds those of the primed history, and a rebuild never returns replayed alerts again.
    /// Empty before the first update and after an update that raised none. Feed them to
    /// `services::AlertEngine::strategy_alerts` with the run's id.
    pub fn new_alerts(&self) -> &[StrategyAlert] {
        self.live.as_ref().map_or(&[], |live| &live.alerts)
    }

    /// Continues a live strategy on `bars`, oldest first, with the last bar still forming.
    /// Pass the same strategy instance and the full retained history on each call. The first
    /// call processes the closed history and returns its fills, and the strategy's alerts of the
    /// same call are in [`Self::new_alerts`]; discard that batch when priming
    /// a run that should alert only on subsequent fills. `lower` has the meaning it has in `run`.
    ///
    /// With `settings.recalculate_on_every_update` off, only newly closed bars execute, exactly
    /// as in `run` over `bars` without its last bar. With it on, an observed forming bar walks
    /// from its open to its close, then from its previous close to each new close, and decides
    /// again with that forming bar included in the context. Its fills and orders are retained
    /// when the bar closes; unseen intrabar extremes are never replayed over observed ticks.
    /// Identical snapshots do nothing. Live fill callbacks exclude the unfinished bar;
    /// historical tick callbacks see their developing candle. `settings.end_time` does not apply
    /// to a live run.
    ///
    /// A correction before the previous forming bar, removed history, changed settings, inputs or
    /// instrument currency, calculation bars or bar clock, or changed exchange rates while
    /// amounts convert, rebuilds from the start using `Strategy::prepare` to reset decision state.
    /// Replayed fills before the previous
    /// forming bar are not returned again. An observed forming bar can be
    /// revised freely without a rebuild. Start a new `Backtest` for a different strategy instance.
    ///
    /// # Panics
    ///
    /// Panics if starting capital is not finite or bar timestamps are not strictly increasing.
    pub fn update(
        &mut self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
        lower: &[Bar],
    ) -> Vec<StrategyFill> {
        let closed = bars.len().saturating_sub(1);
        finish_now(self.advance(strategy, bars, lower, closed, &mut None))
    }

    /// Continues a run on closed bars, yielding after every 256 chart or finer bars as
    /// [`Self::run_async`] does. Pass the same strategy and full history, oldest first, each time.
    ///
    /// The first call leaves [`Self::report`] equal to [`Self::run`] over the same bars; later
    /// calls process appended bars and return their fills. Corrections to processed bars or
    /// finer bars, removed history, changed settings, inputs, instrument currency, calculation
    /// bars or bar clock, or changed exchange rates while amounts convert, rebuild the run
    /// without returning replayed fills again. Identical calls do nothing.
    /// [`BacktestSettings::end_time`] bounds the run as in [`Self::run`]; there is no forming-bar
    /// decision, regardless of `recalculate_on_every_update`. Dropping an unfinished future
    /// discards the run, as a new `Backtest` would.
    ///
    /// # Panics
    ///
    /// Panics if starting capital is not finite or bar timestamps are not strictly increasing.
    pub async fn update_closed_async(
        &mut self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
        lower: &[Bar],
    ) -> Vec<StrategyFill> {
        let closed = self.settings.bars_before_end(self.timeframe, bars);
        self.advance(strategy, bars, lower, closed, &mut Some(0))
            .await
    }

    async fn advance(
        &mut self,
        strategy: &mut dyn Strategy,
        bars: &[Bar],
        lower: &[Bar],
        closed: usize,
        processed: &mut Option<usize>,
    ) -> Vec<StrategyFill> {
        let forming = processed.is_none();
        assert!(
            bars.windows(2).all(|pair| pair[0].time < pair[1].time),
            "bar times must be strictly increasing"
        );
        let inputs = strategy.inputs();
        let previous = self.live.take();
        let replay_before = previous
            .as_ref()
            .and_then(|live| live.bars.last().map(|bar| bar.time));
        // The previous last bar announced fills if observed forming or already processed closed.
        let replayed_forming = previous
            .as_ref()
            .is_some_and(|live| live.forming.is_some() || live.processed == live.bars.len());
        let replayed = |time| {
            replay_before
                .is_some_and(|before| time < before || (replayed_forming && time == before))
        };
        let sequence = previous.as_ref().map_or(0, |live| live.sequence);
        let alert_sequence = previous.as_ref().map_or(0, |live| live.alert_sequence);
        let rebuild = previous.as_ref().is_none_or(|live| {
            let prefix = live.processed;
            bars.len() < live.bars.len()
                || !same_bars(&live.bars[..prefix], &bars[..prefix.min(bars.len())])
                || live
                    .bars
                    .get(prefix)
                    .zip(bars.get(prefix))
                    .is_some_and(|(a, b)| a.time != b.time)
                || live.settings != self.settings
                || live.inputs != inputs
                || live.report.name != self.name
                || live.report.symbol != self.symbol
                || live.report.timeframe != self.timeframe
                || live.bar_clock != self.bar_clock
                || !same_bars(&live.calculation_bars, &self.calculation_bars)
                || live.instrument_currency != self.instrument_currency
                || (self.conversion().is_some()
                    && !same_bars(&live.exchange_rates, &self.exchange_rates))
                || !same_lower(
                    &live.lower,
                    lower,
                    if forming {
                        replay_before
                    } else {
                        // Only finer bars of previously processed chart bars can correct a run.
                        bars.get(live.processed).map(|bar| bar.time)
                    },
                )
        });
        let mut live = if rebuild {
            Box::new(LiveState {
                bars: Vec::new(),
                lower: Vec::new(),
                settings: self.settings.clone(),
                inputs,
                report: self.new_report(strategy, lower.len()),
                processed: 0,
                forming: None,
                sequence,
                alert_sequence,
                raised: Vec::new(),
                alerts: Vec::new(),
                orders: Vec::new(),
                lots: Vec::new(),
                trades: Vec::new(),
                realized: 0.0,
                rejected: 0,
                tick: 0,
                margin_calls: Vec::new(),
                peak_margin: 0.0,
                range: None,
                instrument_currency: self.instrument_currency.clone(),
                exchange_rates: self.exchange_rates.clone(),
                calculation_bars: self.calculation_bars.clone(),
                bar_clock: self.bar_clock.clone(),
                rate: if self.conversion().is_some() {
                    f64::NAN
                } else {
                    1.0
                },
                unconverted: false,
            })
        } else {
            previous.expect("an existing live run")
        };
        if let Err(reason) = self.settings.slippage.validate_fraction() {
            live.report.unavailable = Some(reason.into());
            self.live = Some(live);
            return Vec::new();
        }
        if let Some((_, count)) = live
            .report
            .properties
            .iter_mut()
            .find(|(name, _)| name == "Lower-interval bars")
        {
            *count = lower.len().to_string();
        }
        let tick_changed =
            forming && self.settings.recalculate_on_every_update && !same_bars(&live.bars, bars);
        let changed = rebuild || live.processed < closed || tick_changed;
        if !changed {
            live.alerts.clear();
            live.bars = bars.to_vec();
            live.lower = lower.to_vec();
            self.live = Some(live);
            return Vec::new();
        }
        let candles = (self.settings.chart_type == ChartType::Heikin)
            .then(|| crate::model::BarData::from_bars(bars.to_vec()).to_heikin_ashi());
        let decision_bars = candles.as_ref().map_or(bars, |data| data.bars.as_slice());
        let calculation_bars = if forming && self.settings.recalculate_on_every_update {
            decision_bars
        } else if self.settings.recalculate_on_history
            && !self.settings.chart_type.transforms_data()
        {
            &[]
        } else {
            &decision_bars[..closed]
        };
        strategy.set_timeframe(self.timeframe);
        let calculation = self.supply_calculation(strategy, decision_bars);
        if rebuild {
            strategy.prepare(calculation_bars);
        } else {
            strategy.prepare_update(calculation_bars);
        }
        let mut fills = Vec::new();
        let mut alerts = Vec::new();
        let mut run = Run {
            orders: std::mem::take(&mut live.orders),
            lots: std::mem::take(&mut live.lots),
            trades: std::mem::take(&mut live.trades),
            realized: live.realized,
            rejected: live.rejected,
            settings: &self.settings,
            strategy,
            calculation,
            history: Cow::Borrowed(&[]),
            prices: bars,
            trading: false,
            tick: live.tick,
            open_tick: 0,
            fills: Some(&mut fills),
            alerts: Some(&mut alerts),
            raised: std::mem::take(&mut live.raised),
            requested: Vec::new(),
            forming: false,
            margin_calls: std::mem::take(&mut live.margin_calls),
            peak_margin: live.peak_margin,
            range: live.range,
            rates: self.rates(),
            rate: live.rate,
            unconverted: Cell::new(live.unconverted),
            bar_clock: self.bar_clock.as_ref(),
        };
        let mut finer: Vec<_> = lower.iter().filter(|bar| valid_bar(bar)).collect();
        finer.sort_by_key(|bar| bar.time);
        finer.dedup_by_key(|bar| bar.time);
        // Execution intervals learn the previous final bar's end when the next bar closes.
        if self.timeframe.is_trade_based()
            && self.settings.start_time.is_some()
            && live.processed > 0
            && live.processed < closed
            && let Some(mark) = live.report.equity.last_mut()
        {
            mark.0 = bars[live.processed].time;
            if let Some(mark) = live.report.margin.last_mut() {
                mark.0 = bars[live.processed].time;
            }
            if let Some(mark) = live.report.peak_margin.last_mut() {
                mark.0 = bars[live.processed].time;
            }
        }
        if live.report.equity.is_empty() {
            run.start_equity(self.timeframe, &bars[..closed], &mut live.report);
        }
        let bar_closed = live.processed < closed;
        for index in live.processed..closed {
            let bar = &bars[index];
            let observed = live.forming.is_some_and(|(time, _)| time == bar.time);
            if observed {
                if live.bars.get(index).is_none_or(|old| !same_bar(old, bar)) {
                    run.forming_bar(
                        decision_bars,
                        index,
                        live.forming.map(|(_, price)| price),
                        false,
                    );
                }
                live.forming = None;
            }
            run.closed_bar_inner(
                if forming {
                    &decision_bars[..closed]
                } else {
                    decision_bars
                },
                index,
                &finer,
                &mut live.report,
                !observed,
                processed,
            )
            .await;
            if rebuild && replayed(bar.time) {
                // Replayed alerts are not returned again; their keys stay raised.
                if let Some(fills) = &mut run.fills {
                    fills.clear();
                }
                if let Some(alerts) = &mut run.alerts {
                    alerts.clear();
                }
            }
        }
        live.processed = closed;
        if forming
            && self.settings.recalculate_on_every_update
            && let Some(bar) = bars.get(closed)
        {
            let previous_price = live
                .forming
                .filter(|(time, _)| *time == bar.time)
                .map(|(_, price)| price);
            // Closing a bar left the calculations at that bar, one short of this decision's bars.
            if bar_closed
                && self.settings.recalculate_on_history
                && !self.settings.chart_type.transforms_data()
            {
                run.strategy.prepare_update(decision_bars);
            }
            if run.forming_bar(decision_bars, closed, previous_price, true) {
                let execution = if self.settings.chart_type == ChartType::Heikin
                    && !self.settings.original_price_fills
                {
                    &decision_bars[closed]
                } else {
                    bar
                };
                live.forming = Some((bar.time, execution.close));
            }
            if rebuild && replayed(bar.time) {
                // Replayed alerts are not returned again; their keys stay raised.
                if let Some(fills) = &mut run.fills {
                    fills.clear();
                }
                if let Some(alerts) = &mut run.alerts {
                    alerts.clear();
                }
            }
        }
        run.report_trades(&mut live.report);
        live.orders = run.orders;
        live.lots = run.lots;
        live.trades = run.trades;
        live.realized = run.realized;
        live.rejected = run.rejected;
        live.tick = run.tick;
        live.margin_calls = run.margin_calls;
        live.peak_margin = run.peak_margin;
        live.range = run.range;
        live.rate = run.rate;
        live.unconverted = run.unconverted.get();
        live.raised = run.raised;
        if live.unconverted {
            self.withhold(&mut live.report);
        }
        if let Some(failure) = run.strategy.failure() {
            self.withhold(&mut live.report);
            live.report.unavailable = Some(failure);
        }
        for fill in &mut fills {
            live.sequence += 1;
            fill.sequence = live.sequence;
        }
        for alert in &mut alerts {
            live.alert_sequence += 1;
            alert.sequence = live.alert_sequence;
        }
        live.alerts = alerts;
        live.bars = bars.to_vec();
        live.lower = lower.to_vec();
        self.live = Some(live);
        fills
    }
}

impl<'a> Run<'a> {
    fn forming_bar(
        &mut self,
        bars: &'a [Bar],
        index: usize,
        previous: Option<f64>,
        decide: bool,
    ) -> bool {
        let bar = &bars[index];
        self.trading = self
            .settings
            .start_time
            .is_none_or(|start| bar.time >= start);
        if !valid_bar(bar) || !valid_bar(&self.prices[index]) {
            return false;
        }
        self.history = Cow::Borrowed(&bars[..index]);
        self.forming = true;
        let execution = if self.settings.chart_type == ChartType::Heikin
            && self.settings.original_price_fills
        {
            &self.prices[index]
        } else {
            bar
        };
        if self.trading {
            if previous.is_none() {
                self.range = None;
                self.open_bar();
            }
            self.fill_along(
                previous.unwrap_or(execution.open),
                execution.close,
                bar.time,
            );
        }
        if decide {
            self.history = Cow::Borrowed(&bars[..=index]);
            self.decide(bar.close, false);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategies::StrategyFactory;

    fn bar(minute: i64, close: f64) -> Bar {
        Bar::new(
            DateTime::UNIX_EPOCH + TimeDelta::minutes(minute),
            close,
            close + 2.0,
            close - 2.0,
            close,
            1.0,
        )
    }

    #[derive(Default)]
    struct Script {
        decisions: Vec<usize>,
        resets: usize,
    }

    impl Strategy for Script {
        fn prepare(&mut self, _: &[Bar]) {
            self.decisions.clear();
            self.resets += 1;
        }
        fn prepare_update(&mut self, _: &[Bar]) {}
        fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
            if context.is_after_fill() {
                return;
            }
            let index = context.bars().len();
            self.decisions.push(index);
            match index {
                1 => context.entry("Long", OrderSide::Buy, 2.0, OrderType::Market),
                3 => context.exit("Part", Some(1.0), None, None),
                5 => context.entry("Short", OrderSide::Sell, 3.0, OrderType::Market),
                7 => context.exit("Flat", None, None, None),
                _ => {}
            }
        }
    }

    #[test]
    fn closed_updates_match_full_runs_without_repeating_decisions() {
        fn closed(
            engine: &mut Backtest,
            strategy: &mut dyn Strategy,
            bars: &[Bar],
            lower: &[Bar],
        ) -> (Vec<StrategyFill>, usize) {
            let mut future = std::pin::pin!(engine.update_closed_async(strategy, bars, lower));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            for polls in 1.. {
                if let std::task::Poll::Ready(fills) =
                    std::future::Future::poll(future.as_mut(), &mut context)
                {
                    return (fills, polls);
                }
            }
            unreachable!()
        }
        let bars: Vec<_> = [100., 101., 104., 102., 98., 95., 97., 99., 96.]
            .into_iter()
            .enumerate()
            .map(|(i, price)| bar(i as i64, price))
            .collect();
        for (fill_on_close, start_time, magnifier, timeframe) in [
            (false, None, false, Timeframe::Min1),
            (true, None, false, Timeframe::Min1),
            (false, Some(bars[2].time), false, Timeframe::Min1),
            (true, Some(bars[2].time), true, Timeframe::Min1),
            (
                false,
                Some(bars[0].time),
                false,
                Timeframe::Ticks(std::num::NonZeroU64::new(1).unwrap()),
            ),
            (
                true,
                Some(bars[0].time),
                false,
                Timeframe::Ticks(std::num::NonZeroU64::new(1).unwrap()),
            ),
            (
                true,
                None,
                true,
                Timeframe::Ticks(std::num::NonZeroU64::new(1).unwrap()),
            ),
            (
                false,
                Some(bars[2].time + TimeDelta::seconds(30)),
                false,
                Timeframe::Ticks(std::num::NonZeroU64::new(1).unwrap()),
            ),
        ] {
            let mut engine = Backtest::new("Live", "SYM", timeframe, 10_000.0);
            engine.settings.fill_on_close = fill_on_close;
            engine.settings.start_time = start_time;
            engine.settings.commission = Commission::PerOrder(1.0);
            engine.settings.slippage = Slippage::Ticks {
                ticks: 1,
                tick_size: 0.25,
            };
            engine.settings.recalculate_after_fills = true;
            engine.settings.currency = Some("EUR".into());
            engine.instrument_currency = Some("USD".into());
            engine.exchange_rates = vec![bar(0, 0.9), bar(4, 0.8)];
            let mut script = Script::default();
            let mut sequence = 0;
            for count in 0..=bars.len() {
                let lower = if magnifier {
                    bars[..count.saturating_sub(1)].to_vec()
                } else {
                    vec![]
                };
                let fills = engine.update(&mut script, &bars[..count], &lower);
                for fill in fills {
                    sequence += 1;
                    assert_eq!(fill.sequence, sequence);
                }
                let full = engine.run(
                    &mut Script::default(),
                    &bars[..count.saturating_sub(1)],
                    &lower,
                );
                let asynchronous = {
                    let mut strategy = Script::default();
                    let mut future = std::pin::pin!(engine.run_async(
                        &mut strategy,
                        &bars[..count.saturating_sub(1)],
                        &lower,
                    ));
                    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                    loop {
                        if let std::task::Poll::Ready(report) =
                            std::future::Future::poll(future.as_mut(), &mut context)
                        {
                            break report;
                        }
                    }
                };
                assert_eq!(asynchronous, full, "async prefix {count}");
                assert_eq!(
                    engine.report(),
                    Some(&full),
                    "prefix {count}, close {fill_on_close}, start {start_time:?}"
                );
                assert_eq!(script.decisions, (1..count).collect::<Vec<_>>());
                assert!(
                    engine
                        .update(&mut script, &bars[..count], &lower)
                        .is_empty()
                );
                assert_eq!(script.decisions, (1..count).collect::<Vec<_>>());
            }
            assert_eq!(script.resets, 1);
            // Correcting closed history resets decisions, but does not repeat its fill events.
            let mut corrected = bars.clone();
            corrected[1] = bar(1, 120.0);
            assert!(engine.update(&mut script, &corrected, &[]).is_empty());
            assert_eq!(script.resets, 2);
            assert_eq!(
                engine.report(),
                Some(&engine.run(&mut Script::default(), &corrected[..8], &[]))
            );
            // New rates rebuild the run at them.
            engine.exchange_rates = vec![bar(0, 0.5)];
            engine.update(&mut script, &corrected, &[]);
            assert_eq!(
                engine.report(),
                Some(&engine.run(&mut Script::default(), &corrected[..8], &[]))
            );

            let mut engine = engine.clone();
            engine.live = None;
            let mut script = Script::default();
            let mut sequence = 0;
            for count in 0..=bars.len() {
                let lower = if magnifier {
                    bars[..count].to_vec()
                } else {
                    vec![]
                };
                for fill in closed(&mut engine, &mut script, &bars[..count], &lower).0 {
                    sequence += 1;
                    assert_eq!(fill.sequence, sequence);
                }
                assert_eq!(
                    engine.report(),
                    Some(&engine.run(&mut Script::default(), &bars[..count], &lower,)),
                    "closed prefix {count}, close {fill_on_close}, start {start_time:?}"
                );
                assert_eq!(script.decisions, (1..=count).collect::<Vec<_>>());
                assert!(
                    closed(&mut engine, &mut script, &bars[..count], &lower)
                        .0
                        .is_empty()
                );
                assert_eq!(script.decisions, (1..=count).collect::<Vec<_>>());
            }
            assert_eq!(script.resets, 1);
            assert!(
                closed(&mut engine, &mut script, &corrected, &[])
                    .0
                    .is_empty()
            );
            assert_eq!(script.resets, 2);
            assert_eq!(
                engine.report(),
                Some(&engine.run(&mut Script::default(), &corrected, &[]))
            );
        }
        // A rate missing at minute 3 alone withholds every later report, as it does the run's.
        let mut engine = Backtest::new("Live", "SYM", Timeframe::Min1, 10_000.0);
        engine.settings.currency = Some("EUR".into());
        engine.instrument_currency = Some("USD".into());
        engine.exchange_rates = vec![bar(0, 0.9), bar(3, f64::NAN), bar(4, 0.8)];
        let mut script = Script::default();
        for count in 0..=bars.len() {
            engine.update(&mut script, &bars[..count], &[]);
            let full = engine.run(
                &mut Script::default(),
                &bars[..count.saturating_sub(1)],
                &[],
            );
            assert_eq!(full.unavailable.is_some(), count > 4, "prefix {count}");
            assert_eq!(engine.report(), Some(&full), "prefix {count}");
        }
        // Every built-in refreshes its calculations while retaining its decision state.
        let factory = StrategyFactory::new();
        let source: Vec<_> = (0..80)
            .map(|i| bar(i, 100.0 + f64::from((i % 13) as i32) * 2.0))
            .collect();
        for name in factory.list() {
            let mut strategy = factory.create(name).unwrap();
            let mut engine = Backtest::new(name, "SYM", Timeframe::Min1, 10_000.0);
            for count in 1..=source.len() {
                engine.update(strategy.as_mut(), &source[..count], &[]);
            }
            let full = engine.run(
                factory.create(name).unwrap().as_mut(),
                &source[..source.len() - 1],
                &[],
            );
            assert_eq!(engine.report(), Some(&full), "{name}");
            for (variant, settings) in [
                ("default", BacktestSettings::default()),
                (
                    "history",
                    BacktestSettings {
                        recalculate_on_history: true,
                        ..Default::default()
                    },
                ),
                (
                    "ticks",
                    BacktestSettings {
                        recalculate_on_every_update: true,
                        ..Default::default()
                    },
                ),
                (
                    "ticks and history",
                    BacktestSettings {
                        recalculate_on_every_update: true,
                        recalculate_on_history: true,
                        ..Default::default()
                    },
                ),
                (
                    "Heikin",
                    BacktestSettings {
                        chart_type: ChartType::Heikin,
                        ..Default::default()
                    },
                ),
                (
                    "end",
                    BacktestSettings {
                        end_time: Some(source[42].time),
                        ..Default::default()
                    },
                ),
            ] {
                let mut engine = Backtest::new(name, "SYM", Timeframe::Min1, 10_000.0);
                engine.settings = settings;
                let mut strategy = factory.create(name).unwrap();
                for count in (0..=80).step_by(7).chain([80]) {
                    closed(&mut engine, strategy.as_mut(), &source[..count], &[]);
                    let full = engine.run(
                        factory.create(name).unwrap().as_mut(),
                        &source[..count],
                        &[],
                    );
                    assert_eq!(engine.report(), Some(&full), "{variant} {name} {count}");
                }
            }
        }
        let mut engine = Backtest::new("Closed", "SYM", Timeframe::Min1, 10_000.0);
        let many: Vec<_> = (0..1000).map(|i| bar(i, 100.0)).collect();
        assert!(closed(&mut engine, &mut Script::default(), &many, &[]).1 > 1);
    }

    #[test]
    fn forming_ticks_keep_fills_and_do_not_replay_extremes_at_close() {
        struct TickStrategy;
        impl Strategy for TickStrategy {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                if context.is_after_fill() {
                    return;
                }
                if context.price() >= 105.0 && context.position() == 0.0 {
                    context.entry("Long", OrderSide::Buy, 2.0, OrderType::Market);
                    context.exit("Target", None, Some(110.0), None);
                }
            }
        }
        let mut engine = Backtest::new("Ticks", "SYM", Timeframe::Min1, 10_000.0);
        engine.settings.recalculate_on_every_update = true;
        let mut bars = vec![bar(0, 100.0)];
        let mut strategy = TickStrategy;
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
        bars[0] = Bar::new(bars[0].time, 100., 120., 90., 106., 2.);
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
        bars[0].close = 108.;
        let fills = engine.update(&mut strategy, &bars, &[]);
        assert_eq!(fills.len(), 1);
        // A market order created at 106 fills at the next observed tick, 108.
        assert_eq!(
            (fills[0].price, fills[0].quantity, fills[0].position),
            (108., 2., 2.)
        );
        assert_eq!(
            (&*fills[0].order_id, fills[0].side, fills[0].time),
            ("Long", OrderSide::Buy, bars[0].time)
        );
        bars.push(bar(1, 108.));
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
        // Unseen high 120 never closes the live position; its close equals the entry at 108.
        let report = engine.report().unwrap();
        assert_eq!(report.equity.last().unwrap().1, 10_000.);
        assert!(report.trades[0].exit.is_none());
        bars[1].low = 104.;
        bars[1].close = 104.;
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
        bars[1].high = 112.;
        bars[1].close = 112.;
        let fills = engine.update(&mut strategy, &bars, &[]);
        assert_eq!(fills.len(), 1);
        assert_eq!(
            (
                fills[0].sequence,
                fills[0].price,
                fills[0].quantity,
                fills[0].position
            ),
            (2, 110., 2., 0.)
        );
        assert_eq!(fills[0].side, OrderSide::Sell);
        assert_eq!(
            engine.report().unwrap().trades[0]
                .exit
                .as_ref()
                .unwrap()
                .profit,
            4.
        );
        // Two units reached the target at 110 during bar 1, using 220 at full funding,
        // before it closed flat in a later update.
        bars.push(bar(2, 112.));
        engine.update(&mut strategy, &bars, &[]);
        let report = engine.report().unwrap();
        assert_eq!(report.margin.last(), Some(&(bars[1].time, 0.)));
        assert_eq!(report.peak_margin.last(), Some(&(bars[1].time, 220.)));
        // Two units from 108 fall to 104, then exit at 110: fall 8 and rise 12.
        assert_eq!(
            engine.report().unwrap().equity_ranges.last(),
            Some(&EquityRange::new(9992.0, 10_004.0, 8.0, 12.0))
        );
        // A historical rebuild must not announce the observed forming-bar executions again.
        bars[0].high = 121.;
        assert!(engine.update(&mut strategy, &bars, &[]).is_empty());
    }

    /// Fill fields belong to the execution, stay unknown on price alerts and expand only once.
    #[test]
    #[cfg(feature = "alert-engine")]
    fn fill_fields_fill_fill_messages_and_stay_as_written_elsewhere() {
        use crate::model::{Alert, AlertCondition};
        use crate::services::{AlertEngine, AlertEvent};
        use std::sync::{Arc, Mutex};
        let fill = StrategyFill {
            sequence: 1,
            time: DateTime::UNIX_EPOCH,
            order_id: "Reverse".into(),
            side: OrderSide::Sell,
            price: 180.0,
            price_decimals: Some(2),
            quantity: 7.0,
            position: -3.0,
            comment: None,
            alert_message: None,
        };
        for (template, order, expected, price_expected) in [
            ("{{order_id}}", "Reverse", "Reverse", "{{order_id}}"),
            ("{{side}}", "Reverse", "Sell", "{{side}}"),
            ("{{quantity}}", "Reverse", "7", "{{quantity}}"),
            ("{{position}}", "Reverse", "-3", "{{position}}"),
            (
                "{{value}} rsi {{plot_3_0}}",
                "Reverse",
                "180 rsi NaN",
                "101.5 rsi NaN",
            ),
            ("{{order_id}}", "{{close}}", "{{close}}", "{{order_id}}"),
        ] {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            alert.message = template.into();
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert.clone()])
                .on_trigger(move |_, event| sink.lock().unwrap().push(event.clone()));
            let mut fill = fill.clone();
            fill.order_id = order.into();
            engine.strategy_fills(
                "run-1",
                "SYM",
                None,
                Timeframe::Min1,
                &[fill],
                DateTime::UNIX_EPOCH,
            );
            let events = delivered.lock().unwrap();
            let [AlertEvent::TriggeredForSymbol { message, .. }] = events.as_slice() else {
                panic!("one fill");
            };
            assert_eq!(message, expected, "{template}");
            let bar = Bar::new(DateTime::UNIX_EPOCH, 99.0, 102.0, 98.0, 101.5, 1000.0);
            alert.condition = AlertCondition::Above(100.0);
            assert_eq!(
                alert.expand_message("SYM", None, Timeframe::Min1, &bar, bar.time, |source| {
                    (*source == crate::model::AlertSource::Price).then_some(bar.close)
                }),
                price_expected
            );
        }
    }

    /// An order's texts reach its fills' alerts through the placeholders and as the default
    /// text, as written, and an alert the strategy raises on a bar without an order reaches the
    /// same alerts once.
    #[test]
    #[cfg(feature = "alert-engine")]
    fn order_texts_and_strategy_alerts_reach_the_run_s_fill_alerts() {
        use crate::model::{Alert, AlertCondition};
        use crate::services::{AlertEngine, AlertEvent};
        use std::sync::{Arc, Mutex};
        struct Tagged;
        impl Strategy for Tagged {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                match context.bars().len() {
                    1 => context.entry(
                        OrderTag::new("Long")
                            .with_comment("Breakout")
                            .with_alert_message("Long {{ticker}}"),
                        OrderSide::Buy,
                        2.0,
                        OrderType::Market,
                    ),
                    2 => {
                        context.alert("Stop to break-even", StrategyAlertFrequency::OncePerBar);
                        context.alert("Stop to break-even", StrategyAlertFrequency::OncePerBar);
                    }
                    3 => context.exit("Flat", None, None, None),
                    _ => {}
                }
            }
        }
        let bars: Vec<_> = (0..5)
            .map(|minute| bar(minute, 100.0 + minute as f64))
            .collect();
        let at = |minute: usize| bars[minute].time;
        for (template, expected) in [
            (
                "",
                [
                    "Long {{ticker}}",
                    "Stop to break-even",
                    "Sell 2 at 103.00, position 0",
                ],
            ),
            (
                "{{comment}}|{{alert_message}}",
                ["Breakout|Long {{ticker}}", "|Stop to break-even", "Flat|"],
            ),
            (
                "{{order_id}} {{side}} {{ticker}} {{close}}",
                ["Long Buy SYM 101", "  SYM 101", "Flat Sell SYM 103"],
            ),
            (
                "{{strategy.order.id}} {{strategy.order.action}} {{strategy.order.contracts}} \
                 {{strategy.order.price}} {{strategy.order.comment}}|\
                 {{strategy.order.alert_message}}|{{strategy.position_size}} \
                 {{strategy.prev_market_position}} {{strategy.prev_market_position_size}} \
                 {{strategy.market_position}} {{strategy.market_position_size}}",
                [
                    "Long buy 2 101 Breakout|Long {{ticker}}|2 flat 0 long 2",
                    "    |Stop to break-even|    ",
                    "Flat sell 2 103 Flat||0 long 2 flat 0",
                ],
            ),
        ] {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            alert.message = template.into();
            alert.timeframe = Some(Timeframe::Min1);
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| sink.lock().unwrap().push(event.clone()));
            let mut run = Backtest::new("Run", "SYM", Timeframe::Min1, 10_000.0);
            for count in 1..=bars.len() {
                let fills = run.update(&mut Tagged, &bars[..count], &[]);
                // A repeated batch delivers nothing.
                for _ in 0..2 {
                    let now = bars[count - 1].time;
                    engine.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &fills, now);
                    let alerts = run.new_alerts();
                    engine.strategy_alerts("run-1", "SYM", None, Timeframe::Min1, alerts, now);
                }
            }
            let events = delivered.lock().unwrap();
            let observed: Vec<_> = events
                .iter()
                .map(|event| {
                    let AlertEvent::TriggeredForSymbol {
                        time,
                        price,
                        message,
                        ..
                    } = event
                    else {
                        panic!("a symbol trigger");
                    };
                    (*time, *price, message.as_str())
                })
                .collect();
            assert_eq!(
                observed,
                [
                    (at(1), Some(101.0), expected[0]),
                    (at(1), Some(101.0), expected[1]),
                    (at(3), Some(103.0), expected[2]),
                ],
                "{template}"
            );
        }
    }

    #[test]
    #[cfg(feature = "alert-engine")]
    fn fill_alerts_receive_the_strategy_events_they_select() {
        use crate::data::inbox::Inbox;
        use crate::model::{Alert, AlertCondition, StrategyEvents};
        use crate::services::{AlertEngine, AlertEvent, Alerts};
        use std::sync::{Arc, Mutex};
        let time = DateTime::UNIX_EPOCH + TimeDelta::minutes(1);
        let fill = StrategyFill {
            sequence: 1,
            time,
            order_id: "Long".into(),
            side: OrderSide::Buy,
            price: 100.0,
            price_decimals: None,
            quantity: 1.0,
            position: 1.0,
            comment: None,
            alert_message: Some("filled".into()),
        };
        let call = StrategyAlert {
            sequence: 1,
            time,
            price: 100.0,
            message: "called".into(),
        };
        let alerts = [
            StrategyEvents::FillsAndAlerts,
            StrategyEvents::Fills,
            StrategyEvents::Alerts,
        ]
        .map(|events| {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            alert.strategy_events = events;
            alert
        });
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine =
            AlertEngine::new()
                .with_alerts(alerts.to_vec())
                .on_trigger(move |alert, event| {
                    let AlertEvent::TriggeredForSymbol { message, .. } = event else {
                        panic!("a symbol trigger");
                    };
                    sink.lock()
                        .unwrap()
                        .push((alert.strategy_events, message.clone()));
                });
        let send = || {
            let fills = std::slice::from_ref(&fill);
            engine.strategy_fills("run-1", "SYM", None, Timeframe::Min1, fills, time);
            let calls = std::slice::from_ref(&call);
            engine.strategy_alerts("run-1", "SYM", None, Timeframe::Min1, calls, time);
        };
        send();
        assert_eq!(
            *delivered.lock().unwrap(),
            [
                (StrategyEvents::FillsAndAlerts, "filled".to_owned()),
                (StrategyEvents::Fills, "filled".to_owned()),
                (StrategyEvents::FillsAndAlerts, "called".to_owned()),
                (StrategyEvents::Alerts, "called".to_owned()),
            ]
        );
        // Taking both kinds now must not deliver what each alert passed over.
        let inbox = Arc::new(Inbox::default());
        for mut alert in engine.alerts() {
            alert.strategy_events = StrategyEvents::FillsAndAlerts;
            engine.save(alert, inbox.reply(0));
        }
        send();
        assert_eq!(delivered.lock().unwrap().len(), 4);
    }

    /// Fill alerts write prices at the run's price decimals and sizes as the report does,
    /// without binary rounding digits, name the market position before and after each fill, and
    /// report the exact fill price; a strategy alert's price reads the same way.
    #[test]
    #[cfg(feature = "alert-engine")]
    fn fill_alerts_write_prices_sizes_and_market_positions_as_the_report_does() {
        use crate::model::{Alert, AlertCondition};
        use crate::services::{AlertEngine, AlertEvent};
        use std::sync::{Arc, Mutex};
        struct Turns;
        impl Strategy for Turns {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                match context.bars().len() {
                    1 => context.entry("Long", OrderSide::Buy, 1.0, OrderType::Market),
                    2 => context.entry("Short", OrderSide::Sell, 1.0, OrderType::Market),
                    3 => context.exit("Flat", None, None, None),
                    4 => context.entry("Cash", OrderSide::Buy, None, OrderType::Market),
                    _ => {}
                }
            }
        }
        // Each decision fills at the next open, two increments of 0.01 against the order, and
        // the fill is reported once that bar closes.
        let bars: Vec<_> = [100.0, 100.1, 101.0, 99.0, 100.08, 100.0]
            .into_iter()
            .enumerate()
            .map(|(minute, open)| bar(minute as i64, open))
            .collect();
        let mut run = Backtest::new("Run", "SYM", Timeframe::Min1, 10_000.0);
        run.settings.slippage = Slippage::Increments(2);
        run.settings.order_size = OrderSize::Cash(1000.0);
        run.settings.liquidation_increment = 1e-6;
        let mut fills = Vec::new();
        for count in 1..=bars.len() {
            fills.extend(run.update(&mut Turns, &bars[..count], &[]));
        }
        // 100.1 + 0.02, and 1000 / (100.08 + 0.02) in steps of 1e-6, as binary arithmetic gives
        // them.
        assert_eq!(fills.len(), 4);
        assert_eq!(fills[0].price, 100.11999999999999);
        assert_eq!(fills[3].quantity, 9.990008999999999);
        let raised = StrategyAlert {
            sequence: 1,
            time: bars[1].time,
            price: fills[0].price,
            message: "Filled".into(),
        };
        for (template, expected) in [
            (
                "",
                [
                    "Buy 1 at 100.12, position 1",
                    "Sell 2 at 100.98, position -1",
                    "Buy 1 at 99.02, position 0",
                    "Buy 9.990009 at 100.10, position 9.990009",
                    "Filled",
                ],
            ),
            (
                "{{value}}",
                ["100.12", "100.98", "99.02", "100.1", "100.12"],
            ),
            (
                "{{prev_market_position}} {{prev_market_position_size}} to \
                 {{market_position}} {{market_position_size}}",
                [
                    "flat 0 to long 1",
                    "long 1 to short 1",
                    "short 1 to flat 0",
                    "flat 0 to long 9.990009",
                    "  to  ",
                ],
            ),
            (
                "{{strategy.order.action}} {{strategy.order.contracts}} {{strategy.order.price}} \
                 {{strategy.position_size}}",
                [
                    "buy 1 100.12 1",
                    "sell 2 100.98 -1",
                    "buy 1 99.02 0",
                    "buy 9.990009 100.1 9.990009",
                    "   ",
                ],
            ),
        ] {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            alert.message = template.into();
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| sink.lock().unwrap().push(event.clone()));
            let now = bars[5].time;
            engine.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &fills, now);
            let alerts = std::slice::from_ref(&raised);
            engine.strategy_alerts("run-1", "SYM", None, Timeframe::Min1, alerts, now);
            let events = delivered.lock().unwrap();
            let observed: Vec<_> = events
                .iter()
                .map(|event| {
                    let AlertEvent::TriggeredForSymbol { price, message, .. } = event else {
                        panic!("a symbol trigger");
                    };
                    (*price, message.as_str())
                })
                .collect();
            let prices = fills.iter().map(|fill| fill.price).chain([raised.price]);
            let wanted: Vec<_> = prices.map(Some).zip(expected).collect();
            assert_eq!(observed, wanted, "{template}");
        }
    }

    /// A message notifies once per bar across forming ticks and the close, or only at the close,
    /// and a rebuild neither returns replayed alerts nor alerts again on its forming bar.
    #[test]
    fn strategy_alert_frequencies_follow_forming_closed_and_rebuilt_bars() {
        struct Ticks(StrategyAlertFrequency);
        impl Strategy for Ticks {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                context.alert("Tick", self.0);
            }
        }
        let closes: [&[f64]; 7] = [
            &[100.0, 101.0],
            &[100.0, 102.0],
            &[100.0, 102.0, 103.0],
            &[100.0, 102.0, 103.0],
            &[100.0, 102.0, 103.0],
            &[100.0, 102.0, 104.0],
            &[100.0, 102.0, 104.0, 105.0],
        ];
        // Minute, price and sequence of each alert an update returns.
        type Alerts = &'static [(i64, f64, u64)];
        let per_bar: [Alerts; 7] = [
            &[(0, 100.0, 1), (1, 101.0, 2)],
            &[],
            &[(2, 103.0, 3)],
            &[],
            &[],
            &[],
            &[(3, 105.0, 4)],
        ];
        let at_close: [Alerts; 7] = [
            &[(0, 100.0, 1)],
            &[],
            &[(1, 102.0, 2)],
            &[],
            &[],
            &[],
            &[(2, 104.0, 3)],
        ];
        // Every decision: bar 1 forming at 102, closed at 102 and bar 2 forming at 103; the
        // repeat decides nothing and the rebuild returns no replayed alert.
        let every_call: [Alerts; 7] = [
            &[(0, 100.0, 1), (1, 101.0, 2)],
            &[(1, 102.0, 3)],
            &[(1, 102.0, 4), (2, 103.0, 5)],
            &[],
            &[],
            &[(2, 104.0, 6)],
            &[(2, 104.0, 7), (3, 105.0, 8)],
        ];
        for (frequency, expected) in [
            (StrategyAlertFrequency::OncePerBar, per_bar),
            (StrategyAlertFrequency::OncePerBarClose, at_close),
            (StrategyAlertFrequency::EveryCall, every_call),
        ] {
            let mut engine = Backtest::new("Ticks", "TEST", Timeframe::Min1, 10_000.0);
            engine.settings.recalculate_on_every_update = true;
            let mut strategy = Ticks(frequency);
            for (update, (closes, expected)) in closes.iter().zip(expected).enumerate() {
                // The fourth update repeats the third, and the fifth rebuilds the run on
                // changed settings.
                if update == 4 {
                    engine.settings.commission = Commission::PerOrder(1.0);
                }
                let bars: Vec<_> = (closes.iter().enumerate())
                    .map(|(minute, close)| bar(minute as i64, *close))
                    .collect();
                engine.update(&mut strategy, &bars, &[]);
                let observed: Vec<_> = (engine.new_alerts().iter())
                    .map(|alert| {
                        let minute = (alert.time - DateTime::UNIX_EPOCH).num_minutes();
                        (minute, alert.price, alert.sequence)
                    })
                    .collect();
                assert_eq!(observed, expected, "{frequency:?}, update {update}");
            }
        }
    }

    /// The tester intent contains everything a host needs to run the same decisions live.
    #[test]
    #[cfg(all(feature = "alert-engine", feature = "ui"))]
    fn a_run_started_from_the_add_alert_intent_alerts_on_its_fills() {
        use crate::model::{Alert, AlertCondition};
        use crate::services::{AlertEngine, AlertEvent};
        use crate::ui::strategy_report::{StrategyTester, StrategyTesterAction};
        use egui_kittest::{Harness, kittest::Queryable};
        use std::sync::{Arc, Mutex};
        let bars: Vec<_> = [100.0, 101.0, 102.0, 103.0, 100.0, 99.0, 98.0, 101.0, 101.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| bar(i as i64, close))
            .collect();
        let mut tester = StrategyTester::default();
        tester.select_strategy("Consecutive Up/Down").unwrap();
        let mut h = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui_state(
                |ui, (tester, actions): &mut (StrategyTester, Vec<StrategyTesterAction>)| {
                    actions.extend(tester.show(ui, "SYM", Timeframe::Min1, &bars[..8]));
                },
                (tester, Vec::new()),
            );
        h.get_by_label("Add alert").click();
        h.run();
        let StrategyTesterAction::AddAlert {
            strategy,
            inputs,
            settings,
            symbol,
            timeframe,
        } = h.state_mut().1.pop().expect("alert intent")
        else {
            panic!("alert intent");
        };
        let mut script = StrategyFactory::new().create(&strategy).unwrap();
        for (id, value) in inputs {
            script.set_input(&id, value).unwrap();
        }
        let mut run = Backtest::new(&strategy, &symbol, timeframe, settings.initial_capital);
        run.settings = settings;
        let mut alert = Alert::new(&symbol, AlertCondition::StrategyFills("run-1".into()));
        alert.timeframe = Some(timeframe);
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![alert])
            .on_trigger(move |_, event| sink.lock().unwrap().push(event.clone()));
        for count in 1..=bars.len() {
            let fills = run.update(script.as_mut(), &bars[..count], &[]);
            engine.strategy_fills(
                "run-1",
                &symbol,
                None,
                timeframe,
                &fills,
                bars[count - 1].time,
            );
        }
        let actual: Vec<_> = delivered
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                AlertEvent::TriggeredForSymbol {
                    time,
                    price,
                    message,
                    ..
                } => Some((*time, *price, message.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            actual,
            vec![
                (
                    bars[4].time,
                    Some(100.0),
                    "Buy 1 at 100.00, position 1".into()
                ),
                (
                    bars[7].time,
                    Some(101.0),
                    "Sell 2 at 101.00, position -1".into()
                ),
            ]
        );
    }

    #[test]
    #[cfg(feature = "alert-engine")]
    fn strategy_alerts_deliver_each_fill_once_even_at_the_same_timestamp() {
        use crate::model::{Alert, AlertCondition};
        use crate::services::{AlertEngine, AlertEvent};
        use std::sync::{Arc, Mutex};
        struct Reverse;
        impl Strategy for Reverse {
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                match context.bars().len() {
                    1 => {
                        context.entry("A", OrderSide::Buy, 2., OrderType::Market);
                        context.entry("B", OrderSide::Buy, 2., OrderType::Market);
                    }
                    2 => context.entry("Reverse", OrderSide::Sell, 3., OrderType::Market),
                    3 => context.exit("Flat", None, None, None),
                    _ => {}
                }
            }
        }
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
        alert.timeframe = Some(Timeframe::Min1);
        let alerts = AlertEngine::new()
            .with_alerts(vec![alert])
            .on_trigger(move |_, event| {
                sink.lock().unwrap().push(event.clone());
            });
        let mut engine = Backtest::new("Run", "SYM", Timeframe::Min1, 10_000.);
        engine.settings.pyramiding = 2;
        let bars: Vec<_> = [187.5, 187.5, 180., 175., 175.]
            .into_iter()
            .enumerate()
            .map(|(i, p)| bar(i as i64, p))
            .collect();
        let mut all = vec![];
        for count in 1..=bars.len() {
            let fills = engine.update(&mut Reverse, &bars[..count], &[]);
            alerts.strategy_fills(
                "other-run",
                "SYM",
                None,
                Timeframe::Min1,
                &fills,
                bars[count - 1].time,
            );
            alerts.strategy_fills(
                "run-1",
                "OTHER",
                None,
                Timeframe::Min1,
                &fills,
                bars[count - 1].time,
            );
            alerts.strategy_fills(
                "run-1",
                "SYM",
                None,
                Timeframe::Hour1,
                &fills,
                bars[count - 1].time,
            );
            assert_eq!(
                delivered.lock().unwrap().len(),
                all.len(),
                "other subjects do not notify"
            );
            alerts.strategy_fills(
                "run-1",
                "SYM",
                None,
                Timeframe::Min1,
                &fills,
                bars[count - 1].time,
            );
            alerts.strategy_fills(
                "run-1",
                "SYM",
                None,
                Timeframe::Min1,
                &fills,
                bars[count - 1].time,
            );
            all.extend(fills);
        }
        assert_eq!(
            all.iter()
                .map(|fill| (fill.side, fill.price, fill.quantity, fill.position))
                .collect::<Vec<_>>(),
            [
                (OrderSide::Buy, 187.5, 2., 2.),
                (OrderSide::Buy, 187.5, 2., 4.),
                (OrderSide::Sell, 180., 7., -3.),
                (OrderSide::Buy, 175., 3., 0.),
            ]
        );
        let events = delivered.lock().unwrap();
        assert_eq!(events.len(), 4);
        for (event, fill) in events.iter().zip(&all) {
            let AlertEvent::TriggeredForSymbol {
                time,
                price,
                message,
                ..
            } = event
            else {
                panic!("fill trigger");
            };
            assert_eq!((*time, *price), (fill.time, Some(fill.price)));
            assert!(!message.is_empty());
        }
        let AlertEvent::TriggeredForSymbol { message, .. } = &events[1] else {
            panic!("fill trigger");
        };
        assert_eq!(message, "Buy 2 at 187.50, position 4");
        drop(events);
        // Saving edits and rearming keep the execution watermark for the same run.
        use crate::data::inbox::Inbox;
        use crate::services::Alerts;
        let inbox = Arc::new(Inbox::default());
        for status in [
            crate::model::AlertStatus::Disabled,
            crate::model::AlertStatus::Active,
        ] {
            let mut edited = alerts.alerts()[0].clone();
            edited.name = "Renamed".into();
            edited.status = status;
            alerts.save(edited, inbox.reply(0));
            alerts.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &all, bars[4].time);
            assert_eq!(delivered.lock().unwrap().len(), 4);
        }
        let mut next = all[0].clone();
        next.sequence = 5;
        alerts.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &[next], bars[4].time);
        assert_eq!(delivered.lock().unwrap().len(), 5);
        // Fill alerts obey the same lifecycle rules, without needing a price subscription.
        use crate::model::{
            AlertFrequency, AlertStatus, NotificationSchedule, NotificationWindow, TimezoneId,
        };
        type Edit = fn(&mut Alert);
        for (edit, count) in [
            (
                (|alert: &mut Alert| alert.frequency = AlertFrequency::Once) as Edit,
                1,
            ),
            (|alert| alert.status = AlertStatus::Disabled, 0),
            (|alert| alert.expires = Some(DateTime::UNIX_EPOCH), 0),
            (
                |alert| {
                    alert.schedule = Some(Box::new(NotificationSchedule {
                        timezone: TimezoneId::utc(),
                        days: vec![chrono::Weekday::Thu],
                        windows: vec![NotificationWindow {
                            start: chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
                            end: chrono::NaiveTime::from_hms_opt(13, 0, 0).unwrap(),
                        }],
                    }))
                },
                0,
            ),
        ] {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            edit(&mut alert);
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    sink.lock().unwrap().push(event.clone());
                });
            assert!(
                engine
                    .subjects(engine.alerts()[0].id.as_ref().unwrap())
                    .is_empty()
            );
            engine.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &all, bars[4].time);
            assert_eq!(delivered.lock().unwrap().len(), count);
            // Opening the schedule must not repeat fills observed outside it.
            engine.strategy_fills(
                "run-1",
                "SYM",
                None,
                Timeframe::Min1,
                &all,
                DateTime::UNIX_EPOCH + TimeDelta::hours(12),
            );
            assert_eq!(delivered.lock().unwrap().len(), count);
        }
        for (message, expected) in [
            ("", "Buy 2 at 0.00025, position 2"),
            ("{{symbol}} {{value}}", "SYM 0.00025"),
        ] {
            let mut alert = Alert::new("SYM", AlertCondition::StrategyFills("run-1".into()));
            alert.message = message.into();
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    sink.lock().unwrap().push(event.clone());
                });
            let mut fill = all[0].clone();
            fill.price = 0.00025;
            engine.strategy_fills("run-1", "SYM", None, Timeframe::Min1, &[fill], bars[4].time);
            let events = delivered.lock().unwrap();
            let [AlertEvent::TriggeredForSymbol { message, .. }] = events.as_slice() else {
                panic!("one fill");
            };
            assert_eq!(message, expected);
        }
    }

    #[test]
    fn forming_decision_after_a_close_sees_refreshed_calculations() {
        /// Records decisions whose bars differ from the bars of the last calculation.
        #[derive(Default)]
        struct Prefix {
            prepared: usize,
            stale: Vec<(usize, usize)>,
        }
        impl Strategy for Prefix {
            fn prepare(&mut self, bars: &[Bar]) {
                self.prepared = bars.len();
            }
            fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
                if context.bars().len() != self.prepared {
                    self.stale.push((context.bars().len(), self.prepared));
                }
            }
        }
        let bars: Vec<_> = (0..3).map(|i| bar(i, 100.0 + i as f64)).collect();
        let mut engine = Backtest::new("Live", "SYM", Timeframe::Min1, 1000.0);
        engine.settings.recalculate_on_every_update = true;
        engine.settings.recalculate_on_history = true;
        let mut strategy = Prefix::default();
        for count in 1..=bars.len() {
            engine.update(&mut strategy, &bars[..count], &[]);
        }
        assert_eq!(strategy.stale, Vec::<(usize, usize)>::new());
    }
}
