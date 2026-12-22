//! Host replay wiring: source history, start selection, checkpoints and layout scope.

use super::{DemoApp, live::LiveFeed};
use chrono::{DateTime, Utc};
use egui_charts::data::{MarketEvent, OrderEvent, RecordingWriter, ReplayDriver, ReplayEvent};
use egui_charts::model::{Bar, BarClock, Tick, Timeframe, TimezoneId};
use egui_charts::ui::floating_replay_control::ReplayControlAction;
use egui_charts::ui::replay::{
    ReplayAction, ReplayChart, ReplayController, ReplayScope, ReplayStartAction,
    ReplayToolbarAction, ReplayTradingChoice, paint_start_line,
};
use egui_charts::ui::strategy_report::StrategyReportAction;
use egui_charts::ui::timeframe_toolbar::SessionType;
use egui_charts::widget::{ChartLinkGroups, SeriesId};
use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::sync::Arc;

/// Keep at most five minutes and 8 MiB of encoded events per symbol subscription, in chunks
/// beginning with a book snapshot. Checkpoint before the next execution after a minute or 1 MiB.
const CAPTURE_BYTES: usize = 8 * 1024 * 1024;

/// The chart-only folder that keeps drawings placed on a replaying chart off the live charts
/// of its symbol until the user shares it.
const PRACTICE_FOLDER: &str = "Practice";

/// Memory a recording driver keeps seek checkpoints in; the web build shares its memory with the
/// recording itself.
const REPLAY_CHECKPOINT_BYTES: usize = 32 << 20;

/// A replay move held while the replay trading prompt asks about the account.
pub(super) enum ReplayMove {
    /// A step back or a jump to the start from the replay bar.
    Control(ReplayControlAction),
    /// A move back or a finished replay's restart from the standalone toolbar.
    Toolbar(ReplayToolbarAction),
    /// A new start at this bar of [`DemoApp::replay_start_bars`].
    StartAt(usize),
    /// A new start at this time of the open recording.
    Recording(DateTime<Utc>),
}

pub(super) struct Capture {
    chunks: VecDeque<(DateTime<Utc>, RecordingWriter<Vec<u8>>)>,
    bytes: usize,
    sequence: u64,
    pub(super) detectors: Option<Arc<egui_charts::services::OrderFlowDetectors>>,
}

impl Capture {
    pub(super) fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            sequence: 0,
            detectors: None,
        }
    }

    pub(super) fn needs_checkpoint(&self, time: DateTime<Utc>) -> bool {
        self.chunks.back().is_none_or(|(start, writer)| {
            time - *start >= chrono::TimeDelta::minutes(1) || writer.get_ref().len() >= 1024 * 1024
        })
    }

    pub(super) fn push(&mut self, symbol: &str, time: DateTime<Utc>, event: MarketEvent) {
        if let Some(detectors) = &self.detectors {
            detectors.push(symbol, time, &event);
        }
        self.record(symbol, time, event);
    }

    /// A retention checkpoint repeats known book state without resetting live detectors.
    pub(super) fn record(&mut self, symbol: &str, time: DateTime<Utc>, event: MarketEvent) {
        if matches!(
            event,
            MarketEvent::DepthSnapshot { .. } | MarketEvent::OrderSnapshot { .. }
        ) {
            let writer = RecordingWriter::new(Vec::new()).expect("memory recording");
            self.bytes += writer.get_ref().len();
            self.chunks.push_back((time, writer));
        }
        // Executions from before subscription have no recorded book to replay with them.
        let Some((_, writer)) = self.chunks.back_mut() else {
            return;
        };
        let before = writer.get_ref().len();
        writer
            .write(&ReplayEvent::new(symbol, time, self.sequence, event))
            .expect("generated market event");
        self.bytes += writer.get_ref().len() - before;
        self.sequence += 1;
        while self.chunks.len() > 1
            && (self.bytes > CAPTURE_BYTES
                || self
                    .chunks
                    .front()
                    .is_some_and(|(start, _)| time - *start > chrono::TimeDelta::minutes(5)))
        {
            self.bytes -= self.chunks.pop_front().unwrap().1.get_ref().len();
        }
    }

    pub(super) fn read_into(&self, events: &mut Vec<ReplayEvent>) {
        for (_, writer) in &self.chunks {
            let mut reader = egui_charts::data::RecordingReader::new(writer.get_ref().as_slice())
                .expect("memory recording");
            while let Some(event) = reader.read().expect("memory recording") {
                events.push(event);
            }
        }
    }
}

const MAX_RECORDING_BYTES: usize = CAPTURE_BYTES + 8192;
const MAX_RECORDING_EVENTS: usize = 200_000;
const RECORDING_MAGIC: &[u8; 8] = b"EGCDEMO1";

/// Local file delivery and bounded decoding stay separate from the current workspace.
#[derive(Default)]
pub(super) struct RecordingFiles {
    selected: Option<std::sync::mpsc::Receiver<Result<Option<Vec<u8>>, String>>>,
    parsing: Option<RecordingImport>,
    pub(super) opened: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RecordingInstrument {
    symbol: String,
    description: Option<String>,
    exchange: Option<String>,
    currency: Option<String>,
    unit: Option<String>,
    tick_size: f64,
    price_decimals: Option<u8>,
    #[serde(default)]
    time_zone: Option<egui_charts::model::TimezoneId>,
    #[serde(default)]
    session: Option<egui_charts::model::Session>,
}

impl RecordingInstrument {
    fn new(instrument: &egui_charts::model::Instrument) -> Result<Self, String> {
        Ok(Self {
            symbol: instrument.symbol.clone(),
            description: instrument.description.clone(),
            exchange: instrument.exchange.clone(),
            currency: instrument.currency.clone(),
            unit: instrument.unit.clone(),
            tick_size: instrument
                .tick_size
                .ok_or("Recording requires an instrument tick size")?,
            price_decimals: instrument.price_decimals,
            time_zone: instrument.time_zone.clone(),
            session: instrument.session.clone(),
        })
    }

    fn is_valid(&self) -> bool {
        !self.symbol.is_empty()
            && self.tick_size.is_finite()
            && self.tick_size > 0.0
            && self.price_decimals.is_none_or(|n| n <= 12)
    }

    fn instrument(&self) -> egui_charts::model::Instrument {
        let mut instrument =
            egui_charts::model::Instrument::new(&self.symbol).with_tick_size(self.tick_size);
        instrument.description = self.description.clone();
        instrument.exchange = self.exchange.clone();
        instrument.currency = self.currency.clone();
        instrument.unit = self.unit.clone();
        instrument.price_decimals = self.price_decimals;
        instrument.time_zone = self.time_zone.clone();
        instrument.session = self.session.clone();
        instrument
    }
}

struct RecordingImport {
    instrument: RecordingInstrument,
    bytes: Vec<u8>,
    offset: usize,
    header: usize,
    events: Vec<ReplayEvent>,
}

struct LoadedRecording {
    driver: Arc<ReplayDriver>,
    instrument: egui_charts::model::Instrument,
    bars: Vec<Bar>,
    /// The events the driver plays, which a saved replay session keeps.
    recording: Arc<ReplayRecording>,
}

impl RecordingImport {
    fn new(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > MAX_RECORDING_BYTES {
            return Err("Recording exceeds the 8 MiB event limit".into());
        }
        if bytes.get(..8) != Some(RECORDING_MAGIC.as_slice()) {
            return Err("Choose a supported demo recording (.egcreplay)".into());
        }
        let length = bytes.get(8..12).ok_or("Truncated recording metadata")?;
        let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
        if length > 4096 {
            return Err("Recording metadata exceeds 4 KiB".into());
        }
        let header = 12 + length;
        let instrument: RecordingInstrument = serde_json::from_slice(
            bytes
                .get(12..header)
                .ok_or("Truncated recording metadata")?,
        )
        .map_err(|e| format!("Invalid recording metadata: {e}"))?;
        if !instrument.is_valid() {
            return Err("Invalid recording instrument or tick size".into());
        }
        // Validate the binary version before any workspace state can change.
        egui_charts::data::RecordingReader::new(bytes.get(header..).ok_or("Missing event stream")?)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            instrument,
            bytes,
            offset: header + 8,
            header,
            events: Vec::new(),
        })
    }

    /// At most 512 records or 64 KiB per UI frame, plus one book snapshot capped at 1 MiB.
    fn read_batch(&mut self) -> Result<bool, String> {
        use std::io::Read;
        let start_offset = self.offset;
        for _ in 0..512 {
            if self.offset == self.bytes.len() {
                return Ok(true);
            }
            if self.events.len() == MAX_RECORDING_EVENTS {
                return Err("Recording exceeds 200000 events".into());
            }
            let start = self.offset;
            let length = self
                .bytes
                .get(start..start + 4)
                .ok_or("Truncated event length")?;
            let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
            if length > 1024 * 1024 {
                return Err("A recording event exceeds 1 MiB".into());
            }
            let end = start + 4 + length;
            let frame = self
                .bytes
                .get(start..end)
                .ok_or("Truncated recording event")?;
            let header = &self.bytes[self.header..self.header + 8];
            let mut reader = egui_charts::data::RecordingReader::new(header.chain(frame))
                .map_err(|e| e.to_string())?;
            let event = reader
                .read()
                .map_err(|e| e.to_string())?
                .ok_or("Missing recording event")?;
            if event.symbol != self.instrument.symbol {
                return Err("Recording contains a different instrument".into());
            }
            if self
                .events
                .last()
                .is_some_and(|last| (last.time, last.sequence) >= (event.time, event.sequence))
            {
                return Err("Recording events must be ordered by time and sequence".into());
            }
            self.events.push(event);
            self.offset = end;
            if self.offset - start_offset >= 64 * 1024 {
                break;
            }
        }
        Ok(self.offset == self.bytes.len())
    }

    fn finish(self) -> Result<LoadedRecording, String> {
        if !matches!(
            self.events.first().map(|e| &e.event),
            Some(MarketEvent::DepthSnapshot { .. } | MarketEvent::OrderSnapshot { .. })
        ) {
            return Err("Recording must begin with a book snapshot".into());
        }
        if self.events.last().is_some_and(|e| {
            e.time
                .checked_add_signed(chrono::TimeDelta::nanoseconds(1))
                .is_none()
        }) {
            return Err("Recording time is outside the playback range".into());
        }
        let instrument = self.instrument.instrument();
        let trades: Vec<_> = self.events.iter().filter_map(execution).cloned().collect();
        if trades.is_empty() {
            return Err("Recording has no executions to replay".into());
        }
        let bars = egui_charts::data::aggregate_trades_with_tick_size(
            &trades,
            BarClock::new(Timeframe::Ticks(NonZeroU64::MIN)),
            instrument.tick_size,
        )
        .map_err(|e| e.to_string())?;
        let driver = ReplayDriver::new(self.events.clone(), vec![instrument.clone()])
            .map_err(|e| e.to_string())?;
        driver.set_checkpoint_budget(REPLAY_CHECKPOINT_BYTES);
        Ok(LoadedRecording {
            driver: Arc::new(driver),
            recording: Arc::new(ReplayRecording {
                events: self.events,
                instruments: vec![instrument.clone()],
                saved: std::sync::OnceLock::new(),
            }),
            instrument,
            bars,
        })
    }
}

/// The execution `event` carries, as the replay driver counts executions: a trade, or the trade
/// of an order fill. Cursor positions are one-trade bars of these, so they stay on its stamps.
fn execution(event: &ReplayEvent) -> Option<&Tick> {
    match &event.event {
        MarketEvent::Trade(trade)
        | MarketEvent::Order {
            event: OrderEvent::Execute {
                trade: Some(trade), ..
            },
            ..
        } => Some(trade),
        _ => None,
    }
}

fn recording_bytes(
    instrument: &egui_charts::model::Instrument,
    events: &[ReplayEvent],
) -> Result<Vec<u8>, String> {
    if !events.iter().any(|event| execution(event).is_some()) {
        return Err("No captured executions yet; wait for the feed to load".into());
    }
    let metadata = RecordingInstrument::new(instrument)?;
    let metadata = serde_json::to_vec(&metadata).map_err(|e| e.to_string())?;
    if metadata.len() > 4096 {
        return Err("Recording metadata exceeds 4 KiB".into());
    }
    let mut bytes = RECORDING_MAGIC.to_vec();
    bytes.extend_from_slice(&(metadata.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&metadata);
    let mut writer = RecordingWriter::new(bytes).map_err(|e| e.to_string())?;
    for event in events {
        writer.write(event).map_err(|e| e.to_string())?;
    }
    let bytes = writer.finish().map_err(|e| e.to_string())?;
    if bytes.len() > MAX_RECORDING_BYTES {
        return Err("Recording exceeds the 8 MiB event limit".into());
    }
    Ok(bytes)
}

/// The download limit on desktop; the web leaves room for other settings in local storage.
const SAVED_RECORDING_BYTES: usize = if cfg!(target_arch = "wasm32") {
    512 * 1024
} else {
    MAX_RECORDING_BYTES
};

/// The events a market replay plays, with each recorded symbol's instrument. A saved session
/// keeps this recording so that Resume plays the same executions after a reload.
pub(super) struct ReplayRecording {
    events: Vec<ReplayEvent>,
    instruments: Vec<egui_charts::model::Instrument>,
    /// Encoded once for autosave, or kept from the load.
    saved: std::sync::OnceLock<Option<SavedRecording>>,
}

/// A recording in the demo's settings: instrument metadata and the binary event stream in hex.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SavedRecording {
    instruments: Vec<RecordingInstrument>,
    events: String,
}

impl ReplayRecording {
    /// The executions of `symbol` as bars of `clock`, or none when its trades do not aggregate.
    fn bars(&self, symbol: &str, clock: BarClock) -> Vec<Bar> {
        let trades: Vec<_> = self
            .events
            .iter()
            .filter(|event| event.symbol == symbol)
            .filter_map(execution)
            .cloned()
            .collect();
        let tick = self
            .instruments
            .iter()
            .find(|instrument| instrument.symbol == symbol)
            .and_then(|instrument| instrument.tick_size);
        egui_charts::data::aggregate_trades_with_tick_size(&trades, clock, tick).unwrap_or_default()
    }

    fn driver(&self) -> Arc<ReplayDriver> {
        let driver = ReplayDriver::new(self.events.clone(), self.instruments.clone())
            .expect("validated market recording");
        driver.set_checkpoint_budget(REPLAY_CHECKPOINT_BYTES);
        Arc::new(driver)
    }

    /// The settings form, or `None` when the recording exceeds [`SAVED_RECORDING_BYTES`].
    pub(super) fn saved(&self) -> Option<&SavedRecording> {
        self.saved
            .get_or_init(|| {
                let instruments = self
                    .instruments
                    .iter()
                    .map(RecordingInstrument::new)
                    .collect::<Result<_, _>>()
                    .ok()?;
                let mut writer = RecordingWriter::new(Vec::new()).ok()?;
                for event in &self.events {
                    writer.write(event).ok()?;
                }
                let bytes = writer.finish().ok()?;
                (bytes.len() <= SAVED_RECORDING_BYTES).then(|| SavedRecording {
                    instruments,
                    events: to_hex(&bytes),
                })
            })
            .as_ref()
    }

    /// A saved recording that a market replay can play, or `None` for a damaged one.
    pub(super) fn from_saved(saved: SavedRecording) -> Option<Self> {
        let bytes = from_hex(&saved.events)?;
        if !saved.instruments.iter().all(RecordingInstrument::is_valid) {
            return None;
        }
        let mut reader = egui_charts::data::RecordingReader::new(bytes.as_slice()).ok()?;
        let mut events = Vec::new();
        while let Some(event) = reader.read().ok()? {
            // Replay cutoffs lie one nanosecond after an event, including merged symbols.
            event
                .time
                .checked_add_signed(chrono::TimeDelta::nanoseconds(1))?;
            events.push(event);
        }
        let instruments: Vec<_> = saved
            .instruments
            .iter()
            .map(RecordingInstrument::instrument)
            .collect();
        ReplayDriver::new(events.clone(), instruments.clone()).ok()?;
        Some(Self {
            events,
            instruments,
            saved: std::sync::OnceLock::from(Some(saved)),
        })
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|byte| {
            [
                DIGITS[usize::from(byte >> 4)],
                DIGITS[usize::from(byte & 15)],
            ]
        })
        .map(char::from)
        .collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2)
        || text.len() / 2 > MAX_RECORDING_BYTES
        || !text.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Where Time and Sales stands in the executions a market replay delivered to the chart.
pub(super) struct ReplayTape {
    /// The chart's trade timeline, which a seek replaces.
    generation: Option<u64>,
    /// The chart's exclusive replay cutoff when last listed.
    cutoff: Option<DateTime<Utc>>,
    /// Time of the last listed execution and how many listed executions share it.
    last: Option<(DateTime<Utc>, usize)>,
}

impl DemoApp {
    /// The executions the chart received from its market replay since the last call, up to its
    /// cursor, for Time and Sales. The first call of a replay, a seek (which replaces the chart's
    /// trades) and a cursor moved back list them again: the panel is cleared and refilled here
    /// without sound, and nothing is returned.
    pub(super) fn replay_tape(&mut self) -> Vec<Tick> {
        let generation = self.chart.trade_generation(SeriesId::MAIN);
        let cutoff = self.chart.replay_time();
        let rebuild = self.replay_tape.as_ref().is_none_or(|tape| {
            tape.generation != generation
                || cutoff
                    .zip(tape.cutoff)
                    .is_some_and(|(now, then)| now < then)
        });
        let mut last = match &self.replay_tape {
            Some(tape) if !rebuild => tape.last,
            _ => None,
        };
        // Time and count rather than an index: the chart evicts its oldest trades, and
        // executions sharing a time can arrive in separate frames.
        let (since, seen) = last.unwrap_or((DateTime::<Utc>::MIN_UTC, 0));
        let mut at_since = 0;
        let mut tape = Vec::new();
        for trade in self.chart.trades(SeriesId::MAIN) {
            if cutoff.is_some_and(|end| trade.ts >= end) {
                break;
            }
            if trade.ts < since {
                continue;
            }
            if trade.ts == since {
                at_since += 1;
                if at_since <= seen {
                    continue;
                }
            }
            last = match last {
                Some((time, count)) if time == trade.ts => Some((time, count + 1)),
                _ => Some((trade.ts, 1)),
            };
            tape.push(trade.clone());
        }
        self.replay_tape = Some(ReplayTape {
            generation,
            cutoff,
            last,
        });
        if !rebuild {
            return tape;
        }
        self.time_and_sales.clear();
        for trade in tape {
            self.time_and_sales.push(trade);
        }
        Vec::new()
    }

    pub(super) fn show_recording_controls(&mut self, ui: &mut egui::Ui) {
        use egui_charts::icons::icons;
        ui.label("Local .egcreplay file: instrument and recorded events");
        if super::commands::menu_item(ui, "Download captured recording", &icons::DATABASE, None)
            .clicked()
        {
            let mut events = Vec::new();
            self.live.read_recording(&mut events);
            match recording_bytes(&self.live.instrument(), &events) {
                Ok(bytes) => self.write_export(None, "egcreplay", &bytes),
                Err(error) => self.notify(&error),
            }
            ui.close();
        }
        let busy =
            self.recording_files.selected.is_some() || self.recording_files.parsing.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            if super::commands::menu_item(ui, "Open local recording", &icons::FOLDER_OPEN, None)
                .clicked()
            {
                self.pick_recording(ui.ctx());
                ui.close();
            }
        });
        if busy {
            ui.label("Reading recording…");
        }
    }

    fn pick_recording(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.recording_files.selected = Some(rx);
        let ctx = ctx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            use std::io::Read;
            let result = (|| {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Market recording", &["egcreplay"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                if file.metadata().map_err(|e| e.to_string())?.len() > MAX_RECORDING_BYTES as u64 {
                    return Err("Recording exceeds the 8 MiB event limit".into());
                }
                let mut bytes = Vec::new();
                file.take(MAX_RECORDING_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                Ok(Some(bytes))
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            let result = if let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Market recording", &["egcreplay"])
                .pick_file()
                .await
            {
                if file.inner().size() > MAX_RECORDING_BYTES as f64 {
                    Err("Recording exceeds the 8 MiB event limit".into())
                } else {
                    Ok(Some(file.read().await))
                }
            } else {
                Ok(None)
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_recording(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.recording_files.selected.take() {
            match rx.try_recv() {
                Ok(Ok(Some(bytes))) => match RecordingImport::new(bytes) {
                    Ok(import) => self.recording_files.parsing = Some(import),
                    Err(error) => self.notify(&error),
                },
                Ok(Ok(None)) => {}
                Ok(Err(error)) => self.notify(&error),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.recording_files.selected = Some(rx)
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.notify("Recording selection failed")
                }
            }
        }
        let Some(mut import) = self.recording_files.parsing.take() else {
            return;
        };
        match import.read_batch() {
            Ok(false) => {
                self.recording_files.parsing = Some(import);
                ctx.request_repaint();
            }
            Ok(true) => match import
                .finish()
                .and_then(|loaded| self.open_picked_recording(loaded))
            {
                Ok(()) => {}
                Err(error) => self.notify(&error),
            },
            Err(error) => self.notify(&error),
        }
    }

    /// Opens a picked recording. The file a saved replay waits for, holding its symbol and its
    /// saved execution, resumes that replay instead, which keeps the saved session until then.
    fn open_picked_recording(&mut self, loaded: LoadedRecording) -> Result<(), String> {
        let awaited = self.replay_session_imported
            && self.replay_session_recording.is_none()
            && self.replay_session.as_ref().is_some_and(|(session, _)| {
                session.symbol == loaded.instrument.symbol
                    && (loaded.bars)
                        .binary_search_by_key(&session.time, |bar| bar.time)
                        .is_ok()
            });
        if !awaited {
            return self.open_recording(loaded);
        }
        self.replay_session_recording = Some(loaded.recording);
        self.apply_replay_start(ReplayStartAction::Resume);
        if !self.recording_files.opened {
            // Resume said why it failed; the session waits for its file again.
            self.replay_session_recording = None;
        }
        Ok(())
    }

    fn open_recording(&mut self, loaded: LoadedRecording) -> Result<(), String> {
        // A file picked before own data was entered can arrive after it.
        if self.synthetic_only("Replay") {
            return Ok(());
        }
        if loaded.instrument.symbol != self.chart.symbol() {
            return Err(format!(
                "Open the {} chart before importing this recording",
                loaded.instrument.symbol
            ));
        }
        self.stop_replay();
        self.live_was_paused = self.live.paused();
        self.live.set_paused(true);
        // Starts chosen on the replay bar pick from the recording; Exit replay restores the history.
        self.bars = loaded.bars.clone();
        self.state.replay_active = true;
        self.replay_control.set_symbol(&self.state.symbol);
        self.replay_control.show_control();
        let mut replay = ReplayController::new(loaded.bars.clone(), Vec::new())
            .with_symbol(self.state.symbol.clone());
        replay.handle_action(ReplayAction::EnterReplayMode);
        self.replay = Some(replay);
        self.open_replay_account();
        self.replay_interval = Timeframe::Ticks(NonZeroU64::MIN);
        self.recording_files.opened = true;
        self.replay_recording = Some(loaded.recording);
        loaded.driver.seek_execution(loaded.bars[0].time);
        self.chart.set_conversion(None);
        self.chart.set_market_replay(Some(loaded.driver));
        self.chart.set_instrument(Some(loaded.instrument));
        self.chart.set_signal_source(None);
        self.chart
            .set_replay_source(loaded.bars, source_clock(&self.chart, self.replay_interval));
        self.configure_replay_intervals();
        self.push_market_replay_window();
        Ok(())
    }
}

/// Group membership, detached slots and synchronization switches kept with a demo layout.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct LayoutGroups {
    groups: [Option<String>; 16],
    #[serde(default)]
    links: [ChartLinkGroups; 16],
    detached: [bool; 16],
    sync: [bool; 6],
    #[serde(default)]
    cents: [bool; 16],
    /// Whether each chart shows the continuous 24/7 session, which the chart's extended hours
    /// choice cannot tell from the extended session. Layouts saved without it have `None`.
    #[serde(default)]
    continuous: Option<[bool; 16]>,
    #[serde(default)]
    pub(super) sizes: Vec<egui_charts::widget::ChartLayoutSizing>,
}

impl DemoApp {
    pub(super) fn show_price_unit_controls(&mut self, ui: &mut egui::Ui) {
        use egui_charts::icons::icons;
        ui.label("Synthetic prices: 1 USD = 100 US cents");
        ui.add_enabled_ui(self.replay.is_none(), |ui| {
            for (label, cents) in [("USD", false), ("US cents", true)] {
                let selected = self.chart.instrument().is_some_and(|instrument| {
                    if cents {
                        instrument.unit.as_deref() == Some("US cents")
                    } else {
                        instrument.currency.as_deref() == Some("USD") && instrument.unit.is_none()
                    }
                });
                if super::commands::menu_item(
                    ui,
                    label,
                    &icons::TEXT,
                    selected.then_some(&icons::CHECK),
                )
                .clicked()
                {
                    self.user_action(|app| {
                        app.chart.set_conversion(conversion(
                            cents,
                            app.timeframe_toolbar.state.adjust_for_dividends,
                        ));
                        app.regenerate_bars();
                        app.clear_time_and_sales();
                    });
                    ui.close();
                }
            }
        })
        .response
        .on_disabled_hover_text("Exit replay before changing its price unit");
    }

    pub(super) fn layout_groups(&self) -> LayoutGroups {
        let sync = &self.layout.sync;
        let live_in_slot = |slot: usize| {
            if slot == self.layout_slot {
                Some(&self.live)
            } else {
                self.extra_charts
                    .get(if slot < self.layout_slot {
                        slot
                    } else {
                        slot - 1
                    })
                    .map(|extra| &extra.live)
            }
        };
        LayoutGroups {
            sizes: self.layout.saved_sizes(),
            links: self.layout.saved_link_groups(),
            groups: std::array::from_fn(|slot| self.layout.sync_group(slot).map(str::to_owned)),
            detached: std::array::from_fn(|slot| self.layout.is_detached(slot)),
            cents: std::array::from_fn(|slot| {
                live_in_slot(slot)
                    .is_some_and(|live| live.instrument().unit.as_deref() == Some("US cents"))
            }),
            continuous: Some(std::array::from_fn(|slot| {
                live_in_slot(slot).is_some_and(|live| live.view(false).0 == SessionType::Full24x7)
            })),
            sync: [
                sync.sync_symbol,
                sync.sync_timeframe,
                sync.sync_crosshair,
                sync.sync_time_axis,
                sync.sync_date_range,
                sync.sync_drawings,
            ],
        }
    }

    pub(super) fn restore_layout_groups(&mut self, groups: Option<LayoutGroups>) {
        // A copy drops a divider drag in progress, which would overwrite the restored sizes.
        self.layout = self.layout.clone();
        self.layout.reset_sizes(true);
        if let Some(groups) = &groups
            && let Err(error) = self.layout.set_sizes(&groups.sizes, true)
        {
            self.toasts
                .error(format!("Could not open chart sizes: {error}"));
        }
        let cents = groups.as_ref().map_or([false; 16], |groups| groups.cents);
        let continuous = groups.as_ref().and_then(|groups| groups.continuous);
        for (slot, cents) in cents.into_iter().enumerate() {
            let (chart, live) = if slot == self.layout_slot {
                (&mut self.chart, &self.live)
            } else if let Some(extra) = self.extra_charts.get_mut(if slot < self.layout_slot {
                slot
            } else {
                slot - 1
            }) {
                (&mut extra.chart, &extra.live)
            } else {
                continue;
            };
            live.set_price_unit(cents);
            let adjusted = chart.conversion().is_some_and(|c| c.ends_with("adjusted"));
            chart.set_conversion(conversion(cents, adjusted));
            let extended = chart.extended_hours();
            // Layouts without the record hold the 24/7 session as extended hours.
            let session = if continuous.map_or(extended, |continuous| continuous[slot]) {
                SessionType::Full24x7
            } else if extended {
                SessionType::ETH
            } else {
                SessionType::RTH
            };
            // The restored conversion may hold another dividend adjustment than the view.
            if live.view(extended) != (session, adjusted) {
                live.set_view(session, adjusted);
                chart.reload_feed();
                chart.set_instrument(Some(live.instrument()));
            }
        }
        let Some(groups) = groups else {
            for slot in 0..16 {
                self.layout.set_sync_group(slot, None);
                self.layout
                    .set_link_groups(slot, ChartLinkGroups::default(), true);
                self.layout.set_detached(slot, false);
            }
            self.layout.sync = Default::default();
            self.top_toolbar.chart_grid_selector.sync = self.layout.sync.clone();
            return;
        };
        for slot in 0..16 {
            self.layout
                .set_sync_group(slot, groups.groups[slot].clone());
            self.layout
                .set_link_groups(slot, groups.links[slot].clone(), true);
            self.layout.set_detached(slot, groups.detached[slot]);
        }
        let sync = &mut self.layout.sync;
        [
            sync.sync_symbol,
            sync.sync_timeframe,
            sync.sync_crosshair,
            sync.sync_time_axis,
            sync.sync_date_range,
            sync.sync_drawings,
        ] = groups.sync;
        self.top_toolbar.chart_grid_selector.sync = sync.clone();
    }

    pub(super) fn advance_replay(&mut self) {
        let Some(replay) = self.replay.as_mut() else {
            return;
        };
        let mut playback_time = None;
        if let Some(driver) = self.chart.replay_driver().cloned() {
            // Keep live host analytics out of recorded market playback.
            self.chart.set_signal_source(None);
            for extra in &mut self.extra_charts {
                if extra.chart.replay_driver().is_some() {
                    extra.chart.set_signal_source(None);
                }
            }
            let now = Utc::now();
            let elapsed = self
                .replay_updated
                .replace(now)
                .and_then(|previous| (now - previous).to_std().ok())
                .unwrap_or_default();
            let speed = if replay.state.is_playing() {
                replay.state.speed.multiplier()
            } else {
                0.0
            };
            if let Err(error) = driver
                .set_speed(f64::from(speed))
                .and_then(|()| driver.advance(elapsed))
            {
                replay.handle_action(ReplayAction::Pause);
                self.notify(error.to_string());
                return;
            }
            playback_time = Some(driver.time() + chrono::TimeDelta::nanoseconds(1));
            if replay.state.is_playing() {
                let clock = source_clock(&self.chart, self.replay_interval);
                replay.seek_cutoff(driver.time() + chrono::TimeDelta::nanoseconds(1), &clock);
                replay.state.playback_state = if driver.is_finished() {
                    egui_charts::ui::replay::PlaybackState::Finished
                } else {
                    egui_charts::ui::replay::PlaybackState::Playing
                };
            }
        } else {
            replay.update();
        }
        if let Some(time) = playback_time {
            self.apply_replay_window(time);
        } else {
            self.push_replay_window_to_chart();
        }
    }

    pub(super) fn toggle_replay(&mut self) {
        if self.synthetic_only("Replay") {
            return;
        }
        if self.replay.is_some() && self.replay_control.is_user_dismissed() {
            self.replay_control.show_control();
        } else if self.replay.is_some() || self.replay_selecting {
            self.stop_replay();
        } else {
            self.select_replay_start();
        }
    }

    /// Opens the replay bar and waits for a click on a bar, keeping any running replay paused
    /// until the click restarts it.
    fn select_replay_start(&mut self) {
        self.handle_replay_control(ReplayControlAction::Pause);
        self.replay_selecting = true;
        self.state.replay_active = true;
        self.chart.drawings_mut().set_active_tool(None);
        self.chart.drain_events().for_each(drop);
        if self.replay.is_none() {
            self.replay_interval = self.automatic_replay_interval();
            self.configure_replay_intervals();
        }
        self.replay_control.set_symbol(&self.state.symbol);
        self.replay_control.show_control();
    }

    pub(super) fn start_replay(&mut self) {
        if self.chart.bars(SeriesId::MAIN).is_empty() {
            return;
        }
        self.live_was_paused = self.live.paused();
        self.live.set_paused(true);
        self.bars = self.chart.bars(SeriesId::MAIN).to_vec();
        self.replay_interval = self.state.timeframe;
        let mut replay = ReplayController::new(self.bars.clone(), Vec::new())
            .with_symbol(self.state.symbol.clone());
        replay.handle_action(ReplayAction::EnterReplayMode);
        replay.handle_action(ReplayAction::SetSpeed(self.replay_control.state.speed));
        self.replay = Some(replay);
        self.open_replay_account();
        self.state.replay_active = true;
        self.replay_control.set_symbol(&self.state.symbol);
        self.replay_control.show_control();
        self.configure_replay_intervals();
        self.push_replay_window_to_chart();
    }

    /// Starts the replay session's account from the settings of the replay bar's start menu,
    /// in place of the one before, and connects it where the live account was connected.
    fn open_replay_account(&mut self) {
        use egui_charts::services::ReplayAccountSettings;
        // The start menu keeps its settings valid; the default covers a value it let through.
        let account = self
            .replay_control
            .replay_account()
            .account()
            .or_else(|| ReplayAccountSettings::default().account())
            .expect("the default replay account is valid");
        let account = Arc::new(account);
        if self.trading.has_broker() {
            self.trading.set_service(account.clone());
        }
        self.replay_paper = Some(account);
    }

    /// Opens the results of the replay session when its account holds a trade.
    fn open_replay_results(&mut self) {
        let (Some(account), Some(replay)) = (&self.replay_paper, &self.replay) else {
            return;
        };
        let symbol = replay.state.symbol.clone().unwrap_or_default();
        let report = account.report("Replay trading", symbol, self.replay_interval);
        if !report.trades.is_empty() {
            self.replay_results.open(report, replay.visible_bars());
        }
    }

    /// Holds `held` and opens the replay trading prompt when the move would leave orders or
    /// trades of the replay account behind: a move back to a bar at `target` before the
    /// account's last change, or with `None` a new start while the account has any history.
    pub(super) fn hold_replay_move(
        &mut self,
        held: ReplayMove,
        target: Option<DateTime<Utc>>,
    ) -> bool {
        let Some(last) = self
            .replay_paper
            .as_ref()
            .and_then(|account| account.last_change())
        else {
            return false;
        };
        if target.is_some_and(|target| target >= last) {
            return false;
        }
        // The cursor stays where it was until the answer.
        self.handle_replay_control(ReplayControlAction::Pause);
        self.replay_move = Some(held);
        self.replay_prompt.is_open = true;
        true
    }

    /// The replay trading prompt and the results of a session, drawn after the replay bar.
    pub(super) fn show_replay_trading(&mut self, ctx: &egui::Context) {
        match self.replay_prompt.show(ctx) {
            ReplayTradingChoice::Stay => self.replay_move = None,
            choice @ (ReplayTradingChoice::NewAccount | ReplayTradingChoice::EndSession) => {
                if choice == ReplayTradingChoice::EndSession {
                    self.open_replay_results();
                }
                // Either answer leaves the old account behind, so the held move passes.
                self.open_replay_account();
                match self.replay_move.take() {
                    Some(ReplayMove::Control(action)) => self.handle_replay_control(action),
                    Some(ReplayMove::Toolbar(action)) => self.handle_replay_toolbar(action),
                    Some(ReplayMove::StartAt(index)) => self.start_replay_at(index),
                    Some(ReplayMove::Recording(time)) => self.seek_recording(time),
                    None => {}
                }
                ctx.request_repaint();
            }
            _ => {}
        }
        match self.replay_results.show(ctx) {
            StrategyReportAction::ExportCsv { filename, content }
            | StrategyReportAction::ExportSummaryCsv { filename, content } => {
                self.save_text(&filename, &content);
            }
            _ => {}
        }
    }

    pub(super) fn configure_replay_intervals(&mut self) {
        let intervals = self.replay_update_intervals();
        self.replay_control
            .set_update_intervals(self.replay_interval, intervals);
    }

    /// The update intervals the replay bar offers, from coarse to fine: the interval every
    /// replayed chart can step by, one day, minute, second and one trade where they fit it, and
    /// always the active one.
    fn replay_update_intervals(&self) -> Vec<Timeframe> {
        if self.recording_files.opened {
            return vec![self.replay_interval];
        }
        let base = self.replayed_interval();
        let mut intervals = vec![base];
        if matches!(
            base,
            Timeframe::Week1 | Timeframe::Month1 | Timeframe::Weeks(_) | Timeframe::Months(_)
        ) {
            intervals.push(Timeframe::Day1);
        }
        if divides(Timeframe::Min1, base) {
            intervals.push(Timeframe::Min1);
        }
        if (Timeframe::Sec1.duration_ms() + 1..Timeframe::Day1.duration_ms())
            .contains(&base.duration_ms())
        {
            intervals.push(Timeframe::Sec1);
        }
        // The feed holds its recent trades, so replay can also advance one trade at a time.
        if !base.is_trade_based() {
            intervals.push(Timeframe::Ticks(NonZeroU64::MIN));
        }
        if !intervals.contains(&self.replay_interval) {
            // An interval kept from another chart interval. A trade-based one goes last.
            let step = self.replay_interval.duration_ms();
            let at = intervals
                .iter()
                .position(|listed| step > 0 && listed.duration_ms() < step)
                .unwrap_or(intervals.len());
            intervals.insert(at, self.replay_interval);
        }
        intervals
    }

    /// The interval every replayed chart can step by: the chart interval, or with All charts the
    /// common step of the different intervals, as [`common_replay_interval`] finds it.
    fn replayed_interval(&self) -> Timeframe {
        let mut interval = self.state.timeframe;
        for other in self
            .extra_charts
            .iter()
            .filter(|_| self.replay_scope == ReplayScope::AllCharts)
            .filter_map(|extra| extra.chart.timeframe())
        {
            // Equal intervals keep their own step, a week included.
            if other != interval {
                interval = common_replay_interval(interval, other);
            }
        }
        interval
    }

    /// Chooses a common time step for every replayed chart. Calendar charts use daily updates;
    /// fixed intervals use their greatest common divisor, never an approximate month length.
    fn automatic_replay_interval(&self) -> Timeframe {
        let interval = self.replayed_interval();
        if matches!(
            interval,
            Timeframe::Week1 | Timeframe::Month1 | Timeframe::Weeks(_) | Timeframe::Months(_)
        ) {
            Timeframe::Day1
        } else {
            interval
        }
    }

    pub(super) fn set_automatic_replay_interval(&mut self) {
        if self.recording_files.opened {
            return;
        }
        let interval = self.automatic_replay_interval();
        self.set_replay_interval(interval);
        if self.replay_interval == interval {
            self.replay_control.set_automatic_update_interval(true);
        }
    }

    /// Replays the charts of `scope`, keeping a fixed update interval that fits them all or else
    /// taking their common one; an open recording keeps its one-trade steps.
    pub(super) fn set_replay_scope(&mut self, scope: ReplayScope) {
        self.replay_scope = scope;
        if self.recording_files.opened {
            // A recording steps one trade at a time and keeps its driver's cursor.
            self.push_market_replay_window();
            return;
        }
        let base = self.replayed_interval();
        let step = self.replay_interval;
        if self.replay_control.uses_automatic_update_interval() {
            self.set_automatic_replay_interval();
        } else if self.replay.is_none() {
            // The bar is open to pick a start, which begins at the step a new replay takes.
            self.replay_interval = self.automatic_replay_interval();
        } else if step != base && step != Timeframe::Ticks(NonZeroU64::MIN) && !divides(step, base)
        {
            self.set_replay_interval(base);
        }
        self.push_replay_window_to_chart();
        self.configure_replay_intervals();
    }

    /// Carries the replay over a change of the chart interval. An update interval that divides
    /// the interval every replayed chart can step by stays, with its source rebuilt for the new
    /// chart; any other is replaced by that interval. Without history of the new interval at the
    /// cursor, replay moves to the first bar of that history and says so.
    pub(super) fn follow_replay_timeframe(&mut self) {
        let timeframe = self.state.timeframe;
        if self.replay.is_none() {
            // The bar may be open to pick a start, which begins at the step a new replay takes.
            self.replay_interval = self.automatic_replay_interval();
        }
        if self.replay_control.uses_automatic_update_interval() && !self.recording_files.opened {
            self.replay_interval = self.automatic_replay_interval();
        }
        // A recording and a trade-by-trade replay play their executions on any chart interval.
        let candles = !self.recording_files.opened && self.chart.replay_driver().is_none();
        if let (true, Some(replay), Some(cutoff)) =
            (candles, self.replay.as_ref(), self.chart.replay_time())
        {
            let (speed, playing) = (replay.state.speed, replay.state.is_playing());
            if self.bars.is_empty() {
                self.stop_replay();
                self.notify(format!("No {timeframe} history: replay stopped"));
                return;
            }
            let symbol = self.state.symbol.clone();
            let base = self.replayed_interval();
            // A finer step that fits every replayed chart stays; otherwise their common step.
            let interval = if divides(self.replay_interval, base) {
                self.replay_interval
            } else {
                base
            };
            let mut step = None;
            if divides(interval, timeframe) {
                let (bars, clock) = replay_source(&self.live, interval, &self.chart);
                let mut next = ReplayController::new(bars.clone(), Vec::new()).with_symbol(&symbol);
                if next.seek_cutoff(cutoff, &clock) && self.chart.set_replay_source(bars, clock) {
                    step = Some((interval, next));
                }
            }
            let (interval, mut next) = if let Some(step) = step {
                step
            } else {
                let clock = self.chart.bar_clock();
                // The chart's own bars need no source, and one of the old interval must go.
                self.chart.set_replay_source(Vec::new(), clock.clone());
                let mut next =
                    ReplayController::new(self.bars.clone(), Vec::new()).with_symbol(symbol);
                if !next.seek_cutoff(cutoff, &clock) {
                    next.handle_action(ReplayAction::JumpToStart);
                    self.notify(format!(
                        "No {timeframe} history at the replay cursor: replay moved to the first {timeframe} bar"
                    ));
                }
                (timeframe, next)
            };
            next.state.set_speed(speed);
            if playing {
                next.handle_action(ReplayAction::Play);
            }
            self.replay = Some(next);
            self.replay_interval = interval;
            self.hold_replay_cursor(Some(cutoff));
            for (index, extra) in self.extra_charts.iter_mut().enumerate() {
                let slot = if index >= self.layout_slot {
                    index + 1
                } else {
                    index
                };
                if self.replay_slots.contains(&slot) {
                    let (bars, clock) = replay_source(&extra.live, interval, &extra.chart);
                    extra.chart.set_replay_source(bars, clock);
                }
            }
        }
        self.configure_replay_intervals();
        self.push_replay_window_to_chart();
    }

    pub(super) fn checkpoint_replay(&mut self) {
        if let Some(mut session) = self.replay.as_ref().and_then(|replay| replay.session()) {
            // The chart the replay runs on first, then the other charts it covers in slot order.
            session.charts = vec![ReplayChart::new(
                self.layout_slot,
                self.state.symbol.clone(),
                self.state.timeframe,
            )];
            if session.scope == ReplayScope::AllCharts {
                for (index, extra) in self.extra_charts.iter().enumerate() {
                    let slot = if index >= self.layout_slot {
                        index + 1
                    } else {
                        index
                    };
                    if let Some(interval) = extra.chart.timeframe() {
                        session
                            .charts
                            .push(ReplayChart::new(slot, extra.chart.symbol(), interval));
                    }
                }
            }
            self.replay_session = Some((session, self.replay_interval));
            self.replay_session_automatic = self.replay_control.uses_automatic_update_interval();
            self.replay_session_imported = self.recording_files.opened;
            // Another symbol's preceding source bar can be earlier than the shared market cursor,
            // and a held cursor later than the source bar the session saves.
            self.replay_session_cutoff = self
                .chart
                .replay_time()
                .filter(|_| self.chart.replay_driver().is_some() || self.replay_cursor.is_some());
            self.replay_session_recording = self
                .replay_recording
                .clone()
                .filter(|_| self.chart.replay_driver().is_some());
        }
    }

    pub(super) fn stop_replay(&mut self) {
        self.checkpoint_replay();
        self.replay_start.is_open = false;
        self.replay_selecting = false;
        self.open_replay_results();
        self.replay_prompt.is_open = false;
        self.replay_move = None;
        if self.replay.take().is_some() {
            let market = self.chart.replay_driver().is_some();
            // The live account comes back as it was left.
            if self.replay_paper.take().is_some() && self.trading.has_broker() {
                self.trading.set_service(self.paper.clone());
            }
            self.chart.set_replay_time(None);
            self.replay_recording = None;
            self.chart.drawings_mut().options.local_placement_folder = None;
            restore_conversion(&mut self.chart, &self.live);
            for extra in &mut self.extra_charts {
                extra.chart.set_replay_time(None);
                extra.chart.drawings_mut().options.local_placement_folder = None;
                restore_conversion(&mut extra.chart, &extra.live);
            }
            self.replay_updated = None;
            self.replay_applied = None;
            self.replay_cursor = None;
            self.replay_slots.clear();
            self.chart.set_feed_paused(false);
            self.live.set_paused(self.live_was_paused);
            if self.recording_files.opened {
                self.bars = self.chart.bars(SeriesId::MAIN).to_vec();
            }
            self.recording_files.opened = false;
            if market {
                self.refresh_strategy_signals();
            }
        }
        self.state.replay_active = false;
        self.replay_control.hide_control();
    }

    /// Moves an all charts replay to the newly active chart, keeping the cursor, update
    /// interval, speed and playback while pausing its feed and using its source history, or for
    /// an open recording the recording's executions.
    pub(super) fn take_over_replay(&mut self, cutoff: Option<DateTime<Utc>>) {
        self.replay_selecting = false;
        self.replay_start.is_open = false;
        self.replay_prompt.is_open = false;
        // A held move names a bar of the chart that was active.
        self.replay_move = None;
        self.live_was_paused = self.live.paused();
        self.live.set_paused(true);
        if !self.recording_files.opened {
            // A recording keeps its executions, which the chart taking over steps through.
            self.bars = self.live.snapshot(
                self.state.timeframe,
                self.chart.bar_clock(),
                self.chart.extended_hours(),
            );
        }
        self.replay_control.set_symbol(&self.state.symbol);
        // One-trade bars of the same symbol belong to the recording the shared driver holds.
        let same_trades = self.replay_interval.is_trade_based()
            && self
                .replay
                .as_ref()
                .and_then(|replay| replay.state.symbol.as_deref())
                == Some(self.state.symbol.as_str());
        if !same_trades {
            let automatic = self.replay_control.uses_automatic_update_interval();
            self.set_replay_interval(self.replay_interval);
            self.replay_control.set_automatic_update_interval(automatic);
        }
        if let Some(cutoff) = cutoff
            && self.chart.replay_time() != Some(cutoff)
        {
            self.apply_replay_window(cutoff);
        }
    }

    pub(super) fn push_market_replay_window(&mut self) {
        if let Some(driver) = self.chart.replay_driver() {
            if let Some(first) = self
                .replay
                .as_ref()
                .and_then(|replay| replay.visible_bars().first())
                && driver.time() < first.time
            {
                driver.seek_execution(first.time);
            }
            self.apply_replay_window(driver.time() + chrono::TimeDelta::nanoseconds(1));
        }
    }

    /// Applies the cursor to the charts and the replay account. A move back that would leave
    /// orders or trades of the account behind is held by [`Self::hold_replay_move`] first.
    pub(super) fn push_replay_window_to_chart(&mut self) {
        let Some(replay) = self.replay.as_ref() else {
            return;
        };
        let clock = source_clock(&self.chart, self.replay_interval);
        let Some(mut time) = replay.cutoff(&clock) else {
            return;
        };
        match self.replay_cursor {
            Some((cursor, bar)) if replay.curr_ts() == Some(&bar) => time = cursor,
            // The replay moved, so its own cutoff applies again.
            _ => self.replay_cursor = None,
        }
        self.apply_replay_window(time);
    }

    /// Keeps `cutoff` as the cursor while the replay stays on its current source bar, when no
    /// source bar opens from that bar up to the cursor: the active chart has no bar there, as
    /// outside its session. A bar in progress at the cursor is cut at its close instead.
    fn hold_replay_cursor(&mut self, cutoff: Option<DateTime<Utc>>) {
        let clock = source_clock(&self.chart, self.replay_interval);
        self.replay_cursor = self
            .replay
            .as_ref()
            .zip(cutoff)
            .and_then(|(replay, cutoff)| {
                let bar = *replay.curr_ts()?;
                if replay.cutoff(&clock)? >= cutoff {
                    return None;
                }
                let (source, _) = replay_source(&self.live, self.replay_interval, &self.chart);
                let next = source.partition_point(|source| source.time <= bar);
                (source.get(next))
                    .is_none_or(|next| next.time >= cutoff)
                    .then_some((cutoff, bar))
            });
    }

    fn apply_replay_window(&mut self, time: DateTime<Utc>) {
        let paper = self.active_paper().clone();
        let Some(replay) = self.replay.as_ref() else {
            return;
        };
        let previous = self.replay_applied.replace(time);
        // The account keeps its clock at a bar before its last change, which only a change of
        // the update interval reaches: the cursor itself has not moved back.
        if let Some(previous) = previous.filter(|previous| *previous < time) {
            for bar in replay
                .visible_bars()
                .iter()
                .filter(|bar| bar.time >= previous)
            {
                paper.set_replay_time(Some(bar.time));
                paper.set_price(self.chart.symbol(), bar.close);
            }
        }
        let source = self.layout_slot;
        let scope = self.replay_scope;
        let slots: Vec<_> = (0..self.extra_charts.len() + 1)
            .filter(|&slot| scope == ReplayScope::AllCharts || slot == source)
            .collect();
        // Rejoining charts of a recorded symbol keep the current market source and its cursor;
        // an imported recording holds the active chart's symbol alone.
        let driver = self.chart.replay_driver().cloned();
        let recorded: Vec<String> = match &self.replay_recording {
            Some(recording) => (recording.instruments.iter())
                .map(|instrument| instrument.symbol.clone())
                .collect(),
            None => vec![self.chart.symbol().to_owned()],
        };
        let unit = self.live.instrument().unit;
        let mut released = Vec::new();
        for (index, extra) in self.extra_charts.iter_mut().enumerate() {
            let slot = if index >= source { index + 1 } else { index };
            if slots.contains(&slot) && !self.replay_slots.contains(&slot) {
                // A copied slot may contain only the visible replay prefix.
                let bars = extra.live.snapshot(
                    extra.chart.timeframe().unwrap_or_default(),
                    extra.chart.bar_clock(),
                    extra.chart.extended_hours(),
                );
                extra.chart.set_data(SeriesId::MAIN, bars);
                extra.chart.set_replay_time(Some(time));
                let (bars, clock) = replay_source(&extra.live, self.replay_interval, &extra.chart);
                extra.chart.set_replay_source(bars, clock);
                if let Some(driver) = &driver
                    && recorded.iter().any(|symbol| symbol == extra.chart.symbol())
                    && (self.recording_files.opened || extra.live.instrument().unit == unit)
                {
                    extra.chart.set_conversion(None);
                    extra.chart.set_market_replay(Some(driver.clone()));
                    extra.chart.set_signal_source(None);
                }
            } else if !slots.contains(&slot) && extra.chart.replay_driver().is_some() {
                released.push(index);
            }
        }
        let mut charts: Vec<_> = self
            .extra_charts
            .iter_mut()
            .map(|extra| &mut *extra.chart)
            .collect();
        charts.insert(source, &mut self.chart);
        self.layout
            .set_replay_time(&mut charts, source, scope, Some(time));
        for (slot, chart) in charts.iter_mut().enumerate() {
            // Practice drawings stay on the replayed chart until the user shares their folder.
            chart.drawings_mut().options.local_placement_folder =
                slots.contains(&slot).then(|| PRACTICE_FOLDER.to_owned());
        }
        self.replay_slots = slots;
        if let Some(bar) = replay.visible_bars().last() {
            paper.set_replay_time(Some(bar.time));
            paper.set_price(self.chart.symbol(), bar.close);
        }
        if !released.is_empty() {
            // A chart this scope releases from the driver gets its price unit and signals back,
            // as on exit, while the charts still on it keep live analytics out.
            for index in released {
                let extra = &mut self.extra_charts[index];
                restore_conversion(&mut extra.chart, &extra.live);
            }
            self.refresh_strategy_signals();
            self.chart.set_signal_source(None);
            for extra in &mut self.extra_charts {
                if extra.chart.replay_driver().is_some() {
                    extra.chart.set_signal_source(None);
                }
            }
        }
        if let Some(replay) = &mut self.replay {
            replay.state.scope = scope;
        }
        self.checkpoint_replay();
    }

    /// The feeds' recordings a new market replay plays: the active chart's, then those of
    /// other replayed charts with its price unit and another symbol, with their instruments.
    fn market_recording(&self) -> ReplayRecording {
        let mut events = Vec::new();
        self.live.read_recording(&mut events);
        let mut instruments = vec![self.live.instrument()];
        for (index, extra) in self.extra_charts.iter().enumerate() {
            let slot = if index >= self.layout_slot {
                index + 1
            } else {
                index
            };
            if !self.replay_slots.contains(&slot)
                || extra.live.instrument().unit != instruments[0].unit
                || instruments
                    .iter()
                    .any(|instrument| instrument.symbol == extra.chart.symbol())
            {
                continue;
            }
            instruments.push(extra.live.instrument());
            extra.live.read_recording(&mut events);
        }
        ReplayRecording {
            events,
            instruments,
            saved: std::sync::OnceLock::new(),
        }
    }

    pub(super) fn set_replay_interval(&mut self, interval: Timeframe) {
        self.set_replay_interval_with(interval, None);
    }

    /// As [`Self::set_replay_interval`]; a trade interval plays the saved recording when the
    /// replay has none yet.
    fn set_replay_interval_with(
        &mut self,
        interval: Timeframe,
        saved: Option<Arc<ReplayRecording>>,
    ) {
        if self.replay.is_none() || self.recording_files.opened {
            return;
        }
        let (mut bars, clock) = if interval.is_trade_based() {
            (Vec::new(), source_clock(&self.chart, interval))
        } else {
            replay_source(&self.live, interval, &self.chart)
        };
        if bars.is_empty() && !interval.is_trade_based() {
            self.notify("No source history for that update interval");
            return;
        }
        let (market_driver, recording) = if interval.is_trade_based() {
            let recording = saved
                .or_else(|| {
                    self.replay_recording
                        .clone()
                        .filter(|_| self.chart.replay_driver().is_some())
                })
                .unwrap_or_else(|| Arc::new(self.market_recording()));
            bars = recording.bars(&self.state.symbol, clock.clone());
            let driver = self
                .chart
                .replay_driver()
                .cloned()
                .unwrap_or_else(|| recording.driver());
            (Some(driver), Some(recording))
        } else {
            (None, None)
        };
        let mut cutoff = self.chart.replay_time();
        // Only a candle replay holds a cursor; a trade replay's cursor is its driver's time.
        let held =
            cutoff.filter(|_| market_driver.is_none() && self.chart.replay_driver().is_none());
        if let Some(driver) = &market_driver {
            let Some((from, to)) = driver.time_range() else {
                self.notify("No recorded market events available yet");
                return;
            };
            if bars.is_empty() {
                self.notify("No recorded executions available yet");
                return;
            }
            let after = chrono::TimeDelta::nanoseconds(1);
            // Equal-time executions can be stamped after their recorded time.
            let last = bars[bars.len() - 1].time.max(to);
            cutoff = cutoff.map(|time| time.clamp(bars[0].time + after, last + after));
            if self.chart.replay_driver().is_none() {
                self.notify(format!(
                    "Recorded market replay: {} to {} UTC",
                    from.format("%H:%M:%S"),
                    to.format("%H:%M:%S")
                ));
            }
        }
        if !interval.is_trade_based() && self.chart.replay_driver().is_some() {
            self.chart.set_market_replay(None);
            self.replay_recording = None;
            restore_conversion(&mut self.chart, &self.live);
            self.chart.set_replay_time(cutoff);
            for extra in &mut self.extra_charts {
                if extra.chart.replay_driver().is_some() {
                    extra.chart.set_market_replay(None);
                    restore_conversion(&mut extra.chart, &extra.live);
                    extra.chart.set_replay_time(cutoff);
                }
            }
            self.refresh_strategy_signals();
        }
        let mut next =
            ReplayController::new(bars.clone(), Vec::new()).with_symbol(self.state.symbol.clone());
        if let Some(cutoff) = cutoff
            && !next.seek_cutoff(cutoff, &clock)
        {
            self.notify("No source history at the replay cursor");
            return;
        }
        if let Some(replay) = &self.replay {
            next.state.set_speed(replay.state.speed);
            if replay.state.is_playing() {
                next.handle_action(ReplayAction::Play);
            }
        }
        self.replay = Some(next);
        self.replay_recording = recording;
        self.replay_interval = interval;
        self.hold_replay_cursor(held);
        self.replay_control.set_automatic_update_interval(false);
        self.push_replay_window_to_chart();
        self.chart.set_replay_source(bars, clock);
        if let Some(driver) = market_driver {
            if let Some(time) = self.chart.replay_time() {
                driver.seek_execution(time - chrono::TimeDelta::nanoseconds(1));
            }
            if self.chart.replay_driver().is_none() {
                self.chart.set_conversion(None);
                self.chart.set_market_replay(Some(driver));
                self.chart.set_signal_source(None);
            }
        }
        let driver = self.chart.replay_driver().cloned();
        let unit = self.live.instrument().unit;
        for (index, extra) in self.extra_charts.iter_mut().enumerate() {
            let slot = if index >= self.layout_slot {
                index + 1
            } else {
                index
            };
            if self.replay_slots.contains(&slot) {
                let (bars, clock) = replay_source(&extra.live, interval, &extra.chart);
                extra.chart.set_replay_source(bars, clock);
                if let Some(driver) = &driver
                    && extra.live.instrument().unit == unit
                {
                    extra.chart.set_conversion(None);
                    extra.chart.set_market_replay(Some(driver.clone()));
                    extra.chart.set_signal_source(None);
                }
            }
        }
        self.configure_replay_intervals();
    }

    pub(super) fn show_replay_start(&mut self, ctx: &egui::Context) {
        let dialog = self.replay_start.is_open;
        let action = self.replay_start.show(ctx);
        if action != ReplayStartAction::None {
            ctx.request_repaint();
        }
        self.apply_replay_start(action);
        if !self.replay_selecting || dialog {
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.cancel_replay_selection();
            ctx.request_repaint();
        } else if !egui::Popup::is_any_open(ctx)
            && let Some(pointer) = ctx.pointer_hover_pos()
            && let Some(index) = self.replay_start_bar(pointer)
        {
            let plot = self.chart.get_rendered_price_rect();
            let x = self.chart.get_chart_mapping().idx_to_x(index);
            let layer = egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::NULL.with("replay_start_line"),
            );
            paint_start_line(
                &ctx.layer_painter(layer).with_clip_rect(plot),
                plot,
                egui::pos2(x, pointer.y),
            );
        }
    }

    /// The shown bar the start line marks and a click starts at, for a pointer anywhere in the
    /// rendered price pane, its volume band included: the bar under it, or the last bar after it.
    pub(super) fn replay_start_bar(&self, pointer: egui::Pos2) -> Option<usize> {
        let shown = self.chart.state().shown().len();
        (shown > 0 && self.chart.get_rendered_price_rect().contains(pointer)).then(|| {
            let index = self.chart.get_chart_mapping().x_to_idx(pointer.x);
            index.min(shown - 1)
        })
    }

    fn cancel_replay_selection(&mut self) {
        if self.replay.is_some() {
            self.replay_selecting = false;
        } else {
            self.stop_replay();
        }
    }

    /// Carries out a choice of the replay bar's start control or the date dialog. A running replay
    /// restarts from it, keeping its update interval.
    pub(super) fn apply_replay_start(&mut self, action: ReplayStartAction) {
        match action {
            ReplayStartAction::None => {}
            ReplayStartAction::SelectBar if self.replay_selecting => {
                self.cancel_replay_selection();
            }
            ReplayStartAction::SelectBar => self.select_replay_start(),
            ReplayStartAction::SelectDate => {
                let first = self.replay_start_bars().first().map(|bar| bar.time);
                self.replay_start.open_for_chart(&self.chart, first);
            }
            ReplayStartAction::Resume if self.synthetic_only("Replay") => {}
            ReplayStartAction::Resume => {
                if let Some((session, interval)) = self.replay_session.clone() {
                    let cutoff = self.replay_session_cutoff;
                    let automatic = self.replay_session_automatic;
                    self.replay_selecting = false;
                    self.restore_replayed_charts(&session.charts);
                    if session.symbol != self.state.symbol {
                        self.switch_symbol(&session.symbol);
                    }
                    let clock = source_clock(&self.chart, interval);
                    // Use the saved recording, else the feed's capture, and validate the
                    // execution before starting replay or pausing any live feed.
                    let saved = self
                        .replay_session_recording
                        .clone()
                        .filter(|_| interval.is_trade_based());
                    let imported = self.replay_session_imported;
                    let bars = if let Some(recording) = &saved {
                        recording.bars(&self.state.symbol, clock)
                    } else if imported {
                        // The feed's capture holds other executions than the file did.
                        Vec::new()
                    } else if interval.is_trade_based() {
                        self.market_recording().bars(&self.state.symbol, clock)
                    } else {
                        self.live
                            .snapshot(interval, clock, self.chart.extended_hours())
                    };
                    let mut replay = ReplayController::new(bars.clone(), Vec::new())
                        .with_symbol(self.state.symbol.clone());
                    if !replay.restore_session(&session) {
                        self.replay_session = Some((session, interval));
                        self.cancel_replay_selection();
                        self.notify(if imported {
                            "Saved replay needs its recording file: open it again from Market recording > Open local recording"
                        } else if interval.is_trade_based() {
                            "Saved replay needs its market recording, which is no longer available"
                        } else {
                            "Saved replay needs source history that is no longer available"
                        });
                        return;
                    }
                    self.replay_scope = replay.state.scope;
                    if imported && let Some(recording) = saved {
                        let loaded = LoadedRecording {
                            driver: recording.driver(),
                            // The driver validated an instrument for each recorded symbol.
                            instrument: (recording.instruments.iter())
                                .find(|instrument| instrument.symbol == self.state.symbol)
                                .cloned()
                                .expect("a recorded instrument"),
                            bars,
                            recording,
                        };
                        if let Err(error) = self.open_recording(loaded) {
                            self.cancel_replay_selection();
                            self.notify(&error);
                            return;
                        }
                        if self.recording_files.opened {
                            self.replay = Some(replay);
                            self.replay_control.set_automatic_update_interval(automatic);
                            self.push_replay_window_to_chart();
                            if let Some(cutoff) = cutoff {
                                self.apply_replay_window(cutoff);
                            }
                        }
                        return;
                    }
                    self.start_replay();
                    self.replay = Some(replay);
                    self.replay_interval = interval;
                    self.push_replay_window_to_chart();
                    self.set_replay_interval_with(interval, saved);
                    self.replay_control.set_automatic_update_interval(automatic);
                    if interval.is_trade_based()
                        && self.chart.replay_driver().is_some()
                        && let Some(cutoff) = cutoff
                    {
                        self.apply_replay_window(cutoff);
                    } else if self.chart.replay_driver().is_none() {
                        self.hold_replay_cursor(cutoff);
                        self.push_replay_window_to_chart();
                    }
                }
            }
            choice => {
                let bars = self.replay_start_bars();
                let index = match choice {
                    ReplayStartAction::Date(time) => bars.partition_point(|bar| bar.time < time),
                    ReplayStartAction::Random => {
                        use std::hash::BuildHasher;
                        std::collections::hash_map::RandomState::new().hash_one(chrono::Utc::now())
                            as usize
                            % bars.len().max(1)
                    }
                    _ => 0,
                };
                if index >= bars.len() {
                    self.notify("No history on or after the selected date");
                    return;
                }
                self.start_replay_at(index);
            }
        }
    }

    /// Puts each chart a saved replay covered and the layout shows back on its symbol and
    /// interval, the chart the replay ran on last so that it ends active. Without that chart the
    /// replay runs on the active one, as for a session saved without charts.
    fn restore_replayed_charts(&mut self, charts: &[ReplayChart]) {
        let active = self.layout_slot;
        let shown = self
            .layout
            .mode
            .chart_count()
            .min(self.extra_charts.len() + 1);
        for chart in charts.iter().skip(1).chain(charts.first()) {
            if chart.slot < shown {
                self.activate_chart_slot(chart.slot);
                if chart.symbol != self.state.symbol {
                    self.switch_symbol(&chart.symbol);
                }
                if chart.interval != self.state.timeframe {
                    self.switch_timeframe(chart.interval);
                }
            }
        }
        if charts.first().is_none_or(|source| source.slot >= shown) {
            self.activate_chart_slot(active);
        }
    }

    pub(super) fn handle_replay_bar_click(
        &mut self,
        ctx: &egui::Context,
        time: chrono::DateTime<chrono::Utc>,
    ) {
        if !self.replay_selecting {
            return;
        }
        ctx.request_repaint();
        self.replay_selecting = false;
        // The click picked a bar, not the series under it.
        self.chart.clear_selection();
        if self.recording_files.opened {
            // Its bars are executions: the clicked bar ends at its last one, or a quiet bar at its
            // open.
            // shortcut: a tick bar opens at its first execution, so a click on one goes there;
            // count the bar's executions if tick charts need it whole.
            let clock = self.chart.bar_clock();
            let end = self
                .bars
                .partition_point(|bar| clock.bar_open(bar.time) <= time);
            let last = self.bars[..end]
                .last()
                .map_or(time, |bar| bar.time.max(time));
            return self.seek_recording(last);
        }
        // A trade-by-trade replay shows only the recorded bars, so the time finds the bar.
        let index = self
            .replay_start_bars()
            .partition_point(|bar| bar.time <= time)
            .saturating_sub(1);
        self.start_replay_at(index);
    }

    /// The bars a replay start picks from: a running replay hides the history after its cursor
    /// from the chart.
    fn replay_start_bars(&self) -> &[Bar] {
        if self.replay.is_some() {
            &self.bars
        } else {
            self.chart.bars(SeriesId::MAIN)
        }
    }

    /// Starts replay at bar `index` of [`Self::replay_start_bars`], as picking that bar does,
    /// ending a replay already running but keeping its update interval. A new replay on a weekly
    /// or monthly chart steps by days. An open recording stays open and moves to that execution.
    pub(crate) fn start_replay_at(&mut self, index: usize) {
        if self.recording_files.opened {
            if let Some(time) = self.bars.get(index).map(|bar| bar.time) {
                self.seek_recording(time);
            }
            return;
        }
        if self.hold_replay_move(ReplayMove::StartAt(index), None) {
            return;
        }
        let automatic = self.replay_control.uses_automatic_update_interval();
        let interval = self.replay.is_some().then_some(self.replay_interval);
        self.stop_replay();
        self.start_replay();
        if let Some(replay) = &mut self.replay {
            replay.handle_action(ReplayAction::JumpToBar(index));
        }
        self.push_replay_window_to_chart();
        if automatic {
            self.set_automatic_replay_interval();
        } else if let Some(interval) = interval {
            self.set_replay_interval(interval);
        } else if self.automatic_replay_interval() != self.replay_interval {
            // A new replay steps by days on weekly and monthly charts, else by an interval every
            // replayed chart can use.
            self.set_replay_interval(self.automatic_replay_interval());
        }
    }

    /// Restarts the open recording paused at `time`, kept within its executions. As any new
    /// start, it asks first while the replay account has history.
    fn seek_recording(&mut self, time: DateTime<Utc>) {
        if self.hold_replay_move(ReplayMove::Recording(time), None) {
            return;
        }
        let clock = source_clock(&self.chart, self.replay_interval);
        let (Some(driver), Some(replay), Some(first), Some(last)) = (
            self.chart.replay_driver().cloned(),
            self.replay.as_mut(),
            self.bars.first(),
            self.bars.last(),
        ) else {
            return;
        };
        let time = time.clamp(first.time, last.time);
        driver.seek_execution(time);
        replay.handle_action(ReplayAction::Pause);
        replay.seek_cutoff(time + chrono::TimeDelta::nanoseconds(1), &clock);
        self.replay_start.is_open = false;
        self.replay_selecting = false;
        self.replay_applied = None;
        self.replay_control.show_control();
        self.push_market_replay_window();
    }
}

fn restore_conversion(chart: &mut egui_charts::Chart, live: &LiveFeed) {
    chart.set_conversion(conversion(
        live.instrument().unit.as_deref() == Some("US cents"),
        live.view(chart.extended_hours()).1,
    ));
}

/// The existing adjustment and the price unit travel together through the host feed contract.
pub(super) fn conversion(cents: bool, adjusted: bool) -> Option<String> {
    match (cents, adjusted) {
        (false, false) => None,
        (false, true) => Some("adjusted".into()),
        (true, false) => Some("cents".into()),
        (true, true) => Some("cents-adjusted".into()),
    }
}

/// The replay source of `interval` for `chart`, with its clock. The feed keeps trades from a
/// minute on, so a one-trade source leaves out the chart bar that opened before the minute of
/// its first trade: that bar lost earlier trades, and the chart shows its own bar there.
fn replay_source(
    live: &LiveFeed,
    interval: Timeframe,
    chart: &egui_charts::Chart,
) -> (Vec<Bar>, BarClock) {
    let clock = source_clock(chart, interval);
    let mut bars = live.snapshot(interval, clock.clone(), chart.extended_hours());
    if interval.is_trade_based()
        && let Some(first) = bars.first()
    {
        let from = BarClock::new(Timeframe::Min1).bar_open(first.time);
        let chart_clock = chart.bar_clock();
        // shortcut: a bar whose first minute had no trades is left out too; expose the feed's
        // retention start if that shows.
        let end = bars.partition_point(|bar| chart_clock.bar_open(bar.time) < from);
        bars.drain(..end);
    }
    (bars, clock)
}

/// A fixed common step of two chart intervals, capped at a day for calendar charts.
fn common_replay_interval(a: Timeframe, b: Timeframe) -> Timeframe {
    if a.is_trade_based() || b.is_trade_based() {
        return Timeframe::Ticks(NonZeroU64::MIN);
    }
    let normalize = |interval| match interval {
        Timeframe::Week1 | Timeframe::Month1 | Timeframe::Weeks(_) | Timeframe::Months(_) => {
            Timeframe::Day1
        }
        _ => interval,
    };
    let (a, b) = (normalize(a), normalize(b));
    let mut left = a.duration_ms();
    let mut right = b.duration_ms();
    while right != 0 {
        (left, right) = (right, left % right);
    }
    // Keep the source interval's identity when it is already the common step.
    if left == a.duration_ms() {
        return a;
    }
    if left == b.duration_ms() {
        return b;
    }
    // A fixed duration must not become a calendar week or month of the same nominal length.
    Timeframe::all()
        .into_iter()
        .find(|interval| interval.duration_ms() == left && left < Timeframe::Day1.duration_ms())
        .unwrap_or_else(|| {
            if left % 1000 == 0 {
                Timeframe::Custom(NonZeroU64::new((left / 1000) as u64).unwrap())
            } else {
                Timeframe::Ticks(NonZeroU64::MIN)
            }
        })
}

/// Whether replay can step by `update` on a chart of `chart` bars: a finer time interval, of a
/// day at most, that divides it. Trade-based intervals have no duration and never do.
fn divides(update: Timeframe, chart: Timeframe) -> bool {
    let (step, bar) = (update.duration_ms(), chart.duration_ms());
    (1..=Timeframe::Day1.duration_ms()).contains(&step) && step < bar && bar % step == 0
}

fn source_clock(chart: &egui_charts::Chart, interval: Timeframe) -> BarClock {
    use egui_charts::scales::TimezoneMode;
    // The chart's own bars close where its replay completes them, which the session decides.
    if chart.timeframe() == Some(interval) {
        return chart.bar_clock();
    }
    let clock = BarClock::new(interval);
    let clock = match &chart.chart_options().time_scale.timezone {
        TimezoneMode::Local => clock.with_local_timezone(),
        TimezoneMode::Exchange(fallback) => clock.with_timezone(
            chart
                .instrument()
                .and_then(|instrument| instrument.time_zone.as_ref())
                .cloned()
                .unwrap_or_else(|| fallback.clone()),
        ),
        zone => zone
            .to_tz()
            .map_or(clock.clone(), |zone| clock.with_timezone(zone)),
    };
    // A finer step keeps the chart's trading hours, so it forms the chart's bars from the same
    // trades and completes them where the chart's own clock does.
    if interval.is_trade_based() {
        return clock;
    }
    match chart.instrument().and_then(|instrument| {
        Some((
            instrument.time_zone.clone().unwrap_or_else(TimezoneId::utc),
            instrument.session.clone()?,
        ))
    }) {
        Some((zone, session)) => clock.with_session_hours(
            zone,
            session,
            chart.extended_hours(),
            chart.overnight_hours(),
        ),
        None => clock,
    }
}

pub(super) fn book_snapshot(
    market: &super::market::Market,
    orders: Option<&super::orders::Orders>,
    time: DateTime<Utc>,
) -> MarketEvent {
    match orders {
        Some(orders) => {
            let (sequence, orders) = orders.snapshot();
            MarketEvent::OrderSnapshot { sequence, orders }
        }
        None => {
            let (sequence, book) = market.snapshot(time);
            MarketEvent::DepthSnapshot { sequence, book }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_charts::model::{Bar, OrderSide};
    use egui_charts::ui::floating_replay_control::ReplayControlAction;

    fn replay_test_ui(app: &mut DemoApp, ui: &mut egui::Ui) {
        app.show_top_toolbar(ui, app.theme.ui.panel_bg);
        app.reserve_replay_strip(ui, app.theme.ui.panel_bg);
        app.show_replay_control(ui.ctx());
        app.show_replay_trading(ui.ctx());
    }

    fn replay_ui_texts(app: &mut DemoApp, ctx: &egui::Context) -> Vec<(String, egui::Rect)> {
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = super::super::tests::ui_frame(ctx, egui::vec2(1440.0, 900.0), vec![], |ui| {
                replay_test_ui(app, ui);
            });
        }
        texts
    }

    /// The depth panel is offered and Time and Sales lists, newest first, the chart's executions
    /// before the replay cutoff, as far as the panel paints them.
    fn assert_replayed_tape(app: &mut DemoApp, ctx: &egui::Context, step: &str) {
        assert!(
            egui_charts::ui::trading::DepthPanel::is_available(&app.chart),
            "{step}"
        );
        app.time_and_sales.show_milliseconds = true;
        let mut texts = Vec::new();
        for _ in 0..2 {
            texts = super::super::tests::ui_frame(ctx, egui::vec2(400.0, 900.0), vec![], |ui| {
                app.time_and_sales.show(ui);
            });
        }
        app.time_and_sales.show_milliseconds = false;
        // The time column: "HH:MM:SS.mmm".
        let painted: Vec<_> = (texts.into_iter().map(|(text, _)| text))
            .filter(|text| {
                text.len() == 12
                    && text.char_indices().all(|(i, c)| match i {
                        2 | 5 => c == ':',
                        8 => c == '.',
                        _ => c.is_ascii_digit(),
                    })
            })
            .collect();
        let cutoff = app.chart.replay_time().unwrap();
        let zone = &app.time_and_sales.config.timezone;
        let mut expected: Vec<_> = (app.chart.trades(SeriesId::MAIN))
            .filter(|trade| trade.ts < cutoff)
            .map(|trade| {
                trade
                    .ts
                    .with_timezone(zone)
                    .format("%H:%M:%S%.3f")
                    .to_string()
            })
            .collect();
        expected.reverse();
        assert!(!painted.is_empty(), "{step}");
        assert_eq!(
            painted,
            expected[..painted.len().min(expected.len())],
            "{step}"
        );
        if expected.len() < 10 {
            assert_eq!(painted, expected, "{step}");
        }
    }

    fn click_replay_ui(app: &mut DemoApp, ctx: &egui::Context, label: &str) {
        let shown = replay_ui_texts(app, ctx);
        let size = egui::vec2(1440.0, 900.0);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| replay_test_ui(app, ui),
        );
        let point = shown
            .iter()
            .find(|(text, _)| text == label)
            .map(|(_, rect)| rect.center())
            .or_else(|| {
                output
                    .platform_output
                    .accesskit_update
                    .as_ref()?
                    .nodes
                    .iter()
                    .find_map(|(_, node)| {
                        if node.label() != Some(label) {
                            return None;
                        }
                        let rect = node.bounds()?;
                        Some(egui::pos2(
                            (rect.x0 + rect.x1) as f32 / 2.0,
                            (rect.y0 + rect.y1) as f32 / 2.0,
                        ))
                    })
            })
            .unwrap_or_else(|| panic!("missing replay control: {label}"));
        output.drop_without_applying_deltas();
        super::super::tests::ui_click(ctx, size, point, |ui| replay_test_ui(app, ui));
    }

    /// Local files must round-trip their price basis and book events, and reject bad input before replacement.
    #[test]
    fn local_recordings_roundtrip_and_invalid_imports_keep_the_workspace() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        super::super::tests::settle(&mut app, &ctx);
        app.live.set_paused(true);
        app.chart.set_conversion(Some("cents".into()));
        app.regenerate_bars();
        super::super::tests::settle(&mut app, &ctx);
        app.live.set_paused(false);
        app.live
            .advance(app.live.now() + chrono::TimeDelta::seconds(20));
        app.live.set_paused(true);
        let mut events = Vec::new();
        app.live.read_recording(&mut events);
        assert!(
            events
                .iter()
                .any(|e| matches!(e.event, MarketEvent::Quote(_)))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e.event, MarketEvent::Trade(_)))
        );
        let end = events.last().unwrap().time;
        let sequence = events.last().unwrap().sequence;
        let quote = events
            .iter()
            .find_map(|event| match &event.event {
                MarketEvent::Quote(quote) => Some(quote.clone()),
                _ => None,
            })
            .unwrap();
        // Supplied quotes and executions exercise batching and stepping even in a quiet session.
        for i in 1..=600 {
            let mut quote = quote.clone();
            quote.ts = end + chrono::TimeDelta::milliseconds(i);
            events.push(ReplayEvent::new(
                &app.state.symbol,
                quote.ts,
                sequence + i as u64,
                if i % 100 == 0 {
                    MarketEvent::Trade(egui_charts::model::Tick::new(
                        quote.ts,
                        quote.ask,
                        1.0,
                        Some(OrderSide::Buy),
                    ))
                } else {
                    MarketEvent::Quote(quote)
                },
            ));
        }
        let first_price = events
            .iter()
            .find_map(|event| match &event.event {
                MarketEvent::Trade(trade) => Some(trade.price),
                _ => None,
            })
            .unwrap();
        let bytes = recording_bytes(&app.live.instrument(), &events).unwrap();
        let mut import = RecordingImport::new(bytes.clone()).unwrap();
        let mut batches = 1;
        while !import.read_batch().unwrap() {
            batches += 1;
        }
        assert!(batches > 1, "parsing yields between bounded batches");
        assert_eq!(import.events, events);
        let loaded = import.finish().unwrap();
        assert_eq!(loaded.instrument.unit.as_deref(), Some("US cents"));
        assert_eq!(loaded.instrument.tick_size, app.live.instrument().tick_size);
        assert_eq!(loaded.instrument.session, app.live.instrument().session);
        assert_eq!(loaded.instrument.time_zone, app.live.instrument().time_zone);
        let first = loaded.bars[0].time;
        let last = loaded.bars.last().unwrap().time;
        app.chart.set_conversion(None);
        app.regenerate_bars();
        super::super::tests::settle(&mut app, &ctx);
        let (tx, rx) = std::sync::mpsc::channel();
        app.recording_files.selected = Some(rx);
        tx.send(Ok(Some(bytes.clone()))).unwrap();
        for _ in 0..16 {
            super::super::tests::settle(&mut app, &ctx);
            if app.chart.replay_driver().is_some() {
                break;
            }
        }
        let driver = app.chart.replay_driver().unwrap().clone();
        assert_eq!(
            app.chart.instrument().unwrap().unit.as_deref(),
            Some("US cents")
        );
        assert!(
            !app.layout_groups().cents[app.layout_slot],
            "an imported price basis must not change the saved live workspace"
        );
        assert_eq!(driver.time(), first);
        assert_eq!(
            app.chart.bars(SeriesId::MAIN).last().map(|bar| bar.close),
            Some(first_price),
            "imported executions must reach the chart at its cursor"
        );
        app.handle_replay_control(ReplayControlAction::StepForward);
        assert!(driver.time() > first);
        app.handle_replay_control(ReplayControlAction::Play);
        assert!(driver.speed() > 0.0);
        app.handle_replay_control(ReplayControlAction::Pause);
        assert_eq!(driver.speed(), 0.0);
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        assert!(driver.time() >= last);
        app.handle_replay_control(ReplayControlAction::GoToStart);
        assert_eq!(driver.time(), first);
        super::super::tests::settle(&mut app, &ctx);
        let bars = app.chart.bars(SeriesId::MAIN).to_vec();
        let range = driver.time_range();
        let mut oversized_frame = bytes.clone();
        let mut checked = RecordingImport::new(bytes.clone()).unwrap();
        oversized_frame[checked.offset..checked.offset + 4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        let mut unsupported = bytes.clone();
        unsupported[0] = b'?';
        for invalid in [
            unsupported,
            oversized_frame,
            bytes[..bytes.len() - 1].to_vec(),
            vec![0; MAX_RECORDING_BYTES + 1],
        ] {
            let result = RecordingImport::new(invalid.clone()).and_then(|mut import| {
                while !import.read_batch()? {}
                import.finish()
            });
            assert!(result.is_err());
            let (tx, rx) = std::sync::mpsc::channel();
            app.recording_files.selected = Some(rx);
            tx.send(Ok(Some(invalid))).unwrap();
            for _ in 0..16 {
                super::super::tests::settle(&mut app, &ctx);
                if app.recording_files.selected.is_none() && app.recording_files.parsing.is_none() {
                    break;
                }
            }
            assert_eq!(app.chart.bars(SeriesId::MAIN), bars);
            assert!(Arc::ptr_eq(app.chart.replay_driver().unwrap(), &driver));
            assert_eq!(driver.time_range(), range);
        }
        while !checked.read_batch().unwrap() {}
        let mut other = checked.finish().unwrap();
        other.instrument.symbol = "OTHER".into();
        assert!(app.open_recording(other).unwrap_err().contains("OTHER"));
        assert!(Arc::ptr_eq(app.chart.replay_driver().unwrap(), &driver));
        app.stop_replay();
        super::super::tests::settle(&mut app, &ctx);
        assert!(app.chart.replay_driver().is_none());
        assert_eq!(
            app.chart.instrument().unwrap().currency.as_deref(),
            Some("USD")
        );
        assert!(app.chart.instrument().unwrap().unit.is_none());
        assert!(!app.chart.bars(SeriesId::MAIN).is_empty());
    }

    /// A seek back in an opened recording resumes from a checkpoint and shows what a replay
    /// from the first event shows, inside a partly filled volume candle.
    #[test]
    fn seeking_back_in_a_recording_resumes_from_a_checkpoint() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        super::super::tests::settle(&mut app, &ctx);
        let volume_bars = 5.0;
        app.switch_timeframe(Timeframe::Volume(NonZeroU64::new(5).unwrap()));
        super::super::tests::settle(&mut app, &ctx);
        app.live.set_paused(false);
        app.live
            .advance(app.live.now() + chrono::TimeDelta::seconds(20));
        app.live.set_paused(true);
        let mut events = Vec::new();
        app.live.read_recording(&mut events);
        let last = events.last().unwrap().clone();
        let price = (events.iter().rev())
            .find_map(|event| match &event.event {
                MarketEvent::Quote(quote) => Some(quote.ask),
                _ => None,
            })
            .unwrap();
        let recorded = events.len();
        for i in 1..=9000 {
            let time = last.time + chrono::TimeDelta::milliseconds(i);
            let trade = egui_charts::model::Tick::new(time, price, 1.0, Some(OrderSide::Buy));
            events.push(ReplayEvent::new(
                &app.state.symbol,
                time,
                last.sequence + i as u64,
                MarketEvent::Trade(trade),
            ));
        }
        // The first appended execution from the 6,000th on that leaves its volume bar part full.
        let mut volume = 0.0;
        let (target, through) = (events.iter().enumerate())
            .find_map(|(at, event)| {
                if let MarketEvent::Trade(trade) = &event.event {
                    volume += trade.size;
                }
                let part = volume % volume_bars;
                (at >= recorded + 6000 && part > 1e-6 && part < volume_bars - 1e-6)
                    .then_some((event.time, at + 1))
            })
            .unwrap();
        let bytes = recording_bytes(&app.live.instrument(), &events).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        app.recording_files.selected = Some(rx);
        tx.send(Ok(Some(bytes))).unwrap();
        for _ in 0..16 {
            super::super::tests::settle(&mut app, &ctx);
            if app.chart.replay_driver().is_some() {
                break;
            }
        }
        let driver = app.chart.replay_driver().unwrap().clone();
        app.seek_recording(events.last().unwrap().time);
        super::super::tests::settle(&mut app, &ctx);
        assert!(driver.checkpoint_stats().checkpoints > 0);
        app.seek_recording(target);
        super::super::tests::settle(&mut app, &ctx);
        let stats = driver.checkpoint_stats();
        assert_eq!(stats.seek_resumed, 1);
        assert!(
            stats.seek_events < through,
            "{} events fed",
            stats.seek_events
        );
        let bars = app.chart.bars(SeriesId::MAIN).to_vec();
        let trades: Vec<_> = app.chart.trades(SeriesId::MAIN).cloned().collect();
        let part = volume - volume_bars * (volume / volume_bars).floor();
        assert!((bars.last().unwrap().volume - part).abs() < 1e-9);
        driver.set_checkpoint_budget(0);
        app.seek_recording(target);
        super::super::tests::settle(&mut app, &ctx);
        assert_eq!(driver.checkpoint_stats().seek_resumed, 0);
        assert_eq!(app.chart.bars(SeriesId::MAIN), bars);
        assert!(app.chart.trades(SeriesId::MAIN).eq(&trades));
    }

    /// A fixed unit conversion must reach source prices, feed metadata, replay and saved layouts.
    #[test]
    fn cents_prices_survive_streaming_replay_and_layout_restore() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T23:59:59Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        super::super::tests::settle(&mut app, &ctx);
        app.live.set_paused(true);
        let display_interval = app.state.timeframe;
        let raw = app.live.snapshot(
            app.state.timeframe,
            app.chart.bar_clock(),
            app.chart.extended_hours(),
        );
        let raw_tick = app.live.instrument().tick_size.unwrap();
        let raw_quote = app.live.quote(app.live.now()).unwrap();
        app.chart.set_conversion(Some("cents".into()));
        app.regenerate_bars();
        super::super::tests::settle(&mut app, &ctx);
        assert_eq!(app.chart.conversion(), Some("cents"));
        assert_eq!(
            app.chart.instrument().unwrap().unit.as_deref(),
            Some("US cents")
        );
        assert!((app.live.instrument().tick_size.unwrap() - raw_tick * 100.0).abs() < 1e-9);
        for (raw, cents) in raw.iter().zip(app.chart.bars(SeriesId::MAIN)) {
            assert_eq!((raw.time, raw.volume), (cents.time, cents.volume));
            for (usd, cents) in [raw.open, raw.high, raw.low, raw.close].into_iter().zip([
                cents.open,
                cents.high,
                cents.low,
                cents.close,
            ]) {
                assert!((usd * 100.0 - cents).abs() < 1e-7);
            }
        }
        assert!(
            (app.live.quote(app.live.now()).unwrap().last - raw_quote.last * 100.0).abs() < 1e-7
        );
        let saved = app.capture_layout().unwrap();
        app.storage
            .save_layout_groups("Unit sample", &app.layout_groups())
            .unwrap();
        app.chart.set_conversion(None);
        app.regenerate_bars();
        assert!(app.restore_layout("Unit sample".into(), saved, Ok(Vec::new())));
        app.regenerate_bars();
        super::super::tests::settle(&mut app, &ctx);
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::minutes(2));
        super::super::tests::settle(&mut app, &ctx);
        let mut events = Vec::new();
        app.live.read_recording(&mut events);
        assert!(
            events.iter().any(
                |e| matches!(&e.event, MarketEvent::Trade(t) if t.price > raw_quote.last * 50.0)
            )
        );
        app.start_replay();
        app.set_replay_interval(Timeframe::Ticks(NonZeroU64::MIN));
        super::super::tests::settle(&mut app, &ctx);
        assert!(app.chart.replay_driver().is_some());
        assert!(
            !app.chart.bars(SeriesId::MAIN).is_empty(),
            "converted executions must appear during market replay"
        );
        assert!(app.extra_charts[0].chart.replay_driver().is_none());
        assert_eq!(
            app.extra_charts[0]
                .chart
                .instrument()
                .unwrap()
                .currency
                .as_deref(),
            Some("USD")
        );
        assert_eq!(
            app.chart.instrument().unwrap().unit.as_deref(),
            Some("US cents")
        );
        app.switch_timeframe(Timeframe::Min5);
        super::super::tests::settle(&mut app, &ctx);
        assert_eq!(
            app.chart.instrument().unwrap().unit.as_deref(),
            Some("US cents")
        );
        assert_eq!(app.live.instrument().unit.as_deref(), Some("US cents"));
        assert!(app.chart.replay_driver().is_some());
        app.switch_timeframe(display_interval);
        app.stop_replay();
        app.chart.set_conversion(None);
        app.regenerate_bars();
        super::super::tests::settle(&mut app, &ctx);
        assert_eq!(
            app.chart.instrument().unwrap().currency.as_deref(),
            Some("USD")
        );
        let restored = &app.chart.bars(SeriesId::MAIN)[0];
        // Streaming can evict the oldest minutes, so compare the same historical bar by time.
        let original = raw
            .iter()
            .find(|bar| bar.time == restored.time)
            .expect("the restored historical bar must exist in the original snapshot");
        assert!((restored.close - original.close).abs() < 1e-7);
    }

    /// Runs one frame of `draw` at 1440 by 900 and returns the texts it paints with their rects.
    fn painted(
        app: &mut DemoApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        draw: fn(&mut DemoApp, &mut egui::Ui),
    ) -> Vec<(String, egui::Rect)> {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| draw(app, ui),
        );
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        texts
    }

    /// Clicks the painted text `label`, such as a button's, and returns the next frame's texts.
    /// A dialog paints nothing in its first frame, so the second is read.
    fn click_text(
        app: &mut DemoApp,
        ctx: &egui::Context,
        label: &str,
        draw: fn(&mut DemoApp, &mut egui::Ui),
    ) -> Vec<(String, egui::Rect)> {
        painted(app, ctx, vec![], draw);
        let texts = painted(app, ctx, vec![], draw);
        let pos = texts
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("{label} is not painted"))
            .1
            .center();
        painted(app, ctx, vec![egui::Event::PointerMoved(pos)], draw);
        for pressed in [true, false] {
            let click = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            painted(app, ctx, vec![click], draw);
        }
        painted(app, ctx, vec![], draw)
    }

    /// A whole demo frame.
    fn demo(app: &mut DemoApp, ui: &mut egui::Ui) {
        eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
    }

    /// The demo paused on three one-minute bars closing at 100, 80 and 110, with the paper
    /// account connected, its panel open and market orders sent without the ticket.
    fn paper_demo(ctx: &egui::Context) -> (Box<DemoApp>, String) {
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T12:05:14Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, ctx);
        app.live.set_paused(true);
        let start = chrono::DateTime::from_timestamp(1_704_067_200, 0).unwrap();
        let bars = [100.0, 80.0, 110.0]
            .into_iter()
            .enumerate()
            .map(|(i, price)| {
                Bar::new(
                    start + chrono::Duration::minutes(i as i64),
                    price,
                    price,
                    price,
                    price,
                    1.0,
                )
            })
            .collect();
        app.chart.set_data(SeriesId::MAIN, bars);
        let symbol = app.chart.symbol().to_owned();
        app.paper.set_price(&symbol, 100.0);
        app.connect_paper();
        app.trading.display.instant_orders = true;
        (app, symbol)
    }

    /// Three whole frames, which also load the trading rules of a newly connected account, so
    /// that the next market order is placed at once. Returns the texts of the last.
    fn frames(app: &mut DemoApp, ctx: &egui::Context) -> Vec<String> {
        for _ in 0..2 {
            painted(app, ctx, vec![], demo);
        }
        let texts = painted(app, ctx, vec![], demo);
        texts.into_iter().map(|(text, _)| text).collect()
    }

    fn market_order(app: &mut DemoApp, ctx: &egui::Context, symbol: &str, side: OrderSide) {
        app.trading.trade(symbol.to_owned(), side);
        app.trading.poll(ctx, &mut app.toasts);
    }

    /// The symbol of the chart in `slot`, the active one included.
    fn symbol_at(app: &DemoApp, slot: usize) -> String {
        let chart = match slot.cmp(&app.layout_slot) {
            std::cmp::Ordering::Equal => &app.chart,
            std::cmp::Ordering::Less => &app.extra_charts[slot].chart,
            std::cmp::Ordering::Greater => &app.extra_charts[slot - 1].chart,
        };
        chart.symbol().to_owned()
    }

    fn cursor(app: &DemoApp) -> usize {
        app.replay.as_ref().expect("replay is on").state.curr_bar
    }

    /// A step back to a bar before the replay account's last fill waits for the answer of the
    /// replay trading prompt: the cursor and the position stay until then, Escape drops the
    /// step, and a new account takes it. A step back that passes no fill needs no answer.
    #[test]
    fn a_replay_step_back_past_a_fill_asks_before_the_account_changes() {
        let has = |texts: &[String], text: &str| texts.iter().any(|painted| painted == text);
        let ctx = egui::Context::default();
        let (mut app, symbol) = paper_demo(&ctx);
        app.start_replay();
        app.handle_replay_control(ReplayControlAction::NextBar);
        frames(&mut app, &ctx);
        market_order(&mut app, &ctx, &symbol, OrderSide::Buy);
        assert!(has(&frames(&mut app, &ctx), "Long"), "bought on bar 1");

        // Forward and back to the bar of the fill: nothing is left behind.
        app.handle_replay_control(ReplayControlAction::NextBar);
        app.handle_replay_control(ReplayControlAction::PreviousBar);
        let texts = frames(&mut app, &ctx);
        assert_eq!(cursor(&app), 1);
        assert!(!has(&texts, "Trade from here"), "no fill is passed");
        assert!(has(&texts, "Long"), "the position stays");

        // Back past the fill.
        app.handle_replay_control(ReplayControlAction::PreviousBar);
        let texts = frames(&mut app, &ctx);
        assert!(
            has(&texts, "Trade from here") && has(&texts, "End session"),
            "the prompt asks first"
        );
        assert_eq!(cursor(&app), 1, "the cursor waits for the answer");
        assert!(has(&texts, "Long"), "the account waits for the answer");

        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        painted(&mut app, &ctx, vec![escape], demo);
        let texts = frames(&mut app, &ctx);
        assert!(!has(&texts, "Trade from here"), "Escape closes the prompt");
        assert_eq!(cursor(&app), 1, "Escape drops the step");
        assert!(has(&texts, "Long"), "Escape keeps the account");

        app.handle_replay_control(ReplayControlAction::PreviousBar);
        click_text(&mut app, &ctx, "Trade from here", demo);
        let texts = frames(&mut app, &ctx);
        assert!(!has(&texts, "Trade from here"));
        assert_eq!(cursor(&app), 0, "the held step is taken");
        assert!(
            has(&texts, "No open positions"),
            "a new account trades from the earlier bar"
        );
    }

    /// Leaving replay, and ending the session from the prompt, show the results of the replay
    /// account with its closed trade: bought at 100 and sold at 110 with 0.1% commission, the
    /// trade nets 10 - 0.10 - 0.11 = 9.79. Ending the session from the prompt keeps replay on
    /// and takes the held step.
    #[test]
    fn ending_a_replay_session_shows_its_results() {
        for from_prompt in [false, true] {
            let ctx = egui::Context::default();
            let (mut app, symbol) = paper_demo(&ctx);
            let settings =
                egui_charts::services::ReplayAccountSettings::new("EUR", 50_000.0, 0.001);
            assert!(app.replay_control.set_replay_account(settings));
            app.start_replay();
            frames(&mut app, &ctx);
            market_order(&mut app, &ctx, &symbol, OrderSide::Buy);
            app.handle_replay_control(ReplayControlAction::GoToEnd);
            market_order(&mut app, &ctx, &symbol, OrderSide::Sell);
            if from_prompt {
                app.handle_replay_control(ReplayControlAction::PreviousBar);
                click_text(&mut app, &ctx, "End session", demo);
                assert_eq!(cursor(&app), 1, "the held step is taken");
            } else {
                app.handle_replay_control(ReplayControlAction::Stop);
                assert!(app.replay.is_none());
            }
            let texts = frames(&mut app, &ctx);
            assert!(
                texts.iter().any(|text| text == "Replay trading results"),
                "the results open (from the prompt: {from_prompt})"
            );
            click_text(&mut app, &ctx, "List of trades", demo);
            let texts = frames(&mut app, &ctx);
            let row = [
                "Long",
                "1",
                "2024-01-01 00:00:00",
                "100",
                "2024-01-01 00:02:00",
                "110",
                "9.79 EUR",
                "9.79 EUR", // Cumulative profit; the fees column now starts beyond the frame.
            ];
            assert!(
                texts.windows(row.len()).any(|texts| texts == row),
                "the list holds the trade (from the prompt: {from_prompt}): {texts:?}"
            );
        }
    }

    #[test]
    fn replay_trades_its_own_account_and_keeps_the_live_one() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T12:05:14Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.live.set_paused(true);
        for _ in 0..4 {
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
        app.api_samples = true;
        app.refresh_strategy_signals();
        let signals = |app: &mut DemoApp| {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.chart.show(ui);
            });
            let shown = output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Signals")
            });
            output.drop_without_applying_deltas();
            shown
        };
        assert!(signals(&mut app), "live host analytics are available");
        let start = chrono::DateTime::from_timestamp(1_704_067_200, 0).unwrap();
        let bars = [100.0, 80.0, 110.0]
            .into_iter()
            .enumerate()
            .map(|(i, price)| {
                Bar::new(
                    start + chrono::Duration::minutes(i as i64),
                    price,
                    price,
                    price,
                    price,
                    1.0,
                )
            })
            .collect();
        app.chart.set_data(SeriesId::MAIN, bars);
        let symbol = app.chart.symbol().to_owned();
        app.paper.set_price(&symbol, 100.0);
        app.trading.set_service(app.paper.clone());
        app.trading.display.instant_orders = true;
        let position = |app: &mut DemoApp| {
            // The first call after reconnecting requests the symbol's trading rules.
            app.trading.poll(&ctx, &mut app.toasts);
            app.trading.trade(symbol.clone(), OrderSide::Buy);
            app.trading.poll(&ctx, &mut app.toasts);
            app.trading.trade(symbol.clone(), OrderSide::Buy);
            app.trading.poll(&ctx, &mut app.toasts);
        };
        let empty = |app: &mut DemoApp| {
            app.trading.poll(&ctx, &mut app.toasts);
            let mut empty = false;
            for _ in 0..3 {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1440.0, 900.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        app.trading.show_account_panel(ui, &symbol);
                    },
                );
                empty = output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.text() == "No open positions")
                });
                output.drop_without_applying_deltas();
            }
            empty
        };

        position(&mut app);
        assert!(!empty(&mut app));
        let live = app.paper.save();
        let settings = egui_charts::services::ReplayAccountSettings::new("EUR", 50_000.0, 0.001);
        assert!(app.replay_control.set_replay_account(settings));
        app.start_replay();
        assert!(
            empty(&mut app),
            "the replay account starts without the live position"
        );
        position(&mut app);
        let panel: fn(&mut DemoApp, &mut egui::Ui) = |app, ui| {
            let symbol = app.chart.symbol().to_owned();
            app.trading.show_account_panel(ui, &symbol);
        };
        // The balance is the capital less the commission: 50,000 - 100 x 0.001.
        let balance = |app: &mut DemoApp| {
            painted(app, &ctx, vec![], panel);
            let texts = painted(app, &ctx, vec![], panel);
            let at = texts
                .iter()
                .position(|(text, _)| text == "Account balance")
                .expect("the panel shows the balance");
            assert!(
                texts.iter().any(|(text, _)| text == "EUR"),
                "the replay account is in EUR"
            );
            texts[at - 1].0.clone()
        };
        assert_eq!(balance(&mut app), "49,999.90");
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        app.trading.trade(symbol.clone(), OrderSide::Sell);
        app.trading.poll(&ctx, &mut app.toasts);
        // Sold at 110: 49,999.90 + 10 - 110 x 0.001.
        assert_eq!(balance(&mut app), "50,009.79");
        app.stop_replay();
        assert_eq!(app.paper.save(), live, "replay left the live account alone");
        assert!(!empty(&mut app), "the live position is shown again");

        // One-trade updates move the cutoff back only to just after the last trade: no fill is undone.
        for _ in 0..4 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                app.chart.show(ui);
            })
            .drop_without_applying_deltas();
        }
        super::super::tests::finish_feed(&app.live);
        // Quiet periods can outlast two seconds; capture executions before selecting trade updates.
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::seconds(10));
        let mut events = Vec::new();
        app.live.read_recording(&mut events);
        assert!(
            events
                .iter()
                .any(|event| matches!(event.event, MarketEvent::Trade(_))),
            "trade replay requires captured executions"
        );
        let bars = app.live.snapshot(
            app.state.timeframe,
            app.chart.bar_clock(),
            app.chart.extended_hours(),
        );
        app.chart.set_data(SeriesId::MAIN, bars);
        app.start_replay();
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        position(&mut app);
        let before = app.chart.replay_time();
        let trade = Timeframe::Ticks(std::num::NonZeroU64::MIN);
        app.handle_replay_control(ReplayControlAction::SetUpdateInterval(trade));
        assert_eq!(app.replay_interval, trade);
        assert!(
            !signals(&mut app),
            "unrecorded live analytics cannot appear over recorded executions"
        );
        app.refresh_strategy_signals();
        app.advance_replay();
        assert!(
            !signals(&mut app),
            "refreshing a report cannot restore live analytics during market replay"
        );
        assert!(
            app.chart.replay_time() < before,
            "the cursor sits just after the last trade"
        );
        assert!(
            !empty(&mut app),
            "switching to trade updates must keep the position"
        );
        let driver = app.chart.replay_driver().unwrap().clone();
        let cursor = driver.time() + chrono::TimeDelta::milliseconds(50);
        driver.seek(cursor);
        app.handle_replay_control(ReplayControlAction::Close);
        assert_eq!(driver.time(), cursor, "closing the transport must not seek");
        assert!(
            !empty(&mut app),
            "closing the transport must keep the position"
        );
        let range = driver.time_range();
        assert!(range.is_some(), "the captured recording is not empty");
        app.handle_replay_control(ReplayControlAction::GoToStart);
        let first = app.replay.as_ref().unwrap().visible_bars()[0].time;
        assert_eq!(
            driver.time(),
            first,
            "the transport starts at the first recorded execution"
        );
        app.handle_replay_control(ReplayControlAction::SetUpdateInterval(app.state.timeframe));
        assert!(signals(&mut app), "candle replay restores host analytics");
        app.handle_replay_control(ReplayControlAction::SetUpdateInterval(trade));
        assert_eq!(
            app.chart.replay_driver().unwrap().time_range(),
            range,
            "returning to trade updates must retain the recording"
        );
        app.stop_replay();
        super::super::tests::settle(&mut app, &ctx);
        assert!(signals(&mut app), "leaving replay restores host analytics");
    }

    /// The feed keeps trades from 14:00, the hour two hours before 16:30: an hourly chart's
    /// one-trade source keeps them all, a four-hour chart's leaves out the bar from 12:00, which
    /// lost its first two hours, and keeps the trades from 16:00.
    #[test]
    fn trade_sources_leave_out_a_bar_the_feed_holds_in_part() {
        let time = |text: &str| text.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let live = LiveFeed::new("SAMPLE", time("2024-03-15T16:30:00Z"));
        super::super::tests::finish_feed(&live);
        let trade = Timeframe::Ticks(std::num::NonZeroU64::MIN);
        for (timeframe, from) in [
            (Timeframe::Hour1, time("2024-03-15T14:00:00Z")),
            (Timeframe::Hour4, time("2024-03-15T16:00:00Z")),
        ] {
            let mut chart =
                egui_charts::Chart::new(egui_charts::model::BarData::from_bars(Vec::new()));
            chart.set_timeframe(timeframe);
            let all = live.snapshot(trade, BarClock::new(trade), chart.extended_hours());
            assert!(
                all[0].time < time("2024-03-15T14:01:00Z"),
                "the feed keeps the first minute"
            );
            let expected: Vec<_> = all.iter().filter(|bar| bar.time >= from).cloned().collect();
            assert!(!expected.is_empty());
            assert_eq!(
                replay_source(&live, trade, &chart).0,
                expected,
                "{timeframe}"
            );
        }
    }

    /// Bars the chart shows during a market replay, after the frames that build them.
    fn shown_after_frames(app: &mut DemoApp, ctx: &egui::Context) -> Vec<Bar> {
        for _ in 0..4 {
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
        app.chart.bars(SeriesId::MAIN).to_vec()
    }

    /// With an exchange session, the chart shows the bar the replay is on. Under UTC with
    /// extended hours, the daily bar of Tuesday 10 November 2026 closes with its post-market at
    /// 01:00 UTC on Wednesday, an hour after its date ends. With regular hours in New York, the
    /// hourly bar from 10:30 on Wednesday 11 November closes at 11:30.
    #[test]
    fn session_replay_shows_the_bar_at_the_cursor() {
        for (session, zone, timeframe, time) in [
            (
                SessionType::ETH,
                "UTC",
                Timeframe::Day1,
                "2026-11-10T00:00:00Z",
            ),
            (
                SessionType::RTH,
                "America/New_York",
                Timeframe::Hour1,
                "2026-11-11T15:30:00Z",
            ),
        ] {
            let ctx = egui::Context::default();
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                "2026-11-12T15:00:00Z".parse().unwrap(),
                true,
            );
            super::super::tests::settle(&mut app, &ctx);
            app.timeframe_toolbar.set_session(session);
            app.apply_session();
            super::super::apply_timezone(&mut app.chart, &mut app.timeframe_toolbar, zone);
            app.switch_timeframe(timeframe);
            super::super::tests::settle(&mut app, &ctx);
            app.start_replay();
            let time: DateTime<Utc> = time.parse().unwrap();
            let at = app.bars.iter().position(|bar| bar.time == time).unwrap();
            app.replay
                .as_mut()
                .unwrap()
                .handle_action(ReplayAction::JumpToBar(at));
            app.push_replay_window_to_chart();
            let shown = app.chart.bars(SeriesId::MAIN).last().map(|bar| bar.time);
            assert_eq!(shown, Some(time), "{session:?} in {zone}");
        }
    }

    /// A change of the chart interval keeps a replay stepping by an interval the new chart can
    /// show: its own, or a finer one that divides it, which the update list then offers.
    #[test]
    fn interval_change_keeps_a_usable_update_step() {
        let trade = Timeframe::Ticks(NonZeroU64::MIN);
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.switch_timeframe(Timeframe::Hour1);
        app.start_replay_at(10);
        let cutoff = app.chart.replay_time().unwrap();

        app.switch_timeframe(Timeframe::Min1);
        assert_eq!(app.replay_interval, Timeframe::Min1);
        assert_eq!(
            app.replay_update_intervals(),
            [Timeframe::Min1, Timeframe::Sec1, trade]
        );
        assert_eq!(app.chart.replay_time(), Some(cutoff), "the cursor stays");
        let shown = app.chart.bars(SeriesId::MAIN).len();
        assert!(shown > 1);
        app.handle_replay_control(ReplayControlAction::NextBar);
        assert_eq!(app.chart.bars(SeriesId::MAIN).len(), shown + 1);

        app.switch_timeframe(Timeframe::Hour1);
        assert_eq!(app.replay_interval, Timeframe::Min1, "a finer step stays");
        // A fresh hourly replay, which has no finer source yet.
        app.stop_replay();
        app.start_replay_at(10);
        assert_eq!(app.replay_interval, Timeframe::Hour1);
        app.switch_timeframe(Timeframe::Day1);
        assert_eq!(app.replay_interval, Timeframe::Hour1);
        assert_eq!(
            app.replay_update_intervals(),
            [Timeframe::Day1, Timeframe::Hour1, Timeframe::Min1, trade]
        );
        // The first step opens the next day, whose bar the second step then changes.
        app.handle_replay_control(ReplayControlAction::NextBar);
        let forming = app.chart.bars(SeriesId::MAIN).last().unwrap().clone();
        let at = app.replay.as_ref().unwrap().state.curr_bar;
        let hours = replay_source(&app.live, Timeframe::Hour1, &app.chart).0;
        app.handle_replay_control(ReplayControlAction::NextBar);
        let stepped = app.chart.bars(SeriesId::MAIN).last().unwrap();
        assert_eq!(stepped.time, forming.time);
        assert_eq!(stepped.volume, forming.volume + hours[at + 1].volume);
        assert_eq!(stepped.close, hours[at + 1].close);
    }

    #[test]
    fn replay_scope_menu_controls_the_layout_and_saved_session() {
        use super::super::tests::{settle, ui_click};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        settle(&mut app, &ctx);
        // Every chart of the layout replays at one hour.
        app.switch_timeframe(Timeframe::Hour1);
        settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::Four);
        settle(&mut app, &ctx);
        app.activate_chart_slot(1);
        app.layout.set_sync_group(2, Some("Other".into()));
        app.layout.set_sync_group(3, Some("Other".into()));
        let size = egui::vec2(1440.0, 900.0);
        let texts = |app: &mut DemoApp| replay_ui_texts(app, &ctx);
        let click = |app: &mut DemoApp, label: &str| click_replay_ui(app, &ctx, label);
        let assert_scope = |app: &DemoApp, scope| {
            assert!(app.chart.replay_time().is_some());
            let expected = if scope == ReplayScope::AllCharts {
                vec![0, 1, 2, 3]
            } else {
                vec![app.layout_slot]
            };
            assert_eq!(app.replay_slots, expected);
            for extra in &app.extra_charts {
                assert_eq!(
                    extra.chart.replay_time(),
                    (scope == ReplayScope::AllCharts).then(|| app.chart.replay_time().unwrap())
                );
            }
            assert_eq!(app.replay.as_ref().unwrap().state.scope, scope);
            assert_eq!(app.replay_session.as_ref().unwrap().0.scope, scope);
        };
        app.toggle_replay();
        click(&mut app, "Replay start");
        click(&mut app, "This chart");
        ui_click(&ctx, size, egui::pos2(1400.0, 400.0), |ui| {
            replay_test_ui(&mut app, ui)
        });
        let start = app.chart.bars(SeriesId::MAIN)[10].time;
        app.handle_replay_bar_click(&ctx, start);
        assert_scope(&app, ReplayScope::ThisChart);

        for scope in [ReplayScope::AllCharts, ReplayScope::ThisChart] {
            click(&mut app, "Replay start");
            click(
                &mut app,
                if scope == ReplayScope::AllCharts {
                    "All charts"
                } else {
                    "This chart"
                },
            );
            assert_scope(&app, scope);
            // A new start and replacement source controllers keep the menu's choice.
            click(&mut app, "First available bar");
            assert_scope(&app, scope);
            app.set_replay_interval(app.state.timeframe);
            assert_scope(&app, scope);
            let cutoff = app.chart.replay_time();
            app.stop_replay();
            // After the session the source chart moves to one day, slot 2 to another symbol, and
            // slot 3 becomes active.
            let replayed = symbol_at(&app, 2);
            let other = if replayed == "STOCKB" {
                "STOCKC"
            } else {
                "STOCKB"
            };
            app.switch_timeframe(Timeframe::Day1);
            app.activate_chart_slot(2);
            app.switch_symbol(other);
            app.activate_chart_slot(3);
            app.toggle_replay();
            click(&mut app, "Replay start");
            // Choose the opposite scope before Resume to prove it adopts the saved one.
            click(
                &mut app,
                if scope == ReplayScope::AllCharts {
                    "This chart"
                } else {
                    "All charts"
                },
            );
            click(&mut app, "Resume saved session");
            assert_eq!(
                (app.layout_slot, app.state.timeframe),
                (1, Timeframe::Hour1)
            );
            // All charts puts slot 2 back on its replayed symbol; This chart leaves it.
            let expected = if scope == ReplayScope::AllCharts {
                replayed.as_str()
            } else {
                other
            };
            assert_eq!(symbol_at(&app, 2), expected);
            assert_scope(&app, scope);
            assert_eq!(app.chart.replay_time(), cutoff);
        }

        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::Single);
        click(&mut app, "Replay start");
        let shown = texts(&mut app);
        assert!(
            !shown
                .iter()
                .any(|(text, _)| matches!(text.as_str(), "CHARTS" | "This chart" | "All charts"))
        );
        ui_click(&ctx, size, egui::pos2(1400.0, 400.0), |ui| {
            replay_test_ui(&mut app, ui)
        });
    }

    #[test]
    fn replay_toolbar_menu_drives_the_layout() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        super::super::tests::settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::Four);
        super::super::tests::settle(&mut app, &ctx);
        app.connect_paper();
        app.trading.display.instant_orders = true;
        app.start_replay_at(10);
        let click = |app: &mut DemoApp, label: &str| click_replay_ui(app, &ctx, label);
        click(&mut app, "Menu");
        click(&mut app, "Replay toolbar");
        // Close the host menu before using the docked toolbar.
        super::super::tests::ui_click(
            &ctx,
            egui::vec2(1440.0, 900.0),
            egui::pos2(1400.0, 400.0),
            |ui| replay_test_ui(&mut app, ui),
        );
        let before = app.chart.replay_time().unwrap();
        let at = app.replay.as_ref().unwrap().state.curr_bar;
        click(&mut app, "Step forward");
        assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, at + 1);
        assert_eq!(
            app.chart.replay_time(),
            Some(before + chrono::TimeDelta::minutes(1))
        );
        assert!(
            app.extra_charts
                .iter()
                .all(|extra| extra.chart.replay_time() == app.chart.replay_time())
        );
        // Both controls show 1x; the toolbar's speed selector is above the floating bar.
        click(&mut app, "1x");
        click(&mut app, "50x");
        assert_eq!(app.replay.as_ref().unwrap().state.speed.multiplier(), 50.0);
        assert_eq!(
            replay_ui_texts(&mut app, &ctx)
                .iter()
                .filter(|(text, _)| text == "50x")
                .count(),
            2
        );
        // Backward toolbar actions use the same account safeguard as the replay bar.
        let symbol = app.state.symbol.clone();
        for _ in 0..2 {
            market_order(&mut app, &ctx, &symbol, OrderSide::Buy);
        }
        assert!(app.replay_paper.as_ref().unwrap().last_change().is_some());
        let cutoff = app.chart.replay_time();
        click(&mut app, "Step backward");
        assert_eq!(app.chart.replay_time(), cutoff);
        assert!(app.replay_prompt.is_open);
        click(&mut app, "Trade from here");
        assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, at);
        assert_eq!(app.chart.replay_time(), Some(before));
        click(&mut app, "Stop");
        assert!(app.replay.is_none());
        assert!(app.replay_slots.is_empty());
        assert!(app.chart.replay_time().is_none());
        assert!(
            app.extra_charts
                .iter()
                .all(|extra| extra.chart.replay_time().is_none())
        );
        assert!(
            !replay_ui_texts(&mut app, &ctx)
                .iter()
                .any(|(text, _)| text == "50x")
        );
    }

    /// Exit replay brings every replayed chart of the layout back to its newest bar with the
    /// zoom it had, as many bars across the plot, even when each was scrolled back during the
    /// session.
    #[test]
    fn exit_replay_shows_the_newest_bar_after_scrolling_back() {
        use super::super::tests::settle;
        fn chart(app: &mut DemoApp, index: usize) -> &mut egui_charts::widget::Chart {
            match index {
                0 => &mut app.chart,
                n => &mut app.extra_charts[n - 1].chart,
            }
        }
        // Whether the newest bar is in view, and the bars across the plot.
        fn view(chart: &egui_charts::widget::Chart) -> (bool, f32) {
            let newest = (chart.bars(SeriesId::MAIN).len() - 1) as f64;
            let range = chart.visible_logical_range().unwrap();
            let shown = f64::from(range.left) <= newest && newest <= f64::from(range.right);
            (shown, range.right - range.left)
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        app.switch_timeframe(Timeframe::Min1);
        settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::Four);
        settle(&mut app, &ctx);
        let count = app.chart.bars(SeriesId::MAIN).len();
        app.start_replay_at(count / 2);
        settle(&mut app, &ctx);
        let replayed: Vec<_> = (0..=app.extra_charts.len())
            .filter(|&index| chart(&mut app, index).replay_time().is_some())
            .collect();
        assert!(replayed.len() > 1, "{replayed:?}");
        for &index in &replayed {
            chart(&mut app, index).scroll_to_position(-30.0, false);
        }
        settle(&mut app, &ctx);
        let mut spans = Vec::new();
        for &index in &replayed {
            let (shown, span) = view(chart(&mut app, index));
            assert!(!shown, "chart {index}");
            spans.push(span);
        }
        click_replay_ui(&mut app, &ctx, "Exit replay");
        assert!(app.replay.is_none());
        settle(&mut app, &ctx);
        for (&index, before) in replayed.iter().zip(spans) {
            let (shown, span) = view(chart(&mut app, index));
            assert!(shown, "chart {index}");
            assert!(
                (span - before).abs() < 1e-3,
                "chart {index}: {before} {span}"
            );
        }
    }

    /// The bar offers daily and second updates where supported, with Automatic on every time
    /// chart. A replay on a weekly or monthly chart starts with daily updates, which grow the
    /// forming bar from completed daily bars only, and keeps a step picked by hand.
    #[test]
    fn replay_update_choices_and_weekly_daily_steps() {
        use super::super::tests::{settle, ui_click, ui_frame};
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        settle(&mut app, &ctx);
        let size = egui::vec2(1440.0, 900.0);
        let frame = |app: &mut DemoApp, events| {
            ui_frame(&ctx, size, events, |ui| app.show_replay_control(ui.ctx()))
        };
        let texts = |app: &mut DemoApp| {
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = frame(app, vec![]);
            }
            texts
        };
        let click = |app: &mut DemoApp, label: &str| {
            let point = texts(app)
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("missing replay control: {label}"))
                .1
                .center();
            ui_click(&ctx, size, point, |ui| app.show_replay_control(ui.ctx()));
        };
        let key = |pressed, key| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut offered = Vec::new();
        // The chart interval, then the update interval a new replay starts with.
        for (timeframe, start) in [
            (Timeframe::Min1, Timeframe::Min1),
            (Timeframe::Hour1, Timeframe::Hour1),
            (Timeframe::Day1, Timeframe::Day1),
            (Timeframe::Week1, Timeframe::Day1),
            (Timeframe::Month1, Timeframe::Day1),
        ] {
            app.stop_replay();
            app.switch_timeframe(timeframe);
            settle(&mut app, &ctx);
            app.start_replay_at(10);
            assert_eq!(app.replay_interval, start, "a new {timeframe} replay");
            click(&mut app, &format!("{start} updates"));
            let shown = texts(&mut app);
            let has = |label: &str| shown.iter().any(|(text, _)| text == label);
            offered.push((
                has("Automatic"),
                has("1D updates"),
                has("1s updates"),
                has(&format!("{timeframe} updates")),
            ));
            frame(
                &mut app,
                vec![key(true, egui::Key::Escape), key(false, egui::Key::Escape)],
            );
        }
        assert_eq!(
            offered,
            [
                (true, false, true, true),
                (true, false, true, true),
                (true, true, false, true),
                (true, true, false, true),
                (true, true, false, true)
            ]
        );

        let step = |app: &mut DemoApp| {
            // Return focus from the selector to the chart before its transport shortcut.
            if let Some(id) = ctx.memory(|memory| memory.focused()) {
                ctx.memory_mut(|memory| memory.surrender_focus(id));
            }
            frame(
                app,
                vec![
                    key(true, egui::Key::ArrowRight),
                    key(false, egui::Key::ArrowRight),
                ],
            );
        };
        // A new replay on the third bar shows it complete and steps by days: the first step
        // opens the next week or month, whose bar the second step then changes.
        let daily_start = |app: &mut DemoApp| {
            let third = app.chart.bars(SeriesId::MAIN)[2].clone();
            app.start_replay_at(2);
            assert_eq!(app.replay_interval, Timeframe::Day1);
            let days = replay_source(&app.live, Timeframe::Day1, &app.chart).0;
            assert_eq!(app.chart.bars(SeriesId::MAIN).len(), 3);
            assert_eq!(app.chart.bars(SeriesId::MAIN).last(), Some(&third));
            step(app);
            let first = app.replay.as_ref().unwrap().state.curr_bar;
            assert_eq!(app.chart.bars(SeriesId::MAIN).len(), 4);
            step(app);
            assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, first + 1);
            let bars = app.chart.bars(SeriesId::MAIN);
            assert_eq!(bars.len(), 4, "the second step changes the forming bar");
            let shown = bars.last().unwrap();
            let (a, b) = (&days[first], &days[first + 1]);
            assert_eq!(
                (shown.open, shown.high, shown.low, shown.close, shown.volume),
                (
                    a.open,
                    a.high.max(b.high),
                    a.low.min(b.low),
                    b.close,
                    a.volume + b.volume
                )
            );
        };
        app.stop_replay();
        app.switch_timeframe(Timeframe::Week1);
        settle(&mut app, &ctx);
        daily_start(&mut app);
        assert_eq!(
            app.replay_session.as_ref().unwrap().0.scope,
            ReplayScope::AllCharts
        );
        // A step picked by hand stays through a new start, a whole week a step.
        click(&mut app, "1D updates");
        click(&mut app, "1W updates");
        assert_eq!(app.replay_interval, Timeframe::Week1);
        app.start_replay_at(4);
        assert_eq!(app.replay_interval, Timeframe::Week1);
        step(&mut app);
        assert_eq!(app.chart.bars(SeriesId::MAIN).len(), 6);

        app.stop_replay();
        app.switch_timeframe(Timeframe::Month1);
        settle(&mut app, &ctx);
        daily_start(&mut app);

        // A stock's daily steps keep its trading hours, so a new replay shows its whole week.
        let symbol = app.state.symbol.clone();
        app.stop_replay();
        app.switch_symbol("STOCKA");
        app.switch_timeframe(Timeframe::Week1);
        settle(&mut app, &ctx);
        daily_start(&mut app);
        app.stop_replay();
        app.switch_symbol(&symbol);
        settle(&mut app, &ctx);

        app.stop_replay();
        app.switch_timeframe(Timeframe::Week1);
        settle(&mut app, &ctx);
        app.start_replay_at(2);
        click(&mut app, "1D updates");
        click(&mut app, "Automatic");
        assert!(app.replay_control.uses_automatic_update_interval());
        // Automatic follows both changes; a fixed hourly step would have stayed hourly.
        app.switch_timeframe(Timeframe::Hour1);
        settle(&mut app, &ctx);
        assert_eq!(app.replay_interval, Timeframe::Hour1);
        app.switch_timeframe(Timeframe::Day1);
        settle(&mut app, &ctx);
        assert_eq!(app.replay_interval, Timeframe::Day1);

        // Recent execution history supplies genuine one-second updates near the live edge.
        app.stop_replay();
        app.switch_timeframe(Timeframe::Min1);
        settle(&mut app, &ctx);
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 3);
        click(&mut app, "Automatic");
        click(&mut app, "1s updates");
        assert_eq!(app.replay_interval, Timeframe::Sec1);
        let before = app.chart.replay_time().unwrap();
        step(&mut app);
        assert_eq!(
            app.chart.replay_time(),
            Some(before + chrono::TimeDelta::seconds(1))
        );

        // Two weekly charts replayed together start with daily updates too.
        app.stop_replay();
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        settle(&mut app, &ctx);
        assert_eq!(app.replay_scope, ReplayScope::AllCharts);
        app.activate_chart_slot(1);
        app.switch_timeframe(Timeframe::Week1);
        app.activate_chart_slot(0);
        app.switch_timeframe(Timeframe::Week1);
        settle(&mut app, &ctx);
        daily_start(&mut app);
        let other = &app.extra_charts[0].chart;
        assert_eq!(other.replay_time(), app.chart.replay_time());
        assert_eq!(other.bars(SeriesId::MAIN).len(), 4);

        // Hand values: gcd(2,17)=1 minute, gcd(4,6)=2 minutes; calendar periods use a day.
        for (a, b, expected) in [
            ("2min", "17min", Timeframe::Min1),
            ("4min", "6min", "2min".parse().unwrap()),
            ("1W", "1M", Timeframe::Day1),
            ("25h", "1h", Timeframe::Hour1),
            ("25h", "25h", "25h".parse().unwrap()),
            ("14d", "21d", "7d".parse().unwrap()),
            ("30d", "30d", "30d".parse().unwrap()),
            ("100ms", "250ms", Timeframe::Ticks(NonZeroU64::MIN)),
        ] {
            assert_eq!(
                common_replay_interval(a.parse().unwrap(), b.parse().unwrap()),
                expected
            );
        }
    }

    /// Activating every participant keeps the shared cursor and transport, for candle and
    /// execution updates, and Exit gives each live feed back its pause state.
    #[test]
    fn activating_each_chart_keeps_an_all_charts_replay() {
        use super::super::tests::settle;
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        app.activate_chart_slot(1);
        app.switch_timeframe(Timeframe::Min5);
        app.activate_chart_slot(0);
        app.switch_timeframe(Timeframe::Min1);
        app.chart.set_order_book_visible(true);
        app.extra_charts[0].chart.set_order_book_visible(true);
        settle(&mut app, &ctx);
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::seconds(90));
        settle(&mut app, &ctx);
        assert_eq!(app.replay_scope, ReplayScope::AllCharts);
        for interval in [Timeframe::Min1, Timeframe::Ticks(NonZeroU64::MIN)] {
            let pauses = [app.live.paused(), app.extra_charts[0].live.paused()];
            app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 10);
            app.handle_replay_control(ReplayControlAction::SetUpdateInterval(interval));
            let driver = app.chart.replay_driver().cloned();
            assert_eq!(driver.is_some(), interval.is_trade_based());
            let cutoff = app.chart.replay_time().unwrap();
            let cursor = app.replay.as_ref().unwrap().state.curr_bar;
            settle(&mut app, &ctx);
            let book = app.chart.order_book(SeriesId::MAIN).cloned();
            if driver.is_some() {
                for chart in [&app.chart, &app.extra_charts[0].chart] {
                    assert!(chart.order_book(SeriesId::MAIN).is_some());
                }
                app.checkpoint_replay();
                assert_eq!(app.replay_session_cutoff, Some(cutoff));
                app.set_replay_scope(ReplayScope::ThisChart);
                assert!(app.extra_charts[0].chart.replay_driver().is_none());
                app.set_replay_scope(ReplayScope::AllCharts);
            }
            for slot in [1, 0, 1, 0] {
                app.layout.set_active(slot);
                ctx.run_ui(egui::RawInput::default(), |ui| demo(&mut app, ui))
                    .drop_without_applying_deltas();
                settle(&mut app, &ctx);
                assert_eq!(app.layout_slot, slot);
                assert!(!app.replay.as_ref().unwrap().state.is_playing());
                assert_eq!(app.replay_interval, interval);
                assert!(!app.replay_control.uses_automatic_update_interval());
                assert_eq!(app.replay_slots, [0, 1]);
                assert_eq!(app.replay_scope, ReplayScope::AllCharts);
                assert_eq!(
                    app.replay.as_ref().unwrap().state.scope,
                    ReplayScope::AllCharts
                );
                assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, cursor);
                for chart in [&app.chart, &app.extra_charts[0].chart] {
                    assert_eq!(chart.replay_time(), Some(cutoff));
                    if let Some(driver) = &driver {
                        assert!(
                            chart
                                .replay_driver()
                                .is_some_and(|shared| Arc::ptr_eq(shared, driver)),
                            "a rejoined chart must keep the shared market driver after activation"
                        );
                        assert_eq!(chart.order_book(SeriesId::MAIN), book.as_ref());
                        assert_eq!(driver.time() + chrono::TimeDelta::nanoseconds(1), cutoff);
                    }
                }
                if driver.is_some() {
                    app.checkpoint_replay();
                    assert_eq!(app.replay_session_cutoff, Some(cutoff));
                }
            }
            app.handle_replay_control(ReplayControlAction::Play);
            for slot in [1, 0] {
                app.layout.set_active(slot);
                ctx.run_ui(egui::RawInput::default(), |ui| demo(&mut app, ui))
                    .drop_without_applying_deltas();
                assert_eq!(app.layout_slot, slot);
                assert!(app.replay.as_ref().unwrap().state.is_playing());
                assert_eq!(app.replay_interval, interval);
                assert!(app.chart.replay_time().is_some());
                assert_eq!(
                    app.chart.replay_time(),
                    app.extra_charts[0].chart.replay_time()
                );
            }
            app.handle_replay_control(ReplayControlAction::Stop);
            assert!(app.replay.is_none());
            for chart in [&app.chart, &app.extra_charts[0].chart] {
                assert!(chart.replay_time().is_none());
                assert!(chart.replay_driver().is_none());
            }
            assert_eq!(
                [app.live.paused(), app.extra_charts[0].live.paused()],
                pauses
            );
        }
    }

    /// Activating a chart whose exchange is closed at the cursor of a paused All charts replay
    /// keeps that cursor, the other chart's revealed bars, the speed and the pause over later
    /// frames, a change of the chart interval and a saved session; the next step goes on from
    /// the cursor to the chart's first bar after it.
    #[test]
    fn activating_a_closed_session_chart_keeps_the_shared_cursor() {
        use super::super::tests::settle;
        let ctx = egui::Context::default();
        let frame = |app: &mut DemoApp| {
            ctx.run_ui(egui::RawInput::default(), |ui| demo(app, ui))
                .drop_without_applying_deltas();
            settle(app, &ctx);
        };
        let utc = |time: &str| time.parse::<DateTime<Utc>>().unwrap();
        let noon = utc("2026-11-12T12:00:00Z");
        // The second row's interval change replays STOCKA's own minute bars instead of 5 minutes.
        for (token, cursor, later) in [
            (Timeframe::Min1, "2026-11-12T12:01:00Z", Timeframe::Min15),
            (Timeframe::Min5, "2026-11-12T12:05:00Z", Timeframe::Min1),
        ] {
            let cursor = utc(cursor);
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                utc("2026-11-12T15:00:00Z"),
                true,
            );
            settle(&mut app, &ctx);
            app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
            app.layout.sync.sync_symbol = false;
            for (slot, symbol, interval) in [(1, "STOCKA", Timeframe::Min5), (0, "TOKENA", token)] {
                app.activate_chart_slot(slot);
                app.switch_symbol(symbol);
                app.switch_timeframe(interval);
                settle(&mut app, &ctx);
            }
            assert_eq!(app.replay_scope, ReplayScope::AllCharts);
            let start = app
                .chart
                .bars(SeriesId::MAIN)
                .partition_point(|bar| bar.time < noon);
            app.start_replay_at(start);
            app.handle_replay_control(ReplayControlAction::SetSpeed(3.0));
            frame(&mut app);
            let revealed = app.chart.bars(SeriesId::MAIN).to_vec();
            assert_eq!(revealed.last().map(|bar| bar.time), Some(noon));
            let check = |app: &DemoApp, step: &str| {
                let tokena = match app.layout_slot {
                    0 => &app.chart,
                    _ => &app.extra_charts[0].chart,
                };
                assert_eq!(tokena.symbol(), "TOKENA", "{token} {step}");
                for chart in [&app.chart, &app.extra_charts[0].chart] {
                    assert_eq!(chart.replay_time(), Some(cursor), "{token} {step}");
                }
                assert_eq!(tokena.bars(SeriesId::MAIN), revealed, "{token} {step}");
                let replay = app.replay.as_ref().unwrap();
                assert!(!replay.state.is_playing(), "{token} {step}");
                assert_eq!(replay.state.speed.multiplier(), 3.0, "{token} {step}");
            };
            for slot in [1, 0, 1] {
                app.layout.set_active(slot);
                frame(&mut app);
                frame(&mut app);
                assert_eq!(app.layout_slot, slot);
                check(&app, &format!("activating slot {slot}"));
            }
            assert_eq!(app.chart.symbol(), "STOCKA");
            app.switch_timeframe(later);
            frame(&mut app);
            check(&app, &format!("STOCKA at {later}"));
            app.stop_replay();
            app.apply_replay_start(ReplayStartAction::Resume);
            frame(&mut app);
            check(&app, "resumed");
            // STOCKA's session opens at 14:30 UTC, and replay steps by its minute bars.
            app.handle_replay_control(ReplayControlAction::NextBar);
            frame(&mut app);
            for chart in [&app.chart, &app.extra_charts[0].chart] {
                assert_eq!(
                    chart.replay_time(),
                    Some(utc("2026-11-12T14:31:00Z")),
                    "{token}"
                );
            }
        }
    }

    /// An all charts trade replay of two symbols at different intervals keeps both on the shared
    /// recording when the scope goes to This chart and back at an unchanged cursor: the other
    /// symbol shows the same candles and order book, and later steps match a replay that never
    /// changed scope.
    #[test]
    fn expanding_the_scope_rejoins_other_recorded_symbols() {
        use super::super::tests::settle;
        let ctx = egui::Context::default();
        let start = "2026-11-12T15:00:00Z".parse().unwrap();
        let frame = |app: &mut DemoApp| {
            ctx.run_ui(egui::RawInput::default(), |ui| demo(app, ui))
                .drop_without_applying_deltas();
            settle(app, &ctx);
        };
        let shown = |app: &DemoApp| {
            let other = &app.extra_charts[0].chart;
            (
                [app.chart.replay_time(), other.replay_time()],
                app.chart.bars(SeriesId::MAIN).to_vec(),
                other.bars(SeriesId::MAIN).to_vec(),
                other.order_book(SeriesId::MAIN).cloned(),
            )
        };
        let mut runs = Vec::new();
        for round_trip in [false, true] {
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            settle(&mut app, &ctx);
            app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
            app.layout.sync.sync_symbol = false;
            for (slot, symbol, interval) in [
                (1, "TOKENB", Timeframe::Min5),
                (0, "TOKENA", Timeframe::Min1),
            ] {
                app.activate_chart_slot(slot);
                app.switch_symbol(symbol);
                app.switch_timeframe(interval);
                app.chart.set_order_book_visible(true);
                settle(&mut app, &ctx);
            }
            // Each feed records executions while its chart is active.
            for slot in [1, 0] {
                app.activate_chart_slot(slot);
                app.advance_sample_to(start + chrono::TimeDelta::seconds(90));
                settle(&mut app, &ctx);
            }
            assert_eq!(app.replay_scope, ReplayScope::AllCharts);
            app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 10);
            app.handle_replay_control(ReplayControlAction::SetUpdateInterval(Timeframe::Ticks(
                NonZeroU64::MIN,
            )));
            let total = app.replay.as_ref().unwrap().state.total_bars;
            app.replay
                .as_mut()
                .unwrap()
                .handle_action(ReplayAction::JumpToBar(total - 4));
            app.push_replay_window_to_chart();
            frame(&mut app);
            let driver = app.chart.replay_driver().cloned().unwrap();
            let recorded: Vec<_> = (app.replay_recording.as_ref().unwrap().instruments.iter())
                .map(|instrument| instrument.symbol.clone())
                .collect();
            assert_eq!(recorded, ["TOKENA", "TOKENB"]);
            let mut steps = vec![shown(&app)];
            // The cursor is in the 15:00 five-minute bar, the first that TOKENB recorded.
            let other_times: Vec<_> = steps[0].2.iter().map(|bar| bar.time).collect();
            assert_eq!(other_times, [start]);
            assert!(steps[0].3.is_some(), "TOKENB shows its recorded book");
            if round_trip {
                app.handle_replay_control(ReplayControlAction::SetScope(ReplayScope::ThisChart));
                frame(&mut app);
                assert!(app.extra_charts[0].chart.replay_driver().is_none());
                app.handle_replay_control(ReplayControlAction::SetScope(ReplayScope::AllCharts));
                frame(&mut app);
                assert_eq!(app.extra_charts[0].chart.symbol(), "TOKENB");
                assert_eq!(
                    shown(&app),
                    steps[0],
                    "TOKENB rejoins at the unchanged cursor"
                );
            }
            for _ in 0..3 {
                app.handle_replay_control(ReplayControlAction::NextBar);
                frame(&mut app);
                for chart in [&app.chart, &app.extra_charts[0].chart] {
                    assert!(
                        chart
                            .replay_driver()
                            .is_some_and(|shared| Arc::ptr_eq(shared, &driver))
                    );
                }
                steps.push(shown(&app));
            }
            app.handle_replay_control(ReplayControlAction::Play);
            frame(&mut app);
            assert!(app.replay.as_ref().unwrap().state.is_playing());
            assert_eq!(
                app.chart.replay_time(),
                app.extra_charts[0].chart.replay_time()
            );
            runs.push(steps);
        }
        assert_eq!(runs[0], runs[1]);
    }

    /// Resume validates execution sessions against their recording before starting anything:
    /// the recording saved with the session, or for an older save the feed's capture, keeping
    /// the saved execution and its next step or reporting the missing recording.
    #[test]
    fn resuming_a_trade_replay_needs_its_recording() {
        use super::super::tests::{AppStorage, settle};
        let ctx = egui::Context::default();
        let start = "2026-11-12T15:00:00Z".parse().unwrap();
        let until = start + chrono::TimeDelta::seconds(90);
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            start,
            true,
        );
        settle(&mut app, &ctx);
        app.advance_sample_to(until);
        settle(&mut app, &ctx);
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
        let interval = Timeframe::Ticks(NonZeroU64::MIN);
        app.set_replay_interval(interval);
        settle(&mut app, &ctx);
        assert!(app.chart.replay_driver().is_some());
        app.handle_replay_control(ReplayControlAction::PreviousBar);
        app.handle_replay_control(ReplayControlAction::PreviousBar);
        let saved = app.chart.replay_time();
        app.handle_replay_control(ReplayControlAction::NextBar);
        settle(&mut app, &ctx);
        let next = (
            app.chart.replay_time(),
            app.chart.bars(SeriesId::MAIN).to_vec(),
        );
        app.handle_replay_control(ReplayControlAction::PreviousBar);
        assert_eq!(app.chart.replay_time(), saved);
        app.stop_replay();
        let session = app.replay_session.clone();
        let mut storage = AppStorage::default();
        eframe::App::save(&mut *app, &mut storage);
        // (recording saved, capture regenerated): a reload an hour later plays the saved
        // recording; an older save needs the feed's capture, and refuses without it.
        for (saved_recording, recorded) in [(true, false), (false, true), (false, false)] {
            if !saved_recording {
                // Older trade sessions carry neither the recording nor the execution time.
                eframe::Storage::remove_string(&mut storage, "replay_session_recording");
                eframe::set_value(
                    &mut storage,
                    "replay_session_cutoff",
                    &None::<DateTime<Utc>>,
                );
            }
            let later = until + chrono::TimeDelta::hours(1);
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&storage);
            let mut restored = DemoApp::new_at(&cc, if recorded { start } else { later }, true);
            settle(&mut restored, &ctx);
            if recorded {
                restored.advance_sample_to(until);
                settle(&mut restored, &ctx);
            }
            assert_eq!(restored.replay_session, session);
            restored.apply_replay_start(ReplayStartAction::Resume);
            if saved_recording || recorded {
                assert!(restored.chart.replay_driver().is_some());
                assert_eq!(restored.replay_interval, interval);
                assert_eq!(restored.chart.replay_time(), saved);
                let state = &restored.replay.as_ref().unwrap().state;
                let saved_session = &session.as_ref().unwrap().0;
                assert!(!state.is_playing());
                assert_eq!(state.speed.multiplier(), saved_session.speed);
                assert_eq!(state.scope, saved_session.scope);
                restored.handle_replay_control(ReplayControlAction::NextBar);
                settle(&mut restored, &ctx);
                assert_eq!(
                    (
                        restored.chart.replay_time(),
                        restored.chart.bars(SeriesId::MAIN).to_vec()
                    ),
                    next
                );
            } else {
                assert!(restored.replay.is_none());
                assert!(restored.chart.replay_time().is_none());
                assert!(restored.chart.replay_driver().is_none());
                assert_eq!(restored.replay_session, session);
                assert!(frames(&mut restored, &ctx).iter().any(|text| {
                    text == "Saved replay needs its market recording, which is no longer available"
                }));
            }
        }
    }

    /// An imported recording becomes the saved replay session, in place of an older one: after a
    /// reload Resume opens it again at the saved execution, speed and update interval, with the
    /// same bars and next step. Without its recording, which the web leaves out when it is too
    /// large, Resume keeps the session and asks for the file; opening that file resumes it the
    /// same way.
    #[test]
    fn resuming_reopens_an_imported_recording() {
        use super::super::tests::{AppStorage, settle};
        let ctx = egui::Context::default();
        let start = "2026-11-12T15:00:00Z".parse().unwrap();
        let until = start + chrono::TimeDelta::seconds(90);
        let at = |app: &DemoApp| {
            (
                app.chart.replay_time(),
                app.replay.as_ref().map(|replay| replay.state.curr_bar),
                app.chart.bars(SeriesId::MAIN).to_vec(),
            )
        };
        // (an ordinary replay saved before the import, a file above the browser saving budget)
        for (previous, large) in [(false, false), (true, false), (true, true)] {
            let kept = !large || !cfg!(target_arch = "wasm32");
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            settle(&mut app, &ctx);
            app.switch_timeframe(Timeframe::Min1);
            settle(&mut app, &ctx);
            app.advance_sample_to(until);
            settle(&mut app, &ctx);
            let mut events = Vec::new();
            app.live.read_recording(&mut events);
            if large {
                // Ten thousand executions encode to more than the web saving budget.
                let symbol = app.state.symbol.clone();
                let book = egui_charts::model::OrderBook {
                    ts: start,
                    symbol: symbol.clone(),
                    bids: vec![],
                    asks: vec![],
                };
                events = vec![ReplayEvent::new(
                    &symbol,
                    start,
                    0,
                    MarketEvent::DepthSnapshot { sequence: 0, book },
                )];
                for i in 0..10_000 {
                    let time = start + chrono::TimeDelta::milliseconds(i);
                    let id = i as u64 + 1;
                    let tick = Tick::new(time, 100.0, 1.0, Some(OrderSide::Buy)).with_id(id);
                    events.push(ReplayEvent::new(
                        &symbol,
                        time,
                        id,
                        MarketEvent::Trade(tick),
                    ));
                }
            }
            let bytes = recording_bytes(&app.live.instrument(), &events).unwrap();
            if previous {
                app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() / 2);
                app.stop_replay();
                assert_eq!(
                    app.replay_session.as_ref().map(|(_, interval)| *interval),
                    Some(Timeframe::Min1)
                );
            }
            let (tx, rx) = std::sync::mpsc::channel();
            app.recording_files.selected = Some(rx);
            tx.send(Ok(Some(bytes.clone()))).unwrap();
            for _ in 0..16 {
                settle(&mut app, &ctx);
                if app.recording_files.opened {
                    break;
                }
            }
            assert!(app.recording_files.opened);
            app.set_replay_scope(ReplayScope::AllCharts);
            app.handle_replay_control(ReplayControlAction::GoToEnd);
            app.handle_replay_control(ReplayControlAction::PreviousBar);
            app.handle_replay_control(ReplayControlAction::SetSpeed(3.0));
            settle(&mut app, &ctx);
            let saved = at(&app);
            assert_replayed_tape(&mut app, &ctx, "import");
            if large {
                assert_eq!(
                    saved.0,
                    Some(
                        start
                            + chrono::TimeDelta::milliseconds(9998)
                            + chrono::TimeDelta::nanoseconds(1)
                    )
                );
                assert_eq!(saved.1, Some(9998));
                assert_eq!(saved.2.last().unwrap().volume, 9999.0);
            }
            app.handle_replay_control(ReplayControlAction::NextBar);
            settle(&mut app, &ctx);
            let next = at(&app);
            app.handle_replay_control(ReplayControlAction::PreviousBar);
            settle(&mut app, &ctx);
            assert_eq!(at(&app), saved);
            let mut storage = AppStorage::default();
            eframe::App::save(&mut *app, &mut storage);
            // The production browser save omits the large file; desktop retains it.
            assert_eq!(
                eframe::Storage::get_string(&storage, "replay_session_recording").is_some(),
                kept
            );
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&storage);
            let mut restored = DemoApp::new_at(&cc, until + chrono::TimeDelta::hours(1), true);
            settle(&mut restored, &ctx);
            let paused = restored.live.paused();
            restored.apply_replay_start(ReplayStartAction::Resume);
            settle(&mut restored, &ctx);
            if !kept {
                assert!(restored.replay.is_none() && !restored.recording_files.opened);
                assert!(restored.chart.replay_driver().is_none());
                assert_eq!(restored.live.paused(), paused);
                assert_eq!(restored.replay_session, app.replay_session);
                assert!(frames(&mut restored, &ctx).iter().any(|text| {
                    text == "Saved replay needs its recording file: open it again from Market recording > Open local recording"
                }));
                // A file selected before connecting visitor data can arrive afterwards.
                use super::super::owndata::profile::{History, Interval, Profile};
                let own = Profile {
                    name: "Visitor".into(),
                    symbols: vec!["VISITOR".into(), app.state.symbol.clone()],
                    intervals: vec![Interval {
                        chart: Timeframe::Min5,
                        service: "5m".into(),
                    }],
                    history: Some(History {
                        url: "http://127.0.0.1:9/bars".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                let (tx, rx) = std::sync::mpsc::channel();
                restored.recording_files.selected = Some(rx);
                restored.connect_own_data(own, super::super::owndata::Secrets::new());
                let shown = (restored.state.symbol.clone(), restored.state.timeframe);
                assert_eq!(shown, ("VISITOR".into(), Timeframe::Min5));
                let pending = restored.replay_session.clone();
                let cutoff = restored.replay_session_cutoff;
                let automatic = restored.replay_session_automatic;
                let paused = (
                    restored.live.paused(),
                    restored.own_data.as_ref().unwrap().paused,
                );
                tx.send(Ok(Some(bytes.clone()))).unwrap();
                for _ in 0..64 {
                    restored.poll_recording(&ctx);
                }
                assert_eq!(
                    (restored.state.symbol.clone(), restored.state.timeframe),
                    shown,
                    "a refused replay file must preserve the displayed source"
                );
                assert!(restored.replay.is_none());
                assert!(!restored.recording_files.opened);
                assert!(restored.chart.replay_driver().is_none());
                assert!(restored.replay_session_recording.is_none());
                assert!(restored.replay_session_imported);
                assert_eq!(restored.replay_session, pending);
                assert_eq!(restored.replay_session_cutoff, cutoff);
                assert_eq!(restored.replay_session_automatic, automatic);
                assert_eq!(
                    (
                        restored.live.paused(),
                        restored.own_data.as_ref().unwrap().paused,
                    ),
                    paused
                );
                restored.leave_own_data();
                // Opening the identical file it asks for resumes the saved session.
                let (tx, rx) = std::sync::mpsc::channel();
                restored.recording_files.selected = Some(rx);
                tx.send(Ok(Some(bytes))).unwrap();
                for _ in 0..64 {
                    settle(&mut restored, &ctx);
                    if restored.recording_files.opened {
                        break;
                    }
                }
                // The chart shows the resumed bars on the frame after the file opened.
                settle(&mut restored, &ctx);
            }
            assert!(restored.recording_files.opened, "previous {previous}");
            assert!(restored.chart.replay_driver().is_some());
            assert_eq!(restored.replay_interval, Timeframe::Ticks(NonZeroU64::MIN));
            let state = &restored.replay.as_ref().unwrap().state;
            assert!(!state.is_playing());
            assert_eq!(state.speed.multiplier(), 3.0);
            assert_eq!(state.scope, ReplayScope::AllCharts);
            assert_eq!(at(&restored), saved);
            assert_eq!(restored.replay_scope, app.replay_scope);
            assert_eq!(restored.state.symbol, app.state.symbol);
            assert_eq!(restored.state.timeframe, app.state.timeframe);
            assert_eq!(restored.replay_session, app.replay_session);
            assert_eq!(restored.replay_session_cutoff, app.replay_session_cutoff);
            assert_eq!(
                restored.replay_control.uses_automatic_update_interval(),
                app.replay_control.uses_automatic_update_interval()
            );
            restored.handle_replay_control(ReplayControlAction::NextBar);
            settle(&mut restored, &ctx);
            assert_eq!(at(&restored), next);
            assert_replayed_tape(&mut restored, &ctx, "resume and step");
            restored.handle_replay_control(ReplayControlAction::PreviousBar);
            settle(&mut restored, &ctx);
            assert_replayed_tape(&mut restored, &ctx, "seek back");
        }
    }

    #[test]
    fn saved_recording_outside_the_playback_range_refuses_safely() {
        use super::super::tests::{AppStorage, settle};
        let ctx = egui::Context::default();
        let start = "2026-11-12T15:00:00Z".parse().unwrap();
        let until = start + chrono::TimeDelta::seconds(90);
        for merged in [true, false] {
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            settle(&mut app, &ctx);
            if merged {
                app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
                app.layout.sync.sync_symbol = false;
                app.activate_chart_slot(1);
                app.switch_symbol("STOCKA");
                settle(&mut app, &ctx);
                app.advance_sample_to(until);
                settle(&mut app, &ctx);
                app.activate_chart_slot(0);
            }
            app.advance_sample_to(until);
            settle(&mut app, &ctx);
            app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
            app.set_replay_interval(Timeframe::Ticks(NonZeroU64::MIN));
            settle(&mut app, &ctx);
            app.stop_replay();
            let session = app.replay_session.clone();
            let cutoff = app.replay_session_cutoff;
            let recording = app.replay_session_recording.as_ref().unwrap();
            let mut events = recording.events.clone();
            let mut last = events
                .iter()
                .find(|event| {
                    event.symbol == app.state.symbol && matches!(event.event, MarketEvent::Quote(_))
                })
                .unwrap()
                .clone();
            last.time = DateTime::<Utc>::MAX_UTC;
            last.sequence = 0;
            if let MarketEvent::Quote(quote) = &mut last.event {
                quote.ts = last.time;
            }
            // Captures are grouped by symbol, so the latest time need not be the last event.
            let at = events
                .iter()
                .rposition(|event| event.symbol == last.symbol)
                .unwrap()
                + 1;
            events.insert(at, last);
            assert_eq!(at + 1 < events.len(), merged);
            app.replay_session_recording = Some(Arc::new(ReplayRecording {
                events,
                instruments: recording.instruments.clone(),
                saved: std::sync::OnceLock::new(),
            }));
            let mut storage = AppStorage::default();
            eframe::App::save(&mut *app, &mut storage);
            let saved: SavedRecording =
                eframe::get_value(&storage, "replay_session_recording").unwrap();
            assert!(saved.events.len() / 2 < SAVED_RECORDING_BYTES);
            assert!(saved.events.len() / 2 < MAX_RECORDING_BYTES);
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&storage);
            let mut restored = DemoApp::new_at(&cc, start + chrono::TimeDelta::hours(1), true);
            settle(&mut restored, &ctx);
            let paused = restored.live.paused();
            let extra_paused: Vec<_> = restored
                .extra_charts
                .iter()
                .map(|extra| extra.live.paused())
                .collect();
            restored.apply_replay_start(ReplayStartAction::Resume);
            assert!(restored.replay.is_none());
            assert!(!restored.state.replay_active);
            assert!(restored.chart.replay_time().is_none());
            assert!(restored.chart.replay_driver().is_none());
            assert!(restored.replay_session_recording.is_none());
            assert_eq!(restored.replay_session, session);
            assert_eq!(restored.replay_session_cutoff, cutoff);
            assert_eq!(restored.state.timeframe, app.state.timeframe);
            assert_eq!(restored.live.paused(), paused);
            for (extra, paused) in restored.extra_charts.iter().zip(extra_paused) {
                assert_eq!(extra.live.paused(), paused);
                assert!(extra.chart.replay_driver().is_none());
                assert!(extra.chart.replay_time().is_none());
            }
            assert!(frames(&mut restored, &ctx).iter().any(|text| {
                text == "Saved replay needs its market recording, which is no longer available"
            }));
        }
    }

    /// Resume keeps the saved update policy: Automatic follows later chart interval changes,
    /// a fixed interval stays, and an older save stays fixed.
    #[test]
    fn resuming_keeps_the_update_interval_policy() {
        use super::super::tests::{AppStorage, settle};
        let ctx = egui::Context::default();
        let now = "2026-11-12T15:00:00Z".parse().unwrap();
        // (Automatic chosen, policy saved, update interval once the chart turns daily)
        for (automatic, saved, daily) in [
            (true, true, Timeframe::Day1),
            (false, true, Timeframe::Hour1),
            (true, false, Timeframe::Hour1),
        ] {
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                now,
                true,
            );
            settle(&mut app, &ctx);
            app.switch_timeframe(Timeframe::Hour1);
            settle(&mut app, &ctx);
            app.start_replay_at(10);
            if automatic {
                app.set_automatic_replay_interval();
            }
            assert_eq!(
                app.replay_control.uses_automatic_update_interval(),
                automatic
            );
            let mut storage = AppStorage::default();
            eframe::App::save(&mut *app, &mut storage);
            if !saved {
                eframe::Storage::remove_string(&mut storage, "replay_session_automatic");
            }
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&storage);
            let mut restored = DemoApp::new_at(&cc, now, true);
            settle(&mut restored, &ctx);
            restored.apply_replay_start(ReplayStartAction::Resume);
            assert_eq!(restored.chart.replay_time(), app.chart.replay_time());
            assert_eq!(
                (
                    restored.replay_interval,
                    restored.replay_control.uses_automatic_update_interval()
                ),
                (Timeframe::Hour1, automatic && saved)
            );
            restored.switch_timeframe(Timeframe::Day1);
            settle(&mut restored, &ctx);
            assert_eq!(
                restored.replay_interval, daily,
                "automatic {automatic}, saved {saved}"
            );
        }
    }

    #[test]
    fn resuming_after_symbol_activation_keeps_execution_positions() {
        use super::super::tests::{AppStorage, settle};

        let ctx = egui::Context::default();
        let start = "2026-11-12T15:00:00Z".parse().unwrap();
        let until = start + chrono::TimeDelta::seconds(90);
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            start,
            true,
        );
        let record = |app: &mut DemoApp| {
            settle(app, &ctx);
            app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
            app.layout.sync.sync_symbol = false;
            app.activate_chart_slot(1);
            app.switch_symbol("STOCKA");
            app.switch_timeframe(Timeframe::Min5);
            settle(app, &ctx);
            app.advance_sample_to(until);
            settle(app, &ctx);
            app.activate_chart_slot(0);
            app.switch_symbol("SAMPLE");
            app.switch_timeframe(Timeframe::Min1);
            settle(app, &ctx);
            app.advance_sample_to(until);
            settle(app, &ctx);
        };
        record(&mut app);
        assert_eq!(app.replay_scope, ReplayScope::AllCharts);
        let interval = Timeframe::Ticks(NonZeroU64::MIN);
        let extra = &app.extra_charts[0];
        assert_eq!(extra.chart.symbol(), "STOCKA");
        let other_bars = {
            let mut events = Vec::new();
            extra.live.read_recording(&mut events);
            let ticks: Vec<_> = events
                .iter()
                .filter_map(|event| match &event.event {
                    MarketEvent::Trade(tick) => Some(tick.clone()),
                    _ => None,
                })
                .collect();
            egui_charts::data::aggregate_trades_with_tick_size(
                &ticks,
                source_clock(&extra.chart, interval),
                extra.live.instrument().tick_size,
            )
            .unwrap()
        };
        assert!(other_bars.len() > 10);
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
        app.set_replay_interval(interval);
        let source = app.replay.as_ref().unwrap().visible_bars();
        let index = source
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, bar)| {
                (bar.time > other_bars[0].time
                    && bar.time < other_bars.last().unwrap().time
                    && other_bars
                        .binary_search_by_key(&bar.time, |bar| bar.time)
                        .is_err())
                .then_some(index)
            })
            .expect("the symbols have distinct executions within their shared recording window");
        app.replay
            .as_mut()
            .unwrap()
            .handle_action(ReplayAction::JumpToBar(index));
        app.push_replay_window_to_chart();
        let cutoff = app.chart.replay_time().unwrap();
        app.layout.set_active(1);
        ctx.run_ui(egui::RawInput::default(), |ui| demo(&mut app, ui))
            .drop_without_applying_deltas();
        settle(&mut app, &ctx);
        assert_eq!(app.chart.symbol(), "STOCKA");
        assert_eq!(app.chart.replay_time(), Some(cutoff));
        assert!(app.chart.replay_driver().is_some());
        let prefix = (
            app.chart.bars(SeriesId::MAIN).to_vec(),
            app.extra_charts[0].chart.bars(SeriesId::MAIN).to_vec(),
        );
        app.stop_replay();
        let mut storage = AppStorage::default();
        eframe::App::save(&mut *app, &mut storage);
        for reload in [false, true] {
            if reload {
                let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
                cc.storage = Some(&storage);
                app = DemoApp::new_at(&cc, start, true);
                record(&mut app);
            }
            app.apply_replay_start(ReplayStartAction::Resume);
            settle(&mut app, &ctx);
            assert_eq!(app.chart.symbol(), "STOCKA");
            assert!(app.chart.replay_driver().is_some());
            assert_eq!(app.chart.replay_time(), Some(cutoff), "reload: {reload}");
            assert_eq!(
                (
                    app.chart.bars(SeriesId::MAIN).to_vec(),
                    app.extra_charts[0].chart.bars(SeriesId::MAIN).to_vec(),
                ),
                prefix,
                "reload: {reload}"
            );
            app.handle_replay_control(ReplayControlAction::NextBar);
            let next = other_bars.partition_point(|bar| bar.time < cutoff);
            assert_eq!(
                app.chart.replay_time(),
                Some(other_bars[next].time + chrono::TimeDelta::nanoseconds(1))
            );
        }
    }

    /// With All charts the update list offers only steps that every replayed chart can use, and
    /// a new replay, a change of scope and a change of the chart interval keep such a step. One
    /// step with each offered interval moves a 5-minute chart by at most one of its bars.
    #[test]
    fn all_charts_offer_only_steps_every_replayed_chart_can_use() {
        use super::super::tests::settle;
        let trade = Timeframe::Ticks(NonZeroU64::MIN);
        let five = Timeframe::Min5;
        let minutes = |text: &str| -> Timeframe { text.parse().unwrap() };
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        settle(&mut app, &ctx);
        assert_eq!(app.replay_scope, ReplayScope::AllCharts);
        // The active chart in slot 0 shows `active` and the chart in slot 1 `other`.
        let charts = |app: &mut DemoApp, active, other| {
            app.stop_replay();
            app.activate_chart_slot(1);
            app.switch_timeframe(other);
            app.activate_chart_slot(0);
            app.switch_timeframe(active);
            settle(app, &ctx);
        };
        // Hand values: the greatest common divisor of the intervals, one minute for 2 and 17.
        for (active, other, expected) in [
            (
                Timeframe::Day1,
                five,
                vec![five, Timeframe::Min1, Timeframe::Sec1, trade],
            ),
            (
                five,
                Timeframe::Day1,
                vec![five, Timeframe::Min1, Timeframe::Sec1, trade],
            ),
            (
                minutes("2min"),
                minutes("17min"),
                vec![Timeframe::Min1, Timeframe::Sec1, trade],
            ),
            (
                minutes("17min"),
                minutes("2min"),
                vec![Timeframe::Min1, Timeframe::Sec1, trade],
            ),
        ] {
            charts(&mut app, active, other);
            app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 2);
            assert_eq!(
                app.replay_update_intervals(),
                expected,
                "{active} beside {other}"
            );
            assert_eq!(app.replay_interval, expected[0], "{active} beside {other}");
        }

        // A daily chart beside a 5-minute one, alone, then with it again, then at 7 minutes.
        charts(&mut app, Timeframe::Day1, five);
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 2);
        let steps = |app: &DemoApp| (app.replay_interval, app.replay_update_intervals());
        app.handle_replay_control(ReplayControlAction::SetScope(ReplayScope::ThisChart));
        let alone = steps(&app);
        app.stop_replay();
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 2);
        let restarted = steps(&app);
        app.handle_replay_control(ReplayControlAction::SetScope(ReplayScope::AllCharts));
        let together = steps(&app);
        app.switch_timeframe(minutes("7min"));
        assert_eq!(
            [alone, restarted, together, steps(&app)],
            [
                (five, vec![Timeframe::Day1, five, Timeframe::Min1, trade]),
                (
                    Timeframe::Day1,
                    vec![Timeframe::Day1, Timeframe::Min1, trade]
                ),
                (five, vec![five, Timeframe::Min1, Timeframe::Sec1, trade]),
                (
                    Timeframe::Min1,
                    vec![Timeframe::Min1, Timeframe::Sec1, trade]
                ),
            ]
        );

        // Near the live edge, where the feed holds one-second bars and recorded trades. The daily
        // chart reloads before the sample advances, as a reload starts a new recording.
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T12:05:14Z".parse().unwrap(),
            true,
        );
        settle(&mut app, &ctx);
        app.switch_timeframe(Timeframe::Day1);
        settle(&mut app, &ctx);
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::seconds(900));
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        app.activate_chart_slot(1);
        app.switch_timeframe(five);
        app.activate_chart_slot(0);
        settle(&mut app, &ctx);
        app.start_replay_at(app.chart.bars(SeriesId::MAIN).len() - 1);
        assert_eq!(app.replay_interval, five);
        // The cutoff at 12:05, the close of the 12:00 bar.
        let clock = source_clock(&app.chart, five);
        let time = "2026-10-27T12:05:00Z".parse().unwrap();
        assert!(app.replay.as_mut().unwrap().seek_cutoff(time, &clock));
        app.push_replay_window_to_chart();
        let offered = app.replay_update_intervals();
        assert_eq!(offered, [five, Timeframe::Min1, Timeframe::Sec1, trade]);
        let shown = |app: &DemoApp| app.extra_charts[0].chart.replay_time().unwrap();
        for step in offered {
            app.handle_replay_control(ReplayControlAction::SetUpdateInterval(step));
            assert_eq!(app.replay_interval, step);
            let before = shown(&app);
            app.handle_replay_control(ReplayControlAction::NextBar);
            let after = shown(&app);
            assert!(
                before < after && after - before <= chrono::TimeDelta::minutes(5),
                "{step} updates moved the 5-minute chart from {before} to {after}"
            );
        }
    }

    /// A chart interval whose history starts after the replay cursor moves the replay to its
    /// first bar and says so, instead of leaving an empty chart.
    #[test]
    fn interval_change_before_its_history_moves_the_replay_to_the_first_bar() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-12T15:00:00Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.switch_timeframe(Timeframe::Day1);
        app.start_replay_at(10);
        app.switch_timeframe(Timeframe::Min1);
        assert_eq!(
            app.toasts.toasts().last().unwrap().message,
            "No 1min history at the replay cursor: replay moved to the first 1min bar"
        );
        let first = app.bars[0].time;
        let shown: Vec<_> = (app.chart.bars(SeriesId::MAIN).iter())
            .map(|bar| bar.time)
            .collect();
        assert_eq!(shown, [first]);
        assert_eq!(app.replay_interval, Timeframe::Min1);
        assert!(app.replay.is_some() && app.state.replay_active);
    }

    /// A click on a bar while a trade-by-trade replay runs restarts it with that bar complete,
    /// as a click does with candle updates.
    #[test]
    fn trade_replay_click_restarts_at_the_clicked_bar() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T12:05:14Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::seconds(300));
        // Hand the chart the advanced minutes, which the feed would deliver on later frames.
        let bars = app.live.snapshot(
            app.state.timeframe,
            app.chart.bar_clock(),
            app.chart.extended_hours(),
        );
        app.chart.set_data(SeriesId::MAIN, bars);
        app.start_replay();
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        let trade = Timeframe::Ticks(NonZeroU64::MIN);
        app.handle_replay_control(ReplayControlAction::SetUpdateInterval(trade));
        let shown = shown_after_frames(&mut app, &ctx);
        let traded: Vec<_> = shown.iter().filter(|bar| bar.volume > 0.0).collect();
        assert!(traded.len() >= 3, "{} bars shown", shown.len());
        let clicked = traded[traded.len() / 2].time;
        app.handle_replay_control(ReplayControlAction::Start(ReplayStartAction::SelectBar));
        app.handle_replay_bar_click(&ctx, clicked);
        assert_eq!(app.replay_interval, trade);
        let cutoff = app.chart.replay_time().unwrap();
        assert!(
            clicked < cutoff && cutoff <= clicked + chrono::TimeDelta::minutes(1),
            "clicked the bar at {clicked}, the replay cutoff is {cutoff}"
        );
    }

    #[test]
    fn recording_transport_keeps_equal_time_execution_positions() {
        use super::super::tests::settle;
        use egui_charts::model::{OrderBook, Tick};

        let ctx = egui::Context::default();
        let time = "2026-11-12T15:00:00Z".parse().unwrap();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            time,
            true,
        );
        settle(&mut app, &ctx);
        let ticks: Vec<_> = (1..=3)
            .map(|i| Tick::new(time, 100.0 + i as f64, i as f64, Some(OrderSide::Buy)).with_id(i))
            .collect();
        let bars = egui_charts::data::aggregate_trades(
            &ticks,
            BarClock::new(Timeframe::Ticks(NonZeroU64::MIN)),
        )
        .unwrap();
        let mut events = vec![ReplayEvent::new(
            &app.state.symbol,
            time,
            0,
            MarketEvent::DepthSnapshot {
                sequence: 0,
                book: OrderBook {
                    ts: time,
                    symbol: app.state.symbol.clone(),
                    bids: Vec::new(),
                    asks: Vec::new(),
                },
            },
        )];
        events.extend(ticks.into_iter().enumerate().map(|(i, tick)| {
            ReplayEvent::new(
                &app.state.symbol,
                time,
                i as u64 + 1,
                MarketEvent::Trade(tick),
            )
        }));
        let instrument = app.live.instrument();
        let recording = Arc::new(ReplayRecording {
            events: events.clone(),
            instruments: vec![instrument.clone()],
            saved: std::sync::OnceLock::new(),
        });
        let driver = Arc::new(ReplayDriver::new(events, vec![instrument.clone()]).unwrap());
        app.open_recording(LoadedRecording {
            driver: driver.clone(),
            instrument,
            bars,
            recording,
        })
        .unwrap();
        settle(&mut app, &ctx);
        app.handle_replay_control(ReplayControlAction::NextBar);
        settle(&mut app, &ctx);
        let position = |app: &DemoApp| {
            (
                app.chart.replay_time().unwrap(),
                app.chart.bars(SeriesId::MAIN).last().unwrap().volume,
            )
        };
        let after = chrono::TimeDelta::nanoseconds(1);
        assert_eq!(position(&app), (time + after * 2, 3.0));
        let mut positions = Vec::new();
        app.handle_replay_control(ReplayControlAction::GoToStart);
        settle(&mut app, &ctx);
        positions.push(position(&app));
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        settle(&mut app, &ctx);
        positions.push(position(&app));
        app.start_replay_at(2);
        settle(&mut app, &ctx);
        positions.push(position(&app));
        assert_eq!(
            positions,
            [
                (time + after, 1.0),
                (time + after * 3, 6.0),
                (time + after * 3, 6.0)
            ]
        );
        assert_eq!(driver.time_range(), Some((time, time)));
        driver.seek(time);
        settle(&mut app, &ctx);
        assert_eq!(app.chart.bars(SeriesId::MAIN).last().unwrap().volume, 6.0);
    }

    /// Starts chosen on the replay bar while an imported recording replays stay in that recording
    /// and place its clock at the chosen execution or bar, until Exit replay.
    #[test]
    fn recording_replay_starts_stay_in_the_recording() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-10-27T12:05:14Z".parse().unwrap(),
            true,
        );
        super::super::tests::settle(&mut app, &ctx);
        app.advance_sample_to(app.live.now() + chrono::TimeDelta::seconds(180));
        let mut events = Vec::new();
        app.live.read_recording(&mut events);
        let bytes = recording_bytes(&app.live.instrument(), &events).unwrap();
        let mut import = RecordingImport::new(bytes).unwrap();
        while !import.read_batch().unwrap() {}
        let loaded = import.finish().unwrap();
        let executions: Vec<_> = loaded.bars.iter().map(|bar| bar.time).collect();
        let (first, middle, last) = (
            executions[0],
            executions[executions.len() / 2],
            *executions.last().unwrap(),
        );
        app.open_recording(loaded).unwrap();
        let start = |app: &mut DemoApp, action| {
            app.handle_replay_control(ReplayControlAction::GoToEnd);
            app.handle_replay_control(ReplayControlAction::Start(action));
            assert!(app.recording_files.opened, "{action:?}");
            app.chart.replay_driver().unwrap().time()
        };
        assert_eq!(start(&mut app, ReplayStartAction::First), first);
        assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, 0);
        assert_eq!(start(&mut app, ReplayStartAction::Date(middle)), middle);
        assert!((first..=last).contains(&start(&mut app, ReplayStartAction::Random)));
        app.handle_replay_control(ReplayControlAction::GoToEnd);
        let shown = shown_after_frames(&mut app, &ctx);
        assert!(shown.len() >= 3, "{} bars shown", shown.len());
        let clicked = shown[shown.len() / 2].time;
        start(&mut app, ReplayStartAction::SelectBar);
        app.handle_replay_bar_click(&ctx, clicked);
        assert!(!app.replay_selecting && app.recording_files.opened);
        let cutoff = app.chart.replay_time().unwrap();
        assert!(
            clicked < cutoff && cutoff <= clicked + chrono::TimeDelta::minutes(1),
            "clicked the bar at {clicked}, the replay cutoff is {cutoff}"
        );
        assert_eq!(
            shown_after_frames(&mut app, &ctx).last().unwrap().time,
            clicked
        );
        // Exit replay closes the recording and leaves the live history in the demo's bars.
        app.stop_replay();
        assert!(!app.recording_files.opened && app.chart.replay_driver().is_none());
        assert_eq!(app.bars, app.chart.bars(SeriesId::MAIN));
    }

    /// An imported recording under All charts replays on both charts of its symbol at their own
    /// intervals, through steps, rewinds and activation; This chart leaves the other one live.
    #[test]
    fn imported_recording_keeps_the_all_charts_scope() {
        use super::super::tests::{settle, ui_click};
        use egui_charts::model::{OrderBook, Tick};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let time: DateTime<Utc> = "2026-11-12T15:00:00Z".parse().unwrap();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            time,
            true,
        );
        settle(&mut app, &ctx);
        app.ensure_chart_slots(egui_charts::widget::ChartLayoutMode::TwoHorizontal);
        app.activate_chart_slot(1);
        app.switch_timeframe(Timeframe::Min5);
        app.activate_chart_slot(0);
        app.switch_timeframe(Timeframe::Min1);
        settle(&mut app, &ctx);
        assert_eq!(app.replay_scope, ReplayScope::AllCharts);
        // Executions at minutes 0, 1, 4 and 6 of 101 + i at size 1 + i.
        let times: Vec<_> = [0, 1, 4, 6]
            .map(|minute| time + chrono::TimeDelta::minutes(minute))
            .to_vec();
        let ticks: Vec<_> = (0..4)
            .map(|i| {
                Tick::new(
                    times[i],
                    101.0 + i as f64,
                    1.0 + i as f64,
                    Some(OrderSide::Buy),
                )
                .with_id(i as u64 + 1)
            })
            .collect();
        let bars = egui_charts::data::aggregate_trades(
            &ticks,
            BarClock::new(Timeframe::Ticks(NonZeroU64::MIN)),
        )
        .unwrap();
        let mut events = vec![ReplayEvent::new(
            &app.state.symbol,
            time,
            0,
            MarketEvent::DepthSnapshot {
                sequence: 0,
                book: OrderBook {
                    ts: time,
                    symbol: app.state.symbol.clone(),
                    bids: Vec::new(),
                    asks: Vec::new(),
                },
            },
        )];
        events.extend(ticks.into_iter().enumerate().map(|(i, tick)| {
            ReplayEvent::new(
                &app.state.symbol,
                tick.ts,
                i as u64 + 1,
                MarketEvent::Trade(tick),
            )
        }));
        let instrument = app.live.instrument();
        let recording = Arc::new(ReplayRecording {
            events: events.clone(),
            instruments: vec![instrument.clone()],
            saved: std::sync::OnceLock::new(),
        });
        let driver = Arc::new(ReplayDriver::new(events, vec![instrument.clone()]).unwrap());
        app.open_recording(LoadedRecording {
            driver: driver.clone(),
            instrument,
            bars,
            recording,
        })
        .unwrap();
        // Hand values per execution: last bar (minute, volume, close) at one and five minutes.
        let expected = [
            ((0, 1.0, 101.0), (0, 1.0, 101.0)),
            ((1, 2.0, 102.0), (0, 3.0, 102.0)),
            ((4, 3.0, 103.0), (0, 6.0, 103.0)),
            ((6, 4.0, 104.0), (5, 4.0, 104.0)),
        ];
        let check = |app: &mut DemoApp, at: usize, scope: ReplayScope| {
            settle(app, &ctx);
            let slots = if scope == ReplayScope::AllCharts {
                vec![0, 1]
            } else {
                vec![app.layout_slot]
            };
            assert_eq!(app.replay_slots, slots);
            assert!(app.recording_files.opened);
            assert_eq!(app.replay.as_ref().unwrap().state.curr_bar, at);
            assert_eq!(app.replay.as_ref().unwrap().state.scope, scope);
            assert_eq!(driver.time(), times[at]);
            for (active, chart) in [(true, &*app.chart), (false, &*app.extra_charts[0].chart)] {
                let interval = chart.timeframe();
                if !active && scope == ReplayScope::ThisChart {
                    assert_eq!(chart.replay_time(), None, "{interval:?}");
                    assert!(chart.replay_driver().is_none());
                    continue;
                }
                assert_eq!(
                    chart.replay_time(),
                    Some(times[at] + chrono::TimeDelta::nanoseconds(1)),
                    "{interval:?}"
                );
                assert!(Arc::ptr_eq(chart.replay_driver().unwrap(), &driver));
                let (minute, volume, close) = if interval == Some(Timeframe::Min1) {
                    expected[at].0
                } else {
                    expected[at].1
                };
                let last = chart.bars(SeriesId::MAIN).last().unwrap();
                assert_eq!(
                    (last.time, last.volume, last.close),
                    (time + chrono::TimeDelta::minutes(minute), volume, close),
                    "{interval:?}"
                );
            }
        };
        check(&mut app, 0, ReplayScope::AllCharts);
        for (action, at) in [
            (ReplayControlAction::NextBar, 1),
            (ReplayControlAction::NextBar, 2),
            (ReplayControlAction::GoToEnd, 3),
            (ReplayControlAction::GoToStart, 0),
            (ReplayControlAction::NextBar, 1),
        ] {
            app.handle_replay_control(action);
            check(&mut app, at, ReplayScope::AllCharts);
        }
        // The five-minute chart takes over at the cursor with the recording's four executions.
        app.activate_chart_slot(1);
        assert_eq!(
            (app.layout_slot, app.state.timeframe, app.bars.len()),
            (1, Timeframe::Min5, 4)
        );
        check(&mut app, 1, ReplayScope::AllCharts);
        app.handle_replay_control(ReplayControlAction::NextBar);
        check(&mut app, 2, ReplayScope::AllCharts);
        let size = egui::vec2(1440.0, 900.0);
        for (scope, label) in [
            (ReplayScope::ThisChart, "This chart"),
            (ReplayScope::AllCharts, "All charts"),
        ] {
            click_replay_ui(&mut app, &ctx, "Replay start");
            click_replay_ui(&mut app, &ctx, label);
            ui_click(&ctx, size, egui::pos2(1400.0, 400.0), |ui| {
                replay_test_ui(&mut app, ui)
            });
            check(&mut app, 2, scope);
            app.handle_replay_control(ReplayControlAction::NextBar);
            check(&mut app, 3, scope);
            app.handle_replay_control(ReplayControlAction::PreviousBar);
            check(&mut app, 2, scope);
        }
        app.handle_replay_control(ReplayControlAction::Stop);
        assert!(!app.recording_files.opened);
        for chart in [&app.chart, &app.extra_charts[0].chart] {
            assert!(chart.replay_time().is_none() && chart.replay_driver().is_none());
        }
    }

    /// Every execution the replay driver counts is a cursor position, order fills included: one
    /// step visits a fill, a step back restores the execution before it, and a recording whose
    /// executions are all fills exports and imports. A trade id recorded twice is one position,
    /// and its volume counts once.
    #[test]
    fn recorded_order_fills_are_replay_positions() {
        use super::super::tests::settle;
        use egui_charts::data::RestingOrder;

        let ctx = egui::Context::default();
        let start: DateTime<Utc> = "2026-11-12T15:00:00Z".parse().unwrap();
        let s = |n: i64| start + chrono::TimeDelta::seconds(n);
        let ns = chrono::TimeDelta::nanoseconds(1);
        let tick = |time, price, size| Tick::new(time, price, size, Some(OrderSide::Buy));
        let trade = |time, price, size| (time, MarketEvent::Trade(tick(time, price, size)));
        let traded = |id, time, price, size| {
            (
                time,
                MarketEvent::Trade(tick(time, price, size).with_id(id)),
            )
        };
        let fill = |sequence, id, time, price, size| {
            let trade = Some(tick(time, price, size));
            let event = OrderEvent::Execute { id, size, trade };
            (time, MarketEvent::Order { sequence, event })
        };
        let orders = vec![
            RestingOrder::new(1, OrderSide::Sell, 101.0, 1.0),
            RestingOrder::new(2, OrderSide::Sell, 102.0, 2.0),
        ];
        // The executions after an order snapshot, and the cursor time, chart volume and close
        // at each of them.
        let rows = [
            (
                "repeated id",
                vec![
                    traded(1, s(1), 101.0, 1.0),
                    traded(1, s(1), 101.0, 1.0),
                    traded(2, s(1), 103.0, 2.0),
                ],
                vec![(s(1) + ns, 1.0, 101.0), (s(1) + ns * 2, 3.0, 103.0)],
            ),
            (
                "mixed",
                vec![
                    trade(s(1), 101.0, 1.0),
                    fill(1, 2, s(2), 102.0, 2.0),
                    trade(s(3), 103.0, 4.0),
                ],
                vec![
                    (s(1) + ns, 1.0, 101.0),
                    (s(2) + ns, 3.0, 102.0),
                    (s(3) + ns, 7.0, 103.0),
                ],
            ),
            (
                "equal time",
                vec![
                    trade(s(1), 101.0, 1.0),
                    fill(1, 2, s(1), 102.0, 2.0),
                    trade(s(1), 103.0, 4.0),
                ],
                vec![
                    (s(1) + ns, 1.0, 101.0),
                    (s(1) + ns * 2, 3.0, 102.0),
                    (s(1) + ns * 3, 7.0, 103.0),
                ],
            ),
            (
                "fills only",
                vec![fill(1, 1, s(1), 101.0, 1.0), fill(2, 2, s(2), 102.0, 2.0)],
                vec![(s(1) + ns, 1.0, 101.0), (s(2) + ns, 3.0, 102.0)],
            ),
        ];
        for (name, events, expected) in rows {
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                start,
                true,
            );
            settle(&mut app, &ctx);
            let symbol = app.state.symbol.clone();
            let mut capture = Capture::new();
            let snapshot = MarketEvent::OrderSnapshot {
                sequence: 0,
                orders: orders.clone(),
            };
            capture.push(&symbol, start, snapshot);
            for (time, event) in events {
                capture.push(&symbol, time, event);
            }
            let mut recorded = Vec::new();
            capture.read_into(&mut recorded);
            let bytes = recording_bytes(&app.live.instrument(), &recorded)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut import = RecordingImport::new(bytes).unwrap();
            while !import.read_batch().unwrap() {}
            let loaded = import.finish().unwrap_or_else(|e| panic!("{name}: {e}"));
            app.open_recording(loaded).unwrap();
            settle(&mut app, &ctx);
            let position = |app: &DemoApp| {
                let bar = app.chart.bars(SeriesId::MAIN).last().unwrap();
                (
                    app.chart.replay_time().unwrap(),
                    bar.volume,
                    bar.close,
                    app.chart.replay_driver().unwrap().is_finished(),
                )
            };
            app.handle_replay_control(ReplayControlAction::GoToEnd);
            settle(&mut app, &ctx);
            let mut positions = vec![position(&app)];
            app.handle_replay_control(ReplayControlAction::GoToStart);
            settle(&mut app, &ctx);
            positions.push(position(&app));
            let steps = expected.len() - 1;
            for action in std::iter::repeat_n(ReplayControlAction::NextBar, steps)
                .chain(std::iter::repeat_n(ReplayControlAction::PreviousBar, steps))
            {
                app.handle_replay_control(action);
                settle(&mut app, &ctx);
                positions.push(position(&app));
            }
            let &(time, volume, close) = expected.last().unwrap();
            let mut want = vec![(time, volume, close, true)];
            want.extend(
                expected
                    .iter()
                    .enumerate()
                    .map(|(at, &(time, volume, close))| (time, volume, close, at == steps)),
            );
            want.extend(
                expected
                    .iter()
                    .rev()
                    .skip(1)
                    .map(|&(time, volume, close)| (time, volume, close, false)),
            );
            assert_eq!(positions, want, "{name}");
        }
    }
}
