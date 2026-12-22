//! Drawing Toolbar
//!
//! This is the main coordinator for the left sidebar toolbar.
//! It delegates rendering to:
//! - `components/` for reusable UI elements
//! - `categories/` for tool category submenus
//! - `utilities/` for bottom toolbar btns

mod color_picker;
mod floating;

use super::categories::cursors::CursorType;
use crate::drawings::DrawingToolType;
use crate::icons::{Icon, icons as embedded_icons};
use crate::localization as l10n;
use crate::styles::responsive::LayoutContext;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui::Control;
use crate::ui_kit::buttons::IconButton;
use egui::{Id, Key, Modifiers, Popup, Rect, Sense, Ui, Vec2};
use std::collections::HashSet;

/// Data struct for passing cursor state to submenu via context
#[derive(Clone, Copy, Debug)]
pub struct CursorStateData {
    pub current_cursor: CursorType,
    pub eraser_mode: bool,
    pub values_tooltip: bool,
    pub close_snap: bool,
}

impl CursorStateData {
    /// Where the toolbar stores the state for the cursor menu.
    pub(crate) fn id() -> Id {
        Id::unique("drawing_toolbar_cursor_state")
    }

    /// Whether `cursor` is the mode in force: the eraser, or the cursor while the eraser is off.
    pub(crate) fn is_active(&self, cursor: CursorType) -> bool {
        match cursor {
            CursorType::Eraser => self.eraser_mode,
            _ => !self.eraser_mode && self.current_cursor == cursor,
        }
    }
}

/// Drawing and cursor choices shared by the host and drawing toolbar.
///
/// Copy host choices into the toolbar before showing it, then apply its returned
/// actions to the chart and host state.
#[derive(Clone, Debug)]
pub struct DrawingToolbarDomainState {
    /// The chart's active drawing tool, or `None` after construction finishes.
    pub sel_tool: Option<DrawingToolType>,
    /// The registered tool id while `sel_tool` holds its polyline identity.
    pub sel_custom_tool: Option<String>,
    /// Whether snapping is enabled.
    pub magnet_mode: bool,
    /// The snapping strength, retained while snapping is off.
    pub magnet_type: MagnetType,
    /// Whether magnet targets include visible study plots.
    pub snap_to_indicators: bool,
    /// The chart cursor used while the eraser is off.
    pub current_cursor_type: CursorType,
    /// Whether the chart is erasing drawings.
    pub eraser_mode_enabled: bool,
    /// Whether the active drawing tool remains selected after construction.
    pub stay_in_drawing_mode: bool,
    /// Default colour for new drawings, in straight RGBA.
    pub drawing_color: [u8; 4],
}

// Import from modular components
use super::{
    DrawingToolShortcuts, DrawingToolbarAction, DrawingToolbarConfig,
    categories::{CursorsCategory, trend_lines::render_registered_tool_submenu},
    components::{draw_separator_styled, draw_tool_button},
    data, icons,
    state::{MagnetType, ToolbarState},
    submenu_builder::{flyout_id, show_flyout},
    utilities::{
        FavoritesButton, HideMenu, LockButton, MagnetButton, MeasureButton, RemoveMenu,
        StayInDrawingButton, TemplatesButton, ZoomInButton, ZoomOutButton,
    },
};

/// Drawing toolbar - main UI component
#[derive(Clone, Debug, Default)]
pub struct DrawingToolbar {
    /// Availability and registered tools for the bar, flyouts, strip and shortcuts. Clone the
    /// chart manager's registry here after changing it. A registered tool's `category` lists it
    /// in that flyout. Disabled entries stay visible and report clicks as
    /// [`DrawingToolbarAction::ToolUnavailable`] or [`DrawingToolbarAction::CustomToolUnavailable`].
    pub registry: crate::drawings::DrawingToolRegistry,
    /// Toolbar state (selected tool, favorites, recent, etc.)
    pub state: ToolbarState,
    /// Configuration (width, spacing, colors, etc.)
    pub config: DrawingToolbarConfig,
    /// Pos of the expanded category button (for submenu alignment)
    expanded_category_rect: Option<Rect>,
    /// Controls the host hid.
    hidden: HashSet<Control>,
    /// The egui pass the favourites strip was last drawn in.
    strip_pass: Option<u64>,
    /// The user switched the magnet on from the toolbar, so its card may show.
    magnet_hint_open: bool,
    /// The magnet button's rect in the last pass, while it is in view.
    magnet_rect: Option<Rect>,
}

impl DrawingToolbar {
    /// Create a [`DrawingToolbar`] with default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create with custom configuration
    pub fn with_config(mut self, config: DrawingToolbarConfig) -> Self {
        self.config = config;
        self
    }

    /// Shows or hides `control`: Trading (the hide positions, orders and executions rows) and
    /// Templates (the standalone template name dialog). The toolbar ignores the other controls.
    pub fn set_control_visible(&mut self, control: Control, visible: bool) {
        crate::ui::app_state::set_control_visible(&mut self.hidden, control, visible);
        if control == Control::Templates && !visible {
            self.state.show_template_name_input = false;
        }
    }

    // === State Sync Methods ===

    /// Copy the host's drawing and cursor choices before [`Self::show_with_action`].
    pub fn sync_from_domain_state(&mut self, domain: &DrawingToolbarDomainState) {
        if domain.sel_tool.is_some()
            || domain.eraser_mode_enabled
            || domain.current_cursor_type != self.state.current_cursor_type
        {
            self.state.zoom_mode_active = false;
        }
        self.state.sel_tool = domain.sel_tool;
        self.state.sel_custom_tool = domain.sel_custom_tool.clone();
        self.state.magnet_mode = domain.magnet_mode;
        self.state.magnet_type = domain.magnet_type;
        self.state.snap_to_indicators = domain.snap_to_indicators;
        self.state.current_cursor_type = domain.current_cursor_type;
        self.state.eraser_mode_enabled = domain.eraser_mode_enabled;
        self.state.stay_in_drawing_mode = domain.stay_in_drawing_mode;
        self.state.drawing_color = domain.drawing_color;
    }

    /// Read the toolbar's drawing and cursor choices for synchronization with the host.
    pub fn get_domain_state(&self) -> DrawingToolbarDomainState {
        DrawingToolbarDomainState {
            sel_tool: self.state.sel_tool,
            sel_custom_tool: self.state.sel_custom_tool.clone(),
            magnet_mode: self.state.magnet_mode,
            magnet_type: self.state.magnet_type,
            snap_to_indicators: self.state.snap_to_indicators,
            current_cursor_type: self.state.current_cursor_type,
            eraser_mode_enabled: self.state.eraser_mode_enabled,
            stay_in_drawing_mode: self.state.stay_in_drawing_mode,
            drawing_color: self.state.drawing_color,
        }
    }

    // === State management methods ===

    /// Select the tool if its registry entry is enabled.
    pub fn select_tool(&mut self, tool: DrawingToolType) {
        if self.registry.availability(tool).enabled {
            self.state.select_tool(tool);
        }
    }

    pub(crate) fn select_custom_tool(&mut self, id: &str) {
        if self.registry.get(id).is_some() && self.registry.custom_availability(id).enabled {
            self.state.select_custom_tool(id);
        }
    }

    /// Record a tool in the recent selection list.
    pub fn add_to_recent(&mut self, tool: DrawingToolType) {
        self.state.add_to_recent(tool);
    }

    /// Clear the toolbar's selected tool.
    pub fn clear_selection(&mut self) {
        self.state.clear_selection();
    }

    /// Toggle a tool's membership in favorites.
    pub fn toggle_favorite(&mut self, tool: DrawingToolType) {
        self.state.toggle_favorite(tool);
    }

    /// Whether the tool is marked as a favorite.
    pub fn is_favorite(&self, tool: &DrawingToolType) -> bool {
        self.state.is_favorite(tool)
    }

    /// Toggle the toolbar's magnet setting.
    pub fn toggle_magnet(&mut self) {
        self.state.toggle_magnet();
    }

    /// Toggle whether the selected tool stays active after completing a drawing.
    pub fn toggle_stay_in_drawing(&mut self) {
        self.state.toggle_stay_in_drawing();
    }

    /// Render the toolbar as a side panel and return the selected tool if changed. Returns
    /// `None` for a registered tool; use [`Self::show_with_action`] to receive its id.
    pub fn show(&mut self, ui: &mut Ui) -> Option<DrawingToolType> {
        let action = self.show_with_action(ui);
        match action {
            DrawingToolbarAction::SelectTool(tool) => Some(tool),
            _ => None,
        }
    }

    /// Render the toolbar and return the full action
    pub fn show_with_action(&mut self, ui: &mut Ui) -> DrawingToolbarAction {
        if self.state.preferences.hidden {
            let position = ui.available_rect_before_wrap().min + Vec2::splat(8.0);
            return self
                .show_floating_with_action(ui, position)
                .unwrap_or(DrawingToolbarAction::None);
        }
        let mut action = DrawingToolbarAction::None;

        // A tool's shortcut selects it, unless the user is typing.
        if !crate::widget::keyboard::shortcuts_suppressed(ui.ctx())
            && !ui.ctx().data(|data| {
                data.get_temp::<crate::widget::ShortcutMap>(Id::NULL.with("chart_shortcuts"))
                    .is_some()
            })
            && !Popup::is_any_open(ui.ctx())
            && !ui.ctx().text_edit_focused()
            && let Some(tool) = DrawingToolShortcuts::default().check(ui.ctx())
            && self.registry.availability(tool).enabled
        {
            self.select_tool(tool);
            action = DrawingToolbarAction::SelectTool(tool);
        }

        // Config uses fixed desktop values
        let _layout_ctx = LayoutContext::from_egui(ui.ctx());

        let sidebar_rect = Rect::from_min_size(
            ui.available_rect_before_wrap().min,
            Vec2::new(self.config.width, ui.available_height()),
        );

        // Background is handled by parent Frame in platform.rs

        // Desktop layout: direct vertical rendering
        {
            let mut child_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(sidebar_rect)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            // Buttons and separators carry their own token gaps.
            child_ui.spacing_mut().item_spacing = Vec2::ZERO;
            // The scroll bar floats over the 52 px column, so it never narrows the buttons.
            child_ui.spacing_mut().scroll.floating = true;

            let content = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(&mut child_ui, |ui| self.render_toolbar_content(ui))
                .inner;
            if content != DrawingToolbarAction::None {
                action = content;
            }
        }

        // === COLOR PICKER POPUP (outside scroll area) ===
        if self.state.show_color_picker
            && let Some(new_color) = self.draw_color_picker_popup(ui, sidebar_rect)
        {
            self.state.drawing_color = new_color;
            action = DrawingToolbarAction::ColorChanged(new_color);
        }

        // === TEMPLATE NAME DIALOG (outside scroll area) ===
        if self.state.show_template_name_input
            && let Some(template_action) = TemplatesButton::show_name_dialog(
                ui,
                sidebar_rect,
                &mut self.state.template_name_input,
            )
        {
            self.state.show_template_name_input = false;
            self.state.template_name_input.clear();
            if template_action != DrawingToolbarAction::None {
                action = template_action;
            }
        }

        // === TOOL SEARCH ===
        if self.state.search_open {
            self.show_search(ui, sidebar_rect);
        }

        // === SUBMENUS (outside scroll area) ===
        if let Some(ref category) = self.state.expanded_category.clone()
            && let Some(tool_action) = self.draw_submenu(ui, category)
        {
            action = tool_action;
        }

        // === MAGNET CARD (outside scroll area) ===
        self.magnet_hint_open &= self.state.magnet_mode;
        if self.magnet_hint_open
            && !self.state.magnet_hint_dismissed
            && self.state.expanded_category.is_none()
            && let Some(anchor) = self.magnet_rect
            && MagnetButton::show_hint(ui, anchor)
        {
            self.state.magnet_hint_dismissed = true;
        }

        // === FAVOURITE TOOLS STRIP ===
        if let Some(pick) =
            self.show_floating_with_action(ui, sidebar_rect.right_top() + Vec2::splat(8.0))
        {
            action = pick;
        }

        ui.allocate_rect(sidebar_rect, Sense::hover());
        action
    }

    /// Render the main toolbar content
    fn render_toolbar_content(&mut self, ui: &mut Ui) -> DrawingToolbarAction {
        let mut action = DrawingToolbarAction::None;

        // Add top padding
        ui.add_space(self.config.padding);

        // "/" opens the tool search, unless a text field has the keyboard.
        if !self.state.search_open
            && !ui.ctx().data(|data| {
                data.get_temp::<crate::widget::ShortcutMap>(Id::NULL.with("chart_shortcuts"))
                    .is_some()
            })
            && !crate::widget::keyboard::shortcuts_suppressed(ui.ctx())
            && !Popup::is_any_open(ui.ctx())
            && !ui.ctx().text_edit_focused()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Slash))
        {
            self.state.search_open = true;
            self.state.search_query.clear();
            ui.memory_mut(|m| m.request_focus(Self::search_id()));
        }

        // === CURSORS BUTTON ===
        action = self.render_cursors_btn(ui, action);

        // === TOOL CATEGORIES ===
        action = self.render_tool_categories(ui, action);

        // Separator
        draw_separator_styled(ui, self.config.width);

        // === BOTTOM TOOLS (using utilities modules) ===
        self.render_bottom_tools(ui, action)
    }

    fn search_id() -> Id {
        Id::unique("drawing_toolbar_search")
    }

    /// The tool search field, in a flyout beside the top of the bar. It closes with its button
    /// or Escape.
    fn show_search(&mut self, ui: &Ui, sidebar_rect: Rect) {
        let anchor = Rect::from_min_size(
            sidebar_rect.min,
            Vec2::new(
                self.config.width,
                DESIGN_TOKENS.sizing.toolbar.button_height,
            ),
        );
        let theme = ui.active_theme();
        let mut open = true;
        let mut close_clicked = false;
        let query = &mut self.state.search_query;
        Popup::new(
            Id::unique("drawing_toolbar_search_flyout"),
            ui.ctx().clone(),
            anchor,
            ui.layer_id(),
        )
        .open_bool(&mut open)
        .align(egui::RectAlign::RIGHT_START)
        .gap(theme.spacing.sm)
        .frame(egui::Frame::menu(ui.style()))
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .show(|ui| {
            ui.horizontal(|ui| {
                egui::TextEdit::singleline(query)
                    .id(Self::search_id())
                    .hint_text(l10n::text(ui.ctx(), "Search tools"))
                    .desired_width(DESIGN_TOKENS.sizing.drawing_toolbar_ext.submenu_width_lg)
                    .show(ui);
                close_clicked = IconButton::new(&embedded_icons::CLOSE)
                    .tooltip("Close search")
                    .show(ui)
                    .clicked();
            });
        });
        self.state.search_open = open && !close_clicked;
        if !self.state.search_open {
            self.state.search_query.clear();
        }
    }

    /// Render cursors button
    fn render_cursors_btn(
        &mut self,
        ui: &mut Ui,
        action: DrawingToolbarAction,
    ) -> DrawingToolbarAction {
        // Determine the current cursor icon based on active mode
        let (cursor_icon, cursor_tooltip): (&Icon, &str) = if self.state.eraser_mode_enabled {
            (&embedded_icons::ERASER, "Eraser")
        } else {
            (
                self.state.current_cursor_type.icon(),
                self.state.current_cursor_type.name(),
            )
        };

        // Zoom is a mode of its own, so it takes the highlight from the cursor.
        let is_selected = self.state.sel_tool.is_none() && !self.state.zoom_mode_active;

        // Simple button without arrow
        let response = draw_tool_button(ui, cursor_icon, cursor_tooltip, is_selected);
        self.menu_button(ui, "Cursors", &response);

        action
    }

    /// A click on `response` opens the flyout `category`, or closes it when it is open; the
    /// flyout opens beside the button.
    fn menu_button(&mut self, ui: &Ui, category: &str, response: &egui::Response) {
        if response.clicked() {
            self.toggle_category(ui.ctx(), category, response.rect);
        }
        if self.state.expanded_category.as_deref() == Some(category) {
            self.expanded_category_rect = Some(response.rect);
        }
    }

    /// Render tool category btns
    fn render_tool_categories(
        &mut self,
        ui: &mut Ui,
        action: DrawingToolbarAction,
    ) -> DrawingToolbarAction {
        let primary_categories = [
            "Lines",
            "Fibonacci",
            "Patterns",
            "Projection",
            "Brushes/Shapes",
            "Text/Annotations",
            "Icons/Emojis",
        ];

        for category in primary_categories {
            let sections = data::get_category_sections(category);
            if sections.is_empty() {
                continue;
            }

            let mut tools: Vec<DrawingToolType> = sections
                .iter()
                .flat_map(|(_, tools)| tools.iter())
                .copied()
                .collect();

            tools.retain(|tool| self.registry.availability(*tool).visible);

            let query = self.state.search_query.to_lowercase();
            let matches = |name: &str| {
                query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || l10n::text(ui.ctx(), name).to_lowercase().contains(&query)
            };
            tools.retain(|tool| matches(tool.as_str()));
            let is_icons = category == "Icons/Emojis";
            let custom: Vec<_> = if is_icons {
                Vec::new()
            } else {
                self.registry
                    .custom_tools()
                    .filter(|(id, tool)| {
                        tool.category.as_deref() == Some(category)
                            && self.registry.custom_availability(id).visible
                            && matches(self.registry.custom_name(id))
                    })
                    .collect()
            };
            if tools.is_empty() && custom.is_empty() {
                continue;
            }

            let selected_custom = custom
                .iter()
                .copied()
                .find(|(id, _)| self.state.sel_custom_tool.as_deref() == Some(*id));
            let display_custom = selected_custom.or_else(|| {
                if tools.is_empty() {
                    custom.first().copied()
                } else {
                    None
                }
            });
            let display_tool = self
                .state
                .sel_builtin()
                .filter(|tool| tools.contains(tool))
                .or_else(|| {
                    self.state
                        .category_last_tool
                        .get(category)
                        .copied()
                        .filter(|tool| tools.contains(tool))
                })
                .or_else(|| tools.first().copied());
            let (tool_icon, tooltip) = if is_icons {
                (&embedded_icons::EMOJI_ICON, category)
            } else if let Some((id, tool)) = display_custom {
                (
                    tool.icon
                        .as_ref()
                        .unwrap_or(icons::get_icon(DrawingToolType::Polyline)),
                    self.registry.custom_name(id),
                )
            } else {
                (
                    display_tool
                        .map(icons::get_icon)
                        .unwrap_or(&embedded_icons::EMOJI_ICON),
                    display_tool
                        .as_ref()
                        .map(|tool| tool.as_str())
                        .unwrap_or(category),
                )
            };
            let has_sel = selected_custom.is_some()
                || self
                    .state
                    .sel_builtin()
                    .is_some_and(|tool| tools.contains(&tool));

            // Simple button without arrow
            let response = draw_tool_button(ui, tool_icon, tooltip, has_sel);
            self.menu_button(ui, category, &response);
        }

        action
    }

    /// Render bottom tools section
    fn render_bottom_tools(
        &mut self,
        ui: &mut Ui,
        mut action: DrawingToolbarAction,
    ) -> DrawingToolbarAction {
        let width = self.config.width;

        // Measure tool
        let measure_active = self.state.sel_tool == Some(DrawingToolType::Measure);
        let measure = self.registry.availability(DrawingToolType::Measure);
        if measure.visible
            && let Some(a) = MeasureButton::show_available(ui, measure_active, measure.enabled)
        {
            // `select_tool` ignores a disabled tool, so a refused click selects nothing.
            self.select_tool(DrawingToolType::Measure);
            action = a;
        }

        // Zoom In
        if let Some(a) = ZoomInButton::show(ui, self.state.zoom_mode_active) {
            self.state.zoom_mode_active = !self.state.zoom_mode_active;
            action = a;
        }

        // Zoom Out (only if history)
        if self.state.has_zoom_history
            && let Some(a) = ZoomOutButton::show(ui)
        {
            action = a;
        }

        // Separator
        draw_separator_styled(ui, width);

        // Magnet: a click switches snapping, a secondary click opens the strength menu.
        let response = MagnetButton::show(ui, self.state.magnet_mode);
        self.magnet_rect = ui.is_rect_visible(response.rect).then_some(response.rect);
        if response.clicked() {
            self.state.magnet_mode = !self.state.magnet_mode;
            self.magnet_hint_open |= self.state.magnet_mode;
            action = DrawingToolbarAction::ToggleMagnet;
        }
        if response.secondary_clicked() {
            self.toggle_category(ui.ctx(), "Magnet", response.rect);
        }
        if self.state.expanded_category.as_deref() == Some("Magnet") {
            self.expanded_category_rect = Some(response.rect);
        }

        // Keep Drawing
        if let Some(a) = StayInDrawingButton::show(ui, self.state.stay_in_drawing_mode) {
            self.state.stay_in_drawing_mode = !self.state.stay_in_drawing_mode;
            action = a;
        }

        // Lock All Drawings
        if let Some(a) = LockButton::show(ui, self.state.lock_all) {
            self.state.lock_all = !self.state.lock_all;
            action = a;
        }

        // Hide dropdown
        let response = HideMenu::show(ui);
        self.menu_button(ui, "Hide", &response);

        // Favourite tools strip
        let strip_shown = self.state.floating_visible
            && (!self.state.favorites.is_empty()
                || !self.state.cursor_favorites.is_empty()
                || !self.state.custom_favorites.is_empty());
        if FavoritesButton::show(ui, strip_shown) {
            self.state.floating_visible = !strip_shown;
        }

        // Separator
        draw_separator_styled(ui, width);

        // Remove dropdown
        let response = RemoveMenu::show(ui);
        self.menu_button(ui, "Remove", &response);

        action
    }

    /// Open the flyout `category` beside `rect`, or close it when it is the open one.
    fn toggle_category(&mut self, ctx: &egui::Context, category: &str, rect: Rect) {
        if self.state.expanded_category.as_deref() == Some(category) {
            self.close_flyout(ctx);
        } else {
            self.state.expanded_category = Some(category.to_string());
            self.expanded_category_rect = Some(rect);
            Popup::open_id(ctx, flyout_id(category));
        }
    }

    fn close_flyout(&mut self, ctx: &egui::Context) {
        if let Some(category) = self.state.expanded_category.take() {
            Popup::close_id(ctx, flyout_id(&category));
        }
        self.expanded_category_rect = None;
    }

    /// Show the flyout of `category`, apply what the user picked in it to the toolbar state and
    /// return the action for the host.
    fn draw_submenu(&mut self, ui: &mut Ui, category: &str) -> Option<DrawingToolbarAction> {
        let anchor = self.expanded_category_rect?;
        let ctx = ui.ctx().clone();
        ctx.data_mut(|d| {
            d.insert_temp(
                CursorStateData::id(),
                CursorStateData {
                    current_cursor: self.state.current_cursor_type,
                    eraser_mode: self.state.eraser_mode_enabled,
                    values_tooltip: self.state.values_tooltip_on_long_press,
                    close_snap: self.state.crosshair_close_snap,
                },
            );
        });

        let trading = !self.hidden.contains(&Control::Trading);
        let starred = self.state.favorites.len()
            + self.state.cursor_favorites.len()
            + self.state.custom_favorites.len();
        let state = &mut self.state;
        let registry = &self.registry;
        let action = show_flyout(ui, category, anchor, |ui| match category {
            "Magnet" => MagnetButton::show_submenu(
                ui,
                state.magnet_mode,
                state.magnet_type,
                state.snap_to_indicators,
            ),
            "Hide" => HideMenu::show_submenu(ui, trading, state),
            "Remove" => RemoveMenu::show_submenu(ui, state),
            "Icons/Emojis" => state.glyph_picker.show(ui, registry),
            _ => {
                let action = if category == "Cursors" {
                    CursorsCategory.render_with_favorites(ui, &mut state.cursor_favorites)
                } else {
                    render_registered_tool_submenu(
                        ui,
                        Some(category),
                        data::get_category_sections(category),
                        state,
                        registry,
                    )
                };
                (action != DrawingToolbarAction::None).then_some(action)
            }
        })
        .flatten();
        // Starring a tool shows the strip it joins.
        if self.state.favorites.len()
            + self.state.cursor_favorites.len()
            + self.state.custom_favorites.len()
            > starred
        {
            self.state.floating_visible = true;
        }

        // Escape and a click outside close the flyout through egui's popup state.
        if !Popup::is_id_open(&ctx, flyout_id(category)) {
            self.state.expanded_category = None;
            self.expanded_category_rect = None;
        }
        let action = self.apply_pick(action?);
        // A tool picked while keeping the drawing mode on leaves the flyout open for the next one.
        let keeps_open = matches!(
            action,
            Some(DrawingToolbarAction::SelectTool(_) | DrawingToolbarAction::SelectCustomTool(_))
        ) && self.state.stay_in_drawing_mode;
        if !keeps_open {
            self.close_flyout(&ctx);
        }
        action
    }

    /// Mirror a pick from a flyout in the toolbar state. Returns the action for the host, or
    /// `None` when the pick has no effect to report.
    fn apply_pick(&mut self, action: DrawingToolbarAction) -> Option<DrawingToolbarAction> {
        use DrawingToolbarAction as A;
        if let A::SelectCustomTool(id) = &action {
            if self.registry.get(id).is_none() || !self.registry.custom_availability(id).enabled {
                return None;
            }
            self.select_custom_tool(id);
            return Some(action);
        }
        let tool = match &action {
            A::SelectTool(tool) => Some(*tool),
            A::InsertEmoji { .. } => Some(DrawingToolType::FontIcon),
            A::InsertGlyph { icon_name, .. } => Some(if icon_name.starts_with("sticker:") {
                DrawingToolType::Sticker
            } else {
                DrawingToolType::FontIcon
            }),
            _ => None,
        };
        if tool.is_some_and(|tool| !self.registry.availability(tool).enabled) {
            return None;
        }
        match &action {
            A::SelectTool(tool) => self.select_tool(*tool),
            A::SetCursorType(cursor) => {
                self.clear_selection();
                self.state.current_cursor_type = *cursor;
                self.state.eraser_mode_enabled = false;
            }
            A::ToggleEraserMode => {
                self.clear_selection();
                self.state.eraser_mode_enabled = !self.state.eraser_mode_enabled;
            }
            A::ToggleValuesTooltip => {
                self.state.values_tooltip_on_long_press = !self.state.values_tooltip_on_long_press;
            }
            A::SetSnapToIndicators(enabled) => self.state.snap_to_indicators = *enabled,
            A::SetCrosshairCloseSnap(enabled) => self.state.crosshair_close_snap = *enabled,
            A::SetMagnetType(kind) => {
                self.state.magnet_type = *kind;
                self.state.magnet_mode = true;
                self.magnet_hint_open = true;
            }
            // "Off" while the magnet is already off changes nothing, and the host's toggle would
            // switch it on.
            A::ToggleMagnet if !self.state.magnet_mode => return None,
            A::ToggleMagnet => self.state.magnet_mode = false,
            A::SetToolbarVisible(visible) => self.state.preferences.hidden = !visible,
            A::SetLockedDrawingRemoval(include) => {
                self.state.preferences.remove_locked = Some(*include);
            }
            A::HideAllDrawings => self.state.hide_drawings = !self.state.hide_drawings,
            A::HideAllIndicators => self.state.hide_indicators = !self.state.hide_indicators,
            A::HideAllPoss => self.state.hide_positions = !self.state.hide_positions,
            A::HideAllOrders => self.state.hide_orders = !self.state.hide_orders,
            A::HideAllExecutions => self.state.hide_executions = !self.state.hide_executions,
            A::HideAll => {
                let state = &mut self.state;
                let trading = !self.hidden.contains(&Control::Trading);
                let hidden = !state.all_hidden(trading);
                state.hide_drawings = hidden;
                state.hide_indicators = hidden;
                if trading {
                    state.hide_positions = hidden;
                    state.hide_orders = hidden;
                    state.hide_executions = hidden;
                }
            }
            A::InsertEmoji { .. } => self.select_tool(DrawingToolType::FontIcon),
            A::InsertGlyph { icon_name, .. } => {
                self.select_tool(if icon_name.starts_with("sticker:") {
                    DrawingToolType::Sticker
                } else {
                    DrawingToolType::FontIcon
                })
            }
            A::OpenTemplateMenu => {
                // "Save as template" closes the menu and opens the name dialog.
                self.state.show_template_name_input = true;
                self.state.template_name_input.clear();
                return None;
            }
            _ => {}
        }
        Some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Key, Modifiers, Pos2, RawInput};

    fn label(shapes: &[egui::Shape], value: &str) -> Option<Rect> {
        shapes.iter().find_map(|s| match s {
            egui::Shape::Text(t) if t.galley.job.text == value => Some(t.visual_bounding_rect()),
            _ => None,
        })
    }

    /// Stars keep cursor picks separate from drawing picks and do not change the active mode.
    #[test]
    fn cursor_stars_keep_the_menu_open_and_strip_picks_report_modes() {
        use egui::accesskit::{Role, Toggled};
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let theme = crate::theme::Theme::light();
        for cursor in CursorType::all() {
            let mut toolbar = DrawingToolbar::new();
            toolbar.select_tool(DrawingToolType::TrendLine);
            let theme = theme.clone();
            let mut harness = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &theme);
                })
                .build_ui_state(
                    |ui, state: &mut (DrawingToolbar, DrawingToolbarAction)| {
                        let action = state.0.show_with_action(ui);
                        if action != DrawingToolbarAction::None {
                            state.1 = action;
                        }
                    },
                    (toolbar, DrawingToolbarAction::None),
                );
            harness.run();
            harness.get_by_role_and_label(Role::Button, "Arrow").click();
            harness.run();
            let name = format!("Favourite {}", cursor.name());
            harness
                .get_by_role_and_label(Role::RadioButton, cursor.name())
                .hover();
            harness.run();
            // This target is absent on the old cursor menu.
            let star = harness.get_by_role_and_label(Role::Button, &name);
            assert_ne!(star.accesskit_node().toggled(), Some(Toggled::True));
            star.focus();
            harness.run();
            harness.key_press(egui::Key::Space);
            harness.run();
            assert_eq!(harness.state().1, DrawingToolbarAction::None);
            assert_eq!(
                harness.state().0.state.sel_tool,
                Some(DrawingToolType::TrendLine)
            );
            assert_eq!(
                harness.state().0.state.current_cursor_type,
                CursorType::Arrow
            );
            assert_eq!(
                harness
                    .get_by_role_and_label(Role::Button, &name)
                    .accesskit_node()
                    .toggled(),
                Some(Toggled::True)
            );
            // Unstarring keeps the flyout open too, then the same target can star it again.
            for selected in [false, true] {
                harness.get_by_role_and_label(Role::Button, &name).click();
                harness.run();
                assert_eq!(
                    harness
                        .get_by_role_and_label(Role::Button, &name)
                        .accesskit_node()
                        .toggled(),
                    Some(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                );
            }
            harness.key_press(egui::Key::Escape);
            harness.run();
            assert!(
                harness
                    .query_by_role_and_label(Role::Button, &name)
                    .is_none()
            );
            let pick = harness
                .query_all_by_role_and_label(Role::Button, cursor.name())
                .last()
                .unwrap();
            pick.click();
            harness.run();
            let expected = if *cursor == CursorType::Eraser {
                DrawingToolbarAction::ToggleEraserMode
            } else {
                DrawingToolbarAction::SetCursorType(*cursor)
            };
            assert_eq!(harness.state().1, expected);
            assert_eq!(harness.state().0.state.sel_tool, None);
        }
    }

    /// A separately placed strip offers only picks its API can report to a synchronising host.
    #[test]
    fn show_floating_offers_only_picks_it_reports() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};

        for with_action in [false, true] {
            for has_tool in [false, true] {
                let mut toolbar = DrawingToolbar::new();
                toolbar.state.cursor_favorites = vec![CursorType::Dot];
                if has_tool {
                    toolbar.state.favorites = vec![DrawingToolType::TrendLine];
                }
                let domain = toolbar.get_domain_state();
                let mut harness = Harness::builder()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_context_setup(egui_extras::install_image_loaders)
                    .build_ui_state(
                        move |ui,
                              state: &mut (
                            DrawingToolbar,
                            DrawingToolbarDomainState,
                            Option<DrawingToolbarAction>,
                        )| {
                            state.0.sync_from_domain_state(&state.1);
                            let pick = if with_action {
                                state
                                    .0
                                    .show_floating_with_action(ui, egui::pos2(20.0, 20.0))
                            } else {
                                state
                                    .0
                                    .show_floating(ui, egui::pos2(20.0, 20.0))
                                    .map(DrawingToolbarAction::SelectTool)
                            };
                            if let Some(pick) = pick {
                                state.1 = state.0.get_domain_state();
                                state.2 = Some(pick);
                            }
                        },
                        (toolbar, domain, None),
                    );
                harness.run();
                assert_eq!(
                    harness
                        .query_by_role_and_label(Role::Button, "Dot")
                        .is_some(),
                    with_action,
                    "cursor button with action API {with_action}, drawing favourite {has_tool}"
                );
                assert_eq!(
                    harness
                        .query_by_role_and_label(Role::Button, "Move favorite tools")
                        .is_some(),
                    with_action || has_tool,
                    "the strip must hide when this API has no reportable picks"
                );
                if with_action {
                    harness.get_by_role_and_label(Role::Button, "Dot").click();
                    harness.run();
                    assert_eq!(
                        harness.state().2,
                        Some(DrawingToolbarAction::SetCursorType(CursorType::Dot))
                    );
                }
                if has_tool {
                    harness
                        .get_by_role_and_label(Role::Button, "Trend Line")
                        .click();
                    harness.run();
                    assert_eq!(
                        harness.state().2,
                        Some(DrawingToolbarAction::SelectTool(DrawingToolType::TrendLine))
                    );
                    assert_eq!(harness.state().1.sel_tool, Some(DrawingToolType::TrendLine));
                }
                harness.run();
                assert_eq!(
                    harness.state().0.state.current_cursor_type,
                    if with_action {
                        CursorType::Dot
                    } else {
                        CursorType::Arrow
                    }
                );
                assert_eq!(
                    harness.state().1.current_cursor_type,
                    harness.state().0.state.current_cursor_type
                );
            }
        }
    }

    /// Registered tools join category search, report their ids, start construction and keep
    /// favourites; hidden tools stay out and disabled tools report clicks without selection.
    #[test]
    fn registered_tools_join_their_category_search_and_strip() {
        use crate::drawings::{DrawingManager, ToolAvailability};
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let mut toolbar = DrawingToolbar::new();
        for (id, name) in [
            ("midpoint", "Midpoint"),
            ("off", "Off tool"),
            ("hidden", "Hidden tool"),
        ] {
            let mut tool = crate::drawings::registry::tests::midpoint();
            tool.name = name.into();
            tool.category = Some("Lines".into());
            tool.icon = Some(crate::icons::icons::TREND_LINE);
            toolbar.registry.register(id, tool).unwrap();
        }
        toolbar.registry.set_custom_availability(
            "off",
            ToolAvailability {
                visible: true,
                enabled: false,
            },
        );
        toolbar.registry.set_custom_availability(
            "hidden",
            ToolAvailability {
                visible: false,
                enabled: true,
            },
        );
        toolbar.state.search_query = "mid".into();
        toolbar.state.floating_visible = false;
        type State = (DrawingToolbar, Vec<DrawingToolbarAction>);
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .with_step_dt(1.0 / 60.0)
            .with_context_setup(|ctx| {
                egui_extras::install_image_loaders(ctx);
                crate::theme::apply_to_egui(ctx, &crate::theme::Theme::light());
            })
            .build_ui_state(
                |ui, state: &mut State| {
                    let action = state.0.show_with_action(ui);
                    if action != DrawingToolbarAction::None {
                        state.1.push(action);
                    }
                },
                (toolbar, Vec::new()),
            );
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(Role::Button, "Midpoint")
                .is_some()
        );
        assert!(
            harness
                .query_by_role_and_label(Role::Button, "Trend Line")
                .is_none()
        );
        assert!(
            harness
                .query_by_role_and_label(Role::Button, "Hidden tool")
                .is_none()
        );
        harness.state_mut().0.state.search_query.clear();
        harness.run();
        harness
            .get_by_role_and_label(Role::Button, "Trend Line")
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::MenuItem, "Midpoint")
            .click();
        harness.run();
        assert_eq!(
            harness.state().1.last(),
            Some(&DrawingToolbarAction::SelectCustomTool("midpoint".into()))
        );
        let toolbar = &harness.state().0;
        assert_eq!(toolbar.state.sel_custom_tool.as_deref(), Some("midpoint"));
        assert_eq!(toolbar.state.sel_tool, Some(DrawingToolType::Polyline));
        assert_eq!(
            toolbar.state.custom_recent.front().map(String::as_str),
            Some("midpoint")
        );
        let domain = toolbar.get_domain_state();
        let mut synced = DrawingToolbar::new();
        synced.sync_from_domain_state(&domain);
        assert_eq!(synced.state.sel_custom_tool, toolbar.state.sel_custom_tool);
        assert_eq!(synced.state.sel_builtin(), None);
        let mut manager = DrawingManager::new();
        manager.registry = toolbar.registry.clone();
        manager.set_custom_tool("midpoint").unwrap();
        manager.start_drawing_with_coords(
            DrawingToolType::Polyline,
            egui::pos2(10., 10.),
            |x| x,
            f64::from,
        );
        assert_eq!(
            manager.curr_drawing().unwrap().custom_tool.as_deref(),
            Some("midpoint")
        );
        assert_eq!(
            manager.set_custom_tool("off"),
            Err("Drawing tool is disabled")
        );
        assert_eq!(manager.active_custom_tool(), Some("midpoint"));
        // Creation checks again if the host disables a tool after it was selected.
        manager.cancel_curr_drawing();
        manager.registry.set_custom_availability(
            "midpoint",
            ToolAvailability {
                visible: true,
                enabled: false,
            },
        );
        manager.start_drawing_with_coords(
            DrawingToolType::Polyline,
            egui::pos2(10., 10.),
            |x| x,
            f64::from,
        );
        assert!(manager.curr_drawing().is_none());
        let mut drawing = crate::drawings::Drawing::custom("midpoint");
        drawing.chart_points = vec![
            crate::drawings::ChartPoint::new(0., 1.),
            crate::drawings::ChartPoint::new(1., 2.),
        ];
        assert_eq!(
            manager.add_drawing(drawing.clone()),
            Err("Drawing tool is disabled")
        );
        manager.paste_drawings(&[drawing]);
        assert!(manager.drawings.is_empty());

        harness
            .get_by_role_and_label(Role::Button, "Midpoint")
            .click();
        harness.run();
        assert!(
            harness
                .query_by_role_and_label(Role::MenuItem, "Hidden tool")
                .is_none()
        );
        let off = harness.get_by_role_and_label(Role::MenuItem, "Off tool");
        assert!(off.accesskit_node().is_disabled());
        off.click();
        harness.run();
        assert_eq!(
            harness.state().1.last(),
            Some(&DrawingToolbarAction::CustomToolUnavailable("off".into()))
        );
        assert_eq!(
            harness.state().0.state.sel_custom_tool.as_deref(),
            Some("midpoint")
        );
        harness
            .get_by_role_and_label(Role::Button, "Midpoint")
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::MenuItem, "Midpoint")
            .hover();
        harness.run();
        harness
            .get_by_role_and_label(Role::Button, "Favourite Midpoint")
            .click();
        harness.run();
        assert_eq!(harness.state().0.state.custom_favorites, ["midpoint"]);
        assert!(harness.state().0.state.floating_visible);
        harness.key_press(egui::Key::Escape);
        harness.run();
        harness
            .query_all_by_role_and_label(Role::Button, "Midpoint")
            .last()
            .unwrap()
            .click();
        harness.run();
        assert_eq!(
            harness.state().1.last(),
            Some(&DrawingToolbarAction::SelectCustomTool("midpoint".into()))
        );
        // A built-in pick clears the registered identity and its polyline highlight.
        harness
            .state_mut()
            .0
            .apply_pick(DrawingToolbarAction::SelectTool(DrawingToolType::TrendLine));
        assert_eq!(harness.state().0.state.sel_custom_tool, None);
    }

    /// Tools the host disabled look disabled in the strip, a tool flyout, the Icons/Emojis
    /// flyout and the Measure button, and report their clicks without selecting anything.
    #[test]
    fn disabled_tools_look_disabled_and_report_their_clicks() {
        use DrawingToolType::{FontIcon, HorizontalLine, HorizontalRay, Measure, Ray};
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        type State = (DrawingToolbar, Vec<DrawingToolbarAction>);
        /// The picker to open first, the entry of a disabled tool, the tool, and an enabled
        /// entry beside it.
        type Row = (
            Option<&'static str>,
            (Role, &'static str),
            DrawingToolType,
            Option<(Role, &'static str)>,
        );

        fn harness() -> Harness<'static, State> {
            let mut toolbar = DrawingToolbar::new();
            toolbar.state.favorites = vec![HorizontalLine, Ray];
            for tool in [HorizontalLine, Measure, FontIcon] {
                toolbar.registry.set_availability(
                    tool,
                    crate::drawings::ToolAvailability {
                        visible: true,
                        enabled: false,
                    },
                );
            }
            let theme = crate::theme::Theme::light();
            let mut harness = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                // The Icons/Emojis flyout lists Unicode emoji that the test fonts cannot draw.
                .allow_missing_glyphs()
                .with_context_setup(move |ctx| {
                    egui_extras::install_image_loaders(ctx);
                    crate::theme::apply_to_egui(ctx, &theme);
                })
                .build_ui_state(
                    |ui, state: &mut State| {
                        let action = state.0.show_with_action(ui);
                        if action != DrawingToolbarAction::None {
                            state.1.push(action);
                        }
                    },
                    (toolbar, Vec::new()),
                );
            harness.run();
            harness
        }

        /// The strongest alpha painted inside an entry, inset past its antialiased edge and
        /// short of a flyout row's star, which stays operable at full strength.
        fn alpha(harness: &Harness<'_, State>, role: Role, label: &str) -> Option<u8> {
            let mut rect = harness.get_by_role_and_label(role, label).rect();
            let star = format!("Favourite {label}");
            if let Some(star) = harness.query_by_role_and_label(Role::Button, &star) {
                rect.max.x = star.rect().min.x;
            }
            let rect = rect.shrink(2.0);
            let output = harness.output();
            harness
                .ctx
                .tessellate(output.shapes.clone(), output.pixels_per_point)
                .into_iter()
                .filter_map(|clipped| match clipped.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => Some(mesh),
                    egui::epaint::Primitive::Callback(_) => None,
                })
                .flat_map(|mesh| mesh.vertices)
                .filter(|vertex| rect.contains(vertex.pos))
                .map(|vertex| vertex.color.a())
                .max()
        }

        let rows: [Row; 4] = [
            (
                None,
                (Role::Button, "Horizontal Line"),
                HorizontalLine,
                Some((Role::Button, "Ray")),
            ),
            (
                Some("Trend Line"),
                (Role::MenuItem, "Horizontal Line"),
                HorizontalLine,
                Some((Role::MenuItem, "Horizontal Ray")),
            ),
            (
                None,
                (Role::Button, "Measure"),
                Measure,
                Some((Role::Button, "Zoom in")),
            ),
            (
                Some("Icons/Emojis"),
                (Role::Button, "Arrow up"),
                FontIcon,
                None,
            ),
        ];
        for (open, (role, label), tool, neighbour) in rows {
            let mut harness = harness();
            if let Some(open) = open {
                harness.get_by_role_and_label(Role::Button, open).click();
                harness.run();
            }
            // Away from every entry, so none draws hover feedback or a tooltip.
            harness.hover_at(egui::pos2(1430.0, 890.0));
            harness.run();
            let node = harness.get_by_role_and_label(role, label);
            assert!(
                node.accesskit_node().is_disabled(),
                "{label} is announced disabled"
            );
            // Opaque ink times `Visuals::disabled_alpha` (0.5), rounded as egui rounds it.
            assert_eq!(
                alpha(&harness, role, label),
                Some(128),
                "{label} is drawn disabled"
            );
            if let Some((role, label)) = neighbour {
                let node = harness.get_by_role_and_label(role, label);
                assert!(!node.accesskit_node().is_disabled(), "{label} is enabled");
                assert_eq!(
                    alpha(&harness, role, label),
                    Some(255),
                    "{label} is drawn enabled"
                );
            }
            harness.get_by_role_and_label(role, label).click();
            harness.run();
            assert_eq!(
                harness.state().1,
                [DrawingToolbarAction::ToolUnavailable(tool)],
                "{label}"
            );
            assert_eq!(harness.state().0.state.sel_tool, None, "{label}");
        }

        // The star of a disabled row still edits the favourites, and an enabled row still picks.
        let mut harness = harness();
        harness
            .get_by_role_and_label(Role::Button, "Trend Line")
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::Button, "Favourite Horizontal Line")
            .click();
        harness.run();
        assert_eq!(harness.state().0.state.favorites, [Ray]);
        harness
            .get_by_role_and_label(Role::MenuItem, "Horizontal Ray")
            .click();
        harness.run();
        assert_eq!(
            harness.state().1,
            [DrawingToolbarAction::SelectTool(HorizontalRay)]
        );
        assert_eq!(harness.state().0.state.sel_tool, Some(HorizontalRay));
    }

    /// The floating strip lists the favorite tools as they change, stays where it was first put
    /// and where the host moves it, and hides until shown again.
    #[test]
    fn floating_strip_follows_favorites_and_keeps_position_and_visibility() {
        let ctx = Context::default();
        let id = Id::NULL.with("floating_drawing_toolbar");
        let mut toolbar = DrawingToolbar::new();
        toolbar.state.favorites = vec![
            DrawingToolType::TrendLine,
            DrawingToolType::HorizontalLine,
            DrawingToolType::FibonacciRetracement,
        ];
        let frame = |toolbar: &mut DrawingToolbar, at: Pos2| {
            ctx.run_ui(RawInput::default(), |ui| {
                toolbar.show_floating(ui, at);
            })
            .drop_without_applying_deltas();
            ctx.memory(|memory| memory.area_rect(id))
        };
        let three = frame(&mut toolbar, Pos2::new(20.0, 30.0)).unwrap();
        assert_eq!(three.min, Pos2::new(20.0, 30.0));
        toolbar.state.favorites.pop();
        let two = frame(&mut toolbar, Pos2::new(300.0, 300.0)).unwrap();
        assert!(
            two.width() < three.width() - 20.0,
            "{two:?} after unstarring from {three:?}"
        );
        assert_eq!(two.min, three.min, "the strip stays where it was put");
        assert_eq!(toolbar.state.floating_pos, Some(three.min));
        toolbar.state.floating_visible = false;
        let before = ctx.memory(|memory| memory.area_rect(id));
        frame(&mut toolbar, Pos2::ZERO);
        assert_eq!(ctx.memory(|memory| memory.area_rect(id)), before);
    }

    /// The flyout searches all families, emits the picked glyph and shows session recents first.
    #[test]
    fn glyph_flyout_searches_places_and_shows_recents() {
        type Frame = (
            Option<DrawingToolbarAction>,
            Vec<egui::Shape>,
            Vec<(String, egui::accesskit::Rect)>,
        );
        fn frame(
            toolbar: &mut DrawingToolbar,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> Frame {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = toolbar.draw_submenu(ui, "Icons/Emojis");
                },
            );
            let shapes = output.shapes.iter().map(|s| s.shape.clone()).collect();
            let cells = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
                .filter_map(|(_, node)| Some((node.label()?.to_owned(), node.bounds()?)))
                .collect();
            output.drop_without_applying_deltas();
            (action, shapes, cells)
        }
        fn click(
            toolbar: &mut DrawingToolbar,
            ctx: &egui::Context,
            at: Pos2,
        ) -> Option<DrawingToolbarAction> {
            frame(toolbar, ctx, vec![egui::Event::PointerMoved(at)]);
            frame(
                toolbar,
                ctx,
                [true, false]
                    .map(|pressed| egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    })
                    .to_vec(),
            )
            .0
        }
        for dark in [false, true] {
            for (width, height) in [(240.0, 320.0), (320.0, 400.0), (1440.0, 900.0)] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                l10n::set_translator(&ctx, |english| (english == "Star").then(|| "Etoile".into()));
                let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height));
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |_| {},
                )
                .drop_without_applying_deltas();
                let mut toolbar = DrawingToolbar::new();
                toolbar.state.glyph_picker.size = 48.0;
                let anchor = Rect::from_min_size(Pos2::new(10., 100.), Vec2::splat(40.));
                let mut previous = "Search icons, emoji and stickers";
                // Icons and emoji take the picker size, stickers their own 110 px default.
                #[allow(unused_mut)]
                let mut rows = vec![
                    ("star", "icon:star", 48.0),
                    ("etoile", "icon:star", 48.0),
                    ("solid arrow up", "icon:solid-arrow-up", 48.0),
                    ("euro", "icon:solid-euro", 48.0),
                    ("thumbs", "icon:solid-thumbs-up", 48.0),
                    ("leaf", "icon:solid-leaf", 48.0),
                    ("bell", "icon:solid-bell", 48.0),
                    ("flag", "icon:solid-flag", 48.0),
                    // Without the colour set the test's fonts draw no emoji; the smiley is artwork.
                    if cfg!(feature = "color-emoji") {
                        ("grinning", "😀", 48.0)
                    } else {
                        ("slightly smiling", "🙂", 48.0)
                    },
                    ("idea", "sticker:idea", 110.0),
                    ("", "sticker:idea", 110.0),
                ];
                // The full set: a flag and an Emoji 18.0 food, each in its category and in colour.
                #[cfg(feature = "color-emoji")]
                rows.splice(
                    9..9,
                    [
                        ("flag: france", "\u{1f1eb}\u{1f1f7}", 48.0),
                        ("pickle", "\u{1fadd}", 48.0),
                    ],
                );
                for (query, glyph, size) in rows {
                    toolbar.toggle_category(&ctx, "Icons/Emojis", anchor);
                    frame(&mut toolbar, &ctx, vec![]);
                    let (_, shapes, _) = frame(&mut toolbar, &ctx, vec![]);
                    if previous != "Search icons, emoji and stickers" {
                        assert!(
                            label(&shapes, "Recent").is_some(),
                            "no recent for {previous}"
                        );
                    }
                    let input =
                        label(&shapes, previous).expect("the flyout must have a search field");
                    assert!(
                        screen.contains_rect(input),
                        "search field outside {screen:?}: {input:?}"
                    );
                    click(&mut toolbar, &ctx, input.center());
                    let modifiers = Modifiers {
                        ctrl: true,
                        command: true,
                        ..Modifiers::NONE
                    };
                    frame(
                        &mut toolbar,
                        &ctx,
                        [true, false]
                            .map(|pressed| egui::Event::Key {
                                key: Key::A,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers,
                            })
                            .to_vec(),
                    );
                    frame(&mut toolbar, &ctx, vec![egui::Event::Text(query.into())]);
                    if query.is_empty() {
                        frame(
                            &mut toolbar,
                            &ctx,
                            [true, false]
                                .map(|pressed| egui::Event::Key {
                                    key: Key::Backspace,
                                    physical_key: None,
                                    pressed,
                                    repeat: false,
                                    modifiers: Modifiers::NONE,
                                })
                                .to_vec(),
                        );
                    }
                    let (_, shapes, _) = frame(&mut toolbar, &ctx, vec![]);
                    if query == "star" {
                        assert!(label(&shapes, "Icons: Symbols and flags").is_some());
                        // The full set has more stars; its first star category is the one on screen.
                        #[cfg(feature = "color-emoji")]
                        assert!(label(&shapes, "Emoji: smileys and emotion").is_some());
                        assert!(label(&shapes, "Emoji: faces").is_none());
                    }
                    #[cfg(feature = "color-emoji")]
                    if let Some(category) = match query {
                        "flag: france" => Some("Emoji: flags"),
                        "pickle" => Some("Emoji: food and drink"),
                        _ => None,
                    } {
                        assert!(label(&shapes, category).is_some(), "{query}: no {category}");
                        assert!(
                            shapes.iter().any(|s| matches!(s, egui::Shape::Text(t)
                                if t.galley.job.text == glyph
                                    && t.galley.rows.iter().any(|r| r.glyphs.iter().any(|g| g.is_color)))),
                            "{query}: {glyph} is not drawn in colour"
                        );
                    }
                    if query.is_empty() {
                        assert!(
                            label(&shapes, "Recent").unwrap().top()
                                < label(&shapes, "Icons: Arrows").unwrap().top()
                        );
                    }
                    let (_, _, cells) = frame(&mut toolbar, &ctx, vec![]);
                    let new = match query {
                        "solid arrow up" => Some(("Solid arrow up", "Icons: Arrows")),
                        "euro" => Some(("Euro", "Icons: Currency")),
                        "thumbs" => Some(("Thumbs up (solid)", "Icons: Gestures and smileys")),
                        "leaf" => Some(("Leaf", "Icons: Nature")),
                        "bell" => Some(("Bell", "Icons: Objects")),
                        "flag" => Some(("Flag (solid)", "Icons: Symbols and flags")),
                        _ => None,
                    };
                    let cell = if let Some((name, category)) = new {
                        assert!(label(&shapes, category).is_some(), "{query}: {category}");
                        let (_, r) = cells
                            .iter()
                            .find(|(label, _)| label == name)
                            .unwrap_or_else(|| panic!("missing {name}"));
                        Pos2::new((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.)
                    } else {
                        shapes
                            .iter()
                            .find_map(|s| match s {
                                egui::Shape::Rect(r) if r.rect.size() == Vec2::splat(40.0) => {
                                    Some(r.rect.center())
                                }
                                _ => None,
                            })
                            .unwrap()
                    };
                    assert!(
                        screen.contains(cell),
                        "first glyph outside {screen:?}: {cell:?}"
                    );
                    let action = click(&mut toolbar, &ctx, cell);
                    assert_eq!(
                        action,
                        Some(DrawingToolbarAction::InsertGlyph {
                            icon_name: glyph,
                            size
                        })
                    );
                    previous = query;
                }
            }
        }
    }

    /// Host snapshots restore modes, clear conflicting zoom and retain menus and tool history.
    #[test]
    fn domain_snapshots_restore_magnet_cursor_and_eraser_modes() {
        for (magnet, cursor, eraser, tool, zoom) in [
            (
                MagnetType::Weak,
                CursorType::Arrow,
                false,
                Some(DrawingToolType::HorizontalLine),
                false,
            ),
            (MagnetType::Strong, CursorType::Dot, false, None, false),
            (MagnetType::Strong, CursorType::Arrow, true, None, false),
            (MagnetType::Strong, CursorType::Arrow, false, None, true),
        ] {
            let mut source = DrawingToolbar::new();
            source.state.magnet_mode = true;
            source.state.magnet_type = magnet;
            source.state.snap_to_indicators = magnet != MagnetType::Weak;
            source.state.current_cursor_type = cursor;
            source.state.eraser_mode_enabled = eraser;
            source.state.sel_tool = tool;
            let mut target = DrawingToolbar::new();
            target.select_tool(DrawingToolType::TrendLine);
            target.clear_selection();
            target.state.zoom_mode_active = true;
            target.state.snap_to_indicators = !source.state.snap_to_indicators;
            target.state.expanded_category = Some("Magnet".into());
            target.sync_from_domain_state(&source.get_domain_state());
            assert_eq!(target.state.magnet_type, magnet);
            assert_eq!(
                target.state.snap_to_indicators,
                source.state.snap_to_indicators
            );
            assert_eq!(target.state.current_cursor_type, cursor);
            assert_eq!(target.state.eraser_mode_enabled, eraser);
            assert!(target.state.magnet_mode);
            assert_eq!(target.state.sel_tool, tool);
            assert_eq!(target.state.zoom_mode_active, zoom);
            assert_eq!(target.state.expanded_category.as_deref(), Some("Magnet"));
            assert_eq!(
                target.state.recent.front(),
                Some(&DrawingToolType::TrendLine)
            );
        }
    }

    /// Cursor, eraser and drawing picks leave the previous mode before a host synchronises.
    #[test]
    fn flyout_picks_leave_the_previous_drawing_mode() {
        use DrawingToolType::TrendLine;
        use DrawingToolbarAction::{SelectTool, SetCursorType, ToggleEraserMode};

        let mut toolbar = DrawingToolbar::new();
        toolbar.select_tool(TrendLine);
        for (action, tool, eraser) in [
            (SetCursorType(CursorType::Dot), None, false),
            (SelectTool(TrendLine), Some(TrendLine), false),
            (ToggleEraserMode, None, true),
            (SelectTool(TrendLine), Some(TrendLine), false),
            (ToggleEraserMode, None, true),
            (ToggleEraserMode, None, false),
        ] {
            assert_eq!(toolbar.apply_pick(action.clone()), Some(action));
            assert_eq!(toolbar.state.sel_tool, tool);
            assert_eq!(toolbar.state.eraser_mode_enabled, eraser);
            assert_eq!(toolbar.state.current_cursor_type, CursorType::Dot);
        }
        for enabled in [false, true] {
            let mode = toolbar.state.magnet_type;
            let on = toolbar.state.magnet_mode;
            let action = DrawingToolbarAction::SetSnapToIndicators(enabled);
            assert_eq!(toolbar.apply_pick(action.clone()), Some(action));
            assert_eq!(toolbar.state.snap_to_indicators, enabled);
            assert_eq!(toolbar.state.magnet_type, mode);
            assert_eq!(toolbar.state.magnet_mode, on);
        }
        toolbar.registry.set_availability(
            TrendLine,
            crate::drawings::ToolAvailability {
                visible: false,
                enabled: false,
            },
        );
        assert_eq!(toolbar.apply_pick(SelectTool(TrendLine)), None);
        let ctx = Context::default();
        let output = ctx.run_ui(RawInput::default(), |ui| {
            render_registered_tool_submenu(
                ui,
                None,
                data::get_category_sections("Lines"),
                &mut ToolbarState::default(),
                &toolbar.registry,
            );
        });
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!labels.contains(&TrendLine.as_str()));
        assert!(labels.contains(&DrawingToolType::HorizontalLine.as_str()));
        output.drop_without_applying_deltas();
    }

    /// Primary clicks toggle snapping; secondary clicks expose each strength once.
    #[test]
    fn magnet_click_switches_it_and_secondary_click_opens_the_strengths() {
        use egui::{PointerButton, Pos2, Shape, vec2};
        let ctx = Context::default();
        let mut toolbar = DrawingToolbar::new();
        let frame = |toolbar: &mut DrawingToolbar, events| {
            let mut action = DrawingToolbarAction::None;
            let mut origin = Pos2::ZERO;
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(52.0, 1200.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    origin = ui.cursor().min;
                    action = toolbar.render_toolbar_content(ui);
                },
            )
            .drop_without_applying_deltas();
            (action, origin + vec2(26.0, 437.0))
        };
        let (_, pos) = frame(&mut toolbar, vec![]);
        frame(&mut toolbar, vec![Event::PointerMoved(pos)]);
        for (button, expected_action, expected_on) in [
            (
                PointerButton::Primary,
                DrawingToolbarAction::ToggleMagnet,
                true,
            ),
            (
                PointerButton::Primary,
                DrawingToolbarAction::ToggleMagnet,
                false,
            ),
            (PointerButton::Secondary, DrawingToolbarAction::None, false),
        ] {
            for pressed in [true, false] {
                let (action, _) = frame(
                    &mut toolbar,
                    vec![Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
                if !pressed {
                    assert_eq!(action, expected_action);
                    assert_eq!(toolbar.state.magnet_mode, expected_on);
                }
            }
        }
        assert_eq!(toolbar.state.expanded_category.as_deref(), Some("Magnet"));
        for pass in 0..2 {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 1200.0))),
                    ..Default::default()
                },
                |ui| {
                    toolbar.draw_submenu(ui, "Magnet");
                },
            );
            if pass == 1 {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                for label in ["Weak magnet", "Strong magnet"] {
                    assert_eq!(labels.iter().filter(|&&text| text == label).count(), 1);
                }
                assert!(!labels.contains(&"OHLC magnet"));
            }
            output.drop_without_applying_deltas();
        }
    }

    /// The card follows a switch-on from the toolbar, beside the magnet, never a restored magnet,
    /// and stays away once its button dismissed it.
    #[test]
    fn magnet_card_shows_after_the_first_switch_on_until_dismissed() {
        use egui::{PointerButton, Shape, vec2};
        const EXPLANATION: &str =
            "Drawing points snap to the open, high, low or close of the nearest bar.";
        let ctx = Context::default();
        let frame = |toolbar: &mut DrawingToolbar, events| {
            let mut origin = Pos2::ZERO;
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 1200.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    origin = ui.cursor().min;
                    toolbar.show_with_action(ui);
                },
            );
            let shapes: Vec<_> = output.shapes.iter().map(|s| s.shape.clone()).collect();
            output.drop_without_applying_deltas();
            (shapes, origin)
        };
        // A newly shown area may stay invisible in its first pass, so one more pass follows.
        let click = |toolbar: &mut DrawingToolbar, pos| {
            frame(toolbar, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(
                    toolbar,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
            frame(toolbar, vec![]).0
        };

        // A magnet the host restored switched on brings no card.
        let mut toolbar = DrawingToolbar::new();
        toolbar.sync_from_domain_state(&DrawingToolbarDomainState {
            magnet_mode: true,
            ..toolbar.get_domain_state()
        });
        frame(&mut toolbar, vec![]);
        let (shapes, origin) = frame(&mut toolbar, vec![]);
        assert!(label(&shapes, "Got it").is_none());

        // Off, then on: the card sits right of the 52 x 38 button at (0, 418), past a gap of 4
        // and its margin of 20, and is centred on the button.
        let magnet = origin + vec2(26.0, 437.0);
        let shapes = click(&mut toolbar, magnet);
        assert!(!toolbar.state.magnet_mode);
        assert!(label(&shapes, "Got it").is_none());
        let shapes = click(&mut toolbar, magnet);
        assert!(toolbar.state.magnet_mode);
        let text_pos = shapes.iter().find_map(|s| match s {
            Shape::Text(t) if t.galley.job.text.starts_with(EXPLANATION) => Some(t.pos),
            _ => None,
        });
        let text_pos = text_pos.unwrap();
        assert_eq!(text_pos.x, origin.x + 76.0);
        let got_it = label(&shapes, "Got it").unwrap();
        // The button is 34 high.
        let card_centre = (text_pos.y - 20.0 + got_it.center().y + 17.0 + 20.0) / 2.0;
        assert!((card_centre - magnet.y).abs() <= 1.0);

        // The button dismisses it for good, also for the next switch-on.
        let shapes = click(&mut toolbar, got_it.center());
        assert!(toolbar.state.magnet_hint_dismissed);
        assert!(label(&shapes, "Got it").is_none());
        click(&mut toolbar, magnet);
        let shapes = click(&mut toolbar, magnet);
        assert!(toolbar.state.magnet_mode);
        assert!(label(&shapes, "Got it").is_none());

        // A strength picked from the menu switches the magnet on as well.
        let mut toolbar = DrawingToolbar::new();
        toolbar.apply_pick(DrawingToolbarAction::SetMagnetType(MagnetType::Weak));
        frame(&mut toolbar, vec![]);
        let (shapes, _) = frame(&mut toolbar, vec![]);
        assert!(label(&shapes, "Got it").is_some());

        // Switched off, then restored on by the host, it brings no card.
        toolbar.apply_pick(DrawingToolbarAction::ToggleMagnet);
        frame(&mut toolbar, vec![]);
        toolbar.sync_from_domain_state(&DrawingToolbarDomainState {
            magnet_mode: true,
            ..toolbar.get_domain_state()
        });
        frame(&mut toolbar, vec![]);
        let (shapes, _) = frame(&mut toolbar, vec![]);
        assert!(label(&shapes, "Got it").is_none());
    }

    /// The host loop keeps trading checks and rendered visibility in agreement, including a
    /// settings change before opening the menu and both directions of Hide all.
    #[test]
    fn hide_menu_trading_rows_follow_and_change_the_trading_display() {
        use crate::ui::trading::Trading;
        use egui::accesskit::{Role, Toggled};
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let theme = crate::theme::Theme::light();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(640.0, 1200.0))
            .with_context_setup(move |ctx| {
                egui_extras::install_image_loaders(ctx);
                crate::theme::apply_to_egui(ctx, &theme);
            })
            .build_ui_state(
                |ui, (toolbar, trading): &mut (DrawingToolbar, Trading)| {
                    trading.sync_hide_menu(&mut toolbar.state);
                    let action = toolbar.show_with_action(ui);
                    trading.apply_hide_action(&action, &toolbar.state);
                },
                (DrawingToolbar::new(), Trading::default()),
            );
        harness.state_mut().1.display.show_positions = false;
        harness.run();

        let labels = [
            "Hide drawings",
            "Hide indicators",
            "Hide positions",
            "Hide orders",
            "Hide executions",
            "Hide all",
        ];
        let rows = [
            (
                [false, false, true, false, false, false],
                [false, true, true],
                Some("Hide positions"),
            ),
            ([false; 6], [true; 3], Some("Hide orders")),
            (
                [false, false, false, true, false, false],
                [true, false, true],
                Some("Hide orders"),
            ),
            ([false; 6], [true; 3], Some("Hide executions")),
            (
                [false, false, false, false, true, false],
                [true, true, false],
                Some("Hide all"),
            ),
            ([true; 6], [false; 3], Some("Hide executions")),
            (
                [true, true, true, true, false, false],
                [false, false, true],
                Some("Hide all"),
            ),
            ([true; 6], [false; 3], Some("Hide all")),
            ([false; 6], [true; 3], None),
        ];
        for (checks, display, pick) in rows {
            harness
                .get_by_role_and_label(Role::Button, "Hide objects")
                .click();
            harness.run();
            for (label, checked) in labels.into_iter().zip(checks) {
                assert_eq!(
                    harness
                        .get_by_role_and_label(Role::MenuItem, label)
                        .accesskit_node()
                        .toggled()
                        == Some(Toggled::True),
                    checked,
                    "{label} before {pick:?}"
                );
            }
            let settings = &harness.state().1.display;
            assert_eq!(
                [
                    settings.show_positions,
                    settings.show_orders,
                    settings.show_executions
                ],
                display,
                "before {pick:?}"
            );
            if let Some(pick) = pick {
                harness.get_by_role_and_label(Role::MenuItem, pick).click();
                harness.run();
            }
        }
    }

    /// Group rules use the same palette blend as the top toolbar, including custom colours.
    #[test]
    fn drawing_bar_rules_follow_the_palette() {
        use crate::theme::Theme;
        use egui::{Color32, Shape};

        let mut custom = Theme::light();
        custom.ui.panel_bg = Color32::from_rgb(240, 220, 200);
        custom.ui.text = Color32::from_rgb(40, 20, 0);
        // Rounded channel blends: 46 + .16 * 173; 255 - .085 * 255;
        // 150 + .16 * 105; and (240, 220, 200) - .085 * 200.
        for (theme, expected) in [
            (Theme::dark(), Color32::from_gray(74)),
            (Theme::high_contrast(), Color32::from_gray(167)),
            (Theme::light(), Color32::from_gray(233)),
            (custom, Color32::from_rgb(223, 203, 183)),
        ] {
            let ctx = Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            let output = ctx.run_ui(RawInput::default(), |ui| {
                draw_separator_styled(ui, 52.0);
            });
            let rules: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(rect) if rect.rect.size() == Vec2::new(33.0, 1.0) => {
                        Some(rect.fill)
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(rules, [expected]);
        }
    }

    /// The bar keeps its grid and utility order, with distinct selection and magnet fills.
    #[test]
    fn drawing_bar_icons_keep_their_grid_pitch_and_state_colours() {
        use egui::emath::GuiRounding;
        use egui::{Color32, Pos2, Shape, vec2};

        let mut custom = crate::theme::Theme::dark();
        custom.ui.text = Color32::GREEN;
        custom.ui.accent_text = Color32::YELLOW;
        let mut custom_light = crate::theme::Theme::light();
        custom_light.ui.text = Color32::from_rgb(30, 60, 90);
        custom_light.ui.panel_bg = Color32::from_rgb(245, 235, 225);
        for (theme, text) in [
            (crate::theme::Theme::dark(), Color32::from_gray(219)),
            (crate::theme::Theme::light(), Color32::BLACK),
            (custom, Color32::GREEN),
            (custom_light, Color32::from_rgb(30, 60, 90)),
        ] {
            for (selected, magnet) in [
                (None, false),
                (None, true),
                (Some(DrawingToolType::TrendLine), false),
            ] {
                let ctx = Context::default();
                egui_extras::install_image_loaders(&ctx);
                crate::theme::apply_to_egui(&ctx, &theme);
                let mut toolbar = DrawingToolbar::new();
                toolbar.state.sel_tool = selected;
                toolbar.state.magnet_mode = magnet;
                let mut origin = Pos2::ZERO;
                let mut shapes = Vec::new();
                for _ in 0..2 {
                    let mut output = ctx.run_ui(
                        RawInput {
                            events: vec![Event::PointerMoved(egui::pos2(26.0, 61.0))],
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(52.0, 1200.0))),
                            ..Default::default()
                        },
                        |ui| {
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            origin = ui.cursor().min;
                            toolbar.render_toolbar_content(ui);
                        },
                    );
                    shapes = std::mem::take(&mut output.shapes);
                    output.drop_without_applying_deltas();
                }
                let icons: Vec<_> = shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Rect(r) if r.brush.is_some() => Some((r.rect, r.fill)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(icons.len(), 16);
                for (i, y) in [
                    23.0, 61.0, 99.0, 137.0, 175.0, 213.0, 251.0, 289.0, 344.0, 382.0, 437.0,
                    475.0, 513.0, 551.0, 589.0, 644.0,
                ]
                .into_iter()
                .enumerate()
                {
                    let colour = if (i == 0 && selected.is_none()) || (i == 1 && selected.is_some())
                    {
                        text
                    } else if i == 10 && magnet {
                        theme.ui.panel_bg
                    } else {
                        text
                    };
                    assert_eq!(
                        icons[i],
                        (
                            Rect::from_center_size(
                                origin + vec2(26.0, y),
                                match i {
                                    1 => vec2(29.0, 29.0),
                                    2 => vec2(27.0, 27.0),
                                    0 | 3 | 4 | 8..=11 => vec2(28.0, 28.0),
                                    6 => vec2(24.0, 24.0),
                                    5 => vec2(31.0, 31.0),
                                    7 => vec2(25.0, 25.0),
                                    12..=15 => vec2(26.0, 26.0),
                                    _ => unreachable!(),
                                }
                            )
                            .round_to_pixels(1.0),
                            colour
                        ),
                        "icon {i}, selected {selected:?}"
                    );
                }
                let selected_y = if selected.is_none() { 5.5 } else { 43.5 };
                let selected_fill = if theme.dark {
                    theme.ui.btn_bg_active
                } else {
                    crate::ui::top_toolbar::buttons::rule_color(&theme)
                };
                let hovered_fill = if selected.is_none() {
                    theme.ui.btn_bg_hover
                } else {
                    selected_fill
                };
                assert!(shapes.iter().any(|s| matches!(
                    &s.shape,
                    Shape::Rect(r) if r.fill == hovered_fill
                        && r.rect == Rect::from_min_size(origin + vec2(8.5, 43.5), vec2(35.0, 35.0))
                )));
                assert!(shapes.iter().any(|s| matches!(
                    &s.shape,
                    Shape::Rect(r) if r.fill == selected_fill
                        && r.rect == Rect::from_min_size(origin + vec2(8.5, selected_y), vec2(35.0, 35.0))
                )));
                if magnet {
                    let fill = theme.ui.text;
                    assert!(shapes.iter().any(|s| matches!(
                        &s.shape,
                        Shape::Rect(r) if r.fill == fill
                            && r.rect == Rect::from_center_size(origin + vec2(26.0, 437.0), vec2(35.0, 35.0))
                    )));
                }
                let separator = crate::ui::top_toolbar::buttons::rule_color(&theme);
                for y in [316.0, 409.0, 616.0] {
                    assert!(shapes.iter().any(|s| matches!(
                        &s.shape,
                        Shape::Rect(r) if r.fill == separator
                            && r.rect == Rect::from_min_size(origin + vec2(9.0, y), vec2(33.0, 1.0))
                    )));
                }
            }
        }
    }

    /// Alt+T selects the trend line tool, unless a text field has the keyboard, where it must not
    /// switch tools while the user types.
    #[test]
    fn a_tool_shortcut_selects_the_tool_unless_a_text_field_has_focus() {
        let press_alt_t = |text_focused: bool, modifiers| {
            let alt_t = Event::Key {
                key: Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            let ctx = Context::default();
            let mut toolbar = DrawingToolbar::new();
            let mut text = String::new();
            let mut frame = |events: Vec<Event>| {
                let mut action = DrawingToolbarAction::None;
                ctx.run_ui(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if text_focused {
                            ui.text_edit_singleline(&mut text).request_focus();
                        }
                        action = toolbar.show_with_action(ui);
                    },
                )
                .drop_without_applying_deltas();
                action
            };
            frame(vec![]);
            frame(vec![alt_t.clone()])
        };
        assert_eq!(
            press_alt_t(false, Modifiers::ALT),
            DrawingToolbarAction::SelectTool(DrawingToolType::TrendLine)
        );
        assert_eq!(
            press_alt_t(true, Modifiers::ALT),
            DrawingToolbarAction::None
        );
        assert_eq!(
            press_alt_t(false, Modifiers::ALT.plus(Modifiers::SHIFT)),
            DrawingToolbarAction::None
        );
        for enabled in [false, true] {
            for key in [Key::T, Key::Slash] {
                let ctx = Context::default();
                let mut chart = crate::widget::test_frames::chart(&[10.0], &[20.0]);
                chart.chart_options.keyboard.enabled = enabled;
                if enabled {
                    chart.shortcuts_mut().bindings.clear();
                }
                let mut toolbar = DrawingToolbar::new();
                ctx.run_ui(
                    RawInput {
                        events: vec![Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: if key == Key::T {
                                Modifiers::ALT
                            } else {
                                Modifiers::NONE
                            },
                        }],
                        ..Default::default()
                    },
                    |ui| {
                        chart.dispatch_shortcuts(ui.ctx());
                        assert_eq!(toolbar.show_with_action(ui), DrawingToolbarAction::None);
                        assert!(!toolbar.state.search_open);
                        assert!(ui.input(|input| input.key_pressed(key)));
                    },
                )
                .drop_without_applying_deltas();
            }
        }
    }
}
