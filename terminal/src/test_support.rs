//! A deterministic feed, in-memory storage and frame helpers for the terminal's tests.

use super::{Action, Terminal};
use chrono::{NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc, Weekday};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use egui_charts::data::{
    Datafeed, FeedCapabilities, FeedError, HistoryPage, HistoryRequest, OptionChainQuery,
    OptionChainSink, OptionKind, OptionQuote, Reply,
};
use egui_charts::model::{Bar, FeedService, Instrument, Session, SessionWindow, TimezoneId};
use egui_charts::services::{Revision, SaveOutcome, Storage, StoreKind, Versioned};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// A window size in which every top toolbar control fits.
pub(super) const SIZE: Vec2 = Vec2::new(1440.0, 900.0);

/// History of 500 bars ending on 2 January 2026 for every symbol and interval, without live
/// updates. AAPL trades on weekdays in New York, EURUSD on weekdays around the clock and
/// BTCUSD always.
pub(super) struct TestFeed;

impl TestFeed {
    const BARS: i32 = 500;
    const OPTION_SYMBOL: &str = "AAPL";
    const OPTION_STRIKES: [f64; 5] = [170.0, 175.0, 180.0, 185.0, 190.0];

    pub(super) fn option_dates() -> Vec<NaiveDate> {
        let today = Utc::now().date_naive();
        vec![today + TimeDelta::days(30), today + TimeDelta::days(60)]
    }

    fn instrument(symbol: &str) -> Instrument {
        let weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        let time = |hour, minute| NaiveTime::from_hms_opt(hour, minute, 0).unwrap();
        let instrument = Instrument::new(symbol);
        match symbol {
            "AAPL" => instrument
                .with_exchange("NASDAQ")
                .with_price_decimals(2)
                .with_time_zone(
                    TimezoneId::named("America/New_York").unwrap_or_else(TimezoneId::utc),
                )
                .with_session(Session::new([SessionWindow::new(
                    weekdays,
                    time(9, 30),
                    time(16, 0),
                )]))
                .with_services([FeedService::OptionChain]),
            "EURUSD" => instrument
                .with_exchange("FX")
                .with_price_decimals(5)
                .with_session(Session::new([SessionWindow::new(
                    weekdays,
                    time(0, 0),
                    time(0, 0),
                )]))
                .with_services([]),
            "BTCUSD" => instrument
                .with_exchange("Crypto")
                .with_price_decimals(2)
                .with_session(Session::new(Vec::new()))
                .with_services([]),
            _ => instrument.with_services([]),
        }
    }

    fn base_price(symbol: &str) -> f64 {
        match symbol {
            "EURUSD" => 1.08,
            "BTCUSD" => 60_000.0,
            _ => 180.0,
        }
    }
}

impl Datafeed for TestFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(
            FeedCapabilities::new().with_services([FeedService::OptionChain])
        ));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        reply.send(Ok(Self::instrument(symbol)));
    }

    fn option_expiries(&self, underlying: &str, reply: Reply<Vec<NaiveDate>>) {
        if underlying == Self::OPTION_SYMBOL {
            reply.send(Ok(Self::option_dates()));
        } else {
            reply.send(Err(FeedError::NotSupported));
        }
    }

    fn option_chain(&self, query: OptionChainQuery, sink: OptionChainSink) {
        if query.symbol != Self::OPTION_SYMBOL {
            sink.report_error(FeedError::NotSupported);
            return;
        }
        let time = query.as_of.unwrap_or_else(Utc::now);
        let mut rows = Vec::new();
        for expiry in Self::option_dates() {
            if !query.expiries.contains(&expiry) {
                continue;
            }
            for strike in Self::OPTION_STRIKES {
                for kind in [OptionKind::Call, OptionKind::Put] {
                    let side = match kind {
                        OptionKind::Call => "C",
                        _ => "P",
                    };
                    let mut row = OptionQuote::new(
                        format!("{}-{expiry}-{strike}-{side}", query.symbol),
                        expiry,
                        strike,
                        kind,
                        time,
                    );
                    row.multiplier = Some(100.0);
                    row.bid = Some(2.0);
                    row.ask = Some(2.2);
                    row.last = Some(2.1);
                    row.volume = Some(1_000.0);
                    row.open_interest = Some(5_000.0);
                    row.implied_volatility = Some(0.25);
                    row.underlying_price = Some(Self::base_price(Self::OPTION_SYMBOL));
                    rows.push(row);
                }
            }
        }
        let _ = sink.push(rows);
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        let end = Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap();
        let step = TimeDelta::milliseconds(request.timeframe.duration_ms());
        let base = Self::base_price(&request.symbol);
        let close = |i: i32| base * (1.0 + 0.02 * (f64::from(i) * 0.3).sin());
        let bars: Vec<_> = (0..Self::BARS)
            .map(|i| {
                let (open, close) = (close(i - 1), close(i));
                Bar::new(
                    end - step * (Self::BARS - i),
                    open,
                    open.max(close) * 1.002,
                    open.min(close) * 0.998,
                    close,
                    1_000.0 + f64::from(i % 7) * 100.0,
                )
            })
            .filter(|bar| request.before.is_none_or(|before| bar.time < before))
            .collect();
        let start = bars.len().saturating_sub(request.count);
        reply.send(Ok(HistoryPage::new(bars[start..].to_vec(), start == 0)));
    }
}

/// A history-only feed that resolves `AAPL` without the option-chain service, so a test can
/// rebind a chart to [`TestFeed`] and observe the chooser follow the active feed.
pub(super) struct PlainFeed;

impl Datafeed for PlainFeed {
    fn capabilities(&self, reply: Reply<FeedCapabilities>) {
        reply.send(Ok(FeedCapabilities::new()));
    }

    fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
        reply.send(Ok(TestFeed::instrument(symbol).with_services([])));
    }

    fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
        TestFeed.history(request, reply);
    }
}

/// Documents held in memory with a revision each, answered at once unless held.
#[derive(Default)]
pub(super) struct MemoryStorage {
    documents: Mutex<HashMap<(StoreKind, String), Versioned>>,
    /// The writes made while held, applied and answered by [`MemoryStorage::release`].
    held: Mutex<Option<Vec<HeldWrite>>>,
    reject_scripts_list: AtomicBool,
}

/// The arguments of a `save_versioned` call that [`MemoryStorage`] holds.
type HeldWrite = (
    StoreKind,
    String,
    String,
    Option<Revision>,
    Reply<SaveOutcome>,
);

impl MemoryStorage {
    pub(super) fn fail_next_script_list(&self) {
        self.reject_scripts_list.store(true, Ordering::Relaxed);
    }

    /// The document `name` of `kind`.
    pub(super) fn get(&self, kind: StoreKind, name: &str) -> Option<String> {
        let documents = self.documents.lock().unwrap();
        documents
            .get(&(kind, name.into()))
            .map(|stored| stored.document.clone())
    }

    /// Holds every write unapplied and unanswered until [`release`](Self::release), as a storage
    /// that answers later does.
    pub(super) fn hold(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    /// Applies and answers the held writes in order, and answers writes at once again.
    pub(super) fn release(&self) {
        let held = self.held.lock().unwrap().take().unwrap_or_default();
        for (kind, name, document, expected, reply) in held {
            self.save_versioned(kind, &name, document, expected, reply);
        }
    }

    /// Fails the pending writes, simulating a host that cannot persist them.
    pub(super) fn reject_held(&self) {
        let held = self.held.lock().unwrap().take().unwrap_or_default();
        for (_, _, _, _, reply) in held {
            reply.send(Err(egui_charts::data::FeedError::Network(
                "Write refused".into(),
            )));
        }
    }

    /// Stores `document` as `name` of `kind` at the next revision, and returns that revision.
    fn put(&self, kind: StoreKind, name: &str, document: String) -> Revision {
        let mut documents = self.documents.lock().unwrap();
        let key = (kind, name.to_owned());
        let next = documents
            .get(&key)
            .map_or(1, |stored| stored.revision.0.parse::<u64>().unwrap() + 1);
        let revision = Revision(next.to_string());
        documents.insert(key, Versioned::new(document, revision.clone()));
        revision
    }
}

impl Storage for MemoryStorage {
    fn list(&self, kind: StoreKind, reply: Reply<Vec<String>>) {
        if kind == StoreKind::Scripts && self.reject_scripts_list.swap(false, Ordering::Relaxed) {
            return reply.send(Err(egui_charts::data::FeedError::Network(
                "Scripts temporarily unavailable".into(),
            )));
        }
        let names = self
            .documents
            .lock()
            .unwrap()
            .keys()
            .filter(|(k, _)| *k == kind)
            .map(|(_, name)| name.clone())
            .collect();
        reply.send(Ok(names));
    }

    fn load(&self, kind: StoreKind, name: &str, reply: Reply<Option<String>>) {
        reply.send(Ok(self.get(kind, name)));
    }

    fn save(&self, kind: StoreKind, name: &str, document: String, reply: Reply<()>) {
        self.put(kind, name, document);
        reply.send(Ok(()));
    }

    fn delete(&self, kind: StoreKind, name: &str, reply: Reply<()>) {
        self.documents.lock().unwrap().remove(&(kind, name.into()));
        reply.send(Ok(()));
    }

    fn load_versioned(&self, kind: StoreKind, name: &str, reply: Reply<Option<Versioned>>) {
        let stored = self
            .documents
            .lock()
            .unwrap()
            .get(&(kind, name.into()))
            .cloned();
        reply.send(Ok(stored));
    }

    fn save_versioned(
        &self,
        kind: StoreKind,
        name: &str,
        document: String,
        expected: Option<Revision>,
        reply: Reply<SaveOutcome>,
    ) {
        if let Some(held) = self.held.lock().unwrap().as_mut() {
            return held.push((kind, name.to_owned(), document, expected, reply));
        }
        let stored = self
            .documents
            .lock()
            .unwrap()
            .get(&(kind, name.into()))
            .cloned();
        if stored.as_ref().map(|stored| &stored.revision) != expected.as_ref() {
            return reply.send(Ok(SaveOutcome::Conflict(stored)));
        }
        reply.send(Ok(SaveOutcome::Saved(self.put(kind, name, document))));
    }
}

/// What one frame returned and the accessible labels it laid out.
pub(super) struct Frame {
    /// What [`Terminal::show`] returned.
    pub(super) actions: Vec<Action>,
    labels: Vec<(String, Pos2)>,
    painted_labels: Vec<(String, Pos2, bool)>,
    pub(super) text_input: Option<Pos2>,
}

impl Frame {
    /// The centre of the first control or text labelled `label`.
    pub(super) fn text_at(&self, label: &str) -> Option<Pos2> {
        self.labels
            .iter()
            .find_map(|(text, pos)| (text == label).then_some(*pos))
    }

    /// The centre of text the frame painted, even when a window is not yet accessible.
    pub(super) fn painted_text_at(&self, label: &str) -> Option<Pos2> {
        self.painted_labels
            .iter()
            .find_map(|(text, pos, _)| (text == label).then_some(*pos))
    }

    /// The centre of the first colour-font text labelled `label`.
    pub(super) fn painted_colour_text_at(&self, label: &str) -> Option<Pos2> {
        self.painted_labels
            .iter()
            .find_map(|(text, pos, colour)| (text == label && *colour).then_some(*pos))
    }

    /// Every text label painted in the chart, including canvas price and time axes.
    pub(super) fn painted_texts(&self) -> impl Iterator<Item = &str> {
        self.painted_labels.iter().map(|(text, ..)| text.as_str())
    }

    /// The centre of the first control or text whose label starts with `prefix`.
    pub(super) fn text_starting_with(&self, prefix: &str) -> Option<Pos2> {
        self.labels
            .iter()
            .find_map(|(text, pos)| text.starts_with(prefix).then_some(*pos))
    }
}

/// Runs one frame of `terminal` in a window of `size`, a tenth of a second after the last.
pub(super) fn frame(terminal: &mut Terminal, size: Vec2, events: Vec<Event>) -> Frame {
    frame_with(terminal, size, events, |_| {})
}

/// Runs one frame like [`frame`], with the input adjusted by `input`.
pub(super) fn frame_with(
    terminal: &mut Terminal,
    size: Vec2,
    events: Vec<Event>,
    input: impl FnOnce(&mut RawInput),
) -> Frame {
    let ctx = terminal.ctx.clone().unwrap_or_default();
    ctx.enable_accesskit();
    let mut raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(ctx.input(|i| i.time) + 0.1),
        events,
        ..Default::default()
    };
    input(&mut raw);
    let mut actions = Vec::new();
    let output = ctx.run_ui(raw, |ui| actions = terminal.show(ui));
    let mut labels = Vec::new();
    let mut text_input = None;
    for (_, node) in output
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|update| &update.nodes)
    {
        let Some(bounds) = node.bounds() else {
            continue;
        };
        let centre = Pos2::new(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        if node.role() == egui::accesskit::Role::TextInput {
            text_input = Some(centre);
        }
        if let Some(label) = node.label() {
            labels.push((label.to_owned(), centre));
        }
    }
    let mut pending: Vec<_> = output.shapes.iter().map(|clipped| &clipped.shape).collect();
    let mut painted_labels = Vec::new();
    while let Some(shape) = pending.pop() {
        match shape {
            egui::Shape::Vec(shapes) => pending.extend(shapes),
            egui::Shape::Text(text) => {
                let colour = text
                    .galley
                    .rows
                    .iter()
                    .any(|row| row.glyphs.iter().any(|glyph| glyph.is_color));
                painted_labels.push((
                    text.galley.text().to_owned(),
                    text.pos + text.galley.size() / 2.0,
                    colour,
                ));
            }
            _ => {}
        }
    }
    output.drop_without_applying_deltas();
    Frame {
        actions,
        labels,
        painted_labels,
        text_input,
    }
}

/// A press of `key` with `modifiers`.
pub(super) fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Moves the pointer to `pos` and clicks there, over three frames, and returns what they
/// returned.
pub(super) fn click(terminal: &mut Terminal, size: Vec2, pos: Pos2) -> Vec<Action> {
    let mut actions = frame(terminal, size, vec![Event::PointerMoved(pos)]).actions;
    for pressed in [true, false] {
        let button = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        actions.extend(frame(terminal, size, vec![button]).actions);
    }
    actions
}
