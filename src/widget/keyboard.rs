//! Chart command dispatch through the shared shortcut map.

use crate::config::KeyboardAction;
use crate::config::shortcut_map::{ShortcutMap, starts_entry};
use egui::{Context, Event};

/// A shortcut that needs the host's dialogs, layout or clipboard.
///
/// Ctrl+V or Command+V comes as [`PasteDrawing`](Self::PasteDrawing) with clipboard text,
/// and a paste the platform reports with neither text nor a picture as
/// [`Action`](Self::Action) with
/// [`KeyboardAction::PasteDrawing`](crate::config::KeyboardAction::PasteDrawing). A paste
/// without drawing text is where a host looks for a picture on its clipboard.
#[cfg_attr(
    feature = "drawings",
    doc = "A picture the platform read comes as [`PasteImage`](Self::PasteImage). \
           Place a picture with [`Chart::paste_image`](crate::Chart::paste_image)."
)]
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShortcutRequest {
    /// Execute an application command.
    Action(KeyboardAction),
    /// Paste clipboard text. The host recognizes its drawing format before inserting anything.
    PasteDrawing(String),
    /// Paste a picture the platform read from a clipboard that held no text, as desktop
    /// platforms report Ctrl+V or Command+V on a copied screenshot. The pixels are the host's
    /// to install under an address its image loaders resolve, for example with an
    /// [`egui::load::ImageLoader`] that returns this image for that address. Place it with
    /// [`Chart::paste_image`](crate::Chart::paste_image), passing its pixel size.
    #[cfg(feature = "drawings")]
    #[cfg_attr(docsrs, doc(cfg(feature = "drawings")))]
    PasteImage(std::sync::Arc<egui::ColorImage>),
    /// Open symbol search with the typed text.
    SymbolSearch(String),
    /// Open interval entry with the typed digits; a comma opens it empty.
    IntervalEntry(String),
}

#[derive(Default)]
pub(crate) struct KeyboardState {
    pub map: ShortcutMap,
    pub requests: Vec<ShortcutRequest>,
    pub chart_id: Option<egui::Id>,
    pub last_pass: Option<u64>,
    pub focus_elsewhere: bool,
    /// The pass in which a layout last showed this chart, and the actions it handles.
    pub layout_keys: Option<(u64, &'static [KeyboardAction])>,
    /// A limit-order key pressed this pass, for [`ChartMenus::show`] to turn into the chart
    /// menu's limit row at the pointer.
    ///
    /// [`ChartMenus::show`]: crate::ui::context_menu::ChartMenus::show
    #[cfg(feature = "ui")]
    pub order_key: Option<KeyboardAction>,
}

pub(crate) fn shortcuts_suppressed(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<u64>(egui::Id::NULL.with("chart_keyboard_capture")))
        == Some(ctx.cumulative_pass_nr())
}

/// Keeps every chart and drawing toolbar that dispatches later in this pass from reading keys.
pub(crate) fn suppress_shortcuts_this_pass(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL.with("chart_keyboard_capture"), pass));
}

impl super::Chart {
    /// Pointer commands yield to editors, popups and in-progress drawing operations.
    pub(crate) fn pointer_commands_enabled(&self, ctx: &Context) -> bool {
        let blocked = !self.chart_options.keyboard.enabled
            || shortcuts_suppressed(ctx)
            || ctx.text_edit_focused()
            || self.menu_open
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|input| input.pointer.is_decidedly_dragging());
        #[cfg(feature = "drawings")]
        let blocked = blocked
            || self.drawings.text_editor.is_some()
            || self.drawings.curr_drawing.is_some()
            || self.drawings.dragging_handle.is_some()
            || self.drawings.active_tool.is_some()
            || self.drawings.eraser_mode;
        !blocked
    }

    /// Pane and price under `pos`, read on that pane's own scale. `None` outside the plot, over
    /// a collapsed pane or at a price that is not finite.
    #[cfg(feature = "ui")]
    pub(crate) fn pointer_price(&self, pos: egui::Pos2) -> Option<(super::PaneId, f64)> {
        let mapping = self.get_chart_mapping();
        if !mapping.rect.x_range().contains(pos.x) {
            return None;
        }
        let pane = self
            .pane_layout
            .panes
            .iter()
            .find(|pane| pane.rect.height() > 24.0 && pane.rect.contains(pos))?;
        let map = if pane.id == self.main_series_pane() {
            if !mapping.rect.contains(pos) {
                return None;
            }
            mapping.price
        } else {
            pane.members
                .first()
                .and_then(|id| self.series_price_map(*id))
                .unwrap_or_else(|| pane.price_map())
        };
        let price = map.y_to_price(pos.y);
        price.is_finite().then_some((pane.id, price))
    }

    /// Bindings used by this chart. Hosts pass this same map to help and menus.
    pub fn shortcuts(&self) -> &ShortcutMap {
        &self.keyboard.map
    }

    /// Edit this chart's keyboard bindings.
    pub fn shortcuts_mut(&mut self) -> &mut ShortcutMap {
        &mut self.keyboard.map
    }

    /// Drain commands that need host UI or a host-owned service. Keys that the
    /// [`ChartLayout`](super::ChartLayout) showing this chart handles itself stay queued for its
    /// [`show`](super::ChartLayout::show), also when the host drains them first.
    pub fn take_shortcut_requests(&mut self) -> Vec<ShortcutRequest> {
        let requests = std::mem::take(&mut self.keyboard.requests);
        // Requests come from `last_pass`; the layout may still be due to show this pass.
        let Some((_, keys)) = self.keyboard.layout_keys.filter(|(shown, _)| {
            self.keyboard
                .last_pass
                .is_some_and(|pass| pass <= shown + 1)
        }) else {
            return requests;
        };
        let (layout, host) = requests.into_iter().partition(
            |request| matches!(request, ShortcutRequest::Action(action) if keys.contains(action)),
        );
        self.keyboard.requests = layout;
        host
    }

    /// Give host dialogs keyboard priority over every chart and drawing toolbar this pass.
    pub fn suppress_shortcuts(&mut self, ctx: &Context) {
        suppress_shortcuts_this_pass(ctx);
        self.keyboard.focus_elsewhere = true;
    }

    /// Dispatch keys before other application controls, after dialogs have had their turn.
    ///
    /// `show` also calls this for standalone charts. Each pass dispatches at most once.
    /// Text fields, other focused widgets and open popups keep their input. In a
    /// [`ChartLayout`](super::ChartLayout) only the active chart takes keys.
    pub fn dispatch_shortcuts(&mut self, ctx: &Context) {
        let pass = ctx.cumulative_pass_nr();
        if self.keyboard.last_pass == Some(pass) {
            return;
        }
        self.keyboard.last_pass = Some(pass);
        // A line shortcut places only in the frame of its key press.
        #[cfg(feature = "drawings")]
        {
            self.drawings.place_at_pointer = false;
        }
        // A limit-order key applies only in the pass of its press.
        #[cfg(feature = "ui")]
        {
            self.keyboard.order_key = None;
        }
        // A drawing or eraser drag released while the chart was not shown ends once the pointer
        // is up, so undo and the drawing keys do not wait for a release the chart never sees.
        #[cfg(feature = "drawings")]
        if (self.drawings.dragging_handle.is_some() || self.drawings.partial_erase.is_some())
            && ctx.input(|input| !input.pointer.any_down() && !input.pointer.any_released())
        {
            self.user_action(|chart| chart.drawings.end_drag_handle());
        }
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::NULL.with("chart_shortcuts"),
                self.keyboard.map.clone(),
            )
        });
        if self.menu_open {
            self.suppress_shortcuts(ctx);
        }
        if !self.chart_options.keyboard.enabled || shortcuts_suppressed(ctx) || self.layout_inactive
        {
            return;
        }
        let focused = ctx.memory(|memory| memory.focused());
        let elsewhere = focused.is_some() && focused != self.keyboard.chart_id;
        // Shift+Left and Shift+Right step a replay, so a replaying chart leaves them to it.
        let replaying = self.replay_time().is_some();
        let replay_key = |action, shortcut: egui::KeyboardShortcut| {
            replaying
                && matches!(
                    action,
                    KeyboardAction::CycleChartFocus | KeyboardAction::CycleChartFocusBack
                )
                && matches!(
                    shortcut.logical_key,
                    egui::Key::ArrowLeft | egui::Key::ArrowRight
                )
        };
        if elsewhere && !egui::Popup::is_any_open(ctx) {
            let text_focused = ctx.text_edit_focused();
            while let Some((action, _)) =
                self.keyboard.map.consume(ctx, false, |action, shortcut| {
                    matches!(
                        action,
                        KeyboardAction::OpenQuickSearch | KeyboardAction::ShowKeyboardHelp
                    ) && (!text_focused
                        || shortcut.modifiers.command
                        || shortcut.modifiers.ctrl
                        || shortcut.modifiers.alt
                        || shortcut.logical_key == egui::Key::F1)
                })
            {
                self.keyboard.requests.push(ShortcutRequest::Action(action));
            }
        }
        if elsewhere
            && self
                .keyboard
                .chart_id
                .is_some_and(|id| ctx.memory(|memory| memory.had_focus_last_frame(id)))
        {
            while let Some((action, _)) =
                self.keyboard.map.consume(ctx, false, |action, shortcut| {
                    matches!(
                        action,
                        KeyboardAction::CycleChartFocus | KeyboardAction::CycleChartFocusBack
                    ) && !replay_key(action, shortcut)
                })
            {
                self.keyboard.requests.push(ShortcutRequest::Action(action));
            }
        }
        let was_elsewhere = std::mem::replace(&mut self.keyboard.focus_elsewhere, elsewhere);
        if elsewhere
            || egui::Popup::is_any_open(ctx)
            || (was_elsewhere
                && ctx
                    .input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)))
        {
            return;
        }
        let market_keys = self.quote_buttons;
        while let Some((action, event)) = {
            #[cfg(feature = "drawings")]
            while self.nudge_selected_drawing(ctx) {}
            self.keyboard.map.consume(ctx, true, |action, shortcut| {
                !replay_key(action, shortcut)
                    // Without the Buy and Sell buttons their keys are left to typing.
                    && (market_keys
                        || !matches!(
                            action,
                            KeyboardAction::BuyMarket | KeyboardAction::SellMarket
                        ))
            })
        } {
            // Drawing edits wait for a drawing drag to end, as undo does: the release records the
            // drag from the state it started in, which an edit meanwhile would no longer lead to.
            #[cfg(feature = "drawings")]
            if self.drawings.drag_in_progress()
                && matches!(
                    action,
                    KeyboardAction::DeleteSelectedDrawing
                        | KeyboardAction::DrawingTool(_)
                        | KeyboardAction::PasteDrawing
                        | KeyboardAction::ToggleDrawings
                )
            {
                continue;
            }
            // A held market order key acts once: its repeats are taken and do nothing.
            if matches!(
                action,
                KeyboardAction::BuyMarket | KeyboardAction::SellMarket
            ) && matches!(event, Event::Key { repeat: true, .. })
            {
                continue;
            }
            if action == KeyboardAction::PasteDrawing {
                let request = match event {
                    Event::Paste(text) => Some(ShortcutRequest::PasteDrawing(text)),
                    #[cfg(feature = "drawings")]
                    Event::PasteImage(image) => Some(ShortcutRequest::PasteImage(image)),
                    _ => None,
                };
                if let Some(request) = request {
                    self.keyboard.requests.push(request);
                    continue;
                }
            }
            let rect = if self.last_rendered_price_rect.width().is_finite()
                && self.last_rendered_price_rect.width() > 0.0
            {
                self.last_rendered_price_rect
            } else {
                ctx.content_rect()
            };
            let pending = self.keyboard.requests.len();
            self.apply_keyboard_action(action, rect);
            if self.keyboard.requests.len() != pending {
                return;
            }
        }
        let text = ctx.input_mut(|input| {
            let Some(index) = input
                .events
                .iter()
                .position(|event| matches!(event, Event::Text(text) if starts_entry(text)))
            else {
                return String::new();
            };
            let Event::Text(text) = input.events.remove(index) else {
                unreachable!()
            };
            text
        });
        if !text.is_empty() {
            // A comma opens interval entry without becoming part of it, as leading digits do.
            self.keyboard
                .requests
                .push(if let Some(rest) = text.strip_prefix(',') {
                    ShortcutRequest::IntervalEntry(rest.to_owned())
                } else if text.starts_with(|c: char| c.is_ascii_digit()) {
                    ShortcutRequest::IntervalEntry(text)
                } else {
                    ShortcutRequest::SymbolSearch(text)
                });
        }
    }

    #[cfg(feature = "drawings")]
    fn nudge_selected_drawing(&mut self, ctx: &Context) -> bool {
        use egui::{Key, Modifiers};
        if !self.drawings.selected_ids().any(|id| {
            self.drawings
                .drawings
                .iter()
                .any(|d| d.id == id && self.drawings.accepts_user_edits(d))
        }) {
            return false;
        }
        let key = ctx.input_mut(|input| {
            for (index, event) in input.events.iter().enumerate() {
                match event {
                    Event::Text(text) if starts_entry(text) => return None,
                    Event::Copy | Event::Cut | Event::Paste(_) | Event::PasteImage(_) => {
                        return None;
                    }
                    Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } => {
                        if *modifiers == Modifiers::NONE
                            && matches!(
                                key,
                                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
                            )
                        {
                            let key = *key;
                            input.events.remove(index);
                            return Some(key);
                        }
                        if self.keyboard.map.binding(*key, *modifiers, None).is_some() {
                            return None;
                        }
                    }
                    _ => {}
                }
            }
            None
        });
        let Some(key) = key else {
            return false;
        };
        // The key is taken without effect during a drag, which records the drawing on release.
        if self.drawings.drag_in_progress() {
            return true;
        }
        let step = self
            .instrument()
            .and_then(|i| i.tick_size.filter(|s| s.is_finite() && *s > 0.0))
            .unwrap_or_else(|| {
                let decimals = self
                    .instrument()
                    .and_then(crate::scales::instrument_price_precision)
                    .unwrap_or(2);
                10.0_f64.powi(-i32::from(decimals))
            });
        let (bars, price) = match key {
            Key::ArrowLeft => (-1.0, 0.0),
            Key::ArrowRight => (1.0, 0.0),
            Key::ArrowUp => (0.0, step),
            _ => (0.0, -step),
        };
        let main_map = self.get_chart_mapping();
        let pane_maps: Vec<_> = self
            .last_rendered_indicator_panes
            .iter()
            .filter_map(|pane| {
                Some((
                    self.study_ids.get(pane.indicator_idx)?.0,
                    pane.mapping.clone(),
                ))
            })
            .collect();
        self.user_action(|chart| {
            // A nudge that would take an anchor out of range moves nothing.
            let _ = chart.drawings.edit_selected_as(true, |drawing| {
                if let Some([x, y]) = drawing.screen_anchor
                    && let Some(anchor) = drawing.chart_points.first()
                {
                    let map = pane_maps
                        .iter()
                        .find(|(id, _)| Some(*id) == drawing.pane)
                        .map_or(&main_map, |(_, map)| map);
                    drawing.screen_anchor = Some([
                        x + bars * map.bar_spacing / map.rect.width(),
                        y + (map.price_to_y(anchor.price + price) - map.price_to_y(anchor.price))
                            / map.rect.height(),
                    ]);
                }
                let first = drawing.first_moved_anchor();
                for point in drawing.chart_points.iter_mut().skip(first) {
                    point.bar_idx += bars;
                    point.price += price;
                }
            });
        });
        true
    }

    fn apply_keyboard_action(&mut self, action: KeyboardAction, chart_rect: egui::Rect) {
        match action {
            KeyboardAction::Undo => {
                self.undo();
            }
            KeyboardAction::Redo => {
                self.redo();
            }
            #[cfg(feature = "ui")]
            KeyboardAction::BuyLimitAtPointer | KeyboardAction::SellLimitAtPointer => {
                self.keyboard.order_key = Some(action);
            }
            KeyboardAction::BuyMarket => self.quote_action = Some(super::QuoteSide::Buy),
            KeyboardAction::SellMarket => self.quote_action = Some(super::QuoteSide::Sell),
            _ => self.user_action(|chart| chart.apply_keyboard_edit(action, chart_rect)),
        }
    }

    fn apply_keyboard_edit(&mut self, action: KeyboardAction, chart_rect: egui::Rect) {
        use crate::scales::PriceScaleMode;
        use KeyboardAction as A;
        match action {
            A::PanLeft | A::PanRight | A::PanLeftFast | A::PanRightFast => {
                self.pending_scroll_time = None;
                self.tracking_mode_active = false;
                self.kinetic_scroll.is_active = false;
                let amount = if matches!(action, A::PanLeftFast | A::PanRightFast) {
                    self.state
                        .time_scale()
                        .visible_logical_range()
                        .length()
                        .ceil()
                } else {
                    self.chart_options.keyboard.pan_amount
                };
                // Left shows earlier bars, as the Scroll left button does.
                self.state.time_scale_mut().scroll_bars(
                    if matches!(action, A::PanLeft | A::PanLeftFast) {
                        amount
                    } else {
                        -amount
                    },
                );
            }
            A::ZoomIn | A::ZoomOut | A::PageUp | A::PageDown => {
                self.pending_scroll_time = None;
                self.tracking_mode_active = false;
                self.kinetic_scroll.is_active = false;
                let step = self.chart_options.keyboard.zoom_step;
                let delta = match action {
                    A::ZoomIn => step,
                    A::ZoomOut => -step,
                    A::PageUp => step * 3.0,
                    _ => -step * 3.0,
                };
                let rect = chart_rect;
                let anchor = self.zoom_anchor(rect.width() / 2.0, rect.width());
                self.state
                    .time_scale_mut()
                    .zoom(delta, anchor, rect.left(), rect.width());
            }
            A::ScrollToRealTime => self.scroll_to_real_time(true),
            A::ScrollToFirstBar => {
                // A range spans `length() + 1` bars, so its left index becomes 0.
                let scale = self.state.time_scale();
                let position = scale.visible_logical_range().length() - scale.base_idx() as f32;
                self.scroll_to_position(position, true);
            }
            A::FitContent => self.fit_content(),
            A::ResetChart | A::ResetZoom => self.reset_chart_view(),
            A::ToggleLogScale | A::TogglePercentageScale => {
                let mode = if action == A::ToggleLogScale {
                    PriceScaleMode::Logarithmic
                } else {
                    PriceScaleMode::Percentage
                };
                let scale = self.state.price_scale_mut();
                scale.options_mut().mode = if scale.options().mode == mode {
                    PriceScaleMode::Normal
                } else {
                    mode
                };
                scale.reset();
            }
            A::InvertScale => {
                let options = self.state.price_scale_mut().options_mut();
                options.invert_scale = !options.invert_scale;
            }
            A::ToggleAutoScale => {
                let scale = self.state.price_scale_mut();
                if scale.is_manual() {
                    scale.reset();
                } else {
                    let range = scale.range();
                    scale.set_range(range.min, range.max);
                }
            }
            A::ToggleGrid => self.config.show_grid = !self.config.show_grid,
            A::ToggleVolume => self.config.show_volume = !self.config.show_volume,
            #[cfg(feature = "drawings")]
            A::DrawingTool(tool) => {
                self.drawings.set_active_tool(Some(tool));
                self.drawings.place_at_pointer = self.drawings.active_tool == Some(tool)
                    && matches!(
                        tool,
                        crate::drawings::DrawingToolType::HorizontalLine
                            | crate::drawings::DrawingToolType::VerticalLine
                            | crate::drawings::DrawingToolType::CrossLine
                    );
            }
            #[cfg(feature = "drawings")]
            A::ToggleDrawings => self.drawings.set_hidden(!self.drawings.is_hidden()),
            #[cfg(feature = "drawings")]
            A::CompleteDrawing => {
                if self.drawings.active_tool.is_some_and(|tool| {
                    tool.interaction_mode() == crate::drawings::DrawingInteractionMode::MultiPoint
                }) && self.drawings.curr_drawing.is_some()
                {
                    self.drawings.complete_curr_drawing();
                }
            }
            // Without a selected drawing, the key removes the selected study.
            #[cfg(feature = "drawings")]
            A::DeleteSelectedDrawing => match self.selection.selected_id() {
                Some(super::ChartElementId::Indicator(id))
                    if self.drawings.selected_ids().next().is_none()
                        && self.indicator_user_edit_enabled(id) =>
                {
                    self.remove_series(id);
                }
                _ => self.delete_selected_drawings(),
            },
            #[cfg(feature = "drawings")]
            A::Cancel => {
                // Keep placed path anchors; completion drops the pointer preview.
                if self.drawings.curr_drawing.as_ref().is_some_and(|d| {
                    matches!(
                        d.tool_type,
                        crate::drawings::DrawingToolType::Path
                            | crate::drawings::DrawingToolType::Polyline
                    )
                }) {
                    self.drawings.complete_curr_drawing();
                }
                self.drawings.cancel_curr_drawing();
                self.drawings.deselect();
                self.drawings.set_active_tool(None);
                self.drawings.set_eraser_mode(false);
            }
            #[cfg(not(feature = "drawings"))]
            A::DeleteSelectedDrawing => {
                if let Some(super::ChartElementId::Indicator(id)) = self.selection.selected_id()
                    && self.indicator_user_edit_enabled(id)
                {
                    self.remove_series(id);
                }
            }
            #[cfg(not(feature = "drawings"))]
            A::DrawingTool(_) | A::ToggleDrawings | A::CompleteDrawing | A::Cancel => {}
            _ => self.keyboard.requests.push(ShortcutRequest::Action(action)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scales::PriceScaleMode;
    use crate::widget::test_frames::chart;
    use egui::{Key, KeyboardShortcut, Modifiers, RawInput};

    /// Line shortcuts place once at the pointer; a missing pointer only arms the tool.
    #[cfg(feature = "drawings")]
    #[test]
    fn line_shortcuts_place_their_line_at_the_pointer() {
        use crate::drawings::DrawingToolType::{
            CrossLine, HorizontalLine, HorizontalRay, VerticalLine,
        };
        use crate::widget::test_frames::frame;
        for (key, over_chart, tool) in [
            (Key::H, true, HorizontalLine),
            (Key::V, true, VerticalLine),
            (Key::C, true, CrossLine),
            (Key::J, true, HorizontalRay),
            (Key::H, false, HorizontalLine),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            frame(&ctx, &mut chart, 0.0, vec![]);
            let map = chart.get_chart_mapping();
            let a = egui::pos2(map.idx_to_x(30), map.price_to_y(16.0));
            frame(
                &ctx,
                &mut chart,
                0.1,
                vec![
                    if over_chart {
                        Event::PointerMoved(a)
                    } else {
                        Event::PointerGone
                    },
                    Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::ALT,
                    },
                ],
            );
            if over_chart && tool != HorizontalRay {
                assert_eq!(chart.drawings().drawings.len(), 1, "{key:?}");
                let drawing = &chart.drawings().drawings[0];
                assert_eq!(drawing.tool_type, tool);
                assert_eq!(drawing.chart_points[0].bar_idx, 30.0);
                assert!((drawing.chart_points[0].price - 16.0).abs() < 1e-3);
                assert_eq!(chart.drawings().active_tool, None);
                assert!(chart.undo());
                assert!(chart.drawings().drawings.is_empty());
                assert!(!chart.can_undo());
            } else {
                assert!(chart.drawings().drawings.is_empty());
                assert_eq!(chart.drawings().active_tool, Some(tool));
                frame(&ctx, &mut chart, 0.2, vec![Event::PointerMoved(a)]);
                assert!(chart.drawings().drawings.is_empty());
            }
        }
    }

    #[cfg(feature = "drawings")]
    #[test]
    fn arrows_nudge_selected_drawings_with_one_undo_per_press() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
        use crate::widget::test_frames::frame;
        for (locked, selected, enabled) in [
            (false, true, true),
            (true, true, true),
            (false, false, true),
            (false, true, false),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            chart.set_instrument(Some(
                crate::model::Instrument::new("TEST").with_tick_size(0.25),
            ));
            let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
            drawing.chart_points = vec![ChartPoint::new(30.0, 14.0), ChartPoint::new(70.0, 17.0)];
            drawing.completed = true;
            drawing.locked = locked;
            drawing.user_edit_enabled = enabled;
            chart.drawings_mut().drawings.push(drawing);
            if selected {
                chart.drawings_mut().select(7);
            }
            frame(&ctx, &mut chart, 0.0, vec![]);
            let view = chart.get_time_scale_state();
            for (i, (key, bars, price)) in [
                (Key::ArrowLeft, -1.0, 0.0),
                (Key::ArrowRight, 1.0, 0.0),
                (Key::ArrowUp, 0.0, 0.25),
                (Key::ArrowDown, 0.0, -0.25),
            ]
            .into_iter()
            .enumerate()
            {
                let before = chart.drawings().drawings[0].chart_points.clone();
                frame(
                    &ctx,
                    &mut chart,
                    1.0 + i as f64,
                    vec![Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
                for (old, point) in before
                    .iter()
                    .zip(&chart.drawings().drawings[0].chart_points)
                {
                    assert_eq!(
                        point.bar_idx,
                        old.bar_idx
                            + if selected && !locked && enabled {
                                bars
                            } else {
                                0.0
                            }
                    );
                    assert_eq!(
                        point.price,
                        old.price
                            + if selected && !locked && enabled {
                                price
                            } else {
                                0.0
                            }
                    );
                }
                if selected && !locked && enabled {
                    assert_eq!(chart.get_time_scale_state(), view);
                    assert!(chart.undo());
                    assert_eq!(chart.drawings().drawings[0].chart_points, before);
                    assert!(!chart.can_undo());
                    assert!(chart.redo());
                    assert!(chart.undo());
                } else if i < 2 {
                    assert_ne!(chart.get_time_scale_state(), view);
                    assert!(chart.undo());
                }
            }
        }
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Ctrl+Alt+H toggles the group while preserving each drawing's own visibility.
    #[cfg(feature = "drawings")]
    #[test]
    fn hide_drawings_key_toggles_the_group_and_keeps_each_visibility() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
        use crate::widget::test_frames::frame;
        for hidden in [
            [false, false, false],
            [false, true, false],
            [true, true, true],
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            for (id, hidden) in hidden.into_iter().enumerate() {
                let mut drawing = Drawing::new(id, DrawingToolType::HorizontalLine);
                drawing.chart_points = vec![ChartPoint::new(30.0, 14.0 + id as f64)];
                drawing.completed = true;
                drawing.visible = !hidden;
                chart.drawings_mut().drawings.push(drawing);
            }
            frame(&ctx, &mut chart, 0.0, vec![]);
            for (time, group_hidden) in [(1.0, true), (2.0, false)] {
                let hide = press(Key::H, Modifiers::COMMAND.plus(Modifiers::ALT));
                frame(&ctx, &mut chart, time, vec![hide]);
                assert_eq!(chart.drawings().is_hidden(), group_hidden);
                let visible: Vec<_> = chart
                    .drawings()
                    .drawings
                    .iter()
                    .map(|d| d.visible)
                    .collect();
                assert_eq!(visible, hidden.map(|hidden| !hidden), "{hidden:?}");
            }
        }
    }

    /// Drawings hidden by Ctrl+Alt+H, by undoing a show or by their interval filter are
    /// deselected, so Delete and the arrows leave them alone.
    #[cfg(feature = "drawings")]
    #[test]
    fn hidden_drawings_ignore_delete_and_arrow_keys() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType, TimeframeVisibility};
        use crate::model::Timeframe;
        use crate::widget::test_frames::frame;
        let ctx = Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
        drawing.chart_points = vec![ChartPoint::new(30.0, 14.0), ChartPoint::new(70.0, 17.0)];
        drawing.completed = true;
        chart.drawings_mut().drawings.push(drawing.clone());
        chart.drawings_mut().select(7);
        frame(&ctx, &mut chart, 0.0, vec![]);
        let hide = press(Key::H, Modifiers::COMMAND.plus(Modifiers::ALT));
        for (i, event) in [
            hide.clone(),
            press(Key::Delete, Modifiers::NONE),
            press(Key::ArrowRight, Modifiers::NONE),
            hide,
        ]
        .into_iter()
        .enumerate()
        {
            frame(&ctx, &mut chart, 1.0 + i as f64, vec![event]);
        }
        let drawings = &chart.drawings().drawings;
        assert_eq!(drawings.len(), 1);
        assert!(drawings[0].visible);
        assert_eq!(drawings[0].chart_points, drawing.chart_points);
        // Undoing the show hides the drawing again and deselects it too.
        chart.drawings_mut().select(7);
        assert!(chart.undo());
        let delete = press(Key::Delete, Modifiers::NONE);
        frame(&ctx, &mut chart, 5.0, vec![delete]);
        assert_eq!(chart.drawings().drawings.len(), 1);
        // An interval filter deselects too: on an interval change, a filter edit, one copied from a
        // linked chart, an undo or a redo.
        for hide_by in ["interval", "filter", "linked edit", "undo", "redo"] {
            let ctx = Context::default();
            let mut chart = self::chart(&[10.0], &[20.0]);
            chart.set_timeframe(Timeframe::Day1);
            chart.drawings_mut().drawings.push(drawing.clone());
            chart.drawings_mut().select(7);
            frame(&ctx, &mut chart, 0.0, vec![]);
            let daily = TimeframeVisibility::specific(&["1D"]);
            match hide_by {
                "interval" => {
                    chart.drawings_mut().drawings[0].timeframe_visibility = daily;
                    chart.set_timeframe(Timeframe::Hour1);
                }
                "filter" => {
                    chart.set_timeframe(Timeframe::Hour1);
                    let edit = |d: &mut Drawing| d.timeframe_visibility = daily.clone();
                    assert!(chart.drawings_mut().edit_drawing(7, edit).is_ok());
                }
                "linked edit" => {
                    chart.set_timeframe(Timeframe::Hour1);
                    let edit = |d: &mut Drawing| d.timeframe_visibility = daily.clone();
                    assert!(chart.drawings_mut().drag_edit_drawing(7, edit).is_ok());
                    chart.drawings_mut().end_drag_handle();
                }
                // Back to a chart whose interval was never set.
                "undo" => {
                    chart = self::chart(&[10.0], &[20.0]);
                    chart.drawings_mut().drawings.push(drawing.clone());
                    chart.drawings_mut().drawings[0].timeframe_visibility = daily;
                    chart.user_action(|chart| chart.set_timeframe(Timeframe::Day1));
                    chart.drawings_mut().select(7);
                    assert!(chart.undo());
                }
                _ => {
                    chart.set_timeframe(Timeframe::Hour1);
                    let edit = |d: &mut Drawing| d.timeframe_visibility = daily.clone();
                    assert!(chart.drawings_mut().edit_drawings(&[7], edit).is_ok());
                    assert_eq!(chart.drawings().sel_drawing(), None, "group edit");
                    assert!(chart.drawings_mut().undo());
                    chart.drawings_mut().select(7);
                    assert!(chart.drawings_mut().redo());
                }
            }
            assert_eq!(chart.drawings().sel_drawing(), None, "{hide_by}");
            for (i, key) in [Key::Delete, Key::ArrowRight].into_iter().enumerate() {
                frame(
                    &ctx,
                    &mut chart,
                    1.0 + i as f64,
                    vec![press(key, Modifiers::NONE)],
                );
            }
            let drawings = &chart.drawings().drawings;
            assert_eq!(drawings.len(), 1, "{hide_by}");
            assert_eq!(drawings[0].chart_points, drawing.chart_points, "{hide_by}");
        }
    }

    /// Delete removes editable selected drawings, keeps protected drawings silently and reports
    /// locked selected drawings it kept; locked drawings outside the selection are not counted.
    #[cfg(feature = "drawings")]
    #[test]
    fn delete_key_keeps_and_reports_locked_drawings() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
        use crate::widget::ChartEvent;
        use crate::widget::test_frames::frame;
        for (selected, left, reported, all_locked) in [
            (&[7][..], &[7, 8, 9, 10][..], &[1][..], false),
            (&[7, 8, 9], &[7, 8, 10], &[2], false),
            (&[9], &[7, 8, 10], &[], false),
            (&[10], &[7, 8, 9, 10], &[], false),
            (&[7, 8, 9, 10], &[7, 8, 10], &[2], false),
            (&[7, 8, 9, 10], &[7, 8, 9, 10], &[3], true),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            for id in [7, 8, 9, 10] {
                let mut drawing = Drawing::new(id, DrawingToolType::TrendLine);
                drawing.chart_points =
                    vec![ChartPoint::new(30.0, 14.0), ChartPoint::new(70.0, 17.0)];
                drawing.completed = true;
                drawing.locked = matches!(id, 7 | 8);
                drawing.user_edit_enabled = id != 10;
                chart.drawings_mut().drawings.push(drawing);
            }
            chart.drawings_mut().set_locked(all_locked);
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart
                .drawings_mut()
                .select_drawings(selected.iter().copied());
            frame(
                &ctx,
                &mut chart,
                1.0,
                vec![press(Key::Delete, Modifiers::NONE)],
            );
            let ids: Vec<_> = chart.drawings().drawings.iter().map(|d| d.id).collect();
            let kept: Vec<_> = chart
                .drain_events()
                .filter_map(|event| match event {
                    ChartEvent::LockedDrawingsKept(kept) => Some(kept),
                    _ => None,
                })
                .collect();
            assert_eq!(
                (&ids[..], &kept[..]),
                (left, reported),
                "selected {selected:?}"
            );
            if left.len() == 4 {
                assert!(!chart.can_undo(), "nothing removed, so no undo step");
            }
        }
    }

    /// The Toggle volume shortcut adds a study, so at the study cap it leaves the setting off and
    /// the chart and its history unchanged, while a volume study already on the chart still
    /// serves the setting.
    #[cfg(feature = "studies")]
    #[test]
    fn volume_shortcut_stays_off_at_the_study_cap() {
        use crate::studies::{SMA, Volume};
        use crate::widget::test_frames::frame;
        let mut failures = Vec::new();
        for (cap, with_volume, shown, count) in [
            (Some(2), false, false, 2),
            (Some(3), false, true, 3),
            (None, false, true, 3),
            (Some(2), true, true, 2),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[100.0], &[200.0]);
            chart.config_mut().show_volume = false;
            chart.add_indicator(Box::new(SMA::new(2)));
            if with_volume {
                chart.add_indicator(Box::new(Volume::default()));
            } else {
                chart.add_indicator(Box::new(SMA::new(5)));
            }
            chart.set_study_limit(cap);
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart.apply_keyboard_action(
                KeyboardAction::ToggleVolume,
                chart.get_rendered_price_rect(),
            );
            frame(&ctx, &mut chart, 0.1, vec![]);
            let observed = (
                chart.config().show_volume,
                chart.indicators().count(),
                chart.indicators().any(|(_, study)| study.is_volume()),
                chart.can_undo(),
            );
            if observed != (shown, count, shown, shown) {
                failures.push(format!(
                    "cap {cap:?}, volume study {with_volume}: {observed:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn reset_chart_restores_time_and_every_price_scale() {
        use crate::model::SeriesScale;
        use crate::widget::test_frames::frame;
        for (spacing, margin, pixels, expected_offset) in [
            (6.0, 2.5, None, 2.5),
            (9.0, 4.0, None, 4.0),
            (8.0, 2.5, Some(64.0), 8.0),
        ] {
            for action in [
                Some(KeyboardAction::ResetChart),
                Some(KeyboardAction::ResetZoom),
                None,
            ] {
                let ctx = Context::default();
                let mut chart = chart(&[100.0], &[200.0]);
                let mut options = chart.chart_options().clone();
                options.time_scale.bar_spacing = spacing;
                options.time_scale.right_offset = margin;
                options.time_scale.right_offset_pixels = pixels;
                chart = chart.with_chart_options(options);
                let id = chart.add_series(crate::widget::SeriesOptions {
                    scale: SeriesScale::Left,
                    ..Default::default()
                });
                let pane = chart.add_pane();
                chart.set_preserve_empty_pane(pane, true);
                frame(&ctx, &mut chart, 0.0, vec![]);
                chart.state.time_scale_mut().set_bar_spacing(20.0);
                chart.state.time_scale_mut().set_right_offset(-30.0);
                chart.price_scale_mut().set_range(150.0, 150.4);
                chart
                    .series_price_scale_mut(id)
                    .unwrap()
                    .set_range(2.0, 3.0);
                chart
                    .pane_layout
                    .panes
                    .last_mut()
                    .unwrap()
                    .scale
                    .set_range(40.0, 50.0);
                chart.set_visible_bars(5);
                chart.scroll_to_position(-50.0, true);
                chart.scroll_to_time(chart.state.shown()[10].time);
                if let Some(action) = action {
                    chart.apply_keyboard_action(action, chart.get_rendered_price_rect());
                } else {
                    chart.user_action(|chart| chart.reset_chart_view());
                }
                for step in 0..3 {
                    if step == 1 {
                        assert!(chart.undo());
                    } else if step == 2 {
                        assert!(chart.redo());
                    }
                    frame(&ctx, &mut chart, 0.1 + step as f64 * 0.1, vec![]);
                    let manual = step == 1;
                    if step == 0 {
                        assert_eq!(chart.get_time_scale_state(), (spacing, expected_offset));
                    }
                    assert_eq!(chart.state.price_scale().is_manual(), manual);
                    assert_eq!(chart.series_price_scale(id).unwrap().is_manual(), manual);
                    assert!(
                        chart
                            .pane_layout
                            .panes
                            .iter()
                            .skip(1)
                            .all(|pane| pane.scale.is_manual() == manual)
                    );
                }
            }
        }
    }

    #[test]
    fn navigation_and_panel_keys_follow_the_shared_action_map() {
        use KeyboardAction as A;
        let alt_shift = Modifiers::ALT.plus(Modifiers::SHIFT);
        // The third field is the text the press types and whether it arrives before the key,
        // as a browser reports it, or after it, as the desktop does.
        for (key, modifiers, typed, expected) in [
            (Key::ArrowLeft, Modifiers::NONE, None, Some(A::PanLeft)),
            (Key::ArrowRight, Modifiers::NONE, None, Some(A::PanRight)),
            (Key::ArrowLeft, Modifiers::ALT, None, None),
            (
                Key::ArrowLeft,
                Modifiers::COMMAND,
                None,
                Some(A::PanLeftFast),
            ),
            (
                Key::ArrowRight,
                Modifiers::COMMAND,
                None,
                Some(A::PanRightFast),
            ),
            (Key::ArrowUp, Modifiers::COMMAND, None, Some(A::ZoomIn)),
            (Key::ArrowLeft, alt_shift, None, Some(A::ScrollToFirstBar)),
            (Key::Home, Modifiers::NONE, None, Some(A::ScrollToFirstBar)),
            (Key::ArrowRight, alt_shift, None, Some(A::ScrollToRealTime)),
            (Key::End, Modifiers::NONE, None, Some(A::ScrollToRealTime)),
            (Key::Period, Modifiers::NONE, None, Some(A::OpenLayout)),
            (
                Key::Period,
                Modifiers::SHIFT,
                Some((".", false)),
                Some(A::OpenLayout),
            ),
            (
                Key::Slash,
                Modifiers::SHIFT,
                Some(("/", false)),
                Some(A::OpenIndicatorSearch),
            ),
            // The key typed another character, so it is not the period.
            (Key::Period, Modifiers::SHIFT, Some((">", false)), None),
            (Key::D, Modifiers::ALT, None, Some(A::OpenDataWindow)),
            (
                Key::D,
                Modifiers::ALT,
                Some(("d", true)),
                Some(A::OpenDataWindow),
            ),
            (Key::E, alt_shift, None, Some(A::ToggleSession)),
            (Key::W, Modifiers::ALT, None, Some(A::AddToWatchlist)),
            (Key::N, Modifiers::ALT, None, Some(A::AddNote)),
            (
                Key::ArrowDown,
                Modifiers::NONE,
                None,
                Some(A::NextWatchlistSymbol),
            ),
            (
                Key::ArrowUp,
                Modifiers::NONE,
                None,
                Some(A::PreviousWatchlistSymbol),
            ),
            (
                Key::Space,
                Modifiers::NONE,
                Some((" ", false)),
                Some(A::NextWatchlistSymbol),
            ),
            (
                Key::Space,
                Modifiers::SHIFT,
                Some((" ", true)),
                Some(A::PreviousWatchlistSymbol),
            ),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            let latest = chart.state.time_scale().live_edge_offset();
            let mut before_offset = 0.0;
            let mut before_spacing = 0.0;
            let mut page = 0.0;
            for (pass, time) in [0.0, 0.1, 0.2, 0.3, 2.0, 2.1].into_iter().enumerate() {
                if pass == 2 {
                    // Zoom into history so neither end is already in view.
                    chart.state.time_scale_mut().set_bar_spacing(20.0);
                    chart.scroll_to_position(-40.0, false);
                    before_offset = chart.state.time_scale().right_offset();
                    before_spacing = chart.state.time_scale().bar_spacing();
                    page = chart
                        .state
                        .time_scale()
                        .visible_logical_range()
                        .length()
                        .ceil();
                }
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        time: Some(time),
                        events: if pass == 2 {
                            let mut events = vec![Event::Key {
                                key,
                                modifiers,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                            }];
                            if let Some((text, first)) = typed {
                                events.insert(usize::from(!first), Event::Text(text.into()));
                            }
                            events
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    |ui| {
                        let response = chart.show(ui);
                        if pass < 2 {
                            response.request_focus();
                        }
                    },
                )
                .drop_without_applying_deltas();
            }
            let requests = chart.take_shortcut_requests();
            let offset = chart.state.time_scale().right_offset();
            let spacing = chart.state.time_scale().bar_spacing();
            match expected {
                // Left lowers the index of the first visible bar and Right raises it.
                Some(A::PanLeft) => assert_eq!(offset, before_offset - 1.0),
                Some(A::PanRight) => assert_eq!(offset, before_offset + 1.0),
                Some(A::PanLeftFast) => assert_eq!(offset, before_offset - page),
                Some(A::PanRightFast) => assert_eq!(offset, before_offset + page),
                Some(A::ZoomIn) => assert!(spacing > before_spacing),
                Some(A::ScrollToFirstBar) => {
                    let left = chart.visible_logical_range().unwrap().left;
                    assert!(left.abs() < 1e-3, "{key:?}: left edge at bar {left}");
                }
                Some(A::ScrollToRealTime) => assert_eq!(offset, latest, "{key:?}"),
                Some(action) => assert_eq!(
                    requests,
                    vec![ShortcutRequest::Action(action)],
                    "{key:?} typing {typed:?}"
                ),
                None => {
                    assert_eq!(offset, before_offset);
                    assert!(
                        !requests
                            .iter()
                            .any(|request| matches!(request, ShortcutRequest::Action(_))),
                        "{key:?} typing {typed:?}: {requests:?}"
                    );
                }
            }
            if expected != Some(A::ZoomIn) {
                assert_eq!(spacing, before_spacing, "{key:?} keeps the zoom");
            }
        }
    }

    /// Guards #3531: Shift+B and Shift+S press the chart's Buy and Sell buttons through the
    /// shared action map, once per press and only while a frame drew the buttons; without them
    /// the keys type their letter, which starts symbol search.
    #[test]
    fn market_order_keys_press_the_quote_buttons_while_they_are_drawn() {
        use crate::widget::{QuoteSide, SeriesId};
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let text = |text: &str| Event::Text(text.into());
        let search = |text: &str| vec![ShortcutRequest::SymbolSearch(text.into())];
        // The case, whether a quote is set and the buttons are switched on, the events of the
        // first frame and of the third, the button pressed and the requests left for the host.
        type Row = (
            &'static str,
            bool,
            bool,
            Vec<Event>,
            Vec<Event>,
            Option<QuoteSide>,
            Vec<ShortcutRequest>,
        );
        let rows: [Row; 5] = [
            (
                "buy",
                true,
                true,
                vec![],
                vec![key(Key::B), text("B")],
                Some(QuoteSide::Buy),
                vec![],
            ),
            // A browser reports the text before its key.
            (
                "sell",
                true,
                true,
                vec![],
                vec![text("S"), key(Key::S)],
                Some(QuoteSide::Sell),
                vec![],
            ),
            // The key went down before the buttons were drawn, so the press is a repeat.
            (
                "held key",
                true,
                true,
                vec![key(Key::B)],
                vec![key(Key::B), text("B")],
                None,
                vec![],
            ),
            (
                "no quote",
                false,
                true,
                vec![],
                vec![key(Key::B), text("B")],
                None,
                search("B"),
            ),
            (
                "buttons off",
                true,
                false,
                vec![],
                vec![key(Key::S), text("S")],
                None,
                search("S"),
            ),
        ];
        for (case, quote, buttons, first, events, pressed, requests) in rows {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            if quote {
                chart.set_quote(Some(crate::model::Level1Quote {
                    symbol: chart.symbol().into(),
                    ts: chart.bars(SeriesId::MAIN)[99].time,
                    bid: 19.0,
                    ask: 21.0,
                    bid_size: 1.0,
                    ask_size: 1.0,
                }));
            }
            chart.config_mut().show_quote_boxes = buttons;
            // Two frames draw the buttons, or leave them out; the keys arrive in the third.
            for events in [first, vec![], events] {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        chart.show(ui);
                    },
                )
                .drop_without_applying_deltas();
            }
            assert_eq!(chart.take_quote_action(), pressed, "{case}");
            assert_eq!(chart.take_shortcut_requests(), requests, "{case}");
        }
    }

    #[test]
    fn rebinding_changes_chart_input_and_bound_characters_do_not_start_entry() {
        let ctx = Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        chart
            .shortcuts_mut()
            .bindings
            .retain(|(_, action)| *action != KeyboardAction::PanLeft);
        chart.shortcuts_mut().bindings.push((
            KeyboardShortcut::new(Modifiers::NONE, Key::F2),
            KeyboardAction::ToggleLogScale,
        ));
        // The desktop reports Ctrl+X as a cut command, not as the key.
        chart.shortcuts_mut().bindings.push((
            KeyboardShortcut::new(Modifiers::COMMAND, Key::X),
            KeyboardAction::ToggleLogScale,
        ));
        for (event, expected) in [
            (
                Event::Key {
                    key: Key::ArrowLeft,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                PriceScaleMode::Normal,
            ),
            (
                Event::Key {
                    key: Key::F2,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                PriceScaleMode::Logarithmic,
            ),
            (Event::Text("IBM".into()), PriceScaleMode::Logarithmic),
            (Event::Text("15".into()), PriceScaleMode::Logarithmic),
            (Event::Text(",".into()), PriceScaleMode::Logarithmic),
            (Event::Cut, PriceScaleMode::Normal),
        ] {
            let before = chart.state.time_scale().right_offset();
            ctx.run_ui(
                RawInput {
                    events: vec![event.clone()],
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui).request_focus();
                },
            )
            .drop_without_applying_deltas();
            assert_eq!(chart.state.price_scale().options().mode, expected);
            assert_eq!(chart.state.time_scale().right_offset(), before);
            if let Event::Text(text) = event {
                let request = if text == "15" {
                    ShortcutRequest::IntervalEntry(text)
                } else if text == "," {
                    ShortcutRequest::IntervalEntry(String::new())
                } else {
                    ShortcutRequest::SymbolSearch(text)
                };
                assert_eq!(chart.take_shortcut_requests(), vec![request]);
            }
        }
        let typed = |text: &str| Event::Text(text.into());
        let quote = press(Key::Quote, Modifiers::NONE);
        ctx.run_ui(
            RawInput {
                events: vec![quote.clone(), typed("'")],
                ..Default::default()
            },
            |ui| {
                chart.show(ui);
            },
        )
        .drop_without_applying_deltas();
        assert_eq!(
            chart.take_shortcut_requests(),
            vec![ShortcutRequest::SymbolSearch("'".into())],
            "an unbound quote key types its character"
        );
        for (key, action) in [
            (Key::F, KeyboardAction::FitContent),
            (Key::Quote, KeyboardAction::ToggleGrid),
        ] {
            chart
                .shortcuts_mut()
                .bindings
                .push((KeyboardShortcut::new(Modifiers::NONE, key), action));
        }
        // An unbound space, as a host that leaves the watchlist keys out has it.
        chart
            .shortcuts_mut()
            .bindings
            .retain(|(shortcut, _)| shortcut.logical_key != Key::Space);
        // A press that ran a binding types nothing, whatever character its text carries and in
        // either order, and a space typed before it in the same frame is not taken for its text.
        for (events, text) in [
            (vec![press(Key::F, Modifiers::NONE), typed("f")], "f"),
            (vec![press(Key::L, Modifiers::ALT), typed("¬")], "¬"),
            (vec![press(Key::Minus, Modifiers::NONE), typed("-")], "-"),
            (vec![quote.clone(), typed("'")], "'"),
            (vec![typed("'"), quote.clone()], "'"),
            (
                vec![
                    press(Key::Space, Modifiers::NONE),
                    typed(" "),
                    press(Key::Minus, Modifiers::NONE),
                    typed("-"),
                ],
                "-",
            ),
        ] {
            let grid = chart.config().show_grid;
            let toggles_grid = events.contains(&quote);
            let fed = format!("{events:?}");
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui);
                },
            )
            .drop_without_applying_deltas();
            assert_eq!(
                chart.take_shortcut_requests(),
                vec![],
                "{fed} is bound and must not also open symbol search"
            );
            assert!(
                !ctx.input(|input| input.events.contains(&typed(text))),
                "{fed} leaves no text for a host dialog"
            );
            assert_eq!(chart.config().show_grid, grid != toggles_grid, "{fed}");
        }
        assert_eq!(
            chart.state.price_scale().options().mode,
            PriceScaleMode::Logarithmic,
            "Alt+L switched the logarithmic scale on after cut"
        );
    }

    /// The desktop reports a paste as the paste event alone, a browser as the key press and
    /// then the paste event: either way the host gets one request carrying the text. A picture
    /// the desktop read from a clipboard without text reaches the host as well.
    #[test]
    fn a_paste_reported_with_its_key_press_is_one_request_with_the_text() {
        let key = Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let text = Event::Paste("clip".into());
        let pasted = ShortcutRequest::PasteDrawing("clip".into());
        let image = std::sync::Arc::new(egui::ColorImage::filled([2, 1], egui::Color32::RED));
        #[cfg(feature = "drawings")]
        let picture = ShortcutRequest::PasteImage(image.clone());
        #[cfg(not(feature = "drawings"))]
        let picture = ShortcutRequest::Action(KeyboardAction::PasteDrawing);
        for (events, expected) in [
            (vec![text.clone()], pasted.clone()),
            (vec![key, text], pasted),
            (vec![Event::PasteImage(image)], picture),
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            ctx.run_ui(
                RawInput {
                    events: events.clone(),
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui);
                },
            )
            .drop_without_applying_deltas();
            assert_eq!(chart.take_shortcut_requests(), vec![expected], "{events:?}");
        }
    }

    #[test]
    fn text_fields_keep_typing_and_panel_keys_but_command_search_still_opens() {
        let ctx = Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        let mut text = "label".to_owned();
        for pass in 0..8 {
            if pass == 7 {
                chart.shortcuts_mut().bindings.insert(
                    0,
                    (
                        KeyboardShortcut::new(Modifiers::COMMAND, Key::K),
                        KeyboardAction::FitContent,
                    ),
                );
            }
            let map = chart.shortcuts();
            let visible = map
                .by_category()
                .into_iter()
                .flat_map(|(_, actions)| actions)
                .any(|action| action == KeyboardAction::OpenQuickSearch);
            assert_eq!(
                visible,
                pass != 7,
                "help must not advertise a shadowed binding"
            );
            assert_eq!(
                map.shortcut(KeyboardAction::OpenQuickSearch).is_some(),
                pass != 7
            );
            let events = match pass {
                2 => vec![
                    Event::Key {
                        key: Key::Questionmark,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::SHIFT,
                    },
                    Event::Text("?".into()),
                ],
                3 | 7 => vec![Event::Key {
                    key: Key::K,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND,
                }],
                4 => vec![
                    Event::Key {
                        key: Key::Period,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    Event::Text(".".into()),
                ],
                5 | 6 => vec![Event::Key {
                    key: if pass == 5 { Key::D } else { Key::E },
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: if pass == 5 {
                        Modifiers::ALT
                    } else {
                        Modifiers::ALT.plus(Modifiers::SHIFT)
                    },
                }],
                _ => vec![],
            };
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    chart.dispatch_shortcuts(ui.ctx());
                    let field = ui.text_edit_singleline(&mut text);
                    chart.show(ui);
                    if pass < 2 {
                        field.request_focus();
                    }
                },
            )
            .drop_without_applying_deltas();
            let expected = if pass == 3 {
                vec![ShortcutRequest::Action(KeyboardAction::OpenQuickSearch)]
            } else {
                vec![]
            };
            assert_eq!(
                chart.take_shortcut_requests(),
                expected,
                "field pass {pass}"
            );
        }
        assert_eq!(text, "label?.");
    }

    #[test]
    #[cfg(feature = "drawings")]
    fn typed_entry_keeps_following_edit_keys() {
        let ctx = Context::default();
        let mut chart = crate::widget::test_frames::chart(&[10.0], &[20.0]);
        chart
            .drawings_mut()
            .drawings
            .push(crate::drawings::Drawing::new(
                7,
                crate::drawings::DrawingToolType::TrendLine,
            ));
        chart.drawings_mut().select(7);
        for pass in 0..2 {
            ctx.run_ui(
                RawInput {
                    events: if pass == 1 {
                        vec![
                            Event::Text("AB".into()),
                            Event::Key {
                                key: Key::Backspace,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: Modifiers::NONE,
                            },
                        ]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui).request_focus();
                },
            )
            .drop_without_applying_deltas();
        }
        assert_eq!(
            chart.drawings().drawings.len(),
            1,
            "text entry owns subsequent keys in the same input batch"
        );
        assert_eq!(
            chart.take_shortcut_requests(),
            vec![ShortcutRequest::SymbolSearch("AB".into())]
        );
        assert!(
            ctx.input(|input| input.key_pressed(Key::Backspace)),
            "the host entry field keeps the following edit key"
        );
    }

    #[test]
    fn opening_search_keeps_following_text() {
        let ctx = Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        ctx.run_ui(
            RawInput {
                events: vec![
                    Event::Key {
                        key: Key::K,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    },
                    Event::Text("RSI".into()),
                ],
                ..Default::default()
            },
            |ui| chart.dispatch_shortcuts(ui.ctx()),
        )
        .drop_without_applying_deltas();
        assert_eq!(
            chart.take_shortcut_requests(),
            vec![ShortcutRequest::Action(KeyboardAction::OpenQuickSearch)]
        );
        assert!(
            ctx.input(|input| input.events.contains(&Event::Text("RSI".into()))),
            "opening a host dialog hands the remaining text to it"
        );
    }

    /// Delete and Backspace remove the selected study, and the pane it leaves empty, in the
    /// frame that handles the key, and that frame reads only what remains and draws no
    /// separator across the removed pane. Undo and Redo then bring the removal back and repeat
    /// it as one step each.
    #[cfg(all(feature = "studies", feature = "drawings"))]
    #[test]
    fn deleting_a_selected_study_by_key_keeps_the_frame() {
        use crate::studies::{RSI, SMA};
        use crate::widget::test_frames::{frame, shapes};
        use crate::widget::{ChartElementId, SeriesId};
        let press = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let separator = egui::Color32::from_rgb(1, 2, 3);
        let mut failures = Vec::new();
        for (name, own_pane, beside_a_pane, maximized) in [
            ("RSI pane", true, false, false),
            ("SMA overlay", false, false, false),
            ("SMA overlay listed before an RSI pane", false, true, false),
            ("first of two RSI panes", true, true, false),
            ("maximised RSI pane above another", true, true, true),
        ] {
            for volume in [true, false] {
                for key in [Key::Delete, Key::Backspace] {
                    let name = format!("{name}, volume {volume}, {key:?}");
                    let ctx = egui::Context::default();
                    let mut chart = chart(&[100.0, 105.0], &[110.0, 115.0]);
                    chart.config.show_volume = volume;
                    chart.pane_options_mut().separator_color = Some(separator);
                    let study = if own_pane {
                        chart.add_indicator(Box::new(RSI::new(14)))
                    } else {
                        chart.add_indicator(Box::new(SMA::new(3)))
                    };
                    if beside_a_pane {
                        chart.add_indicator(Box::new(RSI::new(14)));
                    }
                    frame(&ctx, &mut chart, 0.0, vec![]);
                    let pane = chart.series_pane(study).expect("the study has a pane");
                    assert_eq!(
                        pane == chart.series_pane(SeriesId::MAIN).unwrap(),
                        !own_pane
                    );
                    chart.pane_layout.maximized = maximized.then_some(pane);
                    frame(&ctx, &mut chart, 0.1, vec![]);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        chart
                            .selection
                            .select(ChartElementId::Indicator(study), None);
                        let painted =
                            shapes(&ctx, &mut chart, 0.2, vec![press(key, Modifiers::NONE)]);
                        // Separators are hairlines; a taller one covers the removed pane.
                        let spanned = painted.iter().any(|shape| {
                            matches!(shape, egui::Shape::Rect(rect)
                                if rect.fill == separator && rect.rect.height() > 2.0)
                        });
                        let removed = chart.get_chart_mapping().price.range();
                        let gone = !chart.indicators().any(|(id, _)| id == study)
                            && (!own_pane || !chart.panes().contains(&pane));
                        frame(&ctx, &mut chart, 0.3, vec![]);
                        let settled = chart.get_chart_mapping().price.range();
                        frame(
                            &ctx,
                            &mut chart,
                            0.4,
                            vec![press(Key::Z, Modifiers::COMMAND)],
                        );
                        let restored = chart.indicators().any(|(id, _)| id == study)
                            && chart.panes().contains(&pane);
                        frame(&ctx, &mut chart, 0.5, vec![]);
                        frame(
                            &ctx,
                            &mut chart,
                            0.6,
                            vec![press(Key::Y, Modifiers::COMMAND)],
                        );
                        let gone_again = !chart.indicators().any(|(id, _)| id == study);
                        frame(&ctx, &mut chart, 0.7, vec![]);
                        (gone, spanned, removed, settled, restored, gone_again)
                    }));
                    match result {
                        Err(_) => failures.push(format!("{name}: the frame panicked")),
                        Ok((gone, spanned, removed, settled, restored, gone_again)) => {
                            if !gone {
                                failures.push(format!("{name}: the key left the study"));
                            }
                            if spanned {
                                failures
                                    .push(format!("{name}: a separator covers the removed pane"));
                            }
                            // The pane heights only settle a frame later when a pane goes.
                            if !own_pane && removed != settled {
                                failures.push(format!(
                                    "{name}: price scale {removed:?}, next frame {settled:?}"
                                ));
                            }
                            if !restored || !gone_again {
                                failures.push(format!(
                                    "{name}: undo restored {restored}, redo removed {gone_again}"
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
