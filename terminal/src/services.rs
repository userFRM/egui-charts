//! The host's services and outputs, and their wiring into the chart slots.

use super::Terminal;
use egui_charts::services::{
    Alerts, Broker, Chats, Marks, Notifications, PaperAccount, Quotes, Signals, Storage,
    SymbolSearch,
};
use egui_charts::ui::export::ExportFormat;
use egui_charts::ui::trading::BrokerTile;
use std::path::PathBuf;
use std::sync::Arc;

/// A finished export, for the host to save. The library writes no files.
#[derive(Clone, Debug)]
pub struct ExportFile {
    /// Suggested file name, with its extension.
    pub name: String,
    /// The destination entered in the export dialog, if any.
    pub path: Option<PathBuf>,
    /// What to write.
    pub contents: ExportContents,
    /// Whether the host should open the saved image in a viewer or browser tab.
    pub open: bool,
}

/// The contents of an [`ExportFile`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ExportContents {
    /// An encoded PNG image.
    Png(Vec<u8>),
    /// Text, such as CSV.
    Text(String),
}

type Save = Box<dyn FnMut(ExportFile) -> Result<(), String>>;
type Play = Box<dyn FnMut(&str, f32)>;
type FuturesData = Box<dyn FnMut(&str, bool, bool) -> bool>;

/// What a tile of the broker picker connects: the host's broker, or a paper account, whose
/// settings the terminal opens itself.
pub(super) enum Offered {
    Broker(Arc<dyn Broker>),
    Paper(Arc<PaperAccount>),
}

impl Offered {
    pub(super) fn broker(&self) -> Arc<dyn Broker> {
        match self {
            Self::Broker(broker) => broker.clone(),
            Self::Paper(paper) => paper.clone(),
        }
    }

    pub(super) fn paper(&self) -> Option<&Arc<PaperAccount>> {
        match self {
            Self::Broker(_) => None,
            Self::Paper(paper) => Some(paper),
        }
    }
}

/// What the host supplied. Each service is handed to the components that consume it.
#[derive(Default)]
pub(super) struct Services {
    pub(super) symbol_search: Option<Arc<dyn SymbolSearch>>,
    pub(super) storage: Option<Arc<dyn Storage>>,
    pub(super) alerts: Option<Arc<dyn Alerts>>,
    /// Never reordered or removed: the connected entry is an index into it.
    pub(super) brokers: Vec<(BrokerTile, Offered)>,
    pub(super) signals: Vec<Arc<dyn Signals>>,
    pub(super) marks: Option<Arc<dyn Marks>>,
    pub(super) quotes: Option<Arc<dyn Quotes>>,
    pub(super) notifications: Option<Arc<dyn Notifications>>,
    pub(super) chats: Option<Arc<dyn Chats>>,
    pub(super) export_formats: &'static [ExportFormat],
    pub(super) save: Option<Save>,
    pub(super) sounds: Vec<String>,
    pub(super) play: Option<Play>,
    pub(super) futures_data: Option<FuturesData>,
    /// Per chart slot, the symbol and futures data choices last handed to `futures_data`.
    pub(super) futures_told: Vec<Option<(String, bool, bool)>>,
}

impl Terminal {
    /// Connects chart slot `index` to the services the chart consumes and to the theme.
    pub(super) fn wire_slot(&mut self, index: usize) {
        let ctx = self.ctx();
        // The slot may hold another chart now, which the host is told about afresh.
        if let Some(told) = self.services.futures_told.get_mut(index) {
            *told = None;
        }
        let services = &self.services;
        let chart = &mut self.charts[index];
        chart.config_mut().skip_background = true;
        if let Some(storage) = &services.storage {
            chart.set_storage(storage.clone());
        }
        chart.set_mark_source(services.marks.clone());
        chart.set_signal_sources(services.signals.clone());
        chart.set_theme(&ctx, &self.theme);
    }
}
