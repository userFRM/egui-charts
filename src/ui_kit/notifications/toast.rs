//! Toast Struct
//!
//! A non-blocking notification that appears and optionally auto-dismisses.

use std::sync::atomic::{AtomicU64, Ordering};

use egui::Color32;

use crate::icons::{Icon, icons};
use crate::theme::UiColors;

/// Counter for generating unique toast IDs
static TOAST_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Generate a unique toast ID
fn next_toast_id() -> u64 {
    TOAST_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Toast severity/type
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    /// Informational message (blue)
    #[default]
    Info,
    /// Success message (green)
    Success,
    /// Warning message (amber)
    Warning,
    /// Error message (red)
    Error,
}

impl ToastKind {
    /// The theme's status colour for this kind, which tints the icon and the progress bar
    pub fn color(&self, ui: &UiColors) -> Color32 {
        match self {
            ToastKind::Info => ui.info,
            ToastKind::Success => ui.success,
            ToastKind::Warning => ui.warning,
            ToastKind::Error => ui.error,
        }
    }

    /// Get the icon for this toast kind
    pub fn icon(&self) -> &'static Icon {
        match self {
            ToastKind::Info => &icons::INFO,
            ToastKind::Success => &icons::SUCCESS,
            ToastKind::Warning => &icons::WARNING,
            ToastKind::Error => &icons::STATUS_ERROR,
        }
    }
}

/// Structured details of an order notification, rendered as symbol and side chips.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TradingToast {
    /// Instrument identifier.
    pub symbol: String,
    /// URI of the symbol logo, for egui's installed image loaders. Without one, or while it is
    /// loading or unreadable, the chip shows the symbol's initial.
    pub logo: Option<String>,
    /// Buy or sell.
    pub side: crate::model::OrderSide,
    /// Filled or placed quantity, written in the symbol's quantity text.
    pub quantity: String,
    /// Price formatted at the instrument's precision.
    pub price: String,
    /// Executed orders have a check; placements have a side chevron.
    pub executed: bool,
}

impl TradingToast {
    /// A placed order without a logo: assign [`executed`](Self::executed) for a fill and
    /// [`logo`](Self::logo) to show the symbol's logo.
    ///
    /// ```
    /// use egui_charts::model::OrderSide;
    /// use egui_charts::ui_kit::notifications::TradingToast;
    ///
    /// let mut toast = TradingToast::new("AAPL", OrderSide::Buy, "10", "189.25");
    /// toast.executed = true;
    /// ```
    pub fn new(
        symbol: impl Into<String>,
        side: crate::model::OrderSide,
        quantity: impl Into<String>,
        price: impl Into<String>,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            logo: None,
            side,
            quantity: quantity.into(),
            price: price.into(),
            executed: false,
        }
    }
}

/// A toast notification
#[derive(Clone, Debug)]
pub struct Toast {
    /// Unique identifier
    pub id: u64,
    /// Toast kind/severity
    pub kind: ToastKind,
    /// Message to display
    pub message: String,
    /// Optional title
    pub title: Option<String>,
    /// Optional structured order details.
    pub trading: Option<TradingToast>,
    /// Labels of buttons shown under the message, in order, translated when shown. Pressing one
    /// closes the toast, and [`Toasts::take_pressed`](super::Toasts::take_pressed) returns its
    /// index. Order notifications (with [`trading`](Self::trading)) show none.
    pub actions: Vec<String>,
    /// Duration in seconds (0 = permanent until dismissed)
    pub duration: f32,
    /// Timestamp when the toast was created (in seconds since app start)
    pub created_at: f64,
    /// Whether the toast can be dismissed by clicking
    pub dismissible: bool,
    /// Whether the title and the message are shown as they are, because they hold text a user
    /// wrote or text translated before. Otherwise they are translated when shown. Default: false.
    pub verbatim: bool,
}

impl Toast {
    /// Create a new toast
    pub fn new(kind: ToastKind, message: impl Into<String>) -> Self {
        Self {
            id: next_toast_id(),
            kind,
            message: message.into(),
            title: None,
            trading: None,
            actions: Vec::new(),
            duration: 5.0, // Default 5 seconds
            created_at: 0.0,
            dismissible: true,
            verbatim: false,
        }
    }

    /// Create an info toast
    pub fn info(message: impl Into<String>) -> Self {
        Self::new(ToastKind::Info, message)
    }

    /// Create a success toast
    pub fn success(message: impl Into<String>) -> Self {
        Self::new(ToastKind::Success, message)
    }

    /// Create a warning toast
    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(ToastKind::Warning, message)
    }

    /// Create an error toast
    pub fn error(message: impl Into<String>) -> Self {
        Self::new(ToastKind::Error, message)
    }

    /// Set the title
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Add a button labelled `label` after the existing ones.
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.actions.push(label.into());
        self
    }

    /// Set the duration in seconds (0 = permanent)
    pub fn duration(mut self, seconds: f32) -> Self {
        self.duration = seconds;
        self
    }

    /// Make the toast permanent (won't auto-dismiss)
    pub fn permanent(mut self) -> Self {
        self.duration = 0.0;
        self
    }

    /// Set whether the toast can be dismissed by clicking
    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// Show the title and the message as they are, without translating them. The labels of the
    /// [`actions`](Self::actions) are still translated.
    pub fn verbatim(mut self) -> Self {
        self.verbatim = true;
        self
    }

    /// The title or message `text` as the toast shows it.
    pub(super) fn shown_text(&self, ctx: &egui::Context, text: &str) -> String {
        if self.verbatim {
            text.to_owned()
        } else {
            crate::localization::text(ctx, text)
        }
    }

    /// Check if the toast has expired
    pub fn is_expired(&self, current_time: f64) -> bool {
        if self.duration <= 0.0 {
            return false; // Permanent toast
        }
        current_time - self.created_at >= self.duration as f64
    }

    /// Get the remaining time as a fraction (1.0 = full, 0.0 = expired)
    pub fn remaining_fraction(&self, current_time: f64) -> f32 {
        if self.duration <= 0.0 {
            return 1.0; // Permanent toast
        }
        let elapsed = current_time - self.created_at;
        (1.0 - (elapsed / self.duration as f64) as f32).clamp(0.0, 1.0)
    }
}
