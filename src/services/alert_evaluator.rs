//! Saved alert definitions evaluated without constructing a chart.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::{AlertData, AlertEngine, AlertFeed};
use crate::data::{Datafeed, FeedError, HistoryRequest};
use crate::model::{
    Alert, AlertId, AlertInputs, AlertSource, Bar, BarClock, Instrument, Timeframe,
};
use crate::studies::{
    Calculation, Indicator, IndicatorFactory, StudyData, StudyDataRequest, StudySource,
    StudyTemplate,
};

// The Buy and Sell Volume a footprint metric source reads; chart study ids never reach it.
const FOOTPRINT_STUDY: usize = usize::MAX;

/// History, subscriptions and independent study state for the alert service. Both interactive
/// hosts and headless hosts poll this evaluator with the same saved definitions. Chart navigation
/// and replay never replace its saved study definitions. Dropping it releases all subscriptions.
/// An alert on a study condition that carries a message on the evaluated bar, as a script's
/// `raise_alert` does, delivers that message when its own message is empty and fills
/// `{{alert_message}}` with it otherwise.
pub struct AlertEvaluator {
    feed: Arc<dyn Datafeed>,
    runs: HashMap<(AlertId, String, Timeframe), Evaluation>,
    feeds: HashMap<Subject, AlertFeed>,
    #[cfg(feature = "ui")]
    storage: Option<Arc<dyn super::Storage>>,
}

impl std::fmt::Debug for AlertEvaluator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertEvaluator")
            .field("runs", &self.runs.len())
            .field("feeds", &self.feeds.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Subject {
    symbol: String,
    timeframe: Timeframe,
    metric: Option<String>,
    timezone: Option<crate::model::TimezoneId>,
    extended_hours: bool,
    overnight_hours: bool,
    adjusted: bool,
    conversion: Option<String>,
    count: usize,
    start: Option<DateTime<Utc>>,
    /// Event readers belong to one alert, including when its OHLC inputs match another alert.
    owner: Option<(AlertId, String, Timeframe)>,
    calendar: Option<crate::model::AlertCalendar>,
}

struct Evaluation {
    alert: Alert,
    timeframe: Timeframe,
    inputs: AlertInputs,
    studies: Vec<(usize, Box<dyn Indicator>)>,
    /// Studies the conditions of this interval test, with the studies they take as input.
    tested: HashSet<usize>,
    error: Option<String>,
    initialized: bool,
    ready: bool,
    start: Option<DateTime<Utc>>,
    /// What a calculation still running away from this thread was started on.
    held: Option<Held>,
}

/// The bars and histories fed to a calculation that did not finish in its call. They are fed
/// again unchanged until it ends, and the alert then reads them, so the values it reads describe
/// the bars it reads; a tick that comes meanwhile waits for the next calculation.
struct Held {
    bars: Vec<Bar>,
    /// The bars of each history, in the order of `Evaluation::requests`.
    histories: Vec<Vec<Bar>>,
}

impl Evaluation {
    fn new(
        alert: &Alert,
        timeframe: Timeframe,
        factory: &IndicatorFactory,
        defined: &mut HashMap<(String, String), Option<Box<dyn Indicator>>>,
    ) -> Self {
        let mut inputs = alert.inputs.as_deref().cloned().unwrap_or_default();
        // A captured span counts bars of the source chart's interval, as in `prepare_alert`.
        if timeframe != alert.timeframe.unwrap_or_default() {
            inputs.start = None;
            inputs.visible = None;
        }
        // `ids` with the saved studies they take as input, transitively.
        let with_inputs = |mut ids: HashSet<usize>| loop {
            let before = ids.len();
            for study in &inputs.studies {
                if !ids.contains(&study.id) {
                    continue;
                }
                for (_, input) in &study.inputs {
                    if let crate::model::InputValue::Source(StudySource::Study { id, .. }) = input {
                        ids.insert(*id);
                    }
                }
            }
            if ids.len() == before {
                break ids;
            }
        };
        let tested = with_inputs(
            alert
                .rules()
                .filter(|(_, _, interval)| *interval == timeframe)
                .flat_map(|(source, condition, _)| {
                    std::iter::once(source).chain(condition.partners().into_iter().flatten())
                })
                .filter_map(|source| match source {
                    AlertSource::Study { id, .. } | AlertSource::StudyCondition { id, .. } => {
                        id.parse::<usize>().ok()
                    }
                    _ => None,
                })
                .collect(),
        );
        // The fired message comes from the first interval.
        let required = if timeframe == alert.timeframe.unwrap_or_default() {
            with_inputs(tested.iter().copied().chain(alert.plot_studies()).collect())
        } else {
            tested.clone()
        };
        let mut result = Self {
            alert: alert.clone(),
            timeframe,
            start: inputs.start,
            inputs,
            studies: Vec::new(),
            tested,
            error: None,
            initialized: false,
            ready: false,
            held: None,
        };
        for id in required {
            let restored = (|| {
                let saved = result
                    .inputs
                    .studies
                    .iter()
                    .find(|study| study.id == id)
                    .ok_or_else(|| format!("Alert has no saved inputs for study {id}"))?;
                // A study saved with a definition keeps the version the alert was created with.
                let single;
                let factory = match saved.definition.as_deref() {
                    Some(definition) if factory.has_definitions() => {
                        let made = defined
                            .entry((saved.name.clone(), definition.to_owned()))
                            .or_insert_with(|| factory.create_defined(&saved.name, definition));
                        let study = made.as_ref().ok_or_else(|| {
                            format!(
                                "Alert study {} cannot be rebuilt from its saved definition",
                                saved.name
                            )
                        })?;
                        single = IndicatorFactory::only(&saved.name, study.clone_box());
                        &single
                    }
                    _ => factory,
                };
                let study = factory
                    .create_registered(&saved.name)
                    .ok_or_else(|| format!("Unknown alert study: {}", saved.name))?;
                let mut study = StudyTemplate {
                    name: saved.name.clone(),
                    inputs: saved.inputs.clone(),
                    settings: study.settings(),
                    visible: study.is_visible(),
                    scale: None,
                    metric: None,
                }
                .create_with(factory)
                .map_err(|error| error.to_string())?;
                study.set_timeframe(timeframe);
                Ok::<_, String>((id, study))
            })();
            match restored {
                Ok(study) => result.studies.push(study),
                Err(error) if result.tested.contains(&id) => result.error = Some(error),
                // A study only the message reads and that cannot be made reads `NaN`, instead of
                // stopping the alert's other studies.
                Err(_) => {}
            }
        }
        if alert
            .rules()
            .filter(|(_, _, interval)| *interval == timeframe)
            .flat_map(|(source, condition, _)| {
                std::iter::once(source).chain(condition.partners().into_iter().flatten())
            })
            .any(|source| matches!(source, AlertSource::Footprint(_)))
        {
            let mut study =
                crate::studies::OrderFlowStudy::new(crate::data::OrderFlowKind::SideVolume);
            study.set_timeframe(timeframe);
            result.studies.push((FOOTPRINT_STUDY, Box::new(study)));
            result.tested.insert(FOOTPRINT_STUDY);
        }
        result
    }

    fn subject(&self, symbol: &str, request: Option<&StudyDataRequest>) -> Subject {
        Subject {
            symbol: request
                .filter(|request| !request.symbol.is_empty())
                .map_or(symbol, |request| &request.symbol)
                .into(),
            timeframe: request
                .and_then(|request| request.timeframe)
                .unwrap_or(self.timeframe),
            metric: request.and_then(|request| request.metric.clone()),
            timezone: self.inputs.timezone.clone(),
            extended_hours: self.inputs.extended_hours,
            overnight_hours: self.inputs.overnight_hours,
            adjusted: self.inputs.dividend_adjusted,
            conversion: self.inputs.conversion.clone(),
            count: self.inputs.count.max(1),
            start: self.inputs.start,
            calendar: self.inputs.calendar.clone(),
            owner: self
                .studies
                .iter()
                .any(|(_, study)| !study.order_flow_inputs().is_empty())
                .then(|| {
                    (
                        self.alert.id.clone().unwrap(),
                        symbol.to_owned(),
                        self.timeframe,
                    )
                }),
        }
    }

    fn event_inputs(&self, request: Option<&StudyDataRequest>) -> Vec<crate::data::OrderFlowInput> {
        self.studies
            .iter()
            .filter(|(_, study)| {
                let requests = study.data_requests();
                request.map_or(requests.is_empty(), |request| requests.contains(request))
            })
            .flat_map(|(_, study)| study.order_flow_inputs().iter().cloned())
            .collect()
    }

    /// Calculates every study on `bars` and `data`, the histories it requests, telling it which
    /// of them hold no older bars: `bars` when `chart_complete`, and each request in `complete`.
    fn calculate(
        &mut self,
        symbol: &str,
        bars: &[Bar],
        clock: &BarClock,
        instrument: Option<&Instrument>,
        data: &[StudyData<'_>],
        chart_complete: bool,
        complete: &[StudyDataRequest],
    ) {
        let mut pending: Vec<_> = self.studies.iter().map(|(id, _)| *id).collect();
        while !pending.is_empty() {
            let Some(at) = pending.iter().position(|id| {
                let study = &self.studies.iter().find(|(key, _)| key == id).unwrap().1;
                match study.source() {
                    Some(StudySource::Study { id, .. }) => !pending.contains(&id),
                    _ => true,
                }
            }) else {
                break;
            };
            let id = pending.remove(at);
            let source = self
                .studies
                .iter()
                .find(|(key, _)| *key == id)
                .unwrap()
                .1
                .source();
            let values = match source {
                Some(StudySource::Study { id, plot }) => self
                    .studies
                    .iter()
                    .find(|(key, _)| *key == id)
                    .and_then(|(_, study)| study.values().columns().get(plot))
                    .cloned(),
                _ => None,
            };
            let study = &mut self
                .studies
                .iter_mut()
                .find(|(key, _)| *key == id)
                .unwrap()
                .1;
            study.set_timeframe(self.timeframe);
            study.set_bar_clock(clock);
            study.set_instrument(instrument);
            study.set_chart_symbol(symbol);
            study.set_visible_range(self.inputs.visible.map_or(0..bars.len(), |(start, end)| {
                bars.partition_point(|bar| bar.time < start)
                    ..bars.partition_point(|bar| bar.time <= end)
            }));
            if matches!(source, Some(StudySource::Study { .. })) {
                study.update_source(bars, 0, values.as_deref().unwrap_or(&[]));
            } else {
                // The study is calculated from bar 0 in any case.
                study.set_history_complete(None, chart_complete);
                for request in study.data_requests() {
                    study.set_history_complete(Some(&request), complete.contains(&request));
                }
                study.update_data(bars, 0, data);
            }
        }
    }

    fn requests(&self, first: DateTime<Utc>) -> Vec<(StudyDataRequest, DateTime<Utc>)> {
        self.studies
            .iter()
            .flat_map(|(_, study)| {
                study.data_requests().into_iter().map(|request| {
                    let start = study.data_start(&request).unwrap_or(first);
                    (request, start)
                })
            })
            .collect()
    }

    /// Whether these study histories hold the run back. One still loading does. One that stopped
    /// for good does only for a study a condition tests: a study only the message reads gives
    /// what it can without that history.
    fn waiting(
        &self,
        symbol: &str,
        requests: &[(StudyDataRequest, DateTime<Utc>)],
        feeds: &HashMap<Subject, AlertFeed>,
    ) -> bool {
        requests.iter().any(|(request, _)| {
            let reader = &feeds[&self.subject(symbol, Some(request))];
            !reader.ready()
                && (!reader.stopped()
                    || self.studies.iter().any(|(id, study)| {
                        self.tested.contains(id) && study.data_requests().contains(request)
                    }))
        })
    }

    /// Whether a study still calculates away from this thread, so it has not decided the
    /// newest bars yet.
    fn calculating(&self) -> bool {
        (self.studies.iter())
            .any(|(_, study)| matches!(study.calculation(), Some(Calculation::Running(_))))
    }
}

impl Subject {
    fn open(&self, feed: Arc<dyn Datafeed>) -> AlertFeed {
        let mut reader = AlertFeed::new(feed, self.request(), self.metric.clone());
        reader.set_calendar(self.calendar.clone());
        reader
    }

    fn request(&self) -> HistoryRequest {
        let mut request = AlertFeed::history_request(&self.symbol, self.timeframe);
        request.clock = match &self.timezone {
            Some(zone) => request.clock.with_timezone(zone.clone()),
            None => request.clock.with_local_timezone(),
        };
        request.extended_hours = self.extended_hours;
        request.overnight_hours = self.overnight_hours;
        request.adjusted = self.adjusted;
        request.conversion = self.conversion.clone();
        request.count = self.count.max(1000);
        request
    }
}

impl AlertEvaluator {
    /// Connect to the host's live feed. Study constructors come from the factory passed to `poll`.
    pub fn new(feed: Arc<dyn Datafeed>) -> Self {
        Self {
            feed,
            runs: HashMap::new(),
            feeds: HashMap::new(),
            #[cfg(feature = "ui")]
            storage: None,
        }
    }

    /// Follow drawing changes in host storage using the same reader as background price alerts.
    #[cfg(feature = "ui")]
    pub fn set_storage(&mut self, storage: Arc<dyn super::Storage>) {
        self.storage = Some(storage);
    }

    /// Poll live inputs and evaluate ready alerts. While one of an alert's studies calculates
    /// away from this thread, it is fed the bars it started on until it ends, and the alert is
    /// then evaluated on those bars; newer bars go to its next calculation. An alert at bar close
    /// evaluates each bar completed since its previous evaluation, also those that completed
    /// while its studies calculated or their histories loaded. With `ui`, `ctx`
    /// wakes the host on new data and while such a study calculates, and follows stored
    /// drawings. Headless hosts pass an empty `live` slice. Detector alerts follow the signals of
    /// `live`, as `AlertEngine::detector_signals` takes them.
    /// `live` lends compatible loaded chart data; event studies retain independent streams.
    /// A study saved with a definition is rebuilt from it when the factory has a definition
    /// constructor. Errors leave affected sources unavailable and are returned for the host to
    /// report.
    pub fn poll(
        &mut self,
        engine: &AlertEngine,
        factory: &IndicatorFactory,
        live: &[AlertData<'_>],
        #[cfg(feature = "ui")] ctx: &egui::Context,
        now: DateTime<Utc>,
    ) -> Vec<FeedError> {
        engine.tick(now);
        let mut armed = HashSet::new();
        let mut errors = Vec::new();
        let mut defined = HashMap::new();
        for alert in engine.alerts() {
            let Some(id) = &alert.id else {
                continue;
            };
            for symbol in engine.subjects(id) {
                for timeframe in alert.timeframes() {
                    let key = (id.clone(), symbol.clone(), timeframe);
                    armed.insert(key.clone());
                    match self.runs.get_mut(&key) {
                        // Most polls find the alert unchanged; comparing it copies nothing.
                        Some(run) if run.alert == alert => {}
                        // A firing or a marker option leaves the studies and streams as they are.
                        Some(run) if run.alert.same_monitoring(&alert) => {
                            run.alert.clone_from(&alert)
                        }
                        _ => {
                            // Replacing an event definition must also replace its subscription.
                            self.feeds
                                .retain(|subject, _| subject.owner.as_ref() != Some(&key));
                            self.runs.insert(
                                key.clone(),
                                Evaluation::new(&alert, timeframe, factory, &mut defined),
                            );
                        }
                    }
                    let run = self.runs.get_mut(&key).unwrap();
                    if let Some(error) = run.error.take() {
                        errors.push(FeedError::InvalidData(error));
                        run.studies.clear();
                    }
                }
            }
        }
        self.runs.retain(|key, _| armed.contains(key));
        for ((_, symbol, _), run) in &self.runs {
            let subject = run.subject(symbol, None);
            let reader = self.feeds.entry(subject.clone()).or_insert_with(|| {
                let mut reader = subject.open(self.feed.clone());
                if let Some(start) = subject.start {
                    reader.require_start(start);
                }
                reader
            });
            if let Some(start) = run.start {
                reader.require_start(start);
            }
            reader.set_inputs(run.event_inputs(None));
            #[cfg(feature = "ui")]
            if run
                .alert
                .sources()
                .any(|source| matches!(source, AlertSource::Drawing(_)))
                && let Some(storage) = &self.storage
            {
                reader.set_storage(storage.clone());
            }
        }
        for (subject, reader) in &mut self.feeds {
            reader.follow(if subject.owner.is_none() { live } else { &[] });
            errors.extend(reader.poll(
                #[cfg(feature = "ui")]
                ctx,
                now,
            ));
        }
        for ((id, symbol, _), run) in &mut self.runs {
            // The alert has read the held bars; the next calculation takes the latest ones.
            if run.ready {
                run.held = None;
            }
            run.ready = false;
            let subject = run.subject(symbol, None);
            let reader = &self.feeds[&subject];
            let all = reader.bars();
            let bars =
                &all[all.partition_point(|bar| run.start.is_some_and(|start| bar.time < start))..];
            let Some(first) = bars.first() else {
                continue;
            };
            // Bars that close while the studies wait or calculate are evaluated, not history.
            engine.initialize_closed(id, symbol, reader.clock(), bars, now);
            run.start.get_or_insert(first.time);
            if !run.initialized {
                // Establish the main span for data_start; these outputs are never evaluated.
                run.calculate(
                    symbol,
                    bars,
                    reader.clock(),
                    reader.instrument(),
                    &[],
                    false,
                    &[],
                );
                run.initialized = true;
            }
            let requests = run.requests(first.time);
            for (request, start) in &requests {
                let subject = run.subject(symbol, Some(request));
                let reader = self
                    .feeds
                    .entry(subject.clone())
                    .or_insert_with(|| subject.open(self.feed.clone()));
                reader.require_start(*start);
                let mut inputs = run.event_inputs(Some(request));
                if subject == run.subject(symbol, None) {
                    inputs.extend(run.event_inputs(None));
                }
                reader.set_inputs(inputs);
            }
            if run.waiting(symbol, &requests, &self.feeds) {
                continue;
            }
            let held = run.held.take();
            let reader = &self.feeds[&subject];
            let all = reader.bars();
            let bars = held.as_ref().map_or_else(
                || {
                    &all[all
                        .partition_point(|bar| run.start.is_some_and(|start| bar.time < start))..]
                },
                |held| &held.bars[..],
            );
            let data: Vec<_> = requests
                .iter()
                .enumerate()
                .map(|(at, (request, _))| {
                    let reader = &self.feeds[&run.subject(symbol, Some(request))];
                    StudyData {
                        request: request.clone(),
                        bars: held
                            .as_ref()
                            .and_then(|held| held.histories.get(at))
                            .map_or(reader.bars(), |bars| &bars[..]),
                        clock: reader.clock().clone(),
                        instrument: reader.instrument(),
                        timeframe: run.subject(symbol, Some(request)).timeframe,
                        chart: None,
                    }
                })
                .collect();
            // A span that starts after the reader's first bar is no whole history.
            let chart_complete = reader.history_complete()
                && all.first().map(|bar| bar.time) == bars.first().map(|bar| bar.time);
            let complete: Vec<_> = requests
                .iter()
                .filter(|(request, _)| {
                    self.feeds[&run.subject(symbol, Some(request))].history_complete()
                })
                .map(|(request, _)| request.clone())
                .collect();
            run.calculate(
                symbol,
                bars,
                reader.clock(),
                reader.instrument(),
                &data,
                chart_complete,
                &complete,
            );
            // A bar that closes meanwhile would be read once without the study's values, so the
            // alert waits for the run, polled again on the next frame with the same bars.
            if run.calculating() {
                let fresh = held.is_none().then(|| Held {
                    bars: bars.to_vec(),
                    histories: data.iter().map(|data| data.bars.to_vec()).collect(),
                });
                run.held = fresh.or(held);
                #[cfg(feature = "ui")]
                ctx.request_repaint();
                continue;
            }
            let first = bars[0].time;
            run.held = held;
            // data_start may change after calculation, for example when a profile's span moves.
            let reaches = run.requests(first);
            for (request, start) in &reaches {
                let subject = run.subject(symbol, Some(request));
                self.feeds
                    .entry(subject.clone())
                    .or_insert_with(|| subject.open(self.feed.clone()))
                    .require_start(*start);
            }
            if run.waiting(symbol, &reaches, &self.feeds) {
                continue;
            }
            run.ready = true;
        }
        let mut subjects: HashMap<_, Vec<_>> = HashMap::new();
        for ((id, symbol, _), run) in &self.runs {
            let reader = &self.feeds[&run.subject(symbol, None)];
            let from = reader
                .bars()
                .partition_point(|bar| run.start.is_some_and(|start| bar.time < start));
            // A held calculation is read on the bars it covered.
            let bars = run
                .held
                .as_ref()
                .map_or(&reader.bars()[from..], |held| &held.bars[..]);
            subjects
                .entry((id, symbol))
                .or_default()
                .push((run, reader, from, bars));
        }
        for ((id, symbol), contexts) in subjects {
            let inputs: Vec<_> = contexts
                .iter()
                .map(|(run, reader, _, bars)| (reader.clock(), if run.ready { *bars } else { &[] }))
                .collect();
            let exchange = contexts
                .iter()
                .find_map(|(_, reader, ..)| reader.instrument()?.exchange.as_deref());
            let value = |timeframe: Timeframe, source: &AlertSource, at: usize| {
                let context = contexts
                    .iter()
                    .find(|(run, ..)| run.timeframe == timeframe)?;
                match source {
                    AlertSource::Footprint(metric) => context
                        .0
                        .studies
                        .iter()
                        .find(|(key, _)| *key == FOOTPRINT_STUDY)
                        .and_then(|(_, study)| match metric {
                            crate::model::FootprintMetric::Delta => Some(crate::data::side_delta(
                                study.plot_value(0, at)?,
                                study.plot_value(1, at)?,
                            )),
                            _ => study.plot_value(metric.output(), at),
                        }),
                    AlertSource::Study { id, output } => context
                        .0
                        .studies
                        .iter()
                        .find(|(key, _)| key.to_string() == *id)
                        .and_then(|(_, study)| study.plot_value(*output, at)),
                    AlertSource::StudyCondition { id, condition } => context
                        .0
                        .studies
                        .iter()
                        .find(|(key, _)| key.to_string() == *id)
                        .and_then(|(_, study)| study.alert_condition(*condition, at))
                        .map(|holds| if holds { 1.0 } else { 0.0 }),
                    #[cfg(feature = "ui")]
                    AlertSource::Drawing(_) => {
                        let (run, reader, from, bars) = context;
                        let scale = if run.inputs.logarithmic {
                            crate::scales::PriceScaleMode::Logarithmic
                        } else {
                            crate::scales::PriceScaleMode::Normal
                        };
                        let holder = live
                            .iter()
                            .filter(|data| {
                                reader.matches_view(data)
                                    && data
                                        .drawings
                                        .iter()
                                        .any(|drawing| drawing.alert_level(source).is_some())
                            })
                            .min_by_key(|data| !reader.matches(data));
                        match holder {
                            Some(data) => data.drawings.iter().find_map(|drawing| {
                                let level = drawing.alert_level(source)?;
                                let index = crate::model::index_at_with_timeframe(
                                    data.bars,
                                    bars[at].time,
                                    Some(data.request.timeframe),
                                    reader
                                        .instrument()
                                        .and_then(|instrument| instrument.time_zone.as_ref()),
                                )?;
                                drawing
                                    .alert_levels_with_bars(index, scale, data.bars)
                                    .into_iter()
                                    .find(|(index, ..)| *index == level)
                                    .map(|(.., value)| value)
                            }),
                            // Removed from its open chart, whatever storage still holds.
                            None if live.iter().any(|data| reader.matches(data)) => None,
                            None => match run.held {
                                // The held bar's place among the latest bars.
                                Some(_) => reader
                                    .bars()
                                    .binary_search_by_key(&bars[at].time, |bar| bar.time)
                                    .ok()
                                    .and_then(|index| reader.drawing_value(source, index, scale)),
                                None => reader.drawing_value(source, *from + at, scale),
                            },
                        }
                    }
                    _ => None,
                }
            };
            // The message a study condition carries on a bar, as a script's raise_alert writes it.
            let text = |timeframe: Timeframe, source: &AlertSource, at: usize| {
                let AlertSource::StudyCondition { id, condition } = source else {
                    return None;
                };
                let (run, ..) = contexts
                    .iter()
                    .find(|(run, ..)| run.timeframe == timeframe)?;
                let (_, study) = run.studies.iter().find(|(key, _)| key.to_string() == *id)?;
                study.alert_message(*condition, at).map(str::to_owned)
            };
            engine.update_matching(Some(id), symbol, exchange, &inputs, now, value, text);
        }
        // Detector alerts follow the signals of the charts lent.
        for data in live {
            if let Some(newest) = data.bars.len().checked_sub(1) {
                engine.detector_signals(
                    &data.request.symbol,
                    data.exchange,
                    data.request.timeframe,
                    data.signals.iter().copied(),
                    data.bars[newest.saturating_sub(1)].time,
                    now,
                );
            }
        }
        // Once alerts and removed watchlist members release their readers in the same frame.
        self.runs
            .retain(|(id, symbol, _), _| engine.subjects(id).contains(symbol));
        let active: HashSet<_> = self
            .runs
            .iter()
            .flat_map(|((_, symbol, _), run)| {
                std::iter::once(run.subject(symbol, None)).chain(
                    run.studies
                        .iter()
                        .flat_map(|(_, study)| study.data_requests())
                        .map(|request| run.subject(symbol, Some(&request))),
                )
            })
            .collect();
        self.feeds.retain(|subject, _| active.contains(subject));
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{
        HistoryPage, MetricPage, MetricPoint, MetricRequest, Reply, Subscription, SubscriptionId,
    };
    use crate::model::AlertStatus;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Feed {
        requests: Mutex<Vec<HistoryRequest>>,
        subscriptions: Mutex<Vec<Subscription>>,
        stopped: Mutex<Vec<SubscriptionId>>,
    }

    fn bar(minute: i64, close: f64) -> Bar {
        let time = DateTime::from_timestamp(minute * 60, 0).unwrap();
        Bar::new(time, close, close, close, close, 10.0)
    }

    impl Datafeed for Feed {
        fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
            if request.symbol == "TURN" {
                self.requests.lock().unwrap().push(request);
                return reply.send(Ok(HistoryPage::new(
                    vec![bar(-2, 300.0), bar(-1, 200.0), bar(0, 301.0)],
                    true,
                )));
            }
            if request.symbol == "NO_CANDLES" && request.timeframe == Timeframe::Min1 {
                return reply.send(Err(FeedError::NotSupported));
            }
            // Adjusted history is 9 lower throughout, as before a 9.00 dividend.
            let shift = if request.adjusted { 9.0 } else { 0.0 };
            let bars = if request.timeframe == Timeframe::Min5 {
                vec![bar(-5, 50.0 - shift), bar(0, 150.0 - shift)]
            } else {
                vec![bar(-1, 200.0 - shift), bar(0, 300.0 - shift)]
            };
            self.requests.lock().unwrap().push(request);
            reply.send(Ok(HistoryPage::new(bars, true)));
        }

        fn subscribe(&self, subscription: Subscription) {
            self.subscriptions.lock().unwrap().push(subscription);
        }

        fn unsubscribe(&self, id: SubscriptionId) {
            self.stopped.lock().unwrap().push(id);
        }

        /// Only the symbol `HELD` has a metric: 42 from minute 0.
        fn metric_history(&self, request: MetricRequest, reply: Reply<MetricPage>) {
            reply.send(if request.symbol == "HELD" {
                Ok(MetricPage {
                    points: vec![MetricPoint::new(bar(0, 0.0).time, 42.0)],
                    end_of_history: true,
                })
            } else {
                Err(FeedError::NotSupported)
            });
        }
    }

    /// A market with more history than any request reaches.
    #[derive(Default)]
    struct DeepFeed(Mutex<Vec<Timeframe>>);

    impl Datafeed for DeepFeed {
        fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
            self.0.lock().unwrap().push(request.timeframe);
            let step = request.timeframe.duration_ms() / 60_000;
            let last = request
                .before
                .map_or(0, |before| before.timestamp() / 60 - step);
            let bars = (0..request.count as i64)
                .rev()
                .map(|n| bar(last - n * step, 100.0))
                .collect();
            reply.send(Ok(HistoryPage::new(bars, false)));
        }

        fn subscribe(&self, _: Subscription) {}

        fn unsubscribe(&self, _: SubscriptionId) {}
    }

    #[test]
    fn saved_start_reaches_back_only_on_the_source_interval() {
        let feed = Arc::new(DeepFeed::default());
        let mut evaluator = AlertEvaluator::new(feed.clone());
        let mut alert: Alert = serde_json::from_value(serde_json::json!({
            "symbol":"SYM", "timeframe":"Min5", "condition":{"Above":1000.0},
            "additional_timeframes":["Min1"],
            "additional_conditions":[{"source":"Volume","condition":{"Above":1000.0}}]
        }))
        .unwrap();
        // 6000 minutes needs a second page of 1000 five-minute bars and six of one-minute bars.
        alert.inputs = Some(Box::new(AlertInputs {
            start: Some(bar(-6000, 0.0).time),
            ..Default::default()
        }));
        let engine = AlertEngine::new().with_alerts(vec![alert]);
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        for _ in 0..8 {
            evaluator.poll(
                &engine,
                &IndicatorFactory::new(),
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
        }
        let pages = feed.0.lock().unwrap();
        let count = |timeframe| pages.iter().filter(|tf| **tf == timeframe).count();
        assert_eq!(count(Timeframe::Min5), 2, "the source chart's span");
        assert_eq!(count(Timeframe::Min1), 1, "only the initial bar count");
    }

    /// An RSI saved with EMA choice 2 under the earlier average ids restores a five-bar EMA,
    /// now choice 3 of the shared smoothing inputs.
    #[test]
    fn rsi_alert_saved_with_earlier_average_ids_evaluates() {
        use crate::model::InputValue;

        let mut alert: Alert = serde_json::from_value(serde_json::json!({
            "symbol":"SYM", "timeframe":"Min5", "source":{"Study":{"id":"3","output":1}},
            "condition":{"Above":70.0}
        }))
        .unwrap();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![crate::model::AlertStudy::new(
                3,
                "RSI",
                vec![
                    ("period".into(), InputValue::Length(14)),
                    ("ma_type".into(), InputValue::Choice(2)),
                    ("ma_length".into(), InputValue::Length(5)),
                ],
            )],
            ..Default::default()
        }));
        let run = Evaluation::new(
            &alert,
            Timeframe::Min5,
            &IndicatorFactory::new(),
            &mut HashMap::new(),
        );
        assert_eq!(run.error, None);
        let inputs = run.studies[0].1.inputs();
        let value = |id: &str| {
            inputs
                .iter()
                .find(|input| input.id == id)
                .map(|input| input.value.clone())
        };
        assert_eq!(
            (value("smoothing"), value("smoothing_length")),
            (Some(InputValue::Choice(3)), Some(InputValue::Length(5)))
        );
    }

    #[test]
    fn interval_feeds_calculate_saved_studies_independently_and_release_together() {
        let feed = Arc::new(Feed::default());
        let mut evaluator = AlertEvaluator::new(feed.clone());
        let mut factory = IndicatorFactory::new();
        factory.register("Pair mean", || Box::new(crate::studies::SMA::new(2)));
        // Means are (50+150)/2=100 on five minutes and (200+300)/2=250 on one minute.
        let mut alert: Alert = serde_json::from_value(serde_json::json!({
            "symbol":"SYM", "timeframe":"Min5", "source":{"Study":{"id":"7","output":0}},
            "condition":{"Above":90.0}, "additional_timeframes":["Min1"],
            "additional_conditions":[{"source":{"Study":{"id":"7","output":0}},"condition":{"Below":110.0}}]
        })).unwrap();
        alert.message = "{{value}} on {{timeframe}}".into();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![crate::model::AlertStudy::new(7, "Pair mean", Vec::new())],
            ..Default::default()
        }));
        #[cfg(feature = "ui")]
        let drawing_bars = [bar(-15, 80.0), bar(0, 90.0)];
        #[cfg(feature = "ui")]
        let drawing = {
            use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
            let mut drawing = Drawing::new(9, DrawingToolType::TrendLine);
            drawing.completed = true;
            drawing.extend_right = true;
            drawing.chart_points = vec![ChartPoint::new(0.0, 80.0), ChartPoint::new(1.0, 90.0)];
            drawing
        };
        #[cfg(feature = "ui")]
        {
            alert.additional_conditions.push(crate::model::AlertRule {
                source: drawing.alert_source(0),
                condition: crate::model::AlertCondition::Below(95.0),
            });
            let mut stored = serde_json::to_value(&alert).unwrap();
            stored["additional_timeframes"] = serde_json::json!(["Min1", "Min1"]);
            alert = serde_json::from_value(stored).unwrap();
        }
        #[cfg(feature = "ui")]
        // The first chart of this symbol lacks the drawing and must not hide the chart holding it.
        let live = [
            AlertData {
                request: AlertFeed::history_request("SYM", Timeframe::Hour1),
                bars: &[],
                history_complete: true,
                drawings: &[],
                signals: Vec::new(),
                exchange: None,
            },
            AlertData {
                request: AlertFeed::history_request("SYM", Timeframe::Min15),
                bars: &drawing_bars,
                history_complete: true,
                drawings: std::slice::from_ref(&drawing),
                signals: Vec::new(),
                exchange: None,
            },
        ];
        #[cfg(not(feature = "ui"))]
        let live: [AlertData<'_>; 0] = [];
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![alert])
            .on_trigger(move |alert, event| {
                sink.lock().unwrap().push((alert.clone(), event.clone()));
            });
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        let poll = |evaluator: &mut AlertEvaluator| {
            assert!(
                evaluator
                    .poll(
                        &engine,
                        &factory,
                        &live,
                        #[cfg(feature = "ui")]
                        &ctx,
                        DateTime::from_timestamp(1000, 0).unwrap()
                    )
                    .is_empty()
            );
        };
        for _ in 0..6 {
            poll(&mut evaluator);
        }
        assert_eq!(engine.alerts()[0].status, AlertStatus::Active);
        let requests = feed.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| request.symbol == "SYM"));
        assert!(
            requests
                .iter()
                .any(|request| request.timeframe == Timeframe::Min1)
        );
        assert!(
            requests
                .iter()
                .any(|request| request.timeframe == Timeframe::Min5)
        );
        drop(requests);
        let push = |timeframe, minute, close| {
            feed.subscriptions
                .lock()
                .unwrap()
                .iter()
                .find(|subscription| subscription.timeframe == timeframe)
                .unwrap()
                .sink
                .push_bar(bar(minute, close));
        };
        // Make the first processed clause false and the other true, then swap both in one poll.
        let first = evaluator
            .runs
            .values()
            .next()
            .unwrap()
            .subject("SYM", None)
            .timeframe;
        if first == Timeframe::Min5 {
            push(Timeframe::Min5, 0, 30.0); // (50+30)/2=40, below the primary threshold.
            poll(&mut evaluator);
            push(Timeframe::Min1, 1, -140.0); // (300-140)/2=80, below the secondary threshold.
            poll(&mut evaluator);
        }
        push(
            Timeframe::Min5,
            0,
            if first == Timeframe::Min5 {
                150.0
            } else {
                30.0
            },
        );
        push(
            Timeframe::Min1,
            1,
            if first == Timeframe::Min5 {
                200.0
            } else {
                -140.0
            },
        );
        poll(&mut evaluator);
        assert_eq!(
            engine.alerts()[0].status,
            AlertStatus::Active,
            "a poll must not combine old and new snapshots"
        );
        assert!(delivered.lock().unwrap().is_empty());

        // Final means are 100 and 80. The live line at minute 1 is 90+10/15, below 95;
        // evaluating it in one-minute coordinates would incorrectly produce 100.
        if first == Timeframe::Min5 {
            push(Timeframe::Min1, 1, -140.0);
        } else {
            push(Timeframe::Min5, 0, 150.0);
        }
        poll(&mut evaluator);
        assert_eq!(engine.alerts()[0].status, AlertStatus::Triggered);
        assert_eq!(feed.stopped.lock().unwrap().len(), 2);
        assert!(
            feed.subscriptions
                .lock()
                .unwrap()
                .iter()
                .all(|subscription| !subscription.sink.is_active())
        );
        let delivered = delivered.lock().unwrap();
        assert_eq!(delivered.len(), 1);
        assert_eq!(
            serde_json::to_value(&delivered[0].0).unwrap()["additional_timeframes"],
            serde_json::json!(vec!["Min1"; if cfg!(feature = "ui") { 2 } else { 1 }])
        );
        assert!(
            matches!(&delivered[0].1, crate::services::AlertEvent::TriggeredForSymbol { message, .. } if message == "100 on 5min")
        );
    }

    /// Polls `alert` on `feed` until it settles and returns the messages it fired with.
    fn fired_messages(
        feed: Arc<dyn Datafeed>,
        factory: &IndicatorFactory,
        alert: Alert,
    ) -> Vec<String> {
        let mut evaluator = AlertEvaluator::new(feed);
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![alert])
            .on_trigger(move |_, event| {
                if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                    sink.lock().unwrap().push(message.clone());
                }
            });
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        for _ in 0..6 {
            let errors = evaluator.poll(
                &engine,
                factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
            assert!(errors.is_empty(), "{errors:?}");
        }
        delivered.lock().unwrap().clone()
    }

    /// A stored condition rebuilds its saved study, without relying on a chart's instance.
    #[test]
    fn a_saved_study_condition_rebuilds_its_study_and_fires() {
        use crate::model::{AlertCondition, AlertStudy, InputValue};
        let mut alert = Alert::new("TURN", AlertCondition::Holds);
        alert.source = AlertSource::StudyCondition {
            id: "3".into(),
            condition: 0,
        };
        alert.timeframe = Some(Timeframe::Min1);
        alert.message = "{{close}} {{value}}".into();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![AlertStudy::new(
                3,
                "SuperTrend",
                vec![
                    ("atr_period".into(), InputValue::Length(1)),
                    ("multiplier".into(), InputValue::Number(1.0)),
                ],
            )],
            ..Default::default()
        }));
        assert_eq!(
            fired_messages(Arc::new(Feed::default()), &IndicatorFactory::new(), alert),
            ["301 1"]
        );
    }

    /// A saved study with a definition rebuilds from that definition when the factory has a
    /// definition constructor, falls back to the name only for saves without a definition or for
    /// factories without a constructor, and reports an error rather than falling back when the
    /// constructor returns `None`.
    #[test]
    fn saved_definitions_rebuild_the_study_an_alert_was_created_with() {
        use crate::model::{AlertCondition, AlertStudy};
        use crate::studies::{CustomIndicator, IndicatorValue};
        let created = |name: &str| {
            CustomIndicator::new(name, |bars: &[Bar]| {
                bars.iter()
                    .map(|bar| IndicatorValue::Single(bar.close))
                    .collect()
            })
            .with_definition("created")
        };
        let current = || {
            CustomIndicator::new("Signals", |bars: &[Bar]| {
                bars.iter()
                    .map(|bar| IndicatorValue::Single(-bar.close))
                    .collect()
            })
        };
        let make_alert = |study: AlertStudy| {
            let mut alert = Alert::new("SYM", AlertCondition::Above(0.0));
            alert.source = AlertSource::Study {
                id: "3".into(),
                output: 0,
            };
            alert.timeframe = Some(Timeframe::Min1);
            alert.inputs = Some(Box::new(AlertInputs {
                studies: vec![study],
                ..Default::default()
            }));
            alert
        };
        let make_factory = |with_definitions: bool| {
            let mut factory = IndicatorFactory::new();
            factory.register("Signals", move || Box::new(current()));
            if with_definitions {
                factory.set_definitions(move |name, definition, _| {
                    (definition == "created").then(|| Box::new(created(name)) as Box<dyn Indicator>)
                });
            }
            factory
        };
        // A literal saved study from before `definition` existed restores with `None`.
        let legacy: AlertStudy =
            serde_json::from_str(r#"{"id":3,"name":"Signals","inputs":[]}"#).unwrap();
        assert_eq!(legacy.definition, None);

        for (label, with_definitions, study, expected) in [
            (
                "definition rebuilt",
                true,
                AlertStudy::new(3, "Signals", Vec::new()).with_definition("created"),
                1,
            ),
            ("older save without definition", true, legacy, 0),
            (
                "factory without constructor",
                false,
                AlertStudy::new(3, "Signals", Vec::new()).with_definition("created"),
                0,
            ),
        ] {
            let factory = make_factory(with_definitions);
            assert_eq!(
                fired_messages(Arc::new(Feed::default()), &factory, make_alert(study)).len(),
                expected,
                "{label}"
            );
        }

        // When the constructor rejects the saved definition, report an error instead of falling
        // back to the study currently registered under that name.
        let factory = make_factory(true);
        let mut evaluator = AlertEvaluator::new(Arc::new(Feed::default()));
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![make_alert(
                AlertStudy::new(3, "Signals", Vec::new()).with_definition("gone"),
            )])
            .on_trigger(move |_, event| {
                if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                    sink.lock().unwrap().push(message.clone());
                }
            });
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        let mut first_errors = Vec::new();
        for poll in 0..6 {
            let errors = evaluator.poll(
                &engine,
                &factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
            if poll == 0 {
                first_errors = errors;
            } else {
                assert!(errors.is_empty(), "{errors:?}");
            }
        }
        assert_eq!(
            first_errors,
            vec![FeedError::InvalidData(
                "Alert study Signals cannot be rebuilt from its saved definition".into()
            )]
        );
        assert!(delivered.lock().unwrap().is_empty());
    }

    /// A study that calculates away from the thread decides its condition only once its run
    /// ends, two polls in: the closed bar, close 200, is read then, not skipped. One that first
    /// waits for another history also reads the bars that closed meanwhile, 300 to 302. Saved
    /// rather than restored, the alert treats the bar closed at 200 as history and fires for the
    /// one at 300, which completes while the study calculates.
    #[test]
    fn bar_close_alerts_wait_for_a_calculating_study() {
        use crate::model::{AlertCondition, AlertFrequency, AlertStudy};
        #[derive(Clone, Default)]
        struct Slow {
            runs: usize,
            closes: Vec<f64>,
            /// Whether it also reads the history of the symbol `AUX`.
            aux: bool,
            values: crate::studies::IndicatorValues,
        }
        impl Indicator for Slow {
            fn name(&self) -> &str {
                "Slow"
            }
            fn data_requests(&self) -> Vec<StudyDataRequest> {
                let aux = StudyDataRequest {
                    symbol: "AUX".into(),
                    timeframe: None,
                    metric: None,
                };
                self.aux.then_some(aux).into_iter().collect()
            }
            fn calculate(&mut self, bars: &[Bar]) {
                self.runs += 1;
                self.closes = bars.iter().map(|bar| bar.close).collect();
            }
            fn values(&self) -> &crate::studies::IndicatorValues {
                &self.values
            }
            fn colors(&self) -> Vec<egui::Color32> {
                Vec::new()
            }
            fn set_colors(&mut self, _: Vec<egui::Color32>) {}
            fn set_visible(&mut self, _: bool) {}
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(self.clone())
            }
            fn calculation(&self) -> Option<Calculation> {
                Some(if self.runs <= 2 {
                    Calculation::Running(0.5)
                } else {
                    Calculation::Done(std::time::Duration::ZERO)
                })
            }
            fn alert_conditions(&self) -> Vec<String> {
                vec!["Positive".into()]
            }
            fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
                let close = self
                    .closes
                    .get(bar)
                    .filter(|_| condition == 0 && self.runs > 2)?;
                Some(*close > 0.0)
            }
        }
        /// Holds the history of `AUX` until the test sends it.
        #[derive(Default)]
        struct Late {
            feed: Feed,
            held: Mutex<Vec<Reply<HistoryPage>>>,
        }
        impl Datafeed for Late {
            fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
                if request.symbol == "AUX" {
                    return self.held.lock().unwrap().push(reply);
                }
                self.feed.history(request, reply);
            }
            fn subscribe(&self, subscription: Subscription) {
                self.feed.subscribe(subscription);
            }
            fn unsubscribe(&self, id: SubscriptionId) {
                self.feed.unsubscribe(id);
            }
        }
        let mut factory = IndicatorFactory::new();
        factory.register("Slow", || Box::new(Slow::default()));
        factory.register("Waiting", || {
            Box::new(Slow {
                aux: true,
                ..Slow::default()
            })
        });
        let mut alert = Alert::new("SYM", AlertCondition::Holds);
        alert.source = AlertSource::StudyCondition {
            id: "3".into(),
            condition: 0,
        };
        alert.frequency = AlertFrequency::OncePerBarClose;
        alert.timeframe = Some(Timeframe::Min1);
        alert.message = "{{close}}".into();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![AlertStudy::new(3, "Slow", Vec::new())],
            ..Default::default()
        }));
        assert_eq!(
            fired_messages(Arc::new(Feed::default()), &factory, alert.clone()),
            ["200"]
        );

        // History closes 200 and 300. Polls 2 to 4 complete the bars closing at 300, 301 and 302
        // while the history of `AUX` is held, poll 5 brings it, and the run it starts ends on
        // poll 6.
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![AlertStudy::new(3, "Waiting", Vec::new())],
            ..Default::default()
        }));
        let feed = Arc::new(Late::default());
        let mut evaluator = AlertEvaluator::new(feed.clone());
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![alert.clone()])
            .on_trigger(move |_, event| {
                if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                    sink.lock().unwrap().push(message.clone());
                }
            });
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        for poll in 0..10 {
            if (2..5).contains(&poll) {
                let subscriptions = feed.feed.subscriptions.lock().unwrap();
                let main = subscriptions.iter().find(|s| s.symbol == "SYM").unwrap();
                main.sink.push_bar(bar(poll - 1, 299.0 + poll as f64));
            }
            if poll == 5 {
                let reply = feed.held.lock().unwrap().pop().unwrap();
                reply.send(Ok(HistoryPage::new(vec![bar(-1, 1.0), bar(0, 1.0)], true)));
            }
            let errors = evaluator.poll(
                &engine,
                &factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
            assert!(errors.is_empty(), "{errors:?}");
        }
        assert_eq!(*delivered.lock().unwrap(), ["200", "300", "301", "302"]);

        // Saved, not restored, the alert starts at the bar forming when its history arrives:
        // the bar that closed at 200 is history, and the one at 300, which completes while the
        // study calculates, fires.
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![AlertStudy::new(3, "Slow", Vec::new())],
            ..Default::default()
        }));
        let feed = Arc::new(Feed::default());
        let mut evaluator = AlertEvaluator::new(feed.clone());
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new().on_trigger(move |_, event| {
            if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                sink.lock().unwrap().push(message.clone());
            }
        });
        let inbox = Arc::new(crate::data::inbox::Inbox::default());
        crate::services::Alerts::save(&engine, alert, inbox.reply(0));
        for poll in 0..6 {
            // The history arrives on poll 1, while the study's first runs calculate.
            if poll == 2 {
                let subscriptions = feed.subscriptions.lock().unwrap();
                subscriptions[0].sink.push_bar(bar(1, 301.0));
            }
            let errors = evaluator.poll(
                &engine,
                &factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
            assert!(errors.is_empty(), "{errors:?}");
        }
        assert_eq!(*delivered.lock().unwrap(), ["300"]);
    }

    /// A study that calculates away from the thread whenever its bars changed, as a script
    /// study does when each run outlasts the gap between ticks, with a tick on every poll. Each
    /// run is fed the bars it began on until it ends, and the alert reads those bars: every
    /// time, the forming bar at 306 and 308, which its runs covered, then 309 once the ticks
    /// stop; once per bar close, the bar that closed at 305, once and with the run that
    /// covered it. When each run takes a poll longer and each tick opens a bar, one run covers
    /// several closes: once per bar close reads each, 305 to 308, and every time the forming
    /// bars at 306 and 309. Both conditions hold above 304. The second carries its bar's close
    /// as text: an empty message delivers it, `{{alert_message}}` reads it at each close,
    /// and the first condition leaves that placeholder as written.
    #[test]
    fn alerts_read_the_bars_each_run_of_a_calculating_study_covered() {
        use crate::model::{AlertCondition, AlertFrequency, AlertStudy};
        #[derive(Clone, Default)]
        struct Busy {
            /// The further calculations with the same bars each run takes to end.
            wait: usize,
            remaining: usize,
            seen: Vec<Bar>,
            closes: Vec<f64>,
            texts: Vec<Option<String>>,
            values: crate::studies::IndicatorValues,
        }
        impl Indicator for Busy {
            fn name(&self) -> &str {
                "Busy"
            }
            fn calculate(&mut self, bars: &[Bar]) {
                self.remaining = if bars == self.seen.as_slice() {
                    self.remaining.saturating_sub(1)
                } else {
                    self.wait
                };
                self.seen = bars.to_vec();
                if self.remaining == 0 {
                    self.closes = bars.iter().map(|bar| bar.close).collect();
                    self.texts = self
                        .closes
                        .iter()
                        .map(|close| (*close > 304.0).then(|| format!("raised {close}")))
                        .collect();
                }
            }
            fn values(&self) -> &crate::studies::IndicatorValues {
                &self.values
            }
            fn colors(&self) -> Vec<egui::Color32> {
                Vec::new()
            }
            fn set_colors(&mut self, _: Vec<egui::Color32>) {}
            fn set_visible(&mut self, _: bool) {}
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(self.clone())
            }
            fn calculation(&self) -> Option<Calculation> {
                Some(if self.remaining > 0 {
                    Calculation::Running(0.5)
                } else {
                    Calculation::Done(std::time::Duration::ZERO)
                })
            }
            fn alert_conditions(&self) -> Vec<String> {
                vec!["Above 304".into(), "Raised".into()]
            }
            fn alert_condition(&self, condition: usize, bar: usize) -> Option<bool> {
                let close = self.closes.get(bar).filter(|_| condition < 2)?;
                Some(*close > 304.0)
            }
            fn alert_message(&self, condition: usize, bar: usize) -> Option<&str> {
                self.texts.get(bar).filter(|_| condition == 1)?.as_deref()
            }
        }
        for (wait, condition, message, frequency, expected) in [
            (
                1,
                0,
                "{{close}}",
                AlertFrequency::EveryTime,
                &["306", "308", "309"][..],
            ),
            (1, 0, "{{close}}", AlertFrequency::OncePerBarClose, &["305"]),
            (
                1,
                1,
                "",
                AlertFrequency::EveryTime,
                &["raised 306", "raised 308", "raised 309"],
            ),
            (
                1,
                1,
                "{{close}}: {{alert_message}}",
                AlertFrequency::OncePerBarClose,
                &["305: raised 305"],
            ),
            (
                1,
                0,
                "{{alert_message}}",
                AlertFrequency::EveryTime,
                &["{{alert_message}}"; 3],
            ),
            (
                2,
                0,
                "{{close}}",
                AlertFrequency::EveryTime,
                &["306", "309"],
            ),
            (
                2,
                0,
                "{{close}}",
                AlertFrequency::OncePerBarClose,
                &["305", "306", "307", "308"],
            ),
            (
                2,
                1,
                "",
                AlertFrequency::EveryTime,
                &["raised 306", "raised 309"],
            ),
            (
                2,
                1,
                "{{close}}: {{alert_message}}",
                AlertFrequency::OncePerBarClose,
                &[
                    "305: raised 305",
                    "306: raised 306",
                    "307: raised 307",
                    "308: raised 308",
                ],
            ),
        ] {
            let mut factory = IndicatorFactory::new();
            factory.register("Busy", move || {
                Box::new(Busy {
                    wait,
                    ..Busy::default()
                })
            });
            let mut alert = Alert::new("SYM", AlertCondition::Holds);
            alert.source = AlertSource::StudyCondition {
                id: "3".into(),
                condition,
            };
            alert.frequency = frequency;
            alert.timeframe = Some(Timeframe::Min1);
            alert.message = message.into();
            alert.inputs = Some(Box::new(AlertInputs {
                studies: vec![AlertStudy::new(3, "Busy", Vec::new())],
                ..Default::default()
            }));
            let feed = Arc::new(Feed::default());
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                        sink.lock().unwrap().push(message.clone());
                    }
                });
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            // History closes 200 and 300. Polls 2 to 5 tick the 00:00 bar up to 305, polls 6 to 9
            // the 00:01 bar from 306 to 309, and the later polls bring nothing. With the longer
            // runs, each of polls 2 to 9 opens a bar instead: the 00:00 bar at 302 to the 00:07
            // bar at 309.
            for poll in 0..14 {
                if (2..10).contains(&poll) {
                    let minute = match wait {
                        1 if poll < 6 => 0,
                        1 => 1,
                        _ => poll - 2,
                    };
                    let subscriptions = feed.subscriptions.lock().unwrap();
                    subscriptions[0]
                        .sink
                        .push_bar(bar(minute, 300.0 + poll as f64));
                }
                let errors = evaluator.poll(
                    &engine,
                    &factory,
                    &[],
                    #[cfg(feature = "ui")]
                    &ctx,
                    DateTime::from_timestamp(1000, 0).unwrap(),
                );
                assert!(errors.is_empty(), "{errors:?}");
            }
            assert_eq!(
                *delivered.lock().unwrap(),
                expected,
                "{wait} {condition} {message:?} {frequency:?}"
            );
        }
    }

    /// `prepare_alert` saves every study of the chart with the alert; a price alert's message
    /// names study 7, which no condition tests. One-minute closes 200 and 300: the mean is 250.
    /// Study 8 is not saved, the factory does not know study 9, study 11 reads study 12, which
    /// the factory does not know either, and nothing names study 10.
    #[test]
    fn plot_placeholder_reads_a_saved_study_no_condition_tests() {
        let mut factory = IndicatorFactory::new();
        factory.register("Pair mean", || Box::new(crate::studies::SMA::new(2)));
        factory.register("Unused", || panic!("a study nothing names is not built"));
        let saved = |id, name: &str| crate::model::AlertStudy::new(id, name, Vec::new());
        let mut alert = Alert::new("SYM", crate::model::AlertCondition::Above(250.0));
        alert.timeframe = Some(Timeframe::Min1);
        let mut on_study_12 = saved(11, "Pair mean");
        on_study_12.inputs.push((
            "source".into(),
            crate::model::InputValue::Source(StudySource::Study { id: 12, plot: 0 }),
        ));
        alert.message =
            "{{close}} mean {{plot_7_0}} {{plot_8_0}} {{plot_9_0}} {{plot_11_0}}".into();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![
                saved(7, "Pair mean"),
                saved(9, "Unregistered"),
                saved(10, "Unused"),
                on_study_12,
                saved(12, "Unregistered"),
            ],
            ..Default::default()
        }));
        assert_eq!(
            fired_messages(Arc::new(Feed::default()), &factory, alert),
            ["300 mean 250 NaN NaN NaN"]
        );
    }

    /// A study made for one symbol, as an options profile is for its underlying, reads nothing
    /// on another: its alert fires on that symbol only.
    #[test]
    fn studies_follow_the_symbol_the_alert_evaluates() {
        #[derive(Clone)]
        struct Underlying(crate::studies::SMA, bool);
        impl Indicator for Underlying {
            fn name(&self) -> &str {
                "Underlying"
            }
            fn calculate(&mut self, bars: &[Bar]) {
                self.0.calculate(bars);
            }
            fn values(&self) -> &crate::studies::IndicatorValues {
                self.0.values()
            }
            fn colors(&self) -> Vec<egui::Color32> {
                self.0.colors()
            }
            fn set_colors(&mut self, colors: Vec<egui::Color32>) {
                self.0.set_colors(colors);
            }
            fn set_visible(&mut self, visible: bool) {
                self.0.set_visible(visible);
            }
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(self.clone())
            }
            fn set_chart_symbol(&mut self, symbol: &str) -> bool {
                self.1 = symbol == "SYM";
                false
            }
            fn plot_value(&self, line: usize, bar: usize) -> Option<f64> {
                self.0.plot_value(line, bar).filter(|_| self.1)
            }
        }
        let mut factory = IndicatorFactory::new();
        factory.register("Underlying", || {
            Box::new(Underlying(crate::studies::SMA::new(1), true))
        });
        for (symbol, fired) in [("SYM", 1), ("OTHER", 0)] {
            let mut alert = Alert::new(symbol, crate::model::AlertCondition::Above(0.0));
            alert.source = AlertSource::Study {
                id: "1".into(),
                output: 0,
            };
            alert.timeframe = Some(Timeframe::Min1);
            alert.inputs = Some(Box::new(AlertInputs {
                studies: vec![crate::model::AlertStudy::new(1, "Underlying", Vec::new())],
                ..Default::default()
            }));
            assert_eq!(
                fired_messages(Arc::new(Feed::default()), &factory, alert).len(),
                fired,
                "{symbol}"
            );
        }
    }

    /// A watchlist alert on a study whose extra history the feed answers with `NotSupported` for
    /// one member. The closes are 200 and 300, with volume 10 each. Without its metric the first
    /// study reads `NaN`. Without one-minute candles the second study falls back to the volume of
    /// the five-hour bars, so waiting is all that keeps a condition from testing that estimate:
    /// the two candles sum to the 20 `HELD` shows, and `NO_CANDLES` would read the same.
    #[test]
    fn stopped_history_holds_an_alert_only_for_a_study_a_condition_tests() {
        let mut factory = IndicatorFactory::new();
        factory.register("Metric", || {
            Box::new(crate::studies::MetricStudy::new(
                crate::data::MetricSeries {
                    unit: String::new(),
                    ..crate::data::MetricSeries::new(
                        "oi",
                        "Open interest",
                        crate::scales::StudyFormat::Volume,
                    )
                },
            ))
        });
        factory.register("Volume", || Box::new(crate::studies::Volume24h::new()));
        let five_hours = Timeframe::Custom(std::num::NonZeroU64::new(18_000).unwrap());
        let tested = AlertSource::Study {
            id: "7".into(),
            output: 0,
        };
        for (study, timeframe, source, threshold, lacking, expected) in [
            (
                "Metric",
                Timeframe::Min1,
                AlertSource::Price,
                250.0,
                "LACKING",
                vec!["HELD 300 42", "LACKING 300 NaN"],
            ),
            (
                "Volume",
                five_hours,
                tested,
                0.0,
                "NO_CANDLES",
                vec!["HELD 300 20"],
            ),
        ] {
            let mut alert = Alert::new("HELD", crate::model::AlertCondition::Above(threshold));
            alert.source = source;
            alert.timeframe = Some(timeframe);
            alert.watchlist = Some("list".into());
            alert.message = "{{ticker}} {{close}} {{plot_7_0}}".into();
            alert.inputs = Some(Box::new(AlertInputs {
                studies: vec![crate::model::AlertStudy::new(7, study, Vec::new())],
                ..Default::default()
            }));
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let sink = delivered.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    if let crate::services::AlertEvent::TriggeredForSymbol { message, .. } = event {
                        sink.lock().unwrap().push(message.clone());
                    }
                });
            engine.set_watchlist("list", vec!["HELD".into(), lacking.into()]);
            let mut evaluator = AlertEvaluator::new(Arc::new(Feed::default()));
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            let mut errors = Vec::new();
            for _ in 0..6 {
                errors.extend(evaluator.poll(
                    &engine,
                    &factory,
                    &[],
                    #[cfg(feature = "ui")]
                    &ctx,
                    DateTime::from_timestamp(1000, 0).unwrap(),
                ));
            }
            let mut delivered = delivered.lock().unwrap().clone();
            delivered.sort();
            assert_eq!(delivered, expected);
            assert!(
                matches!(errors.as_slice(), [FeedError::NotSupported]),
                "reported once: {errors:?}"
            );
        }
    }

    /// A feed that keys symbols without a venue prefix and reports the exchange when it
    /// resolves them, as the `SymbolSearch` example and the demo do.
    struct Listed(Feed);

    impl Datafeed for Listed {
        fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
            reply.send(Ok(Instrument::new(symbol).with_exchange("NASDAQ")));
        }

        fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
            self.0.history(request, reply);
        }

        fn subscribe(&self, subscription: Subscription) {
            self.0.subscribe(subscription);
        }

        fn unsubscribe(&self, id: SubscriptionId) {
            self.0.unsubscribe(id);
        }
    }

    #[test]
    fn exchange_placeholder_reads_the_resolved_instrument_exchange() {
        let mut alert = Alert::new("AAPL", crate::model::AlertCondition::Above(250.0));
        alert.timeframe = Some(Timeframe::Min1);
        alert.message = "{{exchange}}:{{ticker}} closed at {{close}}".into();
        assert_eq!(
            fired_messages(
                Arc::new(Listed(Feed::default())),
                &IndicatorFactory::new(),
                alert
            ),
            ["NASDAQ:AAPL closed at 300"]
        );
    }

    /// Performance measures a period that starts before every bar of a history whose feed
    /// reported its end from the first close, so an alert on its 1Y plot fires: on daily bars
    /// from the alert's own, below a day from the daily bars it requests. The bars of a saved span
    /// that starts after the first are no whole history, and it does not.
    #[test]
    fn alerts_measure_performance_from_the_first_close_of_a_whole_history() {
        use crate::model::{AlertCondition, AlertStudy, InputValue, TimezoneId};
        /// The whole history, all closed before the evaluation at 00:16:40: 30 daily bars from
        /// 2 December 1969, 80 on the first day, 100 after and 120 on 31 December, and below a
        /// day the bar that opens 31 December.
        struct Listing;
        impl Datafeed for Listing {
            fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
                let first = DateTime::from_timestamp(-30 * 86_400, 0).unwrap();
                let days = if request.timeframe == Timeframe::Day1 {
                    0..30
                } else {
                    29..30
                };
                let bars = days
                    .map(|day| {
                        let close = match day {
                            0 => 80.0,
                            29 => 120.0,
                            _ => 100.0,
                        };
                        let time = first + chrono::Duration::days(day);
                        Bar::new(time, close, close, close, close, 10.0)
                    })
                    .collect();
                reply.send(Ok(HistoryPage::new(bars, true)));
            }
        }
        // 1Y on 31 December from 2 December: 100 * (120 - 80) / 80 = 50.
        for (timeframe, start, fired) in [
            (Timeframe::Day1, None, 1),
            (
                Timeframe::Day1,
                DateTime::from_timestamp(-29 * 86_400, 0),
                0,
            ),
            (Timeframe::Hour1, None, 1),
        ] {
            let mut alert = Alert::new("NEW", AlertCondition::Above(0.0));
            alert.source = AlertSource::Study {
                id: "1".into(),
                output: 5,
            };
            alert.timeframe = Some(timeframe);
            alert.inputs = Some(Box::new(AlertInputs {
                timezone: Some(TimezoneId::utc()),
                start,
                // As saved now: a save without the switch restores the original calculation.
                studies: vec![AlertStudy::new(
                    1,
                    "Performance",
                    vec![
                        ("symbols".into(), InputValue::Text(String::new())),
                        ("original_calculation".into(), InputValue::Toggle(false)),
                    ],
                )],
                ..Default::default()
            }));
            let messages = fired_messages(Arc::new(Listing), &IndicatorFactory::new(), alert);
            assert_eq!(messages.len(), fired, "{timeframe:?}, start {start:?}");
        }
    }

    /// A detector alert follows the signals of a chart lent to the evaluator: a signal anchored
    /// in the bar before the newest fires once, with the chart's exchange, and an older one is
    /// history.
    #[test]
    fn detector_alerts_follow_the_signals_of_the_charts_lent() {
        use crate::model::{AlertCondition, Direction, Signal, SignalId, SignalShape};
        let mut alert = Alert::new("AAPL", AlertCondition::DetectorSignals("Big trades".into()));
        alert.timeframe = Some(Timeframe::Min1);
        alert.message = "{{exchange}}:{{ticker}}".into();
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let sink = delivered.clone();
        let engine = AlertEngine::new()
            .with_alerts(vec![alert])
            .on_trigger(move |_, event| {
                if let crate::services::AlertEvent::TriggeredForSymbol { time, message, .. } = event
                {
                    sink.lock().unwrap().push((*time, message.clone()));
                }
            });
        let bars = [bar(0, 1.0), bar(1, 1.0), bar(2, 1.0)];
        let marker = |id: &str, at: &Bar| {
            let shape = SignalShape::Marker {
                time: at.time,
                price: None,
                direction: Direction::Up,
            };
            Signal::new(SignalId(id.into()), shape, "Big trades")
        };
        let (old, closed) = (marker("old", &bars[0]), marker("closed", &bars[1]));
        let live = [AlertData {
            request: AlertFeed::history_request("AAPL", Timeframe::Min1),
            bars: &bars,
            history_complete: true,
            #[cfg(feature = "ui")]
            drawings: &[],
            signals: vec![&old, &closed],
            exchange: Some("NASDAQ"),
        }];
        let mut evaluator = AlertEvaluator::new(Arc::new(Feed::default()));
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        for _ in 0..2 {
            evaluator.poll(
                &engine,
                &IndicatorFactory::new(),
                &live,
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
        }
        assert_eq!(
            *delivered.lock().unwrap(),
            [(bars[1].time, "NASDAQ:AAPL".to_owned())]
        );
    }

    /// Every history request and live subscription of each watchlist member carries the session
    /// the alert watches, whatever the chart that created it showed.
    #[test]
    fn every_member_is_requested_with_the_chosen_session() {
        for hours in [(false, false), (true, false), (true, true)] {
            let feed = Arc::new(Feed::default());
            let mut alert = Alert::new("", crate::model::AlertCondition::Above(1_000.0));
            alert.watchlist = Some("list".into());
            alert.timeframe = Some(Timeframe::Min1);
            alert.inputs = Some(Box::new(AlertInputs {
                extended_hours: hours.0,
                overnight_hours: hours.1,
                ..Default::default()
            }));
            let engine = AlertEngine::new().with_alerts(vec![alert]);
            engine.set_watchlist("list", vec!["SYM".into(), "OTHER".into()]);
            let mut evaluator = AlertEvaluator::new(feed.clone());
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            for _ in 0..6 {
                let errors = evaluator.poll(
                    &engine,
                    &IndicatorFactory::new(),
                    &[],
                    #[cfg(feature = "ui")]
                    &ctx,
                    DateTime::from_timestamp(1000, 0).unwrap(),
                );
                assert!(errors.is_empty(), "{errors:?}");
            }
            let requested: Vec<_> = feed
                .requests
                .lock()
                .unwrap()
                .iter()
                .map(|live| {
                    (
                        live.symbol.clone(),
                        (live.extended_hours, live.overnight_hours),
                    )
                })
                .collect();
            let subscribed: Vec<_> = feed
                .subscriptions
                .lock()
                .unwrap()
                .iter()
                .map(|live| {
                    (
                        live.symbol.clone(),
                        (live.extended_hours, live.overnight_hours),
                    )
                })
                .collect();
            for (what, asked) in [("history", requested), ("live", subscribed)] {
                let mut symbols: Vec<_> = asked.iter().map(|(symbol, _)| symbol.as_str()).collect();
                symbols.sort_unstable();
                symbols.dedup();
                assert_eq!(symbols, ["OTHER", "SYM"], "{what} {hours:?}");
                assert!(
                    asked.iter().all(|(_, session)| *session == hours),
                    "{what} {hours:?}: {asked:?}"
                );
            }
        }
    }

    /// An alert made on a dividend-adjusted chart asks for adjusted history and live bars and
    /// fires on its closes, 291 where the prices as traded close at 300. Saved without the choice,
    /// as alerts were before they kept it, the same alert asks for and fires on the prices as
    /// traded.
    #[test]
    #[cfg(feature = "widget")]
    fn alerts_evaluate_with_the_dividend_adjustment_of_their_chart() {
        let mut chart = crate::ChartBuilder::new()
            .with_feed(Arc::new(Feed::default()))
            .with_symbol("SYM")
            .with_timeframe(Timeframe::Min1)
            .build();
        chart.set_dividend_adjusted(true);
        let mut alert = Alert::new("SYM", crate::model::AlertCondition::Above(250.0));
        alert.timeframe = Some(Timeframe::Min1);
        alert.message = "{{close}}".into();
        chart.prepare_alert(&mut alert);
        let evaluated = |alert: Alert| {
            let feed = Arc::new(Feed::default());
            let fired = fired_messages(feed.clone(), &IndicatorFactory::new(), alert);
            let requests = feed.requests.lock().unwrap();
            let subscriptions = feed.subscriptions.lock().unwrap();
            (
                fired,
                requests.iter().map(|r| r.adjusted).collect::<Vec<_>>(),
                subscriptions.iter().map(|s| s.adjusted).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            evaluated(alert.clone()),
            (vec!["291".to_owned()], vec![true], vec![true])
        );
        let mut older = serde_json::to_value(&alert).unwrap();
        let saved = older["inputs"].as_object_mut().unwrap();
        assert_eq!(saved.remove("dividend_adjusted"), Some(true.into()));
        let older: Alert = serde_json::from_value(older).unwrap();
        assert_eq!(
            evaluated(older),
            (vec!["300".to_owned()], vec![false], vec![false])
        );
    }

    /// A repeating study alert: one study 7 named `name` on one minute, `Above(100)`.
    fn repeating_alert(name: &str) -> Alert {
        let mut alert: Alert = serde_json::from_value(serde_json::json!({
            "symbol":"SYM", "timeframe":"Min1", "source":{"Study":{"id":"7","output":0}},
            "condition":{"Above":100.0}, "frequency":"EveryTime"
        }))
        .unwrap();
        alert.inputs = Some(Box::new(AlertInputs {
            studies: vec![crate::model::AlertStudy::new(7, name, Vec::new())],
            ..Default::default()
        }));
        alert
    }

    #[test]
    fn repeating_alert_keeps_its_studies_after_firing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // On a watchlist, a firing also records the member's time.
        for list in [false, true] {
            let feed = Arc::new(Feed::default());
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let built = Arc::new(AtomicUsize::new(0));
            let count = built.clone();
            let mut factory = IndicatorFactory::new();
            factory.register("Pair mean", move || {
                count.fetch_add(1, Ordering::Relaxed);
                Box::new(crate::studies::SMA::new(2))
            });
            let mut alert = repeating_alert("Pair mean");
            if list {
                alert.symbol = String::new();
                alert.watchlist = Some("list".into());
            }
            // The one-minute mean (200+300)/2=250 is above 100 on the first evaluation.
            let engine = AlertEngine::new().with_alerts(vec![alert]);
            engine.set_watchlist("list", vec!["SYM".into()]);
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            for _ in 0..4 {
                evaluator.poll(
                    &engine,
                    &factory,
                    &[],
                    #[cfg(feature = "ui")]
                    &ctx,
                    DateTime::from_timestamp(1000, 0).unwrap(),
                );
            }
            assert!(
                engine.alerts()[0].last_triggered_at.is_some(),
                "fired, list {list}"
            );
            assert_eq!(
                engine.alerts()[0].status,
                crate::model::AlertStatus::Active,
                "list {list}"
            );
            // Turning the line across the chart off changes nothing the alert monitors.
            let mut edited = engine.alerts()[0].clone();
            edited.extend_line = false;
            let inbox = Arc::new(crate::data::inbox::Inbox::default());
            crate::services::Alerts::save(&engine, edited, inbox.reply(0));
            evaluator.poll(
                &engine,
                &factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
            assert!(!engine.alerts()[0].extend_line, "list {list}");
            // One construction supplies settings; the template constructs the retained study.
            assert_eq!(built.load(Ordering::Relaxed), 2, "list {list}");
        }
    }

    #[test]
    fn display_only_edit_keeps_the_order_flow_stream() {
        use crate::services::Alerts;
        let feed = Arc::new(Feed::default());
        let mut evaluator = AlertEvaluator::new(feed.clone());
        let mut factory = IndicatorFactory::new();
        factory.register("Spread", || {
            Box::new(crate::studies::OrderFlowStudy::new(
                crate::data::OrderFlowKind::Spread,
            ))
        });
        let engine = AlertEngine::new().with_alerts(vec![repeating_alert("Spread")]);
        #[cfg(feature = "ui")]
        let ctx = egui::Context::default();
        let poll = |evaluator: &mut AlertEvaluator| {
            evaluator.poll(
                &engine,
                &factory,
                &[],
                #[cfg(feature = "ui")]
                &ctx,
                DateTime::from_timestamp(1000, 0).unwrap(),
            );
        };
        for _ in 0..3 {
            poll(&mut evaluator);
        }
        assert_eq!(feed.requests.lock().unwrap().len(), 1);
        assert_eq!(feed.subscriptions.lock().unwrap().len(), 1);
        // Turning the line across the chart off changes no condition.
        let mut edited = engine.alerts()[0].clone();
        edited.extend_line = false;
        let inbox = Arc::new(crate::data::inbox::Inbox::default());
        engine.save(edited, inbox.reply(0));
        for _ in 0..3 {
            poll(&mut evaluator);
        }
        assert!(!engine.alerts()[0].extend_line);
        // Release the locks before asserting: dropping the evaluator unsubscribes through them.
        let counts = (
            feed.stopped.lock().unwrap().len(),
            feed.requests.lock().unwrap().len(),
            feed.subscriptions.lock().unwrap().len(),
        );
        assert_eq!(
            counts,
            (0, 1, 1),
            "(unsubscribed, history requests, subscriptions)"
        );
        // A changed condition is a new evaluation with its own stream.
        let mut edited = engine.alerts()[0].clone();
        edited.condition = crate::model::AlertCondition::Above(200.0);
        engine.save(edited, inbox.reply(1));
        for _ in 0..3 {
            poll(&mut evaluator);
        }
        let counts = (
            feed.stopped.lock().unwrap().len(),
            feed.requests.lock().unwrap().len(),
            feed.subscriptions.lock().unwrap().len(),
        );
        assert_eq!(counts, (1, 2, 2));
    }

    #[cfg(feature = "ui")]
    #[test]
    fn a_position_alert_follows_its_drawing_and_starts_again_when_any_level_moves() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
        use crate::model::{AlertCondition, AlertPositionProgress};

        use AlertPositionProgress::{AwaitingEntry, Entered, StopReached, TargetReached};

        for (tool, direction) in [
            (DrawingToolType::LongPos, 1.0),
            (DrawingToolType::ShortPos, -1.0),
        ] {
            let price = |offset| 310.0 + direction * offset;
            for (reached, close) in [(Entered, 10.0), (TargetReached, 20.0), (StopReached, -20.0)] {
                for level in 0..3 {
                    let feed = Arc::new(Feed::default());
                    let mut evaluator = AlertEvaluator::new(feed.clone());
                    let mut drawing = Drawing::new(9, tool);
                    drawing.completed = true;
                    drawing.chart_points = vec![
                        ChartPoint::new(0.0, price(0.0)),
                        ChartPoint::new(5.0, price(20.0)),
                        ChartPoint::new(5.0, price(-20.0)),
                    ];
                    let mut alert = Alert::new(
                        "SYM",
                        AlertCondition::Position {
                            levels: Box::new([0, 1, 2].map(|level| drawing.alert_source(level))),
                            progress: AwaitingEntry,
                        },
                    );
                    alert.timeframe = Some(Timeframe::Min1);
                    let fired = Arc::new(Mutex::new(Vec::new()));
                    let sink = fired.clone();
                    let engine = AlertEngine::new()
                        .with_alerts(vec![
                            alert,
                            Alert::new("SYM", AlertCondition::CrossingUp(1_000.0)),
                        ])
                        .on_trigger(move |_, event| {
                            if let crate::services::AlertEvent::TriggeredForSymbol {
                                message,
                                price,
                                ..
                            } = event
                            {
                                sink.lock().unwrap().push((message.clone(), price.unwrap()));
                            }
                        });
                    let ctx = egui::Context::default();
                    let factory = IndicatorFactory::new();
                    let drawing_bars = [bar(-15, 300.0), bar(0, 300.0)];
                    let poll = |evaluator: &mut AlertEvaluator, drawing: &Drawing| {
                        assert!(
                            evaluator
                                .poll(
                                    &engine,
                                    &factory,
                                    &[AlertData {
                                        request: AlertFeed::history_request(
                                            "SYM",
                                            Timeframe::Min15
                                        ),
                                        bars: &drawing_bars,
                                        history_complete: true,
                                        drawings: std::slice::from_ref(drawing),
                                        signals: Vec::new(),
                                        exchange: None,
                                    }],
                                    &ctx,
                                    DateTime::from_timestamp(1_000, 0).unwrap(),
                                )
                                .is_empty()
                        );
                    };
                    let push = |minute, close| {
                        feed.subscriptions
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|subscription| subscription.timeframe == Timeframe::Min1)
                            .unwrap()
                            .sink
                            .push_bar(bar(minute, close));
                    };
                    for _ in 0..6 {
                        poll(&mut evaluator, &drawing);
                    }
                    for (minute, close) in [(1, price(0.0)), (2, price(5.0)), (3, price(close))] {
                        push(minute, close);
                        poll(&mut evaluator, &drawing);
                        poll(&mut evaluator, &drawing);
                    }
                    let mut expected = vec![("Position entered".to_owned(), price(0.0))];
                    if reached != Entered {
                        expected.push((reached.to_string(), price(close)));
                    }
                    assert_eq!(*fired.lock().unwrap(), expected);
                    assert!(
                        matches!(engine.alerts()[0].condition, AlertCondition::Position { progress, .. } if progress == reached)
                    );
                    let unrelated = engine.alerts()[1].clone();
                    drawing.chart_points[level].price =
                        [price(5.0), price(30.0), price(-25.0)][level];
                    poll(&mut evaluator, &drawing);
                    poll(&mut evaluator, &drawing);
                    assert_eq!(engine.alerts()[0].status, AlertStatus::Active);
                    assert!(matches!(
                        engine.alerts()[0].condition,
                        AlertCondition::Position {
                            progress: AwaitingEntry,
                            ..
                        }
                    ));
                    assert_eq!(*fired.lock().unwrap(), expected, "the edit fires nothing");
                    assert_eq!(engine.alerts()[1], unrelated);
                    let entry = drawing.chart_points[0].price;
                    let target = drawing.chart_points[1].price;
                    for (minute, close) in [(4, price(close)), (5, entry), (6, target)] {
                        push(minute, close);
                        poll(&mut evaluator, &drawing);
                        poll(&mut evaluator, &drawing);
                    }
                    expected.extend([
                        ("Position entered".into(), entry),
                        ("Position target reached".into(), target),
                    ]);
                    assert_eq!(*fired.lock().unwrap(), expected);
                    assert_eq!(engine.alerts()[0].status, AlertStatus::Triggered);
                    assert!(matches!(
                        engine.alerts()[0].condition,
                        AlertCondition::Position {
                            progress: TargetReached,
                            ..
                        }
                    ));
                    assert_eq!(engine.alerts()[1], unrelated);
                }
            }
        }
    }

    /// Sided totals are available without chart studies; unknown trades enter neither side.
    /// Forming bars fire once and the closing frequency waits for the next bar. Once and once per
    /// bar alerts on volume and the totals also evaluate each bar completed between two polls.
    #[test]
    fn footprint_metrics_alert_without_a_study() {
        use crate::model::{AlertCondition, AlertFrequency, FootprintMetric, OrderSide, Tick};
        use AlertFrequency::{OncePerBar, OncePerBarClose};
        use FootprintMetric::{BuyVolume, Delta, SellVolume};
        for timeframe in [
            Timeframe::Min1,
            Timeframe::Ticks(std::num::NonZeroU64::new(5).unwrap()),
        ] {
            let feed = Arc::new(Feed::default());
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let alerts = [
                (BuyVolume, AlertCondition::Above(10.0), OncePerBar),
                (SellVolume, AlertCondition::Above(10.0), OncePerBar),
                (Delta, AlertCondition::CrossingDown(0.0), OncePerBar),
                (BuyVolume, AlertCondition::Above(10.0), OncePerBarClose),
            ]
            .map(|(metric, condition, frequency)| {
                let mut alert = Alert::new("SYM", condition);
                alert.source = AlertSource::Footprint(metric);
                alert.timeframe = Some(timeframe);
                alert.frequency = frequency;
                // The evaluator consumes the same shape a host restores from storage.
                serde_json::from_str(&serde_json::to_string(&alert).unwrap()).unwrap()
            });
            let fired = Arc::new(Mutex::new(Vec::new()));
            let recorded = fired.clone();
            let engine =
                AlertEngine::new()
                    .with_alerts(alerts.to_vec())
                    .on_trigger(move |alert, _| {
                        recorded
                            .lock()
                            .unwrap()
                            .push((alert.source.clone(), alert.frequency));
                    });
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            let poll = |evaluator: &mut AlertEvaluator| {
                assert!(
                    evaluator
                        .poll(
                            &engine,
                            &IndicatorFactory::new(),
                            &[],
                            #[cfg(feature = "ui")]
                            &ctx,
                            DateTime::from_timestamp(1000, 0).unwrap()
                        )
                        .is_empty()
                );
            };
            for _ in 0..4 {
                poll(&mut evaluator);
            }
            let trade = |second, size, side| {
                for subscription in feed.subscriptions.lock().unwrap().iter() {
                    subscription.sink.push_tick(
                        Tick::new(
                            DateTime::from_timestamp(second, 0).unwrap(),
                            340.0,
                            size,
                            side,
                        )
                        .with_id(second as u64),
                    );
                }
            };
            trade(61, 6.0, Some(OrderSide::Buy));
            poll(&mut evaluator);
            assert!(fired.lock().unwrap().is_empty());
            trade(62, 5.0, Some(OrderSide::Buy));
            trade(63, 8.0, None);
            trade(64, 3.0, Some(OrderSide::Sell));
            poll(&mut evaluator);
            let a = (AlertSource::Footprint(BuyVolume), OncePerBar);
            let b = (AlertSource::Footprint(SellVolume), OncePerBar);
            let c = (AlertSource::Footprint(Delta), OncePerBar);
            let d = (AlertSource::Footprint(BuyVolume), OncePerBarClose);
            assert_eq!(fired.lock().unwrap().as_slice(), std::slice::from_ref(&a));
            for subscription in feed.subscriptions.lock().unwrap().iter() {
                subscription.sink.push_tick(
                    Tick::new(
                        DateTime::from_timestamp(62, 0).unwrap(),
                        340.0,
                        5.0,
                        Some(OrderSide::Buy),
                    )
                    .with_id(62)
                    .with_aggressor_order_id(7),
                );
            }
            trade(65, 9.0, Some(OrderSide::Sell));
            poll(&mut evaluator);
            // Evaluations are keyed independently, so simultaneous firings have no ordering.
            let has = |expected: &[_]| {
                let actual = fired.lock().unwrap();
                assert_eq!(actual.len(), expected.len());
                for event in expected {
                    assert!(actual.contains(event), "{actual:?}");
                }
            };
            has(&[a.clone(), b.clone(), c.clone()]);
            trade(121, 1.0, Some(OrderSide::Buy));
            poll(&mut evaluator);
            has(&[a, b, c, d]);
        }

        // Each bar completed since the previous poll is evaluated as it ended, then the forming
        // bar. Five-tick bars of 30 trades of 4 on the metric's side and one more: once per bar
        // fires for each of the six completed bars whether polled after each trade or after
        // every six, and once fires on the first. One-minute bars: 1, 20 and 1 in a bar that
        // completes before the next poll reach 10 once.
        let five = Timeframe::Ticks(std::num::NonZeroU64::new(5).unwrap());
        let sizes: Vec<_> = (0..31).map(|n| (61 + n, 4.0)).collect();
        let rows = [
            (
                five,
                sizes.clone(),
                (1..=31).collect::<Vec<usize>>(),
                [6, 1],
            ),
            (five, sizes, vec![6, 12, 18, 24, 30, 31], [6, 1]),
            (
                Timeframe::Min1,
                vec![(61, 1.0), (62, 20.0), (63, 1.0), (121, 1.0)],
                vec![1, 4],
                [1, 1],
            ),
        ];
        let sources = [
            (AlertSource::Footprint(BuyVolume), OrderSide::Buy),
            (AlertSource::Footprint(SellVolume), OrderSide::Sell),
            (AlertSource::Footprint(Delta), OrderSide::Buy),
            (AlertSource::Volume, OrderSide::Buy),
        ];
        for (row, (timeframe, trades, polls, expected)) in rows.into_iter().enumerate() {
            for (source, side) in &sources {
                let feed = Arc::new(Feed::default());
                let mut evaluator = AlertEvaluator::new(feed.clone());
                let alerts = [OncePerBar, AlertFrequency::Once].map(|frequency| {
                    let mut alert = Alert::new("SYM", AlertCondition::Above(10.0));
                    alert.source = source.clone();
                    alert.timeframe = Some(timeframe);
                    alert.frequency = frequency;
                    alert
                });
                let fired = Arc::new(Mutex::new(Vec::new()));
                let recorded = fired.clone();
                let engine = AlertEngine::new()
                    .with_alerts(alerts.to_vec())
                    .on_trigger(move |alert, _| recorded.lock().unwrap().push(alert.frequency));
                #[cfg(feature = "ui")]
                let ctx = egui::Context::default();
                let poll = |evaluator: &mut AlertEvaluator| {
                    let errors = evaluator.poll(
                        &engine,
                        &IndicatorFactory::new(),
                        &[],
                        #[cfg(feature = "ui")]
                        &ctx,
                        DateTime::from_timestamp(1000, 0).unwrap(),
                    );
                    assert!(errors.is_empty(), "{errors:?}");
                };
                for _ in 0..4 {
                    poll(&mut evaluator);
                }
                for (n, (second, size)) in trades.iter().enumerate() {
                    for subscription in feed.subscriptions.lock().unwrap().iter() {
                        subscription.sink.push_tick(
                            Tick::new(
                                DateTime::from_timestamp(*second, 0).unwrap(),
                                340.0,
                                *size,
                                Some(*side),
                            )
                            .with_id(*second as u64),
                        );
                    }
                    if polls.contains(&(n + 1)) {
                        poll(&mut evaluator);
                    }
                }
                let fired = fired.lock().unwrap();
                let count = |frequency| fired.iter().filter(|f| **f == frequency).count();
                assert_eq!(
                    [count(OncePerBar), count(AlertFrequency::Once)],
                    expected,
                    "row {row}, {source:?}"
                );
            }
        }

        // Balanced fractional sides must stay at zero, in either execution order.
        for (first, opposite) in [
            (OrderSide::Buy, OrderSide::Sell),
            (OrderSide::Sell, OrderSide::Buy),
        ] {
            let feed = Arc::new(Feed::default());
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let alerts = [
                AlertCondition::Below(0.0),
                AlertCondition::Above(0.0),
                AlertCondition::Crossing(0.0),
                AlertCondition::CrossingUp(0.0),
                AlertCondition::CrossingDown(0.0),
            ]
            .map(|condition| {
                let mut alert = Alert::new("SYM", condition);
                alert.source = AlertSource::Footprint(Delta);
                alert.timeframe = Some(Timeframe::Min1);
                alert.frequency = OncePerBar;
                alert
            });
            let engine = AlertEngine::new().with_alerts(alerts.to_vec());
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            let poll = |evaluator: &mut AlertEvaluator| {
                assert!(
                    evaluator
                        .poll(
                            &engine,
                            &IndicatorFactory::new(),
                            &[],
                            #[cfg(feature = "ui")]
                            &ctx,
                            DateTime::from_timestamp(1000, 0).unwrap(),
                        )
                        .is_empty()
                );
            };
            for _ in 0..4 {
                poll(&mut evaluator);
            }
            let mut footprint =
                crate::data::Footprint::new(BarClock::new(Timeframe::Min1), 1.0, 1).unwrap();
            for (minute, sizes) in [(1, [1.0, 0.5, 0.5]), (2, [0.3, 0.1, 0.2])] {
                for (offset, (size, side)) in sizes
                    .into_iter()
                    .zip([first, opposite, opposite])
                    .enumerate()
                {
                    let second = minute * 60 + offset as i64 + 1;
                    let trade = Tick::new(
                        DateTime::from_timestamp(second, 0).unwrap(),
                        340.0,
                        size,
                        Some(side),
                    )
                    .with_id(second as u64);
                    footprint.push(&trade).unwrap();
                    for subscription in feed.subscriptions.lock().unwrap().iter() {
                        subscription.sink.push_tick(trade.clone());
                    }
                }
                poll(&mut evaluator);
                assert_eq!(footprint.bars().values().next_back().unwrap().delta(), 0.0);
                assert!(
                    engine.triggers().is_empty(),
                    "{first:?}, minute {minute}: {:?}",
                    engine.triggers()
                );
            }
        }
    }

    /// Trades through a level, or out of a channel and back, that one poll folds into the bar
    /// fire the alert once.
    #[test]
    fn a_level_or_channel_traded_between_two_polls_fires_once() {
        use crate::model::AlertCondition;
        for condition in [
            AlertCondition::CrossingUp(350.0),
            AlertCondition::ExitingChannel {
                lower: 330.0,
                upper: 350.0,
            },
        ] {
            let feed = Arc::new(Feed::default());
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let mut alert = Alert::new("SYM", condition.clone());
            alert.timeframe = Some(Timeframe::Min1);
            alert.frequency = crate::model::AlertFrequency::EveryTime;
            let fired = Arc::new(Mutex::new(0));
            let count = fired.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, _| *count.lock().unwrap() += 1);
            #[cfg(feature = "ui")]
            let ctx = egui::Context::default();
            let poll = |evaluator: &mut AlertEvaluator| {
                evaluator.poll(
                    &engine,
                    &IndicatorFactory::new(),
                    &[],
                    #[cfg(feature = "ui")]
                    &ctx,
                    DateTime::from_timestamp(1000, 0).unwrap(),
                );
            };
            for _ in 0..4 {
                poll(&mut evaluator);
            }
            let trade = |second, price| {
                feed.subscriptions.lock().unwrap()[0]
                    .sink
                    .push_tick(crate::model::Tick::new(
                        DateTime::from_timestamp(second, 0).unwrap(),
                        price,
                        1.0,
                        None,
                    ));
            };
            trade(61, 340.0);
            poll(&mut evaluator);
            assert_eq!(*fired.lock().unwrap(), 0, "{condition:?}");
            trade(62, 360.0);
            trade(63, 340.0);
            poll(&mut evaluator);
            poll(&mut evaluator);
            assert_eq!(*fired.lock().unwrap(), 1, "{condition:?}");
        }
    }
}
