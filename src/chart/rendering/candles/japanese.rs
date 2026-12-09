//! Japanese chart renderers
//!
//! Includes: Renko, Kagi, Line Break, Point & Figure

use super::helpers::{brick_border, draw_brick, draw_o_symbol, draw_x_symbol};
use super::price_based::Built;
use crate::model::kagi::{KagiBuilder, KagiLine, KagiThickness};
use crate::model::line_break::LineBreakLine;
use crate::model::point_figure::{PnfBuilder, PnfColumn};
use crate::model::{Bar, ChartTypeParams, ColumnDirection, RenkoBrick, or_candle};
use crate::model::{KagiStyle, PointFigureStyle, RenkoStyle};
use crate::scales::PriceMap;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

pub(super) fn render_renko(
    painter: &Painter,
    bricks: &[RenkoBrick],
    show_wicks: bool,
    style: &RenkoStyle,
    bar_width: f32,
    price_scale: &PriceMap,
    bullish_color: Color32,
    bearish_color: Color32,
    x_of: impl Fn(usize) -> f32,
) {
    let coords = *price_scale;
    for (i, brick) in bricks.iter().enumerate() {
        let x = x_of(i);

        let bar = brick.to_bar();
        let up = bar.close > bar.open;
        let color = if up { bullish_color } else { bearish_color };
        let (border, wick) = if up {
            (style.border_up, style.wick_up)
        } else {
            (style.border_down, style.wick_down)
        };
        if show_wicks {
            painter.line_segment(
                [
                    Pos2::new(x, coords.price_to_y(brick.high)),
                    Pos2::new(x, coords.price_to_y(brick.low)),
                ],
                Stroke::new(1.0, wick.unwrap_or(color)),
            );
        }
        let rect = calc_brick_rect(x, bar.open, bar.close, &coords, bar_width);
        let border = style
            .border_visible
            .then(|| border.unwrap_or_else(|| brick_border(color)));
        draw_brick(painter, rect, color, border, 1.0);
    }
}

/// The parts of `built`, the Kagi lines of `full`, that only the newest valued bar of `full`
/// makes, as the index among the lines shown from `start` of the first line it changed or made
/// and the price on that line beyond which it made it; lines after that one it made whole.
/// `None` when it made nothing, or nothing in or after view.
pub(super) fn kagi_projection(
    full: &[Bar],
    revision: u64,
    params: &ChartTypeParams,
    built: &Built<KagiBuilder>,
    start: usize,
) -> Option<(usize, f64)> {
    let at = full.iter().rposition(|bar| !bar.is_whitespace())?;
    let earlier = super::price_based::kagi(&full[..at], revision, params);
    let lines = built.elements();
    let last = lines.last()?;
    let projected = match earlier.elements().last() {
        // The first line, moved by this bar alone.
        None => (lines.len() - 1, last.start_price),
        Some(before) => {
            // A new line starts where the one before ended, never where that one began.
            let new = usize::from(last.start_price != before.start_price);
            if new == 0 && last.end_price == before.end_price {
                return None;
            }
            // Matched from the newest line, as the element limit can drop an oldest one.
            match lines.len().checked_sub(1 + new) {
                Some(index) => (index, before.end_price),
                None => (lines.len() - 1, last.start_price),
            }
        }
    };
    shown_projection(projected, start, lines.len(), || lines[start].start_price)
}

/// As [`kagi_projection`] for Point and Figure columns: the index among the columns shown from
/// `start` of the first column the newest valued bar changed or made, and the first of its boxes
/// that bar added; columns after it are its own.
pub(super) fn pnf_projection(
    full: &[Bar],
    revision: u64,
    params: &ChartTypeParams,
    built: &Built<PnfBuilder>,
    start: usize,
) -> Option<(usize, usize)> {
    let at = full.iter().rposition(|bar| !bar.is_whitespace())?;
    let earlier = super::price_based::point_and_figure(&full[..at], revision, params);
    let columns = built.elements();
    let last = columns.last()?;
    let projected = match earlier.elements().last() {
        None => (columns.len() - 1, 0),
        Some(before) => {
            let new = usize::from(
                last.start_time != before.start_time || last.start_price != before.start_price,
            );
            match columns.len().checked_sub(1 + new) {
                Some(index) => {
                    let column = &columns[index];
                    let same = column.direction == before.direction;
                    // One step back keeps the column's first symbol and turns its direction.
                    let kept = if same { before.box_cnt } else { 1 };
                    if new == 0 && same && column.box_cnt == kept {
                        return None;
                    }
                    (index, kept)
                }
                None => (columns.len() - 1, 0),
            }
        }
    };
    shown_projection(projected, start, columns.len(), || 0)
}

/// `projected`, the index of an element of a build of `len` elements and where the bar in
/// progress starts on it, among the elements shown from `start`. When it lies before them,
/// every shown element is the bar's own, from `whole`.
fn shown_projection<T>(
    (index, from): (usize, T),
    start: usize,
    len: usize,
    whole: impl FnOnce() -> T,
) -> Option<(usize, T)> {
    if index >= start {
        Some((index - start, from))
    } else {
        (len > start).then(|| (0, whole()))
    }
}

/// Kagi lines; `projected`, from [`kagi_projection`], draws the parts the bar in progress made
/// in the style's forming colours.
pub(super) fn render_kagi(
    painter: &Painter,
    lines: &[KagiLine],
    price_scale: &PriceMap,
    style: KagiStyle,
    bullish_color: Color32,
    bearish_color: Color32,
    x_of: impl Fn(usize) -> f32,
    projected: Option<(usize, f64)>,
) {
    // A non-finite width hides its lines, as a non-positive one does.
    let width = |w: f32| if w.is_finite() { w } else { 0.0 };
    let stroke = |thickness, forming: bool| match thickness {
        KagiThickness::Thick => Stroke::new(
            width(style.thick_width),
            if forming {
                or_candle(style.forming_up, bullish_color)
            } else {
                bullish_color
            },
        ),
        KagiThickness::Thin => Stroke::new(
            width(style.thin_width),
            if forming {
                or_candle(style.forming_down, bearish_color)
            } else {
                bearish_color
            },
        ),
    };
    let flip = |thickness| match thickness {
        KagiThickness::Thick => KagiThickness::Thin,
        KagiThickness::Thin => KagiThickness::Thick,
    };
    let mut prev_x = None;
    for (i, line) in lines.iter().enumerate() {
        let x = x_of(i);
        let y = |price| price_scale.price_to_y(price);
        let start_thickness = line
            .crossing
            .map_or(line.thickness, |_| flip(line.thickness));
        // Where the bar in progress starts on this line: the line it changed from the price it
        // reached before, the lines it made whole, joint included.
        let made = projected.is_some_and(|(j, _)| i > j);
        let from = match projected {
            Some((j, price)) if i == j => Some(price),
            _ => made.then_some(line.start_price),
        };
        // The shoulder or waist joining the previous line keeps its thickness.
        if let Some(prev_x) = prev_x {
            let start = Pos2::new(x, y(line.start_price));
            let joint = Pos2::new(prev_x, start.y);
            painter.add(Shape::line_segment(
                [joint, start],
                stroke(start_thickness, made),
            ));
        }
        // Prices measured along the line, so that its end is the greatest.
        let rising = line.end_price > line.start_price;
        let along = |price: f64| if rising { price } else { -price };
        let piece = |a: f64, b: f64, thickness| {
            let segment = |a, b, forming| {
                let points = [Pos2::new(x, y(a)), Pos2::new(x, y(b))];
                painter.add(Shape::line_segment(points, stroke(thickness, forming)));
            };
            match from {
                Some(from) if along(a) < along(from) && along(from) < along(b) => {
                    segment(a, from, false);
                    segment(from, b, true);
                }
                _ => segment(a, b, from.is_some_and(|from| along(a) >= along(from))),
            }
        };
        if let Some(crossing) = line.crossing {
            piece(line.start_price, crossing, start_thickness);
            piece(crossing, line.end_price, line.thickness);
        } else {
            piece(line.start_price, line.end_price, line.thickness);
        }
        prev_x = Some(x);
    }
}

/// Line Break chart (Three Line Break)
pub(super) fn render_line_break(
    painter: &Painter,
    lines: &[LineBreakLine],
    style: &crate::model::LineBreakStyle,
    bar_width: f32,
    price_scale: &PriceMap,
    bullish_color: Color32,
    bearish_color: Color32,
    x_of: impl Fn(usize) -> f32,
    forming: bool,
) {
    let coords = *price_scale;
    if lines.is_empty() {
        return;
    }

    let actual_width = bar_width.max(3.0);
    for (i, line) in lines.iter().enumerate() {
        let x = x_of(i);

        let completed = if line.is_bullish() {
            bullish_color
        } else {
            bearish_color
        };
        let (own, forming_fill, forming_border) = if line.is_bullish() {
            (style.border_up, style.forming_up, style.forming_border_up)
        } else {
            (
                style.border_down,
                style.forming_down,
                style.forming_border_down,
            )
        };
        // The line the bar in progress made is the last one shown while it is in view.
        let in_progress = forming && i + 1 == lines.len();
        let color = if in_progress {
            crate::model::or_candle(forming_fill, completed)
        } else {
            completed
        };
        let rect = calc_line_break_rect(x, line.open, line.close, &coords, actual_width);
        let border = style.border_visible.then(|| {
            let completed = own.unwrap_or_else(|| brick_border(completed));
            if in_progress {
                crate::model::or_candle(forming_border, completed)
            } else {
                completed
            }
        });
        draw_brick(painter, rect, color, border, 1.0);
    }
}

/// Point and Figure chart (X and O columns); `projected`, from [`pnf_projection`], draws the
/// boxes the bar in progress made in the style's forming colours.
pub(super) fn render_point_and_figure(
    painter: &Painter,
    price_rect: Rect,
    columns: &[PnfColumn],
    bar_width: f32,
    price_scale: &PriceMap,
    style: &PointFigureStyle,
    bullish_color: Color32,
    bearish_color: Color32,
    x_of: impl Fn(usize) -> f32,
    projected: Option<(usize, usize)>,
) {
    let coords = *price_scale;
    if columns.is_empty() {
        return;
    }

    let symbol_size = (bar_width * 0.8).max(4.0);
    let forming = [
        or_candle(style.forming_up, bullish_color),
        or_candle(style.forming_down, bearish_color),
    ];
    for (i, column) in columns.iter().enumerate() {
        let x = x_of(i);
        let projected_from = projected.and_then(|(j, from)| match i.cmp(&j) {
            std::cmp::Ordering::Less => None,
            std::cmp::Ordering::Equal => Some(from),
            std::cmp::Ordering::Greater => Some(0),
        });

        draw_pnf_column(
            painter,
            x,
            column,
            &coords,
            price_rect,
            symbol_size,
            [bullish_color, bearish_color],
            forming,
            projected_from,
        );
    }
}

// === Helper Functions ===

/// The rectangle of an element between two of its prices, at least 2 points tall and 3 wide.
pub(super) fn calc_brick_rect(
    x: f32,
    from: f64,
    to: f64,
    coords: &PriceMap,
    bar_width: f32,
) -> Rect {
    let y_from = coords.price_to_y(from);
    let y_to = coords.price_to_y(to);
    let top = y_from.min(y_to);
    let bottom = y_from.max(y_to);
    let height = (bottom - top).max(2.0);
    let width = bar_width.max(3.0);

    Rect::from_min_max(
        Pos2::new(x - width / 2.0, top),
        Pos2::new(x + width / 2.0, top + height),
    )
}

fn calc_line_break_rect(x: f32, open: f64, close: f64, coords: &PriceMap, width: f32) -> Rect {
    let y_open = coords.price_to_y(open);
    let y_close = coords.price_to_y(close);
    let top = y_open.min(y_close);
    let height = (y_open.max(y_close) - top).max(2.0);

    Rect::from_min_max(
        Pos2::new(x - width / 2.0, top),
        Pos2::new(x + width / 2.0, top + height),
    )
}

/// One column; boxes from `projected_from` on take the `forming` colours instead of `completed`,
/// each pair rising then falling.
fn draw_pnf_column(
    painter: &Painter,
    x: f32,
    column: &crate::model::point_figure::PnfColumn,
    coords: &PriceMap,
    price_rect: Rect,
    symbol_size: f32,
    completed: [Color32; 2],
    forming: [Color32; 2],
    projected_from: Option<usize>,
) {
    let up = column.direction == ColumnDirection::Up;
    let step = column.box_size;
    let start = column.start_price;
    let price_of = |k: usize| {
        let offset = k as f64 * step;
        if up { start + offset } else { start - offset }
    };
    let projected = |k: usize| projected_from.is_some_and(|from| k >= from);

    // A box under 2 px tall is not drawable as a symbol: draw the column as a line.
    if (coords.price_to_y(start) - coords.price_to_y(start + step)).abs() < 2.0 {
        let side = usize::from(!up);
        let line = |from: f64, to: f64, color| {
            let points = [from, to].map(|price| Pos2::new(x, coords.price_to_y(price)));
            painter.add(Shape::line_segment(points, Stroke::new(1.5, color)));
        };
        match projected_from {
            Some(0) => line(start, column.end_price, forming[side]),
            Some(from) if from < column.box_cnt => {
                let split = price_of(from - 1);
                line(start, split, completed[side]);
                line(split, column.end_price, forming[side]);
            }
            _ => line(start, column.end_price, completed[side]),
        }
        return;
    }

    // Box `k` is at `start +- k * step`; only the boxes inside the pane are visited.
    let (p_a, p_b) = (
        coords.y_to_price(price_rect.max.y),
        coords.y_to_price(price_rect.min.y),
    );
    let (low, high) = (p_a.min(p_b), p_a.max(p_b));
    let (k_a, k_b) = if up {
        ((low - start) / step, (high - start) / step)
    } else {
        ((start - high) / step, (start - low) / step)
    };
    let first = k_a.ceil().max(0.0) as usize;
    let last = k_b.floor().min(column.box_cnt as f64 - 1.0);
    if last < 0.0 {
        return;
    }
    let half = (symbol_size / 2.0).max(2.0);
    for k in first..=last as usize {
        let y = coords.price_to_y(price_of(k));
        let [x_color, o_color] = if projected(k) { forming } else { completed };
        // One step back puts the symbol of the column it continues in its first box.
        if up != (k == 0 && column.stepped_back) {
            draw_x_symbol(painter, Pos2::new(x, y), half, x_color);
        } else {
            draw_o_symbol(painter, Pos2::new(x, y), half, o_color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RenkoDirection;
    use crate::scales::{PriceRange, PriceTransform};

    #[test]
    fn renko_wick_switch_draws_actual_extremes() {
        // On a 100..110 axis spanning 100 points, 104 maps to y=60 and 101.5 to y=85.
        for show_wicks in [false, true] {
            let ctx = egui::Context::default();
            let map = PriceMap::new(
                PriceTransform::default(),
                PriceRange::new(100.0, 110.0),
                0.0,
                100.0,
                false,
            );
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                render_renko(
                    ui.painter(),
                    &[RenkoBrick {
                        ts: chrono::Utc::now(),
                        open: 103.0,
                        close: 104.0,
                        high: 104.0,
                        low: 101.5,
                        direction: RenkoDirection::Up,
                    }],
                    show_wicks,
                    &RenkoStyle::default(),
                    8.0,
                    &map,
                    Color32::GREEN,
                    Color32::RED,
                    |_| 50.0,
                );
            });
            let wicks: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::LineSegment { points, .. } = &s.shape {
                        Some(*points)
                    } else {
                        None
                    }
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(
                wicks,
                if show_wicks {
                    vec![[Pos2::new(50.0, 60.0), Pos2::new(50.0, 85.0)]]
                } else {
                    vec![]
                }
            );
        }
    }

    /// The parts of Kagi lines and Point and Figure columns that only the bar in progress made
    /// take the forming colours until a newer bar arrives; a style saved before those colours
    /// draws them as completed parts. Each painted part is read as its colour and the price at
    /// its middle.
    #[test]
    fn forming_bar_parts_of_kagi_and_point_and_figure_take_forming_colours() {
        use crate::model::{BarData, ChartType};
        use crate::widget::test_frames::{frame, shapes};
        use chrono::TimeZone;
        let (up, down) = (
            Color32::from_rgb(169, 220, 195),
            Color32::from_rgb(245, 166, 174),
        );
        let start = chrono::Utc.with_ymd_and_hms(2024, 1, 2, 0, 0, 0).unwrap();
        let forming = |kind, closes: &[f64], saved: bool| {
            let bars = closes
                .iter()
                .enumerate()
                .map(|(i, &c)| Bar::new(start + chrono::Duration::days(i as i64), c, c, c, c, 0.0));
            let mut chart = crate::Chart::new(BarData::from_bars(bars.collect()));
            chart.config_mut().show_volume = false;
            let style = chart.series_style_mut(crate::widget::SeriesId::MAIN);
            style.unwrap().price_line_visible = false;
            chart.set_chart_type(kind);
            if saved {
                let mut params = chart.chart_type_params().clone();
                let styles = &mut params.styles;
                [
                    styles.kagi.forming_up,
                    styles.kagi.forming_down,
                    styles.point_figure.forming_up,
                    styles.point_figure.forming_down,
                ] = [Color32::PLACEHOLDER; 4];
                chart.set_chart_type_params(params);
            }
            let ctx = egui::Context::default();
            frame(&ctx, &mut chart, 0.0, vec![]);
            let painted = shapes(&ctx, &mut chart, 0.1, vec![]);
            let (plot, map) = (chart.get_rendered_price_rect(), chart.last_price_map);
            let price = |pos: Pos2| map.y_to_price(pos.y);
            painted
                .into_iter()
                .filter_map(|shape| match shape {
                    Shape::LineSegment { points, stroke } if plot.contains(points[0]) => {
                        Some((stroke.color, (price(points[0]) + price(points[1])) / 2.0))
                    }
                    Shape::Circle(circle) if plot.contains(circle.center) => {
                        Some((circle.stroke.color, price(circle.center)))
                    }
                    _ => None,
                })
                .filter(|(color, _)| [up, down, Color32::PLACEHOLDER].contains(color))
                .collect::<Vec<_>>()
        };
        for (kind, closes, expected) in [
            // The thin line 100 to 102 before the bar, which extends it to 104.
            (ChartType::Kagi, &[100.0, 102.0, 104.0], vec![(down, 103.0)]),
            // 102 is below 104 by more than the reversal of 1: a thin line from the joint at 104.
            (
                ChartType::Kagi,
                &[100.0, 104.0, 102.0],
                vec![(down, 104.0), (down, 103.0)],
            ),
            // Boxes of 1 from 100: the bar adds the X boxes at 103 and 104, two strokes each.
            (
                ChartType::PointAndFigure,
                &[100.0, 102.0, 104.0],
                vec![(up, 103.0), (up, 103.0), (up, 104.0), (up, 104.0)],
            ),
            // 104 - 100 = 4 boxes, at least the reversal of 3: a new O column from 103 to 100.
            (
                ChartType::PointAndFigure,
                &[100.0, 104.0, 100.0],
                vec![(down, 103.0), (down, 102.0), (down, 101.0), (down, 100.0)],
            ),
        ] {
            let painted = forming(kind, closes, false);
            assert_eq!(
                painted.len(),
                expected.len(),
                "{kind:?} {closes:?}: {painted:?}"
            );
            for ((color, price), (expected_color, expected_price)) in painted.iter().zip(&expected)
            {
                assert_eq!(color, expected_color, "{kind:?} {closes:?}");
                assert!(
                    (price - expected_price).abs() < 1e-6,
                    "{kind:?} {closes:?}: {price}"
                );
            }
            let mut closed = closes.to_vec();
            closed.push(closes[2]);
            assert_eq!(forming(kind, &closed, false), [], "{kind:?} {closed:?}");
            assert_eq!(forming(kind, closes, true), [], "{kind:?} {closes:?} saved");
        }
    }

    #[test]
    fn kagi_paints_each_part_of_a_line_with_its_own_thickness() {
        use KagiThickness::{Thick, Thin};
        // On a 100..110 axis spanning 100 points, price p maps to y = 10 * (110 - p).
        let ctx = egui::Context::default();
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(100.0, 110.0),
            0.0,
            100.0,
            false,
        );
        let line = |start_price, end_price, thickness, crossing| KagiLine {
            ts: chrono::Utc::now(),
            start_price,
            end_price,
            thickness,
            crossing,
        };
        let style = KagiStyle {
            thick_width: 4.0,
            thin_width: 1.0,
            ..Default::default()
        };
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            render_kagi(
                ui.painter(),
                &[
                    line(102.0, 105.0, Thin, None),
                    line(105.0, 103.0, Thin, None),
                    line(103.0, 107.0, Thick, Some(105.0)),
                ],
                &map,
                style,
                Color32::GREEN,
                Color32::RED,
                |i| 10.0 * i as f32,
                None,
            );
        });
        let segments: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::LineSegment { points, stroke } => Some((*points, stroke.width)),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        let p = Pos2::new;
        assert_eq!(
            segments,
            [
                ([p(0.0, 80.0), p(0.0, 50.0)], 1.0),
                ([p(0.0, 50.0), p(10.0, 50.0)], 1.0),
                ([p(10.0, 50.0), p(10.0, 70.0)], 1.0),
                ([p(10.0, 70.0), p(20.0, 70.0)], 1.0),
                ([p(20.0, 70.0), p(20.0, 50.0)], 1.0),
                ([p(20.0, 50.0), p(20.0, 30.0)], 4.0),
            ]
        );
    }
}
