//! Long/short position tool rendering

use crate::drawings::domain::Drawing;
use crate::drawings::rendering::utils::draw_dashed_line;
use crate::drawings::rendering::{ChartView, bars_between};
use crate::localization as l10n;
use crate::model::{Bar, percent_change};
use crate::scales::group_thousands;
use crate::styles::{stroke, typography};
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use egui::{Color32, Pos2, Rect, Stroke};
use std::fmt::Write;

impl Drawing {
    /// Renders a long or short position: entry, target and stop zones, and the
    /// result of replaying the bars after the entry bar up to the right edge.
    pub(crate) fn render_pos_tool(
        &self,
        painter: &egui::Painter,
        view: &ChartView,
        is_long: bool,
        selected: bool,
    ) {
        let (&[entry, target, ..], &[entry_at, target_at, ..]) =
            (self.points.as_slice(), self.chart_points.as_slice())
        else {
            if let Some(&point) = self.points.first() {
                painter.circle_filled(point, DESIGN_TOKENS.rounding.md, self.color32());
            }
            return;
        };

        let ctx = painter.ctx();
        let theme = ctx.active_theme();
        let style = self.position_style;
        let rgba = |[r, g, b, a]: [u8; 4]| Color32::from_rgba_unmultiplied(r, g, b, a);
        // Zones take the colours' opacity; labels and the covered part take them opaque.
        let [target_zone, stop_zone] = self.position_colors();
        let [profit_color, loss_color] =
            [target_zone, stop_zone].map(|[r, g, b, _]| Color32::from_rgb(r, g, b));
        // Opaque, deeper label fills keep white text legible on a light chart too; a chosen
        // plate colour is drawn as chosen.
        let label_color = |color: Color32| {
            style.label_background.then(|| {
                style.label_color.map_or_else(
                    || color.lerp_to_gamma(Color32::BLACK, if theme.dark { 0.08 } else { 0.18 }),
                    rgba,
                )
            })
        };
        // Unset text is white on a plate and takes the plate's colour without one.
        let text_color = |color: Color32| {
            style.text_color.map_or(
                if style.label_background {
                    Color32::WHITE
                } else {
                    color
                },
                rgba,
            )
        };
        let muted = theme.chart.axis_text_secondary;
        let entry_color = style
            .line_color
            .map_or_else(|| muted.gamma_multiply(0.65), rgba);
        let covered_alpha = if theme.dark { 0.14 } else { 0.10 };
        let line_width = style.line_width;
        let font_size = style.font_size;

        let (entry_price, target_price) = (entry_at.price, target_at.price);
        // The stop anchor is added when the tool is placed; until then (while
        // it is dragged out) the stop mirrors the target around the entry.
        let stop_price = self
            .chart_points
            .get(2)
            .map_or(2.0 * entry_price - target_price, |stop| stop.price);
        let stop_y = (view.price_to_y)(stop_price);

        // Returns are signed in the position's direction, so a level on the
        // losing side of the entry reads as negative.
        let side = if is_long { 1.0 } else { -1.0 };
        let pct = |price: f64| side * percent_change(entry_price, price);

        // The tool spans from the entry bar to the right edge.
        let entry_bar = entry_at.bar_idx.round();
        let span = (target_at.bar_idx - entry_at.bar_idx).abs().round();
        let (first_after, after_entry) = if span >= 1.0 {
            bars_between(view.bars, entry_bar + 1.0, entry_bar + span).unwrap_or((0, &[]))
        } else {
            (0, &[][..])
        };
        let mut exit = position_exit(after_entry, entry_price, target_price, stop_price, is_long);
        // Until a bar follows the entry, the entry bar's latest close marks the open position.
        if let Some((price, false, None)) = &mut exit
            && entry_bar >= 0.0
            && entry_bar as usize + 1 == view.bars.len()
            && let Some(bar) = view.bars.get(entry_bar as usize)
            && !bar.is_whitespace()
            && bar.close.is_finite()
        {
            *price = bar.close;
        }
        let right = Self::position_right(entry, target);

        for (level_y, color) in [(target.y, target_zone), (stop_y, stop_zone)] {
            if style.fill {
                self.draw_zone(painter, entry, level_y, right, rgba(color));
            }
            if style.border {
                painter.rect_stroke(
                    Rect::from_two_pos(entry, Pos2::new(right, level_y)),
                    0.0,
                    Stroke::new(line_width, rgba(style.border_color)),
                    egui::StrokeKind::Inside,
                );
            }
        }

        // The trade's path from the entry to its exit, over the part of the zone it covered.
        if let Some((exit_price, _, exit_bar)) = exit {
            let exit_x = exit_bar.map_or(entry.x, |bar| {
                (view.bar_to_x)((first_after + bar) as f32).clamp(entry.x, right)
            });
            let exit_at = Pos2::new(exit_x, (view.price_to_y)(exit_price));
            let won = side * (exit_price - entry_price) >= 0.0;
            if style.fill {
                self.draw_zone(
                    painter,
                    entry,
                    exit_at.y,
                    exit_x,
                    (if won { profit_color } else { loss_color }).gamma_multiply(covered_alpha),
                );
            }
            draw_dashed_line(
                painter,
                entry,
                exit_at,
                Stroke::new(line_width, entry_color.gamma_multiply(0.7)),
                4.0,
                5.0,
            );
        }

        painter.hline(
            entry.x..=right,
            entry.y,
            Stroke::new(line_width, entry_color),
        );

        if !selected && !self.position_readout.persistent {
            return;
        }
        let currency = view
            .instrument
            .and_then(|instrument| instrument.currency.as_deref());
        let sizing = self
            .position_readout
            .account_sizing(self.position_sizing, currency);
        let qty = self.position_readout.quantity(
            self.position_size.unwrap_or_default(),
            entry_price,
            stop_price,
            self.position_sizing,
            currency,
        );
        let qty_text = qty.map_or_else(
            || l10n::text(ctx, "n/a"),
            |qty| {
                if let Some(places) = self.position_readout.quantity_decimals {
                    return format!("{qty:.places$}", places = usize::from(places));
                }
                if self.position_sizing.quantity_step > 0.0 {
                    let step = self.position_sizing.quantity_step.to_string();
                    let decimals = step
                        .split_once('.')
                        .map_or(0, |(_, fraction)| fraction.len());
                    return if decimals <= 19 && qty < 1e15 {
                        format!("{qty:.decimals$}")
                    } else {
                        format!("{qty:e}")
                    };
                }
                // Four decimals, or four significant digits below 0.1, where that
                // rounding is exact; an exponent beyond it.
                let scale = 10f64.powi(3 - qty.log10().floor() as i32).max(1e4);
                if scale <= 1e22 && qty < 1e15 {
                    ((qty * scale).round() / scale).to_string()
                } else {
                    format!("{qty:e}")
                }
            },
        );
        // Money for a price move, using the same rounded quantity and account economics.
        let money = |points: f64| {
            qty.zip(sizing)
                .map(|(qty, sizing)| points * qty * sizing.point_value * sizing.lot_size)
                .filter(|amount| amount.is_finite())
        };
        let currency = self.position_readout.account_currency.as_deref();
        let (summary, summary_fill, summary_text) = match exit {
            Some((exit_price, closed, _)) => {
                // Adding zero turns a short's -0.0 into 0.0, so an unchanged price prints unsigned.
                let change = side * (exit_price - entry_price) + 0.0;
                let change_text = view.price_formatter.map_or_else(
                    || group_thousands(format!("{change:.2}"), view.thousands_sep),
                    |formatter| formatter.format(change),
                );
                let risk_reward = (target_price - entry_price) / (entry_price - stop_price);
                let summary = if self.position_readout.condensed {
                    let ratio = egui::emath::format_with_decimals_in_range(risk_reward, 0..=8);
                    format!("{change_text} ~ {qty_text}\n{ratio}")
                } else {
                    let key = if closed {
                        "Closed P&L: {change}, Qty: {quantity}\nRisk/Reward: {ratio}"
                    } else {
                        "Open P&L: {change}, Qty: {quantity}\nRisk/Reward: {ratio}"
                    };
                    l10n::format_text(
                        ctx,
                        key,
                        &[
                            ("change", change_text.as_str()),
                            ("quantity", qty_text.as_str()),
                            ("ratio", format!("{risk_reward:.2}").as_str()),
                        ],
                    )
                };
                let fill = if change >= 0.0 {
                    profit_color
                } else {
                    loss_color
                };
                (summary, label_color(fill), text_color(fill))
            }
            None => (
                l10n::format_text(
                    ctx,
                    if self.position_readout.condensed {
                        "n/a ~ {quantity}\nn/a"
                    } else {
                        "P&L: n/a, Qty: {quantity}\nRisk/Reward: n/a"
                    },
                    &[("quantity", qty_text.as_str())],
                ),
                style
                    .label_background
                    .then(|| style.label_color.map_or(theme.chart.bg_axis, rgba)),
                style.text_color.map_or(muted, rgba),
            ),
        };
        let level_text = |price: f64, target: bool| {
            let change = (price - entry_price).abs();
            let points = view.price_formatter.map_or_else(
                || group_thousands(format!("{change:.2}"), view.thousands_sep),
                |formatter| formatter.format(change),
            );
            let figures = format!("{points} ({:.3}%)", pct(price).abs());
            let ticks = view
                .instrument
                .and_then(|instrument| instrument.tick_size)
                .filter(|tick| tick.is_finite() && *tick > 0.0)
                .map(|tick| egui::emath::format_with_decimals_in_range(change / tick, 0..=8));
            let pnl = money(side * (price - entry_price));
            let balance = match self.position_size {
                Some(crate::drawings::PositionSize::RiskPercent { account_size, .. }) => Some(
                    pnl.map(|change| account_size + change)
                        .filter(|balance| balance.is_finite()),
                ),
                _ => None,
            };
            // The balance and the profit or loss beside it share their decimals, so the
            // two add up to the account size as printed.
            let decimals = pnl
                .into_iter()
                .chain(balance.flatten())
                .map(money_decimals)
                .max()
                .unwrap_or(2);
            let amount_text = |amount: Option<f64>| {
                amount.map_or_else(
                    || l10n::text(ctx, "n/a"),
                    |amount| money_text(amount, decimals),
                )
            };
            let balance = balance.map(amount_text);
            let pnl = match (pnl, currency) {
                (Some(pnl), Some(currency)) => {
                    format!("{} {currency}", money_text(pnl, decimals))
                }
                _ => amount_text(pnl),
            };
            if self.position_readout.condensed {
                let mut level = figures;
                for value in ticks
                    .iter()
                    .chain(balance.iter())
                    .chain(std::iter::once(&pnl))
                {
                    let _ = write!(level, " {value}");
                }
                level
            } else {
                let key = match (target, ticks.is_some(), balance.is_some()) {
                    (true, true, true) => {
                        "Target: {level}, Ticks: {ticks}, Balance: {balance}, P&L: {pnl}"
                    }
                    (true, true, false) => "Target: {level}, Ticks: {ticks}, P&L: {pnl}",
                    (true, false, true) => "Target: {level}, Balance: {balance}, P&L: {pnl}",
                    (true, false, false) => "Target: {level}, P&L: {pnl}",
                    (false, true, true) => {
                        "Stop: {level}, Ticks: {ticks}, Balance: {balance}, P&L: {pnl}"
                    }
                    (false, true, false) => "Stop: {level}, Ticks: {ticks}, P&L: {pnl}",
                    (false, false, true) => "Stop: {level}, Balance: {balance}, P&L: {pnl}",
                    (false, false, false) => "Stop: {level}, P&L: {pnl}",
                };
                l10n::format_text(
                    ctx,
                    key,
                    &[
                        ("level", figures.as_str()),
                        ("ticks", ticks.as_deref().unwrap_or_default()),
                        ("balance", balance.as_deref().unwrap_or_default()),
                        ("pnl", pnl.as_str()),
                    ],
                )
            }
        };
        let target_label = level_text(target_price, true);
        let stop_label = level_text(stop_price, false);

        // Labels sit on the box's centre line: the stats beside the entry on the stop
        // side, the target and stop levels outside their zones, beyond the stats.
        let center_x = (entry.x + right) / 2.0;
        let stop_below = stop_y > entry.y;
        let stats = draw_pill(
            painter,
            summary,
            summary_fill,
            summary_text,
            font_size,
            Pos2::new(center_x, entry.y),
            stop_below,
        );
        if selected && let Some(stats) = stats {
            painter.rect_stroke(
                stats,
                3.0,
                Stroke::new(stroke::HAIRLINE, Color32::WHITE.gamma_multiply(0.8)),
                egui::StrokeKind::Inside,
            );
        }
        let stop_edge = match stats {
            Some(stats) if stop_below => stop_y.max(stats.bottom()),
            Some(stats) => stop_y.min(stats.top()),
            None => stop_y,
        };
        draw_pill(
            painter,
            target_label,
            label_color(profit_color),
            text_color(profit_color),
            font_size,
            Pos2::new(center_x, target.y),
            target.y > entry.y,
        );
        draw_pill(
            painter,
            stop_label,
            label_color(loss_color),
            text_color(loss_color),
            font_size,
            Pos2::new(center_x, stop_edge),
            stop_below,
        );
    }

    /// Target and stop colours as unmultiplied RGBA whose alpha is the zone opacity, preserving
    /// the presentation of saved drawings without overrides.
    pub(crate) fn position_colors(&self) -> [[u8; 4]; 2] {
        [
            (
                self.position_target_color,
                DESIGN_TOKENS.semantic.extended.bullish,
            ),
            (
                self.position_stop_color,
                DESIGN_TOKENS.semantic.extended.bearish,
            ),
        ]
        .map(|(saved, default)| {
            saved.unwrap_or_else(|| {
                let [r, g, b, _] = default
                    .lerp_to_gamma(Color32::from_gray(128), 0.35)
                    .to_srgba_unmultiplied();
                // 20% opacity.
                [r, g, b, 51]
            })
        })
    }

    /// Entry, target and stop for the price axis, including the mirrored stop of older drawings.
    pub(crate) fn position_price_tags(&self, entry_color: Color32) -> Vec<(f64, Color32)> {
        if !self.price_axis_label
            || !matches!(
                self.tool_type,
                crate::drawings::DrawingToolType::LongPos
                    | crate::drawings::DrawingToolType::ShortPos
            )
        {
            return Vec::new();
        }
        let [entry, target, rest @ ..] = self.chart_points.as_slice() else {
            return Vec::new();
        };
        let [profit, loss] = self
            .position_colors()
            .map(|[r, g, b, _]| Color32::from_rgb(r, g, b));
        let entry_color = self
            .position_style
            .line_color
            .map_or(entry_color, |[r, g, b, a]| {
                Color32::from_rgba_unmultiplied(r, g, b, a)
            });
        [
            (entry.price, entry_color),
            (target.price, profit),
            (
                rest.first()
                    .map_or(2.0 * entry.price - target.price, |stop| stop.price),
                loss,
            ),
        ]
        .into_iter()
        .filter(|(price, _)| price.is_finite())
        .collect()
    }

    /// Screen x of the right edge of a position's box: as far right of the entry as the target
    /// anchor is, and at least the minimum width.
    pub(crate) fn position_right(entry: Pos2, target: Pos2) -> f32 {
        entry.x
            + (target.x - entry.x)
                .abs()
                .max(DESIGN_TOKENS.sizing.position_tool.min_width)
    }

    /// Fills the band between the entry line and `level_y`, from the entry to `right`.
    fn draw_zone(
        &self,
        painter: &egui::Painter,
        entry: Pos2,
        level_y: f32,
        right: f32,
        color: Color32,
    ) {
        let zone = Rect::from_two_pos(entry, Pos2::new(right, level_y));
        // Visibility check: skip rendering if rect is outside clip region
        if !painter.clip_rect().intersects(zone) {
            return;
        }
        painter.rect_filled(zone, 0.0, color);
    }
}

/// Paints `text` at `font_size`, centred on `at.x`, in a pill filled with `fill`, if any, whose
/// near edge sits a small gap beyond `at.y`: below it when `below`, otherwise above. A pill
/// partly outside the plot is moved inside it; one wholly outside is not painted. Returns the
/// painted pill.
fn draw_pill(
    painter: &egui::Painter,
    text: String,
    fill: Option<Color32>,
    text_color: Color32,
    font_size: f32,
    at: Pos2,
    below: bool,
) -> Option<Rect> {
    let clip = painter.clip_rect();
    if !clip.is_positive() {
        return None;
    }
    let padding = egui::vec2(DESIGN_TOKENS.spacing.sm, DESIGN_TOKENS.spacing.xs);
    let gap = DESIGN_TOKENS.spacing.lg;
    let mut job = egui::text::LayoutJob::simple(
        text,
        egui::FontId::proportional(typography::font_size(font_size)),
        text_color,
        (clip.width() - 2.0 * padding.x).max(1.0),
    );
    job.halign = egui::Align::Center;
    let galley = painter.layout_job(job);
    let size = galley.size() + 2.0 * padding;
    let top = if below {
        at.y + gap
    } else {
        at.y - gap - size.y
    };
    let pill = Rect::from_min_size(Pos2::new(at.x - size.x / 2.0, top), size);
    if !clip.intersects(pill) {
        return None;
    }
    let pill = pill.translate(egui::vec2(
        (clip.right() - pill.right()).min(0.0) + (clip.left() - pill.left()).max(0.0),
        (clip.bottom() - pill.bottom()).min(0.0) + (clip.top() - pill.top()).max(0.0),
    ));
    if let Some(fill) = fill {
        painter.rect_filled(pill, 3.0, fill);
    }
    painter.galley(
        Pos2::new(pill.center().x, pill.top() + padding.y),
        galley,
        text_color,
    );
    Some(pill)
}

/// Price the position exits at, whether it has closed, and the index in `bars` of the bar it
/// exits on (`None` when no bar follows the entry). The first bar that
/// trades through the stop or the target closes it; when one bar reaches both,
/// the stop is taken, since the order within a bar is unknown. Otherwise the
/// position is open at the last close (at the entry when no bar follows it).
/// `None` unless the stop and the target lie on the losing and the winning
/// side of the entry: an order on the wrong side of the market fills at the
/// market, not at its level.
fn position_exit(
    bars: &[Bar],
    entry: f64,
    target: f64,
    stop: f64,
    is_long: bool,
) -> Option<(f64, bool, Option<usize>)> {
    let ordered = if is_long {
        stop < entry && entry < target
    } else {
        target < entry && entry < stop
    };
    if !ordered {
        return None;
    }
    for (i, bar) in bars.iter().enumerate() {
        let (stop_hit, target_hit) = if is_long {
            (bar.low <= stop, bar.high >= target)
        } else {
            (bar.high >= stop, bar.low <= target)
        };
        if stop_hit {
            return Some((stop, true, Some(i)));
        }
        if target_hit {
            return Some((target, true, Some(i)));
        }
    }
    let last = bars.iter().rposition(|bar| !bar.is_whitespace());
    Some((last.map_or(entry, |i| bars[i].close), false, last))
}

/// Decimals a money amount is printed with: two, or below one as many as its first four
/// significant digits need, up to eight, so a small amount in a currency such as BTC
/// does not round away.
fn money_decimals(amount: f64) -> usize {
    let size = amount.abs();
    if !(size > 0.0 && size < 1.0) {
        return 2;
    }
    let digits = (3 - size.log10().floor() as i32).min(8) as usize;
    let rounded = format!("{size:.digits$}");
    // Less the leading digit and the point.
    (rounded.trim_end_matches('0').len() - 2).max(2)
}

/// A money amount with `decimals` decimals; a loss that rounds to zero prints unsigned.
fn money_text(amount: f64, decimals: usize) -> String {
    let text = format!("{amount:.decimals$}");
    match text.strip_prefix('-') {
        Some(zero) if zero.chars().all(|digit| matches!(digit, '0' | '.')) => zero.to_owned(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawings::rendering::sample_bars;

    /// Risk 230 / (2.5 points * 50 per point * 10 units) = 0.184 lots, rounded
    /// down to 0.18. The summary reports five points while the target reports 450 in money.
    #[test]
    fn position_labels_keep_price_changes_separate_from_money() {
        use crate::drawings::{ChartPoint, DrawingToolType, PositionSize};
        use crate::widget::test_frames::chart;
        for (tool, target, stop, low, high) in [
            (DrawingToolType::LongPos, 105.0, 97.5, 99.0, 106.0),
            (DrawingToolType::ShortPos, 95.0, 102.5, 94.0, 101.0),
        ] {
            for (size, step, quantity_label, profit_label) in [
                (
                    PositionSize::RiskAmount(230.0),
                    0.01,
                    "Qty: 0.18",
                    "P&L: 450.00",
                ),
                (
                    PositionSize::RiskAmount(230.40125),
                    0.000001,
                    "Qty: 0.184321",
                    "P&L: 460.80",
                ),
                (
                    PositionSize::RiskPercent {
                        account_size: 23_000.0,
                        percent: 1.0,
                    },
                    0.01,
                    "Qty: 0.18",
                    "Balance: 23450.00, P&L: 450.00",
                ),
                (PositionSize::Quantity(1e20), 0.01, "Qty: 1e20", "P&L:"),
                (PositionSize::Quantity(1e-25), 1e-27, "Qty: 1e-25", "P&L:"),
            ] {
                assert_eq!(Drawing::axis_labels_of(tool), (true, false));
                let mut drawing = Drawing::new(1, tool);
                // Each colour's alpha is the opacity of its zone alone.
                drawing.position_target_color = Some([40, 100, 220, 51]);
                drawing.position_stop_color = Some([220, 140, 40, 102]);
                drawing.position_sizing = crate::drawings::PositionSizing {
                    point_value: 50.0,
                    lot_size: 10.0,
                    quantity_step: step,
                    leverage: 5.0,
                };
                drawing.position_readout.persistent = true;
                drawing.position_size = Some(size);
                drawing.chart_points = vec![
                    ChartPoint::new(30.0, 100.0),
                    ChartPoint::new(50.0, target),
                    ChartPoint::new(50.0, stop),
                ];
                drawing.completed = true;
                for (dark, width) in [(false, 800.0), (true, 800.0), (false, 320.0), (true, 320.0)]
                {
                    let ctx = egui::Context::default();
                    let mut chart = chart(&[low], &[high]);
                    chart.set_instrument(Some(
                        crate::model::Instrument::new("TEST")
                            .with_price_decimals(5)
                            .with_tick_size(0.25),
                    ));
                    chart.price_scale_mut().set_range(94.0, 106.0);
                    chart.set_theme(
                        &ctx,
                        &if dark {
                            crate::theme::Theme::dark()
                        } else {
                            crate::theme::Theme::light()
                        },
                    );
                    let render = |chart: &mut crate::Chart| {
                        ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(Rect::from_min_size(
                                    Pos2::ZERO,
                                    egui::vec2(width, 600.0),
                                )),
                                ..Default::default()
                            },
                            |ui| {
                                chart.show(ui);
                            },
                        )
                    };
                    render(&mut chart).drop_without_applying_deltas();
                    chart.set_visible_logical_range(crate::model::LogicalRange {
                        left: 10.0,
                        right: 70.0,
                    });
                    chart.drawings_mut().drawings.push(drawing.clone());
                    let output = render(&mut chart);
                    let plot = chart.get_rendered_price_rect();
                    for price in [100.0, target, stop] {
                        let label = format!("{price:.5}");
                        assert!(
                            output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Text(text) if text.pos.x >= plot.right()
                                && text.galley.text() == label)),
                            "missing axis tag {label}"
                        );
                    }
                    for (fill, zone) in [
                        (
                            Color32::from_rgb(40, 100, 220),
                            Color32::from_rgba_unmultiplied(40, 100, 220, 51),
                        ),
                        (
                            Color32::from_rgb(220, 140, 40),
                            Color32::from_rgba_unmultiplied(220, 140, 40, 102),
                        ),
                    ] {
                        assert!(
                            output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Rect(rect) if rect.fill == zone)),
                            "configured zone colour {zone:?}"
                        );
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.left() >= plot.right())),
                            "configured axis colour {fill:?}");
                    }
                    let summary = output
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Text(t) if t.galley.job.text.contains("Qty:") => Some(t),
                            _ => None,
                        })
                        .expect("position summary");
                    assert!(output.shapes.iter().any(|s| matches!(&s.shape,
                        egui::Shape::Text(t) if t.galley.text().starts_with("Target:")
                            && t.galley.text().contains(profit_label))));
                    for label in [quantity_label, "Closed P&L: 5.00", "Risk/Reward: 2.00"] {
                        assert!(
                            summary.galley.job.text.contains(label),
                            "{tool:?}: missing {label}: {}",
                            summary.galley.job.text
                        );
                    }
                    assert!(
                        chart
                            .get_rendered_price_rect()
                            .contains_rect(summary.visual_bounding_rect()),
                        "{tool:?}, width {width}: {:?}",
                        summary.visual_bounding_rect()
                    );
                    output.drop_without_applying_deltas();
                    if size == PositionSize::RiskAmount(230.0) {
                        use crate::drawings::PositionReadout;
                        let readout = PositionReadout {
                            account_currency: Some("EUR".into()),
                            conversion_rate: Some(0.8),
                            quantity_decimals: Some(1),
                            ..Default::default()
                        };
                        for (persistent, selected, condensed) in [
                            (false, false, false),
                            (false, true, false),
                            (true, false, false),
                            (true, false, true),
                        ] {
                            chart.drawings_mut().deselect();
                            if selected {
                                chart.drawings_mut().select(1);
                            }
                            chart
                                .set_position_readout(
                                    1,
                                    PositionReadout {
                                        persistent,
                                        condensed,
                                        ..readout.clone()
                                    },
                                )
                                .unwrap();
                            let output = render(&mut chart);
                            let texts: Vec<_> = output
                                .shapes
                                .iter()
                                .filter_map(|s| match &s.shape {
                                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                                    _ => None,
                                })
                                .collect();
                            let summary = texts.iter().find(|t| {
                                if condensed {
                                    t.contains(" ~ ")
                                } else {
                                    t.contains("Qty:")
                                }
                            });
                            assert_eq!(summary.is_some(), persistent || selected);
                            if let Some(summary) = summary {
                                // 230 / (2.5 * 50 * 10 * 0.8) = 0.23, rounded down to 0.2.
                                // A five-point gain pays 400 EUR; capital is 1600 EUR.
                                if condensed {
                                    assert!(summary.contains(" ~ 0.2\n2"), "{summary}");
                                    assert!(texts.iter().any(|text| text.contains("400.00 EUR")));
                                    assert!(!summary.contains("Qty:"));
                                    assert!(
                                        texts.iter().any(|text| text.contains(" 20 ")
                                            && text.contains("400.00 EUR"))
                                    );
                                    assert!(texts.iter().any(|text| text.contains(" 10 ")
                                        && text.contains("-200.00 EUR")));
                                } else {
                                    assert!(summary.contains("Qty: 0.2"), "{summary}");
                                    assert!(summary.contains("Closed P&L: 5.00"), "{summary}");
                                    assert!(texts.iter().any(|text| text.contains(
                                        "Target: 5.00 (5.000%), Ticks: 20, P&L: 400.00 EUR"
                                    )));
                                    assert!(texts.iter().any(|text| text.contains(
                                        "Stop: 2.50 (2.500%), Ticks: 10, P&L: -200.00 EUR"
                                    )));
                                }
                                assert!(!summary.contains("Capital:"));
                                assert!(summary.contains('\n'));
                            }
                            assert!(
                                output.shapes.iter().any(|s| matches!(&s.shape,
                                egui::Shape::Rect(r)
                                    if r.fill == Color32::from_rgba_unmultiplied(40, 100, 220, 51))),
                                "statistics visibility does not remove zones"
                            );
                            output.drop_without_applying_deltas();
                        }
                        chart
                            .set_position_readout(
                                1,
                                PositionReadout {
                                    persistent: true,
                                    account_currency: Some("EUR".into()),
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                        let output = render(&mut chart);
                        assert!(
                            output.shapes.iter().any(|s| matches!(&s.shape,
                            egui::Shape::Text(t) if t.galley.text().contains("Qty: n/a"))),
                            "a missing conversion cannot pretend to be one-to-one"
                        );
                        output.drop_without_applying_deltas();
                        chart
                            .set_position_readout(
                                1,
                                PositionReadout {
                                    persistent: true,
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                        chart.drawings_mut().deselect();
                        chart.reverse_position_drawing(1).unwrap();
                        let output = render(&mut chart);
                        assert!(
                            output.shapes.iter().any(|s| matches!(&s.shape,
                            egui::Shape::Text(t) if t.galley.text().contains("Closed P&L: -5.00")
                                && t.galley.text().contains("Risk/Reward: 0.50"))),
                            "reversal exchanges the levels and recomputes signed risk"
                        );
                        output.drop_without_applying_deltas();
                        chart.reverse_position_drawing(1).unwrap();

                        // Lines, text, plates, fill and border each follow their own setting.
                        let plate = Color32::from_rgb(1, 2, 3);
                        let line = Color32::from_rgb(10, 20, 30);
                        let border = Color32::from_rgb(200, 210, 0);
                        let zones = [
                            Color32::from_rgba_unmultiplied(40, 100, 220, 51),
                            Color32::from_rgba_unmultiplied(220, 140, 40, 102),
                        ];
                        let mut style = crate::drawings::PositionStyle {
                            line_color: Some([10, 20, 30, 255]),
                            line_width: 3.0,
                            font_size: 20.0,
                            label_color: Some([1, 2, 3, 255]),
                            border: true,
                            border_color: [200, 210, 0, 255],
                            ..Default::default()
                        };
                        for shown in [true, false] {
                            style.label_background = shown;
                            style.fill = shown;
                            // Unset text without a plate takes its level's colour.
                            style.text_color = shown.then_some([200, 0, 200, 255]);
                            let text = if shown {
                                Color32::from_rgb(200, 0, 200)
                            } else {
                                Color32::from_rgb(40, 100, 220)
                            };
                            chart
                                .set_position_style(
                                    1,
                                    style,
                                    drawing.position_target_color,
                                    drawing.position_stop_color,
                                )
                                .unwrap();
                            let output = render(&mut chart);
                            let shapes = || output.shapes.iter().map(|s| &s.shape);
                            assert!(shapes().any(|s| matches!(s,
                                egui::Shape::LineSegment { stroke, .. }
                                    if stroke.color == line && stroke.width == 3.0)));
                            assert!(shapes().any(|s| matches!(s,
                                egui::Shape::Rect(r) if r.fill == line && r.rect.left() >= plot.right())),
                                "the entry tag takes the line colour");
                            assert!(shapes().any(|s| matches!(s, egui::Shape::Text(t)
                                if t.galley.text().starts_with("Target:")
                                    && t.galley.job.sections[0].format.font_id.size == 20.0
                                    && t.galley.job.sections[0].format.color == text)));
                            assert_eq!(
                                shapes().any(|s| matches!(s,
                                    egui::Shape::Rect(r) if r.fill == plate)),
                                shown,
                                "label plates"
                            );
                            for zone in zones {
                                assert_eq!(
                                    shapes().any(|s| matches!(s,
                                        egui::Shape::Rect(r) if r.fill == zone)),
                                    shown,
                                    "zone fill {zone:?}"
                                );
                            }
                            assert_eq!(
                                shapes()
                                    .filter(|s| matches!(s,
                                        egui::Shape::Rect(r) if r.stroke.color == border))
                                    .count(),
                                2,
                                "a border around each zone"
                            );
                            output.drop_without_applying_deltas();
                        }
                        chart
                            .set_position_style(
                                1,
                                Default::default(),
                                drawing.position_target_color,
                                drawing.position_stop_color,
                            )
                            .unwrap();
                    }
                    if size == PositionSize::RiskAmount(230.0) && !dark && width == 800.0 {
                        crate::localization::mark_keys(&ctx);
                        let output = render(&mut chart);
                        let target_text = "~5.00 (5.000%)~20~450.00~";
                        let stop_text = "~2.50 (2.500%)~10~-225.00~";
                        let texts: Vec<_> = output
                            .shapes
                            .iter()
                            .filter_map(|shape| match &shape.shape {
                                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                                _ => None,
                            })
                            .collect();
                        output.drop_without_applying_deltas();
                        for expected in ["~5.00~0.18~2.00~", target_text, stop_text] {
                            assert!(
                                texts.iter().any(|text| text == expected),
                                "{tool:?}: missing translated {expected}"
                            );
                        }
                    }
                    crate::localization::clear_translator(&ctx);
                    for (visible, price_labels, timeframes) in [
                        (false, true, crate::drawings::TimeframeVisibility::all()),
                        (true, false, crate::drawings::TimeframeVisibility::all()),
                        (
                            true,
                            true,
                            crate::drawings::TimeframeVisibility::specific(&["1h"]),
                        ),
                    ] {
                        let drawing = &mut chart.drawings_mut().drawings[0];
                        drawing.visible = visible;
                        drawing.price_axis_label = price_labels;
                        drawing.timeframe_visibility = timeframes;
                        let output = render(&mut chart);
                        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Text(text) if text.pos.x >= chart.get_rendered_price_rect().right()
                                && text.galley.text() == format!("{target:.5}"))),
                            "hidden position cannot contribute axis tags");
                        output.drop_without_applying_deltas();
                    }
                    chart.drawings_mut().drawings[0].timeframe_visibility =
                        crate::drawings::TimeframeVisibility::all();
                    // The tool ends at the plot's right edge: its target label stays inside.
                    chart.set_visible_logical_range(crate::model::LogicalRange {
                        left: 20.0,
                        right: 52.0,
                    });
                    let output = render(&mut chart);
                    let label = output
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Text(t) if t.galley.job.text.starts_with("Target:") => {
                                Some(t)
                            }
                            _ => None,
                        })
                        .expect("target label");
                    assert!(
                        chart
                            .get_rendered_price_rect()
                            .contains_rect(label.visual_bounding_rect()),
                        "{tool:?}, width {width}: {:?}",
                        label.visual_bounding_rect()
                    );
                    output.drop_without_applying_deltas();
                    chart.set_visible_logical_range(crate::model::LogicalRange {
                        left: 90.0,
                        right: 130.0,
                    });
                    let output = render(&mut chart);
                    assert!(
                        !output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text.contains("Qty:"))),
                        "{tool:?}, width {width}: offscreen summary"
                    );
                    output.drop_without_applying_deltas();
                }
            }
        }
    }

    /// Target and stop tags of a long position entered at 100; every amount is worked out
    /// by hand beside its row.
    #[test]
    fn position_tags_keep_money_precision() {
        use crate::drawings::{
            ChartPoint, DrawingToolType, PositionReadout, PositionSize, PositionSizing,
        };
        // An account in BTC at 0.00002 BTC per USD, on 50 USD a point: 0.001 BTC a point.
        let btc = Some(("BTC", 0.00002));
        let percent = |account_size, percent| PositionSize::RiskPercent {
            account_size,
            percent,
        };
        for (size, point_value, account, quantity_decimals, target, stop, target_tag, stop_tag) in [
            // 0.002 / 2.5 points / 0.001 = 0.8 lots: the target pays 5 * 0.8 * 0.001 = 0.004
            // and the stop loses 2.5 * 0.8 * 0.001 = 0.002.
            (
                PositionSize::RiskAmount(0.002),
                50.0,
                btc,
                None,
                105.0,
                97.5,
                ", P&L: 0.004 BTC",
                ", P&L: -0.002 BTC",
            ),
            // One percent of 0.2 is the same 0.002 at risk.
            (
                percent(0.2, 1.0),
                50.0,
                btc,
                None,
                105.0,
                97.5,
                "Balance: 0.204, P&L: 0.004 BTC",
                "Balance: 0.198, P&L: -0.002 BTC",
            ),
            // 2e-10 / 2.5 / 0.001 = 8e-8 lots: the stop loses 2e-10, below the eighth
            // decimal, which is not a negative zero.
            (
                PositionSize::RiskAmount(2e-10),
                50.0,
                btc,
                None,
                105.0,
                97.5,
                ", P&L: 0.00 BTC",
                ", P&L: 0.00 BTC",
            ),
            // 10,000 over 3 points is 3333.33, or 3333 whole units: the target pays
            // 4.25 * 3333 = 14165.25 and the stop loses 3 * 3333 = 9999.
            (
                percent(1_000_000.0, 1.0),
                1.0,
                None,
                Some(0),
                104.25,
                97.0,
                "Balance: 1014165.25, P&L: 14165.25",
                "Balance: 990001.00, P&L: -9999.00",
            ),
            // 12.34 over 2.5 points is 4.936 units: the target pays 5 * 4.936 = 24.68.
            (
                percent(100_000.0, 0.01234),
                1.0,
                None,
                None,
                105.0,
                97.5,
                "Balance: 100024.68, P&L: 24.68",
                "Balance: 99987.66, P&L: -12.34",
            ),
            // 0.005 over 2.5 points is 0.002 units: the target pays 5 * 0.002 = 0.01, and
            // the balance at the stop takes the third decimal of its 0.005 loss.
            (
                percent(10_000.0, 0.00005),
                1.0,
                None,
                None,
                105.0,
                97.5,
                "Balance: 10000.01, P&L: 0.01",
                "Balance: 9999.995, P&L: -0.005",
            ),
        ] {
            let mut drawing = Drawing::new(1, DrawingToolType::LongPos);
            drawing.position_sizing = PositionSizing {
                point_value,
                ..Default::default()
            };
            drawing.position_readout = PositionReadout {
                persistent: true,
                account_currency: account.map(|(currency, _)| currency.into()),
                conversion_rate: account.map(|(_, rate)| rate),
                quantity_decimals,
                ..Default::default()
            };
            drawing.position_size = Some(size);
            drawing.chart_points = vec![
                ChartPoint::new(30.0, 100.0),
                ChartPoint::new(50.0, target),
                ChartPoint::new(50.0, stop),
            ];
            drawing.completed = true;
            let ctx = egui::Context::default();
            let mut chart = crate::widget::test_frames::chart(&[99.0], &[106.0]);
            chart.set_instrument(Some(
                crate::model::Instrument::new("TEST").with_currency("USD"),
            ));
            chart.price_scale_mut().set_range(94.0, 106.0);
            let render = |chart: &mut crate::Chart| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        chart.show(ui);
                    },
                )
            };
            render(&mut chart).drop_without_applying_deltas();
            chart.set_visible_logical_range(crate::model::LogicalRange {
                left: 10.0,
                right: 70.0,
            });
            chart.drawings_mut().drawings.push(drawing);
            let output = render(&mut chart);
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            // Released before the assertions, so a failing row reports its tag.
            output.drop_without_applying_deltas();
            for (level, tag) in [("Target:", target_tag), ("Stop:", stop_tag)] {
                let text = texts
                    .iter()
                    .find(|text| text.starts_with(level))
                    .expect(level);
                assert!(text.ends_with(tag), "{size:?}: {text}");
            }
        }
    }

    /// Expected exits read off the sample bars by hand.
    #[test]
    fn position_exit_replays_bars_after_entry() {
        let bars = sample_bars();
        let after_bar_0 = &bars[1..=5];
        let cases = [
            // Long from 11: bar 4 (high 15) reaches 14.2 before any low reaches 9.5.
            (
                after_bar_0,
                11.0,
                14.2,
                9.5,
                true,
                Some((14.2, true, Some(3))),
            ),
            // Long from 11: bar 1 (low 10) reaches the stop at 10.5 first.
            (
                after_bar_0,
                11.0,
                14.2,
                10.5,
                true,
                Some((10.5, true, Some(0))),
            ),
            // Bar 1 (low 10, high 13) reaches both 10.0 and 12.8: the stop is taken.
            (
                after_bar_0,
                11.0,
                12.8,
                10.0,
                true,
                Some((10.0, true, Some(0))),
            ),
            // Neither level is reached: open at the close of bar 5.
            (
                after_bar_0,
                11.0,
                20.0,
                5.0,
                true,
                Some((12.5, false, Some(4))),
            ),
            // Short from 13.5 at bar 3: bar 5 (low 12) reaches 12.2, no high reaches 15.5.
            (
                &bars[4..=5],
                13.5,
                12.2,
                15.5,
                false,
                Some((12.2, true, Some(1))),
            ),
            // No bar after the entry yet.
            (
                &bars[..0],
                13.0,
                14.0,
                12.0,
                true,
                Some((13.0, false, None)),
            ),
            // Long dragged down: target below the entry, stop mirrored above it.
            (&bars[2..=2], 12.0, 11.5, 12.5, true, None),
            // Short dragged up: target above the entry, stop mirrored below it.
            (&bars[2..=2], 12.0, 12.5, 11.5, false, None),
            // Long whose stop was moved above the entry.
            (after_bar_0, 11.0, 14.2, 11.5, true, None),
        ];
        for (after, entry, target, stop, is_long, want) in cases {
            assert_eq!(position_exit(after, entry, target, stop, is_long), want);
        }
    }

    /// A position placed on the forming bar is marked at that bar's latest close on every
    /// update, in either direction, and an unchanged price reads unsigned. The entry bar's
    /// earlier range still cannot close it. A zero-width position on an older bar keeps its
    /// entry price.
    #[test]
    fn position_on_the_forming_bar_follows_its_close() {
        use crate::drawings::{ChartPoint, DrawingToolType};
        use crate::widget::SeriesId;
        use crate::widget::test_frames::{chart, shapes};
        for (tool, entry, end, target, stop, first, second) in [
            (
                DrawingToolType::LongPos,
                99.0,
                110.0,
                105.0,
                95.0,
                "Open P&L: 1.00",
                "Open P&L: 0.00",
            ),
            (
                DrawingToolType::ShortPos,
                99.0,
                110.0,
                95.0,
                105.0,
                "Open P&L: -1.00",
                "Open P&L: 0.00",
            ),
            (
                DrawingToolType::LongPos,
                98.0,
                98.0,
                105.0,
                95.0,
                "Open P&L: 0.00",
                "Open P&L: 0.00",
            ),
        ] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[90.0], &[110.0]);
            chart.set_instrument(Some(
                crate::model::Instrument::new("TEST")
                    .with_price_decimals(2)
                    .with_tick_size(0.25),
            ));
            chart.price_scale_mut().set_range(85.0, 115.0);
            shapes(&ctx, &mut chart, 0.0, vec![]);
            chart.set_visible_logical_range(crate::model::LogicalRange {
                left: 90.0,
                right: 120.0,
            });
            let mut drawing = Drawing::new(1, tool);
            drawing.chart_points = vec![
                ChartPoint::new(entry, 100.0),
                ChartPoint::new(end, target),
                ChartPoint::new(end, stop),
            ];
            drawing.position_readout.persistent = true;
            drawing.completed = true;
            chart.drawings_mut().drawings.push(drawing);
            let time = chart.bars(SeriesId::MAIN)[99].time;
            for (at, close, expected) in [(1.0, 101.0, first), (2.0, 100.0, second)] {
                chart.update(
                    SeriesId::MAIN,
                    Bar::new(time, 100.0, 110.0, 90.0, close, 1.0),
                );
                let summary = shapes(&ctx, &mut chart, at, vec![])
                    .into_iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text) if text.galley.text().starts_with("Open P&L:") => {
                            Some(text.galley.text().to_owned())
                        }
                        _ => None,
                    })
                    .expect("open position summary");
                assert!(summary.starts_with(expected), "{tool:?}: {summary}");
            }
        }
    }
}
