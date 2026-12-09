//! A compiled script as a [`Strategy`]: its inputs become the strategy's, and each decision runs
//! the script on the bar that just closed, places the orders it called and raises the alerts that
//! hold on the bar.

use crate::runtime::Request;
use crate::runtime::data::{History, Patch};
use crate::runtime::limits::{Clock, SLICE, Stop};
use crate::runtime::orders::{OrderCall, Readings};
use crate::runtime::program::Span;
use crate::runtime::worker::{Poll, Runner};
use crate::study::{first_change, same_bar};
use crate::{Script, ScriptError};
use chrono::{DateTime, Utc};
use egui_charts::model::{Bar, OrderType, Timeframe};
use egui_charts::strategies::{Strategy, StrategyAlertFrequency, StrategyContext};
use egui_charts::studies::{InputValue, StudyData, StudyDataRequest, StudyInput};
use std::time::Duration;
use web_time::Instant;

/// A script as a [`Strategy`] for the backtester, from [`Script::strategy`].
///
/// On each decision the script runs on the bar that just closed, with the bars before it as its
/// history, and its order calls are placed on the context in the order it made them. Every
/// decision on a bar, such as one after a fill, runs the whole script on that bar again from the
/// state before it, and the last one sets the states the next bar starts from. Each alert
/// condition that holds on the bar, by the last of its calls there, raises a strategy alert with
/// its message through [`StrategyContext::alert`], at most once per bar, which
/// [`Backtest::new_alerts`](egui_charts::strategies::Backtest::new_alerts) returns in a live run.
/// A runtime error or a time or memory limit ends the strategy's orders and alerts from that bar
/// until the next run: the backtester cancels its working orders, so none fills later, and
/// withholds the run's report with the error as its reason, through [`Strategy::failure`], and
/// [`Script::last_error`] reports it at its line and column. Natively the script runs on a thread
/// of its own, as a study's does; on the web on the caller's. A decision that takes longer than
/// the 4 ms a cooperative run gives it at a time is left unfinished, through
/// [`Strategy::is_deciding`], and continues on the next poll.
pub struct ScriptStrategy {
    script: Script,
    inputs: Vec<StudyInput>,
    /// Started by the first decision; natively a worker thread.
    runner: Option<Runner>,
    /// The bars as the last decision sent them.
    bars: Vec<Bar>,
    /// The history of each `bars` declaration, as the backtester supplied it.
    histories: Vec<Option<History>>,
    /// Whether the next decision starts over from bar 0.
    reset: bool,
    /// The error or stop that ended this run's orders.
    failure: Option<ScriptError>,
    /// The calculation time of the decisions of this run or live update, against `Limits::full`.
    spent: Duration,
    /// The time of the decisions since `should_yield` last answered `true`.
    since_yield: Duration,
    /// The number of bars and the last bar's time of the decision still running.
    deciding: Option<(usize, DateTime<Utc>)>,
}

impl std::fmt::Debug for ScriptStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptStrategy")
            .field("name", &self.script.name())
            .finish_non_exhaustive()
    }
}

impl ScriptStrategy {
    pub(crate) fn new(script: &Script) -> Self {
        Self {
            script: script.clone(),
            inputs: crate::study::inputs(script),
            runner: None,
            bars: Vec::new(),
            histories: Vec::new(),
            reset: true,
            failure: None,
            spent: Duration::ZERO,
            since_yield: Duration::ZERO,
            deciding: None,
        }
    }

    /// End this run's orders with `error`, which the script reports as its last.
    fn fail(&mut self, error: ScriptError) {
        let last_error = self.script.last_error.lock();
        *last_error.unwrap_or_else(|e| e.into_inner()) = Some(error.clone());
        self.failure = Some(error);
    }
}

impl Strategy for ScriptStrategy {
    fn study_inputs(&self) -> Vec<StudyInput> {
        self.inputs.clone()
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), &'static str> {
        let input = (self.inputs.iter_mut())
            .find(|input| input.id == id)
            .ok_or("unknown strategy input")?;
        if !input.accepts(&value) {
            return Err("strategy input is outside its accepted values");
        }
        input.value = value;
        self.reset = true;
        Ok(())
    }

    /// Starts the full time limit over: the backtester passes the interval once before each run
    /// and each live update, so `Limits::full` bounds one of them rather than a live run's life.
    fn set_timeframe(&mut self, _timeframe: Timeframe) {
        self.spent = Duration::ZERO;
    }

    fn validate_inputs(&self) -> Result<(), &'static str> {
        let spec = &self.script.compiled.spec;
        let relayed = (spec.studies.iter())
            .any(|call| crate::runtime::bindings::relayed(&**call.prototype.lock()));
        if relayed {
            Err("a strategy script cannot call a study that reads lower candles or executions")
        } else {
            Ok(())
        }
    }

    /// One request per `bars` declaration, in declaration order.
    fn data_requests(&self) -> Vec<StudyDataRequest> {
        crate::runtime::data::requests(&self.script.compiled.spec, &self.inputs)
    }

    /// Keeps the histories; a changed one starts the next decision over from bar 0.
    fn set_data(&mut self, data: &[StudyData<'_>]) {
        let declared = self.script.compiled.spec.histories.len();
        let histories: Vec<_> = (0..declared)
            .map(|at| {
                data.get(at).map(|data| History {
                    bars: data.bars.to_vec(),
                    clock: data.clock.clone(),
                    timeframe: data.timeframe,
                    chart: data.chart.clone(),
                    instrument: data.instrument.cloned(),
                })
            })
            .collect();
        let same = |held: &Option<History>, new: &Option<History>| match (held, new) {
            (Some(held), Some(new)) => {
                held.bars.len() == new.bars.len()
                    && (held.bars.iter().zip(&new.bars)).all(|(held, new)| same_bar(held, new))
                    && held.clock == new.clock
                    && held.timeframe == new.timeframe
                    && held.chart == new.chart
            }
            (held, new) => held.is_none() && new.is_none(),
        };
        let changed = histories.len() != self.histories.len()
            || (self.histories.iter().zip(&histories)).any(|(held, new)| !same(held, new));
        if changed {
            self.histories = histories;
            self.reset = true;
        }
    }

    fn prepare(&mut self, _bars: &[Bar]) {
        // A cancelled run can leave the worker mid-decision; this run starts on a fresh one.
        if self.deciding.take().is_some() {
            self.runner = None;
        }
        self.reset = true;
        self.bars.clear();
        self.failure = None;
        self.spent = Duration::ZERO;
        self.since_yield = Duration::ZERO;
        let last_error = self.script.last_error.lock();
        *last_error.unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Does nothing: each decision finds the bars that changed since the last one, and
    /// preparing again would reset the states the script keeps.
    fn prepare_update(&mut self, _bars: &[Bar]) {}

    fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
        let started = Instant::now();
        let bars = context.bars();
        if bars.is_empty() || self.failure.is_some() {
            self.deciding = None;
            return;
        }
        let last = bars.len() - 1;
        let decision = (bars.len(), bars[last].time);
        // What is left of this poll's slice, once the decisions since the last yield are spent.
        let budget = |since_yield: Duration| SLICE.saturating_sub(since_yield + started.elapsed());
        let poll = match (self.deciding, &mut self.runner) {
            (Some(deciding), Some(runner)) if deciding == decision => {
                runner.wait(budget(self.since_yield))
            }
            _ => {
                if self.deciding.take().is_some() {
                    // Another decision than the one running: drop it and start over.
                    self.runner = None;
                    self.reset = true;
                }
                match self.start(context) {
                    Some(Poll::Running(_)) => {
                        let budget = budget(self.since_yield);
                        let runner = self.runner.as_mut().expect("a started runner");
                        runner.wait(budget)
                    }
                    Some(done) => done,
                    None => return,
                }
            }
        };
        self.since_yield += started.elapsed();
        let outcome = match poll {
            Poll::Running(_) => {
                self.deciding = Some(decision);
                // The run yields now.
                self.since_yield = Duration::ZERO;
                return;
            }
            Poll::Done(outcome) => {
                self.deciding = None;
                *outcome
            }
        };
        match outcome.result {
            Ok(took) => self.spent += took,
            Err(stop) => return self.fail(stop),
        }
        if let Some(error) = outcome.error {
            return self.fail(error);
        }
        self.place(context, outcome.orders, &outcome.rows);
    }

    fn is_deciding(&self) -> bool {
        self.deciding.is_some()
    }

    fn should_yield(&mut self) -> bool {
        let due = self.since_yield >= SLICE;
        if due {
            self.since_yield = Duration::ZERO;
        }
        due
    }

    fn failure(&self) -> Option<String> {
        self.failure.as_ref().map(ToString::to_string)
    }
}

impl ScriptStrategy {
    /// Sends the decision on `context`'s bars to the script, or ends this run's orders when the
    /// full time limit is spent.
    fn start(&mut self, context: &StrategyContext<'_>) -> Option<Poll> {
        let bars = context.bars();
        let last = bars.len() - 1;
        let limits = self.script.limits;
        if self.spent >= limits.full {
            let message = Clock::start(limits).message(Stop::Full);
            self.fail(ScriptError::at(message, Span::default(), Some(last)));
            return None;
        }
        // Within a run the backtester appends bars or changes the last, so the last two bars
        // sent tell what changed. An unchanged history reruns the last bar.
        let from = if self.reset {
            0
        } else {
            let start = self.bars.len().saturating_sub(2);
            first_change(&self.bars, bars, start, same_bar)
                .unwrap_or(bars.len())
                .min(last)
        };
        let compiled = &self.script.compiled;
        let runner = self.runner.get_or_insert_with(|| {
            Runner::new(
                "script strategy",
                compiled.clone(),
                compiled.spec.clone(),
                compiled.series_spans.clone(),
                compiled.history_spans.clone(),
                limits,
            )
        });
        let request = Request {
            from,
            bars: bars[from..].to_vec(),
            fed: None,
            // A request without a reset keeps the histories the worker holds.
            histories: (self.histories.iter())
                .map(|history| {
                    self.reset.then(|| Patch {
                        from: 0,
                        history: history.clone(),
                    })
                })
                .collect(),
            inputs: self
                .inputs
                .iter()
                .map(|input| input.value.clone())
                .collect(),
            reset: self.reset,
            profile: false,
            decision: Some(Readings {
                position: context.position(),
                equity: context.equity(),
                price: context.price(),
                after_fill: context.is_after_fill(),
                forming: context.is_forming_bar(),
            }),
            chart: Default::default(),
            native: Vec::new(),
        };
        let poll = runner.send(request);
        self.reset = false;
        self.bars.truncate(from);
        self.bars.extend_from_slice(&bars[from..]);
        Some(poll)
    }

    /// Places the order calls of a finished decision and raises the alerts that hold on its bar,
    /// as its `rows` end.
    fn place(&self, context: &mut StrategyContext<'_>, orders: Vec<OrderCall>, rows: &[f64]) {
        for call in orders {
            match call {
                OrderCall::Entry {
                    id,
                    side,
                    qty,
                    limit,
                    stop,
                } => {
                    let order = match (limit, stop) {
                        (None, None) => OrderType::Market,
                        (Some(limit), None) => OrderType::Limit(limit),
                        (None, Some(stop)) => OrderType::Stop(stop),
                        (Some(limit), Some(stop)) => OrderType::StopLimit { stop, limit },
                    };
                    context.entry(id, side, qty, order);
                }
                OrderCall::Exit {
                    id,
                    qty,
                    profit,
                    loss,
                } => context.exit(id, qty, profit, loss),
                OrderCall::Relative {
                    id,
                    side,
                    profit,
                    loss,
                } => context.exit_relative(id, side, profit, loss),
                OrderCall::Trailing {
                    id,
                    side,
                    loss,
                    activation,
                    offset,
                } => context.exit_trailing(id, side, loss, activation, offset),
                OrderCall::Cancel { id } => context.cancel(&id),
            }
        }
        // The decided bar's row ends the outcome: its plots, then a 1 for each alert condition
        // whose last call on the bar gave true, 0 for false and NaN where none ran.
        let spec = &self.script.compiled.spec;
        if let Some(at) = rows.len().checked_sub(spec.width()) {
            let conditions = &rows[at + spec.plots.len()..][..spec.alerts.len()];
            for (alert, &holds) in spec.alerts.iter().zip(conditions) {
                if holds == 1.0 {
                    let message = alert.message.as_deref().unwrap_or(&alert.name);
                    context.alert(message, StrategyAlertFrequency::OncePerBar);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_charts::strategies::Backtest;
    use egui_charts::studies::IndicatorFactory;

    #[test]
    fn live_updates_restart_the_full_time_limit() {
        let script = Script::compile(
            "Test",
            "entry(\"Long\", \"long\");",
            &IndicatorFactory::new(),
        )
        .unwrap();
        let mut strategy = script.strategy();
        let mut live = Backtest::new("Test", "TEST", Timeframe::Min1, 10_000.0);
        let bars: Vec<_> = (0..3)
            .map(|minute| {
                let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(minute);
                Bar::from_value(time, 100.0)
            })
            .collect();
        live.update(&mut strategy, &bars[..2], &[]);
        // An exhausted prior budget must not stop the next update's decision.
        strategy.spent = script.limits.full;
        live.update(&mut strategy, &bars, &[]);
        assert_eq!(script.last_error(), None);
        assert_eq!(live.report().unwrap().unavailable, None);
    }
}
