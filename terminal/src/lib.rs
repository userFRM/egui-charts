//! The assembled terminal: toolbars, side panels, bottom dock, dialogs, menus and one or more
//! charts on the host's feed and services.
//!
//! [`Terminal`] performs every action its controls emit unless the host intercepts it, and
//! returns what it does not perform. The host supplies data and services through the traits of
//! [`egui_charts::data`] and [`egui_charts::services`], and the outputs only it can perform (files, sounds)
//! as callbacks. One terminal per viewport: its dialogs use fixed egui ids.
//!
//! ```no_run
//! # use std::sync::Arc;
//! # use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply};
//! use egui_charts_terminal::Terminal;
//! # struct MyFeed;
//! # impl Datafeed for MyFeed {
//! #     fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
//! #         reply.send(Ok(HistoryPage::default()));
//! #     }
//! # }
//!
//! let mut terminal = Terminal::new(Arc::new(MyFeed)).with_symbol("AAPL");
//! # egui::__run_test_ui(|ui| {
//! for action in terminal.show(ui) {
//!     // Intercepted actions, host entries and actions the terminal has no default for.
//!     let _ = action;
//! }
//! # });
//! ```

mod action;
mod alerts;
mod commands;
mod compare;
mod core;
mod drawings;
mod layout;
mod layouts;
mod panels;
mod replay;
mod services;
mod strategy;
mod studies;
#[cfg(test)]
mod test_support;
mod time;
mod trading;

pub use action::Action;
pub use panels::MarketPanels;
pub use services::{ExportContents, ExportFile};

use egui_charts::data::Datafeed;
use egui_charts::model::Timeframe;
use egui_charts::services::{
    Alerts, Broker, Chats, Marks, Notification, Notifications, PaperAccount, Quotes, SettingsStore,
    Signals, Storage, SymbolSearch,
};
use egui_charts::theme::Theme;
use egui_charts::ui::Control;
use egui_charts::ui::context_menu::ChartMenus;
use egui_charts::ui::export::ExportFormat;
use egui_charts::ui::top_toolbar::{TopToolbar, TopToolbarConfig};
use egui_charts::ui::trading::BrokerTile;
use egui_charts::ui_kit::notifications::Toasts;
use egui_charts::widget::{ChartEvent, ChartLayout};
use egui_charts::{Chart, ChartBuilder};
use std::collections::HashSet;
use std::sync::Arc;

type Intercept = Box<dyn FnMut(&Action) -> bool>;

/// The assembled terminal: toolbars, side panels, bottom dock, dialogs, menus and one or more
/// charts on the host's feed and services. It performs every action its controls emit unless the
/// host intercepts it.
///
/// Every new chart slot starts on the terminal's [`Datafeed`]. A host can use
/// [`Chart::set_feed`] through [`Self::chart_mut`] or [`Self::show_with`] to bind individual slots
/// independently, without changing the terminal's services or default feed. Reapply bindings
/// after a layout is restored; feeds are not serialized. Each service is handed to the
/// components that consume it; a control whose service or output is absent is hidden. The
/// controls of features the terminal does not perform yet stay hidden and the services passed
/// for them are kept unused.
pub struct Terminal {
    charts: Vec<Chart>,
    layout: ChartLayout,
    active: usize,
    feed: Arc<dyn Datafeed>,
    services: services::Services,
    intercept: Option<Intercept>,
    /// Actions run before the first frame, which wait for the `egui::Context`.
    pending: Vec<Action>,
    /// Actions the controls emitted this frame, performed once they are drawn.
    emitted: Vec<Action>,
    /// Actions for the host: intercepted ones and those no part of the terminal performs.
    returned: Vec<Action>,
    ctx: Option<egui::Context>,
    theme: Theme,
    /// The user's explicit theme, dark or light; `None` follows the system appearance.
    theme_choice: Option<bool>,
    toasts: Toasts,
    top_toolbar: TopToolbar,
    menus: ChartMenus,
    /// Controls the host hid with [`Terminal::hide`].
    hidden: HashSet<Control>,
    settings: Option<SettingsStore>,
    /// Entries for the notifications panel, taken by the panel when it is shown.
    notices: Vec<Notification>,
    /// What each chart slot reported this frame, by slot.
    chart_events: Vec<(usize, ChartEvent)>,
    /// The side panel on show.
    panel: Option<core::SidePanel>,
    /// Whether a replay is running, so a symbol change stops it.
    replay_active: bool,
    drawings: drawings::State,
    studies: studies::State,
    #[allow(dead_code, reason = "the group keeps its state here")]
    time: time::State,
    #[allow(dead_code, reason = "the group keeps its state here")]
    replay: replay::State,
    alerts: alerts::State,
    panels: panels::State,
    trading: trading::State,
    layouts: layouts::State,
    #[allow(dead_code, reason = "the group keeps its state here")]
    compare: compare::State,
    commands: commands::State,
}

impl Terminal {
    /// Controls whose feature the terminal does not perform yet. They stay hidden.
    const DEFERRED: [Control; 21] = [
        Control::Alerts,
        Control::Trading,
        Control::Replay,
        Control::Layouts,
        Control::Templates,
        Control::Compare,
        Control::TimeZone,
        Control::Session,
        Control::DividendAdjustment,
        Control::ObjectTree,
        Control::QuickSearch,
        Control::Snapshot,
        Control::ExportData,
        Control::Indicators,
        Control::Settings,
        Control::SymbolSearch,
        Control::Interval,
        Control::Help,
        Control::CopyPrice,
        Control::ResetView,
        Control::Publish,
    ];

    /// A terminal whose charts load from `feed`, on the daily interval.
    pub fn new(feed: Arc<dyn Datafeed>) -> Self {
        let mut chart = ChartBuilder::new()
            .with_feed(feed.clone())
            .with_timeframe(Timeframe::Day1)
            .build();
        chart.config_mut().skip_background = true;
        let mut terminal = Self {
            charts: vec![chart],
            layout: ChartLayout::default(),
            active: 0,
            feed,
            services: services::Services::default(),
            intercept: None,
            pending: Vec::new(),
            emitted: Vec::new(),
            returned: Vec::new(),
            ctx: None,
            theme: Theme::light(),
            theme_choice: None,
            toasts: Toasts::new(),
            top_toolbar: TopToolbar::new()
                .with_config(TopToolbarConfig::default().with_height(38.0)),
            menus: ChartMenus::default(),
            hidden: HashSet::new(),
            settings: None,
            notices: Vec::new(),
            chart_events: Vec::new(),
            panel: None,
            replay_active: false,
            drawings: Default::default(),
            studies: Default::default(),
            time: Default::default(),
            replay: Default::default(),
            alerts: Default::default(),
            panels: Default::default(),
            trading: Default::default(),
            layouts: Default::default(),
            compare: Default::default(),
            commands: Default::default(),
        };
        for control in Self::DEFERRED {
            terminal.set_control_visible(control, false);
        }
        terminal
    }

    /// Sets the symbol shown at start. Settings read from [`Storage`] take precedence.
    pub fn with_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.chart_mut().set_symbol(symbol);
        self
    }

    /// Sets the interval shown at start, which defaults to one day. Settings read from
    /// [`Storage`] take precedence.
    pub fn with_timeframe(mut self, timeframe: Timeframe) -> Self {
        self.chart_mut().set_timeframe(timeframe);
        self
    }

    /// Searches symbols through `service`.
    pub fn with_symbol_search(mut self, service: Arc<dyn SymbolSearch>) -> Self {
        self.services.symbol_search = Some(service);
        self
    }

    /// Keeps drawings, settings, layouts, templates and applied scripts in `service`. Before the
    /// application closes, wait until [`flush_storage`](Self::flush_storage) returns `true`, or
    /// edits still being written are lost.
    pub fn with_storage(mut self, service: Arc<dyn Storage>) -> Self {
        self.settings = Some(SettingsStore::new(service.clone()));
        self.services.storage = Some(service);
        self
    }

    /// Writes changed drawings and settings now and retries their failed writes. Receives replies
    /// already sent by storage, including for applied scripts. Returns `true` once storage has
    /// acknowledged the drawings of every chart, settings and applied scripts, or immediately
    /// without [`with_storage`](Self::with_storage). Apply a script again to retry a failed write.
    ///
    /// Dropping the terminal does this once without waiting, so a write queued behind an
    /// unanswered one is lost. To keep every edit, a host waits for `true` before it lets the
    /// application close: when the window is asked to close
    /// ([`egui::ViewportInfo::close_requested`]), it cancels with
    /// [`egui::ViewportCommand::CancelClose`] and keeps showing the terminal, calling this every
    /// frame. Bound the wait: a storage that keeps failing, drawings or settings that could not be
    /// read and a storage conflict the user has not settled keep it `false`.
    pub fn flush_storage(&mut self) -> bool {
        let mut flushed = true;
        if self.settings.is_some() {
            let current = self.user_settings();
            if let Some(settings) = &mut self.settings {
                flushed &= settings.flush(&current);
            }
        }
        for chart in &mut self.charts {
            flushed &= chart.flush_stored_drawings();
        }
        if let Some(ctx) = self.ctx.clone() {
            flushed &= self.poll_script_storage(&ctx);
        }
        flushed
    }

    /// Keeps and evaluates alerts through `service`.
    pub fn with_alerts(mut self, service: Arc<dyn Alerts>) -> Self {
        self.services.alerts = Some(service);
        self
    }

    /// Offers `service` in the broker picker as `tile`. Call once per broker.
    pub fn with_broker(mut self, tile: BrokerTile, service: Arc<dyn Broker>) -> Self {
        self.services
            .brokers
            .push((tile, services::Offered::Broker(service)));
        self
    }

    /// Offers the paper account `paper` in the broker picker as `tile`, like
    /// [`with_broker`](Self::with_broker). While it is connected, Account settings in the account
    /// panel open its leverage and commissions, and Reset account starts it again. A reset to
    /// another currency or initial capital connects a new account from
    /// [`PaperAccount::restart_with`] and offers that one in its place. The new account keeps
    /// the settings, symbol rules, symbol types, expiries, continuous contracts, prices, quotes
    /// and replay clock of the account it replaces, which is left as it was and is no longer
    /// connected. Nothing is returned to the host for such a reset, so feed prices to the account
    /// [`paper_account`](Self::paper_account) returns rather than to `paper`.
    pub fn with_paper_account(mut self, tile: BrokerTile, paper: Arc<PaperAccount>) -> Self {
        self.services
            .brokers
            .push((tile, services::Offered::Paper(paper)));
        self
    }

    /// Draws the signals of `service` on every chart. Call once per source: each keeps its own
    /// stream, so one source's `Clear` leaves the others' signals.
    pub fn with_signals(mut self, service: Arc<dyn Signals>) -> Self {
        self.services.signals.push(service);
        self
    }

    /// Draws the marks of `service` on every chart.
    pub fn with_marks(mut self, service: Arc<dyn Marks>) -> Self {
        self.services.marks = Some(service);
        self
    }

    /// Fills the watchlist with the quotes of `service`.
    pub fn with_quotes(mut self, service: Arc<dyn Quotes>) -> Self {
        self.services.quotes = Some(service);
        self
    }

    /// Fills the notifications panel from `service`.
    pub fn with_notifications(mut self, service: Arc<dyn Notifications>) -> Self {
        self.services.notifications = Some(service);
        self
    }

    /// Fills the chats panel from `service`.
    pub fn with_chats(mut self, service: Arc<dyn Chats>) -> Self {
        self.services.chats = Some(service);
        self
    }

    /// Offers `formats` in the export dialog, beside copying to the clipboard, and hands each
    /// finished export to `save`. Without it, chart images and data go to the clipboard and
    /// alert-log exports are returned to the host as unhandled actions. The host returns an
    /// error message if saving or opening fails, and opens the saved image when
    /// [`ExportFile::open`] is true. Errors are shown as toasts and in the open export dialog;
    /// the action remains handled.
    pub fn with_file_export(
        mut self,
        formats: &'static [ExportFormat],
        save: impl FnMut(ExportFile) -> Result<(), String> + 'static,
    ) -> Self {
        self.services.export_formats = formats;
        self.services.save = Some(Box::new(save));
        self
    }

    /// Offers the sounds `names` and plays one by calling `play` with its name and a volume from
    /// zero to one.
    pub fn with_sounds(
        mut self,
        names: Vec<String>,
        play: impl FnMut(&str, f32) + 'static,
    ) -> Self {
        self.services.sounds = names;
        self.services.play = Some(Box::new(play));
        self
    }

    /// Offers back adjustment of continuous futures and settlement as close on the Symbol tab of
    /// the chart settings, for a chart whose instrument is a
    /// [`SymbolType::Futures`](egui_charts::model::SymbolType::Futures) contract, and tells the
    /// host's feed about them.
    ///
    /// The terminal calls `set` with a futures chart's symbol, whether to back-adjust and
    /// whether to use the settlement as the close once the chart's instrument resolves, and then
    /// whenever the symbol or either choice differs from what `set` was last told for that chart,
    /// for example after the choices are applied, undone or redone, or after switching to another
    /// futures symbol. Only the slots within the arrangement's chart count are told; tabs count
    /// every slot. A slot forgets what `set` was told for it when it takes another chart (a
    /// layout is opened, a layout tab is shown or the grid adds a slot), when it falls beyond the
    /// arrangement's chart count and while its chart is not a resolved futures contract, so `set`
    /// is called again, possibly with unchanged values, once the slot is counted and its chart
    /// resolved.
    ///
    /// Within one frame the active chart is told last. For charts already resolved, as when a
    /// layout tab is shown again, charts sharing a symbol with the active chart therefore leave
    /// the feed on its choices. After a layout is opened each new chart is told in the frame its
    /// instrument resolves, so the feed ends on the choices of the chart that resolves last.
    /// `set` passes the choices to the host's feed and returns whether that changed the feed's
    /// history: `true` reloads every chart showing that symbol, `false` leaves the charts'
    /// history as it is.
    ///
    /// History requests carry no futures data choices, so charts showing the same symbol share
    /// the feed's choices, which are the ones last handed to `set` for that symbol. A chart
    /// starts with back adjustment off and settlement as close on; a feed that starts on those
    /// can return `false` for a chart that keeps them.
    pub fn with_futures_data(
        mut self,
        set: impl FnMut(&str, bool, bool) -> bool + 'static,
    ) -> Self {
        self.services.futures_data = Some(Box::new(set));
        self
    }

    /// Returns the actions for which `intercept` is true from [`show`](Self::show) instead of
    /// performing them. [`run`](Self::run) performs an intercepted action.
    pub fn with_intercept(mut self, intercept: impl FnMut(&Action) -> bool + 'static) -> Self {
        self.intercept = Some(Box::new(intercept));
        self
    }

    /// Hides `control` in every component of the terminal.
    pub fn hide(mut self, control: Control) -> Self {
        self.hidden.insert(control);
        self.set_control_visible(control, false);
        self
    }

    /// Performs `action` whatever the intercept says, and returns it when nothing in the terminal
    /// performs it. Before the first [`show`](Self::show) the action waits for the first frame,
    /// and what it leaves is returned from that frame's `show`.
    pub fn run(&mut self, action: Action) -> Option<Action> {
        let Some(ctx) = self.ctx.clone() else {
            self.pending.push(action);
            return None;
        };
        ctx.request_repaint();
        self.perform(action)
    }

    /// The active chart slot.
    pub fn chart(&self) -> &Chart {
        &self.charts[self.active]
    }

    /// The active chart slot, to customise its options, studies and drawings.
    pub fn chart_mut(&mut self) -> &mut Chart {
        &mut self.charts[self.active]
    }

    /// The chart context menus, to add host entries.
    pub fn menus_mut(&mut self) -> &mut ChartMenus {
        &mut self.menus
    }

    /// The top toolbar, to add host entries and a call to action.
    pub fn top_toolbar_mut(&mut self) -> &mut TopToolbar {
        &mut self.top_toolbar
    }

    /// Passes `action` along the groups until one performs it, and returns what is left.
    /// A group that takes an action only in its own state comes before the group that performs
    /// the default. Host entries are always left for the host.
    pub(crate) fn perform(&mut self, action: Action) -> Option<Action> {
        use egui_charts::ui::context_menu::ChartContextAction;
        use egui_charts::ui::top_toolbar::TopToolbarAction;
        if matches!(
            action,
            Action::TopToolbar(TopToolbarAction::Host(_))
                | Action::ChartMenu(ChartContextAction::Host { .. })
        ) {
            return Some(action);
        }
        let action = self.core_perform(action)?;
        let action = self.drawings_perform(action)?;
        let action = self.panels_perform(action)?;
        let action = self.compare_perform(action)?;
        let action = self.studies_perform(action)?;
        let action = self.time_perform(action)?;
        let action = self.replay_perform(action)?;
        let action = self.alerts_perform(action)?;
        let action = self.trading_perform(action)?;
        let action = self.layouts_perform(action)?;
        self.commands_perform(action)
    }
}

impl Drop for Terminal {
    /// Writes changed settings and drawings without waiting for storage, as an application does
    /// when it exits; [`Terminal::flush_storage`] lets the host wait.
    fn drop(&mut self) {
        self.flush_storage();
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{self, MemoryStorage, SIZE, TestFeed, click, frame};
    use super::*;
    use egui::vec2;
    use egui_charts::drawings::{ChartPoint, Drawing, DrawingToolType};
    use egui_charts::ui::top_toolbar::TopToolbarAction;
    use egui_charts::widget::ShortcutRequest;

    #[test]
    fn placed_emoji_font_is_bundled_with_terminal_egui() {
        // Placed emoji and Magic cursor bursts draw through egui's emoji fallback fonts, which
        // exist only when egui's `monochrome_emoji_fonts` feature is enabled for this crate.
        let fonts = egui::FontDefinitions::default();
        assert!(
            fonts.font_data.contains_key("NotoEmoji-Regular"),
            "terminal egui build has no monochrome emoji font"
        );
    }

    #[test]
    fn drawing_bar_picker_offers_colour_emoji() {
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
        for _ in 0..6 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let screen = frame(&mut terminal, SIZE, vec![]);
        click(
            &mut terminal,
            SIZE,
            screen.text_at("Icons/Emojis").expect("Icons/Emojis button"),
        );
        let screen = frame(&mut terminal, SIZE, vec![]);
        click(
            &mut terminal,
            SIZE,
            screen.text_input.expect("glyph picker search"),
        );
        frame(
            &mut terminal,
            SIZE,
            vec![egui::Event::Text("flag: france".into())],
        );
        let screen = frame(&mut terminal, SIZE, vec![]);
        assert!(
            screen.text_at("Flag: France").is_some(),
            "the drawing bar picker must offer emoji outside the monochrome set"
        );
        assert!(
            screen
                .painted_colour_text_at("\u{1f1eb}\u{1f1f7}")
                .is_some(),
            "the drawing bar picker must draw emoji in colour"
        );
    }

    #[test]
    fn intercepted_actions_are_returned_not_performed() {
        let is_undo =
            |action: &Action| matches!(action, Action::TopToolbar(TopToolbarAction::Undo));
        // Whether Undo is intercepted, whether it is run before the first frame instead of
        // clicked, and the drawings left after the click or the first frame.
        for (intercept, queued, drawings) in [(true, false, 1), (false, false, 0), (true, true, 0)]
        {
            let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
            if intercept {
                terminal = terminal.with_intercept(is_undo);
            }
            let mut line = Drawing::new(0, DrawingToolType::HorizontalLine);
            line.chart_points = vec![ChartPoint::new(0.0, 180.0)];
            terminal
                .chart_mut()
                .user_action(|chart| chart.drawings_mut().add_drawing(line).unwrap());
            if queued {
                assert!(
                    terminal
                        .run(Action::TopToolbar(TopToolbarAction::Undo))
                        .is_none()
                );
            }
            let first = frame(&mut terminal, SIZE, vec![]);
            let returned = if queued {
                first.actions
            } else {
                click(
                    &mut terminal,
                    SIZE,
                    first.text_at("Undo").expect("undo button"),
                )
            };
            assert_eq!(terminal.chart().drawings().drawings.len(), drawings);
            if drawings == 1 {
                let [undo] = <[Action; 1]>::try_from(returned).expect("one action");
                assert!(is_undo(&undo));
                assert!(terminal.run(undo).is_none());
                assert!(terminal.chart().drawings().drawings.is_empty());
            } else {
                assert!(returned.is_empty());
            }
        }
        // Unhandled actions go back to the host; profile edits already applied by the menu do not.
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("AAPL");
        frame(&mut terminal, SIZE, vec![]);
        use egui_charts::ui::context_menu::{ChartContextAction, ContextMenuAction};
        let menu = |action| Action::ChartMenu(ChartContextAction::Chart(action));
        for (action, handled) in [
            (
                Action::TopToolbar(TopToolbarAction::Host("x".into())),
                false,
            ),
            (
                Action::Shortcut(ShortcutRequest::SymbolSearch("A".into())),
                true,
            ),
            (menu(ContextMenuAction::MergeTradeProfilePrevious), true),
            (menu(ContextMenuAction::MergeTradeProfileNext), true),
            (menu(ContextMenuAction::SplitTradeProfile), true),
        ] {
            assert_eq!(terminal.run(action).is_none(), handled);
        }
    }

    #[test]
    fn export_errors_are_shown_without_returning_handled_actions() {
        use egui_charts::ui::widget_bar::AlertPanelAction;
        use std::{cell::Cell, rc::Rc};

        for (size, dark) in [
            (SIZE, false),
            (SIZE, true),
            (vec2(480.0, 640.0), false),
            (vec2(480.0, 640.0), true),
        ] {
            for outcome in [None, Some(Ok(())), Some(Err("Permission denied"))] {
                let calls = Rc::new(Cell::new(0));
                let mut terminal = Terminal::new(Arc::new(TestFeed))
                    .with_symbol("AAPL")
                    .with_alerts(Arc::new(egui_charts::services::AlertEngine::new()));
                if let Some(outcome) = outcome {
                    let calls = calls.clone();
                    terminal = terminal.with_file_export(&[ExportFormat::Csv], move |file| {
                        calls.set(calls.get() + 1);
                        assert_eq!(file.name, "alerts.csv");
                        assert!(file.path.is_none());
                        assert!(!file.open);
                        assert!(matches!(file.contents, ExportContents::Text(csv) if csv == "time,symbol\n"));
                        outcome.map_err(str::to_owned)
                    });
                }
                test_support::frame_with(&mut terminal, size, vec![], |input| {
                    input.system_theme = Some(if dark {
                        egui::Theme::Dark
                    } else {
                        egui::Theme::Light
                    });
                });
                terminal.emit(Action::Alerts(AlertPanelAction::ExportLog(
                    "time,symbol\n".into(),
                )));
                let screen = frame(&mut terminal, size, vec![]);
                assert_eq!(terminal.theme.dark, dark);
                assert_eq!(calls.get(), usize::from(outcome.is_some()));
                if outcome.is_none() {
                    assert!(
                        matches!(screen.actions.as_slice(), [Action::Alerts(AlertPanelAction::ExportLog(csv))] if csv == "time,symbol\n")
                    );
                } else {
                    assert!(screen.actions.is_empty());
                }
                // A newly opened toast gets its final position on the next frame.
                let screen = frame(&mut terminal, size, vec![]);
                let failed = outcome.is_some_and(|result| result.is_err());
                assert_eq!(terminal.toasts.len(), usize::from(failed));
                if failed {
                    assert_eq!(
                        terminal.toasts.toasts()[0].message,
                        "Export failed: Permission denied"
                    );
                    let pos = screen.text_at("Dismiss").expect("visible error toast");
                    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains(pos));
                }
                assert_eq!(calls.get(), usize::from(outcome.is_some()));
            }
        }
    }

    /// Guards #1100 and #1463: two windows change the settings or the drawings of a symbol, the
    /// later write is refused, and the user's choice in the dialog settles it.
    #[test]
    fn a_storage_conflict_asks_the_user_and_settles_it_as_chosen() {
        use egui_charts::drawings::persistence::DrawingStorage;
        use egui_charts::services::{StoreKind, UserSettings};
        let name = |dark: bool| Some(if dark { "dark" } else { "light" }.to_owned());
        let start = |storage: &Arc<MemoryStorage>| {
            let mut terminal = Terminal::new(Arc::new(TestFeed))
                .with_symbol("AAPL")
                .with_storage(storage.clone());
            // The bars a drawing's anchors need.
            for _ in 0..6 {
                frame(&mut terminal, SIZE, vec![]);
            }
            terminal
        };
        let draw = |terminal: &mut Terminal, price| {
            let mut line = Drawing::new(0, DrawingToolType::HorizontalLine);
            line.chart_points = vec![ChartPoint::new(10.0, price)];
            line.completed = true;
            terminal
                .chart_mut()
                .user_action(|chart| chart.drawings_mut().add_drawing(line).unwrap());
        };
        for button in ["Keep both", "Reload", "Overwrite"] {
            let storage = Arc::new(MemoryStorage::default());
            let (mut mine, mut theirs) = (start(&storage), start(&storage));
            draw(&mut theirs, 190.0);
            for _ in 0..2 {
                frame(&mut theirs, SIZE, vec![]);
            }
            draw(&mut mine, 170.0);
            let screen = (0..20)
                .map(|_| frame(&mut mine, SIZE, vec![]))
                .find(|screen| screen.text_at(button).is_some())
                .expect("the dialog asks");
            assert!(screen.text_at("Drawings changed elsewhere").is_some());
            click(&mut mine, SIZE, screen.text_at(button).unwrap());
            // Only a kept copy is offered, to load or discard.
            let screens: Vec<_> = (0..5).map(|_| frame(&mut mine, SIZE, vec![])).collect();
            let offered = screens
                .iter()
                .any(|screen| screen.text_at("Load").is_some());
            assert_eq!(offered, button == "Keep both", "{button}");
            assert_eq!(screens[4].text_at(button), None);
            let prices = |name: &str| {
                let json = storage.get(StoreKind::Drawings, name)?;
                let (stored, _) = DrawingStorage::from_json(&json).unwrap();
                Some(
                    stored
                        .drawings()
                        .iter()
                        .map(|drawing| drawing.points[0].price)
                        .collect::<Vec<_>>(),
                )
            };
            let (stored, copy) = match button {
                "Keep both" => (vec![190.0], Some(vec![170.0])),
                "Reload" => (vec![190.0], None),
                _ => (vec![170.0], None),
            };
            assert_eq!(prices("AAPL"), Some(stored.clone()), "{button}");
            assert_eq!(prices("AAPL (local copy)"), copy, "{button}");
            let shown: Vec<_> = mine
                .chart()
                .drawings()
                .drawings
                .iter()
                .map(|drawing| drawing.chart_points[0].price)
                .collect();
            assert_eq!(shown, stored, "{button}");
        }
        for button in ["Keep both", "Reload", "Overwrite"] {
            let storage = Arc::new(MemoryStorage::default());
            let (mut mine, mut theirs) = (start(&storage), start(&storage));
            let dark = mine.theme.dark;
            // The other window switches the theme and writes it a second later.
            theirs.run(Action::TopToolbar(TopToolbarAction::ThemeToggle));
            for _ in 0..12 {
                frame(&mut theirs, SIZE, vec![]);
            }
            // This window chose its theme explicitly meanwhile, so its write is refused.
            for _ in 0..2 {
                mine.run(Action::TopToolbar(TopToolbarAction::ThemeToggle));
            }
            let screen = (0..20)
                .map(|_| frame(&mut mine, SIZE, vec![]))
                .find(|screen| screen.text_at(button).is_some())
                .expect("the dialog asks");
            assert!(screen.text_at("Settings changed elsewhere").is_some());
            click(&mut mine, SIZE, screen.text_at(button).unwrap());
            for _ in 0..3 {
                frame(&mut mine, SIZE, vec![]);
            }
            assert_eq!(frame(&mut mine, SIZE, vec![]).text_at(button), None);
            let theme = |name: &str| {
                let json = storage.get(StoreKind::Settings, name)?;
                UserSettings::from_json(&json).unwrap().theme
            };
            let (stored, copy, shown) = match button {
                "Keep both" => (name(!dark), name(dark), !dark),
                "Reload" => (name(!dark), None, !dark),
                _ => (name(dark), None, dark),
            };
            assert_eq!(theme("settings"), stored, "{button}");
            assert_eq!(theme("settings (local copy)"), copy, "{button}");
            assert_eq!(mine.theme.dark, shown, "{button}");
        }
    }

    #[test]
    fn theme_selection_survives_restart_and_initializes_the_chart() {
        let size = vec2(393.0, 852.0);
        let system = |terminal: &mut Terminal, theme| {
            test_support::frame_with(terminal, size, vec![], |input| {
                input.system_theme = Some(theme);
            })
        };
        for initial in [None, Some(egui::Theme::Light), Some(egui::Theme::Dark)] {
            let storage = Arc::new(MemoryStorage::default());
            for explicit in [false, true, true] {
                let mut terminal = Terminal::new(Arc::new(TestFeed))
                    .with_symbol("AAPL")
                    .with_storage(storage.clone());
                test_support::frame_with(&mut terminal, size, vec![], |input| {
                    input.system_theme = initial;
                });
                if !explicit {
                    assert_eq!(terminal.theme.dark, initial == Some(egui::Theme::Dark));
                }
                if explicit {
                    terminal.run(Action::TopToolbar(TopToolbarAction::ThemeToggle));
                }
                let choice = explicit.then_some(terminal.theme.dark);
                terminal.charts.push(ChartBuilder::new().build());
                terminal.wire_slot(1);
                for appearance in [egui::Theme::Dark, egui::Theme::Light, egui::Theme::Dark] {
                    system(&mut terminal, appearance);
                    let expected = if choice.unwrap_or(appearance == egui::Theme::Dark) {
                        Theme::dark()
                    } else {
                        Theme::light()
                    };
                    assert_eq!(terminal.theme, expected);
                    for chart in &terminal.charts {
                        assert_eq!(chart.config().background_color, expected.chart.bg);
                    }
                    let ctx = terminal.ctx.clone().unwrap();
                    assert_eq!(egui_charts::theme::ThemeExt::active_theme(&ctx), expected);
                }
                drop(terminal);
                let mut restored = Terminal::new(Arc::new(TestFeed))
                    .with_symbol("AAPL")
                    .with_storage(storage.clone());
                system(&mut restored, egui::Theme::Light);
                assert_eq!(restored.theme.dark, choice.unwrap_or(false));
                assert_eq!(
                    restored.user_settings().theme,
                    choice.map(|dark| if dark { "dark" } else { "light" }.into())
                );
                assert_eq!(
                    restored.chart().config().background_color,
                    restored.theme.chart.bg
                );
                assert_eq!(
                    restored.chart().config().bearish_color,
                    restored.theme.chart.candle_down
                );
            }
        }
    }
}
