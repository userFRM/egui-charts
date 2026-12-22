//! Core types for the Object Tree panel
//!
//! Defines the data structures representing chart objects:
//! - `SourceItem`: An object in the tree (drawing or indicator)
//! - `SourceType`: Classification of source items
//! - `DataWindowInfo`: OHLCV data at cursor position
//! - `DrawingProperties`: Expandable properties for drawings

use crate::drawings::DrawingToolType;
use crate::model::LineStyle;
use crate::model::percent_change;
use egui::Color32;

/// Type of source in the tree
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceType {
    /// Main or added bar series.
    DataSource,
    /// Technical indicator (SMA, RSI, MACD, etc.)
    Indicator,
    /// Drawing tool (trend line, fibonacci, shapes, etc.)
    Drawing,
    /// Template (saved drawing configuration)
    Template,
}

impl SourceType {
    /// Get display name for the source type
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::DataSource => "Data Source",
            Self::Indicator => "Indicators",
            Self::Drawing => "Drawings",
            Self::Template => "Templates",
        }
    }

    /// Get icon for the source type group header
    pub fn icon(&self) -> &'static crate::icons::Icon {
        use crate::icons::icons as embedded_icons;
        match self {
            Self::DataSource => &embedded_icons::DATABASE,
            Self::Indicator => &embedded_icons::INDICATORS,
            Self::Drawing => &embedded_icons::WIDGET_BAR_LAYERS,
            Self::Template => &embedded_icons::TEMPLATE,
        }
    }
}

/// Expandable properties for drawings
///
/// These are shown when a drawing item is expanded in the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawingProperties {
    /// Primary color
    pub color: Color32,
    /// Line width (1-5 pixels)
    pub line_width: f32,
    /// Line style
    pub line_style: LineStyle,
    /// Transparency (0-100%)
    pub transparency: u8,
    /// Fill color (for shapes)
    pub fill_color: Option<Color32>,
    /// Whether fill is enabled
    pub fill_enabled: bool,
    /// Extend line to left
    pub extend_left: bool,
    /// Extend line to right
    pub extend_right: bool,
    /// Show price labels
    pub show_price_labels: bool,
    /// Show coordinates
    pub show_coordinates: bool,
}

impl Default for DrawingProperties {
    fn default() -> Self {
        Self {
            color: crate::theme::Theme::default().ui.accent,
            line_width: 1.0,
            line_style: LineStyle::Solid,
            transparency: 0,
            fill_color: None,
            fill_enabled: false,
            extend_left: false,
            extend_right: false,
            show_price_labels: false,
            show_coordinates: false,
        }
    }
}

/// A source item in the object tree (indicator or drawing)
///
/// Represents a single row in the Object Tree with all its properties
/// and state for UI rendering.
#[derive(Clone, Debug)]
pub struct SourceItem {
    /// Unique identifier
    pub id: usize,
    /// Chart series id used by `ObjectTreePanel::apply_to_chart`; drawing rows use `id`.
    pub series_id: Option<crate::widget::SeriesId>,
    /// Source type (indicator, drawing, template)
    pub source_type: SourceType,
    /// For drawings: the tool type
    pub tool_type: Option<DrawingToolType>,
    /// Display name (e.g., "Trend Line", "SMA(20)")
    pub name: String,
    /// User-defined label (overrides name if set)
    pub label: Option<String>,
    /// Primary color for display
    pub color: Color32,
    /// Is visible on chart
    pub visible: bool,
    /// Is locked (drawings only - prevents modification)
    pub locked: bool,
    /// Whether the user can edit the drawing: [`crate::drawings::Drawing::user_edit_enabled`],
    /// and off while every drawing is locked
    /// ([`crate::drawings::DrawingManager::is_locked`]). Off, the row offers no lock toggle and
    /// no delete. Non-drawing rows ignore this field.
    pub user_edit_enabled: bool,
    /// Is selected in the tree
    pub selected: bool,
    /// Is expanded (shows properties)
    pub expanded: bool,
    /// Z-index for rendering order
    pub z_index: i32,
    /// Drawing properties (for drawings only)
    pub properties: Option<DrawingProperties>,
    /// Indicator parameters string (for indicators, e.g., "20, close")
    pub parameters: Option<String>,
    /// Panes a drawing row's Move to menu offers, by stable id and title; empty leaves it out.
    pub panes: Vec<(crate::widget::PaneId, String)>,
    /// Drawing folder path, copied from [`crate::drawings::Drawing::folder`].
    /// Non-drawing rows ignore this field.
    pub folder: Vec<String>,
    /// Synchronization the drawing follows, copied from
    /// [`crate::drawings::Drawing::folder_sync_mode`]. Non-drawing rows ignore this field.
    pub folder_sync: Option<crate::drawings::FolderSync>,
}

impl SourceItem {
    /// Create a new drawing source. Hosts listing a chart's drawings use [`Self::for_drawing`],
    /// which names a registered tool's drawings by the tool.
    ///
    /// # Arguments
    ///
    /// * `id` - Unique identifier
    /// * `tool_type` - Type of drawing tool
    /// * `color` - Primary color
    ///
    /// ```
    /// use egui_charts::drawings::DrawingToolType;
    /// use egui_charts::ui::widget_bar::SourceItem;
    ///
    /// let mut item = SourceItem::drawing(7, DrawingToolType::TrendLine, egui::Color32::GOLD);
    /// item.locked = true;
    /// item.user_edit_enabled = false;
    /// assert!(item.locked);
    /// assert!(!item.user_edit_enabled);
    /// ```
    pub fn drawing(id: usize, tool_type: DrawingToolType, color: Color32) -> Self {
        Self {
            id,
            series_id: None,
            source_type: SourceType::Drawing,
            tool_type: Some(tool_type),
            name: tool_type.as_str().to_string(),
            label: None,
            color,
            visible: true,
            locked: false,
            user_edit_enabled: true,
            selected: false,
            expanded: false,
            z_index: id as i32,
            properties: Some(DrawingProperties {
                color,
                ..Default::default()
            }),
            parameters: None,
            panes: Vec::new(),
            folder: Vec::new(),
            folder_sync: None,
        }
    }

    /// A drawing row with the chart's tool name, the drawing's label, colour, visibility,
    /// lock, layer, folder and synchronisation, whether the user can edit it, and the panes it
    /// can move to.
    pub fn for_drawing(chart: &crate::widget::Chart, drawing: &crate::drawings::Drawing) -> Self {
        let mut item =
            Self::drawing(drawing.id, drawing.tool_type, drawing.color32()).with_panes(chart);
        item.name = chart.drawings().registry.tool_name(drawing).to_owned();
        item.label = drawing.label.clone();
        item.visible = drawing.visible;
        item.locked = drawing.locked;
        item.user_edit_enabled = drawing.user_edit_enabled && !chart.drawings().is_locked();
        item.z_index = drawing.z_order;
        item.folder = drawing.folder.clone();
        item.folder_sync = drawing.folder_sync_mode();
        item
    }

    /// Create a new indicator source
    ///
    /// # Arguments
    ///
    /// * `id` - Unique identifier
    /// * `name` - Indicator name (e.g., "SMA")
    /// * `color` - Line color
    pub fn indicator(id: usize, name: impl Into<String>, color: Color32) -> Self {
        Self {
            id,
            series_id: None,
            source_type: SourceType::Indicator,
            tool_type: None,
            name: name.into(),
            label: None,
            color,
            visible: true,
            locked: false,
            user_edit_enabled: true,
            selected: false,
            expanded: false,
            z_index: id as i32,
            properties: None,
            parameters: None,
            panes: Vec::new(),
            folder: Vec::new(),
            folder_sync: None,
        }
    }

    /// Create a new indicator with parameters
    ///
    /// # Arguments
    ///
    /// * `id` - Unique identifier
    /// * `name` - Indicator name (e.g., "SMA")
    /// * `params` - Parameters string (e.g., "20, close")
    /// * `color` - Line color
    pub fn indicator_with_params(
        id: usize,
        name: impl Into<String>,
        params: impl Into<String>,
        color: Color32,
    ) -> Self {
        let mut item = Self::indicator(id, name, color);
        item.parameters = Some(params.into());
        item
    }

    /// Create a new template source
    pub fn template(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            series_id: None,
            source_type: SourceType::Template,
            tool_type: None,
            name: name.into(),
            label: None,
            color: Color32::GRAY,
            visible: true,
            locked: false,
            user_edit_enabled: true,
            selected: false,
            expanded: false,
            z_index: id as i32,
            properties: None,
            parameters: None,
            panes: Vec::new(),
            folder: Vec::new(),
            folder_sync: None,
        }
    }

    /// Create a main or added bar-series data source.
    ///
    /// # Arguments
    ///
    /// * `id` - Unique identifier
    /// * `name` - Data source name (e.g., "BTCUSDT · 1H")
    pub fn data_source(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            series_id: None,
            source_type: SourceType::DataSource,
            tool_type: None,
            name: name.into(),
            label: None,
            color: Color32::PLACEHOLDER, // Follows the panel theme
            visible: true,
            locked: true, // Data source is always locked
            user_edit_enabled: true,
            selected: false,
            expanded: true, // Data source is expanded by default
            z_index: 0,     // Data source is always at z-index 0
            properties: None,
            parameters: None,
            panes: Vec::new(),
            folder: Vec::new(),
            folder_sync: None,
        }
    }

    /// Bind a data-source or indicator row to its chart series without overloading the tree's ids.
    pub fn with_series_id(mut self, id: crate::widget::SeriesId) -> Self {
        self.series_id = Some(id);
        self
    }

    /// Offer the panes of `chart` other than the one drawing this row's drawing as its Move to
    /// choices, applied with [`ObjectTreePanel::apply_to_chart`](super::ObjectTreePanel::apply_to_chart).
    pub fn with_panes(mut self, chart: &crate::widget::Chart) -> Self {
        self.panes = crate::ui::context_menu::drawing::move_targets(None, chart, self.id);
        self
    }

    /// Get display name (label if set, otherwise name)
    pub fn display_name(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    /// Get full display name including parameters
    pub fn full_display_name(&self) -> String {
        if let Some(params) = &self.parameters {
            format!("{} ({})", self.display_name(), params)
        } else {
            self.display_name().to_string()
        }
    }

    /// The row's text: the label the user gave as saved, otherwise the library's name through
    /// the host translator.
    pub(super) fn shown_name(&self, ctx: &egui::Context) -> String {
        if self.label.is_some() {
            self.full_display_name()
        } else {
            crate::localization::text(ctx, self.full_display_name())
        }
    }

    /// Set custom label
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Set z-index
    pub fn with_z_index(mut self, z: i32) -> Self {
        self.z_index = z;
        self
    }

    /// Check if this is a drawing
    pub fn is_drawing(&self) -> bool {
        self.source_type == SourceType::Drawing
    }

    /// Check if this is a bar series added to the chart, not the main series
    pub(super) fn is_added_series(&self) -> bool {
        self.source_type == SourceType::DataSource
            && self
                .series_id
                .is_some_and(|id| id != crate::widget::SeriesId::MAIN)
    }

    /// Check if this is an indicator
    pub fn is_indicator(&self) -> bool {
        self.source_type == SourceType::Indicator
    }
}

/// Data Window information (OHLCV at cursor position)
///
/// Displays real-time price data for the bar under the cursor. Build it with
/// [`Self::from_chart`], [`Self::from_pointer`] or [`Self::new`]. At a whitespace bar, or on a
/// chart without bars, the prices, volume and changes are NaN and the panel lists the time,
/// interval, series and studies without value rows, as the status line does.
///
/// ```
/// use egui_charts::ui::widget_bar::{DataWindowInfo, DataWindowSeries};
///
/// let mut info = DataWindowInfo::new("XAUUSD").with_ohlcv(2400.0, 2410.0, 2395.0, 2405.0, 9.0);
/// let value = Some("5,000.00".to_owned());
/// info.series.push(DataWindowSeries::new("SPX", egui::Color32::GOLD, value));
/// // A readout built for a strike scale names its value as that scale does.
/// info.value_name = Some("Strike".to_owned());
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DataWindowInfo {
    /// Symbol name (e.g., "XAUUSD")
    pub symbol: String,
    /// Timestamp at cursor position
    pub timestamp: String,
    /// The name the data window gives [`Self::timestamp`], the horizontal value: the chart's
    /// [`HorizontalScale::value_name`](crate::scales::HorizontalScale::value_name), which
    /// [`Self::from_chart`] and [`Self::from_pointer`] fill and the panel passes through the
    /// translator, as the chart's readout does. `Some("Time")` by default, as on a time chart;
    /// `None` or an empty name shows the value without a name.
    pub value_name: Option<String>,
    /// Timeframe (e.g., "1m", "1H", "1D")
    pub timeframe: String,
    /// Open price
    pub open: f64,
    /// High price
    pub high: f64,
    /// Low price
    pub low: f64,
    /// Close price
    pub close: f64,
    /// Volume
    pub volume: f64,
    /// The chart type hides volume, as Renko, Kagi, Line Break, Point and Figure and Range
    /// charts do, so the panel shows no volume row.
    pub volume_hidden: bool,
    /// Change from previous close (absolute)
    pub change: f64,
    /// Change from previous close (percentage)
    pub change_percent: f64,
    /// Decimals of abbreviated volume fields.
    pub volume_precision: Option<u8>,
    /// Previous close price
    pub prev_close: f64,
    /// Price decimals: the instrument's, or after [`Self::with_chart_formatters`] the chart's;
    /// `None` keeps magnitude-based formatting.
    pub price_decimals: Option<u8>,
    /// Open, high, low and close as the chart's status line writes them, set by
    /// [`Self::with_chart_formatters`]; `None` formats them with [`Self::price_decimals`].
    pub formatted_prices: Option<[String; 4]>,
    /// Host-formatted volume, or `None` for instrument formatting.
    pub formatted_volume: Option<String>,
    /// Absolute and percentage change as the chart's status line writes them, set by
    /// [`Self::with_chart_formatters`]; `None` formats it with [`Self::price_decimals`].
    pub formatted_change: Option<String>,
    /// Visible series added with `Chart::add_series` or `Chart::add_comparison`, in status line
    /// order, listed between the OHLCV values and the studies.
    pub series: Vec<DataWindowSeries>,
    /// Visible study plots at the same bar as the OHLCV values, then the lines of the price
    /// pane's anchored VWAP drawings whose values show in the data window.
    pub studies: Vec<crate::chart::rendering::StudyValue>,
}

impl Default for DataWindowInfo {
    /// An empty readout whose horizontal value is named "Time", as on a time chart.
    fn default() -> Self {
        Self {
            symbol: String::new(),
            timestamp: String::new(),
            value_name: Some("Time".to_owned()),
            timeframe: String::new(),
            open: 0.0,
            high: 0.0,
            low: 0.0,
            close: 0.0,
            volume: 0.0,
            volume_hidden: false,
            change: 0.0,
            change_percent: 0.0,
            volume_precision: None,
            prev_close: 0.0,
            price_decimals: None,
            formatted_prices: None,
            formatted_volume: None,
            formatted_change: None,
            series: Vec::new(),
            studies: Vec::new(),
        }
    }
}

/// An added series' row in the data window.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DataWindowSeries {
    /// Series name, as its status row shows it.
    pub name: String,
    /// Series colour, which its value is written in.
    pub color: Color32,
    /// The value its status row shows at the inspected time, or `None` when it has no bar then,
    /// which the panel shows as the empty mark.
    pub value: Option<String>,
}

impl DataWindowSeries {
    /// Creates a row for the series `name` in `color` showing `value`.
    pub fn new(name: impl Into<String>, color: Color32, value: Option<String>) -> Self {
        Self {
            name: name.into(),
            color,
            value,
        }
    }
}

impl DataWindowInfo {
    /// Create new data window info
    pub fn new(symbol: impl Into<String>) -> Self {
        Self {
            symbol: symbol.into(),
            ..Default::default()
        }
    }

    /// Applies the instrument's price and volume precision to this readout.
    pub fn with_instrument(mut self, instrument: &crate::model::Instrument) -> Self {
        self.price_decimals = crate::scales::instrument_price_precision(instrument);
        self.volume_precision = instrument.volume_decimals;
        self
    }

    /// Set OHLCV data
    pub fn with_ohlcv(mut self, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Self {
        self.open = open;
        self.high = high;
        self.low = low;
        self.close = close;
        self.volume = volume;
        self
    }

    /// Set the instrument precision used for prices and absolute change.
    pub fn with_price_decimals(mut self, decimals: Option<u8>) -> Self {
        self.price_decimals = decimals;
        self
    }

    /// Set timestamp
    pub fn with_timestamp(mut self, ts: impl Into<String>) -> Self {
        self.timestamp = ts.into();
        self
    }

    /// Set timeframe
    pub fn with_timeframe(mut self, tf: impl Into<String>) -> Self {
        self.timeframe = tf.into();
        self
    }

    /// Calculate and set change from previous close. Without a close or a previous close, such
    /// as at a whitespace bar, both changes are NaN rather than zero.
    pub fn with_prev_close(mut self, prev: f64) -> Self {
        self.prev_close = prev;
        self.change = self.close - prev;
        self.change_percent = if self.change.is_nan() {
            f64::NAN
        } else {
            percent_change(prev, self.close)
        };
        self
    }

    /// Check if price is bullish (close >= open or change >= 0)
    pub fn is_bullish(&self) -> bool {
        self.change >= 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_source_item_indicator() {
        let item = SourceItem::indicator_with_params(2, "SMA", "20, close", Color32::YELLOW);
        assert!(item.is_indicator());
        assert!(!item.is_drawing());
        assert_eq!(item.parameters.as_deref(), Some("20, close"));
        assert_eq!(item.full_display_name(), "SMA (20, close)");
    }

    #[test]
    fn test_data_window_info() {
        let info = DataWindowInfo::new("XAUUSD")
            .with_ohlcv(2000.0, 2010.0, 1990.0, 2005.0, 100000.0)
            .with_prev_close(1995.0);

        assert!(info.is_bullish());
        assert_eq!(info.change, 10.0);
        assert!((info.change_percent - 0.501).abs() < 0.01);

        // A negative previous close (a spread) reads with the sign of the change.
        let spread = DataWindowInfo::new("SPREAD")
            .with_ohlcv(-10.0, -4.0, -11.0, -5.0, 1.0)
            .with_prev_close(-10.0);
        assert_eq!(spread.change, 5.0);
        assert_eq!(spread.change_percent, 50.0);
    }
}
