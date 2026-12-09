//! The order ticket's panel or window: its header, tabs and menu, and the button that sends the order.

use std::collections::BTreeMap;

use super::{
    Action, Kind, Market, OrderPreset, OrderTicket, Tab, confirmation, levels_accepted,
    order_quantity, summary,
};
use crate::chart::quantity_decimals;
use crate::icons::{Icon, icons};
use crate::localization as l10n;
use crate::painting::symbol_mark::paint_symbol_mark;
use crate::scales::decimals;
use crate::theme::ThemeExt;
use crate::ui::connection_status::show_connection_status_with_label;
use crate::ui::trading::widgets::{SECTION_TITLE_SIZE, hit, side_fill, side_name, text, track};
use crate::ui_kit::buttons::{ButtonSize, IconButton};
use crate::ui_kit::modal::dialogs::ConfirmDialog;
use egui::{
    Align, Align2, ImageSource, Label, Layout, Rect, RichText, Role, Sense, Ui, UiBuilder,
    WidgetInfo, vec2,
};

/// The ticket beside the chart, with a column on its right.
const DOCK_ICON: Icon = Icon::new(
    "order-ticket-dock.svg",
    br##"<svg xmlns="http://www.w3.org/2000/svg" color="#fff" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="4.75" y="4.75" width="14.5" height="14.5" rx="1"/><path d="M14.25 4.75v14.5"/></svg>"##,
);
/// The ticket floating over the chart.
const UNDOCK_ICON: Icon = Icon::new(
    "order-ticket-undock.svg",
    br##"<svg xmlns="http://www.w3.org/2000/svg" color="#fff" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="4.75" y="4.75" width="14.5" height="14.5" rx="1"/><rect x="11.25" y="11.25" width="5.5" height="5.5" rx="0.5"/></svg>"##,
);

impl OrderTicket {
    /// Draws the ticket's contents into the panel or window the host gives it. Returns what the
    /// user asked for: an order submitted on the Order tab, or an order, change or cancellation
    /// from the depth ladder.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        market: &Market<'_>,
        presets: &mut BTreeMap<String, Vec<OrderPreset>>,
        one_click: &mut bool,
        compact: &mut bool,
        undocked: &mut bool,
    ) -> Option<Action> {
        if let Some(editing) = &self.editing {
            self.editing = market
                .orders
                .iter()
                .find(|order| order.id == editing.id)
                .cloned();
            if self.editing.is_none() {
                self.end_edit();
            }
        }
        // The placeholder rules before the broker answers would reset an edited order's time.
        if market.rules_ready && !market.rules.time_in_force.contains(&self.time_in_force) {
            self.time_in_force = market.rules.time_in_force[0];
        }
        // The type tabs offer only the types the account accepts. Until the account reports
        // them, none is accepted and the requested type stays.
        if !self.kind.accepted(&market.capabilities)
            && let Some((kind, _)) = Kind::ALL
                .into_iter()
                .find(|(kind, _)| kind.accepted(&market.capabilities))
        {
            self.select_kind(kind, market);
        }
        if self
            .preset_notice
            .as_ref()
            .is_some_and(|(account, _)| account != market.account)
        {
            self.preset_notice = None;
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        self.header(ui, market, presets, one_click, compact, undocked);
        self.switch(ui);
        let mut action = match self.tab {
            Tab::Order => {
                self.dom_error = None;
                let action = egui::Panel::bottom(ui.make_persistent_id("order_ticket_send"))
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 8)))
                    .show_separator_line(false)
                    .show(ui, |ui| self.send(ui, market))
                    .inner;
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        if let Some((_, notice)) = &self.preset_notice {
                            for (template, name) in notice {
                                let name = name.map(|name| l10n::text(ui.ctx(), name));
                                ui.label(
                                    RichText::new(l10n::format_text(
                                        ui.ctx(),
                                        template,
                                        &[("name", name.unwrap_or_default())],
                                    ))
                                    .color(ui.active_theme().ui.warning)
                                    .size(ui.active_theme().text.label),
                                );
                            }
                        }
                        self.form(ui, market, *compact)
                    });
                action
            }
            Tab::Dom => {
                if let Some(reason) = &self.dom_error {
                    ui.label(
                        RichText::new(l10n::text(ui.ctx(), reason))
                            .color(ui.active_theme().ui.error)
                            .size(ui.active_theme().text.label),
                    );
                }
                let height = ui.available_height().max(360.0);
                let ladder = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.set_height(height);
                        self.ladder.show(
                            ui,
                            &self.symbol,
                            market,
                            &mut self.quantity,
                            &mut self.time_in_force,
                        )
                    })
                    .inner;
                // A new order from the ladder waits for confirmation without one-click trading.
                match ladder {
                    Some(Action::Place(request)) => {
                        let bracketed = self.with_brackets(ui.ctx(), request, market);
                        self.dom_error = bracketed.as_ref().err().cloned();
                        match bracketed {
                            Ok(request) if *one_click => Some(Action::Place(request)),
                            Ok(request) => {
                                self.confirm = Some(request);
                                None
                            }
                            Err(_) => None,
                        }
                    }
                    Some(Action::Edit(order)) => {
                        self.edit(&order);
                        None
                    }
                    Some(Action::Cancel(ids)) => {
                        self.cancel = Some(ids);
                        None
                    }
                    action => action,
                }
            }
        };
        if self.confirm.as_ref().is_some_and(|request| {
            request.symbol != self.symbol
                || !market.rules_ready
                || !market.capabilities.accepts(&request.order_type)
                || !market.rules.time_in_force.contains(&request.time_in_force)
                || order_quantity(request.quantity, market.rules) != Ok(request.quantity)
                || (request.stop_loss.is_some()
                    || request.take_profit.is_some()
                    || !request.take_profit_levels.is_empty())
                    && !market.capabilities.brackets
                || !request.take_profit_levels.is_empty() && !levels_accepted(&market.capabilities)
                || market
                    .capabilities
                    .max_take_profit_levels
                    .is_some_and(|max| request.take_profit_levels.len() > max)
                || request
                    .take_profit_levels
                    .iter()
                    .any(|level| level.stop_loss.is_some())
                    && !market.capabilities.take_profit_level_stops
        }) {
            self.confirm = None;
        }
        if let Some(ids) = &mut self.cancel {
            ids.retain(|id| market.orders.iter().any(|order| order.id == *id));
            if ids.is_empty() {
                self.cancel = None;
            }
        }
        if let Some(ids) = &self.cancel {
            let mut open = true;
            let result = ConfirmDialog::new(
                "dom_cancel_confirm",
                "Cancel orders",
                l10n::format_text(
                    ui.ctx(),
                    "Cancel {count} working orders for {symbol}?",
                    &[
                        ("count", ids.len().to_string().as_str()),
                        ("symbol", self.symbol.as_str()),
                    ],
                ),
            )
            .confirm_text("Cancel orders")
            .cancel_text("Back")
            .show(ui.ctx(), &mut open);
            if result.is_confirmed() {
                action = self.cancel.take().map(Action::Cancel);
            } else if result.is_cancelled() || !open {
                self.cancel = None;
            }
        }
        if let Some(request) = &self.confirm {
            let mut open = true;
            let message = confirmation(
                ui.ctx(),
                request,
                &market.numbers(),
                decimals(market.rules.quantity_step),
            );
            let result = ConfirmDialog::new("order_ticket_confirm", "Place order", message)
                .confirm_text("Place order")
                .cancel_text("Back")
                .show(ui.ctx(), &mut open);
            if result.is_confirmed() {
                action = self.confirm.take().map(Action::Place);
            } else if result.is_cancelled() || !open {
                self.confirm = None;
            }
        }
        action
    }

    /// The symbol with the broker's status while it is not live, the menu of presets and
    /// one-click trading, the undock or dock button, and the close button.
    fn header(
        &mut self,
        ui: &mut Ui,
        market: &Market<'_>,
        presets: &mut BTreeMap<String, Vec<OrderPreset>>,
        one_click: &mut bool,
        compact: &mut bool,
        undocked: &mut bool,
    ) {
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if IconButton::new(&icons::CLOSE)
                    .icon_scale(1.0)
                    .tooltip("Close")
                    .show(ui)
                    .clicked()
                {
                    self.open = false;
                    self.editing = None;
                }
                let (icon, tooltip) = if *undocked {
                    (&DOCK_ICON, "Dock ticket")
                } else {
                    (&UNDOCK_ICON, "Undock ticket")
                };
                if IconButton::new(icon)
                    .icon_scale(1.0)
                    .tooltip(tooltip)
                    .show(ui)
                    .clicked()
                {
                    *undocked = !*undocked;
                }
                let more = IconButton::new(&icons::UI_MORE_HORIZONTAL)
                    .icon_scale(1.0)
                    .tooltip("More")
                    .show(ui);
                egui::Popup::menu(&more)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| self.more(ui, market, presets, one_click, compact));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (mark, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    paint_symbol_mark(
                        ui.painter(),
                        mark,
                        &self.symbol,
                        market.logo.map(ImageSource::from),
                    );
                    // A long symbol gives way, so that the status stays clear of the buttons.
                    let status = market.offline.as_ref().map_or(0.0, |state| {
                        let mut measure = ui.new_child(UiBuilder::new().invisible());
                        show_connection_status_with_label(&mut measure, state)
                            .rect
                            .width()
                            + ui.spacing().item_spacing.x
                    });
                    let width = (ui.available_width() - status).max(0.0);
                    ui.allocate_ui(vec2(width, ui.available_height()), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(&self.symbol)
                                    .strong()
                                    .size(SECTION_TITLE_SIZE),
                            )
                            .truncate(),
                        );
                    });
                    if let Some(state) = &market.offline {
                        show_connection_status_with_label(ui, state);
                    }
                });
            });
        });
    }

    fn more(
        &mut self,
        ui: &mut Ui,
        market: &Market<'_>,
        presets: &mut BTreeMap<String, Vec<OrderPreset>>,
        one_click: &mut bool,
        compact: &mut bool,
    ) {
        ui.checkbox(one_click, l10n::text(ui.ctx(), "One-click trading"))
            .on_hover_text(l10n::text(
                ui.ctx(),
                "Buy and Sell, and the depth ladder, place orders at once, without confirmation",
            ));
        ui.checkbox(compact, l10n::text(ui.ctx(), "Compact form"))
            .on_hover_text(l10n::text(
                ui.ctx(),
                "Show only the side, the order type, the price and the quantity above the send button",
            ));
        ui.separator();
        ui.weak(l10n::text(ui.ctx(), "Presets"));
        let mut saved = presets.remove(market.account).unwrap_or_default();
        if saved.is_empty() {
            ui.weak(l10n::text(ui.ctx(), "No presets saved"));
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(old, _)| !saved.iter().any(|p| &p.name == old))
        {
            self.renaming = None;
        }
        let selected = saved.iter().position(|preset| preset.applied);
        let mut applied = None;
        let mut remove = None;
        let mut rename = None;
        let mut cancel_rename = false;
        for (index, preset) in saved.iter().enumerate() {
            ui.horizontal(|ui| {
                if let Some((old, name)) = &mut self.renaming
                    && old == &preset.name
                {
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(old.as_str())
                            .desired_width(120.0),
                    )
                    .accessible_name(l10n::text(ui.ctx(), "New name"));
                    let name = name.trim();
                    let allowed = !name.is_empty()
                        && name != old.as_str()
                        && !saved.iter().any(|p| p.name == name);
                    if ui
                        .add_enabled(allowed, egui::Button::new(l10n::text(ui.ctx(), "Rename")))
                        .clicked()
                    {
                        rename = Some((index, name.to_owned()));
                    }
                    cancel_rename = ui.button(l10n::text(ui.ctx(), "Cancel")).clicked();
                } else {
                    if ui
                        .selectable_label(selected == Some(index), preset.name.as_str())
                        .clicked()
                    {
                        self.apply(preset, market);
                        applied = Some(index);
                    }
                    if IconButton::new(&icons::PENCIL)
                        .size(ButtonSize::SM)
                        .tooltip("Rename preset")
                        .show(ui)
                        .accessible_name(l10n::text(ui.ctx(), "Rename preset"))
                        .clicked()
                    {
                        self.renaming = Some((preset.name.clone(), String::new()));
                    }
                    if IconButton::new(&icons::TRASH)
                        .size(ButtonSize::SM)
                        .tooltip("Delete preset")
                        .show(ui)
                        .accessible_name(l10n::text(ui.ctx(), "Delete preset"))
                        .clicked()
                    {
                        remove = Some(index);
                    }
                }
            });
        }
        if let Some(chosen) = applied {
            for (index, preset) in saved.iter_mut().enumerate() {
                preset.applied = index == chosen;
            }
        }
        if let Some((index, name)) = rename {
            saved[index].name = name;
            self.renaming = None;
        }
        if cancel_rename {
            self.renaming = None;
        }
        if let Some(index) = remove {
            saved.remove(index);
        }
        ui.horizontal_wrapped(|ui| {
            ui.weak(l10n::text(ui.ctx(), "Keep in preset"));
            for (value, label, name) in [
                (
                    &mut self.preset_fields.quantity,
                    "Quantity",
                    "Keep quantity",
                ),
                (&mut self.preset_fields.exits, "Exits", "Keep exits"),
                (
                    &mut self.preset_fields.order_type,
                    "Order type",
                    "Keep order type",
                ),
                (
                    &mut self.preset_fields.time_in_force,
                    "Time in force",
                    "Keep time in force",
                ),
            ] {
                ui.checkbox(value, l10n::text(ui.ctx(), label))
                    .accessible_name(l10n::text(ui.ctx(), name));
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.preset_name)
                    .hint_text(l10n::text(ui.ctx(), "Preset name"))
                    .desired_width(120.0),
            )
            .accessible_name(l10n::text(ui.ctx(), "Preset name"));
            let name = self.preset_name.trim();
            let exists = saved.iter().any(|p| p.name == name);
            let fields = self.preset_fields;
            if ui
                .add_enabled(
                    !name.is_empty()
                        && (exists || saved.len() < 10)
                        && self.replacing.is_none()
                        && (fields.quantity
                            || fields.exits
                            || fields.order_type
                            || fields.time_in_force),
                    egui::Button::new(l10n::text(ui.ctx(), "Save")),
                )
                .clicked()
            {
                let preset = self.preset(ui.ctx(), name.to_owned(), market);
                if exists {
                    self.replacing = Some(preset);
                } else {
                    saved.push(preset);
                    self.preset_name.clear();
                }
            }
        });
        if saved.len() >= 10 {
            ui.weak(l10n::text(
                ui.ctx(),
                "You can save up to 10 presets per account",
            ));
        }
        if let Some(preset) = &self.replacing {
            ui.label(l10n::format_text(
                ui.ctx(),
                "Replace the preset {name}?",
                &[("name", &preset.name)],
            ));
            let exists = saved.iter().position(|p| p.name == preset.name);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        exists.is_some() || saved.len() < 10,
                        egui::Button::new(l10n::text(ui.ctx(), "Replace")),
                    )
                    .clicked()
                {
                    let mut preset = self.replacing.take().unwrap();
                    if let Some(index) = exists {
                        preset.applied = saved[index].applied;
                        saved[index] = preset;
                    } else {
                        saved.push(preset);
                    }
                    self.preset_name.clear();
                }
                if ui.button(l10n::text(ui.ctx(), "Cancel")).clicked() {
                    self.replacing = None;
                }
            });
        }
        if !saved.is_empty() {
            presets.insert(market.account.to_owned(), saved);
        }
    }

    /// The Order and DOM switch.
    fn switch(&mut self, ui: &mut Ui) {
        let theme = ui.active_theme();
        let (track, selected_fill) = track(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, track);
        let width = rect.width() / 2.0;
        for (index, (tab, label)) in [(Tab::Order, "Order"), (Tab::Dom, "DOM")]
            .into_iter()
            .enumerate()
        {
            let cell = Rect::from_min_size(
                rect.min + vec2(index as f32 * width, 0.0),
                vec2(width, rect.height()),
            );
            let selected = self.tab == tab;
            if hit(ui, cell, ("order_ticket_tab", index), label, Some(selected)).clicked() {
                self.tab = tab;
            }
            if selected {
                ui.painter()
                    .rect_filled(cell.shrink(3.0), 6.0, selected_fill);
            }
            text(
                ui,
                cell.center(),
                Align2::CENTER_CENTER,
                label,
                theme.text.title,
                if selected {
                    theme.ui.text
                } else {
                    theme.ui.text_secondary
                },
            );
        }
    }

    /// The full-width send button in the side's colour, or what keeps the order from being sent.
    fn send(&mut self, ui: &mut Ui, market: &Market<'_>) -> Option<Action> {
        let theme = ui.active_theme();
        let editing = self.editing.clone();
        let request = self.request(ui.ctx(), market).and_then(|request| {
            let Some(order) = &editing else {
                return Ok(request);
            };
            let mut changed = order.request.clone();
            let exit = order.request.position_bracket.is_some();
            // A position exit is sized by its position, so only its price and timing change.
            if exit && request.quantity != order.request.quantity {
                return Err("A position exit keeps its quantity".into());
            }
            // What the account does not change keeps the working order's own value.
            if market.capabilities.modify_quantity {
                changed.quantity = request.quantity;
            }
            if market.capabilities.modify_price {
                changed.order_type = request.order_type;
            }
            if market.capabilities.modify_validity {
                changed.time_in_force = request.time_in_force;
                changed.expires = request.expires;
            }
            // An account without bracket support, or one that does not change exits, keeps the
            // working order's own exits.
            if market.capabilities.brackets && market.capabilities.modify_brackets && !exit {
                changed.take_profit = request.take_profit;
                changed.take_profit_levels = request.take_profit_levels;
                changed.stop_loss = request.stop_loss;
            }
            if !market.capabilities.modify {
                return Err("The account does not support modifying orders".into());
            }
            if changed.quantity <= order.filled {
                return Err(l10n::format_text(
                    ui.ctx(),
                    "Enter more than the filled quantity of {quantity}",
                    &[(
                        "quantity",
                        market.numbers().quantity(
                            order.filled,
                            decimals(market.rules.quantity_step)
                                .max(quantity_decimals(order.filled)),
                        ),
                    )],
                ));
            }
            if changed == order.request {
                return Err("Change the order to modify it".into());
            }
            Ok(changed)
        });
        if let Some(order) = &editing {
            ui.weak(l10n::format_text(
                ui.ctx(),
                "Modifying order {id}",
                &[("id", &order.id.0)],
            ));
            if ui
                .small_button(l10n::text(ui.ctx(), "Stop editing"))
                .clicked()
            {
                self.end_edit();
                return None;
            }
        }
        if let Err(reason) = &request {
            ui.label(
                RichText::new(l10n::text(ui.ctx(), reason))
                    .color(theme.ui.error)
                    .size(ui.active_theme().text.label),
            );
        }
        let mut preview = None;
        if market.capabilities.preview
            && editing.is_none()
            && ui
                .add_enabled(
                    request.is_ok(),
                    egui::Button::new(l10n::text(ui.ctx(), "Preview order"))
                        .min_size(vec2(ui.available_width(), 32.0)),
                )
                .on_disabled_hover_text(l10n::text(ui.ctx(), "Fix the order to preview it"))
                .clicked()
        {
            preview = request.clone().ok().map(Action::Preview);
        }
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
        let name = if editing.is_some() {
            "Modify order"
        } else {
            side_name(self.side)
        };
        let detail = request.as_ref().map_or(String::new(), |request| {
            summary(
                ui.ctx(),
                request,
                &market.numbers(),
                decimals(market.rules.quantity_step).max(quantity_decimals(request.quantity)),
            )
        });
        let translated_label = format!("{} {detail}", l10n::text(ui.ctx(), name));
        response
            .widget_info(|| WidgetInfo::labeled(Role::Button, request.is_ok(), &translated_label));
        let mut fill = side_fill(&theme, self.side);
        if request.is_err() {
            fill = fill.gamma_multiply(0.5);
        } else if response.hovered() {
            fill = match self.side {
                crate::model::OrderSide::Buy => theme.ui.accent_hover,
                crate::model::OrderSide::Sell => theme.ui.danger_bg_hover,
            };
        }
        ui.painter().rect_filled(rect, 8.0, fill);
        let ink = match self.side {
            crate::model::OrderSide::Buy => theme.ui.accent_text,
            crate::model::OrderSide::Sell => theme.ui.danger_text,
        };
        let top = rect.center_top() + vec2(0.0, 8.0);
        text(ui, top, Align2::CENTER_TOP, name, theme.text.heading, ink);
        let bottom = rect.center_bottom() - vec2(0.0, 8.0);
        text(
            ui,
            bottom,
            Align2::CENTER_BOTTOM,
            &detail,
            theme.text.label,
            ink,
        );
        (response.clicked())
            .then_some(request.ok())
            .flatten()
            .map(|request| match editing {
                Some(order) => {
                    self.end_edit();
                    Action::Confirm(Box::new(crate::chart::TradingLineAction::Modify(
                        order, request,
                    )))
                }
                None => Action::Place(request),
            })
            .or(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Capabilities, Order, OrderId, OrderRequest, OrderSide, OrderType, TimeInForce, TradingRules,
    };
    use egui::pos2;
    use egui_kittest::kittest::{NodeT, Queryable};

    #[test]
    fn preset_names_are_shown_as_typed() {
        let rules = TradingRules::new("ES");
        let market = super::super::tests::market(&rules);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, (ticket, presets): &mut (OrderTicket, BTreeMap<String, Vec<OrderPreset>>)| {
                    ticket.more(ui, &market, presets, &mut false, &mut false);
                },
                (
                    OrderTicket::default(),
                    BTreeMap::from([("".into(), vec![OrderPreset::new("Market", 1.0)])]),
                ),
            );
        crate::localization::set_translator(&harness.ctx, |key| {
            (key == "Market").then(|| "Markt".to_owned())
        });
        harness.run();
        assert!(harness.query_by_label("Market").is_some());
        assert!(harness.query_by_label("Markt").is_none());
    }

    /// Presets follow the account, replacement waits and keeps its position, and rename changes
    /// only the name. Saving a new name at ten presets is disabled while replacement still works.
    #[test]
    fn presets_belong_to_their_account_ask_before_replacing_and_keep_fields_on_rename() {
        use super::super::{Bracket, BracketMode, Kind, PresetLevel, PresetSizing};
        let rules = TradingRules::new("ES");
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(vec2(700.0, 900.0))
            .build_ui_state(
                |ui,
                 (ticket, presets, account): &mut (
                    OrderTicket,
                    BTreeMap<String, Vec<OrderPreset>>,
                    &'static str,
                )| {
                    let mut market = super::super::tests::market(&rules);
                    market.account = account;
                    ticket.more(ui, &market, presets, &mut false, &mut false);
                },
                (
                    OrderTicket {
                        quantity: 2.0,
                        preset_name: "Scalp".into(),
                        ..OrderTicket::default()
                    },
                    BTreeMap::new(),
                    "stocks",
                ),
            );
        harness.run();
        harness.state_mut().0.preset_fields = super::super::PresetFields {
            quantity: false,
            exits: false,
            order_type: false,
            time_in_force: false,
        };
        harness.run();
        assert!(harness.get_by_label("Save").accesskit_node().is_disabled());
        harness.state_mut().0.preset_fields = super::super::PresetFields::default();
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(harness.state().1["stocks"][0].quantity, 2.0);
        harness.state_mut().2 = "crypto";
        harness.run();
        assert!(harness.query_by_label("Scalp").is_none());
        harness.get_by_label("No presets saved");
        assert!(!harness.state().1.contains_key("crypto"));
        harness.state_mut().2 = "stocks";
        harness
            .state_mut()
            .1
            .get_mut("stocks")
            .unwrap()
            .push(OrderPreset::new("Other", 1.0));
        harness.run();
        harness.get_by_label("Scalp").click();
        harness.run();
        assert_eq!(
            harness.state().1["stocks"]
                .iter()
                .map(|preset| preset.applied)
                .collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(
            harness.get_by_label("Scalp").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        harness.state_mut().0.quantity = 5.0;
        harness.state_mut().0.preset_name = "Scalp".into();
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(harness.state().1["stocks"][0].quantity, 2.0);
        harness.get_by_label("Cancel").click();
        harness.run();
        assert_eq!(harness.state().1["stocks"][0].quantity, 2.0);
        harness.get_by_label("Save").click();
        harness.run();
        harness.get_by_label("Replace").click();
        harness.run();
        assert_eq!(
            harness.state().1["stocks"]
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Scalp", "Other"]
        );
        assert_eq!(harness.state().1["stocks"][0].quantity, 5.0);
        assert!(harness.state().1["stocks"][0].applied);
        let mut kept = harness.state().1["stocks"][0].clone();
        kept.sizing = Some(PresetSizing::RiskPercent(1.0));
        kept.order_type = Some(Kind::Limit);
        kept.take_profit = Some(Bracket::new(BracketMode::Ticks, 8.0));
        kept.take_profit_levels = vec![PresetLevel::new(
            Bracket::new(BracketMode::Ticks, 16.0),
            50.0,
        )];
        kept.first_level_stop_loss = Some(Bracket::new(BracketMode::Ticks, 4.0));
        harness.state_mut().1.get_mut("stocks").unwrap()[0] = kept.clone();
        harness.state_mut().1.get_mut("stocks").unwrap().remove(1);
        harness.run();
        harness.get_by_label("Rename preset").click();
        harness.run();
        harness.get_by_label("New name").focus();
        harness.run();
        harness.get_by_label("New name").type_text("Swing");
        harness.run();
        harness.get_by_label("Rename").click();
        harness.run();
        kept.name = "Swing".into();
        assert_eq!(harness.state().1["stocks"], [kept.clone()]);
        harness
            .state_mut()
            .1
            .get_mut("stocks")
            .unwrap()
            .extend((1..10).map(|i| OrderPreset::new(format!("Other {i}"), 1.0)));
        harness.state_mut().0.preset_name = "Eleventh".into();
        harness.run();
        assert!(harness.get_by_label("Save").accesskit_node().is_disabled());
        harness.state_mut().0.preset_name = "Swing".into();
        harness.run();
        assert!(!harness.get_by_label("Save").accesskit_node().is_disabled());
        harness.state_mut().1.get_mut("stocks").unwrap().truncate(1);
        harness.run();
        harness.get_by_label("Rename preset").click();
        harness.run();
        harness
            .state_mut()
            .1
            .get_mut("stocks")
            .unwrap()
            .push(OrderPreset::new("Other", 1.0));
        harness.get_by_label("New name").focus();
        harness.run();
        harness.get_by_label("New name").type_text("Other");
        harness.run();
        assert!(
            harness
                .get_by_label("Rename")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("Cancel").click();
        harness.run();
        harness.state_mut().1.get_mut("stocks").unwrap().truncate(1);
        harness.run();
        harness.get_by_label("Delete preset").click();
        harness.run();
        assert!(!harness.state().1.contains_key("stocks"));
    }

    /// A preset the account or the order cannot take in full is applied in part, and the ticket
    /// names each parameter it left out until a preset that fits or another account replaces
    /// the notice.
    #[test]
    fn presets_name_the_parameters_they_cannot_apply() {
        use super::super::{Bracket, BracketMode, Kind, PresetLevel, PresetSizing};
        let rules = TradingRules::new("ES");
        let base = super::super::tests::market(&rules).capabilities;
        let ticks = |value| Bracket::new(BracketMode::Ticks, value);
        let trailing = OrderPreset {
            order_type: Some(Kind::TrailingStop),
            time_in_force: Some(TimeInForce::FillOrKill),
            ..OrderPreset::new("Preset 1", 1.0)
        };
        let fits = OrderPreset {
            order_type: Some(Kind::Limit),
            time_in_force: Some(TimeInForce::Day),
            ..OrderPreset::new("Preset 2", 1.0)
        };
        let risk = OrderPreset {
            sizing: Some(PresetSizing::RiskPercent(1.0)),
            stop_loss: Some(ticks(8.0)),
            ..OrderPreset::new("Preset 3", 1.0)
        };
        let levels = |stop_loss| OrderPreset {
            take_profit: Some(ticks(8.0)),
            take_profit_levels: vec![PresetLevel {
                stop_loss,
                ..PresetLevel::new(ticks(16.0), 50.0)
            }],
            ..OrderPreset::new("Preset 4", 1.0)
        };
        let stop = OrderPreset {
            order_type: Some(Kind::Stop),
            ..OrderPreset::new("Preset 5", 1.0)
        };
        let working = Order::new(
            OrderId::new("1"),
            OrderRequest::new("ES", OrderSide::Buy, 1.0, OrderType::Limit(99.5)),
            crate::model::OrderStatus::Working,
        );
        let mut exit_req = OrderRequest::new("ES", OrderSide::Sell, 2.5, OrderType::Stop(95.0));
        exit_req.position_bracket = Some(crate::model::PositionBracket::StopLoss);
        let working_exit = Order::new(
            OrderId::new("2"),
            exit_req,
            crate::model::OrderStatus::Working,
        );
        let working_trail = Order::new(
            OrderId::new("3"),
            OrderRequest::new(
                "ES",
                OrderSide::Buy,
                1.0,
                OrderType::TrailingStop {
                    distance: crate::model::TrailDistance::Ticks {
                        ticks: 10,
                        tick_size: 0.25,
                    },
                    activation: None,
                },
            ),
            crate::model::OrderStatus::Working,
        );
        let other_qty = OrderPreset::new("Preset 6", 5.0);
        for (row, (capabilities, editing, applied, switch, expected)) in [
            (
                base,
                None,
                vec![trailing.clone()],
                false,
                &[
                    "Order type Trailing stop is not available for this account",
                    "Time in force Fill or kill is not offered for this symbol",
                ][..],
            ),
            (base, None, vec![trailing.clone(), fits], false, &[]),
            (
                Capabilities {
                    brackets: false,
                    ..base
                },
                None,
                vec![risk.clone()],
                false,
                &[
                    "Risk sizing is not available for this order, so the quantity is in units",
                    "Take profit and stop loss are not available for this order",
                ],
            ),
            (
                base,
                None,
                vec![levels(None)],
                false,
                &[
                    "Take-profit levels are not available for this account, so the first take profit closes the whole order",
                ],
            ),
            (
                Capabilities {
                    take_profit_levels: true,
                    ..base
                },
                None,
                vec![levels(Some(ticks(4.0)))],
                false,
                &[
                    "A stop loss for each take-profit level is not available for this account, so the order's stop loss protects every level",
                ],
            ),
            (
                base,
                Some(&working),
                vec![stop],
                false,
                &["Order type Stop cannot be applied to a working order"],
            ),
            (
                base,
                Some(&working_exit),
                vec![other_qty],
                false,
                &["Quantity cannot be applied to a position exit"],
            ),
            (
                base,
                Some(&working_exit),
                vec![risk.clone()],
                false,
                &[
                    "Quantity cannot be applied to a position exit",
                    "Take profit and stop loss are not available for this order",
                ],
            ),
            (
                Capabilities {
                    trailing_stop: true,
                    ..base
                },
                Some(&working_trail),
                vec![risk],
                false,
                &[
                    "Risk sizing is not available for this order, so the quantity is in units",
                    "Take profit and stop loss are not available for this order",
                ],
            ),
            (base, None, vec![trailing.clone()], true, &[]),
        ]
        .into_iter()
        .enumerate()
        {
            let mut ticket = OrderTicket {
                open: true,
                symbol: "ES".into(),
                ..OrderTicket::default()
            };
            if let Some(order) = editing {
                ticket.edit(order);
            }
            let presets = BTreeMap::from([
                ("a".to_owned(), applied.clone()),
                ("b".to_owned(), applied.clone()),
            ]);
            let orders = vec![working.clone(), working_exit.clone(), working_trail.clone()];
            let mut harness = egui_kittest::Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(vec2(700.0, 900.0))
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui,
                     (ticket, presets, account): &mut (
                        OrderTicket,
                        BTreeMap<String, Vec<OrderPreset>>,
                        &'static str,
                    )| {
                        let mut market = super::super::tests::market(&rules);
                        market.capabilities = capabilities;
                        market.account = account;
                        market.orders = &orders;
                        ticket.show(ui, &market, presets, &mut false, &mut false, &mut false);
                    },
                    (ticket, presets, "a"),
                );
            harness.run();
            harness.get_by_label("More").click();
            harness.run();
            for preset in &applied {
                harness.get_by_label(&preset.name).click();
                harness.run();
            }
            if switch {
                harness.state_mut().2 = "b";
                harness.run();
            }
            let notice: Vec<String> = harness
                .query_all_by_role(egui::accesskit::Role::Label)
                .filter_map(|node| node.value())
                .filter(|text| {
                    ["not available", "not offered", "cannot be applied"]
                        .iter()
                        .any(|part| text.contains(part))
                })
                .collect();
            assert_eq!(notice, expected, "row {row}");
            if row == 0 {
                assert_eq!(harness.state().0.kind, Kind::Market);
                assert_eq!(harness.state().0.time_in_force, TimeInForce::Day);
            }
        }
    }

    /// The broker rules control visibility, and a wall time at UTC-5 reaches the broker at UTC.
    #[test]
    fn good_till_date_expiry_is_entered_in_the_charts_zone() {
        let mut rules = TradingRules::new("ES");
        rules.time_in_force.push(TimeInForce::GoodTillDate);
        let mut harness = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size(vec2(340.0, 1200.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (ticket, rules): &mut (OrderTicket, TradingRules)| {
                    let mut market = super::super::tests::market(rules);
                    market.timezone = crate::scales::TimezoneMode::Timezone(
                        crate::model::TimezoneId::fixed_offset(-5 * 3600).unwrap(),
                    );
                    ticket.show(
                        ui,
                        &market,
                        &mut BTreeMap::new(),
                        &mut false,
                        &mut false,
                        &mut false,
                    );
                },
                (
                    OrderTicket {
                        symbol: "ES".into(),
                        time_in_force: TimeInForce::GoodTillDate,
                        ..OrderTicket::default()
                    },
                    rules,
                ),
            );
        harness.run();
        harness
            .get_by_role_and_label(egui::Role::TextInput, "Expiry")
            .focus();
        harness.run();
        harness
            .get_by_role_and_label(egui::Role::TextInput, "Expiry")
            .type_text("2026-12-01 16:00");
        harness.run();
        let (ticket, rules) = harness.state();
        let market = super::super::tests::market(rules);
        assert_eq!(
            ticket.request(&harness.ctx, &market).unwrap().expires,
            Some("2026-12-01T21:00:00Z".parse().unwrap())
        );
        harness.state_mut().1.time_in_force = vec![TimeInForce::Day];
        harness.run();
        assert!(harness.query_by_label("Expiry").is_none());
        assert_eq!(harness.state().0.time_in_force, TimeInForce::Day);
    }

    /// Without the account's capability the ticket shows no trailing stop; with it, the
    /// Trailing tab offers the distance and the activation price and sends a trailing stop.
    #[test]
    fn the_trailing_tab_needs_the_capability() {
        let rules = TradingRules::new("ES");
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for accepted in [false, true] {
                let mut harness = egui_kittest::Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(vec2(340.0, 1200.0))
                    .with_accessibility_check(false)
                    .build_ui_state(
                        |ui, (ticket, accepted): &mut (OrderTicket, bool)| {
                            let mut market = super::super::tests::market(&rules);
                            market.capabilities.trailing_stop = *accepted;
                            ticket.show(
                                ui,
                                &market,
                                &mut BTreeMap::new(),
                                &mut false,
                                &mut false,
                                &mut false,
                            );
                        },
                        (
                            OrderTicket {
                                symbol: "ES".into(),
                                ..OrderTicket::default()
                            },
                            accepted,
                        ),
                    );
                crate::theme::apply_to_egui(&harness.ctx, &theme);
                harness.run();
                if !accepted {
                    assert!(harness.query_by_label("Trailing").is_none());
                    continue;
                }
                harness.get_by_label("Trailing").click();
                harness.run();
                harness.get_by_label("Trailing distance");
                harness.get_by_role_and_label(egui::Role::Switch, "Activation price");
                harness.get_by_label("Buy 1 ES TRAIL 10 ticks");
            }
        }
    }

    /// Every input of the Order tab and of the depth ladder is named after the caption drawn
    /// for it, in the plain, compact, levels, trailing and DOM forms, so the accessibility check
    /// passes; the time in force menu is found and opened by its name. A field added or changed
    /// without a name, or tied to the wrong caption, fails the check or the list of names.
    #[test]
    fn the_ticket_names_its_fields_in_every_form() {
        use super::super::{Bracket, BracketMode, PresetLevel};
        let mut rules = TradingRules::new("ES");
        rules.time_in_force.push(TimeInForce::GoodTillCancelled);
        let ticks = |value| Bracket::new(BracketMode::Ticks, value);
        let base = || OrderTicket {
            symbol: "ES".into(),
            ..OrderTicket::default()
        };
        let mut level = PresetLevel::new(ticks(8.0), 50.0);
        level.stop_loss = Some(ticks(4.0));
        // row, capabilities, ticket, compact -> names of every text input.
        type Row<'a> = (
            &'a str,
            fn(&mut Capabilities),
            OrderTicket,
            bool,
            &'a [&'a str],
        );
        let rows: [Row; 5] = [
            (
                "plain",
                |capabilities| capabilities.brackets = false,
                base(),
                false,
                &["Units"],
            ),
            (
                "compact",
                |_| {},
                OrderTicket {
                    kind: Kind::Limit,
                    price: 99.0,
                    ..base()
                },
                true,
                &["Price", "Units"],
            ),
            (
                "levels",
                |capabilities| {
                    capabilities.stop_limit = true;
                    capabilities.take_profit_levels = true;
                    capabilities.take_profit_level_stops = true;
                },
                OrderTicket {
                    kind: Kind::StopLimit,
                    price: 101.0,
                    limit: 101.0,
                    quantity: 2.0,
                    take_profit: (true, ticks(4.0)),
                    stop_loss: (true, ticks(8.0)),
                    first_level_stop_loss: Some(ticks(2.0)),
                    levels: vec![level],
                    ..base()
                },
                false,
                &[
                    "Stop price",
                    "Limit price",
                    "Units",
                    "Risk, % balance",
                    "Take profit 1, ticks",
                    "Take profit 1, % of the quantity",
                    "Stop loss 1, ticks",
                    "Stop loss, ticks",
                    "Take profit 2, ticks",
                    "Take profit 2, % of the quantity",
                    "Stop loss 2, ticks",
                ],
            ),
            (
                "trailing",
                |capabilities| capabilities.trailing_stop = true,
                OrderTicket {
                    kind: Kind::TrailingStop,
                    activation: (true, 101.0),
                    ..base()
                },
                false,
                &["Trailing distance", "Activation price", "Units"],
            ),
            (
                "dom",
                |_| {},
                OrderTicket {
                    tab: Tab::Dom,
                    ..base()
                },
                false,
                &["Quantity"],
            ),
        ];
        for (row, capabilities, ticket, compact, names) in rows {
            let mut harness = egui_kittest::Harness::builder()
                .allow_missing_glyphs()
                .with_size(vec2(340.0, 1600.0))
                .build_ui_state(
                    |ui, (ticket, compact): &mut (OrderTicket, bool)| {
                        let mut market = super::super::tests::market(&rules);
                        capabilities(&mut market.capabilities);
                        ticket.show(
                            ui,
                            &market,
                            &mut BTreeMap::new(),
                            &mut false,
                            compact,
                            &mut false,
                        );
                    },
                    (ticket, compact),
                );
            harness.run();
            assert_eq!(
                harness.query_all_by_role(Role::TextInput).count(),
                names.len(),
                "{row}"
            );
            for name in names {
                harness.get_by_role_and_label(Role::TextInput, name);
            }
            if compact {
                continue;
            }
            if harness.state().0.tab == Tab::Dom {
                // The ladder shows its time in force menu under Details.
                harness
                    .get_by_role_and_label(Role::Button, "Details")
                    .click();
                harness.run();
            }
            harness
                .get_by_role_and_label(Role::ComboBox, "Time in force")
                .click();
            harness.run();
            harness
                .get_by_role_and_label(Role::Button, "Good till cancelled")
                .click();
            harness.run();
            assert_eq!(
                harness.state().0.time_in_force,
                TimeInForce::GoodTillCancelled,
                "{row}"
            );
        }
    }

    /// Guards the type a ticket opens on: Buy asks for a market order, and on an account
    /// without market orders the ticket selects the first type it accepts, keeping the side,
    /// quantity and price, as it does when the account withdraws the selected type. Before
    /// the account reports what it accepts, the requested type stays. A regression opens the
    /// ticket with no type tab selected and a Buy button that cannot send.
    #[test]
    fn the_ticket_selects_a_type_the_account_accepts() {
        let rules = TradingRules::new("ES");
        let mut ticket = OrderTicket::default();
        ticket.open(&OrderRequest::new(
            "ES",
            OrderSide::Buy,
            1.0,
            OrderType::Market,
        ));
        let mut harness = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size(vec2(340.0, 1200.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (ticket, capabilities): &mut (OrderTicket, Capabilities)| {
                    let mut market = super::super::tests::market(&rules);
                    market.capabilities = *capabilities;
                    ticket.show(
                        ui,
                        &market,
                        &mut BTreeMap::new(),
                        &mut false,
                        &mut false,
                        &mut false,
                    );
                },
                (ticket, Capabilities::none()),
            );
        harness.run();
        assert_eq!(harness.state().0.kind, Kind::Market);
        let limit_and_stop = Capabilities {
            limit: true,
            stop: true,
            brackets: true,
            ..Capabilities::none()
        };
        for (capabilities, tab, order) in [
            (limit_and_stop, "Limit", "Buy 1 ES @ 100.00 LIMIT"),
            (
                Capabilities {
                    limit: false,
                    ..limit_and_stop
                },
                "Stop",
                "Buy 1 ES @ 100.00 STOP",
            ),
        ] {
            harness.state_mut().1 = capabilities;
            harness.run();
            assert_eq!(
                harness.get_by_label(tab).accesskit_node().toggled(),
                Some(egui::accesskit::Toggled::True),
                "{tab}"
            );
            assert!(
                !harness.get_by_label(order).accesskit_node().is_disabled(),
                "{order}"
            );
        }
    }

    #[test]
    fn short_tickets_keep_order_controls_reachable() {
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for tab in [Tab::Order, Tab::Dom] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                let mut ticket = OrderTicket::default();
                ticket.open(&OrderRequest::new(
                    "ES",
                    OrderSide::Buy,
                    1.0,
                    OrderType::StopLimit {
                        stop: 100.0,
                        limit: 101.0,
                    },
                ));
                let mut rules = TradingRules::new("ES");
                rules.time_in_force.push(TimeInForce::GoodTillCancelled);
                let market = Market {
                    symbol: "ES",
                    formatter: None,
                    pip_value: None,
                    last: Some(100.0),
                    bid: None,
                    ask: None,
                    tick: 0.25,
                    tick_tiers: &[],
                    decimals: 2,
                    currency: "USD",
                    balance: None,
                    available_funds: None,
                    rules: &rules,
                    rules_ready: true,
                    offline: None,
                    capabilities: Capabilities {
                        market: true,
                        limit: true,
                        stop: true,
                        stop_limit: true,
                        brackets: true,
                        ..Capabilities::none()
                    },
                    ladder: None,
                    ladder_unavailable: None,
                    highlights: Vec::new(),
                    orders: &[],
                    positions: &[],
                    trades: &[],
                    session_open: None,
                    last_fill: None,
                    pnl_unit: crate::chart::PnlUnit::Money,
                    logo: None,
                    account: "",
                    timezone: crate::scales::TimezoneMode::Utc,
                };
                ticket.tab = tab;
                let mut visible_submit = false;
                for pass in 0..12 {
                    let output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(320.0, 240.0),
                            )),
                            events: if pass > 2 {
                                vec![
                                    egui::Event::PointerMoved(egui::pos2(160.0, 130.0)),
                                    egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point,
                                        source: egui::MouseWheelSource::Wheel,
                                        phase: egui::TouchPhase::Move,
                                        delta: egui::vec2(0.0, -400.0),
                                        modifiers: Default::default(),
                                    },
                                ]
                            } else {
                                vec![]
                            },
                            ..Default::default()
                        },
                        |ui| {
                            ticket.show(
                                ui,
                                &market,
                                &mut std::collections::BTreeMap::new(),
                                &mut false,
                                &mut false,
                                &mut false,
                            );
                        },
                    );
                    for shape in &output.shapes {
                        if let egui::Shape::Text(text) = &shape.shape
                            && (text.galley.text().starts_with("1 ES @")
                                || text.galley.text() == "Buy Mkt")
                        {
                            let rect = text.galley.rect.translate(text.pos.to_vec2());
                            visible_submit |= shape.clip_rect.contains_rect(rect)
                                && ctx.content_rect().contains_rect(rect);
                        }
                    }
                    output.drop_without_applying_deltas();
                }
                assert!(
                    visible_submit,
                    "the submit button must be reachable in a short window"
                );
                for price in [0.0, -1.0] {
                    ticket.open(&OrderRequest::new(
                        "ES",
                        OrderSide::Buy,
                        1.0,
                        OrderType::Limit(price),
                    ));
                    ctx.run_ui(egui::RawInput::default(), |ui| {
                        ticket.show(
                            ui,
                            &market,
                            &mut std::collections::BTreeMap::new(),
                            &mut false,
                            &mut false,
                            &mut false,
                        );
                    })
                    .drop_without_applying_deltas();
                    assert_eq!(
                        ticket.price, price,
                        "an invalid entered price must not become the market price"
                    );
                    assert!(ticket.request(&egui::Context::default(), &market).is_err());
                }
            }
        }
    }

    /// Guards the depth ladder's money path: a click in the bid column buys and one in the ask
    /// column sells, with a limit order at or inside the touch and a stop order beyond it, and the
    /// order waits for confirmation unless one-click trading is on. Swapping limit and stop sends
    /// an order that fills at once; skipping the confirmation trades on a stray click.
    #[test]
    fn ladder_clicks_place_limits_inside_the_market_and_stops_beyond_it() {
        let rules = TradingRules::new("ES");
        let mut capabilities = Capabilities::none();
        (capabilities.market, capabilities.limit, capabilities.stop) = (true, true, true);
        let working = [Order::new(
            OrderId::new("bid"),
            OrderRequest::new("ES", OrderSide::Buy, 1.0, OrderType::Limit(99.5)),
            crate::model::OrderStatus::Working,
        )];
        let market = Market {
            symbol: "ES",
            formatter: None,
            pip_value: None,
            last: Some(100.0),
            bid: Some(100.0),
            ask: Some(100.25),
            tick: 0.25,
            tick_tiers: &[],
            decimals: 2,
            currency: "USD",
            balance: None,
            available_funds: None,
            capabilities,
            rules: &rules,
            rules_ready: true,
            offline: None,
            ladder: None,
            ladder_unavailable: None,
            highlights: Vec::new(),
            orders: &working,
            positions: &[],
            trades: &[],
            session_open: None,
            last_fill: None,
            pnl_unit: crate::chart::PnlUnit::Money,
            logo: None,
            account: "",
            timezone: crate::scales::TimezoneMode::Utc,
        };
        let cases = [
            ("Bid size", "99.50", "ctrl", false, true, None),
            (
                "Bid size",
                "99.50",
                "click",
                false,
                true,
                Some((OrderSide::Buy, OrderType::Limit(99.5))),
            ),
            (
                "Bid size",
                "100.50",
                "click",
                false,
                true,
                Some((OrderSide::Buy, OrderType::Limit(100.5))),
            ),
            (
                "Bid size",
                "100.50",
                "ctrl",
                false,
                true,
                Some((OrderSide::Buy, OrderType::Stop(100.5))),
            ),
            ("Bid size", "100.25", "ctrl", false, true, None),
            (
                "Ask size",
                "99.50",
                "ctrl",
                false,
                true,
                Some((OrderSide::Sell, OrderType::Stop(99.5))),
            ),
            ("Ask size", "100.00", "ctrl", false, true, None),
            (
                "Ask size",
                "99.75",
                "click",
                false,
                true,
                Some((OrderSide::Sell, OrderType::Limit(99.75))),
            ),
            (
                "Bid size",
                "99.50",
                "Buy limit 99.50",
                false,
                true,
                Some((OrderSide::Buy, OrderType::Limit(99.5))),
            ),
            (
                "Bid size",
                "99.50",
                "Sell stop 99.50",
                false,
                true,
                Some((OrderSide::Sell, OrderType::Stop(99.5))),
            ),
            ("Bid size", "99.50", "Buy stop 99.50", false, true, None),
            (
                "View",
                "99.50",
                "Sell stop limit 99.50",
                true,
                true,
                Some((
                    OrderSide::Sell,
                    OrderType::StopLimit {
                        stop: 99.5,
                        limit: 99.5,
                    },
                )),
            ),
            (
                "Bid size",
                "99.50",
                "click",
                false,
                false,
                Some((OrderSide::Buy, OrderType::Limit(99.5))),
            ),
            ("CXL All", "", "click", false, true, None),
        ];
        for (column, row, gesture, stop_limit, instant, expected) in cases {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            let market = Market {
                capabilities: Capabilities {
                    stop_limit,
                    ..capabilities
                },
                offline: market.offline.clone(),
                ladder: market.ladder.clone(),
                highlights: market.highlights.clone(),
                timezone: market.timezone.clone(),
                ..market
            };
            let mut ticket = OrderTicket {
                open: true,
                symbol: "ES".into(),
                tab: Tab::Dom,
                ..OrderTicket::default()
            };
            let mut one_click = instant;
            let mut frame = |events| {
                let mut action = None;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(340.0, 900.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = ticket.show(
                            ui,
                            &market,
                            &mut std::collections::BTreeMap::new(),
                            &mut one_click,
                            &mut false,
                            &mut false,
                        )
                    },
                );
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.galley.rect.translate(text.pos.to_vec2()).center(),
                        )),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                (action, labels)
            };
            let find = |labels: &[(String, egui::Pos2)], label: &str| {
                labels
                    .iter()
                    .find(|(text, _)| text == label)
                    .unwrap_or_else(|| panic!("missing {label}: {labels:?}"))
                    .1
            };
            frame(vec![]);
            let labels = frame(vec![]).1;
            let cell = if row.is_empty() {
                find(&labels, column)
            } else {
                pos2(find(&labels, column).x, find(&labels, row).y)
            };
            let modifiers = if gesture == "ctrl" {
                egui::Modifiers::COMMAND
            } else {
                egui::Modifiers::NONE
            };
            frame(vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(cell),
            ]);
            frame(vec![]);
            if expected.is_none() && matches!(gesture, "click" | "ctrl") && !row.is_empty() {
                let labels = frame(vec![]).1;
                let reason = if column == "Bid size" {
                    "A buy stop must lie above the market"
                } else {
                    "A sell stop must lie below the market"
                };
                assert!(labels.iter().any(|(text, _)| text == reason), "{labels:?}");
            }
            let button = |pos, button, pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            let menu = !matches!(gesture, "click" | "ctrl");
            let kind = if menu {
                egui::PointerButton::Secondary
            } else {
                egui::PointerButton::Primary
            };
            frame(vec![button(cell, kind, true)]);
            let (mut action, _) = frame(vec![button(cell, kind, false)]);
            if menu {
                let labels = frame(vec![]).1;
                for label in [
                    "Buy limit 99.50",
                    "Sell limit 99.50",
                    "Buy stop 99.50",
                    "Sell stop 99.50",
                ] {
                    find(&labels, label);
                }
                assert_eq!(
                    labels
                        .iter()
                        .any(|(text, _)| text == "Sell stop limit 99.50"),
                    stop_limit
                );
                let choice = find(&labels, gesture);
                frame(vec![egui::Event::PointerMoved(choice)]);
                frame(vec![button(choice, egui::PointerButton::Primary, true)]);
                action = frame(vec![button(choice, egui::PointerButton::Primary, false)]).0;
            }
            let expected =
                expected.map(|(side, order_type)| OrderRequest::new("ES", side, 1.0, order_type));
            if row.is_empty() {
                assert_eq!(action, None, "bulk cancellation waits for confirmation");
                assert_eq!(ticket.cancel, Some(vec![OrderId::new("bid")]));
            } else if instant {
                assert_eq!(
                    action,
                    expected.map(Action::Place),
                    "{gesture}: {column} at {row}"
                );
                assert_eq!(ticket.confirm, None);
            } else {
                assert_eq!(action, None);
                assert_eq!(ticket.confirm, expected);
            }
        }
    }
    /// Tag gestures open one modification, keep order metadata and a position exit's quantity,
    /// and respect account support.
    #[test]
    fn ladder_tags_open_their_order_for_one_modification() {
        use crate::chart::TradingLineAction;
        use crate::model::{OrderStatus, PositionBracket};
        for (gesture, modify, expiry, exit) in [
            ("tab-click", true, false, false),
            ("click", true, false, false),
            ("click", false, false, false),
            ("menu", false, false, false),
            ("click", true, true, false),
            ("click", true, false, true),
        ] {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            let mut rules = TradingRules::new("ES");
            rules.time_in_force.push(TimeInForce::GoodTillDate);
            let mut request = OrderRequest::new("ES", OrderSide::Buy, 1.0, OrderType::Limit(99.5));
            if exit {
                request.position_bracket = Some(PositionBracket::TakeProfit);
            } else {
                request.take_profit = Some(110.0);
            }
            if expiry {
                request.time_in_force = TimeInForce::GoodTillDate;
                request.expires = Some("2026-12-01T21:00:00Z".parse().unwrap());
            }
            let order = Order::new(OrderId::new("bid"), request, OrderStatus::Working);
            let orders = [order.clone()];
            let market = Market {
                symbol: "ES",
                formatter: None,
                pip_value: None,
                last: Some(100.0),
                bid: Some(100.0),
                ask: Some(100.25),
                tick: 0.25,
                tick_tiers: &[],
                decimals: 2,
                currency: "USD",
                balance: None,
                available_funds: None,
                capabilities: Capabilities {
                    market: true,
                    limit: true,
                    stop: true,
                    modify,
                    ..Capabilities::none()
                },
                rules: &rules,
                rules_ready: true,
                offline: None,
                ladder: None,
                ladder_unavailable: None,
                highlights: Vec::new(),
                orders: &orders,
                positions: &[],
                trades: &[],
                session_open: None,
                last_fill: None,
                pnl_unit: crate::chart::PnlUnit::Money,
                logo: None,

                account: "",
                timezone: crate::scales::TimezoneMode::Utc,
            };
            let mut ticket = OrderTicket {
                open: true,
                symbol: "ES".into(),
                tab: if gesture == "tab-click" {
                    Tab::Order
                } else {
                    Tab::Dom
                },
                ..Default::default()
            };
            let frame = |ticket: &mut OrderTicket, market: &Market<'_>, events| {
                let mut action = None;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(340.0, 900.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = ticket.show(
                            ui,
                            market,
                            &mut std::collections::BTreeMap::new(),
                            &mut true,
                            &mut false,
                            &mut false,
                        )
                    },
                );
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.galley.rect.translate(text.pos.to_vec2()).center(),
                        )),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                (action, labels)
            };
            let find = |labels: &[(String, egui::Pos2)], label: &str| {
                labels
                    .iter()
                    .find(|(text, _)| text == label)
                    .unwrap_or_else(|| panic!("missing {label}: {labels:?}"))
                    .1
            };
            let click = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut ticket, &market, vec![]);
            let mut labels = frame(&mut ticket, &market, vec![]).1;
            if gesture == "tab-click" {
                let tab = find(&labels, "DOM");
                frame(&mut ticket, &market, vec![egui::Event::PointerMoved(tab)]);
                frame(&mut ticket, &market, vec![click(tab, true)]);
                frame(&mut ticket, &market, vec![click(tab, false)]);
                labels = frame(&mut ticket, &market, vec![]).1;
            }
            let tag = find(&labels, "LIMIT");
            frame(&mut ticket, &market, vec![egui::Event::PointerMoved(tag)]);
            let labels = frame(&mut ticket, &market, vec![]).1;
            if gesture != "tab-click" {
                let hint = labels
                    .iter()
                    .find(|(text, _)| text.contains("right-click to cancel"))
                    .expect("order hint");
                assert_eq!(hint.0.contains("Drag to move"), modify);
                assert_eq!(
                    hint.0
                        .contains("The account does not support modifying orders"),
                    !modify
                );
            }
            frame(&mut ticket, &market, vec![click(tag, true)]);
            frame(&mut ticket, &market, vec![click(tag, false)]);
            if gesture == "menu" {
                let labels = frame(&mut ticket, &market, vec![]).1;
                let edit = find(&labels, "Edit order");
                frame(&mut ticket, &market, vec![egui::Event::PointerMoved(edit)]);
                frame(&mut ticket, &market, vec![click(edit, true)]);
                frame(&mut ticket, &market, vec![click(edit, false)]);
            }
            assert_eq!(
                ticket.tab,
                if modify { Tab::Order } else { Tab::Dom },
                "{gesture}"
            );
            assert_eq!(ticket.editing.as_ref(), modify.then_some(&order));
            if !modify || gesture == "menu" {
                continue;
            }
            frame(&mut ticket, &market, vec![]);
            let labels = frame(&mut ticket, &market, vec![]).1;
            assert!(
                labels
                    .iter()
                    .any(|(text, _)| text == "Change the order to modify it"),
                "{labels:?}"
            );
            let send = find(&labels, "Modify order");
            frame(&mut ticket, &market, vec![egui::Event::PointerMoved(send)]);
            frame(&mut ticket, &market, vec![click(send, true)]);
            assert_eq!(
                frame(&mut ticket, &market, vec![click(send, false)]).0,
                None
            );
            ticket.quantity = 2.0;
            if exit {
                // A position exit keeps its quantity; only its price can change.
                let labels = frame(&mut ticket, &market, vec![]).1;
                find(&labels, "A position exit keeps its quantity");
                let send = find(&labels, "Modify order");
                frame(&mut ticket, &market, vec![egui::Event::PointerMoved(send)]);
                frame(&mut ticket, &market, vec![click(send, true)]);
                assert_eq!(
                    frame(&mut ticket, &market, vec![click(send, false)]).0,
                    None
                );
                ticket.quantity = 1.0;
                ticket.price = 99.75;
                let labels = frame(&mut ticket, &market, vec![]).1;
                let send = find(&labels, "Modify order");
                frame(&mut ticket, &market, vec![egui::Event::PointerMoved(send)]);
                frame(&mut ticket, &market, vec![click(send, true)]);
                let mut changed = order.request.clone();
                changed.order_type = OrderType::Limit(99.75);
                assert_eq!(
                    frame(&mut ticket, &market, vec![click(send, false)]).0,
                    Some(Action::Confirm(Box::new(TradingLineAction::Modify(
                        order.clone(),
                        changed
                    ))))
                );
                continue;
            }
            if expiry {
                ticket.expires = Some("2026-12-01T22:00:00Z".parse().unwrap());
            }
            let labels = frame(&mut ticket, &market, vec![]).1;
            let send = find(&labels, "Modify order");
            frame(&mut ticket, &market, vec![egui::Event::PointerMoved(send)]);
            frame(&mut ticket, &market, vec![click(send, true)]);
            let action = frame(&mut ticket, &market, vec![click(send, false)]).0;
            let mut changed = order.request.clone();
            changed.quantity = 2.0;
            if expiry {
                changed.expires = Some("2026-12-01T22:00:00Z".parse().unwrap());
            }
            assert_eq!(
                action,
                Some(Action::Confirm(Box::new(TradingLineAction::Modify(
                    order.clone(),
                    changed
                ))))
            );
            assert_eq!(ticket.editing, None);
            assert_eq!(ticket.tab, Tab::Dom);

            ticket.edit(&order);
            let without_modify = Market {
                capabilities: Capabilities {
                    modify: false,
                    ..market.capabilities
                },
                ..market
            };
            let labels = frame(&mut ticket, &without_modify, vec![]).1;
            assert!(
                labels
                    .iter()
                    .any(|(text, _)| text == "The account does not support modifying orders")
            );
            let gone = Market {
                orders: &[],
                ..without_modify
            };
            assert_eq!(frame(&mut ticket, &gone, vec![]).0, None);
            assert_eq!(ticket.editing, None);
            assert_eq!(ticket.tab, Tab::Dom);
        }
    }

    /// Guards the account panel's and the chart's Modify actions: each opens the working order
    /// in the ticket's modify mode, and the confirmed change reaches the broker as exactly one
    /// modification with the time in force, trailing distance and activation, a removed level,
    /// an added take profit, and an exit's own quantity. An order of another symbol opens once
    /// the chart shows it, keeping its time in force before the rules arrive, and never after the
    /// chart moved to a third symbol. A regression opens no ticket, drops or resets a field,
    /// resizes an exit, or sends twice or without confirmation.
    #[test]
    fn edit_actions_open_the_ticket_and_send_one_modification() {
        use crate::model::{
            Account, OrderStatus, Position, PositionBracket, TakeProfitLevel, TrailDistance,
        };
        use crate::services::AccountEvent;
        use crate::ui::trading::tests::Recorder;
        use crate::ui::trading::{AccountPanelAction, Trading};
        use crate::ui_kit::notifications::Toasts;
        use crate::widget::Chart;
        use std::sync::Arc;
        type State = (Trading, Chart, bool, Option<AccountPanelAction>);
        let request =
            |side, quantity, order_type| OrderRequest::new("SYM", side, quantity, order_type);
        let trailing = request(
            OrderSide::Buy,
            1.0,
            OrderType::TrailingStop {
                distance: TrailDistance::Ticks {
                    ticks: 10,
                    tick_size: 0.01,
                },
                activation: None,
            },
        );
        let mut levels = request(OrderSide::Buy, 2.0, OrderType::Limit(99.0));
        levels.take_profit_levels = vec![
            TakeProfitLevel::new(105.0, 1.0),
            TakeProfitLevel::new(107.0, 1.0),
        ];
        let mut exit = request(OrderSide::Sell, 2.5, OrderType::Stop(95.0));
        exit.position_bracket = Some(PositionBracket::StopLoss);
        let mut other = OrderRequest::new("OTHER", OrderSide::Buy, 1.0, OrderType::Limit(99.0));
        other.time_in_force = TimeInForce::GoodTillCancelled;
        let with = |request: &OrderRequest, change: fn(&mut OrderRequest)| {
            let mut request = request.clone();
            change(&mut request);
            request
        };
        fn type_into(
            harness: &mut egui_kittest::Harness<'_, State>,
            current: &str,
            index: usize,
            value: &str,
        ) {
            let field = harness
                .query_all_by_role(egui::Role::TextInput)
                .filter(|node| node.value().as_deref() == Some(current))
                .nth(index)
                .unwrap_or_else(|| panic!("TextInput {current:?} #{index}"));
            assert!(
                !field.accesskit_node().is_disabled(),
                "TextInput {current:?} #{index} disabled"
            );
            field.focus();
            // A focused field keeps repainting for its cursor, so the frames are counted.
            harness.run_steps(2);
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            harness
                .query_all_by_role(egui::Role::TextInput)
                .filter(|node| node.value().as_deref() == Some(current))
                .nth(index)
                .unwrap_or_else(|| panic!("focused TextInput {current:?} #{index}"))
                .type_text(value);
            harness.run_steps(2);
        }
        // (entry, working order, the user's change in the ticket, expected modification)
        type Row = (
            &'static str,
            OrderRequest,
            fn(&mut egui_kittest::Harness<'_, State>),
            Option<OrderRequest>,
        );
        let rows: [Row; 6] = [
            (
                "panel",
                trailing.clone(),
                |harness| {
                    harness
                        .query_all_by_role(egui::Role::ComboBox)
                        .find(|node| node.value().as_deref() == Some("Day"))
                        .expect("Time in force combo")
                        .click();
                    harness.run_steps(2);
                    harness
                        .get_by_role_and_label(egui::Role::Button, "Good till cancelled")
                        .click();
                    harness.run_steps(2);
                    type_into(harness, "10", 0, "12");
                    harness
                        .get_by_role_and_label(egui::Role::Switch, "Activation price")
                        .click();
                    harness.run_steps(2);
                    type_into(harness, "115.00", 0, "101.00");
                },
                Some(with(&trailing, |r| {
                    r.order_type = OrderType::TrailingStop {
                        distance: TrailDistance::Ticks {
                            ticks: 12,
                            tick_size: 0.01,
                        },
                        activation: Some(101.0),
                    };
                    r.time_in_force = TimeInForce::GoodTillCancelled;
                })),
            ),
            (
                "Modify order",
                levels.clone(),
                |harness| {
                    harness
                        .get_by_role_and_label(egui::Role::Button, "Remove level")
                        .click();
                    harness.run_steps(2);
                },
                Some(with(&levels, |r| {
                    r.take_profit_levels.clear();
                    r.take_profit = Some(105.0);
                })),
            ),
            (
                "Add take profit",
                request(OrderSide::Buy, 1.0, OrderType::Limit(95.0)),
                |harness| {
                    harness
                        .get_by_label("The take profit must lie on the profit side of the entry");
                    type_into(harness, "95.00", 1, "100.00");
                },
                Some(with(
                    &request(OrderSide::Buy, 1.0, OrderType::Limit(95.0)),
                    |r| r.take_profit = Some(100.0),
                )),
            ),
            (
                "panel",
                exit.clone(),
                |harness| type_into(harness, "95.00", 0, "96.00"),
                Some(with(&exit, |r| r.order_type = OrderType::Stop(96.0))),
            ),
            (
                "other",
                other.clone(),
                |harness| type_into(harness, "99.00", 0, "98.00"),
                Some(with(&other, |r| r.order_type = OrderType::Limit(98.0))),
            ),
            ("third", other.clone(), |_| {}, None),
        ];
        for (row, (entry, working, change, expected)) in rows.into_iter().enumerate() {
            let order = Order::new(OrderId::new("7"), working, OrderStatus::Working);
            let mut state = vec![AccountEvent::Order(order.clone())];
            if order.request.position_bracket.is_some() {
                state.push(AccountEvent::Position(Position::new("SYM", 2.5, 100.0)));
            }
            let broker = Arc::new(Recorder {
                brackets: true,
                state,
                ..Recorder::default()
            });
            let mut trading = Trading::default();
            trading.set_service(broker.clone());
            let ctx = egui::Context::default();
            trading.poll(&ctx, &mut Toasts::new());
            let capabilities = Capabilities {
                market: true,
                limit: true,
                stop: true,
                modify: true,
                brackets: true,
                trailing_stop: true,
                take_profit_levels: true,
                max_take_profit_levels: Some(3),
                ..Capabilities::none()
            };
            let account = AccountEvent::Account(Account::new("USD", 0.0, capabilities));
            trading.apply(&ctx, account, &mut Toasts::new());
            trading.display.label_alignment = crate::chart::TradingLabelAlignment::Left;
            let mut chart = crate::widget::test_frames::chart(&[90.0], &[115.0]);
            chart.symbol = "SYM".into();
            let mut harness = egui_kittest::Harness::builder()
                .allow_missing_glyphs()
                .with_size(egui::vec2(1200.0, 900.0))
                .with_context_setup(egui_extras::install_image_loaders)
                // The ticket's number fields have no accessible name yet, as in its other tests.
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, (trading, chart, panel, asked): &mut State| {
                        trading.poll(ui.ctx(), &mut Toasts::new());
                        if *panel {
                            let symbol = chart.symbol().to_owned();
                            if let Some(action) = trading.show_account_panel(ui, &symbol) {
                                *asked = Some(action);
                            }
                            return;
                        }
                        trading.show_ticket(ui, chart);
                        chart.show(ui);
                        trading.show(ui, chart);
                    },
                    (trading, chart, false, None),
                );
            harness.run();
            let answer = |harness: &mut egui_kittest::Harness<'_, State>, symbol: &str| {
                let mut rules = TradingRules::new(symbol);
                rules.time_in_force = vec![TimeInForce::Day, TimeInForce::GoodTillCancelled];
                let (asked, reply) = broker.rules.lock().unwrap().pop().expect("rules");
                assert_eq!(asked, symbol, "row {row}");
                reply.send(Ok(rules));
                harness.run();
            };
            answer(&mut harness, "SYM");
            if entry == "Add take profit" {
                harness.state_mut().0.ticket.exits_open = false;
            }
            if matches!(entry, "Modify order" | "Add take profit") {
                let point = harness
                    .output()
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "Limit" => {
                            Some(text.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                    .expect("order label");
                harness.hover_at(point);
                harness.run_steps(1);
                for pressed in [true, false] {
                    harness.event(egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                harness.run();
                harness
                    .get_by_role_and_label(egui::Role::Button, entry)
                    .click();
            } else {
                harness.state_mut().2 = true;
                harness.run();
                harness.get_by_label("Orders 1").click_accesskit();
                harness.run();
                harness.get_by_label("Modify order").click_accesskit();
            }
            harness.run();
            harness.state_mut().2 = false;
            harness.run();
            if matches!(entry, "other" | "third") {
                let (trading, _, _, asked) = harness.state();
                assert_eq!(
                    asked,
                    &Some(AccountPanelAction::SelectSymbol("OTHER".into())),
                    "row {row}"
                );
                assert_eq!(trading.ticket.editing, None, "row {row}");
                if entry == "third" {
                    harness.state_mut().1.symbol = "THIRD".into();
                    harness.run();
                }
                harness.state_mut().1.symbol = "OTHER".into();
                harness.run();
                if entry == "other" {
                    let ticket = &harness.state().0.ticket;
                    assert!(!harness.state().0.rules_ready, "row {row}");
                    assert_eq!(ticket.editing.as_ref(), Some(&order), "row {row}");
                    assert_eq!(
                        ticket.time_in_force,
                        TimeInForce::GoodTillCancelled,
                        "row {row}"
                    );
                    answer(&mut harness, "OTHER");
                }
            }
            let Some(expected) = expected else {
                let trading = &harness.state().0;
                assert_eq!(trading.ticket.editing, None, "row {row}");
                assert!(trading.account_panel.editing.is_none(), "row {row}");
                assert!(broker.modified.lock().unwrap().is_empty(), "row {row}");
                continue;
            };
            assert_eq!(
                harness.state().0.ticket.editing.as_ref(),
                Some(&order),
                "row {row}"
            );
            if entry == "Add take profit" {
                let inputs = harness
                    .query_all_by_role(egui::Role::TextInput)
                    .filter(|node| node.value().as_deref() == Some("95.00"))
                    .count();
                assert_eq!(inputs, 2, "row {row}: take profit input visible");
            }
            if order.request.position_bracket.is_some() {
                let quantity = harness
                    .query_all_by_role(egui::Role::TextInput)
                    .find(|node| node.value().as_deref() == Some("2.5"))
                    .expect("exit quantity");
                assert!(quantity.accesskit_node().is_disabled(), "row {row}");
                harness.get_by_label(
                    "A position exit keeps its quantity. Cancel it and place a new exit to \
                     change it.",
                );
            }
            change(&mut harness);
            let submit = harness
                .query_all_by_role(egui::Role::Button)
                .find(|node| {
                    (node.accesskit_node().label())
                        .is_some_and(|label| label.starts_with("Modify order "))
                })
                .expect("ticket's Modify order button");
            if order.request.position_bracket.is_some() {
                assert_eq!(
                    submit.accesskit_node().label().as_deref(),
                    Some("Modify order 2.5 SYM @ 96.00 STOP"),
                    "row {row}"
                );
                let labels: Vec<_> = harness
                    .output()
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.visual_bounding_rect().center().y,
                        )),
                        _ => None,
                    })
                    .collect();
                assert!(
                    labels.iter().any(|(name, y)| {
                        name == "Quantity"
                            && labels
                                .iter()
                                .any(|(text, value_y)| text == "2.5" && (y - value_y).abs() < 2.0)
                    }),
                    "row {row}: Position info Quantity should be 2.5: {labels:?}"
                );
            }
            submit.click_accesskit();
            harness.run_steps(3);
            assert!(broker.modified.lock().unwrap().is_empty(), "row {row}");
            harness
                .get_by_role_and_label(egui::Role::Button, "Modify order")
                .click_accesskit();
            for _ in 0..4 {
                harness.run_steps(2);
            }
            assert_eq!(
                *broker.modified.lock().unwrap(),
                [(OrderId::new("7"), expected)],
                "row {row}"
            );
            let ticket = &harness.state().0.ticket;
            assert!(ticket.editing.is_none() && !ticket.open, "row {row}");
        }
    }

    /// A broker-reported filled quantity finer than the quantity step keeps its decimals in the
    /// filled-quantity error instead of rounding to the step.
    #[test]
    fn off_step_filled_quantity_keeps_its_decimals_in_the_modify_error() {
        let rules = TradingRules::new("ES");
        let mut order = Order::new(
            OrderId::new("7"),
            OrderRequest::new("ES", OrderSide::Buy, 3.0, OrderType::Limit(99.5)),
            crate::model::OrderStatus::Working,
        );
        order.filled = 1.5;
        let orders = vec![order.clone()];
        let mut ticket = OrderTicket::default();
        ticket.edit(&order);
        ticket.quantity = 1.0;
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(vec2(340.0, 900.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, ticket: &mut OrderTicket| {
                    let mut market = super::super::tests::market(&rules);
                    market.capabilities.modify = true;
                    market.orders = &orders;
                    ticket.show(
                        ui,
                        &market,
                        &mut BTreeMap::new(),
                        &mut false,
                        &mut false,
                        &mut false,
                    );
                },
                ticket,
            );
        harness.run();
        harness.get_by_label("Enter more than the filled quantity of 1.5");
    }

    /// Guards the Modify order dialog against an account that changes only some parts of a
    /// working order: the fields of each part it does not change are disabled with a note, and
    /// the change keeps the order's own value for that part, not the ticket's snapped price or
    /// exits or its default time in force. A regression offers a field the account refuses, or
    /// sends a change the account rejects although the user never touched that part.
    #[test]
    fn modify_mode_changes_only_what_the_account_changes() {
        use egui::Role;
        let rules = TradingRules::new("ES");
        let mut request = OrderRequest::new("ES", OrderSide::Buy, 3.0, OrderType::Limit(99.6));
        request.take_profit = Some(101.1);
        request.stop_loss = Some(98.1);
        request.time_in_force = TimeInForce::GoodTillCancelled;
        let order = Order::new(
            OrderId::new("7"),
            request,
            crate::model::OrderStatus::Working,
        );
        let orders = vec![order.clone()];
        let quantity_note = "The account does not change the quantity of working orders.";
        let price_note = "The account does not change the prices of working orders.";
        let validity_note = "The account does not change the time in force of working orders.";
        let exits_note = "The account does not change the exits of working orders.";
        // (capability withdrawn, the user's change, the note shown, the change sent)
        type Row = (
            fn(&mut Capabilities),
            fn(&mut OrderTicket),
            Option<&'static str>,
            fn(&mut OrderRequest),
        );
        let rows: [Row; 5] = [
            // Every part changes: the ticket snaps the price and exits to the tick and offers
            // the symbol's only time in force.
            (
                |_| {},
                |ticket| ticket.quantity = 4.0,
                None,
                |r| {
                    r.quantity = 4.0;
                    r.order_type = OrderType::Limit(99.5);
                    r.time_in_force = TimeInForce::Day;
                    r.take_profit = Some(101.0);
                    r.stop_loss = Some(98.0);
                },
            ),
            (
                |c| c.modify_quantity = false,
                |ticket| ticket.price = 99.75,
                Some(quantity_note),
                |r| {
                    r.order_type = OrderType::Limit(99.75);
                    r.time_in_force = TimeInForce::Day;
                    r.take_profit = Some(101.0);
                    r.stop_loss = Some(98.0);
                },
            ),
            (
                |c| c.modify_price = false,
                |ticket| ticket.quantity = 4.0,
                Some(price_note),
                |r| {
                    r.quantity = 4.0;
                    r.time_in_force = TimeInForce::Day;
                    r.take_profit = Some(101.0);
                    r.stop_loss = Some(98.0);
                },
            ),
            (
                |c| c.modify_validity = false,
                |ticket| ticket.quantity = 4.0,
                Some(validity_note),
                |r| {
                    r.quantity = 4.0;
                    r.order_type = OrderType::Limit(99.5);
                    r.take_profit = Some(101.0);
                    r.stop_loss = Some(98.0);
                },
            ),
            (
                |c| c.modify_brackets = false,
                |ticket| ticket.quantity = 4.0,
                Some(exits_note),
                |r| {
                    r.quantity = 4.0;
                    r.order_type = OrderType::Limit(99.5);
                    r.time_in_force = TimeInForce::Day;
                },
            ),
        ];
        for (withdraw, change, note, expected) in rows {
            let mut ticket = OrderTicket::default();
            ticket.edit(&order);
            ticket.exits_open = true;
            change(&mut ticket);
            let mut harness = egui_kittest::Harness::builder()
                .with_context_setup(egui_extras::install_image_loaders)
                .with_size(vec2(340.0, 1400.0))
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, (ticket, action): &mut (OrderTicket, Option<Action>)| {
                        let mut market = super::super::tests::market(&rules);
                        market.capabilities.modify = true;
                        withdraw(&mut market.capabilities);
                        market.orders = &orders;
                        if let Some(sent) = ticket.show(
                            ui,
                            &market,
                            &mut BTreeMap::new(),
                            &mut false,
                            &mut false,
                            &mut false,
                        ) {
                            *action = Some(sent);
                        }
                    },
                    (ticket, None),
                );
            harness.run();
            for text in [quantity_note, price_note, validity_note, exits_note] {
                assert_eq!(
                    harness.query_by_label(text).is_some(),
                    note == Some(text),
                    "{note:?}: {text}"
                );
            }
            let disabled = |name: &str| {
                harness
                    .get_by_role_and_label(Role::TextInput, name)
                    .accesskit_node()
                    .is_disabled()
            };
            assert_eq!(disabled("Units"), note == Some(quantity_note), "{note:?}");
            assert_eq!(disabled("Price"), note == Some(price_note), "{note:?}");
            let exits: Vec<_> = harness
                .query_all_by_role(Role::TextInput)
                .filter(|node| {
                    let label = node.accesskit_node().label().unwrap_or_default();
                    label.starts_with("Take profit") || label.starts_with("Stop loss")
                })
                .map(|node| node.accesskit_node().is_disabled())
                .collect();
            assert!(!exits.is_empty(), "{note:?}");
            assert!(
                exits.iter().all(|&off| off == (note == Some(exits_note))),
                "{note:?}: {exits:?}"
            );
            assert_eq!(
                harness
                    .get_by_role_and_label(Role::ComboBox, "Time in force")
                    .accesskit_node()
                    .is_disabled(),
                note == Some(validity_note),
                "{note:?}"
            );
            harness
                .query_all_by_role(Role::Button)
                .find(|node| {
                    (node.accesskit_node().label())
                        .is_some_and(|label| label.starts_with("Modify order"))
                })
                .expect("Modify order button")
                .click();
            harness.run();
            let mut changed = order.request.clone();
            expected(&mut changed);
            assert_eq!(
                harness.state().1,
                Some(Action::Confirm(Box::new(
                    crate::chart::TradingLineAction::Modify(order.clone(), changed)
                ))),
                "{note:?}"
            );
        }
    }
}
