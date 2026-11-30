//! Mapped geometry and painting for projected study bands.

use crate::studies::StudyProjection;

pub(crate) fn projection_rect(
    projection: &StudyProjection,
    coords: &crate::chart::coords::ChartMapping,
    price_to_y: impl Fn(f64) -> f32,
) -> Option<egui::Rect> {
    if !projection.bars.start.is_finite()
        || !projection.bars.end.is_finite()
        || !projection.top.is_finite()
        || !projection.bottom.is_finite()
        || projection.bars.start >= projection.bars.end
    {
        return None;
    }
    let rect = egui::Rect::from_two_pos(
        egui::pos2(
            coords.index_to_x(projection.bars.start),
            price_to_y(projection.top),
        ),
        egui::pos2(
            coords.index_to_x(projection.bars.end),
            price_to_y(projection.bottom),
        ),
    );
    (rect.min.is_finite() && rect.max.is_finite()).then_some(rect)
}

pub(crate) fn paint(
    painter: &egui::Painter,
    study: &dyn crate::studies::Indicator,
    coords: &crate::chart::coords::ChartMapping,
    price: &crate::scales::PriceMap,
) {
    for projection in study.projections() {
        let style = study.plot_style(projection.plot);
        let Some(rect) = projection_rect(projection, coords, |p| price.price_to_y(p))
            .filter(|rect| style.visible && rect.intersects(painter.clip_rect()))
        else {
            continue;
        };
        let color = study
            .plot_color(projection.plot, projection.bars.start as usize)
            .unwrap_or(style.color);
        painter.rect_filled(rect, 0.0, study.projection_fill_color(projection));
        let stroke = egui::Stroke::new(style.width, color);
        for [start, end] in [
            [rect.left_top(), rect.right_top()],
            [rect.left_bottom(), rect.right_bottom()],
            [rect.right_top(), rect.right_bottom()],
        ]
        .into_iter()
        .chain(
            study
                .projections_closed()
                .then_some([rect.left_top(), rect.left_bottom()]),
        ) {
            if let Some((dash, gap)) = style.pattern.dash_pattern() {
                crate::painting::dashed_line::draw_dashed_line(
                    painter, start, end, stroke, dash, gap,
                );
            } else {
                painter.line_segment([start, end], stroke);
            }
        }
        if let Some(text) = study
            .projection_text(projection)
            .filter(|text| !text.is_empty())
        {
            let visible = rect.intersect(painter.clip_rect());
            let galley = painter.layout_no_wrap(
                text.to_owned(),
                egui::FontId::proportional(11.0),
                painter.ctx().global_style().visuals.text_color(),
            );
            if visible.width() >= galley.size().x + 4.0 && visible.height() >= galley.size().y + 4.0
            {
                painter.galley(
                    visible.center() - galley.size() / 2.0,
                    galley,
                    painter.ctx().global_style().visuals.text_color(),
                );
            }
        }
    }
}

#[cfg(all(test, feature = "studies"))]
mod tests {
    use super::*;
    use crate::chart::coords::ChartMapping;
    use crate::model::Bar;
    use crate::scales::{PriceMap, PriceRange, PriceScaleMode, PriceTransform};
    use crate::studies::{ConfiguredStudy, Indicator, InputValue, Seasonality, palette};
    use chrono::{TimeZone, Utc};
    use egui::{Color32, Rect, Shape, pos2, vec2};

    /// Each historical box uses its opening average, including its tint, four dashed edges
    /// and a whole caption only when the visible area fits it.
    #[test]
    fn historical_seasonality_boxes_paint_their_averages() {
        for dark in [false, true] {
            for (inverted, logarithmic) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                // sign, height, spacing, clipped, hidden, custom colour/cutoff, zero
                for (negative, height, spacing, clipped, hidden, custom, zero) in [
                    (false, 800.0, 80.0, false, false, false, false),
                    (true, 1100.0, 80.0, false, false, false, false),
                    (false, 100.0, 80.0, false, false, false, false),
                    (false, 800.0, 10.0, false, false, false, false),
                    (false, 800.0, 80.0, true, false, false, false),
                    (false, 800.0, 80.0, false, true, false, false),
                    (false, 800.0, 80.0, false, false, true, false),
                    (false, 800.0, 80.0, false, false, false, true),
                ] {
                    let bars: Vec<_> = [
                        (2022, 12, 28, 100.0),
                        (
                            2023,
                            1,
                            28,
                            if zero {
                                100.0
                            } else if negative {
                                99.0
                            } else {
                                101.0
                            },
                        ),
                        (
                            2023,
                            2,
                            28,
                            if zero {
                                100.0
                            } else if negative {
                                89.1
                            } else {
                                111.1
                            },
                        ),
                        (2023, 12, 28, 200.0),
                        (2024, 1, 1, 201.0),
                        (2024, 1, 28, 202.0),
                        (2024, 2, 1, 210.0),
                        (2024, 2, 28, 220.0),
                        (2024, 3, 1, 220.0),
                    ]
                    .into_iter()
                    .map(|(y, m, d, c)| {
                        Bar::new(
                            Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap(),
                            c,
                            c,
                            c,
                            c,
                            1.0,
                        )
                    })
                    .collect();
                    let mut study = ConfiguredStudy::new(Box::new(Seasonality::new()));
                    let color = if custom {
                        Color32::from_rgba_unmultiplied(255, 215, 0, 128)
                    } else if negative {
                        palette::DOWN
                    } else {
                        palette::UP
                    };
                    let mut settings = study.settings();
                    settings.plots[0].visible = !hidden;
                    let inputs = if custom {
                        vec![
                            ("positive_color".into(), InputValue::Color(color)),
                            ("color_cutoff".into(), InputValue::Number(1.0)),
                        ]
                    } else {
                        vec![]
                    };
                    study.apply_settings(&inputs, settings).unwrap();
                    study.calculate(&bars);
                    let low = if negative { 175.0 } else { 190.0 };
                    let transform = PriceTransform::new(
                        if logarithmic {
                            PriceScaleMode::Logarithmic
                        } else {
                            PriceScaleMode::Normal
                        },
                        0.0,
                    );
                    let price = PriceMap::new(
                        transform,
                        PriceRange::new(transform.to_scale(low), transform.to_scale(230.0)),
                        20.0,
                        20.0 + height,
                        inverted,
                    );
                    let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, height + 40.0));
                    let coords = ChartMapping::new(viewport, spacing, 0, 8, 0.0, price);
                    let expected = [
                        (
                            4.0..6.0,
                            200.0,
                            if zero {
                                200.0
                            } else if negative {
                                198.0
                            } else {
                                202.0
                            },
                            if zero {
                                "+0.00%"
                            } else if negative {
                                "-1.00%"
                            } else {
                                "+1.00%"
                            },
                        ),
                        (
                            6.0..8.0,
                            202.0,
                            if zero {
                                202.0
                            } else if negative {
                                181.8
                            } else {
                                222.2
                            },
                            if zero {
                                "+0.00%"
                            } else if negative {
                                "-10.00%"
                            } else {
                                "+10.00%"
                            },
                        ),
                    ];
                    let rects = expected.each_ref().map(|(bars, base, end, _)| {
                        Rect::from_two_pos(
                            pos2(coords.index_to_x(bars.start), price.price_to_y(*base)),
                            pos2(coords.index_to_x(bars.end), price.price_to_y(*end)),
                        )
                    });
                    let clip = if clipped {
                        Rect::from_min_size(pos2(0.0, rects[0].center().y - 1.0), vec2(1000.0, 2.0))
                    } else {
                        viewport
                    };
                    let ctx = egui::Context::default();
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    let text_color = ctx.global_style().visuals.text_color();
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(viewport),
                            ..Default::default()
                        },
                        |ui| {
                            paint(&ui.painter().with_clip_rect(clip), &study, &coords, &price);
                        },
                    );
                    let shapes = std::mem::take(&mut output.shapes);
                    output.drop_without_applying_deltas();
                    for (i, rect) in rects.into_iter().enumerate() {
                        let visible = rect.intersects(clip) && !hidden;
                        let fills: Vec<_> = shapes
                            .iter()
                            .filter_map(|shape| match &shape.shape {
                                Shape::Rect(fill)
                                    if (fill.rect.min - rect.min).length() < 0.01
                                        && (fill.rect.max - rect.max).length() < 0.01 =>
                                {
                                    Some(fill.fill)
                                }
                                _ => None,
                            })
                            .collect();
                        if zero {
                            assert!(!shapes.iter().any(|shape| matches!(&shape.shape,
                                Shape::Rect(fill) if fill.rect.area() > 0.0 && fill.fill != Color32::TRANSPARENT)));
                            assert!(shapes.iter().any(|shape| matches!(
                                &shape.shape,
                                Shape::Mesh(_) | Shape::LineSegment { .. }
                            )));
                            assert_eq!(
                                study.projection_fill_color(&study.projections()[i]).a(),
                                26
                            );
                        } else {
                            assert_eq!(
                                fills.len(),
                                usize::from(visible),
                                "historical fill {i}, dark={dark}, inverted={inverted}"
                            );
                            if visible {
                                let alpha = if custom || i == 1 { 128 } else { 36 };
                                assert_eq!(fills[0], color.gamma_multiply_u8(alpha));
                            }
                        }
                        let text = shapes.iter().find_map(|shape| match &shape.shape {
                            Shape::Text(text)
                                if text.galley.text() == expected[i].3
                                    && rect.contains(text.pos) =>
                            {
                                Some(text)
                            }
                            _ => None,
                        });
                        let fits = visible
                            && !zero
                            && spacing >= 80.0
                            && !clipped
                            && (height >= 800.0 || i == 1);
                        assert_eq!(
                            text.is_some(),
                            fits,
                            "caption {}, height={height}, spacing={spacing}",
                            expected[i].3
                        );
                        if let Some(text) = text {
                            assert_eq!(text.fallback_color, text_color);
                            assert!(
                                rect.intersect(clip).shrink(2.0).contains_rect(
                                    Rect::from_min_size(text.pos, text.galley.size())
                                )
                            );
                        }
                        if visible && !clipped && !zero {
                            // Adjacent boxes can share an edge with different dash phases.
                            let first = shapes
                                .iter()
                                .position(|shape| {
                                    matches!(&shape.shape,
                                Shape::Rect(fill) if (fill.rect.min - rect.min).length() < 0.01
                                    && (fill.rect.max - rect.max).length() < 0.01)
                                })
                                .unwrap();
                            let end = shapes[first + 1..]
                                .iter()
                                .position(|shape| matches!(shape.shape, Shape::Rect(_)))
                                .map_or(shapes.len(), |i| first + 1 + i);
                            let covered = |p| {
                                shapes[first + 1..end]
                                    .iter()
                                    .any(|shape| match &shape.shape {
                                        Shape::Mesh(mesh) => {
                                            mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
                                                let v = [tri[0], tri[1], tri[2]]
                                                    .map(|index| &mesh.vertices[index as usize]);
                                                v.iter().all(|v| v.color == color)
                                                    && Rect::from_points(&v.map(|v| v.pos))
                                                        .contains(p)
                                            })
                                        }
                                        Shape::LineSegment { points, stroke }
                                            if stroke.color == color =>
                                        {
                                            Rect::from_two_pos(points[0], points[1])
                                                .expand(stroke.width / 2.0)
                                                .contains(p)
                                        }
                                        _ => false,
                                    })
                            };
                            for (start, direction) in [
                                (rect.left_top(), vec2(1.0, 0.0)),
                                (rect.left_bottom(), vec2(1.0, 0.0)),
                                (rect.left_top(), vec2(0.0, 1.0)),
                                (rect.right_top(), vec2(0.0, 1.0)),
                            ] {
                                if (direction.x != 0.0 && rect.width() > 12.0)
                                    || (direction.y != 0.0 && rect.height() > 12.0)
                                {
                                    assert!(
                                        covered(start + direction * 2.0),
                                        "signed border at {start:?}"
                                    );
                                    assert!(
                                        !covered(start + direction * 10.0),
                                        "dashed gap at {start:?}, box={i}, negative={negative}, height={height}, spacing={spacing}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
