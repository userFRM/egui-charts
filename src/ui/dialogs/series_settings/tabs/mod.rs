//! Series settings tabs for the Settings dialog.
//!
//! Tabs: Symbol, Status line, Scales and lines, Canvas, Alerts

mod canvas;
mod scales;
mod status_line;
mod symbol;

pub use canvas::CanvasTab;
pub use scales::{AlertsTab, ScalesTab};
pub use status_line::StatusLineTab;
pub use symbol::SymbolTab;

use crate::icons::{Icon, icons as embedded_icons};

/// Tab selection for series settings
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SeriesSettingsTab {
    #[default]
    /// Symbol and series appearance.
    Symbol,
    /// Legend and status line visibility.
    StatusLine,
    /// Price scale and reference line options.
    ScalesAndLines,
    /// Chart background, grid and crosshair appearance.
    Canvas,
    /// Alert level visibility, labels and colour of the series.
    Alerts,
}

impl SeriesSettingsTab {
    /// Display label for this value.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Symbol => "Symbol",
            Self::StatusLine => "Status line",
            Self::ScalesAndLines => "Scales and lines",
            Self::Canvas => "Canvas",
            Self::Alerts => "Alerts",
        }
    }

    /// Icon representing this value.
    pub fn icon(&self) -> &'static Icon {
        match self {
            Self::Symbol => &embedded_icons::SETTINGS_SYMBOL,
            Self::StatusLine => &embedded_icons::SETTINGS_STATUS_LINE,
            Self::ScalesAndLines => &embedded_icons::SETTINGS_SCALES_LINES,
            Self::Canvas => &embedded_icons::SETTINGS_CANVAS,
            Self::Alerts => &embedded_icons::ALERTS,
        }
    }

    /// Values in display order.
    pub fn all() -> [Self; 5] {
        [
            Self::Symbol,
            Self::StatusLine,
            Self::ScalesAndLines,
            Self::Canvas,
            Self::Alerts,
        ]
    }
}
