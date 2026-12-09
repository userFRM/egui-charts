//! Shared rows and profiles for a read-only depth panel and the order ticket's ladder.
//! The ticket adds working orders at their prices and places, moves and cancels orders.

use crate::localization as l10n;
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::ticket::{Action, Market, order_quantity};
use super::widgets::{
    FIELD_HEIGHT, chevron, field, grouped, muted, number, side_color, side_fill, text,
    time_in_force_menu,
};
use crate::chart::{TradingLineAction, entry_price, pnl_text};
use crate::icons::icons;
use crate::model::{Order, OrderId, OrderRequest, OrderSide, OrderType, Tick, TimeInForce};
use crate::scales::{TickGrid, decimals, to_step};
use crate::theme::ThemeExt;

/// Height of a price row.
const ROW: f32 = 20.0;

/// Width of the cancel cross at the right end of a working order's tag.
const CROSS: f32 = 12.0;

/// What the price column's profile draws from the traded volume at each price.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
enum Profile {
    /// All volume, including unclassified prints.
    #[default]
    Total,
    /// Buy minus sell volume.
    Delta,
    /// Sell and buy volume side by side.
    BidAsk,
}

/// Which trades the profile and the traded column sum.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
enum Accumulation {
    /// Every trade the chart retains.
    #[default]
    Retained,
    /// The trades since the open of the exchange session of the newest one.
    Session,
    /// The trades after the last reset, or all retained ones before the first.
    Manual,
}

/// The optional columns right of the ladder: the order count and the size change of each side, and
/// the volume traded at the bid and the ask.
const EXTRAS: [&str; 3] = ["Orders", "Obs. chg", "Traded"];

/// Where the ladder stands between frames.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Ladder {
    /// A tick of the middle row, until the ladder has a price to centre on.
    centre: Option<i64>,
    /// Keeps the ladder where the user scrolled it instead of re-centring on the market. New
    /// ladders start locked; a saved ladder without the field restores unlocked, as before.
    #[serde(default)]
    locked: bool,
    /// Scrolled distance short of a whole row.
    #[serde(skip)]
    scroll: f32,
    /// The Details section is open.
    #[serde(skip)]
    details: bool,
    /// The previous observed sizes, and the last change, of each row.
    #[serde(skip)]
    sizes: [BTreeMap<i64, f64>; 2],
    #[serde(skip)]
    changes: [BTreeMap<i64, f64>; 2],
    #[serde(skip)]
    observed: bool,
    /// The order chosen from a price with more than one working order on the same side.
    #[serde(skip)]
    selected: Option<OrderId>,
    /// The row prices retained while its order menu is open and the market moves.
    #[serde(skip)]
    level_menu: Option<[f64; 2]>,
    /// Which of the [`EXTRAS`] are shown.
    columns: [bool; 3],
    profile: Profile,
    accumulation: Accumulation,
    /// Instrument ticks per row: a row covers this many ticks from a multiple of them upwards,
    /// as footprint rows do. 0, as in panels saved before rows were grouped, counts as 1.
    ticks_per_row: u32,
    /// The time of the newest trade at the last reset: later trades accumulate, however often
    /// the feed updates.
    reset_after: Option<DateTime<Utc>>,
    /// How many trades stamped [`reset_after`](Self::reset_after) the last reset saw: further
    /// trades with that stamp arrived after it, as executions often share a stamp. `None`, as in
    /// panels saved before it was kept, leaves out every trade with that stamp.
    reset_seen: Option<usize>,
}

impl Default for Ladder {
    /// A new ladder is locked: its rows stay where they are as the market moves until Center,
    /// Shift+Alt+C or unlocking returns it to the market.
    fn default() -> Self {
        Self {
            centre: None,
            locked: true,
            scroll: 0.0,
            details: false,
            sizes: Default::default(),
            changes: Default::default(),
            observed: false,
            selected: None,
            level_menu: None,
            columns: [false; 3],
            profile: Profile::default(),
            accumulation: Accumulation::default(),
            ticks_per_row: 0,
            reset_after: None,
            reset_seen: None,
        }
    }
}

/// The volume traded in each of `rows` rows of `step` ticks, from the row `top` down. Sell
/// aggressors trade at the bid, buys at the ask. Unclassified prints contribute only to total
/// volume. The profile covers the given trades, not inferred bar volume.
fn traded(trades: &[&Tick], grid: TickGrid<'_>, step: i64, top: i64, rows: usize) -> Vec<[f64; 3]> {
    let mut volumes = vec![[0.0; 3]; rows];
    for trade in trades {
        let level = (grid.ticks(trade.price) as i64).div_euclid(step);
        if let Some(row) = top
            .checked_sub(level)
            .and_then(|row| usize::try_from(row).ok())
            && let Some(volume) = volumes.get_mut(row)
        {
            let side = match trade.side {
                Some(OrderSide::Sell) => 0,
                Some(OrderSide::Buy) => 1,
                None => 2,
            };
            volume[side] += trade.size;
        }
    }
    volumes
}

/// The column edges of the ladder: the margin of the buy orders, the bid sizes, the prices, the
/// ask sizes and the margin of the sell orders.
fn columns(rect: Rect, widths: [f32; 5]) -> [Rect; 5] {
    let mut left = rect.left();
    widths.map(|width| {
        let right = left + width;
        let column = Rect::from_x_y_ranges(left..=right, rect.y_range());
        left = right;
        column
    })
}

/// The tag of a working order in the ladder's margin.
fn tag(order_type: &OrderType) -> &'static str {
    match order_type {
        OrderType::Limit(_) => "LIMIT",
        OrderType::Stop(_) => "STOP",
        OrderType::StopLimit { .. } => "STP LMT",
        _ => "MKT",
    }
}

/// A size without trailing zeros, such as "0.2703" or "1,250".
fn format_size(value: f64) -> String {
    let text = grouped(value, 4, false);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A read-only depth ladder using the chart's book, executions and instrument metadata.
/// No broker is required and no order actions are emitted. Prices stay fixed until Center,
/// or Shift+Alt+C while the pointer or focus is on the panel, is pressed. Keep one panel per
/// chart; serialize it with the workspace to retain the view and profile choices.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthPanel {
    symbol: String,
    tick: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tick_tiers: Vec<(f64, f64)>,
    ladder: Ladder,
}

impl DepthPanel {
    /// Whether the feed explicitly declares price-level depth for the current instrument.
    /// Hosts should offer their Depth entry only while this returns true.
    /// The chart's instrument describes its symbol even when its own `symbol` differs.
    pub fn is_available(chart: &crate::widget::Chart) -> bool {
        chart.instrument().is_some_and(|instrument| {
            chart
                .feed_capabilities()
                .unwrap_or(&crate::data::FeedCapabilities::default())
                .declares(crate::model::FeedService::Depth, instrument)
        })
    }

    /// Draw the current chart's depth with the ticket's rows, optional columns and profiles.
    /// A changed symbol or tick size clears price-dependent state, retaining view choices.
    /// Drains pending chart feed data before drawing, including when the chart itself is hidden.
    /// Candle-only replay never displays the live book or live executions.
    pub fn show(&mut self, ui: &mut Ui, chart: &mut crate::widget::Chart) {
        use crate::chart::selection::SeriesId;
        use crate::model::{Capabilities, TradingRules};

        chart.request_trade_history();
        chart.pump(ui.ctx());
        crate::ui_kit::PanelHeader::new(&l10n::text(ui.ctx(), "Depth")).show(ui, |_| {});
        if !Self::is_available(chart) {
            muted(ui, "Depth unavailable for this symbol");
            return;
        }
        let instrument = chart.instrument().expect("depth has an instrument");
        let decimals = crate::scales::instrument_price_precision(instrument).map_or(2, usize::from);
        let valid = instrument
            .tick_size
            .filter(|tick| tick.is_finite() && *tick > 0.0);
        let tick = valid.unwrap_or(10f64.powi(-(decimals as i32)));
        // Price ranges refine the instrument's tick, not the decimals' step.
        let tiers = valid.map_or(&[][..], |_| &instrument.tick_tiers);
        if self.symbol != chart.symbol() || self.tick != tick || self.tick_tiers != tiers {
            self.symbol = chart.symbol().to_owned();
            self.tick = tick;
            self.tick_tiers = tiers.to_vec();
            self.ladder = Ladder {
                columns: self.ladder.columns,
                profile: self.ladder.profile,
                accumulation: self.ladder.accumulation,
                ticks_per_row: self.ladder.ticks_per_row,
                ..Default::default()
            };
        }
        let candle_replay = chart.replay_time().is_some() && chart.replay_driver().is_none();
        let trades: Vec<_> = if candle_replay {
            Vec::new()
        } else {
            chart.trades(SeriesId::MAIN).collect()
        };
        let book = chart.order_book(SeriesId::MAIN);
        let view = chart.order_book_view();
        let queue = chart.order_queue(SeriesId::MAIN);
        let filtered = view.filter != crate::data::OrderFilter::default();
        let ladder = match (queue, filtered) {
            (Some(queue), true) => queue
                .filtered(chart.symbol(), &view.filter)
                .map(|book| Some(std::borrow::Cow::Owned(book))),
            (None, true) if !candle_replay => {
                Err(crate::data::OrderFilterUnavailable::AggregateDepth)
            }
            _ => Ok(book.map(std::borrow::Cow::Borrowed)),
        };
        let theme = ui.active_theme();
        let highlights = queue
            .zip(view.tiers)
            .map(|(queue, tiers)| {
                queue
                    .largest_orders(&view.filter)
                    .into_iter()
                    .filter_map(|order| {
                        let tier = tiers.tier(order.size)?;
                        Some((
                            order.side == OrderSide::Buy,
                            order.price,
                            order.size,
                            view.tier_color(tier, &theme.chart),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rules = TradingRules::new(chart.symbol());
        let market = Market {
            symbol: chart.symbol(),
            formatter: None,
            pip_value: None,
            last: trades.last().map(|trade| trade.price),
            bid: book.and_then(|book| book.best_bid().map(|level| level.price)),
            ask: book.and_then(|book| book.best_ask().map(|level| level.price)),
            tick,
            tick_tiers: &self.tick_tiers,
            decimals,
            currency: "",
            balance: None,
            available_funds: None,
            capabilities: Capabilities::none(),
            rules: &rules,
            rules_ready: false,
            offline: None,
            ladder_unavailable: ladder.as_ref().err().copied(),
            ladder: ladder.unwrap_or(None),
            highlights,
            orders: &[],
            positions: &[],
            trades: &trades,
            session_open: trades
                .last()
                .and_then(|trade| super::view::session_open(chart, trade.ts)),
            last_fill: None,
            pnl_unit: crate::chart::PnlUnit::Money,
            logo: None,
            account: "",
            timezone: crate::scales::TimezoneMode::Utc,
        };
        ui.push_id("depth_panel", |ui| {
            self.ladder.draw(ui, chart.symbol(), &market, None);
        });
    }
}

impl Ladder {
    /// Re-centre only the ladder under the pointer or holding focus, outside text editing.
    fn shortcut(ui: &mut Ui) -> bool {
        let area = ui.min_rect();
        let ctx = ui.ctx().clone();
        let focused = ctx
            .memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|response| area.intersects(response.rect));
        (ui.rect_contains_pointer(area) || focused)
            && !ctx.text_edit_focused()
            && ui.input_mut(|input| {
                input.consume_key(egui::Modifiers::SHIFT | egui::Modifiers::ALT, egui::Key::C)
            })
    }

    /// The retained trades the profile sums, oldest first.
    fn accumulated<'a>(
        &self,
        trades: &'a [&'a Tick],
        session_open: Option<DateTime<Utc>>,
    ) -> &'a [&'a Tick] {
        let from = match self.accumulation {
            Accumulation::Retained => 0,
            Accumulation::Session => {
                session_open.map_or(0, |open| trades.partition_point(|trade| trade.ts < open))
            }
            Accumulation::Manual => self.reset_after.map_or(0, |after| {
                let through = trades.partition_point(|trade| trade.ts <= after);
                // The trades with the reset's stamp beyond those it saw arrived after it.
                self.reset_seen.map_or(through, |seen| {
                    trades
                        .partition_point(|trade| trade.ts < after)
                        .saturating_add(seen)
                        .min(through)
                })
            }),
        };
        &trades[from..]
    }

    /// Draws the ladder and its footer into `ui`. Returns an order to place, orders to cancel, or
    /// a change for the user to confirm.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        symbol: &str,
        market: &Market<'_>,
        quantity: &mut f64,
        time_in_force: &mut TimeInForce,
    ) -> Option<Action> {
        self.draw(ui, symbol, market, Some((quantity, time_in_force)))
    }

    /// One renderer for the observational panel and the trading ticket. Without entry fields,
    /// neither order gestures nor account controls are installed.
    fn draw(
        &mut self,
        ui: &mut Ui,
        symbol: &str,
        market: &Market<'_>,
        entry: Option<(&mut f64, &mut TimeInForce)>,
    ) -> Option<Action> {
        let read_only = entry.is_none();
        let wanted = entry.as_ref().map_or(0.0, |(quantity, _)| **quantity);
        let tif = entry.as_ref().map_or(TimeInForce::Day, |(_, tif)| **tif);
        let theme = ui.active_theme();
        let tick = market.tick;
        let tick_grid = market.grid();
        let step = i64::from(self.ticks_per_row.max(1));
        let ticks = |price: f64| tick_grid.ticks(price) as i64;
        // The row a price falls in: rows of `step` ticks from a multiple of `step` upwards, below
        // zero too, as footprint rows group.
        let row_key = |price: f64| ticks(price).div_euclid(step);
        let price = |tick_index: i64| tick_grid.price(tick_index as f64);
        let buy = side_color(&theme, OrderSide::Buy);
        let sell = side_color(&theme, OrderSide::Sell);
        let orders: Vec<&Order> = (market.orders.iter())
            .filter(|order| !read_only && order.request.symbol == symbol)
            .collect();
        let position = (market.positions.iter()).find(|position| position.symbol == symbol);
        let quantity_decimals = decimals(market.rules.quantity_step);
        let numbers = market.numbers();
        let ctx = ui.ctx().clone();
        let order = |side, order_type| -> Result<OrderRequest, String> {
            if market.offline.is_some() {
                return Err("Waiting for the broker to connect".into());
            }
            if !market.rules_ready {
                return Err("Waiting for the symbol's trading rules".into());
            }
            if !market.capabilities.accepts(&order_type) {
                return Err("The account does not accept this order type".into());
            }
            if entry_price(&order_type).is_some_and(|price| !price.is_finite() || price <= 0.0) {
                return Err("Enter a positive price".into());
            }
            let quantity = order_quantity(wanted, market.rules)
                .map_err(|limit| limit.message(&ctx, &numbers, quantity_decimals))?;
            let mut request = OrderRequest::new(symbol, side, quantity, order_type);
            request.time_in_force = tif;
            Ok(request)
        };
        // Stops must trigger beyond the touch, or the last price without a quote.
        let checked = |side: OrderSide, order_type: OrderType| -> Result<OrderRequest, String> {
            let request = order(side, order_type)?;
            if let OrderType::Stop(at) | OrderType::StopLimit { stop: at, .. } = order_type {
                let touch = match side {
                    OrderSide::Buy => market.ask,
                    OrderSide::Sell => market.bid,
                }
                .filter(|price| price.is_finite())
                .or(market.last.filter(|price| price.is_finite()));
                match (side, touch) {
                    (_, None) => return Err("Waiting for the market's price".into()),
                    (OrderSide::Buy, Some(touch)) if at <= touch => {
                        return Err("A buy stop must lie above the market".into());
                    }
                    (OrderSide::Sell, Some(touch)) if at >= touch => {
                        return Err("A sell stop must lie below the market".into());
                    }
                    _ => {}
                }
            }
            Ok(request)
        };
        let mut action = None;

        let footer = if read_only {
            28.0 + 40.0 + 28.0
        } else {
            28.0 + 28.0 + 28.0 + FIELD_HEIGHT + 24.0 + if self.details { 64.0 } else { 0.0 }
        };
        let spacing = ui.spacing().item_spacing.y;
        let mut scroll_style = ui.spacing().scroll;
        scroll_style.floating = false;
        let extras: Vec<usize> = (0..EXTRAS.len()).filter(|&i| self.columns[i]).collect();
        let header_height = if extras.is_empty() { 18.0 } else { 32.0 };
        let height = ui.available_height()
            - header_height
            - footer
            - 7.0 * spacing
            - scroll_style.allocated_width();
        let rows = ((height / ROW).floor() as i64).max(3);
        let viewport = ui.available_rect_before_wrap();
        let body = Rect::from_min_size(
            viewport.min + vec2(0.0, header_height + spacing),
            vec2(viewport.width(), rows as f32 * ROW),
        );
        let last = market.last.filter(|last| last.is_finite());
        let middle = market
            .bid
            .zip(market.ask)
            .map(|(bid, ask)| bid / 2.0 + ask / 2.0)
            .or(last);
        let middle = if read_only {
            last.or(middle).or(market.bid).or(market.ask)
        } else {
            middle
        };

        // Scroll by whole rows; without the lock the market stays in view.
        // Keep the price under a press or drag stable through its release frame.
        let interacting =
            ui.input(|input| input.pointer.any_down() || input.pointer.any_released());
        if ui.rect_contains_pointer(body) && !interacting {
            self.scroll += ui.input(|input| input.smooth_scroll_delta.y);
            let moved = (self.scroll / ROW).trunc();
            self.scroll -= moved * ROW;
            if let Some(centre) = &mut self.centre {
                let floor = middle.map_or(*centre >= 0, |middle| middle >= 0.0);
                *centre = centre.saturating_add((moved as i64).saturating_mul(step));
                if floor {
                    *centre = (*centre).max(0);
                }
            }
        }
        let last_price = last;
        let last = last.map(row_key);
        let middle = middle.map(ticks);
        let top = |centre: i64| centre.div_euclid(step).saturating_add(rows / 2);
        let visible = |centre: i64, key: i64| {
            (top(centre).saturating_sub(rows - 1)..=top(centre)).contains(&key)
        };
        match (self.centre, middle) {
            (None, Some(middle)) => self.centre = Some(middle),
            (Some(centre), Some(middle))
                if !read_only
                    && !self.locked
                    && !interacting
                    && !visible(centre, middle.div_euclid(step)) =>
            {
                self.centre = Some(middle);
            }
            _ => {}
        }
        let centre = self.centre.unwrap_or_default();
        let top = top(centre);
        // The row index from the top of a visible row key.
        let row_of = |key: i64| (visible(centre, key)).then(|| (top - key) as usize);
        // A buy takes a row's highest price and a sell its lowest.
        let row_price = |row: usize, side: OrderSide| {
            let lowest = top.saturating_sub(row as i64).saturating_mul(step);
            price(match side {
                OrderSide::Buy => lowest.saturating_add(step - 1),
                OrderSide::Sell => lowest,
            })
        };

        let volumes = traded(
            self.accumulated(market.trades, market.session_open),
            tick_grid,
            step,
            top,
            rows as usize,
        );
        let largest = |value: fn(&[f64; 3]) -> f64| volumes.iter().map(value).fold(0.0, f64::max);
        let max_volume = largest(|v| v.iter().sum());
        let max_delta = largest(|v| (v[1] - v[0]).abs());
        let max_side = largest(|v| v[0].max(v[1]));
        // A missing snapshot is a feed gap, not a cancellation of every resting order.
        let book = market.ladder.as_deref();
        if book.is_none() {
            self.sizes = Default::default();
            self.changes = Default::default();
            self.observed = false;
        }
        // Size changes are between observed book states; unchanged frames retain the last change.
        for side in 0..2 {
            let mut current = BTreeMap::new();
            let levels = book
                .into_iter()
                .flat_map(|book| if side == 0 { &book.bids } else { &book.asks });
            for level in levels {
                *current.entry(row_key(level.price)).or_insert(0.0) += level.size;
            }
            for (&level, &size) in &current {
                let old = self.sizes[side].get(&level).copied().unwrap_or_default();
                // A row adds its levels, so an unchanged total can differ from the last one by
                // rounding alone.
                if (size - old).abs() > 1e-12 * size.max(old) && self.observed {
                    self.changes[side].insert(level, size - old);
                }
            }
            for (&level, &old) in &self.sizes[side] {
                if !current.contains_key(&level) {
                    self.changes[side].insert(level, -old);
                }
            }
            self.changes[side]
                .retain(|level, _| current.contains_key(level) || row_of(*level).is_some());
            self.sizes[side] = current;
        }
        self.observed = book.is_some();
        // Size and order count per visible row and side.
        let mut sizes = vec![[(0.0, Some(0_u32)); 2]; rows as usize];
        if let Some(book) = book {
            for (side, levels) in [(0, &book.bids), (1, &book.asks)] {
                for level in levels {
                    if let Some(row) = row_of(row_key(level.price)) {
                        let (size, count) = &mut sizes[row][side];
                        *size += level.size;
                        // A count the feed left out of one level leaves the row's count unavailable.
                        *count = count
                            .zip(level.order_cnt)
                            .map(|(held, more)| held.saturating_add(more));
                    }
                }
            }
        }

        // A row takes the tier of its largest order.
        let mut highlights = HashMap::<(usize, i64), (f64, Color32)>::new();
        for &(bid, at, size, color) in &market.highlights {
            let held = highlights
                .entry((usize::from(!bid), row_key(at)))
                .or_insert((size, color));
            if size > held.0 {
                *held = (size, color);
            }
        }
        // The columns and the hover text of a row say the same: a side with no resting size has
        // no order count, and a count the feed did not send is unavailable.
        let order_count = |row: usize, side: usize| {
            let (size, count) = sizes[row][side];
            (size > 0.0).then_some(count)
        };
        let change = |row: usize, side: usize| {
            (self.changes[side].get(&top.saturating_sub(row as i64))).map(|&n| {
                // Signed, with the sizes' separators and at most four decimals.
                let text = grouped(n, 4, true);
                text.trim_end_matches('0').trim_end_matches('.').to_owned()
            })
        };
        // A row is labelled with its lowest price.
        let prices: Vec<_> = if self.centre.is_some() {
            (0..rows)
                .map(|row| numbers.price(price(top.saturating_sub(row).saturating_mul(step))))
                .collect()
        } else {
            Vec::new()
        };
        let size_labels: Vec<_> = sizes
            .iter()
            .map(|sides| sides.map(|(size, _)| format_size(size)))
            .collect();
        let totals = [0, 1].map(|side| format_size(sizes.iter().map(|row| row[side].0).sum()));
        let extra_labels: Vec<[String; 3]> = (0..rows as usize)
            .map(|row| {
                std::array::from_fn(|i| {
                    if !self.columns[i] {
                        return String::new();
                    }
                    let traded = |value: f64| (value > 0.0).then(|| format_size(value));
                    let [bid, ask] = match i {
                        0 => [0, 1].map(|side| {
                            order_count(row, side)
                                .map(|n| n.map_or("n/a".to_owned(), |n| n.to_string()))
                        }),
                        1 => [change(row, 0), change(row, 1)],
                        _ => [traded(volumes[row][0]), traded(volumes[row][1])],
                    };
                    let dash = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
                    format!("{} | {}", dash(bid), dash(ask))
                })
            })
            .collect();
        let measure = |label: &str, size| {
            ui.painter()
                .layout_no_wrap(
                    l10n::text(ui.ctx(), label),
                    egui::FontId::proportional(size),
                    theme.ui.text,
                )
                .size()
                .x
                .ceil()
        };
        let widest_tag = if orders.len() > 1 {
            format!("STP LMT +{}", orders.len() - 1)
        } else {
            "STP LMT".to_owned()
        };
        let margin = measure(&widest_tag, 10.0) + 8.0 + CROSS;
        let margin = if read_only {
            0.0
        } else {
            margin.max(measure(&orders.len().to_string(), 12.0) + 28.0)
        };
        let size_width = |side: usize, header: &str| {
            size_labels
                .iter()
                .map(|row| measure(&row[side], theme.text.body))
                .fold(measure(&totals[side], theme.text.body), f32::max)
                .max(measure(header, 12.0))
                + 8.0
        };
        let mut widths = [
            margin,
            size_width(0, "Bid size"),
            prices
                .iter()
                .map(|label| measure(label, theme.text.body))
                .fold(measure("View", 12.0) + 20.0, f32::max)
                + 8.0,
            size_width(1, "Ask size"),
            margin,
        ];
        let extra_widths: [f32; 3] = std::array::from_fn(|i| {
            if self.columns[i] {
                extra_labels.iter().map(|row| measure(&row[i], 10.0)).fold(
                    measure(EXTRAS[i], 10.0).max(measure("Bid | Ask", 10.0)),
                    f32::max,
                ) + 8.0
            } else {
                0.0
            }
        });
        let strip: f32 = extra_widths.iter().sum();
        let minimum = widths.iter().sum::<f32>() + strip;
        let width = ui.available_width().max(minimum);
        let spare = width - minimum;
        let shares = if read_only {
            [0.0, 0.3, 0.4, 0.3, 0.0]
        } else {
            [0.15, 0.21, 0.28, 0.21, 0.15]
        };
        for (width, share) in widths.iter_mut().zip(shares) {
            *width += spare * share;
        }
        let mut center = false;
        ui.scope(|ui| {
            // Vertical wheel movement changes price rows; shift-wheel and the bar scroll columns.
            ui.style_mut().always_scroll_the_only_direction = false;
            ui.spacing_mut().scroll = scroll_style;
            egui::ScrollArea::horizontal()
                .id_salt("dom_columns")
                .content_margin(0)
                .auto_shrink([false, true])
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: egui::scroll_area::DragScroll::Never,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    ui.set_min_width(width);
                    // The header, rows and totals share the same measured column edges.
                    let (header, _) =
                        ui.allocate_exact_size(vec2(width, header_height), Sense::hover());
                    let [_, bid_column, price_header, ask_column, _] = columns(header, widths);
                    for (column, label) in [
                        (bid_column, "Bid size"),
                        (ask_column, "Ask size"),
                    ] {
                        let at = column.center();
                        text(
                            ui,
                            at,
                            Align2::CENTER_CENTER,
                            label,
                            12.0,
                            theme.ui.text_muted,
                        );
                    }
                    let mut left = header.right() - strip;
                    let extra_columns = extra_widths.map(|width| {
                        let column = Rect::from_x_y_ranges(left..=left + width, header.y_range());
                        left += width;
                        column
                    });
                    for &i in &extras {
                        for (label, y) in [
                            (EXTRAS[i], header.top() + 8.0),
                            ("Bid | Ask", header.top() + 23.0),
                        ] {
                            text(
                                ui,
                                pos2(extra_columns[i].center().x, y),
                                Align2::CENTER_CENTER,
                                label,
                                10.0,
                                theme.ui.text_muted,
                            );
                        }
                    }
                    let view = ui.interact(
                        price_header,
                        ui.make_persistent_id("dom_view"),
                        Sense::click(),
                    );
                    let translated_label = l10n::text(ui.ctx(), "Ladder view");
                    view.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &translated_label));
                    let ink = if view.hovered() {
                        theme.ui.text
                    } else {
                        theme.ui.text_muted
                    };
                    text(
                        ui,
                        price_header.center() - vec2(6.0, 0.0),
                        Align2::CENTER_CENTER,
                        "View",
                        12.0,
                        ink,
                    );
                    chevron(
                        ui,
                        pos2(price_header.center().x + 14.0, price_header.center().y),
                        ink,
                        false,
                    );
                    // A click inside keeps the menu open, so that the step can be typed.
                    let menu = egui::Popup::menu(&view)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                    menu.show(|ui| {
                        muted(ui, "Price step");
                        let mut ticks_per_row = self.ticks_per_row.max(1);
                        ui.horizontal(|ui| {
                            let label = ui.label(l10n::text(ui.ctx(), "Ticks per row"));
                            ui.add(egui::DragValue::new(&mut ticks_per_row).range(1..=1_000_000))
                                .labelled_by(label.id);
                            // The price step of a row, in the lowest price range.
                            let increment =
                                to_step(f64::from(ticks_per_row) * tick, tick, f64::round);
                            ui.label(format!("= {}", numbers.price(increment)));
                        });
                        self.ticks_per_row = ticks_per_row;
                        muted(ui, "Columns");
                        for (i, label) in [
                            "Order count",
                            "Observed size change",
                            "Traded at bid and ask",
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            ui.checkbox(&mut self.columns[i], l10n::text(ui.ctx(), label));
                        }
                        muted(ui, "Profile");
                        for (profile, label) in [
                            (Profile::Total, "Total volume"),
                            (Profile::Delta, "Delta"),
                            (Profile::BidAsk, "Bid and ask"),
                        ] {
                            ui.selectable_value(&mut self.profile, profile, l10n::text(ui.ctx(), label));
                        }
                        muted(ui, "Accumulate");
                        for (accumulation, label) in [
                            (Accumulation::Retained, "Retained history"),
                            (Accumulation::Session, "Current session"),
                            (Accumulation::Manual, "Since reset"),
                        ] {
                            ui.selectable_value(
                                &mut self.accumulation,
                                accumulation,
                                l10n::text(ui.ctx(), label),
                            );
                        }
                        if ui.button(l10n::text(ui.ctx(), "Reset")).clicked() {
                            self.accumulation = Accumulation::Manual;
                            if let Some(last) = market.trades.last() {
                                self.reset_after = Some(last.ts);
                                self.reset_seen = Some(
                                    market.trades.len()
                                        - market.trades.partition_point(|trade| trade.ts < last.ts),
                                );
                            }
                        }
                    });

                    let (full, response) =
                        ui.allocate_exact_size(vec2(width, rows as f32 * ROW), Sense::click());
                    let rect = Rect::from_x_y_ranges(full.left()..=full.right() - strip, full.y_range());
                    if self.centre.is_none() {
                        text(
                            ui,
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "No price yet",
                            13.0,
                            theme.ui.text_muted,
                        );
                        return;
                    }
                    let row_rect = |row: usize, column: Rect| {
                        Rect::from_x_y_ranges(
                            column.x_range(),
                            rect.top() + row as f32 * ROW..=rect.top() + (row + 1) as f32 * ROW,
                        )
                    };
                    let [buy_margin, bid_column, price_column, ask_column, sell_margin] =
                        columns(rect, widths);
                    let painter = ui.painter();
                    let grid = Stroke::new(1.0, theme.ui.border);
                    for (row, [bid, ask]) in sizes.iter().enumerate() {
                        let key = top.saturating_sub(row as i64);
                        for (side, ((size, _), column, color)) in
                            [(bid, bid_column, buy), (ask, ask_column, sell)]
                                .into_iter()
                                .enumerate()
                        {
                            if *size > 0.0 {
                                let cell = row_rect(row, column);
                                painter.rect_filled(cell, 0.0, color.gamma_multiply(0.3));
                                if let Some((_, tier)) = highlights.get(&(side, key)) {
                                    painter.rect_stroke(
                                        cell.shrink(1.0),
                                        0.0,
                                        Stroke::new(2.0, *tier),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                let at = cell.center();
                                text(
                                    ui,
                                    at,
                                    Align2::CENTER_CENTER,
                                    &size_labels[row][side],
                                    theme.text.body,
                                    theme.ui.text,
                                );
                            }
                        }
                        let cell = row_rect(row, price_column);
                        let [bid_volume, ask_volume, _] = volumes[row];
                        let volume: f64 = volumes[row].iter().sum();
                        let (centre, half) = (cell.center().x, cell.width() / 2.0);
                        let bar = |from: f32, to: f32, color: Color32, opacity: f32| {
                            let bar = Rect::from_x_y_ranges(from.min(to)..=from.max(to), cell.y_range());
                            painter.rect_filled(bar, 0.0, color.gamma_multiply(opacity));
                        };
                        match self.profile {
                            Profile::Total if max_volume > 0.0 && volume > 0.0 => {
                                let width = cell.width() * (volume / max_volume) as f32;
                                bar(cell.left(), cell.left() + width, theme.ui.accent, 0.16);
                            }
                            Profile::Delta if max_delta > 0.0 && ask_volume != bid_volume => {
                                let delta = ask_volume - bid_volume;
                                let color = if delta > 0.0 { buy } else { sell };
                                bar(
                                    centre,
                                    centre + half * (delta / max_delta) as f32,
                                    color,
                                    0.35,
                                );
                            }
                            Profile::BidAsk if max_side > 0.0 => {
                                bar(
                                    centre,
                                    centre - half * (bid_volume / max_side) as f32,
                                    sell,
                                    0.35,
                                );
                                bar(
                                    centre,
                                    centre + half * (ask_volume / max_side) as f32,
                                    buy,
                                    0.35,
                                );
                            }
                            _ => {}
                        }
                        for &i in &extras {
                            let cell = row_rect(row, extra_columns[i]);
                            text(
                                ui,
                                cell.center(),
                                Align2::CENTER_CENTER,
                                &extra_labels[row][i],
                                10.0,
                                theme.ui.text,
                            );
                        }
                        let color = match last {
                            Some(last) if key > last => sell,
                            Some(last) if key < last => buy,
                            Some(_) => {
                                // The row of the last trade.
                                painter.rect_filled(cell, 0.0, theme.ui.btn_bg_active);
                                theme.ui.text
                            }
                            None => theme.ui.text,
                        };
                        text(
                            ui,
                            cell.center(),
                            Align2::CENTER_CENTER,
                            &prices[row],
                            theme.text.body,
                            color,
                        );
                        if market
                            .last_fill
                            .is_some_and(|fill| row_key(fill) == key)
                        {
                            painter.rect_stroke(
                                cell.shrink(1.0),
                                0.0,
                                Stroke::new(2.0, theme.ui.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    let ladder = Rect::from_x_y_ranges(bid_column.left()..=full.right(), rect.y_range());
                    for row in 0..=rows {
                        painter.hline(ladder.x_range(), rect.top() + row as f32 * ROW, grid);
                    }
                    for x in [
                        bid_column.left(),
                        price_column.left(),
                        price_column.right(),
                        ask_column.right(),
                        rect.right(),
                    ]
                    .into_iter()
                    .chain(extras.iter().map(|&i| extra_columns[i].right()))
                    {
                        painter.vline(x, rect.y_range(), grid);
                    }
                    if market.ladder_unavailable.is_some() {
                        text(
                            ui,
                            ladder.center(),
                            Align2::CENTER_CENTER,
                            "Order-level depth unavailable",
                            12.0,
                            theme.ui.text_muted,
                        );
                    }

                    if let Some(pos) = response.hover_pos() {
                        let row = ((pos.y - rect.top()) / ROW).floor() as usize;
                        if row < sizes.len() {
                            let unavailable =
                                |value: Option<String>, none: &str| value.unwrap_or_else(|| none.to_owned());
                            let counts = |side| match order_count(row, side) {
                                Some(Some(count)) => count.to_string(),
                                Some(None) => "unavailable".to_owned(),
                                None => "none".to_owned(),
                            };
                            let delta = |side| unavailable(change(row, side), "none observed");
                            let [bid_traded, ask_traded, unknown] = volumes[row];
                            let span = match self.accumulation {
                                Accumulation::Retained => "retained feed trades",
                                Accumulation::Session => "current session",
                                Accumulation::Manual => "since reset",
                            };
                            response.clone().on_hover_text(l10n::format_text(ui.ctx(), "Bid orders: {0} · Ask orders: {1}\nObserved size change, not confirmed execution or cancellation: bid {2}, ask {3}\nTraded at bid: {4} · at ask: {5}\nUnclassified: {6} · Total: {7}\nProfile: {8}{9}", &[("0", counts(0)), ("1", counts(1)), ("2", delta(0)), ("3", delta(1)), ("4", format_size(bid_traded)), ("5", format_size(ask_traded)), ("6", format_size(unknown)), ("7", format_size(bid_traded + ask_traded + unknown)), ("8", span.to_owned()), ("9", (if market.last_fill.is_some_and(|fill| row_key(fill) == top.saturating_sub(row as i64)) {
                                    "\nLast account fill"
                                } else { "" }).to_string())]));
                        }
                    }

                    // A size cell places a limit, or a stop with Ctrl (Cmd on macOS).
                    let pointer_row = |pos: egui::Pos2| {
                        ((pos.y - rect.top()) / ROW)
                            .floor()
                            .clamp(0.0, (rows - 1) as f32) as usize
                    };
                    let cell_order = |pos: egui::Pos2, stop: bool| {
                        if read_only {
                            return None;
                        }
                        let (side, column) = if bid_column.contains(pos) {
                            (OrderSide::Buy, bid_column)
                        } else if ask_column.contains(pos) {
                            (OrderSide::Sell, ask_column)
                        } else {
                            return None;
                        };
                        let row = pointer_row(pos);
                        let at = row_price(row, side);
                        let order_type = if stop { OrderType::Stop(at) } else { OrderType::Limit(at) };
                        Some((side, order_type, row_rect(row, column)))
                    };
                    let stop = ui.input(|input| input.modifiers.command);
                    if let Some(pos) = response.hover_pos()
                        && let Some((side, order_type, cell)) = cell_order(pos, stop)
                    {
                        match checked(side, order_type) {
                            Ok(request) => {
                                let color = side_color(&theme, side);
                                let outline = cell.shrink(1.0);
                                let corners = [
                                    outline.left_top(),
                                    outline.right_top(),
                                    outline.right_bottom(),
                                    outline.left_bottom(),
                                    outline.left_top(),
                                ];
                                painter.extend(egui::Shape::dashed_line(
                                    &corners,
                                    Stroke::new(1.0, color),
                                    3.0,
                                    2.0,
                                ));
                                let margin = if side == OrderSide::Buy {
                                    buy_margin
                                } else {
                                    sell_margin
                                };
                                let tag_box = row_rect(pointer_row(pos), margin);
                                painter.rect_filled(tag_box, 2.0, theme.ui.border);
                                text(
                                    ui,
                                    tag_box.center(),
                                    Align2::CENTER_CENTER,
                                    tag(&request.order_type),
                                    theme.text.tiny,
                                    theme.ui.text_muted,
                                );
                                if response.clicked() {
                                    action = Some(Action::Place(request));
                                }
                            }
                            Err(reason) => {
                                response.clone().on_hover_text(l10n::text(ui.ctx(), reason));
                            }
                        }
                    }

                    if !read_only {
                        if response.secondary_clicked() {
                            self.level_menu = response.interact_pointer_pos()
                                .filter(|pos| rect.contains(*pos))
                                .map(|pos| {
                                    let row = pointer_row(pos);
                                    [row_price(row, OrderSide::Buy), row_price(row, OrderSide::Sell)]
                                });
                        }
                        if let Some([buy_at, sell_at]) = self.level_menu {
                            egui::Popup::context_menu(&response)
                                .id(ui.make_persistent_id("dom_level_menu"))
                                .show(|ui| {
                                    let entries = [
                                        (OrderSide::Buy, OrderType::Limit(buy_at), "Buy limit {price}"),
                                        (OrderSide::Sell, OrderType::Limit(sell_at), "Sell limit {price}"),
                                        (OrderSide::Buy, OrderType::Stop(buy_at), "Buy stop {price}"),
                                        (OrderSide::Sell, OrderType::Stop(sell_at), "Sell stop {price}"),
                                        (OrderSide::Buy, OrderType::StopLimit { stop: buy_at, limit: buy_at }, "Buy stop limit {price}"),
                                        (OrderSide::Sell, OrderType::StopLimit { stop: sell_at, limit: sell_at }, "Sell stop limit {price}"),
                                    ];
                                    let mut offered = false;
                                    for (side, order_type, key) in entries {
                                        if !market.capabilities.accepts(&order_type) {
                                            continue;
                                        }
                                        offered = true;
                                        let at = entry_price(&order_type).expect("a priced order");
                                        let label = l10n::format_text(ui.ctx(), key, &[("price", numbers.price(at))]);
                                        let request = checked(side, order_type);
                                        let mut button = ui.add_enabled(request.is_ok(), egui::Button::new(label));
                                        if let Err(reason) = &request {
                                            button = button.on_disabled_hover_text(l10n::text(ui.ctx(), reason));
                                        }
                                        if button.clicked() && let Ok(request) = request {
                                            action = Some(Action::Place(request));
                                        }
                                    }
                                    if !offered {
                                        muted(ui, "The account does not accept orders at a price");
                                    }
                                });
                        }
                    }

                    // The working orders in the margin of their side: drag one to move it, click its cross
                    // or right-click it to cancel it. Each tag shows an order at one of its prices: a
                    // stop-limit order's limit gets a tag of its own unless it falls in the stop's row.
                    let pointer = ui.input(|input| input.pointer.interact_pos());
                    let mut groups = BTreeMap::<_, Vec<(&Order, f64, bool)>>::new();
                    for working in &orders {
                        let Some(at) = entry_price(&working.request.order_type) else {
                            continue;
                        };
                        let buy = working.request.side == OrderSide::Buy;
                        groups.entry((row_key(at), buy)).or_default().push((*working, at, false));
                        if let OrderType::StopLimit { limit, .. } = working.request.order_type
                            && limit.is_finite()
                            && row_key(limit) != row_key(at)
                        {
                            groups.entry((row_key(limit), buy)).or_default().push((*working, limit, true));
                        }
                    }
                    let tag_of = |order: &Order, limit: bool| {
                        if limit { "LMT" } else { tag(&order.request.order_type) }
                    };
                    for group in groups.values() {
                        let &(working, at, limit_leg) = group
                            .iter()
                            .find(|(order, ..)| self.selected.as_ref() == Some(&order.id))
                            .unwrap_or(&group[0]);
                        let side = working.request.side;
                        let margin = if side == OrderSide::Buy {
                            buy_margin
                        } else {
                            sell_margin
                        };
                        let id = ui.make_persistent_id(("dom_order", &working.id.0));
                        // The two tags of a stop-limit order drag apart.
                        let id = if limit_leg { id.with("limit") } else { id };
                        let dragging = ui.ctx().is_being_dragged(id);
                        let row = match pointer.filter(|_| dragging) {
                            Some(pos) => Some(pointer_row(pos)),
                            None => row_of(row_key(at)),
                        };
                        let Some(row) = row else {
                            continue;
                        };
                        let cell = row_rect(row, margin).shrink(2.0);
                        let tag_response = ui.interact(cell, id, Sense::click_and_drag());
                        // On top of the tag, the cross takes its clicks while a drag from it still
                        // moves the order.
                        let cross_rect = Rect::from_min_max(pos2(cell.right() - CROSS, cell.top()), cell.max);
                        let cancel = l10n::text(ui.ctx(), "Cancel order");
                        let cross = ui
                            .interact(cross_rect, id.with("cancel"), Sense::click())
                            .on_hover_text(&cancel);
                        cross.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &cancel));
                        if cross.clicked() || cross.secondary_clicked() {
                            action = Some(Action::Confirm(Box::new(TradingLineAction::Cancel(
                                working.clone(),
                            ))));
                        }
                        let color = side_color(&theme, side);
                        let color = if limit_leg { color.gamma_multiply(0.5) } else { color };
                        let painter = ui.painter();
                        painter.rect_filled(cell, 2.0, color.gamma_multiply(0.25));
                        if cross.hovered() {
                            painter.rect_filled(cross_rect, 2.0, color.gamma_multiply(0.25));
                        }
                        painter.rect_stroke(cell, 2.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
                        let centre = cross_rect.center();
                        let stroke = Stroke::new(1.5, color);
                        painter.line_segment([centre + vec2(-3.0, -3.0), centre + vec2(3.0, 3.0)], stroke);
                        painter.line_segment([centre + vec2(-3.0, 3.0), centre + vec2(3.0, -3.0)], stroke);
                        let label = tag_of(working, limit_leg);
                        let shown = if group.len() > 1 {
                            format!("{label} +{}", group.len() - 1)
                        } else {
                            label.to_owned()
                        };
                        text(
                            ui,
                            cell.with_max_x(cross_rect.left()).center(),
                            Align2::CENTER_CENTER,
                            &shown,
                            10.0,
                            color,
                        );
                        let menu_id = id.with("menu");
                        // A lone order opens on a click; several, or an account that cannot modify
                        // orders, keep the menu.
                        let menu = group.len() > 1 || !market.capabilities.modify;
                        if menu {
                            egui::Popup::menu(&tag_response).id(menu_id).show(|ui| {
                                if group.len() > 1 {
                                    ui.label(l10n::text(ui.ctx(), "Choose an order to drag, edit or cancel"));
                                    for &(order, at, limit) in group {
                                        let label = format!(
                                            "{} {} @ {} · {}",
                                            format_size(order.request.quantity - order.filled),
                                            l10n::text(ui.ctx(), tag_of(order, limit)),
                                            numbers.price(at),
                                            order.id.0,
                                        );
                                        if ui
                                            .selectable_label(order.id == working.id, label)
                                            .clicked()
                                        {
                                            self.selected = Some(order.id.clone());
                                        }
                                    }
                                    ui.separator();
                                }
                                if ui.add_enabled(market.capabilities.modify, egui::Button::new(l10n::text(ui.ctx(), "Edit order")))
                                    .on_disabled_hover_text(l10n::text(ui.ctx(), "The account does not support modifying orders"))
                                    .clicked() {
                                    action = Some(Action::Edit(working.clone()));
                                }
                                if ui.button(l10n::text(ui.ctx(), "Cancel order")).clicked() {
                                    action = Some(Action::Confirm(Box::new(TradingLineAction::Cancel(working.clone()))));
                                }
                            });
                        }
                        let hint = if !menu {
                            "{0} {1} @ {2} {label} · {3}. Drag to move, click to edit, right-click to cancel."
                        } else if market.capabilities.modify {
                            "{0} {1} @ {2} {label} · {3}. Drag to move, double-click to edit, right-click to cancel. {4} order(s) here; click for the menu"
                        } else {
                            "{0} {1} @ {2} {label} · {3}. The account does not support modifying orders; right-click to cancel. {4} order(s) here; click for the menu"
                        };
                        let tag_response = tag_response.on_hover_text(l10n::format_text(ui.ctx(), hint, &[("0", side.label().to_string()), ("1", numbers.quantity(working.request.quantity - working.filled, quantity_decimals)), ("2", numbers.price(at)), ("label", label.to_string()), ("3", working.id.0.to_string()), ("4", format!("{}", group.len()))]));
                        // A recent tab click can count a tag's double click as three clicks.
                        let edit = if menu {
                            tag_response.double_clicked() || tag_response.triple_clicked()
                        } else {
                            tag_response.clicked()
                        };
                        if edit {
                            egui::Popup::close_id(ui.ctx(), menu_id);
                            if market.capabilities.modify {
                                action = Some(Action::Edit(working.clone()));
                            }
                        }
                        if tag_response.secondary_clicked() {
                            action = Some(Action::Confirm(Box::new(TradingLineAction::Cancel(
                                working.clone(),
                            ))));
                        }
                        // A stop-limit's own limit tag moves its limit only; any other tag moves
                        // the order's exits with it.
                        if tag_response.drag_stopped()
                            && market.capabilities.modify
                            && if limit_leg {
                                market.capabilities.modify_price
                            } else {
                                market.capabilities.moves_entry(&working.request)
                            }
                            && let Some(pos) = pointer
                        {
                            // Whole rows: the order keeps its place within its row.
                            let rows_moved = top
                                .saturating_sub(pointer_row(pos) as i64)
                                .saturating_sub(row_key(at));
                            let moved =
                                price(ticks(at).saturating_add(rows_moved.saturating_mul(step)));
                            if moved > 0.0 && moved != at {
                                let shift = |other: f64| {
                                    if tick_grid.is_flat() {
                                        to_step(other + moved - at, tick, f64::round)
                                    } else {
                                        tick_grid.offset(other, tick_grid.steps_between(at, moved))
                                    }
                                };
                                let mut changed = working.request.clone();
                                changed.order_type = match changed.order_type {
                                    OrderType::Limit(_) => OrderType::Limit(moved),
                                    OrderType::Stop(_) => OrderType::Stop(moved),
                                    OrderType::StopLimit { stop, .. } if limit_leg => {
                                        OrderType::StopLimit { stop, limit: moved }
                                    }
                                    // A limit in the stop's row shares its tag and moves with it.
                                    OrderType::StopLimit { limit, .. } => OrderType::StopLimit {
                                        stop: moved,
                                        limit: if row_key(limit) == row_key(at) {
                                            shift(limit)
                                        } else {
                                            limit
                                        },
                                    },
                                    other => other,
                                };
                                // The exits follow the stop, as on the chart, and stay when only the
                                // limit moves.
                                if !limit_leg {
                                    changed.take_profit = changed.take_profit.map(shift);
                                    for level in &mut changed.take_profit_levels {
                                        level.price = shift(level.price);
                                        level.stop_loss = level.stop_loss.map(shift);
                                    }
                                    changed.stop_loss = changed.stop_loss.map(shift);
                                }
                                let valid = |price: f64| price.is_finite() && price > 0.0;
                                if changed.take_profit.is_none_or(valid)
                                    && changed.take_profit_levels.iter().all(|l| valid(l.price) && l.stop_loss.is_none_or(valid))
                                    && changed.stop_loss.is_none_or(valid)
                                    && match changed.order_type {
                                        OrderType::StopLimit { limit, .. } => valid(limit),
                                        _ => true,
                                    }
                                {
                                    let modify = TradingLineAction::Modify(working.clone(), changed);
                                    action = Some(Action::Confirm(Box::new(modify)));
                                }
                            }
                        }
                    }

                    // The sizes in view, the lock and the buttons that cancel every buy or every sell.
                    let (total_rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
                    let [
                        buy_margin,
                        bid_column,
                        price_column,
                        ask_column,
                        sell_margin,
                    ] = columns(total_rect, widths);
                    for (side, margin, column, index) in [
                        (OrderSide::Buy, buy_margin, bid_column, 0),
                        (OrderSide::Sell, sell_margin, ask_column, 1),
                    ] {
                        let color = side_color(&theme, side);
                        let cell = column.shrink2(vec2(2.0, 2.0));
                        ui.painter()
                            .rect_filled(cell, 2.0, color.gamma_multiply(0.3));
                        text(
                            ui,
                            cell.center(),
                            Align2::CENTER_CENTER,
                            &totals[index],
                            theme.text.body,
                            theme.ui.text,
                        );
                        if read_only {
                            continue;
                        }
                        let ids: Vec<_> = (orders.iter())
                            .filter(|order| order.request.side == side)
                            .map(|order| order.id.clone())
                            .collect();
                        let label = match side {
                            OrderSide::Buy => "Cancel all buys",
                            OrderSide::Sell => "Cancel all sells",
                        };
                        let response = ui
                            .interact(
                                margin,
                                ui.make_persistent_id(("dom_cancel", index)),
                                Sense::click(),
                            )
                            .on_hover_text(l10n::text(ui.ctx(), label));
                        let translated_label = l10n::text(ui.ctx(), label);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, !ids.is_empty(), &translated_label)
                        });
                        let ink = if response.hovered() && !ids.is_empty() {
                            theme.ui.text
                        } else {
                            theme.ui.text_muted
                        };
                        let (cross, count) = if index == 0 {
                            (
                                margin.left_center() + vec2(8.0, 0.0),
                                margin.left_center() + vec2(20.0, 0.0),
                            )
                        } else {
                            (
                                margin.right_center() - vec2(8.0, 0.0),
                                margin.right_center() - vec2(20.0, 0.0),
                            )
                        };
                        let painter = ui.painter();
                        let stroke = Stroke::new(1.3, ink);
                        painter.line_segment([cross + vec2(-4.0, -4.0), cross + vec2(4.0, 4.0)], stroke);
                        painter.line_segment([cross + vec2(-4.0, 4.0), cross + vec2(4.0, -4.0)], stroke);
                        let align = if index == 0 {
                            Align2::LEFT_CENTER
                        } else {
                            Align2::RIGHT_CENTER
                        };
                        text(ui, count, align, &ids.len().to_string(), 12.0, ink);
                        if response.clicked() && !ids.is_empty() {
                            action = Some(Action::Cancel(ids));
                        }
                    }
                    if read_only {
                        return;
                    }
                    let lock = Rect::from_center_size(price_column.center() - vec2(13.0, 0.0), vec2(24.0, 24.0));
                    let lock_response = ui
                        .interact(lock, ui.make_persistent_id("dom_lock"), Sense::click())
                        .on_hover_text(l10n::text(
                            ui.ctx(),
                            if self.locked {
                                "Re-centre the ladder on the market"
                            } else {
                                "Keep the ladder from re-centring on the market"
                            },
                        ));
                    let translated_label = l10n::text(ui.ctx(), "Lock the ladder");
                    lock_response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, self.locked, &translated_label)
                    });
                    if lock_response.clicked() {
                        self.locked = !self.locked;
                        if !self.locked {
                            self.centre = middle;
                        }
                    }
                    let icon = if self.locked {
                        &icons::LOCK
                    } else {
                        &icons::UNLOCK
                    };
                    let ink = if self.locked || lock_response.hovered() {
                        theme.ui.text
                    } else {
                        theme.ui.text_muted
                    };
                    icon.as_image_tinted(vec2(16.0, 16.0), ink)
                        .paint_at(ui, Rect::from_center_size(lock.center(), vec2(16.0, 16.0)));
                    let centre_rect = Rect::from_center_size(price_column.center() + vec2(13.0, 0.0), vec2(24.0, 24.0));
                    let centre_response = ui.interact(centre_rect, ui.make_persistent_id("dom_center"), Sense::click())
                        .on_hover_text(l10n::text(ui.ctx(), "Center the ladder on the market (Shift+Alt+C)"));
                    let translated_label = l10n::text(ui.ctx(), "Center");
                    centre_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &translated_label));
                    let ink = if centre_response.hovered() { theme.ui.text } else { theme.ui.text_muted };
                    icons::MOVE_VERTICAL.as_image_tinted(vec2(16.0, 16.0), ink)
                        .paint_at(ui, Rect::from_center_size(centre_rect.center(), vec2(16.0, 16.0)));
                    center = centre_response.clicked();

                });
        });
        if i64::from(self.ticks_per_row.max(1)) != step {
            // Sizes and changes are kept per row, and a row of another step is another price.
            self.sizes = Default::default();
            self.changes = Default::default();
            self.observed = false;
        }
        if read_only {
            let last = market
                .last
                .map_or_else(|| "-".to_owned(), |last| numbers.price(last));
            ui.label(l10n::format_text(
                ui.ctx(),
                "Last: {price}",
                &[("price", last)],
            ));
            let spread = market.bid.zip(market.ask).map_or_else(
                || "-".to_owned(),
                |(bid, ask)| {
                    l10n::format_text(
                        ui.ctx(),
                        if tick_grid.steps_between(bid, ask) == 1.0 {
                            "{price} ({ticks} tick)"
                        } else {
                            "{price} ({ticks} ticks)"
                        },
                        &[
                            ("price", numbers.price(ask - bid)),
                            ("ticks", tick_grid.steps_between(bid, ask).to_string()),
                        ],
                    )
                },
            );
            ui.label(l10n::format_text(
                ui.ctx(),
                "Spread: {spread}",
                &[("spread", spread)],
            ));
            let center = ui.button(l10n::text(ui.ctx(), "Center")).clicked();
            if center || Self::shortcut(ui) {
                self.centre = middle;
                self.scroll = 0.0;
            }
            return None;
        }
        self.centre?;
        let (quantity, time_in_force) = entry?;

        // The position and its profit or loss.
        ui.columns(2, |halves| {
            let (text_color, label) = match position {
                Some(position) => {
                    let mut label = numbers.quantity(position.quantity, quantity_decimals);
                    if let Some(entry) = position.known_average_price() {
                        label.push_str(" @ ");
                        label.push_str(&numbers.price(entry));
                    }
                    let side = if position.quantity > 0.0 {
                        OrderSide::Buy
                    } else {
                        OrderSide::Sell
                    };
                    (side_color(&theme, side), label)
                }
                None => (theme.ui.text_muted, "Flat".to_owned()),
            };
            boxed(&mut halves[0], &label, text_color);
            // Match the position line, including a money figure reported by the broker.
            let (pnl, value) = match position {
                Some(position)
                    if !position.average_price_unknown || position.unrealized_pnl.is_some() =>
                {
                    let entry = position.known_average_price();
                    let per_point = position.quantity.abs() * market.rules.point_value;
                    let gain = last_price
                        .zip(entry)
                        .map(|(last, entry)| (last - entry) * position.quantity.signum())
                        .or_else(|| position.unrealized_pnl.map(|pnl| pnl / per_point))
                        .unwrap_or_default();
                    let money = match (market.pnl_unit, position.unrealized_pnl) {
                        (crate::chart::PnlUnit::Money, Some(pnl)) => pnl,
                        _ => gain * per_point,
                    };
                    let mut options = crate::chart::TradingLineOptions::new(market.currency, tick);
                    options.tick_tiers = market.tick_tiers;
                    options.pip_size = pip_size(market);
                    pnl_text(
                        &ctx,
                        market.pnl_unit,
                        money,
                        gain,
                        entry,
                        position.quantity.signum(),
                        &options,
                    )
                }
                _ => (String::new(), 0.0),
            };
            let color = match value {
                pnl if pnl > 0.0 => theme.ui.success,
                pnl if pnl < 0.0 => theme.ui.error,
                _ => theme.ui.text_muted,
            };
            boxed(&mut halves[1], &pnl, color);
        });

        // Flatten, cancel all and reverse.
        ui.columns(3, |thirds| {
            let open = position.is_some();
            let outlined = |ui: &mut Ui, enabled: bool, label: &str, why: &str| {
                let button = egui::Button::new(l10n::text(ui.ctx(), label))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, theme.ui.border))
                    .corner_radius(ui.active_theme().radius.md);
                let size = [ui.available_width(), 28.0];
                ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
                    .inner
                    .on_disabled_hover_text(l10n::text(ui.ctx(), why))
                    .clicked()
            };
            let why = |supported: bool, unsupported: &'static str| {
                if supported {
                    "There is no open position in this symbol"
                } else {
                    unsupported
                }
            };
            if outlined(
                &mut thirds[0],
                market.capabilities.close && open,
                "Flatten",
                why(
                    market.capabilities.close,
                    "The account does not support closing positions",
                ),
            ) && let Some(position) = position
            {
                action = Some(Action::Confirm(Box::new(TradingLineAction::Close(
                    position.clone(),
                ))));
            }
            if outlined(
                &mut thirds[1],
                !orders.is_empty(),
                "CXL All",
                "There are no working orders in this symbol",
            ) {
                action = Some(Action::Cancel(
                    orders.iter().map(|order| order.id.clone()).collect(),
                ));
            }
            if outlined(
                &mut thirds[2],
                market.capabilities.reverse && open,
                "Reverse",
                why(
                    market.capabilities.reverse,
                    "The account does not support reversing positions",
                ),
            ) && let Some(position) = position
            {
                action = Some(Action::Confirm(Box::new(TradingLineAction::Reverse(
                    position.clone(),
                ))));
            }
        });

        // Market orders of the quantity between them.
        ui.columns(3, |thirds| {
            for (index, side) in [(0, OrderSide::Buy), (2, OrderSide::Sell)] {
                let ui = &mut thirds[index];
                let label = match side {
                    OrderSide::Buy => "Buy Mkt",
                    OrderSide::Sell => "Sell Mkt",
                };
                let button = egui::Button::new(
                    egui::RichText::new(l10n::text(ui.ctx(), label)).color(match side {
                        OrderSide::Buy => theme.ui.accent_text,
                        OrderSide::Sell => theme.ui.danger_text,
                    }),
                )
                .fill(side_fill(&theme, side))
                .stroke(Stroke::NONE)
                .corner_radius(ui.active_theme().radius.md);
                let request = order(side, OrderType::Market);
                let enabled = market.capabilities.market && request.is_ok();
                let size = [ui.available_width(), 29.0];
                let response = ui
                    .add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
                    .inner;
                let response = match &request {
                    Err(reason) => response.on_disabled_hover_text(l10n::text(ui.ctx(), reason)),
                    Ok(_) => response,
                };
                if response.clicked()
                    && let Ok(request) = request
                {
                    action = Some(Action::Place(request));
                }
            }
            field(&mut thirds[1], |ui| {
                // No caption sits next to the field, so it carries its name itself.
                number(ui, "dom_quantity", quantity, quantity_decimals)
                    .accessible_name(l10n::text(ui.ctx(), "Quantity"));
            });
        });

        // The Details section with the time in force of the ladder's orders.
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        let details = ui.interact(row, ui.make_persistent_id("dom_details"), Sense::click());
        let translated_label = l10n::text(ui.ctx(), "Details");
        details.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, self.details, &translated_label)
        });
        if details.clicked() {
            self.details = !self.details;
        }
        let galley = ui.painter().layout_no_wrap(
            l10n::text(ui.ctx(), "DETAILS  "),
            egui::FontId::proportional(11.0),
            theme.ui.text_muted,
        );
        let width = galley.size().x;
        ui.painter().galley(
            row.left_center() - vec2(0.0, galley.size().y / 2.0),
            galley,
            theme.ui.text_muted,
        );
        let at = row.left_center() + vec2(width, 0.0);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            time_in_force.label(),
            11.0,
            theme.ui.text_disabled,
        );
        chevron(
            ui,
            pos2(row.right() - 8.0, row.center().y),
            theme.ui.text,
            self.details,
        );
        if self.details {
            muted(ui, "Time in force");
            time_in_force_menu(ui, "dom_tif", time_in_force, market.rules);
        }
        if (center || Self::shortcut(ui))
            && let Some(middle) = middle
        {
            self.centre = Some(middle);
            self.scroll = 0.0;
        }
        action
    }
}

/// The price of one pip of the market's symbol: its pip value over the value of one price
/// unit, which is the instrument's pip size unless the broker's rules set the pip value.
pub(super) fn pip_size(market: &Market<'_>) -> Option<f64> {
    market
        .pip_value
        .map(|value| value / market.rules.point_value)
        .filter(|pip| pip.is_finite() && *pip > 0.0)
}

/// `label` centred in a bordered box the width of `ui`.
fn boxed(ui: &mut Ui, label: &str, color: Color32) {
    let theme = ui.active_theme();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, theme.ui.border),
        egui::StrokeKind::Inside,
    );
    text(
        ui,
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme.text.body,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wheel input moves whole price rows below zero and retains the nonnegative market floor.
    #[test]
    fn negative_prices_scroll_by_whole_rows() {
        use crate::model::{Capabilities, TradingRules};

        for read_only in [true, false] {
            for (step, last, bid, ask, initial, down, back) in [
                (
                    1,
                    Some(-10.0),
                    Some(-10.25),
                    Some(-10.0),
                    if read_only { -40 } else { -41 },
                    if read_only { -42 } else { -43 },
                    if read_only { -40 } else { -41 },
                ),
                (1, Some(-0.1), None, None, 0, -2, 0),
                (1, None, None, None, -40, -42, -40),
                (1, Some(0.25), Some(0.0), Some(0.25), 1, 0, 2),
                (1, Some(0.0), Some(0.0), Some(0.0), 0, 0, 2),
                (1, None, None, None, 1, 0, 2),
                (4, None, None, None, -40, -48, -40),
                (4, Some(0.25), Some(0.0), Some(0.25), 1, 0, 8),
            ] {
                let ctx = egui::Context::default();
                let rules = TradingRules::new("SPREAD");
                let market = Market {
                    symbol: "SPREAD",
                    formatter: None,
                    pip_value: None,
                    last,
                    bid,
                    ask,
                    tick: 0.25,
                    tick_tiers: &[],
                    decimals: 2,
                    currency: "USD",
                    balance: None,
                    available_funds: None,
                    capabilities: Capabilities::none(),
                    rules: &rules,
                    rules_ready: true,
                    offline: None,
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
                let mut ladder = Ladder {
                    centre: last.is_none().then_some(initial),
                    locked: !read_only,
                    ticks_per_row: step,
                    ..Default::default()
                };
                let frame = |ladder: &mut Ladder, events| {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(300.0, 700.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let mut quantity = 1.0;
                            let mut tif = TimeInForce::Day;
                            let entry = (!read_only).then_some((&mut quantity, &mut tif));
                            assert_eq!(ladder.draw(ui, "SPREAD", &market, entry), None);
                        },
                    )
                    .drop_without_applying_deltas();
                };
                frame(&mut ladder, vec![]);
                assert_eq!(ladder.centre, Some(initial));
                // 40 points / 20 points per row = two rows: two ticks at one tick per row, eight at
                // four.
                for (delta, expected) in [(-40.0, down), (40.0, back)] {
                    frame(
                        &mut ladder,
                        vec![
                            egui::Event::PointerMoved(pos2(150.0, 200.0)),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: vec2(0.0, delta),
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Unknown,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    );
                    for _ in 0..60 {
                        frame(&mut ladder, vec![]);
                    }
                    assert_eq!(
                        ladder.centre,
                        Some(expected),
                        "read_only={read_only} step={step} last={last:?} initial={initial}"
                    );
                }
            }
        }
    }

    /// The book is observational even when the same market would accept a ticket order.
    #[test]
    fn read_only_rows_keep_their_prices_and_cannot_trade() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, TradingRules};

        let now = DateTime::from_timestamp(0, 0).unwrap();
        let level = |price, size| OrderBookLevel {
            price,
            size,
            order_cnt: Some(1),
        };
        let book = OrderBook {
            ts: now,
            symbol: "ES".into(),
            bids: vec![level(100.0, 5.0), level(99.75, 3.0)],
            asks: vec![level(100.25, 4.0)],
        };
        let rules = TradingRules::new("ES");
        let trades = [Tick::new(now, 100.0, 2.0, Some(OrderSide::Buy))];
        let trades = trades.iter().collect::<Vec<_>>();
        let mut market = Market {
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
                ..Capabilities::none()
            },
            rules: &rules,
            rules_ready: true,
            offline: None,
            ladder: Some(std::borrow::Cow::Borrowed(&book)),
            ladder_unavailable: None,
            highlights: Vec::new(),
            orders: &[],
            positions: &[],
            trades: &trades,
            session_open: None,
            last_fill: None,
            pnl_unit: crate::chart::PnlUnit::Money,
            logo: None,
            account: "",
            timezone: crate::scales::TimezoneMode::Utc,
        };
        let ctx = egui::Context::default();
        let frame = |ladder: &mut Ladder, market: &Market<'_>, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 700.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(ladder.draw(ui, "ES", market, None), None);
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = &shape.shape else {
                        return None;
                    };
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            labels
        };
        // A panel saved before rows were grouped restores with one tick per row.
        let saved = r#"{"symbol":"","tick":0.0,"ladder":{"centre":null,"locked":false,"columns":[false,false,false],"profile":"Total","accumulation":"Retained","reset_after":null}}"#;
        let mut ladder = serde_json::from_str::<DepthPanel>(saved).unwrap().ladder;
        let mut labels = frame(&mut ladder, &market, vec![]);
        for label in [
            "100.25",
            "100.00",
            "99.75",
            "5",
            "3",
            "4",
            "Last: 100.00",
            "Spread: 0.25 (1 tick)",
        ] {
            assert!(
                labels.iter().any(|(text, _)| text == label),
                "missing {label}: {labels:?}"
            );
        }
        assert_eq!(ladder.centre, Some(400));
        for (price, size, bid) in [
            ("100.00", "5", true),
            ("99.75", "3", true),
            ("100.25", "4", false),
        ] {
            let row = labels.iter().find(|(text, _)| text == price).unwrap().1;
            assert!(
                labels.iter().any(|(text, rect)| text == size
                    && (rect.center().y - row.center().y).abs() < 0.5
                    && if bid {
                        rect.right() < row.left()
                    } else {
                        rect.left() > row.right()
                    }),
                "{size} at {price} on bid={bid}: {labels:?}"
            );
        }
        for label in [
            "Flat",
            "Buy Mkt",
            "Sell Mkt",
            "CXL All",
            "Flatten",
            "Reverse",
            "DETAILS  ",
        ] {
            assert!(
                !labels.iter().any(|(text, _)| text == label),
                "account control {label}"
            );
        }
        // Click each of the three columns, with normal, modifier and secondary clicks.
        let price = labels
            .iter()
            .find(|(text, _)| text == "100.00")
            .unwrap()
            .1
            .center();
        for x in [30.0, price.x, 270.0] {
            let pos = pos2(x, price.y);
            for (button, modifiers) in [
                (egui::PointerButton::Primary, egui::Modifiers::NONE),
                (egui::PointerButton::Primary, egui::Modifiers::CTRL),
                (egui::PointerButton::Secondary, egui::Modifiers::NONE),
            ] {
                frame(
                    &mut ladder,
                    &market,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button,
                            pressed: true,
                            modifiers,
                        },
                        egui::Event::PointerButton {
                            pos,
                            button,
                            pressed: false,
                            modifiers,
                        },
                    ],
                );
            }
        }
        let after_clicks = frame(&mut ladder, &market, vec![]);
        assert!(
            !after_clicks
                .iter()
                .any(|(text, _)| text.starts_with("Buy limit"))
        );
        frame(
            &mut ladder,
            &market,
            vec![
                egui::Event::PointerMoved(price),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -40.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..60 {
            frame(&mut ladder, &market, vec![]);
        }
        // Two rows below 100.00 at a 0.25 tick are 99.50, independent of later book prices.
        assert_eq!(ladder.centre, Some(398));
        market.bid = Some(200.0);
        market.ask = Some(200.25);
        market.last = Some(200.0);
        let mut moved_book = book.clone();
        for level in moved_book.bids.iter_mut().chain(&mut moved_book.asks) {
            level.price += 100.0;
        }
        market.ladder = Some(std::borrow::Cow::Owned(moved_book));
        labels = frame(&mut ladder, &market, vec![]);
        assert_eq!(ladder.centre, Some(398));
        let pos = labels
            .iter()
            .find(|(text, _)| text == "Center")
            .unwrap()
            .1
            .center();
        frame(
            &mut ladder,
            &market,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(ladder.centre, Some(800));
        market.last = Some(300.0);
        frame(
            &mut ladder,
            &market,
            vec![egui::Event::Key {
                key: egui::Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT | egui::Modifiers::ALT,
            }],
        );
        assert_eq!(ladder.centre, Some(1200));
        ladder.columns = [true; 3];
        ladder.profile = Profile::Delta;
        ladder.accumulation = Accumulation::Manual;
        ladder.reset_after = Some(now);
        ladder.reset_seen = Some(2);
        ladder.ticks_per_row = 4;
        let panel = DepthPanel {
            symbol: "ES".into(),
            tick: 0.25,
            tick_tiers: Vec::new(),
            ladder,
        };
        let saved = serde_json::to_string(&panel).unwrap();
        let mut restored: DepthPanel = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.ladder.centre, Some(1200));
        assert_eq!(restored.ladder.columns, [true; 3]);
        assert!(restored.ladder.profile == Profile::Delta);
        assert!(restored.ladder.accumulation == Accumulation::Manual);
        assert_eq!(restored.ladder.reset_after, Some(now));
        assert_eq!(restored.ladder.reset_seen, Some(2));
        assert_eq!(restored.ladder.ticks_per_row, 4);
        let mut chart = crate::widget::ChartBuilder::new()
            .with_symbol("OTHER")
            .build();
        chart.set_instrument(Some(
            crate::model::Instrument::new("OTHER")
                .with_tick_size(0.25)
                .with_services([crate::model::FeedService::Depth]),
        ));
        ctx.run_ui(Default::default(), |ui| restored.show(ui, &mut chart))
            .drop_without_applying_deltas();
        assert_eq!(restored.ladder.centre, None);
        assert_eq!(restored.ladder.reset_after, None);
        assert_eq!(restored.ladder.columns, [true; 3]);
        assert!(restored.ladder.profile == Profile::Delta);
        assert_eq!(restored.ladder.ticks_per_row, 4);

        // A depth-only host need not paint the chart to receive its pending book and executions.
        struct Feed(OrderBook);
        impl crate::data::Datafeed for Feed {
            fn resolve(&self, symbol: &str, reply: crate::data::Reply<crate::model::Instrument>) {
                // A feed may describe the symbol under another name.
                reply.send(Ok(crate::model::Instrument::new(format!("X:{symbol}"))
                    .with_tick_size(0.25)
                    .with_services([crate::model::FeedService::Depth])));
            }
            fn history(
                &self,
                _: crate::data::HistoryRequest,
                reply: crate::data::Reply<crate::data::HistoryPage>,
            ) {
                reply.send(Ok(crate::data::HistoryPage::new(vec![], true)));
            }
            fn trades(
                &self,
                _: crate::data::TradeRequest,
                reply: crate::data::Reply<crate::data::TradePage>,
            ) {
                let sell = Tick::new(
                    self.0.ts - chrono::TimeDelta::seconds(1),
                    100.0,
                    17.0,
                    Some(OrderSide::Sell),
                );
                reply.send(Ok(crate::data::TradePage::new(vec![sell], true)));
            }
            fn subscribe(&self, subscription: crate::data::Subscription) {
                subscription.sink.push_depth_snapshot(1, self.0.clone());
                subscription
                    .sink
                    .push_tick(Tick::new(self.0.ts, 100.0, 2.0, Some(OrderSide::Buy)));
            }
        }
        let mut chart = crate::widget::ChartBuilder::new()
            .with_symbol("ES")
            .with_feed(std::sync::Arc::new(Feed(book.clone())))
            .build();
        chart.set_trade_history_on_demand(true);
        let mut labels = Vec::new();
        for _ in 0..4 {
            let output = ctx.run_ui(Default::default(), |ui| restored.show(ui, &mut chart));
            labels = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = &shape.shape else {
                        return None;
                    };
                    Some(text.galley.text().to_owned())
                })
                .collect();
            output.drop_without_applying_deltas();
        }
        assert!(DepthPanel::is_available(&chart));
        assert!(
            labels.iter().any(|text| text == "Last: 100.00"),
            "{labels:?}"
        );
        assert!(labels.iter().any(|text| text == "5"), "{labels:?}");
        assert!(labels.iter().any(|text| text == "4"), "{labels:?}");
        assert!(labels.iter().any(|text| text == "17 | 2"), "{labels:?}");
    }

    /// A recorded session declares, per symbol, the services its events supply, so the depth
    /// panel and the volume footprint chart type stay offered during playback.
    #[test]
    fn recorded_replay_declares_the_services_its_events_supply() {
        use crate::data::{MarketEvent, OrderEvent, ReplayDriver, ReplayEvent, RestingOrder};
        use crate::model::{
            BarData, ChartType, FeedService::*, Instrument, Level1Quote, OrderBook, OrderBookLevel,
            Timeframe,
        };
        use crate::ui::top_toolbar::components::chart_type_selector::ChartTypeSelector;

        struct Row {
            symbol: &'static str,
            services: &'static [crate::model::FeedService],
            depth: bool,
            footprint: bool,
        }
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        let t1 = t0 + chrono::TimeDelta::seconds(1);
        let level = |price, size| OrderBookLevel {
            price,
            size,
            order_cnt: None,
        };
        let events = vec![
            (
                t0,
                "A",
                MarketEvent::DepthSnapshot {
                    sequence: 1,
                    book: OrderBook {
                        ts: t0,
                        symbol: "A".into(),
                        bids: vec![level(99.0, 5.0)],
                        asks: vec![level(101.0, 5.0)],
                    },
                },
            ),
            (
                t0,
                "D",
                MarketEvent::OrderSnapshot {
                    sequence: 1,
                    orders: vec![RestingOrder::new(1, OrderSide::Buy, 20.0, 5.0)],
                },
            ),
            (
                t1,
                "A",
                MarketEvent::Trade(Tick::new(t1, 100.0, 2.0, Some(OrderSide::Buy)).with_id(1)),
            ),
            (
                t1,
                "B",
                MarketEvent::Trade(Tick::new(t1, 50.0, 1.0, None).with_id(2)),
            ),
            (
                t1,
                "C",
                MarketEvent::Quote(Level1Quote {
                    ts: t1,
                    symbol: "C".into(),
                    bid: 9.0,
                    bid_size: 1.0,
                    ask: 11.0,
                    ask_size: 1.0,
                }),
            ),
            (
                t1,
                "D",
                MarketEvent::Order {
                    sequence: 2,
                    event: OrderEvent::Execute {
                        id: 1,
                        size: 2.0,
                        trade: Some(Tick::new(t1, 20.0, 2.0, Some(OrderSide::Sell))),
                    },
                },
            ),
        ];
        let events = (events.into_iter().enumerate())
            .map(|(seq, (time, symbol, event))| ReplayEvent::new(symbol, time, seq as u64, event))
            .collect();
        let mut instruments: Vec<_> = ["A", "B", "C", "D"]
            .into_iter()
            .map(|symbol| Instrument::new(symbol).with_tick_size(1.0))
            .collect();
        instruments.push(
            Instrument::new("E")
                .with_tick_size(1.0)
                .with_services([News]),
        );
        let driver = std::sync::Arc::new(ReplayDriver::new(events, instruments).unwrap());
        let ctx = egui::Context::default();
        for row in [
            Row {
                symbol: "A",
                services: &[LiveTrades, TradeSides, Depth, DepthHistory],
                depth: true,
                footprint: true,
            },
            Row {
                symbol: "B",
                services: &[LiveTrades],
                depth: false,
                footprint: true,
            },
            Row {
                symbol: "C",
                services: &[BestBidAsk],
                depth: false,
                footprint: false,
            },
            Row {
                symbol: "D",
                services: &[LiveTrades, TradeSides, Depth, DepthHistory, OrderDepth],
                depth: true,
                footprint: true,
            },
            Row {
                symbol: "E",
                services: &[],
                depth: false,
                footprint: false,
            },
        ] {
            let symbol = row.symbol;
            let mut chart = crate::widget::Chart::new(BarData::new());
            chart.set_symbol(symbol);
            chart.set_timeframe(Timeframe::Min1);
            chart.set_market_replay(Some(driver.clone()));
            for _ in 0..4 {
                if chart.instrument().is_some_and(|i| i.services.is_some()) {
                    break;
                }
                chart.pump(&ctx);
            }
            let services = chart.instrument().and_then(|i| i.services.clone());
            assert_eq!(services.as_deref(), Some(row.services), "{symbol}");
            assert_eq!(DepthPanel::is_available(&chart), row.depth, "{symbol}");
            let mut selector = ChartTypeSelector::default();
            selector.set_feed_capabilities(chart.feed_capabilities(), chart.instrument());
            let offered = selector.offers(ChartType::VolumeFootprint);
            assert_eq!(offered, row.footprint, "{symbol}");
            if symbol == "A" {
                let all = vec![
                    LiveTrades,
                    TradeSides,
                    BestBidAsk,
                    Depth,
                    DepthHistory,
                    OrderDepth,
                ];
                let declared = chart.feed_capabilities().and_then(|c| c.services.clone());
                assert_eq!(declared, Some(all));
            }
        }
    }

    /// Full prices, totals and paired quantities fit their grid cells, including in a narrow ticket.
    #[test]
    fn numeric_columns_fit_their_content_and_scroll_together() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, TradingRules};

        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for width in [300.0, 800.0] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                ctx.all_styles_mut(|style| {
                    style.interaction.tooltip_delay = 0.0;
                    style.interaction.show_tooltips_only_when_still = false;
                });
                let mut ladder = Ladder {
                    columns: [true; 3],
                    ..Default::default()
                };
                let rules = TradingRules::new("ES");
                let now = Utc::now();
                let trades = [
                    Tick::new(now, 6107.0, 1018.0, Some(OrderSide::Sell)),
                    Tick::new(now, 6107.0, 1637.0, Some(OrderSide::Buy)),
                ];
                let trades: Vec<_> = trades.iter().collect();
                let mut frame = |changed, events| {
                    let book = OrderBook {
                        ts: now,
                        symbol: "ES".into(),
                        bids: (0..48)
                            .map(|i| OrderBookLevel {
                                price: 6107.0 - i as f64 * 0.25,
                                size: match (i, changed) {
                                    (1, false) => 1.3,
                                    (1, true) => 1.0,
                                    (_, false) => 1018.0,
                                    (_, true) => 1018.0 + 1234.0,
                                },
                                order_cnt: Some(1018),
                            })
                            .collect(),
                        asks: (0..48)
                            .map(|i| OrderBookLevel {
                                price: 6107.25 + i as f64 * 0.25,
                                size: 1637.0,
                                order_cnt: Some(1637),
                            })
                            .collect(),
                    };
                    let market = Market {
                        symbol: "ES",
                        formatter: None,
                        pip_value: None,
                        last: Some(6107.0),
                        bid: Some(6107.0),
                        ask: Some(6107.25),
                        tick: 0.25,
                        tick_tiers: &[],
                        decimals: 2,
                        currency: "USD",
                        balance: None,
                        available_funds: None,
                        capabilities: Capabilities::none(),
                        rules: &rules,
                        rules_ready: true,
                        offline: None,
                        ladder: Some(std::borrow::Cow::Borrowed(&book)),
                        ladder_unavailable: None,
                        highlights: Vec::new(),
                        orders: &[],
                        positions: &[],
                        trades: &trades,
                        session_open: None,
                        last_fill: None,
                        pnl_unit: crate::chart::PnlUnit::Money,
                        logo: None,
                        account: "",
                        timezone: crate::scales::TimezoneMode::Utc,
                    };
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(width, 900.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ladder.show(ui, "ES", &market, &mut 1.0, &mut TimeInForce::Day);
                        },
                    );
                    output.textures_delta.clear();
                    output
                };
                for _ in 0..30 {
                    frame(false, vec![]).drop_without_applying_deltas();
                }
                let output = frame(true, vec![]);
                let labels: Vec<_> = output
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
                let price = labels
                    .iter()
                    .find(|(text, _)| text == "6,107.00")
                    .unwrap()
                    .1;
                let mut edges: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::LineSegment { points, .. }
                            if points[0].x == points[1].x
                                && points[0].y <= price.top()
                                && points[1].y >= price.bottom() =>
                        {
                            Some(points[0].x)
                        }
                        _ => None,
                    })
                    .collect();
                edges.sort_by(f32::total_cmp);
                let grid = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::LineSegment { points, .. }
                            if points[0].x == edges[0] && points[0].x == points[1].x =>
                        {
                            Some(Rect::from_two_pos(points[0], points[1]))
                        }
                        _ => None,
                    })
                    .unwrap();
                for (label, rect) in labels
                    .iter()
                    .filter(|(_, rect)| grid.y_range().contains(rect.center().y))
                {
                    let cell = edges
                        .windows(2)
                        .find(|edge| edge[0] <= rect.center().x && rect.center().x <= edge[1])
                        .unwrap();
                    assert!(
                        rect.left() >= cell[0] && rect.right() <= cell[1],
                        "{label} exceeds its cell at width {width}: {rect:?}, {cell:?}"
                    );
                }
                assert!(labels.iter().any(|(text, _)| text == "1,018 | 1,637"));
                assert!(labels.iter().any(|(text, _)| text == "+1,234 | -"));
                assert!(labels.iter().any(|(text, _)| text == "-0.3 | -"));
                assert_eq!(
                    labels
                        .iter()
                        .filter(|(text, _)| text == "Bid | Ask")
                        .count(),
                    3
                );
                let rect_for = |output: &egui::FullOutput, label: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.galley.rect.translate(text.pos.to_vec2()))
                            }
                            _ => None,
                        })
                        .unwrap()
                };
                let header = labels
                    .iter()
                    .find(|(text, _)| text == "Bid size")
                    .unwrap()
                    .1;
                let (total_label, total) = labels
                    .iter()
                    .find(|(_, rect)| {
                        (rect.center().x - header.center().x).abs() < 0.5
                            && rect.top() > grid.bottom()
                    })
                    .unwrap();
                assert!(total.left() >= edges[0] && total.right() <= edges[1]);
                let footer = ["Buy Mkt", "Sell Mkt"].map(|label| rect_for(&output, label));
                assert!(
                    footer
                        .iter()
                        .all(|rect| rect.left() >= 0.0 && rect.right() <= width)
                );
                output.drop_without_applying_deltas();
                // The hover text writes the change as the column does.
                let row = labels
                    .iter()
                    .find(|(text, _)| text == "6,106.75")
                    .unwrap()
                    .1
                    .center();
                let mut hovered = Vec::new();
                for events in [vec![egui::Event::PointerMoved(row)], vec![], vec![]] {
                    let output = frame(true, events);
                    hovered = output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                            _ => None,
                        })
                        .collect();
                    output.drop_without_applying_deltas();
                }
                assert!(
                    hovered.iter().any(|text| text.contains(
                        "Observed size change, not confirmed execution or cancellation: bid -0.3, ask none observed"
                    )),
                    "{hovered:?}"
                );

                let pointer = pos2(width / 2.0, price.center().y);
                let wheel = |delta| egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Default::default(),
                };
                frame(
                    true,
                    vec![egui::Event::PointerMoved(pointer), wheel(vec2(-40.0, 0.0))],
                )
                .drop_without_applying_deltas();
                let output = frame(true, vec![]);
                let shifted = rect_for(&output, "6,107.00");
                let moved = shifted.left() - price.left();
                assert_eq!(
                    moved < 0.0,
                    width == 300.0,
                    "scroll only when columns overflow"
                );
                assert_eq!(
                    shifted.top(),
                    price.top(),
                    "horizontal scroll keeps price rows"
                );
                assert!((rect_for(&output, total_label).left() - total.left() - moved).abs() < 0.1);
                assert_eq!(
                    ["Buy Mkt", "Sell Mkt"].map(|label| rect_for(&output, label)),
                    footer,
                    "footer stays in the ticket"
                );
                output.drop_without_applying_deltas();

                // Let horizontal wheel smoothing finish before checking the other axis.
                for _ in 0..30 {
                    frame(true, vec![]).drop_without_applying_deltas();
                }
                let output = frame(true, vec![]);
                let before = rect_for(&output, "6,107.00");
                output.drop_without_applying_deltas();
                frame(true, vec![wheel(vec2(0.0, 40.0))]).drop_without_applying_deltas();
                for _ in 0..30 {
                    frame(true, vec![]).drop_without_applying_deltas();
                }
                let output = frame(true, vec![]);
                let after = rect_for(&output, "6,107.00");
                assert_eq!(after.left(), before.left(), "vertical wheel keeps columns");
                assert!(
                    after.top() > before.top(),
                    "vertical wheel moves price rows"
                );
                output.drop_without_applying_deltas();
            }
        }
    }

    /// The profile sums the retained trades, those since the session open, or those after the last
    /// reset, which later live trades extend and an earlier session open does not move.
    #[test]
    fn accumulation_follows_the_session_and_the_reset() {
        let start: DateTime<Utc> = "2026-01-05T14:00:00Z".parse().unwrap();
        let at = |minute| start + chrono::TimeDelta::minutes(minute);
        let owned: Vec<_> = (0..6).map(|m| Tick::new(at(m), 100.0, 1.0, None)).collect();
        let trades: Vec<&Tick> = owned.iter().collect();
        let minutes = |ladder: &Ladder, held: usize, open| {
            let held = &trades[..held];
            let shown = ladder.accumulated(held, open);
            shown
                .iter()
                .map(|t| (t.ts - start).num_minutes())
                .collect::<Vec<_>>()
        };
        let mut ladder = Ladder::default();
        assert_eq!(minutes(&ladder, 6, Some(at(3))), [0, 1, 2, 3, 4, 5]);
        ladder.accumulation = Accumulation::Session;
        assert_eq!(minutes(&ladder, 6, Some(at(3))), [3, 4, 5]);
        // The next session opens: its first trade alone.
        assert_eq!(minutes(&ladder, 6, Some(at(5))), [5]);
        ladder.accumulation = Accumulation::Manual;
        assert_eq!(minutes(&ladder, 6, None), [0, 1, 2, 3, 4, 5]);
        ladder.reset_after = Some(at(3));
        assert_eq!(minutes(&ladder, 4, None), Vec::<i64>::new());
        assert_eq!(minutes(&ladder, 6, Some(at(1))), [4, 5]);
        // A reset saved before it counted the trades at its stamp still leaves them all out, and
        // one saved without its lock restores unlocked.
        let saved = r#"{"centre":null,"columns":[false,false,false],"profile":"Total","accumulation":"Manual","ticks_per_row":0,"reset_after":"2026-01-05T14:03:00Z"}"#;
        let saved: Ladder = serde_json::from_str(saved).unwrap();
        assert_eq!(minutes(&saved, 6, None), [4, 5]);
        assert!(!saved.locked);
    }

    /// A Reset counts the executions that arrive after it with the timestamp of the last one before
    /// it, and only those.
    #[test]
    fn a_reset_counts_later_executions_that_share_its_timestamp() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, TradingRules};

        let at: DateTime<Utc> = "2026-01-05T14:03:00Z".parse().unwrap();
        let before = Tick::new(at, 100.0, 2.0, Some(OrderSide::Sell));
        let after = Tick::new(at, 100.0, 5.0, Some(OrderSide::Buy));
        let level = |price| OrderBookLevel {
            price,
            size: 1.0,
            order_cnt: Some(1),
        };
        let book = OrderBook {
            ts: at,
            symbol: "ES".into(),
            bids: vec![level(100.0)],
            asks: vec![level(100.25)],
        };
        let rules = TradingRules::new("ES");
        let ctx = egui::Context::default();
        let frame = |ladder: &mut Ladder, trades: &[&Tick], events: Vec<egui::Event>| {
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
                capabilities: Capabilities::none(),
                rules: &rules,
                rules_ready: true,
                offline: None,
                ladder: Some(std::borrow::Cow::Borrowed(&book)),
                ladder_unavailable: None,
                highlights: Vec::new(),
                orders: &[],
                positions: &[],
                trades,
                session_open: None,
                last_fill: None,
                pnl_unit: crate::chart::PnlUnit::Money,
                logo: None,
                account: "",
                timezone: crate::scales::TimezoneMode::Utc,
            };
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 700.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ladder.draw(ui, "ES", &market, None);
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.galley.rect.translate(text.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            labels
        };
        let click = |labels: &[(String, Rect)], label: &str| {
            let pos = labels
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("missing {label}: {labels:?}"))
                .1
                .center();
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let mut ladder = Ladder {
            columns: [false, false, true],
            ..Default::default()
        };
        let labels = frame(&mut ladder, &[&before], vec![]);
        frame(&mut ladder, &[&before], click(&labels, "View"));
        let labels = frame(&mut ladder, &[&before], vec![]);
        frame(&mut ladder, &[&before], click(&labels, "Reset"));
        // A buy aggressor trades at the ask; no volume at the bid reads `-`.
        let labels = frame(&mut ladder, &[&before, &after], vec![]);
        assert!(labels.iter().any(|(text, _)| text == "- | 5"), "{labels:?}");
        assert!(
            !labels
                .iter()
                .any(|(text, _)| text == "2 | 5" || text == "2 | -"),
            "{labels:?}"
        );
    }

    /// Moving quotes must not move the price under a pressed cell or a dragged order.
    #[test]
    fn gestures_keep_their_price_while_the_book_moves() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, OrderStatus, TradingRules};
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for width in [340.0, 240.0] {
                for (gesture, stacked) in [
                    ("place", false),
                    ("place-quote", false),
                    ("modify", false),
                    ("cancel", false),
                    ("modify", true),
                    ("cancel", true),
                    ("edit", true),
                    ("double-click", true),
                ] {
                    let ctx = egui::Context::default();
                    crate::theme::apply_to_egui(&ctx, &theme);
                    // An unlocked ladder follows the market.
                    let mut ladder = Ladder {
                        locked: false,
                        ..Default::default()
                    };
                    let rules = TradingRules::new("ES");
                    let mut request =
                        OrderRequest::new("ES", OrderSide::Buy, 2.0, OrderType::Limit(99.5));
                    request.take_profit = Some(102.0);
                    request.stop_loss = Some(98.0);
                    let mut working = vec![Order::new(
                        OrderId::new("bid"),
                        request.clone(),
                        OrderStatus::Working,
                    )];
                    if stacked {
                        let mut second = working[0].clone();
                        second.id = OrderId::new("second");
                        second.request.quantity = 3.0;
                        second.request.take_profit = None;
                        second.request.take_profit_levels = vec![
                            crate::model::TakeProfitLevel::new(102.0, 1.0),
                            crate::model::TakeProfitLevel::new(103.0, 2.0),
                        ];
                        second.request.take_profit_levels[1].stop_loss = Some(97.0);
                        working.push(second);
                    }
                    let positions = [crate::model::Position::new("ES", 2.0, 99.0)];
                    let mut frame = |events, last: f64| {
                        let book = OrderBook {
                            ts: chrono::Utc::now(),
                            symbol: "ES".into(),
                            bids: vec![OrderBookLevel {
                                price: last - 0.25,
                                size: 3.0,
                                order_cnt: Some(2),
                            }],
                            asks: vec![OrderBookLevel {
                                price: last + 0.25,
                                size: 5.0,
                                order_cnt: Some(4),
                            }],
                        };
                        let market = Market {
                            symbol: "ES",
                            formatter: None,
                            pip_value: None,
                            last: Some(if gesture == "place-quote" {
                                100.0
                            } else {
                                last
                            }),
                            bid: Some(last - 0.25),
                            ask: Some(last + 0.25),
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
                                modify: true,
                                ..Capabilities::none()
                            },
                            rules: &rules,
                            rules_ready: true,
                            offline: None,
                            ladder: Some(std::borrow::Cow::Borrowed(&book)),
                            ladder_unavailable: None,
                            highlights: Vec::new(),
                            orders: &working,
                            positions: &positions,
                            trades: &[],
                            session_open: None,
                            last_fill: None,
                            pnl_unit: crate::chart::PnlUnit::Money,
                            logo: None,
                            account: "",
                            timezone: crate::scales::TimezoneMode::Utc,
                        };
                        let mut action = None;
                        let output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    vec2(width, 600.0),
                                )),
                                events,
                                ..Default::default()
                            },
                            |ui| {
                                action =
                                    ladder.show(ui, "ES", &market, &mut 1.0, &mut TimeInForce::Day)
                            },
                        );
                        let labels: BTreeMap<_, _> = output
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
                    let (_, labels) = frame(vec![], 100.0);
                    assert_eq!(
                        (labels["99.50"].y - labels["99.75"].y).abs(),
                        20.0,
                        "price rows must stay 20 points apart"
                    );
                    assert!(
                        labels.contains_key("+2.00 USD"),
                        "mark an unpriced position"
                    );
                    let start = if gesture.starts_with("place") {
                        pos2(labels["Bid size"].x, labels["99.50"].y)
                    } else {
                        labels[if stacked { "LIMIT +1" } else { "LIMIT" }]
                    };
                    if stacked {
                        let click = |pos, pressed| egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        };
                        frame(vec![egui::Event::PointerMoved(start)], 100.0);
                        frame(vec![click(start, true)], 100.0);
                        frame(vec![click(start, false)], 100.0);
                        let (_, menu) = frame(vec![], 100.0);
                        let choice = menu["3 LIMIT @ 99.50 · second"];
                        frame(vec![egui::Event::PointerMoved(choice)], 100.0);
                        frame(vec![click(choice, true)], 100.0);
                        frame(vec![click(choice, false)], 100.0);
                        frame(vec![], 100.0);
                        if gesture == "edit" {
                            frame(vec![egui::Event::PointerMoved(start)], 100.0);
                            frame(vec![click(start, true)], 100.0);
                            frame(vec![click(start, false)], 100.0);
                            let (_, menu) = frame(vec![], 100.0);
                            let edit = menu["Edit order"];
                            frame(vec![egui::Event::PointerMoved(edit)], 100.0);
                            frame(vec![click(edit, true)], 100.0);
                            assert_eq!(
                                frame(vec![click(edit, false)], 100.0).0,
                                Some(Action::Edit(working[1].clone())),
                                "edit the chosen order at {width}"
                            );
                            continue;
                        }
                        if gesture == "double-click" {
                            // Right after the choice a double click counts as three clicks, later as
                            // two; both edit the chosen order.
                            for wait in [0, 20] {
                                for _ in 0..wait {
                                    frame(vec![], 100.0);
                                }
                                frame(vec![egui::Event::PointerMoved(start)], 100.0);
                                for pressed in [true, false, true] {
                                    frame(vec![click(start, pressed)], 100.0);
                                }
                                assert_eq!(
                                    frame(vec![click(start, false)], 100.0).0,
                                    Some(Action::Edit(working[1].clone())),
                                    "double-click {wait} frames after the choice at {width}"
                                );
                            }
                            continue;
                        }
                    }
                    let end = if gesture == "modify" {
                        pos2(start.x, labels["99.00"].y)
                    } else {
                        start
                    };
                    let button = if gesture == "cancel" {
                        egui::PointerButton::Secondary
                    } else {
                        egui::PointerButton::Primary
                    };
                    let click = |pos, pressed| egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Default::default(),
                    };
                    frame(vec![egui::Event::PointerMoved(start)], 100.0);
                    assert!(frame(vec![click(start, true)], 100.0).0.is_none());
                    assert!(
                        frame(vec![egui::Event::PointerMoved(end)], 110.0)
                            .0
                            .is_none()
                    );
                    let (action, labels) = frame(vec![click(end, false)], 110.0);
                    let pnl = if gesture == "place-quote" {
                        "+2.00 USD"
                    } else {
                        "+22.00 USD"
                    };
                    assert!(labels.contains_key(pnl), "mark the moving position");
                    let original = &working[usize::from(stacked)];
                    request.quantity = original.request.quantity;
                    let expected = match gesture {
                        "place" | "place-quote" => Action::Place(OrderRequest::new(
                            "ES",
                            OrderSide::Buy,
                            1.0,
                            OrderType::Limit(99.5),
                        )),
                        "modify" => {
                            request.order_type = OrderType::Limit(99.0);
                            if stacked {
                                request.take_profit = None;
                                request.take_profit_levels = vec![
                                    crate::model::TakeProfitLevel::new(101.5, 1.0),
                                    crate::model::TakeProfitLevel::new(102.5, 2.0),
                                ];
                                request.take_profit_levels[1].stop_loss = Some(96.5);
                            } else {
                                request.take_profit = Some(101.5);
                            }
                            request.stop_loss = Some(97.5);
                            Action::Confirm(Box::new(TradingLineAction::Modify(
                                original.clone(),
                                request,
                            )))
                        }
                        _ => Action::Confirm(Box::new(TradingLineAction::Cancel(original.clone()))),
                    };
                    assert_eq!(action, Some(expected), "{gesture} at {width}");
                    let (_, labels) = frame(vec![], 110.0);
                    assert!(
                        labels.contains_key("110.00"),
                        "follow the book even without a trade"
                    );
                }
            }
        }
    }

    #[test]
    fn size_changes_distinguish_empty_sides_from_missing_snapshots() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, TradingRules};
        let rules = TradingRules::new("ES");
        // The bid levels of each book, `None` for a missing snapshot. A row changes by the change
        // of its total: at four ticks a row, 100.25 and 100.00 share the row 100.00 to 100.75.
        let at_100 = |size: f64| {
            Some(if size > 0.0 {
                vec![(100.0, size)]
            } else {
                vec![]
            })
        };
        for (step, books) in [
            (
                1,
                vec![
                    (at_100(5.0), "- | -"),
                    (at_100(0.0), "-5 | -"),
                    (at_100(3.0), "+3 | -"),
                    (None, "- | -"),
                    (at_100(4.0), "- | -"),
                    (at_100(2.0), "-2 | -"),
                    (at_100(0.3), "-1.7 | -"),
                    (at_100(0.1), "-0.2 | -"),
                ],
            ),
            (
                4,
                vec![
                    (Some(vec![(100.25, 1.0), (100.0, 5.0)]), "- | -"),
                    (Some(vec![(100.25, 3.0), (100.0, 5.0)]), "+2 | -"),
                    (Some(vec![(100.25, 3.0), (100.0, 4.0)]), "-1 | -"),
                    (Some(vec![(100.0, 4.0)]), "-3 | -"),
                    // 0.1 + 0.2 adds to 0.30000000000000004, so the 0.2 joining the 0.1 at
                    // 100.25 leaves the row's total, and its last change, as they were.
                    (Some(vec![(100.25, 0.1), (100.0, 0.2)]), "-3.7 | -"),
                    (Some(vec![(100.25, 0.3)]), "-3.7 | -"),
                ],
            ),
        ] {
            let ctx = egui::Context::default();
            let mut ladder = Ladder {
                ticks_per_row: step,
                ..Default::default()
            };
            ladder.columns[1] = true;
            for (bids, expected) in books {
                let book = bids.as_ref().map(|bids| OrderBook {
                    ts: chrono::Utc::now(),
                    symbol: "ES".into(),
                    bids: (bids.iter())
                        .map(|&(price, size)| OrderBookLevel {
                            price,
                            size,
                            order_cnt: Some(1),
                        })
                        .collect(),
                    asks: vec![],
                });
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
                    capabilities: Capabilities::none(),
                    rules: &rules,
                    rules_ready: true,
                    offline: None,
                    ladder: book.as_ref().map(std::borrow::Cow::Borrowed),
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
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ladder.show(ui, "ES", &market, &mut 1.0, &mut TimeInForce::Day);
                });
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.pos + text.galley.size() / 2.0,
                        )),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                let price = labels
                    .iter()
                    .find(|(label, _)| label == "100.00")
                    .unwrap()
                    .1;
                let change = labels
                    .iter()
                    .find(|(_, pos)| pos.x > price.x && (pos.y - price.y).abs() < 0.5);
                assert_eq!(
                    change.map(|(label, _)| label.as_str()),
                    Some(expected),
                    "bids {bids:?} at {step} ticks a row"
                );
            }
        }
    }

    #[test]
    fn profile_keeps_bid_ask_and_unknown_volume_at_their_ticks() {
        let now = chrono::Utc::now();
        let trades = [
            Tick::new(now, 100.0, 2.0, Some(OrderSide::Sell)),
            Tick::new(now, 100.0 + 1e-12, 3.0, Some(OrderSide::Sell)),
            Tick::new(now, 100.0, 7.0, Some(OrderSide::Buy)),
            Tick::new(now, 100.0, 11.0, None),
            Tick::new(now, 100.25, 13.0, Some(OrderSide::Buy)),
            Tick::new(now, 99.5, 17.0, Some(OrderSide::Sell)),
            Tick::new(now, -0.25, 19.0, Some(OrderSide::Sell)),
        ];
        // One tick a row descends by 0.25: 100.25, 100, 99.75. At 100 the bid has 2 + 3, the ask
        // 7 and unknown 11, so the profile is 23; 99.5 and -0.25 are outside the view. Four ticks
        // a row: 100.00 to 100.75 adds the buy of 13 at 100.25, 99.00 to 99.75 holds the sell at
        // 99.5, and -0.25 lies in -1.00 to -0.25, the row below 0.00 to 0.75.
        let refs: Vec<_> = trades.iter().collect();
        for (step, top, expected) in [
            (
                1,
                401,
                vec![[0.0, 13.0, 0.0], [5.0, 7.0, 11.0], [0.0, 0.0, 0.0]],
            ),
            (4, 100, vec![[5.0, 20.0, 11.0], [17.0, 0.0, 0.0]]),
            (4, 0, vec![[0.0, 0.0, 0.0], [19.0, 0.0, 0.0]]),
        ] {
            assert_eq!(
                traded(&refs, TickGrid::new(0.25, &[]), step, top, expected.len()),
                expected,
                "{step} ticks a row from {top}"
            );
        }
    }

    /// A price step groups rows from a multiple of the step upwards, below zero too. A row sums
    /// the sizes and order counts of its ticks, takes the tier of its largest order and one tag
    /// for its working orders, prices a click at its highest price for a buy and its lowest for a
    /// sell, and a drag moves an order by whole rows.
    #[test]
    fn price_steps_group_rows_and_price_their_orders() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, OrderStatus, TradingRules};

        let level = |price, size, order_cnt| OrderBookLevel {
            price,
            size,
            order_cnt,
        };
        let frame = |ctx: &egui::Context, ladder: &mut Ladder, market: &Market<'_>, events| {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 700.0))),
                    events,
                    ..Default::default()
                },
                |ui| action = ladder.show(ui, "ES", market, &mut 1.0, &mut TimeInForce::Day),
            );
            let (mut labels, mut strokes) = (Vec::new(), Vec::new());
            for shape in &output.shapes {
                match &shape.shape {
                    egui::Shape::Text(text) => labels.push((
                        text.galley.text().to_owned(),
                        text.galley.rect.translate(text.pos.to_vec2()),
                    )),
                    egui::Shape::Rect(rect) => strokes.push(rect.stroke.color),
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            (action, labels, strokes)
        };
        let find = |labels: &[(String, Rect)], text: &str| {
            labels
                .iter()
                .find(|(label, _)| label == text)
                .expect(text)
                .1
        };
        // `text` in the row labelled `price`: left of the price for a bid, right of it otherwise.
        let in_row = |labels: &[(String, Rect)], price: &str, text: &str, bid: bool| {
            let row = find(labels, price);
            labels.iter().any(|(label, rect)| {
                label == text
                    && (rect.center().y - row.center().y).abs() < 0.5
                    && if bid {
                        rect.right() < row.left()
                    } else {
                        rect.left() > row.right()
                    }
            })
        };
        let rules = TradingRules::new("ES");
        let buy_limit = |id, at| {
            let request = OrderRequest::new("ES", OrderSide::Buy, 1.0, OrderType::Limit(at));
            Order::new(OrderId::new(id), request, OrderStatus::Working)
        };
        let working = [buy_limit("far", 99.5), buy_limit("near", 99.75)];
        let book = OrderBook {
            ts: Utc::now(),
            symbol: "ES".into(),
            bids: vec![level(100.0, 5.0, Some(1)), level(99.75, 3.0, Some(1))],
            asks: vec![level(100.25, 4.0, Some(1))],
        };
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
                modify: true,
                ..Capabilities::none()
            },
            rules: &rules,
            rules_ready: true,
            offline: None,
            ladder: Some(std::borrow::Cow::Borrowed(&book)),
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
        let ctx = egui::Context::default();
        let mut ladder = Ladder {
            ticks_per_row: 4,
            ..Default::default()
        };
        // The issue's book: at four ticks a row, 100.00 to 100.75 holds the bid of 5 and the ask
        // of 4, and 99.00 to 99.75 the bid of 3 and both working orders, under one tag.
        let (_, labels, _) = frame(&ctx, &mut ladder, &market, vec![]);
        assert!(in_row(&labels, "100.00", "5", true), "{labels:?}");
        assert!(in_row(&labels, "100.00", "4", false), "{labels:?}");
        assert!(in_row(&labels, "99.00", "3", true), "{labels:?}");
        let tags: Vec<_> = (labels.iter())
            .filter(|(text, _)| text.starts_with("LIMIT"))
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(tags, ["LIMIT +1"]);
        let cell = |column, row| {
            pos2(
                find(&labels, column).center().x,
                find(&labels, row).center().y,
            )
        };
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        // Grouped limits and stops use the same edge of the row for each side.
        for (column, row, stop, side, order_type) in [
            (
                "Bid size",
                "99.00",
                false,
                OrderSide::Buy,
                OrderType::Limit(99.75),
            ),
            (
                "Ask size",
                "101.00",
                false,
                OrderSide::Sell,
                OrderType::Limit(101.0),
            ),
            (
                "Bid size",
                "100.00",
                false,
                OrderSide::Buy,
                OrderType::Limit(100.75),
            ),
            (
                "Bid size",
                "100.00",
                true,
                OrderSide::Buy,
                OrderType::Stop(100.75),
            ),
        ] {
            let pos = cell(column, row);
            let modifiers = if stop {
                egui::Modifiers::COMMAND
            } else {
                egui::Modifiers::NONE
            };
            frame(
                &ctx,
                &mut ladder,
                &market,
                vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::PointerMoved(pos),
                ],
            );
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            };
            frame(&ctx, &mut ladder, &market, vec![button(true)]);
            let (action, _, _) = frame(&ctx, &mut ladder, &market, vec![button(false)]);
            let expected = Action::Place(OrderRequest::new("ES", side, 1.0, order_type));
            assert_eq!(action, Some(expected), "{column} at {row}");
        }
        // The tag's first order, mid row at 99.50, dragged one row down keeps its place in the
        // row instead of taking an edge of 98.00 to 98.75.
        let start = find(&labels, "LIMIT +1").center();
        let end = pos2(start.x, find(&labels, "98.00").center().y);
        frame(
            &ctx,
            &mut ladder,
            &market,
            vec![egui::Event::PointerMoved(start)],
        );
        frame(&ctx, &mut ladder, &market, vec![click(start, true)]);
        frame(
            &ctx,
            &mut ladder,
            &market,
            vec![egui::Event::PointerMoved(end)],
        );
        let (action, _, _) = frame(&ctx, &mut ladder, &market, vec![click(end, false)]);
        let mut moved = working[0].request.clone();
        moved.order_type = OrderType::Limit(98.5);
        let modify = TradingLineAction::Modify(working[0].clone(), moved);
        assert_eq!(action, Some(Action::Confirm(Box::new(modify))));

        // Below zero, -0.25 and -0.75 lie in -1.00 to -0.25, the row below 0.00 to 0.75. That row
        // has no order count, since the feed left one out, and the tier of its largest order.
        let (large, notable) = (Color32::from_rgb(4, 5, 6), Color32::from_rgb(1, 2, 3));
        let book = OrderBook {
            ts: Utc::now(),
            symbol: "ES".into(),
            bids: vec![level(-0.25, 2.0, Some(1)), level(-0.75, 1.0, None)],
            asks: vec![level(0.0, 6.0, Some(2))],
        };
        let market = Market {
            last: Some(-0.25),
            bid: Some(-0.25),
            ask: Some(0.0),
            ladder: Some(std::borrow::Cow::Borrowed(&book)),
            highlights: vec![(true, -0.25, 80.0, large), (true, -0.75, 30.0, notable)],
            orders: &[],
            ..market
        };
        let mut ladder = Ladder {
            ticks_per_row: 4,
            columns: [true, false, false],
            ..Default::default()
        };
        let (_, labels, strokes) = frame(&egui::Context::default(), &mut ladder, &market, vec![]);
        assert!(in_row(&labels, "-1.00", "3", true), "{labels:?}");
        assert!(in_row(&labels, "0.00", "6", false), "{labels:?}");
        assert!(in_row(&labels, "-1.00", "n/a | -", false), "{labels:?}");
        assert!(in_row(&labels, "0.00", "- | 2", false), "{labels:?}");
        let tiers: Vec<_> = (strokes.into_iter())
            .filter(|color| [large, notable].contains(color))
            .collect();
        assert_eq!(tiers, [large]);

        // Rows follow the price ranges: 0.02 below 25 and 0.05 from it, one tick apart.
        let book = OrderBook {
            ts: Utc::now(),
            symbol: "ES".into(),
            bids: vec![level(24.98, 5.0, Some(1))],
            asks: vec![level(25.0, 4.0, Some(1))],
        };
        let tick_tiers = [(10.0, 0.02), (25.0, 0.05)];
        let market = Market {
            last: Some(25.0),
            bid: Some(24.98),
            ask: Some(25.0),
            tick: 0.01,
            tick_tiers: &tick_tiers,
            ladder: Some(std::borrow::Cow::Borrowed(&book)),
            highlights: Vec::new(),
            ..market
        };
        let mut ladder = Ladder {
            ticks_per_row: 1,
            ..Default::default()
        };
        let (_, labels, _) = frame(&egui::Context::default(), &mut ladder, &market, vec![]);
        let column = find(&labels, "25.00").center().x;
        let mut prices: Vec<_> = (labels.iter())
            .filter(|(text, rect)| {
                (rect.center().x - column).abs() < 0.5 && text.parse::<f64>().is_ok()
            })
            .collect();
        prices.sort_by(|a, b| a.1.center().y.total_cmp(&b.1.center().y));
        let prices: Vec<_> = prices.iter().map(|(text, _)| text.as_str()).collect();
        let from = prices
            .iter()
            .position(|&text| text == "25.10")
            .expect("25.10");
        assert_eq!(
            prices[from..from + 5],
            ["25.10", "25.05", "25.00", "24.98", "24.96"],
            "{prices:?}"
        );
        assert!(!prices.contains(&"24.99") && !prices.contains(&"25.01"));
        // The read-only ladder counts the spread in ticks of the bid's range.
        let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            ladder.draw(ui, "ES", &market, None);
        });
        let spread = output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == "Spread: 0.02 (1 tick)")
        });
        output.drop_without_applying_deltas();
        assert!(spread);
    }

    /// A stop-limit order's limit has a dimmer tag of its own unless it falls in the stop's row,
    /// each tag's drag asks to move only its own price, and the cross on either tag cancels the
    /// order while a drag from it still moves the order.
    #[test]
    fn stop_limit_tags_move_their_own_price_and_crosses_cancel() {
        use crate::model::{Capabilities, OrderBook, OrderBookLevel, OrderStatus, TradingRules};

        let rules = TradingRules::new("ES");
        let mut request = OrderRequest::new(
            "ES",
            OrderSide::Buy,
            1.0,
            OrderType::StopLimit {
                stop: 100.75,
                limit: 101.0,
            },
        );
        request.take_profit = Some(102.0);
        request.stop_loss = Some(100.0);
        let working = [Order::new(OrderId::new("S"), request, OrderStatus::Working)];
        let level = |price, size| OrderBookLevel {
            price,
            size,
            order_cnt: Some(1),
        };
        let book = OrderBook {
            ts: Utc::now(),
            symbol: "ES".into(),
            bids: vec![level(100.0, 5.0)],
            asks: vec![level(100.25, 4.0)],
        };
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
                stop_limit: true,
                modify: true,
                ..Capabilities::none()
            },
            rules: &rules,
            rules_ready: true,
            offline: None,
            ladder: Some(std::borrow::Cow::Borrowed(&book)),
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
        // The action, the text labels and the outlines with their stroke colours.
        let frame = |ctx: &egui::Context, ladder: &mut Ladder, events| {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 700.0))),
                    events,
                    ..Default::default()
                },
                |ui| action = ladder.show(ui, "ES", &market, &mut 1.0, &mut TimeInForce::Day),
            );
            let (mut labels, mut outlines) = (Vec::new(), Vec::new());
            for shape in &output.shapes {
                match &shape.shape {
                    egui::Shape::Text(text) => labels.push((
                        text.galley.text().to_owned(),
                        text.galley.rect.translate(text.pos.to_vec2()),
                    )),
                    egui::Shape::Rect(rect) if !rect.stroke.is_empty() => {
                        outlines.push((rect.rect, rect.stroke.color));
                    }
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            (action, labels, outlines)
        };
        let find = |labels: &[(String, Rect)], text: &str| {
            labels
                .iter()
                .find(|(label, _)| label == text)
                .expect(text)
                .1
        };
        // A buy tag showing `text` in the row labelled `price`, left of the price.
        let in_row = |labels: &[(String, Rect)], price: &str, text: &str| {
            let row = find(labels, price);
            labels.iter().any(|(label, rect)| {
                label == text
                    && (rect.center().y - row.center().y).abs() < 0.5
                    && rect.right() < row.left()
            })
        };
        // The innermost outline around the text of the tag showing `text`.
        let outline = |labels: &[(String, Rect)], outlines: &[(Rect, Color32)], text: &str| {
            let centre = find(labels, text).center();
            outlines
                .iter()
                .filter(|(rect, _)| rect.contains(centre))
                .min_by(|a, b| a.0.area().total_cmp(&b.0.area()))
                .copied()
                .expect(text)
        };
        let modify = |stop, limit, take_profit, stop_loss| {
            let mut changed = working[0].request.clone();
            changed.order_type = OrderType::StopLimit { stop, limit };
            changed.take_profit = Some(take_profit);
            changed.stop_loss = Some(stop_loss);
            let modify = TradingLineAction::Modify(working[0].clone(), changed);
            Action::Confirm(Box::new(modify))
        };
        let cancel = || Action::Confirm(Box::new(TradingLineAction::Cancel(working[0].clone())));
        let (primary, secondary) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            let themed = || {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                ctx
            };
            let mut ladder = Ladder::default();
            let (_, labels, outlines) = frame(&themed(), &mut ladder, vec![]);
            assert!(in_row(&labels, "100.75", "STP LMT"), "{labels:?}");
            assert!(in_row(&labels, "101.00", "LMT"), "{labels:?}");
            let alpha = |text| outline(&labels, &outlines, text).1.a();
            assert!(alpha("LMT") < alpha("STP LMT"));
            // At eight ticks a row, 100.00 to 101.75 holds both prices under one tag.
            let mut ladder = Ladder {
                ticks_per_row: 8,
                ..Default::default()
            };
            let (_, labels, _) = frame(&themed(), &mut ladder, vec![]);
            assert!(in_row(&labels, "100.00", "STP LMT"), "{labels:?}");
            assert!(labels.iter().all(|(label, _)| label != "LMT"), "{labels:?}");

            // A stop dragged one row down takes its exits along, a limit dragged two rows up
            // moves alone, and a shared tag moves both prices by one 2.00 row. Gestures without
            // an end row are clicks.
            for (ticks_per_row, start, on_cross, button, end, expected) in [
                (
                    1,
                    "STP LMT",
                    false,
                    primary,
                    Some("100.50"),
                    modify(100.5, 101.0, 101.75, 99.75),
                ),
                (
                    1,
                    "LMT",
                    false,
                    primary,
                    Some("101.50"),
                    modify(100.75, 101.5, 102.0, 100.0),
                ),
                (
                    8,
                    "STP LMT",
                    false,
                    primary,
                    Some("98.00"),
                    modify(98.75, 99.0, 100.0, 98.0),
                ),
                (1, "STP LMT", true, primary, None, cancel()),
                (1, "LMT", true, secondary, None, cancel()),
                (
                    1,
                    "STP LMT",
                    true,
                    primary,
                    Some("100.50"),
                    modify(100.5, 101.0, 101.75, 99.75),
                ),
            ] {
                let ctx = themed();
                let mut ladder = Ladder {
                    ticks_per_row,
                    ..Default::default()
                };
                let (_, labels, outlines) = frame(&ctx, &mut ladder, vec![]);
                let (cell, _) = outline(&labels, &outlines, start);
                let from = if on_cross {
                    pos2(cell.right() - CROSS / 2.0, cell.center().y)
                } else {
                    find(&labels, start).center()
                };
                let to = end.map_or(from, |row| pos2(from.x, find(&labels, row).center().y));
                let press = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Default::default(),
                };
                frame(&ctx, &mut ladder, vec![egui::Event::PointerMoved(from)]);
                frame(&ctx, &mut ladder, vec![press(from, true)]);
                frame(&ctx, &mut ladder, vec![egui::Event::PointerMoved(to)]);
                let (action, _, _) = frame(&ctx, &mut ladder, vec![press(to, false)]);
                assert_eq!(
                    action,
                    Some(expected),
                    "{start} at {ticks_per_row} tick(s) a row, from the cross: {on_cross}"
                );
            }
        }
    }

    /// A new ladder keeps its rows while the market moves; Center keeps the lock and neither steals
    /// another area's shortcut nor typed text.
    #[test]
    fn ticket_ladder_centres_on_the_market_and_keeps_its_lock() {
        use crate::model::{Capabilities, TradingRules};
        let rules = TradingRules::new("ES");
        let market = |at: f64| Market {
            symbol: "ES",
            formatter: None,
            pip_value: None,
            last: Some(at),
            bid: Some(at - 0.25),
            ask: Some(at + 0.25),
            tick: 0.25,
            tick_tiers: &[],
            decimals: 2,
            currency: "USD",
            balance: None,
            available_funds: None,
            capabilities: Capabilities::none(),
            rules: &rules,
            rules_ready: true,
            offline: None,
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
        for (over_ladder, focus_text, expected) in
            [(true, false, 800), (false, false, 398), (true, true, 398)]
        {
            let ctx = egui::Context::default();
            let mut ladder = Ladder::default();
            let frame = |ladder: &mut Ladder, market: &Market<'_>, focus_text, events| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(600.0, 700.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(Rect::from_min_size(pos2(8.0, 8.0), vec2(180.0, 680.0))),
                            |ui| {
                                let response = ui.text_edit_singleline(&mut String::new());
                                if focus_text {
                                    response.request_focus();
                                }
                            },
                        );
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(Rect::from_min_size(
                                pos2(208.0, 8.0),
                                vec2(384.0, 680.0),
                            )),
                            |ui| {
                                ladder.draw(
                                    ui,
                                    "ES",
                                    market,
                                    Some((&mut 1.0, &mut TimeInForce::Day)),
                                );
                            },
                        );
                    },
                )
                .drop_without_applying_deltas();
            };
            frame(&mut ladder, &market(100.0), false, vec![]);
            frame(
                &mut ladder,
                &market(100.0),
                false,
                vec![
                    egui::Event::PointerMoved(pos2(400.0, 300.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -40.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            for _ in 0..60 {
                frame(&mut ladder, &market(100.0), false, vec![]);
            }
            assert_eq!(ladder.centre, Some(398));
            frame(&mut ladder, &market(200.0), false, vec![]);
            assert_eq!(
                ladder.centre,
                Some(398),
                "a new ladder keeps its rows as the market moves"
            );
            let pointer = if over_ladder {
                pos2(400.0, 300.0)
            } else {
                pos2(50.0, 300.0)
            };
            frame(
                &mut ladder,
                &market(200.0),
                focus_text,
                vec![egui::Event::PointerMoved(pointer)],
            );
            frame(
                &mut ladder,
                &market(200.0),
                false,
                vec![egui::Event::Key {
                    key: egui::Key::C,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT | egui::Modifiers::ALT,
                }],
            );
            assert_eq!(
                ladder.centre,
                Some(expected),
                "pointer on ladder {over_ladder}, text focused {focus_text}"
            );
            assert!(ladder.locked);
        }
    }
    /// Both position displays write the same money, pip, tick or percentage result, including
    /// below zero, and write pips as ticks without a pip size.
    #[test]
    fn ladder_position_profit_follows_the_position_line_unit() {
        use crate::chart::PnlUnit::{self, Money, Percent, Pips, Ticks};
        use crate::chart::{TradingLineOptions, render_trading_lines};
        use crate::model::{Capabilities, Position, TradingRules};
        let (es, fx, pips) = (0.25, 0.00001, Some(0.0001));
        for (quantity, average, last, tick, pip, unit, broker_pnl, expected) in [
            (2.0, 99.0, Some(100.0), es, None, Money, None, "+2.00 USD"),
            (2.0, 99.0, Some(100.0), es, None, Ticks, None, "+4 ticks"),
            (2.0, 99.0, Some(100.0), es, None, Percent, None, "+1.01%"),
            (-2.0, 99.0, Some(100.0), es, None, Money, None, "-2.00 USD"),
            (-2.0, 99.0, Some(100.0), es, None, Ticks, None, "-4 ticks"),
            (-2.0, 99.0, Some(100.0), es, None, Percent, None, "-1.01%"),
            (1.0, -10.0, Some(-9.0), es, None, Money, None, "+1.00 USD"),
            (1.0, -10.0, Some(-9.0), es, None, Ticks, None, "+4 ticks"),
            (1.0, -10.0, Some(-9.0), es, None, Percent, None, "+10.00%"),
            (1.0, 0.0, Some(0.25), es, None, Percent, None, "-"),
            (
                2.0,
                99.0,
                Some(100.0),
                es,
                None,
                Money,
                Some(12.5),
                "+12.50 USD",
            ),
            (2.0, 99.0, None, es, None, Ticks, Some(12.5), "+25 ticks"),
            (1.0, 1.1, Some(1.101), fx, pips, Pips, None, "+10 pips"),
            (-1.0, 1.1, Some(1.101), fx, pips, Pips, None, "-10 pips"),
            (1.0, 1.1, Some(1.10105), fx, pips, Pips, None, "+10.5 pips"),
            (2.0, 99.0, Some(100.0), es, None, Pips, None, "+4 ticks"),
        ] {
            let mut position = Position::new("ES", quantity, average);
            position.unrealized_pnl = broker_pnl;
            let positions = [position];
            let rules = TradingRules::new("ES");
            let market = Market {
                symbol: "ES",
                formatter: None,
                pip_value: pip.map(|pip| pip * rules.point_value),
                last,
                bid: None,
                ask: None,
                tick,
                tick_tiers: &[],
                decimals: 2,
                currency: "USD",
                balance: None,
                available_funds: None,
                capabilities: Capabilities::none(),
                rules: &rules,
                rules_ready: true,
                offline: None,
                ladder: None,
                ladder_unavailable: None,
                highlights: Vec::new(),
                orders: &[],
                positions: &positions,
                trades: &[],
                session_open: None,
                last_fill: None,
                pnl_unit: unit,
                logo: None,

                account: "",
                timezone: crate::scales::TimezoneMode::Utc,
            };
            let labels = |output: egui::FullOutput| {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                labels
            };
            let ctx = egui::Context::default();
            let input = || egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 700.0))),
                ..Default::default()
            };
            let mut chart = crate::widget::test_frames::chart(&[average - 2.0], &[average + 2.0]);
            ctx.run_ui(input(), |ui| {
                chart.show(ui);
            })
            .drop_without_applying_deltas();
            let mut options = TradingLineOptions::new("USD", tick);
            options.pip_size = pip;
            options.pnl = Some(unit);
            options.last_price = last;
            let line = labels(ctx.run_ui(input(), |ui| {
                chart.show(ui);
                render_trading_lines(
                    ui,
                    &chart.get_chart_mapping(),
                    [],
                    [&positions[0]],
                    &options,
                );
            }));
            assert!(
                line.iter().any(|text| text == expected),
                "line {quantity} @ {average} {unit:?}: {line:?}"
            );
            let ctx = egui::Context::default();
            let draw_ladder = |market: &Market<'_>| {
                labels(ctx.run_ui(input(), |ui| {
                    Ladder {
                        centre: Some((average / tick).round() as i64),
                        ..Default::default()
                    }
                    .draw(
                        ui,
                        "ES",
                        market,
                        Some((&mut 1.0, &mut TimeInForce::Day)),
                    );
                }))
            };
            let ladder = draw_ladder(&market);
            assert!(
                ladder.iter().any(|text| text == expected),
                "ladder {quantity} @ {average} {unit:?}: {ladder:?}"
            );
            let mut unpriced = Position::without_average_price("ES", quantity);
            unpriced.unrealized_pnl = broker_pnl;
            let ladder = draw_ladder(&Market {
                positions: std::slice::from_ref(&unpriced),
                ..market
            });
            assert!(ladder.contains(&quantity.to_string()));
            assert!(!ladder.iter().any(|s| s.contains(" @ ") || s == "Flat"));
            let pnl = ladder.iter().find(|s| {
                s.ends_with(" USD")
                    || s.ends_with(" ticks")
                    || s.ends_with(" pips")
                    || s.ends_with('%')
            });
            assert_eq!(
                pnl.map(String::as_str),
                (unit == PnlUnit::Money && broker_pnl.is_some()).then_some(expected)
            );
        }
    }
}
