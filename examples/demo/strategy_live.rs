//! Host-owned live runs, one for each saved strategy alert and one for the Forward test. Each is
//! fed by the displayed chart, or by its own copy of the synthetic source while the chart shows
//! another symbol, interval or session, and delivers through the alert service. The demo saves
//! what each run started from, so the runs resume when it opens again.

use super::live::LiveFeed;
use super::study_editor::SampleStudyEditor;
use super::{DemoApp, DemoSymbol, SeriesId, SessionType};
use egui_charts::model::{
    Alert, AlertCondition, AlertFrequency, AlertId, AlertStatus, BarClock, CustomAlertEvent,
    OrderSide, OrderType, Timeframe,
};
use egui_charts::strategies::{
    Backtest, BacktestSettings, OrderTag, Strategy, StrategyAlertFrequency, StrategyContext,
    StrategyFactory,
};
use egui_charts::studies::InputValue;

/// Ends the id of a run in the name of its custom event source, which raises an alert call each
/// time the run's position turns, and in the id of that source's alert.
const TURNS: &str = ": turns";

struct Momentum;

impl Strategy for Momentum {
    fn on_bar(&mut self, context: &mut StrategyContext<'_>) {
        if context.is_after_fill() {
            return;
        }
        let [.., previous, bar] = context.bars() else {
            return;
        };
        if bar.close > previous.close && context.position() <= 0.0 {
            let tag = OrderTag::new("Long")
                .with_comment("Up close")
                .with_alert_message("Momentum buys after an up close");
            context.entry(tag, OrderSide::Buy, None, OrderType::Market);
        } else if bar.close < previous.close && context.position() >= 0.0 {
            let tag = OrderTag::new("Short")
                .with_comment("Down close")
                .with_alert_message("Momentum sells after a down close");
            context.entry(tag, OrderSide::Sell, None, OrderType::Market);
        } else if bar.close == previous.close {
            // At the close only, so a forming bar touching the previous close cannot alert on
            // every tick.
            context.alert(
                format!("Momentum paused at {}", bar.close),
                StrategyAlertFrequency::OncePerBarClose,
            );
        }
    }
}

/// A live run, the strategy instance that continues it, and the id its alerts name.
pub(super) struct LiveStrategy {
    pub(super) run: Backtest,
    pub(super) id: String,
    script: Box<dyn Strategy>,
    /// The run's own copy of the synthetic source, in the view the chart had when the run
    /// started. It feeds the run while the chart shows another symbol, interval or session.
    feed: LiveFeed,
    /// The bar clock, extended-hours flag and session of the chart when the run started.
    clock: BarClock,
    extended_hours: bool,
    session: SessionType,
    /// The tester's Forward test, whose report the tester shows while it runs. At most one.
    forward_test: bool,
    /// Cancelling the pending Add alert dialog stops this run. At most one run awaits.
    awaiting_alert: bool,
    /// The strategy the run continues, as the demo saves it.
    strategy: SavedStrategy,
    /// The chart's price conversion when the run started.
    conversion: Option<String>,
    /// The open of the newest bar the run has computed, which the chart must reach before the run
    /// takes its bars. `None` for a resumed run until it has run silently through the history its
    /// own source holds.
    computed_to: Option<chrono::DateTime<chrono::Utc>>,
}

/// A live run as the demo saves it, so that it resumes in the next session. Only what the run
/// started from is kept: it is computed again on the history its source then holds, and none of
/// that history notifies.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SavedLiveRun {
    /// The id its alerts name.
    id: String,
    /// The name the alert dialog lists it by, such as "Consecutive Up/Down live".
    name: String,
    strategy: SavedStrategy,
    symbol: String,
    timeframe: Timeframe,
    /// The settings it runs with, from the first bar it primed on and without an end.
    settings: BacktestSettings,
    instrument_currency: Option<String>,
    /// The bar clock, extended-hours flag, session and price conversion of the chart it started
    /// on.
    clock: BarClock,
    extended_hours: bool,
    session: SavedSession,
    conversion: Option<String>,
}

/// The strategy a live run continues.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum SavedStrategy {
    /// The Forward test's momentum strategy.
    Momentum,
    /// A strategy of the tester's catalogue, with every input as the run started.
    Catalogue {
        name: String,
        inputs: Vec<(String, InputValue)>,
    },
    /// A saved strategy script, with its text as the run started, so that later edits leave the
    /// run as it is.
    Script {
        title: String,
        source: String,
        inputs: Vec<(String, InputValue)>,
    },
}

impl SavedStrategy {
    /// A new instance of this strategy with its saved inputs, taken from the tester's
    /// `catalogue` when it is one of its strategies.
    fn create(&self, catalogue: &StrategyFactory) -> Result<Box<dyn Strategy>, String> {
        let (mut strategy, inputs) = match self {
            Self::Momentum => return Ok(Box::new(Momentum)),
            Self::Catalogue { name, inputs } => {
                let strategy = catalogue.create(name);
                let strategy = strategy.ok_or_else(|| format!("{name} is no longer available"))?;
                (strategy, inputs)
            }
            Self::Script {
                title,
                source,
                inputs,
            } => (SampleStudyEditor::compile_strategy(title, source)?, inputs),
        };
        for (input, value) in inputs {
            if let Err(error) = strategy.set_input(input, value.clone()) {
                return Err(format!("its input {input} is refused ({error})"));
            }
        }
        Ok(strategy)
    }
}

/// A [`SessionType`] as a saved run records it.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum SavedSession {
    Regular,
    Extended,
    Overnight,
    Full,
}

impl From<SessionType> for SavedSession {
    fn from(session: SessionType) -> Self {
        match session {
            SessionType::RTH => Self::Regular,
            SessionType::ETH => Self::Extended,
            SessionType::Overnight => Self::Overnight,
            SessionType::Full24x7 => Self::Full,
        }
    }
}

impl From<SavedSession> for SessionType {
    fn from(session: SavedSession) -> Self {
        match session {
            SavedSession::Regular => Self::RTH,
            SavedSession::Extended => Self::ETH,
            SavedSession::Overnight => Self::Overnight,
            SavedSession::Full => Self::Full24x7,
        }
    }
}

/// `base`, or the first of `"{base} 2"`, `"{base} 3"` and so on that is not `taken`.
fn unique(base: String, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.clone();
    let mut n = 1;
    while taken(&name) {
        n += 1;
        name = format!("{base} {n}");
    }
    name
}

impl DemoApp {
    /// Runs the demo's momentum strategy as the Forward test, with the tester's settings and its
    /// own two alerts, replacing an earlier Forward test.
    pub(super) fn start_live_strategy(&mut self) {
        self.stop_forward_test();
        let settings = self.strategy_report.settings().clone();
        let Some(id) = self.start_live_run(
            format!("Live momentum {}", chrono::Utc::now().to_rfc3339()),
            "Live momentum (synthetic data)".into(),
            settings,
            Box::new(Momentum),
            true,
            SavedStrategy::Momentum,
        ) else {
            return;
        };
        let (symbol, timeframe) = match self.live_strategies.last() {
            Some(live) => (live.run.symbol.clone(), live.run.timeframe),
            None => return,
        };

        // The run's fills and its alert calls. Both are named after the run, so the alerts of a
        // run that ended never fire again.
        let turns = format!("{id}{TURNS}");
        self.alert_host
            .engine()
            .connect_custom_events(turns.clone());
        for (key, condition, name) in [
            (
                id.clone(),
                AlertCondition::StrategyFills(id.clone()),
                "Live strategy fills",
            ),
            (
                turns.clone(),
                AlertCondition::CustomEvents(turns),
                "Live strategy turns",
            ),
        ] {
            let mut alert = Alert::new(&symbol, condition);
            alert.id = Some(AlertId(key));
            alert.name = name.into();
            alert.timeframe = Some(timeframe);
            self.alerts.save(alert);
        }
    }

    /// Primes on the latest 121 chart bars and continues without an end, beside the other live
    /// runs. Numbers the id and the name when another run has them, and returns the id, or `None`
    /// when the chart has no bars.
    fn start_live_run(
        &mut self,
        id: String,
        name: String,
        settings: BacktestSettings,
        mut script: Box<dyn Strategy>,
        forward_test: bool,
        strategy: SavedStrategy,
    ) -> Option<String> {
        let bars = self.chart.bars(SeriesId::MAIN);
        let first = bars.get(bars.len().saturating_sub(121))?;
        // The alert dialog lists runs by name, and alerts find their run by id.
        let id = unique(id, |id| {
            self.live_strategies.iter().any(|live| live.id == id)
        });
        let name = unique(name, |name| {
            self.live_strategies
                .iter()
                .any(|live| live.run.name == name)
        });
        let mut run = Backtest::new(
            &name,
            self.chart.symbol(),
            self.state.timeframe,
            settings.initial_capital,
        );
        run.settings = settings;
        // A live run primes on the latest 121 bars and runs on without an end.
        run.settings.start_time = Some(first.time);
        run.settings.end_time = None;
        run.instrument_currency = self
            .chart
            .instrument()
            .and_then(|instrument| instrument.currency.clone());
        run.exchange_rates = super::strategy::exchange_rates(run.exchange_rate_request().as_ref());
        let source = &bars[bars.partition_point(|bar| bar.time < first.time)..];
        // Prime history before any alert watches the run, so only subsequent executions notify.
        run.update(script.as_mut(), source, &[]);
        let computed_to = source.last().map(|bar| bar.time);
        let session = self.timeframe_toolbar.state.session_type;
        if forward_test {
            self.strategy_session = session;
            self.strategy_trade = None;
        }
        self.live_strategies.push(LiveStrategy {
            run,
            id: id.clone(),
            script,
            feed: self.live.detached(&self.chart),
            clock: self.chart.bar_clock(),
            extended_hours: self.chart.extended_hours(),
            session,
            forward_test,
            awaiting_alert: false,
            strategy,
            conversion: self.chart.conversion().map(str::to_owned),
            computed_to,
        });
        self.update_live_strategy();
        Some(id)
    }

    /// Runs the tester's strategy live and opens its fill-alert dialog; Cancel stops the run.
    pub(super) fn add_strategy_alert(
        &mut self,
        strategy: &str,
        inputs: Vec<(String, InputValue)>,
        settings: BacktestSettings,
    ) {
        if self.replay.is_some() {
            self.notify("Stop replay to add a strategy alert");
            return;
        }
        // The demo's tester uses this factory, so its names resolve here.
        let Some(mut script) = self.sample_study.strategy_factory().create(strategy) else {
            return;
        };
        for (input, value) in &inputs {
            if let Err(error) = script.set_input(input, value.clone()) {
                self.notify(format!("{strategy}: {error}"));
                return;
            }
        }
        // A script's run keeps the text it starts with, so later edits leave the run as it is.
        let definition = match self.sample_study.strategy_source(strategy) {
            Some(source) => SavedStrategy::Script {
                title: strategy.to_owned(),
                source,
                inputs,
            },
            None => SavedStrategy::Catalogue {
                name: strategy.to_owned(),
                inputs,
            },
        };
        // The run of a dialog this one replaces never got its alert.
        self.strategy_alert_closed(None);
        let Some(id) = self.start_live_run(
            format!("{strategy} {}", chrono::Utc::now().to_rfc3339()),
            format!("{strategy} live"),
            settings,
            script,
            false,
            definition,
        ) else {
            return;
        };
        self.open_alert(None);
        if !self.alert_dialog.is_open {
            self.stop_live_run(&id);
            return;
        }
        self.alert_dialog.alert.condition = AlertCondition::StrategyFills(id.clone());
        self.alert_dialog.alert.frequency = AlertFrequency::EveryTime;
        if let Some(live) = self.live_strategies.iter_mut().find(|live| live.id == id) {
            live.awaiting_alert = true;
        }
    }

    /// Ends the pending Add alert dialog's wait, stopping its run unless the alert `saved` from
    /// that dialog watches the run. A run whose dialog was cancelled, or whose alert was switched
    /// to another source, has no alert to deliver to.
    pub(super) fn strategy_alert_closed(&mut self, saved: Option<&AlertCondition>) {
        let Some(live) = self
            .live_strategies
            .iter_mut()
            .find(|live| live.awaiting_alert)
        else {
            return;
        };
        live.awaiting_alert = false;
        let id = live.id.clone();
        if !matches!(saved, Some(AlertCondition::StrategyFills(run)) if *run == id) {
            self.stop_live_run(&id);
        }
    }

    /// Stops every live run and disables their alerts.
    pub(super) fn stop_live_strategy(&mut self) {
        let ids: Vec<_> = self
            .live_strategies
            .iter()
            .map(|live| live.id.clone())
            .collect();
        for id in ids {
            self.stop_live_run(&id);
        }
    }

    /// Stops the Forward test, if one runs, and disables its alerts. Alert runs keep running.
    pub(super) fn stop_forward_test(&mut self) {
        if let Some(id) = (self.live_strategies.iter())
            .find(|live| live.forward_test)
            .map(|live| live.id.clone())
        {
            self.stop_live_run(&id);
        }
    }

    /// Whether the tester's Forward test is running.
    pub(super) fn forward_testing(&self) -> bool {
        self.live_strategies.iter().any(|live| live.forward_test)
    }

    /// Stops the run `id` and disables the alerts that watch its fills or turns.
    fn stop_live_run(&mut self, id: &str) {
        let Some(index) = self.live_strategies.iter().position(|live| live.id == id) else {
            return;
        };
        self.live_strategies.remove(index);
        let turns = format!("{id}{TURNS}");
        for mut alert in self.alert_host.engine().alerts() {
            let watches = alert
                .id
                .as_ref()
                .is_some_and(|key| key.0 == id || key.0 == turns)
                || match &alert.condition {
                    AlertCondition::StrategyFills(run) => run == id,
                    AlertCondition::CustomEvents(source) => *source == turns,
                    _ => false,
                };
            if watches {
                alert.status = AlertStatus::Disabled;
                self.alerts.save(alert);
            }
        }
    }

    /// The live runs to resume in the next session, in the order they started: the Forward test,
    /// which has its own Stop button, and each run an alert watches, even a disabled or fired one.
    /// A run without an alert, as while its Add alert dialog is open or after its alerts were
    /// removed, is left out: nothing would deliver from it and no control would stop it.
    pub(super) fn saved_live_runs(&self) -> Vec<SavedLiveRun> {
        let alerts = self.alert_host.engine().alerts();
        (self.live_strategies.iter())
            .filter(|live| {
                let fills = AlertCondition::StrategyFills(live.id.clone());
                live.forward_test || alerts.iter().any(|alert| alert.condition == fills)
            })
            .map(|live| SavedLiveRun {
                id: live.id.clone(),
                name: live.run.name.clone(),
                strategy: live.strategy.clone(),
                symbol: live.run.symbol.clone(),
                timeframe: live.run.timeframe,
                settings: live.run.settings.clone(),
                instrument_currency: live.run.instrument_currency.clone(),
                clock: live.clock.clone(),
                extended_hours: live.extended_hours,
                session: live.session.into(),
                conversion: live.conversion.clone(),
            })
            .collect()
    }

    /// Resumes the `runs` an earlier session saved, each on its own source and in the view it
    /// started in. Then disables the restored strategy alerts that no resumed run feeds and says
    /// why, since nothing would deliver to them and they would read as active without firing.
    pub(super) fn restore_live_strategies(&mut self, runs: Vec<SavedLiveRun>) {
        let catalogue = self.sample_study.strategy_factory();
        let mut failed = Vec::new();
        for saved in runs {
            if self.live_strategies.iter().any(|live| live.id == saved.id) {
                continue;
            }
            let script = match saved.strategy.create(&catalogue) {
                Ok(script) => script,
                Err(error) => {
                    self.notify(format!(
                        "{} could not resume: {error}. Its alerts were stopped; add them again \
                         from the strategy tester.",
                        saved.name
                    ));
                    failed.push(saved.id);
                    continue;
                }
            };
            // Restored alerts follow a renamed contract, so its runs do too.
            let symbol = DemoSymbol::current(&saved.symbol);
            let mut run = Backtest::new(
                &saved.name,
                &symbol,
                saved.timeframe,
                saved.settings.initial_capital,
            );
            run.settings = saved.settings;
            run.instrument_currency = saved.instrument_currency;
            run.exchange_rates =
                super::strategy::exchange_rates(run.exchange_rate_request().as_ref());
            let session = saved.session.into();
            let forward_test = matches!(saved.strategy, SavedStrategy::Momentum);
            if forward_test {
                // The source of its turns alert, which only the running session connects.
                self.alert_host
                    .engine()
                    .connect_custom_events(format!("{}{TURNS}", saved.id));
                self.strategy_session = session;
            }
            let conversion = saved.conversion.as_deref();
            let feed = self.live.detached_for(&symbol, session, conversion);
            self.live_strategies.push(LiveStrategy {
                run,
                id: saved.id,
                script,
                feed,
                clock: saved.clock,
                extended_hours: saved.extended_hours,
                session,
                forward_test,
                awaiting_alert: false,
                strategy: saved.strategy,
                conversion: saved.conversion,
                computed_to: None,
            });
        }
        // Alerts of runs saved before runs were kept, or that could not resume.
        let mut stopped = 0;
        for mut alert in self.alert_host.engine().alerts() {
            let run = match &alert.condition {
                AlertCondition::StrategyFills(run) => run.as_str(),
                AlertCondition::CustomEvents(source) => match source.strip_suffix(TURNS) {
                    Some(run) => run,
                    None => continue,
                },
                _ => continue,
            };
            if alert.status != AlertStatus::Active
                || self.live_strategies.iter().any(|live| live.id == run)
            {
                continue;
            }
            // A run that could not resume already said so.
            if !failed.iter().any(|id| id == run) {
                stopped += 1;
            }
            alert.status = AlertStatus::Disabled;
            self.alerts.save(alert);
        }
        match stopped {
            0 => {}
            1 => self.notify(
                "A strategy alert was stopped: its live run ended when the demo closed. \
                 Add it again from the strategy tester.",
            ),
            n => self.notify(format!(
                "{n} strategy alerts were stopped: their live runs ended when the demo closed. \
                 Add them again from the strategy tester."
            )),
        }
    }

    /// Advances each live run's own source in the steps and pause of the displayed feed, so it
    /// generates the executions its chart would have shown.
    pub(super) fn advance_live_strategy_source(&self, now: chrono::DateTime<chrono::Utc>) {
        for live in &self.live_strategies {
            live.feed.set_paused(self.live.paused());
            live.feed.advance(now);
        }
    }

    pub(super) fn update_live_strategy(&mut self) {
        if self.replay.is_some() {
            return;
        }
        let mut report_changed = false;
        for live in &mut self.live_strategies {
            let LiveStrategy {
                run,
                id,
                script,
                feed,
                clock,
                extended_hours,
                session,
                forward_test,
                computed_to,
                ..
            } = live;
            let resumed = computed_to.is_none();
            if resumed && feed.loading() {
                continue;
            }
            let chart_bars = self.chart.bars(SeriesId::MAIN);
            // A resumed run first computes the history its own source holds. The chart of a
            // reopened demo can lag behind a run while its history loads, and on a history that
            // ends earlier the run would deliver the rest again as new.
            let shown = !resumed
                && self.chart.symbol() == run.symbol
                && self.chart.timeframe() == Some(run.timeframe)
                && self.timeframe_toolbar.state.session_type == *session
                && chart_bars.last().map(|bar| bar.time) >= *computed_to;
            // Away from its chart, the run continues on its own source in the view it started on.
            // shortcut: resamples that history every frame while away, once per run; cache it by
            // the source's clock if a profile shows the cost.
            let own;
            let (bars, exchange) = if shown {
                (
                    chart_bars,
                    self.chart
                        .instrument()
                        .and_then(|instrument| instrument.exchange.clone()),
                )
            } else {
                own = feed.snapshot(run.timeframe, clock.clone(), *extended_hours);
                (own.as_slice(), feed.instrument().exchange)
            };
            let source = &bars[bars.partition_point(|bar| {
                run.settings
                    .start_time
                    .is_some_and(|start| bar.time < start)
            })..];
            let Some(last) = source.last() else {
                continue;
            };
            *computed_to = Some(last.time);
            let fills = run.update(script.as_mut(), source, &[]);
            if resumed {
                // None of the fills and alert calls of that history notifies again.
                continue;
            }
            let exchange = exchange.as_deref();
            let now = chrono::Utc::now();
            let engine = self.alert_host.engine();
            engine.strategy_fills(id, &run.symbol, exchange, run.timeframe, &fills, now);
            engine.strategy_alerts(
                id,
                &run.symbol,
                exchange,
                run.timeframe,
                run.new_alerts(),
                now,
            );
            let turns: Vec<_> = fills
                .iter()
                .filter_map(|fill| {
                    let before = fill.position
                        - match fill.side {
                            OrderSide::Buy => fill.quantity,
                            OrderSide::Sell => -fill.quantity,
                        };
                    let side = match fill.position {
                        position if position > 0.0 && before <= 0.0 => "long",
                        position if position < 0.0 && before >= 0.0 => "short",
                        _ => return None,
                    };
                    let mut event = CustomAlertEvent::new(
                        fill.sequence,
                        fill.time,
                        format!("Momentum turned {side} at {}", fill.price_text()),
                    );
                    event.price = Some(fill.price);
                    Some(event)
                })
                .collect();
            let raised = format!("{id}{TURNS}");
            engine.custom_events(&raised, &run.symbol, exchange, run.timeframe, &turns, now);
            // Only the Forward test reports in the tester; alert runs deliver through their alerts.
            if *forward_test && self.strategy_report.report() != run.report() {
                self.strategy_report
                    .set_report(run.report().cloned(), source);
                report_changed = true;
            }
        }
        if report_changed {
            self.refresh_strategy_signals();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{AppStorage, ui_click, ui_frame};
    use super::*;
    use egui_charts::model::{Bar, BarClock, StrategyEvents, Timeframe};
    use egui_charts::strategies::{Commission, Slippage, StrategyFactory};

    /// Clicks the one text `label` that a frame of the strategy panel and the dialogs shows.
    fn click(app: &mut DemoApp, ctx: &egui::Context, label: &str) {
        let size = egui::vec2(1440.0, 900.0);
        let bg = app.theme.ui.panel_bg;
        let mut draw = |ui: &mut egui::Ui| {
            app.show_strategy_report(ui, bg);
            app.show_dialogs(ui.ctx());
        };
        for _ in 0..3 {
            ui_frame(ctx, size, vec![], &mut draw);
        }
        let found: Vec<_> = ui_frame(ctx, size, vec![], &mut draw)
            .into_iter()
            .filter(|(text, _)| text == label)
            .collect();
        let [(_, rect)] = found.as_slice() else {
            panic!("{label}: {found:?}");
        };
        ui_click(ctx, size, rect.center(), &mut draw);
    }

    /// Draws one frame of the chart.
    fn show_chart(app: &mut DemoApp, ctx: &egui::Context) {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.chart.show(ui);
            },
        )
        .drop_without_applying_deltas();
    }

    /// Draws four frames of the chart with every pending feed update applied, as the running demo
    /// does between two steps of the synthetic clock.
    fn draw_chart(app: &mut DemoApp, ctx: &egui::Context) {
        for _ in 0..4 {
            super::super::tests::finish_feed(&app.live);
            show_chart(app, ctx);
        }
    }

    /// Starts the demo again at `at` from what `storage` holds.
    fn reopen(
        ctx: &egui::Context,
        storage: &AppStorage,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Box<DemoApp> {
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(storage);
        DemoApp::new_at(&cc, at, true)
    }

    #[test]
    fn tester_add_alert_runs_the_strategy_live_and_alerts_on_its_fills() {
        let ctx = egui::Context::default();
        let start = "2026-10-27T19:29:50Z".parse().unwrap();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            start,
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        let snapshot = |app: &DemoApp| {
            app.live.snapshot(
                Timeframe::Min1,
                BarClock::new(Timeframe::Min1),
                app.chart.extended_hours(),
            )
        };
        app.chart.set_data(SeriesId::MAIN, snapshot(&app));
        app.chart.set_feed_paused(true);
        app.run_sample_backtest();
        let mut settings = app.strategy_report.settings().clone();
        settings.commission = Commission::PerOrder(2.5);
        settings.pyramiding = 2;
        app.strategy_report.set_settings(settings.clone()).unwrap();
        // One close decides; pyramiding also distinguishes this strategy from Momentum.
        app.strategy_report
            .set_input("length", InputValue::Length(1))
            .unwrap();

        // A fill alert needs live data, so replay cannot start its run.
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
        click(&mut app, &ctx, "Add alert");
        assert!(
            !app.alert_dialog.is_open,
            "replay cannot start a live strategy alert"
        );
        assert!(app.live_strategies.is_empty());
        assert!(app.alert_host.engine().alerts().is_empty());
        app.stop_replay();
        app.chart.set_data(SeriesId::MAIN, snapshot(&app));
        app.chart.set_feed_paused(true);

        click(&mut app, &ctx, "Add alert");
        assert!(app.alert_dialog.is_open, "Add alert opens the alert dialog");
        assert_eq!(app.live_strategies.len(), 1);
        click(&mut app, &ctx, "Cancel");
        assert!(!app.alert_dialog.is_open);
        assert!(
            app.live_strategies.is_empty(),
            "a cancelled dialog stops the run"
        );
        assert!(app.alert_host.engine().alerts().is_empty());

        click(&mut app, &ctx, "Add alert");
        let id = app.live_strategies[0].id.clone();
        assert_eq!(
            app.alert_dialog.strategy_runs,
            vec![(id.clone(), "Consecutive Up/Down live".to_owned())]
        );
        assert_eq!(
            app.alert_dialog.alert.condition,
            AlertCondition::StrategyFills(id.clone())
        );
        assert_eq!(app.alert_dialog.alert.frequency, AlertFrequency::EveryTime);
        click(&mut app, &ctx, "Order fills and alert calls");
        click(&mut app, &ctx, "Order fills only");
        click(&mut app, &ctx, "Save alert");
        assert!(!app.alert_dialog.is_open);
        assert_eq!(app.live_strategies.len(), 1, "a saved alert keeps its run");
        let [saved] = <[Alert; 1]>::try_from(app.alert_host.engine().alerts()).unwrap();
        assert_eq!(saved.condition, AlertCondition::StrategyFills(id.clone()));
        assert_eq!(saved.strategy_events, StrategyEvents::Fills);
        assert_eq!(saved.status, AlertStatus::Active);

        let run = &app.live_strategies[0].run;
        settings.start_time = run.settings.start_time;
        settings.end_time = None;
        assert_eq!(run.settings, settings);
        assert_eq!(run.symbol, app.chart.symbol());
        assert_eq!(Some(run.timeframe), app.chart.timeframe());
        let mut reference = Backtest::new(
            &run.name,
            &run.symbol,
            run.timeframe,
            run.settings.initial_capital,
        );
        reference.settings = run.settings.clone();
        reference.instrument_currency = run.instrument_currency.clone();
        let from = reference.settings.start_time.unwrap();
        let source = |bars: &[Bar]| bars[bars.partition_point(|bar| bar.time < from)..].to_vec();
        let mut script = StrategyFactory::new()
            .create("Consecutive Up/Down")
            .unwrap();
        script.set_input("length", InputValue::Length(1)).unwrap();
        // Primed on the bars the run primed on; that batch never notifies.
        reference.update(
            script.as_mut(),
            &source(app.chart.bars(SeriesId::MAIN)),
            &[],
        );
        // Editing the tester after Save leaves the live snapshot's inputs and settings intact.
        app.strategy_report
            .set_input("length", InputValue::Length(3))
            .unwrap();
        settings.commission = Commission::PerOrder(0.0);
        app.strategy_report.set_settings(settings).unwrap();
        let mut fills = Vec::new();
        for second in (10..=600).step_by(10) {
            app.advance_sample_to(start + chrono::TimeDelta::seconds(second));
            let bars = snapshot(&app);
            fills.extend(reference.update(script.as_mut(), &source(&bars), &[]));
            app.chart.set_data(SeriesId::MAIN, bars);
            app.update_live_strategy();
            app.alerts.poll(&ctx, &mut app.toasts);
        }
        assert!(!fills.is_empty(), "ten minutes of bars must fill orders");
        let triggers: Vec<_> = app
            .alerts
            .log()
            .iter()
            .filter(|trigger| Some(&trigger.id) == saved.id.as_ref())
            .collect();
        assert_eq!(triggers.len(), fills.len());
        for (trigger, fill) in triggers.iter().zip(&fills) {
            assert_eq!((trigger.time, trigger.price), (fill.time, Some(fill.price)));
            let side = match fill.side {
                OrderSide::Buy => "Buy ",
                OrderSide::Sell => "Sell ",
            };
            assert!(trigger.message.starts_with(side), "{}", trigger.message);
        }
        app.stop_live_strategy();
        assert_eq!(
            app.alert_host.engine().alerts()[0].status,
            AlertStatus::Disabled,
            "a stopped run's fill alert is disabled"
        );
    }

    #[test]
    fn demo_live_feed_delivers_one_alert_for_each_strategy_fill() {
        let ctx = egui::Context::default();
        let start = "2026-10-27T19:29:50Z".parse().unwrap();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            start,
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        let snapshot = |app: &DemoApp| {
            app.live.snapshot(
                Timeframe::Min1,
                BarClock::new(Timeframe::Min1),
                app.chart.extended_hours(),
            )
        };
        app.chart.set_data(SeriesId::MAIN, snapshot(&app));
        let mut settings = app.strategy_report.settings().clone();
        settings.commission = Commission::PerOrder(2.5);
        settings.recalculate_on_every_update = true;
        app.strategy_report.set_settings(settings).unwrap();
        app.start_live_strategy();
        let id = app.live_strategies[0].id.clone();
        app.chart.set_feed_paused(true);
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                app.chart.show(ui);
            })
            .drop_without_applying_deltas();
        }
        app.alerts.poll(&ctx, &mut app.toasts);
        assert!(
            app.alerts.log().is_empty(),
            "priming history does not notify"
        );
        let mut reference = app.live_strategies[0].run.clone();
        let mut expected = 0;
        for second in 1..=180 {
            app.advance_sample_to(start + chrono::TimeDelta::seconds(second));
            let bars = snapshot(&app);
            let source = &bars
                [bars.partition_point(|bar| bar.time < reference.settings.start_time.unwrap())..];
            // The fill alert also receives the alerts the run raises beside its fills.
            let fills = reference.update(&mut Momentum, source, &[]).len();
            expected += fills + reference.new_alerts().len();
            app.chart.set_data(SeriesId::MAIN, bars);
            app.update_live_strategy();
            app.update_live_strategy();
            app.alerts.poll(&ctx, &mut app.toasts);
            let fills = app.alerts.log().iter().filter(|t| t.id.0 == id).count();
            assert_eq!(fills, expected, "second {second}");
        }
        assert!(expected > 0, "the live feed must exercise executions");
        let report = reference.report().unwrap();
        // A reversal splits its order's fee between the trade it closes and the trade it opens,
        // in proportion to their quantities.
        let fees = report.trades.iter().map(|trade| trade.fees).sum::<f64>();
        let orders_fees = 2.5 * report.trades.len() as f64;
        assert!((fees - orders_fees).abs() < 1e-9, "{fees} != {orders_fees}");
        // The momentum run takes the side of each bar's move, so its fills turn the position
        // and every turn is an alert call of its own after the fill it follows.
        let turns: Vec<_> = app
            .alerts
            .log()
            .iter()
            .filter(|t| t.id.0 == format!("{id}{TURNS}"))
            .collect();
        assert!(!turns.is_empty(), "the run must turn its position");
        assert!(
            turns
                .iter()
                .all(|t| t.message.starts_with("Momentum turned ") && t.symbol == reference.symbol)
        );
        assert_eq!(app.strategy_report.report(), reference.report());
        // The dialog offers a Forward test run; cancelling an unrelated dialog keeps it.
        app.open_alert(None);
        assert_eq!(
            app.alert_dialog.strategy_runs,
            vec![(id.clone(), "Live momentum (synthetic data)".to_owned())]
        );
        click(&mut app, &ctx, "Cancel");
        assert_eq!(app.live_strategies.len(), 1);
        app.stop_live_strategy();
        assert!(app.live_strategies.is_empty());
        let alerts = app.alert_host.engine().alerts();
        assert_eq!(alerts.len(), 2);
        assert!(alerts.iter().all(|a| a.status == AlertStatus::Disabled));

        let mut settings = app.strategy_report.settings().clone();
        settings.currency = Some("EUR".into());
        app.strategy_report.set_settings(settings).unwrap();
        app.start_live_strategy();
        let run = &app.live_strategies[0].run;
        let report = run.report().unwrap();
        assert_eq!(run.instrument_currency.as_deref(), Some("USD"));
        assert_eq!(report.currency.as_deref(), Some("EUR"));
        assert_eq!(report.unavailable, None);
        assert!(!report.trades.is_empty());
        assert!(report.trades.iter().all(|trade| trade.exchange_rate == 0.9));
    }

    /// The live momentum run names its entries in its fill alert, raises an alert of its own
    /// when a bar closes unchanged, and writes the price of a turn in the run's price format.
    #[test]
    fn demo_live_momentum_alerts_carry_its_texts_and_a_paused_close() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T19:29:50Z".parse().unwrap(),
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        let mut settings = app.strategy_report.settings().clone();
        settings.recalculate_on_every_update = false;
        settings.price_increment = 0.01;
        settings.slippage = Slippage::Increments(2);
        app.strategy_report.set_settings(settings).unwrap();
        app.chart.set_feed_paused(true);
        let open: chrono::DateTime<chrono::Utc> = "2026-10-27T19:00:00Z".parse().unwrap();
        let bars: Vec<_> = [99.0, 100.0, 100.1, 100.1, 101.0]
            .into_iter()
            .enumerate()
            .map(|(minute, close)| {
                let time = open + chrono::TimeDelta::minutes(minute as i64);
                Bar::new(time, close, close + 1.0, close - 1.0, close, 1.0)
            })
            .collect();
        // The second bar rises, so priming places the long entry without notifying.
        app.chart.set_data(SeriesId::MAIN, bars[..3].to_vec());
        app.start_live_strategy();
        let id = app.live_strategies[0].id.clone();
        // The entry fills as the third bar opens, and the fourth closes where the third did.
        app.chart.set_data(SeriesId::MAIN, bars.clone());
        app.update_live_strategy();
        app.alerts.poll(&ctx, &mut app.toasts);
        let mut messages: Vec<_> = (app.alerts.log().iter())
            .filter(|trigger| trigger.id.0 == id)
            .map(|trigger| trigger.message.as_str())
            .collect();
        messages.sort_unstable();
        assert_eq!(
            messages,
            [
                "Momentum buys after an up close",
                "Momentum paused at 100.1"
            ]
        );
        // Two increments of slippage on the open of 100.1 fill at 100.1 + 0.02.
        let turns: Vec<_> = (app.alerts.log().iter())
            .filter(|trigger| trigger.id.0 == format!("{id}{TURNS}"))
            .map(|trigger| trigger.message.as_str())
            .collect();
        assert_eq!(turns, ["Momentum turned long at 100.12"]);
    }

    /// A saved tester alert keeps the original run and delivers the same new fills after the
    /// displayed chart changes symbol, interval or session.
    #[test]
    fn saved_strategy_fill_alert_keeps_its_run_when_the_chart_changes() {
        let notices = |symbol: &str, stop_runs: bool, change: fn(&mut DemoApp)| {
            let ctx = egui::Context::default();
            let start = "2026-10-27T19:29:50Z".parse().unwrap();
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            app.switch_symbol(symbol);
            let mut settings = app.live.detectors().settings();
            settings.stop_runs.enabled = stop_runs;
            app.live.detectors().set_settings(settings);
            app.switch_timeframe(Timeframe::Min1);
            app.chart.set_feed_paused(false);
            draw_chart(&mut app, &ctx);
            app.run_sample_backtest();
            app.strategy_report
                .set_input("length", InputValue::Length(1))
                .unwrap();
            click(&mut app, &ctx, "Add alert");
            click(&mut app, &ctx, "Save alert");
            let [saved] = <[Alert; 1]>::try_from(app.alert_host.engine().alerts()).unwrap();
            let settings = app.live_strategies[0].run.settings.clone();
            let context = |app: &DemoApp| {
                (
                    app.chart.symbol().to_owned(),
                    app.chart.timeframe(),
                    app.timeframe_toolbar.state.session_type,
                )
            };
            let before = context(&app);
            change(&mut app);
            let changed = context(&app) != before;
            for second in (10..=600).step_by(10) {
                app.advance_sample_to(start + chrono::TimeDelta::seconds(second));
                draw_chart(&mut app, &ctx);
                app.update_live_strategy();
                app.alerts.poll(&ctx, &mut app.toasts);
            }
            let [alert] = <[Alert; 1]>::try_from(app.alert_host.engine().alerts()).unwrap();
            assert_eq!(alert.id, saved.id);
            assert_eq!(alert.status, AlertStatus::Active);
            assert_eq!(alert.condition, saved.condition);
            let run = &app.live_strategies[0].run;
            assert_eq!(run.symbol, symbol);
            assert_eq!(run.timeframe, Timeframe::Min1);
            assert_eq!(run.settings, settings);
            let log: Vec<_> = app
                .alerts
                .log()
                .iter()
                .filter(|trigger| Some(&trigger.id) == saved.id.as_ref())
                .map(|trigger| {
                    assert_eq!(trigger.symbol, symbol);
                    (
                        trigger.time,
                        trigger.price,
                        trigger.symbol.clone(),
                        trigger.message.clone(),
                    )
                })
                .collect();
            ((log, run.report().cloned()), changed)
        };
        let cases: [(&str, fn(&mut DemoApp)); 3] = [
            ("symbol", |app| app.switch_symbol("TOKENA")),
            ("interval", |app| app.switch_timeframe(Timeframe::Min5)),
            ("session", |app| {
                use egui_charts::ui::timeframe_toolbar::SessionType;
                let session = if app.timeframe_toolbar.state.session_type == SessionType::RTH {
                    SessionType::ETH
                } else {
                    SessionType::RTH
                };
                app.timeframe_toolbar.set_session(session);
                app.apply_session();
            }),
        ];
        for (symbol, stop_runs) in [("SAMPLE", false), ("INDEXFZ2026", true)] {
            let (unchanged, changed) = notices(symbol, stop_runs, |_| {});
            assert!(!changed);
            assert!(
                !unchanged.0.is_empty(),
                "{symbol}: ten minutes of bars must fill orders"
            );
            for (name, change) in cases {
                let (actual, changed) = notices(symbol, stop_runs, change);
                assert!(
                    changed,
                    "{symbol} {name}: the displayed context must change"
                );
                assert_eq!(actual, unchanged, "{symbol} {name}");
            }
        }
    }

    /// Alerts saved from the tester keep a run each, on the interval each was added on, while the
    /// chart moves between those intervals. Add alert stays available after a save, cancelling
    /// another alert's dialog stops only the run it started, and the Forward test, stopping it and
    /// a new sample backtest leave the alert runs running.
    #[test]
    fn saved_strategy_alerts_keep_their_own_runs_and_a_cancelled_one_stops_alone() {
        use egui_kittest::{Harness, kittest::Queryable};

        let notices = |navigate: bool| {
            let ctx = egui::Context::default();
            let start = "2026-10-27T19:29:50Z".parse().unwrap();
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            app.switch_timeframe(Timeframe::Min1);
            app.chart.set_feed_paused(false);
            draw_chart(&mut app, &ctx);
            app.run_sample_backtest();
            let add_alert = |app: &mut DemoApp| {
                click(app, &ctx, "Add alert");
                match &app.alert_dialog.alert.condition {
                    AlertCondition::StrategyFills(id) => id.clone(),
                    condition => panic!("{condition:?}"),
                }
            };
            // The runs the alert dialog offers, as `(id, name)`.
            let runs = |app: &mut DemoApp| {
                app.open_alert(None);
                let runs = app.alert_dialog.strategy_runs.clone();
                click(app, &ctx, "Cancel");
                runs
            };
            app.strategy_report
                .set_input("length", InputValue::Length(1))
                .unwrap();
            let a = add_alert(&mut app);
            click(&mut app, &ctx, "Save alert");
            app.switch_timeframe(Timeframe::Min5);
            draw_chart(&mut app, &ctx);
            let b = add_alert(&mut app);
            let name = "Consecutive Up/Down live";
            assert_eq!(
                app.alert_dialog.strategy_runs,
                [(a.clone(), name.into()), (b.clone(), format!("{name} 2"))]
            );
            click(&mut app, &ctx, "Save alert");
            add_alert(&mut app);
            click(&mut app, &ctx, "Cancel");
            let alerts = app.alert_host.engine().alerts();
            assert_eq!(
                (alerts.iter())
                    .map(|alert| (&alert.condition, alert.status, alert.timeframe))
                    .collect::<Vec<_>>(),
                [
                    (
                        &AlertCondition::StrategyFills(a.clone()),
                        AlertStatus::Active,
                        Some(Timeframe::Min1)
                    ),
                    (
                        &AlertCondition::StrategyFills(b.clone()),
                        AlertStatus::Active,
                        Some(Timeframe::Min5)
                    ),
                ]
            );
            let ids = |runs: Vec<(String, String)>| -> Vec<String> {
                runs.into_iter().map(|(id, _)| id).collect()
            };
            assert_eq!(
                ids(runs(&mut app)),
                [a.clone(), b.clone()],
                "a cancelled dialog stops only its own run"
            );

            let select_run = |app: &mut DemoApp, name: &str| {
                let mut harness = Harness::builder()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .build_ui_state(|ui, app: &mut &mut DemoApp| app.show_dialogs(ui.ctx()), app);
                harness.run();
                harness.get_by_label("Strategy run").click();
                harness.run();
                harness.get_by_label(name).click();
                harness.run();
            };
            let mut reused_alerts = Vec::new();
            for (symbol, timeframe) in [("SAMPLE", Timeframe::Min5), ("TOKENA", Timeframe::Min1)] {
                app.switch_symbol(symbol);
                app.switch_timeframe(timeframe);
                draw_chart(&mut app, &ctx);
                let tentative = add_alert(&mut app);
                select_run(&mut app, name);
                assert_eq!(
                    app.alert_dialog.alert.condition,
                    AlertCondition::StrategyFills(a.clone())
                );
                click(&mut app, &ctx, "Save alert");
                assert_eq!(
                    ids(runs(&mut app)),
                    [a.clone(), b.clone()],
                    "selecting an existing run stops only the unused run {tentative}"
                );
                reused_alerts.push(app.alert_host.engine().alerts().last().unwrap().clone());
            }
            assert_eq!(
                reused_alerts
                    .iter()
                    .map(|alert| (alert.symbol.as_str(), alert.timeframe, alert.status))
                    .collect::<Vec<_>>(),
                [("SAMPLE", Some(Timeframe::Min1), AlertStatus::Active); 2],
                "saved context belongs to the selected run, regardless of the chart"
            );
            // Editing uses the same save path and must follow a newly selected run too.
            app.edit_alert(reused_alerts[0].clone());
            select_run(&mut app, &format!("{name} 2"));
            click(&mut app, &ctx, "Save alert");
            let edited = app.alert_host.engine().alerts()[2].clone();
            assert_eq!(edited.id, reused_alerts[0].id);
            assert_eq!(edited.condition, AlertCondition::StrategyFills(b.clone()));
            assert_eq!(edited.symbol, "SAMPLE");
            assert_eq!(edited.timeframe, Some(Timeframe::Min5));
            app.edit_alert(edited);
            select_run(&mut app, name);
            click(&mut app, &ctx, "Save alert");
            let edited = app.alert_host.engine().alerts()[2].clone();
            assert_eq!(edited.id, reused_alerts[0].id);
            assert_eq!(edited.condition, AlertCondition::StrategyFills(a.clone()));
            assert_eq!(edited.symbol, "SAMPLE");
            assert_eq!(edited.timeframe, Some(Timeframe::Min1));
            app.switch_symbol("SAMPLE");
            app.switch_timeframe(Timeframe::Min5);
            draw_chart(&mut app, &ctx);

            for second in (30..=1800).step_by(30) {
                app.advance_sample_to(start + chrono::TimeDelta::seconds(second));
                if navigate && second == 900 {
                    app.switch_timeframe(Timeframe::Min1);
                }
                draw_chart(&mut app, &ctx);
                app.update_live_strategy();
                app.alerts.poll(&ctx, &mut app.toasts);
            }

            click(&mut app, &ctx, "Forward test");
            let listed = runs(&mut app);
            let (forward, forward_name) = listed.last().cloned().unwrap();
            assert_eq!(forward_name, "Live momentum (synthetic data)");
            assert_eq!(ids(listed), [a.clone(), b.clone(), forward.clone()]);
            click(&mut app, &ctx, "Stop forward test");
            app.run_sample_backtest();
            assert_eq!(ids(runs(&mut app)), [a.clone(), b.clone()]);
            let alerts = app.alert_host.engine().alerts();
            assert_eq!(alerts.len(), 6);
            for alert in &alerts {
                let watches_forward = match &alert.condition {
                    AlertCondition::StrategyFills(run) => *run == forward,
                    AlertCondition::CustomEvents(source) => *source == format!("{forward}{TURNS}"),
                    _ => false,
                };
                let expected = if watches_forward {
                    AlertStatus::Disabled
                } else {
                    AlertStatus::Active
                };
                assert_eq!(alert.status, expected, "{:?}", alert.condition);
            }
            let alert_log = |alert: &Alert| {
                (app.alerts.log().iter())
                    .filter(|trigger| Some(&trigger.id) == alert.id.as_ref())
                    .map(|trigger| {
                        (
                            trigger.time,
                            trigger.price,
                            trigger.symbol.clone(),
                            trigger.message.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let log = |run: &str| {
                let alert = (alerts.iter())
                    .find(|alert| alert.condition == AlertCondition::StrategyFills(run.into()))
                    .unwrap();
                alert_log(alert)
            };
            for alert in &reused_alerts {
                assert_eq!(
                    alert_log(alert),
                    log(&a),
                    "every alert watching the original run receives its later fills"
                );
            }
            (log(&a), log(&b))
        };
        let still = notices(false);
        assert!(
            !still.0.is_empty() && !still.1.is_empty(),
            "half an hour of bars must fill orders on both intervals: {still:?}"
        );
        assert_eq!(
            notices(true),
            still,
            "each run keeps its own view while the chart moves"
        );
    }

    /// Saved live runs resume when the demo opens again. Each continues its own strategy, inputs,
    /// settings, symbol, interval and view whatever the chart then shows, notifies none of the
    /// history it runs through again, and then delivers what the session that kept running
    /// delivers. The run of a cancelled dialog is not resumed, and the alerts of a run that can no
    /// longer start, or that a save made before runs were kept lacks, are stopped with a notice
    /// that counts the active ones. A run that no alert watches any more is not saved, unless it
    /// is the Forward test.
    #[test]
    fn saved_live_runs_resume_after_a_restart_without_repeating_notifications() {
        let ctx = egui::Context::default();
        let start: chrono::DateTime<chrono::Utc> = "2026-10-27T19:29:50Z".parse().unwrap();
        let at = |second: i64| start + chrono::TimeDelta::seconds(second);
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            start,
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        // The runs start in the regular session, the one the chart shows this symbol in after
        // another symbol, and the one a reopened demo restores.
        app.timeframe_toolbar.set_session(SessionType::RTH);
        app.apply_session();
        app.chart.set_feed_paused(false);
        draw_chart(&mut app, &ctx);
        app.run_sample_backtest();
        let mut settings = app.strategy_report.settings().clone();
        // On closed bars only, a run computed again in one pass equals one updated bar by bar.
        settings.recalculate_on_every_update = false;
        settings.commission = Commission::PerOrder(2.5);
        app.strategy_report.set_settings(settings).unwrap();
        for (length, timeframe, closing) in [
            (1, Timeframe::Min1, "Save alert"),
            (2, Timeframe::Min5, "Save alert"),
            (3, Timeframe::Min5, "Cancel"),
        ] {
            app.switch_timeframe(timeframe);
            draw_chart(&mut app, &ctx);
            app.strategy_report
                .set_input("length", InputValue::Length(length))
                .unwrap();
            click(&mut app, &ctx, "Add alert");
            click(&mut app, &ctx, closing);
        }
        app.start_live_strategy();
        let step = |app: &mut DemoApp, second: i64| {
            app.advance_sample_to(at(second));
            draw_chart(app, &ctx);
            app.update_live_strategy();
            app.alerts.poll(&ctx, &mut app.toasts);
        };
        // For ten minutes the chart shows neither the symbol nor the interval of any run, then
        // the view of the first one.
        app.switch_symbol("TOKENA");
        app.switch_timeframe(Timeframe::Min15);
        for second in (10..=600).step_by(10) {
            step(&mut app, second);
        }
        app.switch_symbol("SAMPLE");
        app.switch_timeframe(Timeframe::Min1);
        draw_chart(&mut app, &ctx);

        let mut storage = AppStorage::default();
        eframe::App::save(&mut *app, &mut storage);
        let notified = app.alert_host.engine().triggers();
        let mut reopened = reopen(&ctx, &storage, at(600));
        let definition = |live: &LiveStrategy| {
            (
                live.id.clone(),
                live.run.name.clone(),
                live.forward_test,
                live.run.symbol.clone(),
                live.run.timeframe,
                live.run.settings.clone(),
                live.script.inputs(),
                live.clock.clone(),
                live.extended_hours,
                live.session,
                live.conversion.clone(),
            )
        };
        let definitions: Vec<_> = app.live_strategies.iter().map(definition).collect();
        let ids: Vec<_> = app
            .live_strategies
            .iter()
            .map(|live| live.id.clone())
            .collect();
        assert_eq!(ids.len(), 3, "two saved alerts and the Forward test");
        assert_eq!(
            reopened
                .live_strategies
                .iter()
                .map(definition)
                .collect::<Vec<_>>(),
            definitions
        );
        let alerts = reopened.alert_host.engine().alerts();
        assert_eq!(alerts.len(), 4);
        assert!(
            alerts
                .iter()
                .all(|alert| alert.status == AlertStatus::Active),
            "{alerts:?}"
        );
        let notices = |app: &DemoApp| -> Vec<String> {
            (app.toasts.toasts().iter())
                .map(|toast| toast.message.clone())
                .collect()
        };
        assert!(
            !notices(&reopened)
                .iter()
                .any(|notice| notice.contains("stopped")),
            "{:?}",
            notices(&reopened)
        );
        let computed =
            |app: &DemoApp| (app.live_strategies.iter()).all(|live| live.computed_to.is_some());
        for _ in 0..10_000 {
            if computed(&reopened) {
                break;
            }
            reopened.advance_live_strategy_source(reopened.live.now());
            reopened.update_live_strategy();
        }
        assert!(computed(&reopened));
        // The chart then opens on the first run's view, as a saved layout would, and takes its
        // history a batch of executions a frame, oldest first: until it has loaded, it ends
        // inside the run's history, before the bars the run has computed.
        reopened.switch_symbol("SAMPLE");
        reopened.switch_timeframe(Timeframe::Min1);
        let mut lagged = false;
        for _ in 0..10_000 {
            reopened.live.advance(reopened.live.now());
            show_chart(&mut reopened, &ctx);
            let first = &reopened.live_strategies[0];
            let view = reopened.chart.symbol() == first.run.symbol
                && reopened.chart.timeframe() == Some(first.run.timeframe)
                && reopened.timeframe_toolbar.state.session_type == first.session;
            let end = reopened
                .chart
                .bars(SeriesId::MAIN)
                .last()
                .map(|bar| bar.time);
            lagged |= view && end > first.run.settings.start_time && end < first.computed_to;
            reopened.update_live_strategy();
            if !reopened.live.loading() {
                break;
            }
        }
        assert!(
            lagged,
            "the chart shows the first run's view and loads inside its history"
        );
        draw_chart(&mut reopened, &ctx);
        reopened.update_live_strategy();
        reopened.alerts.poll(&ctx, &mut reopened.toasts);
        assert_eq!(
            reopened.alert_host.engine().triggers(),
            notified,
            "the history a run computes again notifies nothing"
        );

        for second in (610..=1200).step_by(10) {
            step(&mut app, second);
            step(&mut reopened, second);
        }
        let since = |app: &DemoApp| -> Vec<_> {
            app.alert_host.engine().triggers()[notified.len()..]
                .iter()
                .map(|trigger| {
                    (
                        trigger.id.0.clone(),
                        trigger.time,
                        trigger.price,
                        trigger.message.clone(),
                    )
                })
                .collect()
        };
        let delivered = since(&app);
        let first = (app.alert_host.engine().alerts().into_iter())
            .find(|alert| alert.condition == AlertCondition::StrategyFills(ids[0].clone()))
            .and_then(|alert| alert.id)
            .unwrap();
        assert!(
            delivered.iter().any(|(id, ..)| *id == first.0),
            "ten minutes of bars must fill orders"
        );
        let turns = format!("{}{TURNS}", ids[2]);
        assert!(
            delivered.iter().any(|(id, ..)| *id == turns),
            "the Forward test must turn its position"
        );
        assert_eq!(since(&reopened), delivered);
        for (live, resumed) in app.live_strategies.iter().zip(&reopened.live_strategies) {
            assert_eq!(resumed.run.report(), live.run.report(), "{}", live.run.name);
        }

        // One run can no longer start, and the Forward test is missing, as from a save made
        // before runs were kept. One of its two alerts was paused before that save, so only the
        // other one is stopped.
        let mut paused = (app.alert_host.engine().alerts().into_iter())
            .find(|alert| alert.condition == AlertCondition::CustomEvents(turns.clone()))
            .unwrap();
        paused.status = AlertStatus::Disabled;
        app.alerts.save(paused);
        eframe::App::save(&mut *app, &mut storage);
        let mut runs: Vec<SavedLiveRun> =
            eframe::get_value(&storage, "live_strategy_runs").unwrap();
        runs.pop();
        let SavedStrategy::Catalogue { name, .. } = &mut runs[1].strategy else {
            panic!("a strategy of the tester");
        };
        *name = "Missing strategy".into();
        eframe::set_value(&mut storage, "live_strategy_runs", &runs);
        let partly = reopen(&ctx, &storage, at(1200));
        assert_eq!(
            (partly.live_strategies.iter())
                .map(|live| &live.id)
                .collect::<Vec<_>>(),
            [&ids[0]]
        );
        for alert in partly.alert_host.engine().alerts() {
            let fed = alert.condition == AlertCondition::StrategyFills(ids[0].clone());
            let status = if fed {
                AlertStatus::Active
            } else {
                AlertStatus::Disabled
            };
            assert_eq!(alert.status, status, "{:?}", alert.condition);
        }
        for notice in [
            "Consecutive Up/Down live 2 could not resume: Missing strategy is no longer available. \
             Its alerts were stopped; add them again from the strategy tester.",
            "A strategy alert was stopped: its live run ended when the demo closed. \
             Add it again from the strategy tester.",
        ] {
            assert!(
                notices(&partly).iter().any(|shown| shown == notice),
                "{:?}",
                notices(&partly)
            );
        }

        // Pausing the first run's alert keeps its run, removing the second run's alert drops
        // that run, and the Forward test is kept without the alert on its fills.
        for mut alert in app.alert_host.engine().alerts() {
            let AlertCondition::StrategyFills(run) = &alert.condition else {
                continue;
            };
            if *run == ids[0] {
                alert.status = AlertStatus::Disabled;
                app.alerts.save(alert);
            } else if let Some(id) = alert.id {
                let (_, reply) = egui_charts::data::ReplyReader::new();
                egui_charts::services::Alerts::remove(&*app.alert_host, id, reply);
            }
        }
        assert_eq!(
            (app.saved_live_runs().into_iter())
                .map(|run| run.id)
                .collect::<Vec<_>>(),
            [ids[0].clone(), ids[2].clone()]
        );
    }
}
