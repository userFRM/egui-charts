//! Candlestick-family chart renderers
//!
//! Includes: Candlestick, OHLC Bars, Hollow Candles, Volume Candles, Columns

use super::helpers::{OhlcYCoords, body_rect, prev_close, push_body, push_wicks};
use super::volume::render_volume_bars;
use crate::chart::rendering::{self, BarRenderParams, RenderContext, StyleColors};
use crate::model::{Bar, BarsStyle, CandlesStyle, HollowStyle, PriceSource, VolumeCandlesStyle};
use crate::scales::PriceMap;
use crate::tokens::DESIGN_TOKENS;
use egui::{Color32, Pos2, Rect, Stroke};

/// The border width of hollow and volume candles: an added series' positive width, otherwise the
/// design's. The main series paints them with a width of zero.
fn border_width(colors: &StyleColors) -> f32 {
    if colors.candle_border_width.is_finite() && colors.has_border() {
        colors.candle_border_width
    } else {
        DESIGN_TOKENS.stroke.medium
    }
}

pub(super) fn render_candles(
    price_ctx: &RenderContext,
    volume_ctx: &RenderContext,
    price_scale: &PriceMap,
    colors: &StyleColors,
    visible_data: &[Bar],
    full_data: &[Bar],
    start_idx: usize,
    bar_width: f32,
    wick_width: f32,
    show_volume: bool,
    max_volume: f64,
    volume_width: f32,
    chart_rect_min_x: f32,
    idx_to_coord: impl Fn(usize, f32) -> f32,
    style: &CandlesStyle,
    forming: bool,
) {
    // The bar in progress, the newest valued one in view, takes the forming colours.
    let forming_at = forming
        .then(|| visible_data.iter().rposition(|bar| !bar.is_whitespace()))
        .flatten();
    let forming_colors = StyleColors {
        bullish: crate::model::or_candle(style.forming_up, colors.bullish),
        bearish: crate::model::or_candle(style.forming_down, colors.bearish),
        bullish_border: Some(crate::model::or_candle(
            style.forming_border_up,
            colors.border_color(true),
        )),
        bearish_border: Some(crate::model::or_candle(
            style.forming_border_down,
            colors.border_color(false),
        )),
        ..*colors
    };
    for (i, bar) in visible_data.iter().enumerate() {
        let x = idx_to_coord(start_idx + i, chart_rect_min_x);
        let params = BarRenderParams::new(x, bar_width, wick_width);
        let rising = if style.color_by_previous_close {
            !bar.is_whitespace() && bar.close >= prev_close(full_data, start_idx + i)
        } else {
            bar.close >= bar.open
        };
        let colors = if Some(i) == forming_at {
            &forming_colors
        } else {
            colors
        };
        rendering::render_candle(price_ctx, bar, rising, price_scale, colors, &params, style);
    }
    if show_volume {
        render_volume_bars(
            volume_ctx,
            visible_data,
            start_idx,
            max_volume,
            volume_width,
            colors,
            chart_rect_min_x,
            idx_to_coord,
        );
    }
}

pub(super) fn render_ohlc_bars(
    price_ctx: &RenderContext,
    volume_ctx: &RenderContext,
    price_scale: &PriceMap,
    colors: &StyleColors,
    visible_data: &[Bar],
    full_data: &[Bar],
    start_idx: usize,
    bar_width: f32,
    wick_width: f32,
    show_volume: bool,
    max_volume: f64,
    volume_width: f32,
    chart_rect_min_x: f32,
    idx_to_coord: impl Fn(usize, f32) -> f32,
    style: &BarsStyle,
) {
    for (i, bar) in visible_data.iter().enumerate() {
        let x = idx_to_coord(start_idx + i, chart_rect_min_x);
        let params = BarRenderParams::new(x, bar_width, wick_width);
        let rising = if style.color_by_previous_close {
            !bar.is_whitespace() && bar.close >= prev_close(full_data, start_idx + i)
        } else {
            bar.close >= bar.open
        };
        rendering::render_ohlc_bar(price_ctx, bar, rising, price_scale, colors, &params, style);
    }
    if show_volume {
        render_volume_bars(
            volume_ctx,
            visible_data,
            start_idx,
            max_volume,
            volume_width,
            colors,
            chart_rect_min_x,
            idx_to_coord,
        );
    }
}

/// Hollow candles: coloured by the close versus the previous close, hollow when the close is above
/// the open and filled otherwise. Body, border and wick have their own visibility and colours. A
/// bar's own colours replace them, its body colour also standing in for a border or wick it leaves
/// unset.
pub(super) fn render_hollow_candles(
    price_ctx: &RenderContext,
    volume_ctx: &RenderContext,
    price_scale: &PriceMap,
    colors: &StyleColors,
    visible_data: &[Bar],
    full_data: &[Bar],
    start_idx: usize,
    bar_width: f32,
    wick_width: f32,
    show_volume: bool,
    max_volume: f64,
    volume_width: f32,
    chart_rect_min_x: f32,
    idx_to_coord: impl Fn(usize, f32) -> f32,
    style: &HollowStyle,
) {
    let coords = *price_scale;
    let border_width = border_width(colors);
    // At most two wicks, a fill and a border per bar, under one paint list lock.
    let mut shapes = Vec::with_capacity(4 * visible_data.len());

    for (i, bar) in visible_data.iter().enumerate() {
        if bar.is_whitespace() {
            continue;
        }
        let g = start_idx + i;
        let x = idx_to_coord(g, chart_rect_min_x);
        let (body, border, wick) = if bar.close >= prev_close(full_data, g) {
            (style.body_up, style.border_up, style.wick_up)
        } else {
            (style.body_down, style.border_down, style.wick_down)
        };
        let own = bar.colors.as_deref();
        let own_body = own.and_then(|own| own.color);
        let body = own_body.unwrap_or(body);
        let border = own
            .and_then(|own| own.border)
            .or(own_body)
            .unwrap_or(border);
        let wick = own.and_then(|own| own.wick).or(own_body).unwrap_or(wick);
        let y = OhlcYCoords::from_bar(bar, &coords);

        if style.wick_visible {
            push_wicks(&mut shapes, x, &y, Stroke::new(wick_width, wick));
        }
        let fill = (style.body_visible && bar.close <= bar.open).then_some(body);
        let border = style
            .border_visible
            .then(|| Stroke::new(border_width, border));
        push_body(&mut shapes, body_rect(x, bar_width, &y), fill, border);
    }
    price_ctx.painter.extend(shapes);

    if show_volume {
        render_volume_bars(
            volume_ctx,
            visible_data,
            start_idx,
            max_volume,
            volume_width,
            colors,
            chart_rect_min_x,
            idx_to_coord,
        );
    }
}

/// Columns: one solid column per bar from the pane bottom, or from `base` when set, to the `source`
/// price, coloured by the close against the previous close, or against the column's own open while
/// `by_previous_close` is off, whatever the source. Columns are at least one pixel tall.
pub(super) fn render_columns(
    price_ctx: &RenderContext,
    volume_ctx: &RenderContext,
    price_scale: &PriceMap,
    colors: &StyleColors,
    visible_data: &[Bar],
    full_data: &[Bar],
    start_idx: usize,
    bar_width: f32,
    show_volume: bool,
    max_volume: f64,
    volume_width: f32,
    chart_rect_min_x: f32,
    idx_to_coord: impl Fn(usize, f32) -> f32,
    bullish_color: Color32,
    bearish_color: Color32,
    base: Option<f64>,
    source: PriceSource,
    by_previous_close: bool,
) {
    let bottom = price_ctx.rect.max.y;
    let base_y = base.map(|price| price_scale.price_to_y(price));
    for (i, bar) in visible_data.iter().enumerate() {
        if bar.is_whitespace() {
            continue;
        }
        let g = start_idx + i;
        let x = idx_to_coord(g, chart_rect_min_x);
        let reference = if by_previous_close {
            prev_close(full_data, g)
        } else {
            bar.open
        };
        let color =
            bar.colors
                .as_ref()
                .and_then(|own| own.color)
                .unwrap_or(if bar.close >= reference {
                    bullish_color
                } else {
                    bearish_color
                });
        let value = source.compute(bar.open, bar.high, bar.low, bar.close);
        let value = price_scale.price_to_y(value);
        let (top, bottom) = match base_y {
            None => (value.min(bottom - 1.0), bottom),
            Some(base) if value <= base => (value.min(base - 1.0), base),
            Some(base) => (base, value.max(base + 1.0)),
        };
        let rect = Rect::from_min_max(
            Pos2::new(x - bar_width / 2.0, top),
            Pos2::new(x + bar_width / 2.0, bottom),
        );
        price_ctx.painter.rect_filled(rect, 0.0, color);
    }

    if show_volume {
        render_volume_bars(
            volume_ctx,
            visible_data,
            start_idx,
            max_volume,
            volume_width,
            colors,
            chart_rect_min_x,
            &idx_to_coord,
        );
    }
}

/// Volume candles: body width proportional to the bar's share of `max_volume`, the largest
/// visible volume. Body, border and wick have their own visibility and colours. A bar's own colours
/// replace them, its body colour also standing in for a border or wick it leaves unset.
pub(super) fn render_volume_candles(
    price_ctx: &RenderContext,
    volume_ctx: &RenderContext,
    price_scale: &PriceMap,
    colors: &StyleColors,
    visible_data: &[Bar],
    full_data: &[Bar],
    start_idx: usize,
    base_bar_width: f32,
    wick_width: f32,
    max_volume: f64,
    chart_rect_min_x: f32,
    idx_to_coord: impl Fn(usize, f32) -> f32,
    style: &VolumeCandlesStyle,
) {
    let coords = *price_scale;
    let border_width = border_width(colors);
    // At most two wicks, a fill and a border per bar, under one paint list lock.
    let mut shapes = Vec::with_capacity(4 * visible_data.len());

    for (i, bar) in visible_data.iter().enumerate() {
        if bar.is_whitespace() {
            continue;
        }
        let g = start_idx + i;
        let x = idx_to_coord(g, chart_rect_min_x);
        let rising = if style.color_by_previous_close {
            bar.close >= prev_close(full_data, g)
        } else {
            bar.close >= bar.open
        };
        let (body, border, wick) = if rising {
            (style.body_up, style.border_up, style.wick_up)
        } else {
            (style.body_down, style.border_down, style.wick_down)
        };
        let own = bar.colors.as_deref();
        let own_body = own.and_then(|own| own.color);
        let body = own_body.unwrap_or(body);
        let border = own
            .and_then(|own| own.border)
            .or(own_body)
            .unwrap_or(border);
        let wick = own.and_then(|own| own.wick).or(own_body).unwrap_or(wick);
        let y = OhlcYCoords::from_bar(bar, &coords);

        // A zero or missing volume leaves a body as thin as the wick; without any visible
        // volume every body keeps the full bar width.
        let volume_ratio = if max_volume.is_finite() && max_volume > 0.0 {
            let volume = if bar.volume.is_finite() {
                bar.volume
            } else {
                0.0
            };
            (volume / max_volume).clamp(0.0, 1.0) as f32
        } else {
            1.0
        };
        let bar_width = (base_bar_width * volume_ratio).max(wick_width);

        if style.wick_visible {
            push_wicks(&mut shapes, x, &y, Stroke::new(wick_width, wick));
        }
        let fill = style.body_visible.then_some(body);
        let border = style
            .border_visible
            .then(|| Stroke::new(border_width, border));
        push_body(&mut shapes, body_rect(x, bar_width, &y), fill, border);
    }
    price_ctx.painter.extend(shapes);

    // Volume candles don't show separate volume bars
    let _ = volume_ctx;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BarColors;
    use crate::scales::{PriceRange, PriceTransform};
    use egui::{Context, LayerId, Painter, Shape, vec2};

    /// On a 0..100 price pane 100 points tall, a close of 80 rises from the base and a close of
    /// 20 falls from it; without a base both rise from the pane bottom.
    #[test]
    fn columns_rise_and_fall_from_their_base() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let bars: Vec<_> = [80.0, 20.0]
            .map(|close| {
                Bar::new(
                    chrono::DateTime::UNIX_EPOCH,
                    close,
                    close,
                    close,
                    close,
                    0.0,
                )
            })
            .into();
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        for (base, spans) in [
            (None, [(20.0, 100.0), (80.0, 100.0)]),
            (Some(50.0), [(20.0, 50.0), (50.0, 80.0)]),
        ] {
            let ctx = Context::default();
            let output = ctx.run_ui(Default::default(), |_| {
                let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
                let context = RenderContext::new(&painter, rect);
                render_columns(
                    &context,
                    &context,
                    &map,
                    &colors,
                    &bars,
                    &bars,
                    0,
                    10.0,
                    false,
                    0.0,
                    0.0,
                    0.0,
                    |i, _| 25.0 + i as f32 * 50.0,
                    Color32::GREEN,
                    Color32::RED,
                    base,
                    PriceSource::Close,
                    true,
                );
            });
            let columns: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(column) => Some((column.rect.top(), column.rect.bottom())),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(columns, spans);
        }
    }

    /// A close of 105 after 110 falls against the previous close but rises against its open of
    /// 100. Equality rises under either rule, including the first column with no prior close.
    #[test]
    fn columns_compare_their_close_with_the_previous_close_or_their_open() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(150.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(90.0, 120.0),
            0.0,
            100.0,
            false,
        );
        let time = chrono::DateTime::UNIX_EPOCH;
        let bars = [
            Bar::new(time, 100.0, 112.0, 98.0, 110.0, 0.0),
            Bar::new(time, 100.0, 106.0, 99.0, 105.0, 0.0),
            Bar::new(time, 105.0, 107.0, 101.0, 105.0, 0.0),
        ];
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        for (by_previous_close, expected) in [
            (true, [Color32::GREEN, Color32::RED, Color32::GREEN]),
            (false, [Color32::GREEN; 3]),
        ] {
            let ctx = Context::default();
            let output = ctx.run_ui(Default::default(), |_| {
                let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
                let context = RenderContext::new(&painter, rect);
                render_columns(
                    &context,
                    &context,
                    &map,
                    &colors,
                    &bars,
                    &bars,
                    0,
                    10.0,
                    false,
                    0.0,
                    0.0,
                    0.0,
                    |i, _| 25.0 + i as f32 * 50.0,
                    Color32::GREEN,
                    Color32::RED,
                    None,
                    PriceSource::Close,
                    by_previous_close,
                );
            });
            let fills: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(column) => Some(column.fill),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(fills, expected, "previous close {by_previous_close}");
        }
    }

    /// The second candle closes at 25 below its open of 30, but above the first close of 20:
    /// it falls by its own open and rises against the previous close. Hidden parts draw nothing.
    #[test]
    fn candles_draw_their_visible_parts_in_the_chosen_direction() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let time = chrono::DateTime::UNIX_EPOCH;
        let bars = [
            Bar::new(time, 10.0, 22.0, 8.0, 20.0, 0.0),
            Bar::new(time, 30.0, 32.0, 24.0, 25.0, 0.0),
        ];
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        let (up, down) = (Color32::GREEN, Color32::RED);
        let shown = CandlesStyle::default();
        for (style, bodies, wicks) in [
            (shown, vec![up, down], vec![up, down]),
            (
                CandlesStyle {
                    color_by_previous_close: true,
                    ..shown
                },
                vec![up, up],
                vec![up, up],
            ),
            (
                CandlesStyle {
                    body_visible: false,
                    ..shown
                },
                vec![],
                vec![up, down],
            ),
            (
                CandlesStyle {
                    wick_visible: false,
                    ..shown
                },
                vec![up, down],
                vec![],
            ),
        ] {
            let ctx = Context::default();
            let output = ctx.run_ui(Default::default(), |_| {
                let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
                let context = RenderContext::new(&painter, rect);
                render_candles(
                    &context,
                    &context,
                    &map,
                    &colors,
                    &bars,
                    &bars,
                    0,
                    10.0,
                    1.0,
                    false,
                    0.0,
                    0.0,
                    0.0,
                    |i, _| 25.0 + i as f32 * 50.0,
                    &style,
                    false,
                );
            });
            let (mut drawn_bodies, mut drawn_wicks) = (vec![], vec![]);
            for shape in &output.shapes {
                match &shape.shape {
                    Shape::Rect(body) => drawn_bodies.push(body.fill),
                    Shape::LineSegment { stroke, .. } => drawn_wicks.push(stroke.color),
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            assert_eq!((drawn_bodies, drawn_wicks), (bodies, wicks), "{style:?}");
        }
    }

    /// Volumes 0, 1 and 10 under a largest visible volume of 10 draw bodies 1 (the wick),
    /// 2 and 20 points wide out of 20; a larger visible maximum narrows them, and without
    /// any visible volume every body keeps the full width.
    #[test]
    fn volume_candle_bodies_scale_with_their_share_of_the_largest_volume() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        for (volumes, max_volume, widths) in [
            ([0.0, 1.0, 10.0], 10.0, [1.0, 2.0, 20.0]),
            ([0.0, 1.0, 10.0], 20.0, [1.0, 1.0, 10.0]),
            ([f64::NAN, 5.0, 10.0], 10.0, [1.0, 10.0, 20.0]),
            ([0.0, 0.0, 0.0], 0.0, [20.0, 20.0, 20.0]),
        ] {
            let bars = volumes.map(|volume| {
                Bar::new(chrono::DateTime::UNIX_EPOCH, 40.0, 60.0, 30.0, 50.0, volume)
            });
            let ctx = Context::default();
            let output = ctx.run_ui(Default::default(), |_| {
                let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
                let context = RenderContext::new(&painter, rect);
                render_volume_candles(
                    &context,
                    &context,
                    &map,
                    &colors,
                    &bars,
                    &bars,
                    0,
                    20.0,
                    1.0,
                    max_volume,
                    0.0,
                    |i, _| 25.0 + i as f32 * 50.0,
                    &VolumeCandlesStyle::default(),
                );
            });
            let drawn: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(body) => Some(body.rect.width()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(drawn, widths, "{volumes:?} / {max_volume}");
        }
    }

    /// A bar's own border and wick colours replace the style's on hollow candles, and its own
    /// body colour stands in for whichever of the two it does not set.
    #[test]
    fn hollow_candles_take_per_bar_border_and_wick_colours() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        let style = HollowStyle::default();
        let (body, border, wick) = (
            Color32::from_rgb(7, 8, 9),
            Color32::from_rgb(3, 4, 102),
            Color32::from_rgb(105, 106, 6),
        );
        let hollow = Color32::TRANSPARENT;
        for (own, rects, wicks) in [
            (
                BarColors {
                    border: Some(border),
                    wick: Some(wick),
                    ..Default::default()
                },
                [(hollow, border), (style.body_down, border)],
                [wick; 4],
            ),
            // A fill and border of one colour paint as the fill alone.
            (
                BarColors {
                    color: Some(body),
                    ..Default::default()
                },
                [(hollow, body), (body, hollow)],
                [body; 4],
            ),
            (
                BarColors {
                    color: Some(body),
                    wick: Some(wick),
                    ..Default::default()
                },
                [(hollow, body), (body, hollow)],
                [wick; 4],
            ),
            (
                BarColors {
                    color: Some(body),
                    border: Some(border),
                    ..Default::default()
                },
                [(hollow, border), (body, border)],
                [body; 4],
            ),
        ] {
            // Rising and hollow, then falling and filled below the first close; both have two
            // wicks.
            let mut bars = [
                Bar::new(chrono::DateTime::UNIX_EPOCH, 10.0, 22.0, 8.0, 20.0, 0.0),
                Bar::new(chrono::DateTime::UNIX_EPOCH, 30.0, 32.0, 14.0, 16.0, 0.0),
            ];
            for bar in &mut bars {
                bar.colors = Some(Box::new(own.clone()));
            }
            let ctx = Context::default();
            let output = ctx.run_ui(Default::default(), |_| {
                let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
                let context = RenderContext::new(&painter, rect);
                render_hollow_candles(
                    &context,
                    &context,
                    &map,
                    &colors,
                    &bars,
                    &bars,
                    0,
                    10.0,
                    1.0,
                    false,
                    0.0,
                    0.0,
                    0.0,
                    |i, _| 25.0 + i as f32 * 50.0,
                    &style,
                );
            });
            let (mut painted_rects, mut painted_wicks) = (vec![], vec![]);
            for shape in &output.shapes {
                match &shape.shape {
                    Shape::Rect(body) => painted_rects.push((body.fill, body.stroke.color)),
                    Shape::LineSegment { stroke, .. } => painted_wicks.push(stroke.color),
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            assert_eq!(painted_rects, rects, "{own:?}");
            assert_eq!(painted_wicks, wicks, "{own:?}");
        }
    }

    /// A bar's own body colour fills its volume candle and colours a border and wicks it leaves
    /// unset; its own border and wick colours replace the style's. A bar without colours of its
    /// own keeps the style's, and an opaque border in the colour of its fill paints as the fill
    /// alone.
    #[test]
    fn volume_candles_take_per_bar_colours() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 100.0));
        let map = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 40.0),
            0.0,
            100.0,
            false,
        );
        let colors = StyleColors {
            bullish: Color32::GREEN,
            bearish: Color32::RED,
            text: Color32::WHITE,
            bullish_border: None,
            bearish_border: None,
            bullish_wick: None,
            bearish_wick: None,
            candle_border_width: 0.0,
        };
        let (own, border, wick) = (
            Color32::from_rgb(1, 100, 2),
            Color32::from_rgb(3, 4, 102),
            Color32::from_rgb(105, 106, 6),
        );
        let style = VolumeCandlesStyle::default();
        let time = chrono::DateTime::UNIX_EPOCH;
        let mut bars = [
            Bar::new(time, 10.0, 22.0, 8.0, 20.0, 10.0),
            Bar::new(time, 30.0, 32.0, 14.0, 16.0, 10.0),
            Bar::new(time, 10.0, 22.0, 8.0, 20.0, 10.0),
        ];
        bars[0].colors = Some(Box::new(BarColors {
            color: Some(own),
            ..Default::default()
        }));
        bars[1].colors = Some(Box::new(BarColors {
            border: Some(border),
            wick: Some(wick),
            ..Default::default()
        }));
        let ctx = Context::default();
        let output = ctx.run_ui(Default::default(), |_| {
            let painter = Painter::new(ctx.clone(), LayerId::background(), rect);
            let context = RenderContext::new(&painter, rect);
            render_volume_candles(
                &context,
                &context,
                &map,
                &colors,
                &bars,
                &bars,
                0,
                20.0,
                1.0,
                10.0,
                0.0,
                |i, _| 25.0 + i as f32 * 50.0,
                &style,
            );
        });
        let (mut bodies, mut wicks) = (vec![], vec![]);
        for shape in &output.shapes {
            match &shape.shape {
                Shape::Rect(body) => bodies.push((body.fill, body.stroke.color)),
                Shape::LineSegment { stroke, .. } => wicks.push(stroke.color),
                _ => {}
            }
        }
        output.drop_without_applying_deltas();
        let none = Color32::TRANSPARENT;
        assert_eq!(
            bodies,
            [
                (own, none),
                (style.body_down, border),
                (style.body_up, none)
            ]
        );
        assert_eq!(wicks, [own, own, wick, wick, style.wick_up, style.wick_up]);
    }
}
