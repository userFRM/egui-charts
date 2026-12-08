//! Mapped study geometry shared by painting and hit testing.

use crate::studies::{StudyCandle, StudySegment, StudyZone};

/// Per-bar colour at a displayed value, excluding a fully transparent connecting segment.
/// With no displayed bar (a latest output displaced before the history), read the latest source.
pub(crate) fn plot_value_color(
    study: &dyn crate::studies::Indicator,
    line: usize,
    bar: Option<usize>,
) -> Option<egui::Color32> {
    let source = match bar {
        Some(bar) => study.plot_source_bar(line, bar)?,
        None => study.values().len().checked_sub(1)?,
    };
    // Zero alpha can also encode a visible additive colour.
    study
        .plot_color(line, source)
        .filter(|color| *color != egui::Color32::TRANSPARENT)
}

/// Horizontal line at each enabled output's latest value and enabled pane guide, across the
/// clip rect. A missing latest value, a hidden output or a bar-colouring plot draws none.
pub(crate) fn paint_price_lines(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
) {
    if !study.is_visible() {
        return;
    }
    let Some(bar) = study.values().len().checked_sub(1) else {
        return;
    };
    let rect = painter.clip_rect();
    let paint = |value, color| {
        let y = price.price_to_y(value);
        if !y.is_finite() || !rect.y_range().contains(y) || color == egui::Color32::TRANSPARENT {
            return;
        }
        crate::painting::dashed_line::draw_dashed_line(
            painter,
            egui::pos2(rect.left(), y),
            egui::pos2(rect.right(), y),
            egui::Stroke::new(1.0, color),
            1.0,
            3.0,
        );
    };
    for line in 0..study.line_count() {
        let style = study.plot_style(line);
        if !style.visible
            || !study.plot_price_line(line)
            || matches!(
                style.plot_type,
                crate::studies::PlotType::BarColor | crate::studies::PlotType::BackgroundColor
            )
        {
            continue;
        }
        // A pivot's confirmation delay can span missing bars, so use its actual displayed bar.
        let shown = study.plot_display_bar(line, bar);
        let value = shown.map_or_else(
            || study.values().value(line, bar),
            |shown| study.plot_value(line, shown),
        );
        let Some(value) = value else {
            continue;
        };
        let color = plot_value_color(study, line, shown).unwrap_or(style.color);
        paint(value, color);
    }
    for (index, (value, ..)) in study.pane().levels.into_iter().enumerate() {
        if let Some(color) = study.level_price_line(index) {
            paint(value, color);
        }
    }
}

/// Reference levels and the band between them for a study drawn over the main series, which
/// has no pane of its own to show them.
pub(crate) fn paint_overlay_levels(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
) {
    let pane = study.pane();
    let rect = painter.clip_rect();
    if pane.fill_between_levels {
        let indices = study.level_fill_indices();
        let levels = pane
            .levels
            .iter()
            .enumerate()
            .filter(|(index, _)| indices.is_none_or(|indices| indices.contains(index)))
            .map(|(_, level)| level.0);
        let lower = levels.clone().fold(f64::INFINITY, f64::min);
        let upper = levels.fold(f64::NEG_INFINITY, f64::max);
        let (a, b) = (price.price_to_y(lower), price.price_to_y(upper));
        if lower < upper && a.is_finite() && b.is_finite() {
            painter.rect_filled(
                egui::Rect::from_two_pos(egui::pos2(rect.left(), a), egui::pos2(rect.right(), b)),
                0.0,
                study.level_fill_color(),
            );
        }
    }
    for (index, (value, color, _)) in pane.levels.into_iter().enumerate() {
        let y = price.price_to_y(value);
        if !y.is_finite() || color == egui::Color32::TRANSPARENT || !rect.y_range().contains(y) {
            continue;
        }
        let points = [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)];
        let (pattern, width) = study.level_stroke(index, value);
        let stroke = egui::Stroke::new(width, color);
        let dashes = if pane.fill_between_levels
            || matches!(
                pattern,
                crate::model::LineStyle::Dotted | crate::model::LineStyle::SparseDotted
            ) {
            pattern.hairline_pattern()
        } else {
            pattern.dash_pattern()
        };
        if let Some((dash, gap)) = dashes {
            crate::painting::dashed_line::draw_dashed_line(
                painter, points[0], points[1], stroke, dash, gap,
            );
        } else {
            painter.line_segment(points, stroke);
        }
    }
}

pub(crate) fn zone_rect(
    zone: &StudyZone,
    whole_bars: bool,
    coords: &crate::chart::coords::ChartMapping,
    price_to_y: impl Fn(f64) -> f32,
) -> Option<egui::Rect> {
    let last = zone
        .bars
        .end
        .checked_sub(1)
        .filter(|&l| l >= zone.bars.start)?;
    let half = if whole_bars {
        coords.bar_spacing * 0.5
    } else {
        0.0
    };
    let rect = egui::Rect::from_two_pos(
        egui::pos2(
            coords.idx_to_x(zone.bars.start) - half,
            price_to_y(zone.top),
        ),
        egui::pos2(coords.idx_to_x(last) + half, price_to_y(zone.bottom)),
    );
    (rect.min.is_finite() && rect.max.is_finite()).then_some(rect)
}

pub(crate) fn candle_geometry(
    candle: &StudyCandle,
    boxed: Option<[f64; 2]>,
    coords: &crate::chart::coords::ChartMapping,
    bar_spacing: f32,
    price_to_y: impl Fn(f64) -> f32,
) -> Option<(egui::Rect, Option<[egui::Pos2; 2]>)> {
    use egui::{Pos2, Rect};
    if candle.bars.is_empty() {
        return None;
    }
    let half = bar_spacing * 0.5;
    let inset = (bar_spacing * 0.1).min(2.0);
    let left = coords.idx_to_x(candle.bars.start) - half + inset;
    let right = coords.idx_to_x(candle.bars.end - 1) + half - inset;
    let x = (left + right) * 0.5;
    let [upper, lower] = boxed.unwrap_or([candle.bar.open, candle.bar.close]);
    let (open, close) = (price_to_y(upper), price_to_y(lower));
    let wick = boxed.is_none().then(|| {
        [
            Pos2::new(x, price_to_y(candle.bar.high)),
            Pos2::new(x, price_to_y(candle.bar.low)),
        ]
    });
    if ![left, right, open, close].iter().all(|v| v.is_finite())
        || wick.is_some_and(|w| !w[0].is_finite() || !w[1].is_finite())
    {
        return None;
    }
    let top = open.min(close);
    let body = Rect::from_min_max(
        Pos2::new(left, top),
        Pos2::new(right, open.max(close).max(top + 1.0)),
    );
    Some((body, wick))
}

pub(crate) fn paint_candles(
    context: &crate::chart::rendering::RenderContext,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
    coords: &crate::chart::coords::ChartMapping,
) {
    let painter = context.painter.with_clip_rect(context.rect);
    let bar_spacing = coords.bar_spacing_for_width();
    let candles = study.candles();
    let solid = study.solid_candles();
    let fills: Vec<Option<egui::Color32>> = (0..study.line_count())
        .map(|plot| {
            let variant = study.candle_fill_variant(plot)?;
            study
                .plot_variants(plot)
                .get(variant)
                .map(|state| state.color)
        })
        .collect();
    let start = candles
        .partition_point(|c| c.bars.end <= coords.x_to_idx(context.rect.left()).saturating_sub(1));
    for (index, candle) in candles.iter().enumerate().skip(start) {
        if coords.idx_to_x(candle.bars.start) - bar_spacing * 0.5 > context.rect.right() {
            break;
        }
        let style = study.plot_style(candle.plot);
        if !style.visible {
            continue;
        }
        let color = study.candle_color(index).unwrap_or(style.color);
        if let Some((body, wick)) =
            candle_geometry(candle, study.candle_box(index), coords, bar_spacing, |p| {
                price.price_to_y(p)
            })
        {
            if solid {
                painter.rect_filled(body, 0.0, color);
                continue;
            }
            let stroke = egui::Stroke::new(style.width, color);
            if let Some(wick) = wick {
                painter.line_segment(wick, stroke);
            }
            painter.rect(
                body,
                0.0,
                fills
                    .get(candle.plot)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| color.gamma_multiply_u8(77)),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }
}

pub(crate) fn paint_zones(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
    coords: &crate::chart::coords::ChartMapping,
) {
    let zones = study.zones();
    if zones.is_empty() {
        return;
    }
    let fills: Vec<Option<egui::Color32>> = (0..study.line_count())
        .map(|plot| {
            let variant = study.zone_fill_variant(plot)?;
            study
                .plot_variants(plot)
                .get(variant)
                .map(|state| state.color)
        })
        .collect();
    let clip = painter.clip_rect();
    let whole_bars = study.zones_cover_whole_bars();
    let outlined = study.zones_outlined();
    for zone in zones {
        let style = study.plot_style(zone.plot);
        let Some(rect) = zone_rect(zone, whole_bars, coords, |p| price.price_to_y(p))
            .filter(|rect| style.visible && rect.intersects(clip.expand(style.width)))
        else {
            continue;
        };
        // A plot without width tints its zones: its colour fills them as it is, without edges. A
        // tint of no height shows nothing.
        if style.width <= 0.0 {
            if rect.is_positive() {
                painter.rect_filled(rect, 0.0, style.color);
            }
            continue;
        }
        let fill = fills
            .get(zone.plot)
            .copied()
            .flatten()
            .unwrap_or_else(|| style.color.gamma_multiply(0.15));
        painter.rect_filled(rect, 0.0, fill);
        let line = crate::studies::PlotStyle {
            plot_type: crate::studies::PlotType::Line,
            ..style
        };
        // An outlined zone of no height or width is one line, drawn once.
        let (wide, tall) = (rect.width() > 0.0, rect.height() > 0.0);
        let edges = [
            (!outlined || wide, [rect.left_top(), rect.right_top()]),
            (
                !outlined || (wide && tall),
                [rect.left_bottom(), rect.right_bottom()],
            ),
            (outlined && tall, [rect.left_top(), rect.left_bottom()]),
            (
                outlined && wide && tall,
                [rect.right_top(), rect.right_bottom()],
            ),
        ];
        for (_, points) in edges.into_iter().filter(|(drawn, _)| *drawn) {
            if line.pattern == crate::model::LineStyle::Solid {
                // Keep solid edges pixel-aligned as they were in saved charts.
                painter.line_segment(points, egui::Stroke::new(line.width, line.color));
            } else {
                crate::chart::rendering::paint_study_plot(painter, &points, line, f32::NAN);
            }
        }
    }
}

/// Pixels between a label and its point, and how far beyond the plot a label's point may be
/// for its text to still reach in.
const LABEL_GAP: f32 = 4.0;
const LABEL_REACH: f32 = 200.0;

pub(crate) fn paint_labels(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
    coords: &crate::chart::coords::ChartMapping,
) {
    use crate::studies::LabelPlacement;
    use egui::{Align2, vec2};
    let labels = study.labels();
    if labels.is_empty() {
        return;
    }
    let clip = painter.clip_rect();
    let first = coords.x_to_idx(clip.left() - LABEL_REACH);
    let last = coords
        .x_to_idx(clip.right() + LABEL_REACH)
        .saturating_add(1);
    for (index, label) in labels
        .iter()
        .enumerate()
        .skip(labels.partition_point(|label| label.bar < first))
    {
        if label.bar > last {
            break;
        }
        let style = study.plot_style(label.plot);
        let point = egui::pos2(coords.idx_to_x(label.bar), price.price_to_y(label.price));
        if !style.visible || !label.price.is_finite() || !point.is_finite() {
            continue;
        }
        let color = style.color.to_opaque();
        if study.labels_use_plot_background() {
            // The last visible tag at a shared point owns it, including its full background.
            if labels[index + 1..]
                .iter()
                .take_while(|later| later.bar == label.bar)
                .any(|later| later.price == label.price && study.plot_style(later.plot).visible)
            {
                continue;
            }
            let galley = painter.layout_no_wrap(
                label.text.clone(),
                egui::FontId::proportional(11.0),
                egui::Color32::WHITE,
            );
            let size = galley.size() + vec2(8.0, 4.0);
            let rect = egui::Rect::from_min_size(point - vec2(size.x + 5.0, size.y * 0.5), size);
            painter.rect_filled(rect, 2.0, color);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(rect.right() - 1.0, point.y - 4.0),
                    point,
                    egui::pos2(rect.right() - 1.0, point.y + 4.0),
                ],
                color,
                egui::Stroke::NONE,
            ));
            painter.galley(rect.min + vec2(4.0, 2.0), galley, egui::Color32::WHITE);
            continue;
        }
        let galley =
            painter.layout_no_wrap(label.text.clone(), egui::FontId::proportional(11.0), color);
        let (anchor, offset) = match label.placement {
            LabelPlacement::AboveRight => (Align2::LEFT_BOTTOM, vec2(LABEL_GAP, -LABEL_GAP)),
            LabelPlacement::AboveLeft => (Align2::RIGHT_BOTTOM, vec2(-LABEL_GAP, -LABEL_GAP)),
            LabelPlacement::Above => (Align2::CENTER_BOTTOM, vec2(0.0, -LABEL_GAP)),
            LabelPlacement::Below => (Align2::CENTER_TOP, vec2(0.0, LABEL_GAP)),
            LabelPlacement::Left => (Align2::RIGHT_CENTER, vec2(-LABEL_GAP, 0.0)),
            LabelPlacement::Right => (Align2::LEFT_CENTER, vec2(LABEL_GAP, 0.0)),
        };
        let mut rect = anchor.anchor_size(point + offset, galley.size());
        // Every axis tag starts right of the plot, so a label inside it clears them. A label whose
        // point is off the plot stays there, so it is not dragged into view.
        if clip.x_range().contains(point.x) {
            let dx = (clip.right() - rect.right())
                .min(0.0)
                .max(clip.left() - rect.left());
            rect = rect.translate(vec2(dx, 0.0));
        }
        painter.galley(rect.min, galley, color);
    }
}

/// The straight lines that are part of a study's plots, rather than on the main price chart.
pub(crate) fn plot_segments(study: &dyn crate::studies::Indicator) -> &[StudySegment] {
    if study.segments_on_price() {
        &[]
    } else {
        study.price_segments()
    }
}

/// Both ends of a straight line on screen, `None` unless they are finite.
pub(crate) fn segment_points(
    segment: &StudySegment,
    coords: &crate::chart::coords::ChartMapping,
    value_to_y: impl Fn(f64) -> f32,
) -> Option<[egui::Pos2; 2]> {
    let points = [
        (segment.start_bar, segment.start_price),
        (segment.end_bar, segment.end_price),
    ]
    .map(|(bar, price)| egui::pos2(coords.idx_to_x(bar), value_to_y(price)));
    (segment.start_price.is_finite()
        && segment.end_price.is_finite()
        && points.iter().all(|point| point.is_finite()))
    .then_some(points)
}

/// A study's straight lines, in the style of their outputs.
pub(crate) fn paint_price_segments(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
    coords: &crate::chart::coords::ChartMapping,
) {
    let clip = painter.clip_rect();
    for segment in study.price_segments() {
        let style = study.plot_style(segment.plot);
        let Some(points) = segment_points(segment, coords, |value| price.price_to_y(value)) else {
            continue;
        };
        if !style.visible
            || !egui::Rect::from_two_pos(points[0], points[1]).intersects(clip.expand(style.width))
        {
            continue;
        }
        crate::chart::rendering::paint_study_plot(
            painter,
            &points,
            crate::studies::PlotStyle {
                plot_type: crate::studies::PlotType::Line,
                ..style
            },
            f32::NAN,
        );
    }
}

/// Whether the study's drawings stand in for the values of output `line` where they are painted,
/// hit and selected.
#[cfg(feature = "drawings")]
pub(crate) fn drawings_replace_plot(study: &dyn crate::studies::Indicator, line: usize) -> bool {
    study.drawing_replaces_plot(line)
        || (line == 0 && !study.drawings().is_empty() && study.drawings_use_plot_style())
}

/// Anchor and level prices of drawings reaching the visible bars, for all study scales.
#[cfg(feature = "drawings")]
pub(crate) fn mapped_drawings(
    study: &dyn crate::studies::Indicator,
    coords: &crate::chart::coords::ChartMapping,
    price_to_y: impl Fn(f64) -> f32,
) -> Vec<crate::drawings::Drawing> {
    study
        .drawings()
        .iter()
        .enumerate()
        .filter(|(_, drawing)| drawing.visible)
        .filter_map(|(index, drawing)| {
            let style = crate::studies::plots::drawing_style(study, index);
            if style.is_some_and(|style| !style.visible) {
                return None;
            }
            let mut drawing = drawing.clone();
            if let Some(style) = style {
                drawing.color = style.color.to_srgba_unmultiplied();
                drawing.stroke_width = style.width;
                drawing.line_style = style.pattern;
            }
            // A study builds its drawings again on every calculation, so a theme shade would
            // recolour the studies saved before it; they draw the colours their inputs set.
            drawing.theme_shade = false;
            drawing.update_screen_coords(|bar: f32| coords.index_to_x(f64::from(bar)), &price_to_y);
            Some(drawing)
        })
        .collect()
}

#[cfg(feature = "drawings")]
pub(crate) fn paint_drawings(
    context: &crate::chart::rendering::RenderContext,
    study: &dyn crate::studies::Indicator,
    price: &crate::scales::PriceMap,
    coords: &crate::chart::coords::ChartMapping,
) {
    let bar_to_x = |bar: f32| coords.index_to_x(f64::from(bar));
    let price_to_y = |p| price.price_to_y(p);
    let view = crate::drawings::rendering::ChartView {
        price_formatter: None,
        thousands_sep: price.thousands_sep(),
        time_formatter: None,
        bar_seconds: 0,
        instrument: None,
        bars: &[],
        revision: 0,
        bar_to_x: &bar_to_x,
        bar_spacing: coords.bar_spacing,
        price_to_y: &price_to_y,
        y_to_price: &|y| price.y_to_price(y),
        time_axis: false,
        executions: None,
        timeframe: None,
        finer: &[],
    };
    let drawings = mapped_drawings(study, coords, price_to_y);
    let painter = context.painter.with_clip_rect(context.rect);
    let ctx = painter.ctx();
    let pointer = ctx.pointer_hover_pos().filter(|&pos| {
        context.rect.contains(pos) && ctx.layer_id_at(pos) == Some(painter.layer_id())
    });
    let mut hovered = None;
    for drawing in &drawings {
        let start = pointer.filter(|_| drawing.label.is_some()).map(|_| {
            ctx.graphics(|g| {
                g.get(painter.layer_id())
                    .map_or(0, |list| list.next_idx().0)
            })
        });
        drawing.render(&painter, context.rect, &view);
        if let (Some(pos), Some(start)) = (pointer, start) {
            let hit = crate::drawings::services::hit_test(pos, std::slice::from_ref(drawing), "")
                .is_some()
                || ctx.graphics(|g| {
                    g.get(painter.layer_id()).is_some_and(|list| {
                        list.all_entries().skip(start).any(|shape| {
                            crate::drawings::services::hit_test_painted(
                                pos,
                                std::slice::from_ref(shape),
                            )
                        })
                    })
                });
            // Later drawings keep precedence, including their labels above the line.
            if hit {
                hovered = drawing.label.as_deref();
            }
        }
    }
    if let (Some(pos), Some(label)) = (pointer, hovered) {
        // One id per pane, shared with the marks, so egui stacks the tooltips of every study
        // under the pointer instead of painting them over each other.
        egui::Tooltip::always_open(
            ctx.clone(),
            context.painter.layer_id(),
            egui::Id::unique((
                "study-mark",
                context.rect.min.x.to_bits(),
                context.rect.min.y.to_bits(),
            )),
            egui::Rect::from_center_size(pos, egui::Vec2::splat(10.0)),
        )
        .show(|ui| {
            ui.label(label);
        });
    }
}

#[cfg(all(test, feature = "studies"))]
mod tests {
    use super::*;
    use crate::chart::coords::ChartMapping;
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::studies::Indicator;
    use egui::{Pos2, Rect};

    /// Period boundaries hide the connecting segment, and trend reversals move the value to the
    /// other side of the price, but neither hides an enabled latest-value line.
    #[test]
    fn price_line_shows_at_the_latest_value_of_a_period_or_trend() {
        use crate::studies::{
            ConfiguredStudy, IntradayPivotPoints, ParabolicSAR, PivotPoints, PivotTimeframe,
        };
        let start: chrono::DateTime<chrono::Utc> = "2026-01-05T00:00:00Z".parse().unwrap();
        let bars: Vec<_> = (0..49)
            .map(|i| {
                let close = 100.0 + (i / 4) as f64 * 2.0;
                crate::model::Bar::new(
                    start + chrono::TimeDelta::hours(i),
                    close,
                    close + 1.0,
                    close - 1.0,
                    close,
                    1.0,
                )
            })
            .collect();
        // The SAR starts an uptrend on bar 1 at bar 0's low of 99 and stays there on bar 2, since
        // that low caps 99 + 0.02 * (103 - 99). On bar 3 the low of 96 falls through
        // 99 + 0.04 * (105 - 99) = 99.24, and the SAR turns down to the trend's high of 105.
        let sar_bars: Vec<_> = [
            (101.0, 99.0, 100.0),
            (103.0, 101.0, 102.0),
            (105.0, 103.0, 104.0),
            (100.0, 96.0, 97.0),
        ]
        .into_iter()
        .zip(0..)
        .map(|((high, low, close), i)| {
            let time = start + chrono::TimeDelta::hours(i);
            crate::model::Bar::new(time, close, high, low, close, 1.0)
        })
        .collect();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(240.0, 120.0));
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(80.0, 140.0),
            0.0,
            120.0,
            false,
        );
        // Daily P = (111 + 99 + 110) / 3, then (123 + 111 + 122) / 3.
        // Four-hour P = (113 + 111 + 112) / 3, then (115 + 113 + 114) / 3.
        type Case<'a> = (Box<dyn Indicator>, &'a [crate::model::Bar], f64, bool);
        let cases: [Case; 6] = [
            (
                Box::new(
                    PivotPoints::new()
                        .with_timeframe(PivotTimeframe::Daily)
                        .with_daily_bars(false),
                ),
                &bars[..48],
                320.0 / 3.0,
                false,
            ),
            (
                Box::new(
                    PivotPoints::new()
                        .with_timeframe(PivotTimeframe::Daily)
                        .with_daily_bars(false),
                ),
                &bars[..49],
                356.0 / 3.0,
                true,
            ),
            (
                Box::new(IntradayPivotPoints::new(240)),
                &bars[..32],
                112.0,
                false,
            ),
            (
                Box::new(IntradayPivotPoints::new(240)),
                &bars[..33],
                114.0,
                true,
            ),
            (
                Box::new(ParabolicSAR::default()),
                &sar_bars[..3],
                99.0,
                false,
            ),
            (
                Box::new(ParabolicSAR::default()),
                &sar_bars[..4],
                105.0,
                false,
            ),
        ];
        for (study, data, expected, boundary) in cases {
            let count = data.len();
            let mut study = ConfiguredStudy::new(study);
            study.set_timeframe(crate::model::Timeframe::Hour1);
            let mut settings = study.settings();
            settings.price_line_plots = vec![0];
            study.apply_settings(&[], settings).unwrap();
            study.calculate(data);
            assert!((study.values().value(0, count - 1).unwrap() - expected).abs() < 1e-10);
            assert_eq!(
                study.plot_color(0, count - 1),
                boundary.then_some(egui::Color32::TRANSPARENT),
            );
            let color = study.plot_style(0).color;
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_price_lines(&ui.painter().with_clip_rect(rect), &study, &price);
            });
            let lines: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh)
                        if !mesh.vertices.is_empty()
                            && mesh.vertices.iter().all(|vertex| vertex.color == color) =>
                    {
                        let bounds = mesh.calc_bounds();
                        (bounds.width() >= 200.0 && bounds.height() <= 1.0)
                            .then_some(bounds.center().y)
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(lines.len(), 1, "count={count}: {lines:?}");
            // y = 120 - (value - 80) / 60 * 120; the one-pixel dots round to pixels.
            let expected_y = (120.0 - (expected - 80.0) * 2.0) as f32;
            assert!((lines[0] - expected_y).abs() <= 0.5, "{lines:?}");
        }
    }

    /// On six 4-hour bars of 2024-07-15 from 00:00 UTC, the default New York session holds only
    /// the bar of 16:00, and its box covers that bar from edge to edge, as the Tokyo and London
    /// boxes cover their two bars. At 100 pixels a bar, bar `i` spans `100 * i - 1` to
    /// `100 * i + 99`.
    #[test]
    #[cfg(feature = "timezones")]
    fn session_boxes_cover_their_bars_from_edge_to_edge() {
        let start: chrono::DateTime<chrono::Utc> = "2024-07-15T00:00:00Z".parse().unwrap();
        let bars: Vec<_> = (0..6)
            .map(|i| {
                let time = start + chrono::TimeDelta::hours(4 * i);
                crate::model::Bar::new(time, 10.0, 11.0, 9.0, 10.0, 1.0)
            })
            .collect();
        let mut sessions = crate::studies::TradingSessions::new();
        sessions.calculate(&bars);
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 100.0, 0, 5, 0.0, price);
        let spans: Vec<_> = sessions
            .zones()
            .iter()
            .map(|zone| {
                let whole_bars = sessions.zones_cover_whole_bars();
                let rect = zone_rect(zone, whole_bars, &coords, |price| price as f32).unwrap();
                (zone.bars.clone(), zone.plot, rect.left(), rect.right())
            })
            .collect();
        assert_eq!(
            spans,
            [
                (0..2, 3, -1.0, 199.0),
                (2..4, 4, 199.0, 399.0),
                (4..5, 5, 399.0, 499.0)
            ]
        );
    }

    /// Bars of 08:00 to 12:00 UTC on 15 January 2024 and one session 09:00 to 12:00 UTC over bars 1
    /// to 3, x 99 to 399 at 100 pixels a bar: high 13 and low 8.5 at y 87 and 91.5, open 10 and
    /// close 9 at y 90 and 91. In blue at alpha 64, premultiplied (0, 0, 64, 64), a new study
    /// fills its box and the band between its open and close lines in that colour, without edges.
    /// A study saved before strokes its box edges in the opaque colour (0, 0, 255, 255) over a fill
    /// at 15% of it, (0, 0, 38, 38), and has no band.
    #[test]
    fn session_boxes_and_open_to_close_bands_are_tints() {
        use crate::model::TimezoneId;
        use crate::studies::{InputValue, TradingSessions};
        use egui::Color32;
        let start: chrono::DateTime<chrono::Utc> = "2024-01-15T08:00:00Z".parse().unwrap();
        let bars: Vec<_> = [
            (10.0, 11.0, 9.0, 10.0),
            (10.0, 12.0, 9.5, 11.0),
            (11.0, 13.0, 10.0, 12.5),
            (12.5, 12.8, 8.5, 9.0),
            (9.0, 10.0, 8.0, 9.5),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (open, high, low, close))| {
            let time = start + chrono::TimeDelta::hours(i as i64);
            crate::model::Bar::new(time, open, high, low, close, 1.0)
        })
        .collect();
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 100.0, 0, 5, 0.0, price);
        let time = |hour| chrono::NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let opaque = Color32::from_rgb(0, 0, 255);
        let tint = Color32::from_rgba_premultiplied(0, 0, 64, 64);
        let faint = Color32::from_rgba_premultiplied(0, 0, 38, 38);
        for (legacy, fills, edges) in [
            (
                false,
                vec![
                    ([99.0, 87.0, 399.0, 91.5], tint),
                    ([99.0, 90.0, 399.0, 91.0], tint),
                ],
                vec![],
            ),
            (
                true,
                vec![([99.0, 87.0, 399.0, 91.5], faint)],
                vec![([99.0, 87.0, 399.0], opaque), ([99.0, 91.5, 399.0], opaque)],
            ),
        ] {
            let mut sessions = TradingSessions::new()
                .with_session(0, "Test", time(9), time(12), TimezoneId::utc())
                .with_shown(1, false)
                .with_shown(2, false)
                .with_lines(true, true, false);
            sessions.set_colors(vec![Color32::from_rgba_unmultiplied(0, 0, 255, 64)]);
            if legacy {
                sessions
                    .set_input("legacy_style", InputValue::Toggle(true))
                    .unwrap();
            }
            sessions.calculate(&bars);
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_zones(
                    &ui.painter().with_clip_rect(rect),
                    &sessions,
                    &price,
                    &coords,
                );
            });
            // Coordinates to a hundredth of a pixel; the dashed open and close lines at y 90 and 91
            // and their fills of no height are left out.
            let at = |v: f32| (v * 100.0).round() / 100.0;
            let mut painted_fills = Vec::new();
            let mut painted_edges = Vec::new();
            for shape in &output.shapes {
                match &shape.shape {
                    egui::Shape::Rect(fill) if fill.rect.height() > 0.0 => {
                        let r = fill.rect;
                        painted_fills.push((
                            [r.left(), r.top(), r.right(), r.bottom()].map(at),
                            fill.fill,
                        ));
                    }
                    egui::Shape::LineSegment { points, stroke }
                        if [87.0, 91.5].contains(&at(points[0].y)) =>
                    {
                        painted_edges.push((
                            [points[0].x, points[0].y, points[1].x].map(at),
                            stroke.color,
                        ));
                    }
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            assert_eq!(painted_fills, fills, "legacy {legacy}");
            assert_eq!(painted_edges, edges, "legacy {legacy}");
        }
    }

    /// The swing high of 10 at bar 2 is never revisited, so its level runs from the centre of bar
    /// 2 to that of bar 5, x = 249 to 549, at y = 90; it has no height, so both edges lie there.
    /// Each edge is one segment when solid, dashes of 6 px with gaps of 4 px from its left end
    /// (12 and 8 large), or dots of radius 0.5 (half the 1 px width) every 4 px (8 sparse).
    #[test]
    fn zone_edges_follow_their_plot_pattern() {
        use crate::model::LineStyle;
        use crate::studies::{ConfiguredStudy, MissedPivots};
        let bars: Vec<_> = [5.0, 8.0, 10.0, 8.0, 5.0, 6.0]
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
                crate::model::Bar::new(time, p, p, p, p, 1.0)
            })
            .collect();
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 100.0, 0, 5, 0.0, price);
        for (pattern, count, first, last) in [
            (LineStyle::Solid, 2, [249.0, 549.0], [249.0, 549.0]),
            (LineStyle::Dashed, 60, [249.0, 255.0], [539.0, 545.0]),
            (LineStyle::LargeDashed, 30, [249.0, 261.0], [529.0, 541.0]),
            (LineStyle::Dotted, 150, [248.5, 249.5], [544.5, 545.5]),
            (LineStyle::SparseDotted, 76, [248.5, 249.5], [544.5, 545.5]),
        ] {
            let mut study = ConfiguredStudy::new(Box::new(MissedPivots::new(2, 2, 0.1, 20)));
            let mut settings = study.settings();
            settings.plots[0].pattern = pattern;
            study.apply_settings(&[], settings).unwrap();
            study.calculate(&bars);
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_zones(&ui.painter().with_clip_rect(rect), &study, &price, &coords);
            });
            // Every stroke piece as its left and right x and its y; the band is a filled rect.
            let pieces: Vec<[f32; 3]> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::LineSegment { points, .. } => {
                        Some([points[0].x, points[1].x, points[0].y])
                    }
                    egui::Shape::Path(path) => {
                        Some([path.points[0].x, path.points[1].x, path.points[0].y])
                    }
                    egui::Shape::Circle(dot) => Some([
                        dot.center.x - dot.radius,
                        dot.center.x + dot.radius,
                        dot.center.y,
                    ]),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            let close = |piece: [f32; 3], [left, right]: [f32; 2]| {
                [piece[0] - left, piece[1] - right, piece[2] - 90.0]
                    .iter()
                    .all(|d| d.abs() < 1e-3)
            };
            assert_eq!(pieces.len(), count, "{pattern:?}: {pieces:?}");
            assert!(close(pieces[0], first), "{pattern:?}: {pieces:?}");
            assert!(close(pieces[count - 1], last), "{pattern:?}: {pieces:?}");
        }
    }

    /// Fourteen bars at 50 and two at 53 and 54 leave one up gap from 51 to 52 over bars 13 to 15.
    /// A new Gaps study fills it in green at 15% opacity over green edges; editing the border and
    /// Fill colours keeps them independent, also after saving and restoring; and a study saved
    /// before Fill had a state restores the fill at 15% of its saved border colour.
    #[test]
    fn gap_zones_fill_in_their_own_colours() {
        use crate::studies::{ConfiguredStudy, Gaps, StudyTemplate};
        use egui::Color32;

        let bars: Vec<_> = [50.0; 14]
            .into_iter()
            .chain([53.0, 54.0])
            .enumerate()
            .map(|(i, p)| {
                let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
                crate::model::Bar::new(time, p, p + 1.0, p - 1.0, p, 1.0)
            })
            .collect();
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 30.0, 0, 15, 0.0, price);

        let mut edited = ConfiguredStudy::new(Box::new(Gaps::default()));
        let mut settings = edited.settings();
        let blue = Color32::from_rgb(33, 150, 243);
        let amber_fill = Color32::from_rgba_premultiplied(64, 38, 0, 64);
        settings.plots[0].color = blue;
        settings.plot_variants[0][0].color = amber_fill;
        edited.apply_settings(&[], settings).unwrap();
        let round_tripped_json =
            serde_json::to_string(&StudyTemplate::from_study(&edited)).unwrap();
        let round_tripped = serde_json::from_str::<StudyTemplate>(&round_tripped_json)
            .unwrap()
            .create()
            .unwrap();
        // Saved on origin/main cb4b12f34 before Gaps declared a Fill state, with Up gaps in blue.
        let older_json = r#"{"name":"Gaps","inputs":[["close_partially",{"Toggle":false}],["max_gaps",{"Length":15}],["deviation",{"Number":30.0}],["limit_trail",{"Toggle":false}],["trail_length",{"Length":300}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Gaps.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let older = serde_json::from_str::<StudyTemplate>(older_json)
            .unwrap()
            .create()
            .unwrap();
        let blue_fill = Color32::from_rgba_premultiplied(5, 23, 36, 38);
        let red_fill = Color32::from_rgba_premultiplied(36, 8, 10, 38);
        let restored_settings = older.settings();
        assert_eq!(restored_settings.plot_variants[0][0].color, blue_fill);
        assert_eq!(restored_settings.plot_variants[1][0].color, red_fill);

        let rows: [(&str, Box<dyn Indicator>, Color32, Color32); 4] = [
            (
                "new",
                Box::new(ConfiguredStudy::new(Box::new(Gaps::default()))),
                Color32::from_rgba_premultiplied(11, 26, 12, 38),
                Color32::from_rgb(76, 175, 80),
            ),
            ("edited", Box::new(edited), amber_fill, blue),
            ("round-tripped", round_tripped, amber_fill, blue),
            ("older save", older, blue_fill, blue),
        ];
        for (case, mut study, fill, edge) in rows {
            study.calculate(&bars);
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_zones(
                    &ui.painter().with_clip_rect(rect),
                    study.as_ref(),
                    &price,
                    &coords,
                );
            });
            let mut fills = Vec::new();
            let mut edges = Vec::new();
            for shape in &output.shapes {
                match &shape.shape {
                    egui::Shape::Rect(r) => fills.push(r.fill),
                    egui::Shape::LineSegment { stroke, .. } => edges.push(stroke.color),
                    _ => {}
                }
            }
            output.drop_without_applying_deltas();
            assert_eq!(fills, [fill], "{case}");
            assert!(!edges.is_empty(), "{case}");
            assert!(edges.iter().all(|&c| c == edge), "{case}: {edges:?}");
        }
    }

    /// Fourteen bars at 50, then 53, 52, 52 and 51.5: an up gap from 51 to 52 over bars 13 to 15,
    /// filled to exactly 51 on bar 15 and closed by bar 17. Bar `i` is centred at x = 30i + 74 and
    /// price `p` at y = 100 - p. With partial closing the gap's box is outlined on all four sides
    /// and the zero-height piece left at 51 is one line along its top; a study saved before
    /// outlines keeps the top and bottom edges of its one zone.
    #[test]
    fn gap_zones_are_outlined_on_four_sides() {
        use crate::studies::{ConfiguredStudy, Gaps, InputValue};

        let bars: Vec<_> = [50.0; 14]
            .into_iter()
            .chain([53.0, 52.0, 52.0, 51.5])
            .enumerate()
            .map(|(i, p)| {
                let time = chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(i as i64);
                crate::model::Bar::new(time, p, p + 1.0, p - 1.0, p, 1.0)
            })
            .collect();
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 30.0, 0, 17, 0.0, price);
        let segment = |x0: f32, y0: f32, x1: f32, y1: f32| [Pos2::new(x0, y0), Pos2::new(x1, y1)];
        let box_edges = [
            segment(464.0, 48.0, 524.0, 48.0),
            segment(464.0, 49.0, 524.0, 49.0),
            segment(464.0, 48.0, 464.0, 49.0),
            segment(524.0, 48.0, 524.0, 49.0),
        ];
        let mut outlined = box_edges.to_vec();
        outlined.push(segment(524.0, 49.0, 584.0, 49.0));
        for (original, expected) in [(false, outlined), (true, box_edges[..2].to_vec())] {
            let mut gaps = Gaps::default().with_partial_closing(true);
            gaps.set_input("original_calculation", InputValue::Toggle(original))
                .unwrap();
            let mut study = ConfiguredStudy::new(Box::new(gaps));
            study.calculate(&bars);
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_zones(&ui.painter().with_clip_rect(rect), &study, &price, &coords);
            });
            let segments: Vec<[Pos2; 2]> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::LineSegment { points, .. } => Some(*points),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(segments, expected, "original {original}");
        }
    }

    /// Bar `i` is centred at x = 100i + 49 and price `p` at y = 100 - p. The daily P of the second
    /// day, 31/3, spans bars 2 and 3, and that of the third day, 35/3, starts at bar 4. A Left
    /// label ends 4 px before the first bar of its level and a Right label starts 4 px after the
    /// last, both centred on the level. The Right label of the current period is left out, as it
    /// follows the end of that period.
    #[test]
    fn pivot_labels_sit_beside_their_levels_centred_on_the_price() {
        use crate::studies::{PivotLabelSide, PivotPoints, PivotTimeframe};
        use chrono::TimeZone;
        let hour = |day, h| chrono::Utc.with_ymd_and_hms(2026, 3, day, h, 0, 0).unwrap();
        let bars: Vec<_> = [
            (hour(2, 9), 10.0, 8.0, 9.0),
            (hour(2, 10), 12.0, 9.0, 11.0),
            (hour(3, 9), 11.0, 9.0, 10.0),
            (hour(3, 10), 14.0, 10.0, 12.0),
            (hour(4, 9), 12.0, 10.0, 11.0),
        ]
        .into_iter()
        .map(|(time, high, low, close)| crate::model::Bar::new(time, close, high, low, close, 1.0))
        .collect();
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 100.0));
        let coords = ChartMapping::new(rect, 100.0, 0, 5, 0.0, price);
        let (second, third): (f32, f32) = (100.0 - 31.0 / 3.0, 100.0 - 35.0 / 3.0);
        for (side, expected) in [
            (PivotLabelSide::Left, vec![(245.0, second), (445.0, third)]),
            (PivotLabelSide::Right, vec![(353.0, second)]),
        ] {
            let mut study = PivotPoints::new()
                .with_timeframe(PivotTimeframe::Daily)
                .with_labels(true, false)
                .with_label_side(side);
            study.set_timeframe(crate::model::Timeframe::Hour1);
            study.calculate(&bars);
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                paint_labels(&ui.painter().with_clip_rect(rect), &study, &price, &coords);
            });
            // The x of the side facing the level and the centre's y, of each P label.
            let painted: Vec<(f32, f32)> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "P" => {
                        let rect = Rect::from_min_size(text.pos, text.galley.size());
                        match side {
                            PivotLabelSide::Left => Some((rect.right(), rect.center().y)),
                            _ => (rect.left() < 400.0).then_some((rect.left(), rect.center().y)),
                        }
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(painted.len(), expected.len(), "{side:?}: {painted:?}");
            for ((x, y), (want_x, want_y)) in painted.iter().zip(&expected) {
                assert!(
                    (x - want_x).abs() < 1e-3 && (y - want_y).abs() < 1e-3,
                    "{side:?}: {painted:?}"
                );
            }
        }
    }
}
