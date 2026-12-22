use crate::widget::test_frames::{chart, frame, shapes};
use egui::{Event, Pos2, Shape};

#[test]
fn programmatic_crosshair_uses_the_target_series_scale_and_pane() {
    use crate::model::{Bar, LineStyle, SeriesScale};
    use crate::scales::CustomPriceFormatter;
    use crate::widget::{ImageExportOptions, SeriesId, SeriesOptions};

    for (scale, secondary, inverted, above, moved_main) in [
        (Some(SeriesScale::Left), false, false, false, false),
        (None, false, false, false, false),
        (Some(SeriesScale::Left), false, true, false, false),
        (Some(SeriesScale::Overlay(1)), false, false, false, false),
        (Some(SeriesScale::Left), true, false, false, false),
        (Some(SeriesScale::Left), true, false, true, false),
        (None, false, false, false, true),
        (Some(SeriesScale::Left), false, false, false, true),
        (Some(SeriesScale::Left), true, true, true, true),
    ] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[200.0]);
        chart.config.show_volume = false;
        chart.chart_options.tooltip.enabled = false;
        chart.chart_options.crosshair.vert_line_color = egui::Color32::MAGENTA;
        chart.chart_options.crosshair.horz_line_color = egui::Color32::MAGENTA;
        chart.chart_options.crosshair.vert_line_style = LineStyle::Solid;
        chart.chart_options.crosshair.horz_line_style = LineStyle::Solid;
        let id = scale.map_or(SeriesId::MAIN, |scale| {
            let id = chart.add_series(SeriesOptions {
                scale,
                ..Default::default()
            });
            let bars = chart
                .bars(SeriesId::MAIN)
                .iter()
                .enumerate()
                .map(|(i, bar)| Bar::from_value(bar.time, if i % 2 == 0 { 1000.0 } else { 2000.0 }))
                .collect();
            chart.set_data(id, bars);
            if secondary {
                let pane = chart.add_pane();
                let sibling = chart.add_series(SeriesOptions {
                    scale,
                    ..Default::default()
                });
                chart.set_data(sibling, chart.bars(id).to_vec());
                assert!(chart.move_series_to_pane(sibling, pane));
                chart.move_series_to_pane(id, pane);
                if above {
                    chart.move_pane(pane, 0);
                }
            }
            id
        });
        if moved_main {
            let pane = if secondary {
                chart.series_pane(id).unwrap()
            } else {
                chart.add_pane()
            };
            assert!(chart.move_series_to_pane(SeriesId::MAIN, pane));
        }
        chart.set_series_formatter(
            id,
            Some(std::sync::Arc::new(CustomPriceFormatter::new(|price| {
                format!("target {price:.2}")
            }))),
        );
        frame(&ctx, &mut chart, 0.0, vec![]);
        let price = if scale.is_some() { 1375.0 } else { 137.5 };
        let target_scale = chart.series_price_scale_mut(id).unwrap();
        target_scale.set_range(
            if scale.is_some() { 1000.0 } else { 100.0 },
            if scale.is_some() { 2000.0 } else { 200.0 },
        );
        target_scale.options_mut().invert_scale = inverted;
        let time = chart.bars(SeriesId::MAIN)[50].time;
        let label = format!("target {price:.2}");
        let lines = |painted: &[Shape], horizontal| {
            painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::LineSegment { points, stroke }
                        if stroke.color == egui::Color32::MAGENTA
                            && if horizontal {
                                points[0].y == points[1].y
                            } else {
                                points[0].x == points[1].x
                            } =>
                    {
                        Some(*points)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        chart.set_series_crosshair_position(id, Some((time, price)));
        let painted = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerGone]);
        let main = chart.get_rendered_price_rect();
        let separate_pane = chart.series_pane(id) != chart.series_pane(SeriesId::MAIN);
        let pane = if separate_pane {
            chart
                .pane_layout
                .panes
                .iter()
                .find(|pane| Some(pane.id) == chart.series_pane(id))
                .unwrap()
                .rect
        } else {
            main
        };
        // 137.5 in [100, 200], or 1375 in [1000, 2000], is 3/8 up the range.
        let expected_y = pane.top() + pane.height() * if inverted { 0.375 } else { 0.625 };
        let horizontal = lines(&painted, true);
        assert_eq!(
            horizontal.len(),
            1,
            "{scale:?} {secondary} {inverted} {moved_main}"
        );
        assert!(
            (horizontal[0][0].y - expected_y).abs() < 0.02,
            "{horizontal:?}, expected {expected_y}"
        );
        let vertical = lines(&painted, false);
        let x = chart.get_chart_mapping().idx_to_x(50);
        assert!(!vertical.is_empty());
        assert!(vertical.iter().all(|line| (line[0].x - x).abs() < 0.02));
        assert!(painted.iter().any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == chart.format_time(time))));
        let tag = painted.iter().find_map(|shape| match shape {
            Shape::Text(text) if text.galley.text() == label => Some(text),
            _ => None,
        });
        let axis = secondary || scale != Some(SeriesScale::Overlay(1));
        assert_eq!(tag.is_some(), axis, "{scale:?} {secondary}");
        if let Some(tag) = tag {
            assert!(pane.y_range().contains(tag.pos.y));
            if scale == Some(SeriesScale::Left) {
                assert!(
                    tag.pos.x < horizontal[0][0].x,
                    "{scale:?} {secondary} {moved_main}: label {:?}, line {:?}",
                    tag.pos,
                    horizontal[0]
                );
            }
        }
        let mut snapshot = chart.export_snapshot(
            &ctx,
            &ImageExportOptions {
                include_crosshair: true,
                ..Default::default()
            },
        );
        let exported = shapes(&ctx, &mut snapshot, 0.2, vec![]);
        assert_eq!(lines(&exported, true), horizontal);
        // The pointer wins, then the saved host position returns when the pointer leaves.
        for (step, rect) in [Some(main), separate_pane.then_some(pane)]
            .into_iter()
            .flatten()
            .enumerate()
        {
            let pointer = Pos2::new(x, rect.top() + rect.height() * 0.25);
            let painted = shapes(
                &ctx,
                &mut chart,
                0.3 + step as f64 * 0.2,
                vec![Event::PointerMoved(pointer)],
            );
            assert_eq!(chart.get_hover_bar_idx(), Some(50.0));
            assert!(
                !painted
                    .iter()
                    .any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == label))
            );
            let painted = shapes(
                &ctx,
                &mut chart,
                0.4 + step as f64 * 0.2,
                vec![Event::PointerGone],
            );
            assert_eq!(lines(&painted, true), horizontal);
        }
        for (step, position) in [
            None,
            Some((time, f64::NAN)),
            Some((time, f64::INFINITY)),
            Some((time, f64::NEG_INFINITY)),
            Some((time - chrono::TimeDelta::days(100), price)),
            Some((time + chrono::TimeDelta::days(100), price)),
        ]
        .into_iter()
        .enumerate()
        {
            chart.set_series_crosshair_position(id, Some((time, price)));
            chart.set_series_crosshair_position(id, position);
            let painted = shapes(&ctx, &mut chart, 1.0 + step as f64, vec![]);
            assert!(lines(&painted, true).is_empty());
            assert!(lines(&painted, false).is_empty());
            assert!(chart.last_crosshair.is_none());
        }
        chart.set_series_crosshair_position(id, Some((time, price)));
        chart.remove_series(id);
        let painted = shapes(&ctx, &mut chart, 10.0, vec![]);
        assert!(lines(&painted, true).is_empty());
        assert!(lines(&painted, false).is_empty());
        assert!(chart.last_crosshair.is_none());
    }
}

#[test]
fn synced_crosshair_filters_numeric_gaps_by_screen_distance() {
    use crate::model::{Bar, BarData, LineStyle, LogicalRange};
    use crate::scales::{PriceHorizontalScale, key_time};
    use crate::widget::{Chart, SeriesOptions};
    use std::sync::Arc;

    let bars = vec![
        Bar::from_value(key_time(100.0).unwrap(), 10.0),
        Bar::whitespace(key_time(110.0).unwrap()),
        Bar::from_value(key_time(140.0).unwrap(), 12.0),
    ];
    let ctx = egui::Context::default();
    let mut chart = Chart::new(BarData::from_bars(bars.clone()));
    chart.set_horizontal_scale(Some(Arc::new(PriceHorizontalScale::default())));
    chart.config_mut().show_volume = false;
    chart.chart_options.time_scale.ignore_whitespace_indices = true;
    chart.chart_options.time_scale.ignore_hidden_indices = true;
    chart.chart_options.crosshair.vert_line_color = egui::Color32::MAGENTA;
    chart.chart_options.crosshair.vert_line_style = LineStyle::Solid;
    let added = chart.add_series(SeriesOptions::default());
    let pane = chart.add_pane();
    assert!(chart.move_series_to_pane(added, pane));
    chart.set_data(added, bars);
    frame(&ctx, &mut chart, 0.0, vec![]);
    assert!(chart.set_visible_logical_range(LogicalRange::new(-0.5, 2.5)));
    // Index 1.4 is key 122: key 140 is closer than key 100, across the empty key 110.
    chart.set_synced_crosshair_bar_idx(Some(1.4));
    let painted = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerGone]);
    let expected = chart.index_to_x(2.0).unwrap();
    assert_eq!(chart.last_crosshair.map(|(time, _)| time), key_time(140.0));
    let lines: Vec<_> = painted
        .iter()
        .filter_map(|shape| match shape {
            Shape::LineSegment { points, stroke }
                if stroke.color == egui::Color32::MAGENTA && points[0].x == points[1].x =>
            {
                Some(points[0].x)
            }
            _ => None,
        })
        .collect();
    assert!(
        lines.len() >= 2,
        "main and added pane crosshairs: {lines:?}"
    );
    assert!(lines.iter().all(|x| (*x - expected).abs() < 0.01));
}

/// Main prices 0..100 and added prices 0..2000 share screen heights: the added close
/// of 1000 sits at main price 50. Only closes compete, with main then draw-order ties.
#[test]
fn close_magnet_uses_visible_series_scales_for_line_label_and_event() {
    use crate::config::CrosshairMode;
    use crate::model::ChartType::{Candles, Renko};
    use crate::model::{Bar, LineStyle, SeriesScale};
    use crate::studies::{CustomIndicator, IndicatorValue};
    use crate::widget::{ChartEvent, PaneId, SeriesId, SeriesOptions};

    let ctx = egui::Context::default();
    let mut chart = chart(&[10.0], &[90.0]);
    chart.config.show_volume = false;
    chart.chart_options.tooltip.enabled = false;
    chart.set_crosshair_mode(CrosshairMode::MagnetClose);
    chart.chart_options.crosshair.horz_line_color = egui::Color32::MAGENTA;
    chart.chart_options.crosshair.horz_line_style = LineStyle::Solid;
    chart.chart_options.crosshair.label_text_color = egui::Color32::MAGENTA;
    let mut bars = chart.bars(SeriesId::MAIN).to_vec();
    for bar in &mut bars {
        bar.open = 20.0;
        bar.close = 75.0;
    }
    // A final 600-point rise yields 60 ten-point bricks for the price-based case.
    bars[99].close = 675.0;
    bars[99].high = 690.0;
    chart.set_data(SeriesId::MAIN, bars.clone());
    let mut params = chart.chart_type_params().clone();
    params.renko_brick_size = 10.0;
    chart.set_chart_type_params(params);
    let added = chart.add_series(SeriesOptions {
        chart_type: Candles,
        scale: SeriesScale::Left,
        ..Default::default()
    });
    let second = chart.add_series(SeriesOptions {
        scale: SeriesScale::Left,
        ..Default::default()
    });
    chart.set_data(
        second,
        bars.iter()
            .map(|bar| Bar::from_value(bar.time, 1500.0))
            .collect(),
    );
    chart.add_indicator(Box::new(CustomIndicator::new("Nearby study", |bars| {
        vec![IndicatorValue::Single(49.0); bars.len()]
    })));
    let pane = chart.add_pane();
    // (chart type, main visible, added visible, added valued, added in another pane,
    //  second visible, reverse added-series order, pointer in main-price units,
    //  expected main-price readout).
    for (step, case) in [
        (Candles, true, true, true, false, false, false, 49.0, 50.0),
        (Candles, true, false, true, false, false, false, 49.0, 75.0),
        (Candles, true, true, false, false, false, false, 49.0, 75.0),
        (Candles, false, true, true, false, false, false, 49.0, 50.0),
        (Candles, false, false, true, false, false, false, 49.0, 49.0),
        (Candles, true, true, true, true, false, false, 49.0, 75.0),
        (Candles, true, true, true, false, false, false, 20.0, 50.0),
        (Candles, true, true, true, false, false, false, 10.0, 50.0),
        (Candles, true, true, true, false, false, false, 90.0, 75.0),
        (Candles, true, true, true, false, false, false, 62.5, 75.0),
        (Candles, false, true, true, false, true, false, 62.5, 50.0),
        (Candles, false, true, true, false, true, true, 62.5, 75.0),
        (Renko, false, true, true, false, false, false, 49.0, 50.0),
    ]
    .into_iter()
    .enumerate()
    {
        let (kind, main, visible, valued, elsewhere, second_visible, reverse, pointer, expected) =
            case;
        chart.set_chart_type(kind);
        chart.set_series_order(if reverse { second } else { added }, 0);
        chart.set_main_series_visible(main);
        chart.set_series_visible(added, visible);
        chart.set_series_visible(second, second_visible);
        chart.move_series_to_pane(added, if elsewhere { pane } else { PaneId::MAIN });
        chart.set_data(
            added,
            bars.iter()
                .map(|bar| {
                    if valued {
                        Bar::new(bar.time, 400.0, 1800.0, 200.0, 1000.0, 1.0)
                    } else {
                        Bar::whitespace(bar.time)
                    }
                })
                .collect(),
        );
        chart
            .series_price_scale_mut(SeriesId::MAIN)
            .unwrap()
            .set_range(0.0, 100.0);
        chart
            .series_price_scale_mut(second)
            .unwrap()
            .set_range(0.0, 2000.0);
        let time = step as f64;
        frame(&ctx, &mut chart, time, vec![Event::PointerGone]);
        chart.drain_events().for_each(drop);
        let map = chart.get_chart_mapping();
        // Independent linear interpolation, without using the price mapping under test.
        let y = |price: f64| map.rect.bottom() - (price / 100.0) as f32 * map.rect.height();
        let pos = Pos2::new(map.idx_to_x(50), y(pointer));
        let painted = shapes(&ctx, &mut chart, time + 0.1, vec![Event::PointerMoved(pos)]);
        let lines: Vec<_> = painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::LineSegment { points, stroke }
                    if stroke.color == egui::Color32::MAGENTA && points[0].y == points[1].y =>
                {
                    Some(points[0].y)
                }
                _ => None,
            })
            .collect();
        assert!(!lines.is_empty(), "{case:?}");
        assert!(
            lines.iter().all(|line| (*line - y(expected)).abs() < 0.01),
            "{case:?}: {lines:?}"
        );
        let label = format!("{expected:.2}");
        assert!(
            painted.iter().any(|shape| matches!(shape, Shape::Text(text)
            if text.galley.text() == label
                && text.galley.job.sections[0].format.color == egui::Color32::MAGENTA)),
            "{case:?}: missing label {label}"
        );
        let point = chart
            .drain_events()
            .find_map(|event| match event {
                ChartEvent::CrosshairMoved(Some(point)) => Some(point),
                _ => None,
            })
            .unwrap();
        assert!(
            (point.price - expected).abs() < 0.001,
            "{case:?}: {point:?}"
        );
        assert_eq!(point.series, SeriesId::MAIN);
        assert_eq!(point.pane, 0);
    }
}

/// Eligibility follows current data and visibility, independently of price snapping, across
/// panes and host positioning. Distances are logical slots: at 50.5, 48 is nearer than 54;
/// at 51 they tie, so 54 wins. An added value at 51 wins over either neighbour.
#[test]
fn crosshair_skips_ineligible_indices_without_removing_data() {
    use crate::config::CrosshairMode;
    use crate::model::{Bar, LineStyle};
    use crate::widget::{ChartEvent, SeriesId, SeriesOptions};

    let vertical_lines = |painted: &[Shape]| {
        painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::LineSegment { points, stroke }
                    if stroke.color == egui::Color32::MAGENTA && points[0].x == points[1].x =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for pane in [false, true] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0]);
        chart.config.show_volume = false;
        let original = chart.bars(SeriesId::MAIN).to_vec();
        let mut bars = original.clone();
        for bar in &mut bars[49..54] {
            *bar = Bar::whitespace(bar.time);
        }
        chart.set_data(SeriesId::MAIN, bars.clone());
        let added = chart.add_series(SeriesOptions::default());
        if pane {
            let id = chart.add_pane();
            assert!(chart.move_series_to_pane(added, id));
        }
        chart.set_data(added, vec![Bar::from_value(original[51].time, 105.0)]);
        chart.chart_options.crosshair.vert_line_color = egui::Color32::MAGENTA;
        chart.chart_options.crosshair.vert_line_style = LineStyle::Solid;
        chart.chart_options.crosshair.horz_line_color = egui::Color32::MAGENTA;
        chart.chart_options.crosshair.horz_line_style = LineStyle::Solid;
        chart.chart_options.tooltip.enabled = false;
        frame(&ctx, &mut chart, 0.0, vec![]);
        // (skip whitespace, skip hidden-only, main visible, added visible, added valued,
        //  pointer index, expected index). These edits deliberately reuse the same chart.
        for (step, case) in [
            (false, false, true, false, true, 51.0, Some(51)),
            (true, false, true, false, true, 51.0, Some(51)),
            (false, true, true, false, true, 51.0, Some(52)),
            (false, true, true, false, false, 51.0, Some(51)),
            (true, true, true, false, true, 50.5, Some(48)),
            (true, true, true, false, true, 51.0, Some(54)),
            (true, true, true, true, true, 51.0, Some(51)),
            (true, true, true, true, false, 51.0, Some(54)),
            (true, true, true, true, true, 51.0, Some(51)),
            (true, true, false, true, true, 48.0, Some(51)),
            (true, true, false, false, true, 51.0, None),
            (true, false, false, false, false, 51.0, Some(54)),
        ]
        .into_iter()
        .enumerate()
        {
            let (whitespace, hidden, main_visible, added_visible, valued, index, expected) = case;
            let mut options = chart.chart_options().clone();
            options.time_scale.ignore_whitespace_indices = whitespace;
            options.time_scale.ignore_hidden_indices = hidden;
            options.crosshair.mode = [
                CrosshairMode::Normal,
                CrosshairMode::Magnet,
                CrosshairMode::MagnetClose,
            ][step % 3];
            chart.set_chart_options(options);
            chart
                .series_price_scale_mut(SeriesId::MAIN)
                .unwrap()
                .options_mut()
                .mode = if step % 2 == 1 {
                crate::scales::PriceScaleMode::Logarithmic
            } else {
                crate::scales::PriceScaleMode::Normal
            };
            chart.set_main_series_visible(main_visible);
            chart.set_series_visible(added, added_visible);
            chart.update(
                added,
                if valued {
                    Bar::from_value(original[51].time, 105.0)
                } else {
                    Bar::whitespace(original[51].time)
                },
            );
            let time = 1.0 + step as f64;
            frame(&ctx, &mut chart, time, vec![Event::PointerGone]);
            chart.drain_events().for_each(drop);
            let map = chart.get_chart_mapping();
            let y = if pane && added_visible {
                chart.series_price_map(added).unwrap().price_to_y(105.0)
            } else {
                map.rect.center().y
            };
            let pos = Pos2::new(map.idx_to_x(50) + (index - 50.0) * map.bar_spacing, y);
            let painted = shapes(&ctx, &mut chart, time + 0.1, vec![Event::PointerMoved(pos)]);
            assert_eq!(
                chart.get_hover_bar_idx(),
                expected.map(|i| i as f64),
                "{pane} {case:?}, pointer {pos:?}, before {map:?}, after {:?}",
                chart.get_chart_mapping()
            );
            let pointer = chart
                .drain_events()
                .find_map(|event| match event {
                    ChartEvent::CrosshairMoved(pointer) => Some(pointer),
                    _ => None,
                })
                .flatten();
            assert_eq!(
                pointer.as_ref().map(|p| p.index),
                expected.map(|i| i as isize),
                "{pane} {case:?}"
            );
            if let Some(pointer) = pointer {
                assert_eq!(pointer.time, Some(original[pointer.index as usize].time));
                assert_eq!(pointer.pos, pos, "host retains the actual pointer position");
            }
            let lines = vertical_lines(&painted);
            if let Some(index) = expected {
                assert!(
                    painted.iter().any(|shape| matches!(shape,
                        Shape::LineSegment { points, stroke }
                            if stroke.color == egui::Color32::MAGENTA
                                && points[0].y == points[1].y && points[0].y.is_finite()
                    )),
                    "{pane} {case:?}: missing horizontal crosshair"
                );
                assert!(!lines.is_empty(), "{pane} {case:?}");
                assert!(
                    lines
                        .iter()
                        .all(|x| (*x - map.idx_to_x(index)).abs() < 0.01),
                    "{pane} {case:?}: {lines:?}"
                );
                let label = chart.format_time(original[index].time);
                assert!(
                    painted.iter().any(
                        |shape| matches!(shape, Shape::Text(text) if text.galley.text() == label)
                    ),
                    "{pane} {case:?}: missing {label}"
                );
            } else {
                assert!(lines.is_empty(), "{pane} {case:?}");
                assert!(
                    chart.last_crosshair.is_none(),
                    "clear the previous sync position"
                );
            }
            assert_eq!(chart.bars(SeriesId::MAIN).len(), bars.len());
            assert!(chart.bars(SeriesId::MAIN)[51].is_whitespace());
        }
        chart.set_main_series_visible(true);
        chart.set_series_visible(added, true);
        chart.chart_options.time_scale.ignore_hidden_indices = true;
        for (step, filter, index, expected) in [
            (0, false, 50.5, 51),
            (1, true, 50.5, 48),
            (2, true, 51.0, 54),
        ] {
            chart.chart_options.time_scale.ignore_whitespace_indices = filter;
            chart.chart_options.time_scale.ignore_hidden_indices = filter;
            chart.set_synced_crosshair_bar_idx(Some(index));
            let painted = shapes(
                &ctx,
                &mut chart,
                20.0 + step as f64,
                vec![Event::PointerGone],
            );
            assert_eq!(
                chart.last_crosshair.map(|(time, _)| time),
                Some(original[expected].time)
            );
            let label = chart.format_time(original[expected].time);
            assert!(
                painted
                    .iter()
                    .any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == label))
            );
            let lines = vertical_lines(&painted);
            let x = chart.get_chart_mapping().idx_to_x(expected);
            assert!(!lines.is_empty());
            assert!(
                lines.iter().all(|line| (*line - x).abs() < 0.01),
                "{pane} {index}: {lines:?}"
            );
            assert!(
                !painted.iter().any(|shape| matches!(shape,
                    Shape::LineSegment { points, stroke }
                        if stroke.color == egui::Color32::MAGENTA && points[0].y == points[1].y
                )),
                "a synchronized position without a price has no horizontal guide"
            );
        }
        // Replacing history fills a gap immediately; replacing all values clears the cursor.
        chart.set_synced_crosshair_bar_idx(None);
        bars[51] = original[51].clone();
        let whitespace: Vec<_> = original
            .iter()
            .map(|bar| Bar::whitespace(bar.time))
            .collect();
        for (step, (data, expected)) in [
            (bars.clone(), Some(51.0)),
            (whitespace.clone(), None),
            (bars.clone(), Some(51.0)),
            (Vec::new(), None),
        ]
        .into_iter()
        .enumerate()
        {
            if data.is_empty() {
                chart.set_data(added, Vec::new());
            }
            chart.set_data(SeriesId::MAIN, data);
            let map = chart.get_chart_mapping();
            frame(
                &ctx,
                &mut chart,
                23.0 + step as f64,
                vec![Event::PointerMoved(Pos2::new(
                    map.idx_to_x(51),
                    map.rect.center().y,
                ))],
            );
            assert_eq!(chart.get_hover_bar_idx(), expected);
            assert_eq!(chart.last_crosshair.is_some(), expected.is_some());
        }
        chart.set_data(SeriesId::MAIN, whitespace);
        let study = chart.add_indicator(Box::new(crate::studies::CustomIndicator::new(
            "Value in gap",
            |bars| {
                (0..bars.len())
                    .map(|index| {
                        if index == 51 {
                            crate::studies::IndicatorValue::Single(105.0)
                        } else {
                            crate::studies::IndicatorValue::None
                        }
                    })
                    .collect()
            },
        )));
        for (step, (hidden, visible, plot_visible, expected)) in [
            (true, true, true, Some(51.0)),
            (true, false, true, None),
            (false, false, true, Some(51.0)),
            (true, true, false, None),
            (false, true, false, Some(51.0)),
        ]
        .into_iter()
        .enumerate()
        {
            chart.chart_options.time_scale.ignore_hidden_indices = hidden;
            chart.set_indicator_visible(study, visible);
            let indicator = chart.indicator_mut(study).unwrap();
            let mut settings = indicator.settings();
            settings.plots[0].visible = plot_visible;
            indicator.apply_settings(&[], settings).unwrap();
            let map = chart.get_chart_mapping();
            frame(
                &ctx,
                &mut chart,
                28.0 + step as f64,
                vec![Event::PointerMoved(Pos2::new(
                    map.idx_to_x(51),
                    map.rect.center().y,
                ))],
            );
            assert_eq!(
                chart.get_hover_bar_idx(),
                expected,
                "study {hidden} {visible} {plot_visible}"
            );
        }
    }
}

/// An update starts one last price pulse, loading does not, and a continuous pulse always
/// runs; the crosshair marker sits on the line at the hovered bar's close. Both take the line's
/// colour at their bar, also on a gradient line.
#[test]
fn line_pulse_and_crosshair_marker_follow_their_bars() {
    use crate::model::{ChartType, LastPriceAnimation};
    use egui::Color32;
    let ctx = egui::Context::default();
    let mut chart = chart(&[100.0], &[110.0]);
    chart.set_chart_type(ChartType::Line);
    let mut params = chart.chart_type_params().clone();
    params.styles.last_price_animation = LastPriceAnimation::OnDataUpdate;
    params.styles.crosshair_marker_radius = 5.0;
    chart.set_chart_type_params(params.clone());
    let color = params.styles.line.color;
    let circles = |shapes: Vec<Shape>, radius: f32| {
        shapes
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Circle(circle) if circle.radius == radius && circle.fill == color => {
                    Some(circle.center)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(circles(shapes(&ctx, &mut chart, 0.0, vec![]), 3.0).is_empty());
    let mut last = chart.bars(crate::widget::SeriesId::MAIN)[99].clone();
    last.close = 105.0;
    chart.update(crate::widget::SeriesId::MAIN, last);
    let map = chart.get_chart_mapping();
    assert_eq!(
        circles(shapes(&ctx, &mut chart, 1.0, vec![]), 3.0),
        vec![Pos2::new(map.idx_to_x(99), map.price_to_y(105.0))]
    );
    assert!(circles(shapes(&ctx, &mut chart, 3.7, vec![]), 3.0).is_empty());
    params.styles.last_price_animation = LastPriceAnimation::Continuous;
    chart.set_chart_type_params(params);
    assert_eq!(circles(shapes(&ctx, &mut chart, 5.0, vec![]), 3.0).len(), 1);

    let map = chart.get_chart_mapping();
    let hover = Pos2::new(map.idx_to_x(70), chart.last_rendered_price_rect.center().y);
    assert_eq!(
        circles(
            shapes(&ctx, &mut chart, 5.1, vec![Event::PointerMoved(hover)]),
            5.0
        ),
        vec![Pos2::new(map.idx_to_x(70), map.price_to_y(110.0))]
    );
    // On a gradient line the marker takes the colour of the segment starting at the hovered
    // bar, between the start and end colours, and the pulse at the newest bar the end colour.
    let (start, end) = (Color32::from_rgb(0, 0, 200), Color32::from_rgb(250, 0, 0));
    let mut gradient = chart.chart_type_params().clone();
    gradient.styles.line_gradient = true;
    gradient.styles.line_gradient_start = start;
    gradient.styles.line_gradient_end = end;
    chart.set_chart_type_params(gradient);
    let painted = shapes(&ctx, &mut chart, 5.15, vec![Event::PointerMoved(hover)]);
    let at_70 = Pos2::new(map.idx_to_x(70), map.price_to_y(110.0));
    let segment = painted
        .iter()
        .find_map(|shape| match shape {
            Shape::Path(path) if path.points[0].distance(at_70) < 0.5 => match path.stroke.color {
                egui::epaint::ColorMode::Solid(color) => Some(color),
                egui::epaint::ColorMode::UV(_) => None,
            },
            _ => None,
        })
        .unwrap();
    assert!(segment != start && segment != end, "{segment:?}");
    let fills = |radius: f32| {
        painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::Circle(dot) if dot.radius == radius => Some(dot.fill),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(fills(5.0).contains(&segment), "{:?}", fills(5.0));
    assert!(fills(3.0).contains(&end), "{:?}", fills(3.0));
    // Trailing whitespace leaves the pulse on the last valued bar; both dots use that
    // bar's own colour, and a hovered empty slot has no dot. Vary the hover height to
    // stay outside the price-action button beside the last bars.
    let mut bars = chart.bars(crate::widget::SeriesId::MAIN).to_vec();
    bars[98].colors = Some(Box::new(crate::model::BarColors {
        color: Some(Color32::GOLD),
        ..Default::default()
    }));
    bars[99] = crate::model::Bar::whitespace(bars[99].time);
    chart.set_data(crate::widget::SeriesId::MAIN, bars);
    let map = chart.get_chart_mapping();
    for (time, index, marker) in [(5.2, 98, true), (5.3, 99, false)] {
        let hover = Pos2::new(
            map.idx_to_x(index),
            chart.last_rendered_price_rect.center().y + if marker { 20.0 } else { -20.0 },
        );
        let painted = shapes(&ctx, &mut chart, time, vec![Event::PointerMoved(hover)]);
        for radius in [3.0, 5.0] {
            let dots: Vec<_> = painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::Circle(dot) if dot.radius == radius && dot.fill == Color32::GOLD => {
                        Some(dot.center)
                    }
                    _ => None,
                })
                .collect();
            let expected = if radius == 3.0 || marker {
                vec![Pos2::new(map.idx_to_x(98), map.price_to_y(110.0))]
            } else {
                Vec::new()
            };
            assert_eq!(dots, expected, "{radius} at {index}");
        }
    }
}

/// Crosshair marker options of one series: radius, fill, border colour and border width.
type MarkerStyle = (f32, Option<egui::Color32>, Option<egui::Color32>, f32);

/// Hovers bar 50 of a main line (blue, prices 0..100, radius 5 markers) and an added line
/// (green, prices 1000..3000, radius 7 markers) in the same pane or its own. `setup` runs
/// before the frame. Returns the marker circles, the hover x, and the main and added pane
/// rects.
fn hover_markers(
    kind: crate::model::ChartType,
    pane: bool,
    styles: (MarkerStyle, MarkerStyle),
    setup: impl FnOnce(&mut crate::widget::Chart, crate::widget::SeriesId),
) -> (Vec<egui::epaint::CircleShape>, f32, egui::Rect, egui::Rect) {
    use crate::model::{Bar, SeriesScale};
    use crate::widget::{SeriesId, SeriesOptions};
    use egui::Color32;

    let ctx = egui::Context::default();
    let mut chart = chart(&[10.0], &[25.0]);
    chart.config.show_volume = false;
    chart.config.background_color = Color32::LIGHT_GRAY;
    chart.chart_options.tooltip.enabled = false;
    chart.set_chart_type(kind);
    let mut params = chart.chart_type_params().clone();
    params.styles.line.color = Color32::BLUE;
    params.styles.step_line.color = Color32::BLUE;
    params.styles.line_with_markers.color = Color32::BLUE;
    params.styles.area.line.color = Color32::BLUE;
    params.styles.baseline.above.color = Color32::BLUE;
    params.styles.baseline.below.color = Color32::BLUE;
    let (main, extra) = styles;
    params.styles.crosshair_marker_radius = main.0;
    params.styles.crosshair_marker_fill = main.1;
    params.styles.crosshair_marker_border_color = main.2;
    params.styles.crosshair_marker_border_width = main.3;
    chart.set_chart_type_params(params);
    let added = chart.add_series(SeriesOptions {
        chart_type: kind,
        color: Color32::GREEN,
        up_color: Color32::GREEN,
        down_color: Color32::GREEN,
        scale: SeriesScale::Left,
        crosshair_marker_radius: extra.0,
        crosshair_marker_fill: extra.1,
        crosshair_marker_border_color: extra.2,
        crosshair_marker_border_width: extra.3,
        ..Default::default()
    });
    if pane {
        let id = chart.add_pane();
        assert!(chart.move_series_to_pane(added, id));
    }
    let times: Vec<_> = chart
        .bars(SeriesId::MAIN)
        .iter()
        .map(|bar| bar.time)
        .collect();
    chart.set_data(
        added,
        times
            .iter()
            .map(|time| Bar::from_value(*time, 2500.0))
            .collect(),
    );
    chart
        .series_price_scale_mut(SeriesId::MAIN)
        .unwrap()
        .set_range(0.0, 100.0);
    chart
        .series_price_scale_mut(added)
        .unwrap()
        .set_range(1000.0, 3000.0);
    setup(&mut chart, added);
    frame(&ctx, &mut chart, 0.0, vec![Event::PointerGone]);
    let map = chart.get_chart_mapping();
    let added_rect = if pane {
        chart
            .pane_layout
            .panes
            .iter()
            .find(|p| p.members.contains(&added))
            .unwrap()
            .rect
    } else {
        map.rect
    };
    let x = map.idx_to_x(50);
    let hover = Pos2::new(x, map.rect.center().y);
    let circles = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerMoved(hover)])
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Circle(circle) if circle.radius == 5.0 || circle.radius == 7.0 => Some(circle),
            _ => None,
        })
        .collect();
    (circles, x, map.rect, added_rect)
}

/// Each series styles its hovered circle independently, on its own scale and pane. On the
/// linear ranges, closes 25 and 2500 sit a quarter and three quarters up their pane.
#[test]
fn crosshair_marker_styles_follow_each_series_and_scale() {
    use crate::model::ChartType;
    use egui::{Color32, Stroke};

    let ring = crate::tokens::DESIGN_TOKENS.stroke.thick;
    // Each row: main and added styles, then the expected main and added circles, the added
    // one the same in the price pane and in a pane of its own. Hidden markers are `None`;
    // default rings match the chart background, which covers every pane.
    let rows: [(MarkerStyle, MarkerStyle, _, _); 5] = [
        (
            (5.0, None, None, ring),
            (7.0, None, None, ring),
            Some((Color32::BLUE, Stroke::new(ring, Color32::LIGHT_GRAY))),
            Some((Color32::GREEN, Stroke::new(ring, Color32::LIGHT_GRAY))),
        ),
        (
            (5.0, Some(Color32::GOLD), Some(Color32::MAGENTA), 3.0),
            (7.0, None, Some(Color32::CYAN), 0.0),
            Some((Color32::GOLD, Stroke::new(3.0, Color32::MAGENTA))),
            Some((Color32::GREEN, Stroke::NONE)),
        ),
        (
            (5.0, Some(Color32::TRANSPARENT), Some(Color32::RED), 1.0),
            (7.0, Some(Color32::YELLOW), None, 4.0),
            Some((Color32::TRANSPARENT, Stroke::new(1.0, Color32::RED))),
            Some((Color32::YELLOW, Stroke::new(4.0, Color32::LIGHT_GRAY))),
        ),
        (
            (5.0, None, None, -1.0),
            (7.0, None, None, f32::NAN),
            Some((Color32::BLUE, Stroke::NONE)),
            Some((Color32::GREEN, Stroke::NONE)),
        ),
        (
            (0.0, None, None, ring),
            (f32::NAN, None, None, ring),
            None,
            None,
        ),
    ];
    for kind in [
        ChartType::Line,
        ChartType::StepLine,
        ChartType::LineWithMarkers,
        ChartType::Area,
        ChartType::Baseline,
    ] {
        for pane in [false, true] {
            for (main, added, expect_main, expect_added) in rows {
                let (circles, x, main_rect, added_rect) =
                    hover_markers(kind, pane, (main, added), |_, _| {});
                for (radius, rect, fraction, expected) in [
                    (5.0, main_rect, 0.25, expect_main),
                    (7.0, added_rect, 0.75, expect_added),
                ] {
                    let found = circles.iter().find(|circle| circle.radius == radius);
                    let case = format!("{kind:?}, pane {pane}, {main:?} {added:?}");
                    let Some((fill, stroke)) = expected else {
                        assert!(found.is_none(), "{case}: {found:?}");
                        continue;
                    };
                    let circle = found.unwrap_or_else(|| panic!("{case}: {circles:?}"));
                    let at = Pos2::new(x, rect.bottom() - fraction * rect.height());
                    assert!(circle.center.distance(at) < 0.01, "{case}: {circle:?}");
                    assert_eq!((circle.fill, circle.stroke), (fill, stroke), "{case}");
                }
            }
        }
    }
}

/// Hidden series, a hidden crosshair, and a hovered time without a valued bar draw no marker
/// for the affected series only.
#[test]
fn crosshair_marker_is_suppressed_for_hidden_and_missing_bars() {
    use crate::model::{Bar, ChartType};
    use crate::widget::SeriesId;

    let style = (5.0, None, None, 2.0);
    let added_style = (7.0, None, None, 2.0);
    for pane in [false, true] {
        // (hide main, hide added, hide crosshair, empty main bar, empty added bar) and the
        // radii that remain.
        let cases: [([bool; 5], &[f32]); 5] = [
            ([true, false, false, false, false], &[7.0]),
            ([false, true, false, false, false], &[5.0]),
            ([false, false, true, false, false], &[]),
            ([false, false, false, true, false], &[7.0]),
            ([false, false, false, false, true], &[5.0]),
        ];
        for (flags, radii) in cases {
            let (circles, ..) = hover_markers(
                ChartType::Line,
                pane,
                (style, added_style),
                |chart, added| {
                    chart.set_main_series_visible(!flags[0]);
                    chart.set_series_visible(added, !flags[1]);
                    if flags[2] {
                        chart.chart_options.crosshair.style = crate::config::CrosshairStyle::Hidden;
                    }
                    for (id, empty) in [(SeriesId::MAIN, flags[3]), (added, flags[4])] {
                        let mut bars = chart.bars(id).to_vec();
                        if empty {
                            bars[50] = Bar::whitespace(bars[50].time);
                        }
                        chart.set_data(id, bars);
                    }
                },
            );
            let mut found: Vec<f32> = circles.iter().map(|circle| circle.radius).collect();
            found.sort_by(f32::total_cmp);
            assert_eq!(found, radii, "pane {pane}, {flags:?}");
        }
    }
}

/// Held values appear only for a pressed pointer and disappear on release or disable. A
/// hidden crosshair keeps them and shows no axis label while the pointer is held. Without its
/// own long press, a finger holds values as the mouse button does.
#[test]
fn held_values_follow_press_release_and_switch() {
    for touch in [false, true] {
        for (_, theme) in crate::theme::presets() {
            let ctx = egui::Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            let mut chart = chart(&[100.0], &[110.0, 120.0]);
            chart.config.bullish_color = egui::Color32::BLUE;
            chart.config.background_color = egui::Color32::WHITE;
            chart.config.show_ohlc_info = true;
            chart.chart_options.crosshair.style = crate::config::CrosshairStyle::Hidden;
            chart.chart_options.tooltip.on_long_press = true;
            if touch {
                chart.chart_options.tooltip.touch_long_press = false;
            }
            #[cfg(feature = "studies")]
            chart.add_indicator(Box::new(crate::studies::SMA::new(3)));
            frame(&ctx, &mut chart, 0.0, vec![]);
            let map = chart.get_chart_mapping();
            let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
            for (step, enabled, pressed, expected, volume_details) in [
                (1, true, false, false, false),
                (2, true, true, true, false),
                (3, true, true, true, true),
                (4, true, false, false, false),
                (5, false, true, false, false),
                (6, false, false, false, false),
            ] {
                chart.set_tooltip_enabled(enabled);
                chart.chart_options.tooltip.show_volume_details = volume_details;
                let mut events = vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ];
                if touch {
                    events.insert(
                        0,
                        Event::Touch {
                            device_id: egui::TouchDeviceId(1),
                            id: egui::TouchId(1),
                            phase: if pressed {
                                egui::TouchPhase::Start
                            } else {
                                egui::TouchPhase::End
                            },
                            pos,
                            force: None,
                        },
                    );
                }
                let painted = shapes(&ctx, &mut chart, step as f64 * 0.1, events);
                let labels: Vec<_> = painted
                    .iter()
                    .filter_map(|shape| match shape {
                        Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    labels.contains(&"Open"),
                    expected,
                    "touch {touch}, step {step}: {labels:?}"
                );
                assert_eq!(chart.axis_hover, None, "touch {touch}, step {step}");
                assert!(painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                    if text.galley.text() == "O 100.00" && text.fallback_color == egui::Color32::BLUE)));
                if expected {
                    assert_eq!(
                        labels.iter().any(|label| label.starts_with("Volume:")),
                        volume_details && cfg!(feature = "studies"),
                        "volume study details are opt-in"
                    );
                    assert!(labels.contains(&"Time"));
                    assert!(labels.contains(&"Change"));
                    assert!(labels.contains(&"Vol"));
                    #[cfg(feature = "studies")]
                    {
                        assert!(
                            labels.contains(&"SMA: SMA(3)"),
                            "other study values remain visible"
                        );
                        assert!(
                            chart
                                .study_values_at(50)
                                .iter()
                                .any(|row| row.study == "Volume")
                        );
                    }
                    let legend = labels
                        .iter()
                        .position(|label| *label == "O 100.00")
                        .unwrap();
                    let tooltip = labels.iter().position(|label| *label == "Open").unwrap();
                    assert!(
                        tooltip > legend,
                        "the floating readout must paint above the legend"
                    );
                    assert!(painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                        if text.galley.text() == "110.00" && text.galley.job.sections[0].format.color == egui::Color32::BLUE)));
                }
            }
        }
    }
}

/// The floating card, hovered or held, lists the time and the change only while their switches
/// are on.
#[test]
fn floating_values_follow_the_time_and_change_switches() {
    for held in [false, true] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0, 120.0]);
        chart.chart_options.tooltip.on_long_press = held;
        frame(&ctx, &mut chart, 0.0, vec![]);
        let map = chart.get_chart_mapping();
        let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
        for (step, (time, change)) in [(true, true), (false, true), (true, false), (false, false)]
            .into_iter()
            .enumerate()
        {
            chart.chart_options.tooltip.show_time = time;
            chart.chart_options.tooltip.show_change = change;
            let mut events = vec![Event::PointerMoved(pos)];
            if held {
                events.push(Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                });
            }
            let painted = shapes(&ctx, &mut chart, (step + 1) as f64 * 0.1, events);
            let shown = |label: &str| {
                painted
                    .iter()
                    .any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == label))
            };
            assert!(shown("Open"), "held {held}, step {step}");
            assert_eq!(
                (shown("Time"), shown("Change")),
                (time, change),
                "held {held}, step {step}"
            );
        }
    }
}

/// The floating and the tracking readout, hovered or held, list study rows only while their
/// Studies switch is on, and keep their other fields while it is off.
#[cfg(feature = "studies")]
#[test]
fn readout_study_rows_follow_the_studies_switch() {
    use crate::config::TooltipMode;
    for mode in [TooltipMode::Floating, TooltipMode::Tracking] {
        for held in [false, true] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[100.0], &[110.0, 120.0]);
            chart.add_indicator(Box::new(crate::studies::SMA::new(3)));
            let mut options = chart.chart_options().clone();
            options.tooltip.mode = mode;
            options.tooltip.on_long_press = held;
            chart.set_chart_options(options);
            frame(&ctx, &mut chart, 0.0, vec![]);
            let map = chart.get_chart_mapping();
            let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
            for (step, studies) in [true, false, true].into_iter().enumerate() {
                let mut options = chart.chart_options().clone();
                options.tooltip.show_indicators = studies;
                chart.set_chart_options(options);
                let mut events = vec![Event::PointerMoved(pos)];
                if held {
                    events.push(Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    });
                }
                let texts: Vec<_> = shapes(&ctx, &mut chart, (step + 1) as f64 * 0.1, events)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        Shape::Text(text) => Some(text.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
                let case = format!("{mode:?}, held {held}, step {step}: {texts:?}");
                assert_eq!(
                    texts.iter().any(|text| text.contains("SMA: SMA(3)")),
                    studies,
                    "{case}"
                );
                assert!(
                    texts
                        .iter()
                        .any(|text| text == "Open" || text.contains("O: ")),
                    "{case}"
                );
            }
        }
    }
}

/// An added series' status row reads the bar the main values read: the latest one until a
/// touch hold engages, then the held bar for as long as the readout stays latched.
#[test]
fn added_series_row_follows_the_held_readout() {
    use crate::model::Bar;
    use crate::widget::{SeriesId, SeriesOptions};
    use egui::TouchPhase::{End, Start};

    let ctx = egui::Context::default();
    ctx.options_mut(|options| options.input_options.max_click_duration = 0.3);
    let mut chart = chart(&[100.0], &[110.0, 120.0]);
    chart.chart_options.tooltip.long_press_delay = std::time::Duration::from_millis(800);
    chart.chart_options.tooltip.touch_exit_mode = crate::config::TouchTrackingExitMode::OnNextTap;
    let id = chart.add_series(SeriesOptions {
        name: "CMP".into(),
        ..Default::default()
    });
    // Bar `i` of the series closes at 200 + i.
    let bars = chart
        .bars(SeriesId::MAIN)
        .iter()
        .enumerate()
        .map(|(i, bar)| Bar::from_value(bar.time, 200.0 + i as f64))
        .collect();
    chart.set_data(id, bars);
    frame(&ctx, &mut chart, 0.0, vec![]);
    let map = chart.get_chart_mapping();
    let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
    let touch = |phase| {
        vec![
            Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase,
                pos,
                force: None,
            },
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: phase == Start,
                modifiers: Default::default(),
            },
        ]
        .into_iter()
        .chain((phase == End).then_some(Event::PointerGone))
        .collect()
    };
    // Bar 50 closes at 110 and its series bar at 250; bar 99 at 120 and 299.
    for (time, events, close, series) in [
        (1.0, touch(Start), "C 120.00", "299.00"),
        (1.81, vec![], "C 110.00", "250.00"),
        (2.0, touch(End), "C 110.00", "250.00"),
        (2.1, vec![], "C 110.00", "250.00"),
    ] {
        let shapes = shapes(&ctx, &mut chart, time, events);
        // The status line's texts, left of the price axis' labels.
        let right = chart.get_rendered_price_rect().right();
        let texts: Vec<_> = shapes
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) if text.pos.x < right => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(
            [close, "CMP", series]
                .iter()
                .all(|wanted| texts.iter().any(|text| text == wanted)),
            "time {time}: {texts:?}"
        );
    }
}

/// On a Heikin Ashi chart the status line and tooltip describe the drawn candle.
/// Bars alternate between open 150, close 151 and open 146.5, close 147.5, with lows at the opens
/// and highs at the closes, so the averaged closes alternate between 150.5 and 147. The averaged
/// opens settle where e = (o + 147) / 2 and o = (e + 150.5) / 2: bar 50 opens at
/// 444.5 / 3 = 148.17, its low, and closes at 150.50, 3.50 or 2.38% above the averaged 147 before
/// it. Studies keep the source closes: SMA(2) at bar 50 is (147.5 + 151) / 2 = 149.25.
#[test]
fn heikin_ashi_readouts_describe_the_drawn_candle() {
    let ctx = egui::Context::default();
    let mut chart = chart(&[150.0, 146.5], &[151.0, 147.5]);
    chart.set_chart_type(crate::model::ChartType::Heikin);
    #[cfg(feature = "studies")]
    let average = chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
    frame(&ctx, &mut chart, 0.0, vec![]);
    let map = chart.get_chart_mapping();
    let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
    let texts: Vec<_> = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerMoved(pos)])
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    for expected in [
        "O 148.17",
        "H 151.00",
        "L 148.17",
        "C 150.50",
        "+3.50 (+2.38%)",
        // The tooltip's open and close.
        "148.17",
        "150.50",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "{expected}: {texts:?}"
        );
    }
    #[cfg(feature = "studies")]
    assert_eq!(chart.indicator_value_at(average, 50), Some((0, 149.25)));
}

/// Without volume decimals the floating readout, the tracking bar and, in builds without
/// studies, the volume tag write a bar's volume as the legend does: no decimals below a
/// thousand, so 999 reads 999 and 0.375 reads 0, not 999.00 and 0.38.
#[test]
fn volume_readouts_write_the_legend_text_without_volume_decimals() {
    use crate::config::TooltipMode;
    for (volume, text) in [(999.0, "999"), (0.375, "0")] {
        for mode in [TooltipMode::Floating, TooltipMode::Tracking] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[100.0], &[110.0]);
            let mut bars = chart.state.data().bars.clone();
            bars.last_mut().unwrap().volume = volume;
            chart.set_data(crate::widget::SeriesId::MAIN, bars);
            // With studies a volume study replaces the legend's volume field and the tag.
            chart.config.show_volume = cfg!(not(feature = "studies"));
            chart.config.show_legend_volume = true;
            chart.chart_options.tooltip.mode = mode;
            frame(&ctx, &mut chart, 0.0, vec![]);
            let map = chart.get_chart_mapping();
            let price = chart.last_rendered_price_rect;
            let pos = Pos2::new(map.idx_to_x(99), price.center().y);
            let texts: Vec<_> = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerMoved(pos)])
                .into_iter()
                .filter_map(|shape| match shape {
                    Shape::Text(shape) => Some((shape.galley.text().to_owned(), shape.pos.x)),
                    _ => None,
                })
                .collect();
            let legend = format!("Vol {text}");
            assert!(
                texts.iter().any(|(shown, _)| *shown == legend),
                "{volume} {mode:?}: {texts:?}"
            );
            let readout = match mode {
                // The card paints each label, then its value.
                TooltipMode::Floating => texts
                    .windows(2)
                    .any(|pair| pair[0].0 == "Vol" && pair[1].0 == text),
                // The bar joins its parts with three spaces.
                _ => texts.iter().any(|(shown, _)| {
                    shown
                        .split("   ")
                        .any(|part| part.strip_prefix("Vol: ") == Some(text))
                }),
            };
            assert!(readout, "{volume} {mode:?}: {texts:?}");
            #[cfg(not(feature = "studies"))]
            assert!(
                texts
                    .iter()
                    .any(|(shown, x)| shown == text && *x >= price.right()),
                "{volume} {mode:?} tag: {texts:?}"
            );
        }
    }
}

/// Over the volume area the crosshair label writes the volume as the volume tag does: in the
/// host's volume format, else with the instrument's volume decimals and at least two in K, M and
/// B values, else in automatic volume units. 1,111,111 is 1.111111M, so it reads 1.11M without
/// volume decimals and at 0 or 1, 1.111M at 3 and 1.1111M in a host format of 4 decimals.
#[test]
fn volume_overlay_crosshair_label_writes_the_volume_rule() {
    // Volume decimals, the precision of a host volume format, the label.
    for (decimals, host, expected) in [
        (None, None, "1.11M"),
        (Some(0), None, "1.11M"),
        (Some(1), None, "1.11M"),
        (Some(3), None, "1.111M"),
        (None, Some(4), "1.1111M"),
    ] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0]);
        let mut bars = chart.state.data().bars.clone();
        bars.last_mut().unwrap().volume = 1_234_567.0;
        chart.set_data(crate::widget::SeriesId::MAIN, bars);
        chart.set_instrument(decimals.map(|decimals| {
            crate::model::Instrument::new("SAMPLE").with_volume_decimals(decimals)
        }));
        if let Some(precision) = host {
            chart.set_volume_formatter(Some(std::sync::Arc::new(crate::scales::VolumeFormatter {
                precision,
            })));
        }
        frame(&ctx, &mut chart, 0.0, vec![]);
        let map = chart.host_events.volume_map.expect("volume area");
        let pos = Pos2::new(
            chart.get_chart_mapping().idx_to_x(99),
            map.price_to_y(1_111_111.0),
        );
        assert!(chart.last_rendered_volume_rect.contains(pos));
        let price = chart.last_rendered_price_rect;
        let texts: Vec<_> = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerMoved(pos)])
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Text(shape) if shape.pos.x >= price.right() => {
                    Some(shape.galley.text().to_owned())
                }
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|text| text == expected),
            "{decimals:?} {host:?}: {texts:?}"
        );
    }
}

/// Default options track a touch held for its delay, keep its values until the next tap and
/// leave mouse hover unchanged; `OnTouchEnd` exits on release. Short taps, cancelled contacts
/// and a pan started before the delay cannot latch a readout.
#[test]
fn touch_readout_tracks_and_exits_without_following_the_live_edge() {
    use crate::config::TouchTrackingExitMode;
    use egui::TouchPhase::{Cancel, End, Move, Start};

    for panes in [false, true] {
        // None keeps the default exit.
        for mode in [None, Some(TouchTrackingExitMode::OnTouchEnd)] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.input_options.max_click_duration = 0.3);
            let mut chart = chart(&[100.0], &[110.0, 120.0]);
            chart.config.show_volume = false;
            #[cfg(feature = "studies")]
            chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
            chart.chart_options.tooltip.long_press_delay = std::time::Duration::from_millis(800);
            if let Some(mode) = mode {
                chart.chart_options.tooltip.touch_exit_mode = mode;
            }
            chart.chart_options.crosshair.vert_line_color = egui::Color32::MAGENTA;
            let pane_series = panes.then(|| {
                let id = chart.add_series(Default::default());
                chart.set_data(id, chart.bars(crate::widget::SeriesId::MAIN).to_vec());
                let pane = chart.add_pane();
                assert!(chart.move_series_to_pane(id, pane));
                id
            });
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart.apply_synced_time_scale(6.0, -10.0);
            frame(&ctx, &mut chart, 0.1, vec![]);
            let viewport = chart.get_time_scale_state();
            let map = chart.get_chart_mapping();
            let y = pane_series.map_or(map.rect.center().y, |id| {
                chart.series_price_map(id).unwrap().price_to_y(115.0)
            });
            let point = |index| Pos2::new(map.idx_to_x(index), y);
            let touch = |phase, index| {
                let pos = point(index);
                let mut events = vec![
                    Event::Touch {
                        device_id: egui::TouchDeviceId(1),
                        id: egui::TouchId(1),
                        phase,
                        pos,
                        force: None,
                    },
                    Event::PointerMoved(pos),
                ];
                if phase != Move {
                    events.push(Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: phase == Start,
                        modifiers: Default::default(),
                    });
                }
                if matches!(phase, End | Cancel) {
                    events.push(Event::PointerGone);
                }
                events
            };
            let latched = mode.is_none();
            let jitter = point(50) + egui::vec2(2.0, 1.0);
            for (time, events, expected, index) in [
                (1.0, touch(Start, 50), false, 50),
                (
                    1.4,
                    vec![
                        Event::Touch {
                            device_id: egui::TouchDeviceId(1),
                            id: egui::TouchId(1),
                            phase: Move,
                            pos: jitter,
                            force: None,
                        },
                        Event::PointerMoved(jitter),
                    ],
                    false,
                    50,
                ),
                (1.7, vec![], false, 50),
                (1.81, vec![], true, 50),
                (1.9, touch(Move, 54), true, 54),
                (2.0, touch(End, 55), latched, 55),
                (2.1, vec![], latched, 55),
                (2.2, touch(Start, 60), latched, 55),
                (2.3, touch(End, 60), false, 60),
                (3.0, touch(Start, 50), false, 50),
                (3.1, touch(End, 50), false, 50),
                (4.0, touch(Start, 50), false, 50),
                (4.81, vec![], true, 50),
                (4.9, touch(Cancel, 50), false, 50),
                (5.8, vec![], false, 50),
                (6.0, touch(Start, 50), false, 50),
                (6.1, touch(Cancel, 50), false, 50),
                (6.9, vec![], false, 50),
                (7.0, touch(Start, 50), false, 50),
                (7.81, vec![], true, 50),
                (
                    7.9,
                    vec![Event::Touch {
                        device_id: egui::TouchDeviceId(1),
                        id: egui::TouchId(2),
                        phase: Start,
                        pos: point(60),
                        force: None,
                    }],
                    false,
                    50,
                ),
                (8.8, vec![], false, 50),
                (
                    8.9,
                    vec![Event::Touch {
                        device_id: egui::TouchDeviceId(1),
                        id: egui::TouchId(2),
                        phase: End,
                        pos: point(60),
                        force: None,
                    }],
                    false,
                    50,
                ),
                (9.0, touch(End, 50), false, 50),
            ] {
                let painted = shapes(&ctx, &mut chart, time, events);
                assert_eq!(
                    painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                        if text.galley.text() == "Open")),
                    expected,
                    "{mode:?}, panes {panes}, time {time}"
                );
                assert_eq!(
                    painted.iter().any(|shape| matches!(shape,
                        Shape::LineSegment { points, stroke }
                            if stroke.color == egui::Color32::MAGENTA && points[0].x == points[1].x
                    )),
                    expected,
                    "crosshair: {mode:?}, panes {panes}, time {time}"
                );
                if expected {
                    assert_eq!(chart.last_hover_bar_idx, Some(index as f64));
                    let close = chart.state.shown()[index].close;
                    assert!(painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                        if text.galley.text() == format!("{close:.2}"))));
                    #[cfg(feature = "studies")]
                    for label in ["SMA", "115.00"] {
                        // Alternating closes of 110 and 120 average to 115 at every held bar.
                        assert!(
                            painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                            if text.galley.text() == label)),
                            "study {label}: {mode:?}, panes {panes}, time {time}"
                        );
                    }
                    // The held layout lists the change, as the mouse hover card below does.
                    assert!(
                        painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                            if text.galley.text() == "Change")),
                        "held layout: {mode:?}, panes {panes}, time {time}"
                    );
                }
                assert_eq!(chart.get_time_scale_state(), viewport, "time {time}");
                assert!(!chart.tracking_mode_active);
                assert!(
                    chart.take_right_click().is_none(),
                    "a hold belongs to the readout"
                );
            }
            // A mouse shows values on hover, without a held button, while touch holds.
            let hover = shapes(&ctx, &mut chart, 9.5, vec![Event::PointerMoved(point(60))]);
            for label in ["Open", "Change"] {
                assert!(
                    hover.iter().any(|shape| matches!(shape, Shape::Text(text)
                        if text.galley.text() == label)),
                    "mouse hover {label}: {mode:?}, panes {panes}"
                );
            }
            frame(&ctx, &mut chart, 10.0, touch(Start, 50));
            frame(&ctx, &mut chart, 10.1, touch(Move, 54));
            for (time, events) in [(10.9, vec![]), (11.0, touch(End, 54)), (11.1, vec![])] {
                let painted = shapes(&ctx, &mut chart, time, events);
                assert!(
                    !painted.iter().any(|shape| matches!(shape, Shape::Text(text)
                    if text.galley.text() == "Open")),
                    "a pan cannot become a hold"
                );
            }
            if !panes {
                assert_ne!(
                    chart.get_time_scale_state(),
                    viewport,
                    "touch panning still works"
                );
            }
        }
    }
}

#[test]
fn runtime_options_size_and_crosshair_position_apply_to_a_built_chart() {
    let ctx = egui::Context::default();
    let mut chart = chart(&[100.0], &[200.0]);
    frame(&ctx, &mut chart, 0.0, Vec::new());
    // Unrelated options keep the view; new bounds clamp it; spacing and offset apply.
    chart.apply_synced_time_scale(3.0, -20.0);
    let mut options = chart.chart_options().clone();
    options.crosshair.mode = crate::config::CrosshairMode::Magnet;
    chart.set_chart_options(options.clone());
    assert_eq!(chart.get_time_scale_state(), (3.0, -20.0));
    // Invalid options retain the configured values, even after a pan and repeated applies.
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for field in 0..3 {
            let mut invalid_options = options.clone();
            match field {
                0 => invalid_options.time_scale.right_offset = invalid,
                1 => invalid_options.time_scale.right_offset_pixels = Some(invalid),
                _ => invalid_options.time_scale.bar_spacing = invalid,
            }
            chart.apply_synced_time_scale(3.0, -30.0);
            for _ in 0..3 {
                chart.set_chart_options(invalid_options.clone());
                assert_eq!(
                    chart.get_time_scale_state(),
                    (3.0, -30.0),
                    "{field}, {invalid}"
                );
            }
            assert_eq!(chart.chart_options(), &options);
            chart = chart.with_chart_options(invalid_options);
            assert_eq!(chart.chart_options(), &options);
            chart.apply_synced_time_scale(3.0, -30.0);
            chart.set_chart_options(chart.chart_options().clone());
            assert_eq!(chart.get_time_scale_state(), (3.0, -30.0));
        }
    }
    chart.apply_synced_time_scale(3.0, -20.0);
    options.time_scale.min_bar_spacing = 4.0;
    chart.set_chart_options(options.clone());
    assert_eq!(chart.get_time_scale_state(), (4.0, -20.0));
    options.time_scale.bar_spacing = 8.0;
    options.time_scale.right_offset = 5.0;
    chart.set_chart_options(options.clone());
    assert_eq!(chart.get_time_scale_state(), (8.0, 5.0));
    assert_eq!(chart.chart_options(), &options);

    chart.set_size(Some(egui::vec2(300.0, 200.0)));
    frame(&ctx, &mut chart, 0.1, Vec::new());
    let plot = chart.get_rendered_price_rect();
    assert!(plot.max.x < 300.0 && plot.max.y < 200.0 && plot.width() > 200.0);
    chart.set_size(None);

    // The price label follows the host's price, which no axis tick shows.
    let time = chart.state.shown()[50].time;
    let label = |chart: &mut crate::widget::Chart, t| {
        shapes(&ctx, chart, t, Vec::new())
            .iter()
            .any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == "137.50"))
    };
    chart.set_crosshair_position(Some((time, 137.5)));
    assert!(label(&mut chart, 0.2));
    chart.set_synced_crosshair_time(Some(time));
    assert!(!label(&mut chart, 0.3));
}

#[test]
fn hovered_series_draw_above_the_others_when_enabled() {
    use crate::studies::{CustomIndicator, IndicatorValue};
    use egui::Color32;
    let levels = [
        (150.0, Color32::from_rgb(201, 1, 1)),
        (170.0, Color32::from_rgb(1, 201, 1)),
    ];
    let ctx = egui::Context::default();
    let mut chart = chart(&[100.0], &[200.0]);
    chart.chart_options.tooltip.enabled = false;
    // The steps count the studies and the added series only.
    chart.config_mut().show_volume = false;
    let mut study_ids = Vec::new();
    for (level, color) in levels {
        study_ids.push(
            chart.add_indicator(Box::new(
                CustomIndicator::new("Level", move |bars| {
                    vec![IndicatorValue::Single(level); bars.len()]
                })
                .with_color(color),
            )),
        );
    }
    let added_color = Color32::from_rgb(1, 1, 201);
    let added = chart.add_series(crate::widget::SeriesOptions {
        color: added_color,
        ..Default::default()
    });
    let bars = chart
        .bars(crate::widget::SeriesId::MAIN)
        .iter()
        .map(|bar| crate::model::Bar::from_value(bar.time, 130.0))
        .collect();
    chart.set_data(added, bars);
    frame(&ctx, &mut chart, 0.0, Vec::new());
    let map = chart.get_chart_mapping();
    let candle = chart.config().bullish_color;
    let first = |shapes: &[Shape], color| {
        shapes.iter().position(|shape| match shape {
            Shape::Rect(rect) => rect.fill == color,
            Shape::LineSegment { stroke, .. } => stroke.color == color,
            Shape::Path(path) => path.stroke.color == egui::epaint::ColorMode::Solid(color),
            Shape::Mesh(mesh) => mesh.vertices.iter().any(|vertex| vertex.color == color),
            _ => false,
        })
    };
    // (enabled, hovered price, colours from the bottom up)
    for (t, (enabled, price, order)) in [
        (
            false,
            120.0,
            [candle, added_color, levels[0].1, levels[1].1],
        ),
        (true, 120.0, [added_color, levels[0].1, levels[1].1, candle]),
        (true, 150.0, [candle, added_color, levels[1].1, levels[0].1]),
        (true, 130.0, [candle, levels[0].1, levels[1].1, added_color]),
    ]
    .into_iter()
    .enumerate()
    {
        let t = t as f64;
        chart.chart_options.hovered_series_on_top = enabled;
        let pointer = || {
            vec![Event::PointerMoved(Pos2::new(
                map.idx_to_x(90),
                map.price_to_y(price),
            ))]
        };
        frame(&ctx, &mut chart, t + 0.1, pointer());
        let painted = shapes(&ctx, &mut chart, t + 0.2, pointer());
        let positions = order.map(|color| first(&painted, color).unwrap());
        assert!(positions.is_sorted(), "{enabled} {price}: {positions:?}");
    }
    let bars_at = |price| {
        chart
            .bars(crate::widget::SeriesId::MAIN)
            .iter()
            .map(|bar| crate::model::Bar::from_value(bar.time, price))
            .collect::<Vec<_>>()
    };
    let overlapping = bars_at(150.0);
    let original = bars_at(130.0);
    chart.set_data(added, overlapping);
    for (step, order, expected) in [
        (
            0,
            crate::widget::VisualOrder::SendBackward,
            crate::widget::ChartElementId::Series(added),
        ),
        (
            1,
            crate::widget::VisualOrder::BringToFront,
            crate::widget::ChartElementId::Indicator(study_ids[0]),
        ),
    ] {
        assert!(chart.reorder_indicator(study_ids[0], order));
        chart.drain_events().for_each(drop);
        frame(
            &ctx,
            &mut chart,
            4.1 + step as f64 * 0.1,
            vec![Event::PointerMoved(Pos2::new(
                map.idx_to_x(90),
                map.price_to_y(150.0),
            ))],
        );
        assert!(
            chart.drain_events().any(|event| matches!(event,
                crate::widget::ChartEvent::CrosshairMoved(Some(pointer))
                    if pointer.target == Some(crate::widget::PointerTarget::Element(expected))
            )),
            "visual order {order:?}"
        );
    }
    chart.set_data(added, original);
    let pane = chart.add_pane();
    for id in study_ids.iter().copied().chain([added]) {
        assert!(chart.move_series_to_pane(id, pane));
    }
    for (step, (enabled, price, order)) in [
        (false, 150.0, [levels[0].1, levels[1].1, added_color]),
        (true, 150.0, [levels[1].1, added_color, levels[0].1]),
        (true, 130.0, [levels[0].1, levels[1].1, added_color]),
    ]
    .into_iter()
    .enumerate()
    {
        chart.chart_options.hovered_series_on_top = enabled;
        frame(&ctx, &mut chart, 5.0 + step as f64, vec![]);
        let map = chart.series_price_map(added).unwrap();
        let pos = Pos2::new(
            chart.get_chart_mapping().idx_to_x(90),
            map.price_to_y(price),
        );
        let painted = shapes(
            &ctx,
            &mut chart,
            5.1 + step as f64,
            vec![Event::PointerMoved(pos)],
        );
        let positions = order.map(|color| first(&painted, color).unwrap());
        assert!(
            positions.is_sorted(),
            "pane {enabled} {price}: {positions:?}"
        );
    }
}

/// The crosshair's time label names the bar nearest the pointer, and a chart that follows
/// another one's index names the same bar. The bars are daily from 2023-11-14, so bar 50 is
/// 3 Jan 2024 and bar 51 is 4 Jan 2024; 0.7 of a bar past the centre of bar 50 is nearer to 51.
#[test]
fn crosshair_time_label_names_the_nearest_bar() {
    use crate::model::{ChartType, ChartTypeParams};
    let mut highs = vec![120.0; 100];
    highs[99] = 3120.0;
    // (type, highs, element index, pointer over chart, synced index, expected label)
    for case in [
        (
            ChartType::Candles,
            &[200.0][..],
            50,
            true,
            None,
            "Jan 04, 2024",
            false,
        ),
        (
            ChartType::Candles,
            &[200.0][..],
            50,
            false,
            Some(50.7),
            "Jan 04, 2024",
            false,
        ),
        #[cfg(feature = "studies")]
        (
            ChartType::Candles,
            &[200.0][..],
            50,
            true,
            None,
            "Jan 04, 2024",
            true,
        ),
        // Bar 99 alone completes 300 bricks, all dated 21 February 2024.
        (
            ChartType::Renko,
            highs.as_slice(),
            250,
            true,
            None,
            "Feb 21, 2024",
            false,
        ),
    ] {
        let (kind, highs, index, pointer, synced, expected, panes) = case;
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], highs);
        chart.chart_options.tooltip.enabled = false;
        #[cfg(feature = "studies")]
        if panes {
            chart.add_indicator(Box::new(crate::studies::RSI::new(14)));
            chart.add_indicator(Box::new(crate::studies::MACD::new(12, 26, 9)));
        }
        chart.set_chart_type(kind);
        chart.set_chart_type_params(ChartTypeParams {
            renko_brick_size: 10.0,
            ..Default::default()
        });
        chart.set_synced_crosshair_bar_idx(synced);
        frame(&ctx, &mut chart, 0.0, Vec::new());
        let map = chart.get_chart_mapping();
        let hover = Pos2::new(
            map.idx_to_x(index) + 0.7 * map.bar_spacing,
            map.rect.center().y,
        );
        let events = || {
            pointer
                .then_some(Event::PointerMoved(hover))
                .into_iter()
                .collect()
        };
        frame(&ctx, &mut chart, 0.1, events());
        let painted = shapes(&ctx, &mut chart, 0.2, events());
        let labels: Vec<_> = painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) if text.galley.text().ends_with(", 2024") => {
                    if panes {
                        let bottom = chart
                            .get_rendered_indicator_panes()
                            .last()
                            .unwrap()
                            .panel_rect
                            .bottom();
                        assert!(text.pos.y >= bottom, "time tag above lowest pane");
                    }
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            })
            .collect();
        assert_eq!(labels, [expected], "{case:?}");
        let time = chart.state.shown()[index + 1].time;
        assert_eq!(chart.format_time(time), expected, "host readout: {case:?}");
    }
}

/// Dragging a drawing or a box-zoom selection raises no value readout in either tooltip mode,
/// so the area around the drawing or inside the selection stays visible, and the readout
/// returns on the next hover or hold.
#[cfg(feature = "drawings")]
#[test]
fn drawing_drag_hides_the_value_readout() {
    use crate::drawings::{Drawing, DrawingToolType};
    for (box_zoom, on_long_press) in [(false, false), (false, true), (true, false), (true, true)] {
        let row = format!("box zoom {box_zoom}, on_long_press {on_long_press}");
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[120.0]);
        chart.config.show_ohlc_info = true;
        chart.chart_options.tooltip.on_long_press = on_long_press;
        chart.chart_options.tooltip.show_time = false;
        frame(&ctx, &mut chart, 0.0, vec![]);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let shows_readout = |painted: &[Shape]| {
            painted
                .iter()
                .any(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == "Open"))
        };
        let rect = chart.last_rendered_price_rect;
        let mut drawing = None;
        let (start, end) = if box_zoom {
            // Up and to the left, so that the card beside the pointer lies inside the selection.
            chart.set_zoom_mode(true);
            let start = rect.center() + egui::vec2(120.0, 100.0);
            (start, start - egui::vec2(240.0, 200.0))
        } else {
            let time = chart.state.shown()[50].time;
            drawing = Some(
                chart
                    .create_drawing(
                        Drawing::new(0, DrawingToolType::HorizontalLine),
                        &[(time, 110.0)],
                    )
                    .unwrap(),
            );
            frame(&ctx, &mut chart, 0.1, vec![]);
            let map = chart.get_chart_mapping();
            let start = Pos2::new(map.idx_to_x(50), chart.last_price_map.price_to_y(110.0));
            (start, start + egui::vec2(0.0, 20.0))
        };

        let pressed = shapes(
            &ctx,
            &mut chart,
            0.2,
            vec![Event::PointerMoved(start), button(start, true)],
        );
        let dragged = shapes(&ctx, &mut chart, 0.3, vec![Event::PointerMoved(end)]);
        assert_eq!(
            chart.drawings.dragging_handle().map(|(drawing, _)| drawing),
            drawing,
            "{row}: the drawing drag started"
        );
        if box_zoom {
            assert!(chart.box_zoom.active, "{row}: the selection started");
            assert!(
                !shows_readout(&pressed),
                "{row}: readout painted on the press"
            );
        }
        assert!(
            !shows_readout(&dragged),
            "{row}: readout painted during the drag"
        );

        frame(&ctx, &mut chart, 0.4, vec![button(end, false)]);
        assert_eq!(chart.drawings.dragging_handle(), None, "{row}");
        assert!(
            !chart.is_zoom_mode_active(),
            "{row}: the zoom ends the mode"
        );
        let at = rect.center();
        let after = shapes(
            &ctx,
            &mut chart,
            0.5,
            vec![Event::PointerMoved(at), button(at, true)],
        );
        assert!(
            shows_readout(&after),
            "{row}: readout returns after the drag"
        );
    }
}

/// A host-positioned value tag sits in its target's column, against the plot, when axes share
/// an edge.
#[test]
fn series_crosshair_label_sits_on_the_target_outer_axis() {
    use crate::model::{AxisSide, Bar, SeriesScale};
    use crate::scales::CustomPriceFormatter;
    use crate::widget::{PaneId, PaneScale, SeriesId, SeriesOptions};

    for width in [800.0, 360.0] {
        for side in [None, Some(AxisSide::Left), Some(AxisSide::Right)] {
            let ctx = egui::Context::default();
            crate::theme::apply_to_egui(&ctx, &crate::theme::Theme::dark());
            let mut chart = chart(&[100.0], &[200.0]);
            chart.set_size(Some(egui::vec2(width - 16.0, 584.0)));
            chart.config.show_volume = false;
            chart.chart_options.tooltip.enabled = false;
            let ids = [SeriesScale::Left, SeriesScale::Separate(1)].map(|scale| {
                let id = chart.add_series(SeriesOptions {
                    scale,
                    ..Default::default()
                });
                chart.set_data(
                    id,
                    chart
                        .bars(SeriesId::MAIN)
                        .iter()
                        .map(|bar| Bar::from_value(bar.time, 1000.0))
                        .collect(),
                );
                chart.set_series_formatter(
                    id,
                    Some(std::sync::Arc::new(CustomPriceFormatter::new(|value| {
                        format!("x{value:.0}")
                    }))),
                );
                chart
                    .series_price_scale_mut(id)
                    .unwrap()
                    .set_range(1000.0, 2000.0);
                id
            });
            chart.set_series_formatter(
                SeriesId::MAIN,
                Some(std::sync::Arc::new(CustomPriceFormatter::new(|value| {
                    format!("x{value:.0}")
                }))),
            );
            if let Some(side) = side {
                assert!(chart.place_pane_scales(PaneId::MAIN, side));
            }
            frame(&ctx, &mut chart, 0.0, vec![]);
            let time = chart.bars(SeriesId::MAIN)[90].time;
            for (step, (id, price)) in [(SeriesId::MAIN, 151.0), (ids[0], 1375.0), (ids[1], 1375.0)]
                .into_iter()
                .enumerate()
            {
                chart.set_series_crosshair_position(id, Some((time, price)));
                let painted = shapes(
                    &ctx,
                    &mut chart,
                    0.1 + step as f64 * 0.1,
                    vec![Event::PointerGone],
                );
                let plot = chart.get_rendered_price_rect();
                let axis = chart
                    .pane_scale_axes(
                        PaneId::MAIN,
                        egui::Rect::from_min_max(
                            Pos2::new(8.0, 8.0),
                            Pos2::new(width - 8.0, 592.0),
                        ),
                        plot,
                    )
                    .find(|(key, _)| Some(*key) == chart.series_scale(id).map(PaneScale::Named))
                    .unwrap()
                    .1;
                let label = format!("x{price:.0}");
                let tag = painted
                    .iter()
                    .find_map(|shape| match shape {
                        Shape::Text(text) if text.galley.text() == label => {
                            Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                        }
                        _ => None,
                    })
                    .expect("target price label");
                // Gaps from the text to the column's edge beside the plot and to its other edge.
                let (inner, outer) = if axis.center().x < plot.center().x {
                    (axis.right() - tag.right(), tag.left() - axis.left())
                } else {
                    (tag.left() - axis.left(), axis.right() - tag.right())
                };
                assert!(
                    inner >= 0.0 && outer >= 0.0 && inner < outer,
                    "width {width}, {side:?} {id:?}: tag {tag:?}, axis {axis:?}"
                );
            }
        }
    }
}

/// Relative-scale tags report axis units for the pointer and host positions, including studies.
#[cfg(feature = "studies")]
#[test]
fn pane_crosshair_label_uses_the_series_scale_mode() {
    use crate::model::{Bar, SeriesScale};
    use crate::scales::{CustomPriceFormatter, PriceScaleMode};
    use crate::widget::{SeriesId, SeriesOptions};
    use PriceScaleMode::{IndexedTo100, Percentage};

    // Each row: mode, percentage formatter, shared study, the range's shift in axis units and
    // the label 37.5% up the pane.
    for (mode, custom, study, shift, expected) in [
        (Percentage, false, false, 0.0, "+37.50%"),
        (IndexedTo100, false, false, 0.0, "137.50"),
        (Percentage, true, false, 0.0, "relative 37.50"),
        (IndexedTo100, true, false, 0.0, "relative 137.50"),
        (Percentage, false, true, 0.0, "+37.50%"),
        (IndexedTo100, false, true, 0.0, "137.50"),
        (Percentage, true, true, 0.0, "relative 37.50"),
        (IndexedTo100, true, true, 0.0, "relative 137.50"),
        (Percentage, false, false, 1300.0, "+1,337.50%"),
        (IndexedTo100, false, false, 1300.0, "1,437.50"),
    ] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[1000.0], &[1000.0]);
        chart.config.show_volume = false;
        chart.chart_options.tooltip.enabled = false;
        chart.chart_options.crosshair.label_text_color = egui::Color32::MAGENTA;
        let id = chart.add_series(SeriesOptions::default());
        chart.set_data(
            id,
            chart
                .bars(SeriesId::MAIN)
                .iter()
                .map(|bar| Bar::from_value(bar.time, 1000.0))
                .collect(),
        );
        let pane = chart.add_pane();
        assert!(chart.move_series_to_pane(id, pane));
        // A raw-price formatter must not override a relative scale's units.
        chart.set_series_formatter(
            id,
            Some(std::sync::Arc::new(CustomPriceFormatter::new(|v| {
                format!("raw {v:.2}")
            }))),
        );
        if custom {
            chart.set_percentage_formatter(Some(std::sync::Arc::new(CustomPriceFormatter::new(
                |v| format!("relative {v:.2}"),
            ))));
        }
        if study {
            let indicator = chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
            assert!(chart.set_indicator_scale(
                indicator,
                crate::studies::StudyScale::Shared(SeriesScale::Right)
            ));
            assert!(chart.move_series_to_pane(indicator, pane));
            assert!(chart.set_series_visible(id, false));
        }
        frame(&ctx, &mut chart, 0.0, vec![]);
        chart.series_price_scale_mut(id).unwrap().options_mut().mode = mode;
        frame(&ctx, &mut chart, 0.1, vec![]);
        let base = if mode == PriceScaleMode::Percentage {
            0.0
        } else {
            100.0
        };
        chart
            .series_price_scale_mut(id)
            .unwrap()
            .set_range(base + shift, base + shift + 100.0);
        frame(&ctx, &mut chart, 0.15, vec![]);
        let rect = chart
            .pane_layout
            .panes
            .iter()
            .find(|p| p.id == pane)
            .unwrap()
            .rect;
        let x = chart.get_chart_mapping().idx_to_x(50);
        // (1375 - 1000) / 1000 = 37.5%; 1375 / 1000 * 100 = 137.5. Each further 10 adds one
        // unit to both, so 14375 reads 1337.5% and 1437.5, grouped as the ticks are.
        let pointer = Pos2::new(x, rect.bottom() - rect.height() * 0.375);
        let time = chart.bars(SeriesId::MAIN)[50].time;
        for host in [false, true] {
            if host && study {
                continue;
            }
            let events = if host {
                chart.set_series_crosshair_position(id, Some((time, 1375.0 + 10.0 * shift)));
                vec![Event::PointerGone]
            } else {
                vec![Event::PointerMoved(pointer)]
            };
            let painted = shapes(&ctx, &mut chart, if host { 0.3 } else { 0.2 }, events);
            let labels: Vec<_> = painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::Text(text) if text.fallback_color == egui::Color32::MAGENTA => {
                        Some(text.galley.text())
                    }
                    _ => None,
                })
                .collect();
            assert!(
                labels.contains(&expected),
                "{mode:?}, custom {custom}, study {study}, host {host}: {expected}, got {labels:?}"
            );
        }
    }
}

/// Hiding the host target removes its price readout but retains the shared time guide.
#[test]
fn hidden_pane_target_keeps_the_time_line_in_its_pane() {
    use crate::model::{Bar, LineStyle};
    use crate::widget::{SeriesId, SeriesOptions};
    let ctx = egui::Context::default();
    let mut chart = chart(&[100.0], &[200.0]);
    chart.config.show_volume = false;
    chart.chart_options.tooltip.enabled = false;
    chart.chart_options.crosshair.vert_line_color = egui::Color32::MAGENTA;
    chart.chart_options.crosshair.horz_line_color = egui::Color32::MAGENTA;
    chart.chart_options.crosshair.vert_line_style = LineStyle::Solid;
    chart.chart_options.crosshair.horz_line_style = LineStyle::Solid;
    chart.chart_options.crosshair.label_text_color = egui::Color32::MAGENTA;
    let pane = chart.add_pane();
    let ids = [0; 2].map(|_| {
        let id = chart.add_series(SeriesOptions::default());
        chart.set_data(
            id,
            chart
                .bars(SeriesId::MAIN)
                .iter()
                .map(|bar| Bar::from_value(bar.time, 1000.0))
                .collect(),
        );
        chart.move_series_to_pane(id, pane);
        id
    });
    frame(&ctx, &mut chart, 0.0, vec![]);
    chart
        .series_price_scale_mut(ids[1])
        .unwrap()
        .set_range(1000.0, 2000.0);
    let time = chart.bars(SeriesId::MAIN)[50].time;
    chart.set_series_crosshair_position(ids[1], Some((time, 1375.0)));
    use crate::config::CrosshairStyle::{Dot, Full};
    for (step, (style, visible)) in [(Full, false), (Full, true), (Dot, false), (Dot, true)]
        .into_iter()
        .enumerate()
    {
        chart.chart_options.crosshair.style = style;
        chart.set_series_visible(ids[1], visible);
        let painted = shapes(
            &ctx,
            &mut chart,
            0.1 + step as f64 * 0.1,
            vec![Event::PointerGone],
        );
        let rect = chart
            .pane_layout
            .panes
            .iter()
            .find(|p| p.id == pane)
            .unwrap()
            .rect;
        let x = chart.get_chart_mapping().idx_to_x(50);
        // The main guide can sit behind this pane, so require the pane's own endpoints.
        let time_line = painted.iter().any(|shape| match shape {
            Shape::LineSegment { points, stroke } => {
                stroke.color == egui::Color32::MAGENTA
                    && (points[0].x - x).abs() < 0.01
                    && points[0].x == points[1].x
                    && (points[0].y - rect.top()).abs() < 0.01
                    && (points[1].y - rect.bottom()).abs() < 0.01
            }
            _ => false,
        });
        assert!(
            time_line,
            "{style:?} visible {visible}: missing pane time guide"
        );
        // A time alone has no price to put the Dot cursor's dot on.
        let dot = painted.iter().any(
            |shape| matches!(shape, Shape::Circle(circle) if circle.fill == egui::Color32::MAGENTA),
        );
        assert_eq!(dot, style == Dot && visible, "{style:?} visible {visible}");
        let horizontal: Vec<_> = painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::LineSegment { points, stroke }
                    if stroke.color == egui::Color32::MAGENTA && points[0].y == points[1].y =>
                {
                    Some(*points)
                }
                _ => None,
            })
            .collect();
        assert_eq!(horizontal.len(), usize::from(visible), "{style:?}");
        if visible {
            assert!((horizontal[0][0].y - (rect.bottom() - 0.375 * rect.height())).abs() < 0.01);
        }
        assert_eq!(
            painted.iter().any(|shape| matches!(shape, Shape::Text(text)
            if text.fallback_color == egui::Color32::MAGENTA && text.galley.text() == "1,375.00")),
            visible
        );
    }
}

/// Default marker rings use the painted background; explicit border colours still win.
#[test]
fn default_marker_ring_matches_the_background_behind_it() {
    use crate::config::BackgroundStyle;
    use crate::model::ChartType;
    use egui::Color32;
    let blue = Color32::from_rgb(0, 0, 139);
    for theme in [crate::theme::Theme::dark(), crate::theme::Theme::light()] {
        for (pane, background) in [
            (
                false,
                BackgroundStyle::VerticalGradient {
                    top_color: blue,
                    bottom_color: blue,
                },
            ),
            (
                false,
                BackgroundStyle::VerticalGradient {
                    top_color: Color32::BLACK,
                    bottom_color: Color32::WHITE,
                },
            ),
            (
                false,
                BackgroundStyle::HorizontalGradient {
                    left_color: Color32::BLACK,
                    right_color: Color32::WHITE,
                },
            ),
            (true, BackgroundStyle::Solid),
        ] {
            for border in [None, Some(Color32::MAGENTA)] {
                let style = (5.0, None, border, 2.0);
                let extra = (7.0, None, border, 2.0);
                let (circles, ..) =
                    hover_markers(ChartType::Line, pane, (style, extra), |chart, _| {
                        chart.set_theme_override(Some(theme.clone()));
                        chart.config.background_color = Color32::LIGHT_GRAY;
                        chart.config.background_style = background;
                    });
                assert_eq!(circles.len(), 2);
                for circle in circles {
                    // The background spans the chart frame, including its axes, not just the plot.
                    let fill = match background {
                        BackgroundStyle::VerticalGradient {
                            top_color,
                            bottom_color,
                        } => top_color.lerp_to_gamma(bottom_color, (circle.center.y - 8.0) / 584.0),
                        BackgroundStyle::HorizontalGradient {
                            left_color,
                            right_color,
                        } => left_color.lerp_to_gamma(right_color, (circle.center.x - 8.0) / 784.0),
                        BackgroundStyle::Solid => Color32::LIGHT_GRAY,
                    };
                    assert_eq!(
                        circle.stroke.color,
                        border.unwrap_or(fill),
                        "pane {pane}, radius {}, border {border:?}, background {background:?}",
                        circle.radius
                    );
                }
            }
        }
    }
}

/// Hidden markers add no hover allocations, and shown circles need no parameter allocations.
#[cfg(feature = "studies")]
#[test]
fn hidden_series_markers_allocate_nothing_on_hover() {
    use crate::config::CrosshairStyle;
    use crate::widget::studies_data::tests::allocations;
    use crate::widget::{SeriesId, SeriesOptions};

    let mut counts = Vec::new();
    for (added, radius) in [(0, 0.0), (24, 0.0), (24, 7.0)] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0]);
        chart.config.show_volume = false;
        chart.chart_options.tooltip.enabled = false;
        let data = chart.bars(SeriesId::MAIN).to_vec();
        for _ in 0..added {
            let id = chart.add_series(SeriesOptions {
                crosshair_marker_radius: radius,
                ..Default::default()
            });
            chart.set_data(id, data.clone());
        }
        frame(&ctx, &mut chart, 0.0, vec![]);
        let plot = chart.get_rendered_price_rect();
        let pos = Pos2::new(chart.get_chart_mapping().idx_to_x(50), plot.center().y);
        let mut count = [0; 2];
        let mut time = 0.1;
        for (at, style) in [CrosshairStyle::Hidden, CrosshairStyle::Full]
            .into_iter()
            .enumerate()
        {
            chart.chart_options.crosshair.style = style;
            for _ in 0..5 {
                frame(&ctx, &mut chart, time, vec![Event::PointerMoved(pos)]);
                time += 0.1;
            }
            count[at] = allocations(|| frame(&ctx, &mut chart, time, vec![])).0;
            time += 0.1;
        }
        counts.push(count);
    }
    let extra = |at: usize| counts[at][1] as isize - counts[at][0] as isize;
    assert!(
        extra(1) <= extra(0),
        "hidden markers allocate on hover: {counts:?}"
    );
    assert!(
        extra(2) <= extra(0),
        "shown markers allocate beyond their circles: {counts:?}"
    );
}

/// A touch taken by a drawing tool or the eraser shows the crosshair under the finger at once,
/// in the main plot and in a pane, since it never starts a long-press readout.
#[cfg(feature = "drawings")]
#[test]
fn drawing_touch_keeps_the_crosshair_under_the_finger() {
    for panes in [false, true] {
        for eraser in [false, true] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[100.0], &[110.0, 120.0]);
            chart.config.show_volume = false;
            let crosshair = &mut chart.chart_options.crosshair;
            crosshair.vert_line_color = egui::Color32::MAGENTA;
            crosshair.horz_line_color = egui::Color32::MAGENTA;
            crosshair.vert_line_style = crate::model::LineStyle::Solid;
            crosshair.horz_line_style = crate::model::LineStyle::Solid;
            let pane_series = panes.then(|| {
                let id = chart.add_series(Default::default());
                chart.set_data(id, chart.bars(crate::widget::SeriesId::MAIN).to_vec());
                let pane = chart.add_pane();
                assert!(chart.move_series_to_pane(id, pane));
                id
            });
            if eraser {
                chart.drawings_mut().eraser_mode = true;
            } else {
                chart
                    .drawings_mut()
                    .set_active_tool(Some(crate::config::DrawingToolType::TrendLine));
            }
            frame(&ctx, &mut chart, 0.0, vec![]);
            let map = chart.get_chart_mapping();
            let y = pane_series.map_or(map.rect.center().y, |id| {
                chart.series_price_map(id).unwrap().price_to_y(115.0)
            });
            let pos = Pos2::new(map.idx_to_x(50), y);
            let painted = shapes(
                &ctx,
                &mut chart,
                1.0,
                touch_events(egui::TouchPhase::Start, pos),
            );
            // The eraser's arrow crosshair keeps only the axis labels.
            for vertical in [true, false] {
                assert_eq!(
                    painted.iter().any(|shape| matches!(shape,
                        Shape::LineSegment { points, stroke }
                            if stroke.color == egui::Color32::MAGENTA
                                && if vertical {
                                    points[0].x == points[1].x
                                } else {
                                    points[0].y == points[1].y
                                }
                    )),
                    !eraser,
                    "vertical {vertical}, panes {panes}, eraser {eraser}"
                );
            }
            assert_eq!(
                chart.last_hover_bar_idx,
                Some(50.0),
                "panes {panes}, eraser {eraser}"
            );
        }
    }
}

fn touch_events(phase: egui::TouchPhase, pos: Pos2) -> Vec<Event> {
    use egui::TouchPhase::{Cancel, End, Move, Start};
    let mut events = vec![
        Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        },
        Event::PointerMoved(pos),
    ];
    if phase != Move {
        events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: phase == Start,
            modifiers: Default::default(),
        });
    }
    if matches!(phase, End | Cancel) {
        events.push(Event::PointerGone);
    }
    events
}

#[test]
fn touch_hold_released_before_the_click_limit_is_not_a_click() {
    use crate::config::TouchTrackingExitMode;
    use crate::widget::{ChartElementId, ChartEvent, SeriesId};
    use egui::TouchPhase::{End, Start};
    for pane in [false, true] {
        for mode in [
            TouchTrackingExitMode::OnTouchEnd,
            TouchTrackingExitMode::OnNextTap,
        ] {
            for duration in [0.1, 0.7] {
                let ctx = egui::Context::default();
                let mut chart = chart(&[100.0], &[110.0, 120.0]);
                chart.config.show_volume = false;
                chart.chart_options.tooltip.touch_exit_mode = mode;
                let selected = if pane {
                    let id = chart.add_series(Default::default());
                    chart.set_data(id, chart.bars(SeriesId::MAIN).to_vec());
                    let pane = chart.add_pane();
                    assert!(chart.move_series_to_pane(id, pane));
                    ChartElementId::Indicator(id)
                } else {
                    ChartElementId::Series(SeriesId::MAIN)
                };
                chart.selection.select(selected, Some(50));
                frame(&ctx, &mut chart, 0.0, vec![]);
                chart.apply_synced_time_scale(6.0, -10.0);
                frame(&ctx, &mut chart, 0.1, vec![]);
                let map = chart.get_chart_mapping();
                let y = if pane {
                    chart.pane_layout.panes.last().unwrap().rect.center().y
                } else {
                    map.rect.center().y
                };
                let pos = Pos2::new(map.idx_to_x(50), y);
                chart.drain_events().for_each(drop);
                frame(&ctx, &mut chart, 2.0, touch_events(Start, pos));
                if duration > 0.5 {
                    frame(&ctx, &mut chart, 2.6, vec![]);
                    assert!(chart.hover_time().is_some());
                }
                frame(&ctx, &mut chart, 2.0 + duration, touch_events(End, pos));
                let clicks = chart
                    .drain_events()
                    .filter(|event| matches!(event, ChartEvent::Click { .. }))
                    .count();
                assert_eq!(
                    clicks,
                    usize::from(duration < 0.5),
                    "pane={pane}, {mode:?}, duration={duration}"
                );
                if duration > 0.5 {
                    assert_eq!(chart.selected_element(), Some(selected));
                }
            }
        }
    }
}

#[test]
fn moving_a_touch_readout_keeps_live_edge_following() {
    use crate::config::TrackingModeExitMode::{OnNextTap, OnTouchEnd};
    use egui::TouchPhase::{End, Move, Start};
    for (pane, exit_mode) in [(false, OnNextTap), (true, OnNextTap), (false, OnTouchEnd)] {
        for move_time in [0.1, 0.7, 1.0]
            .into_iter()
            .filter(|time| !pane || *time > 0.5)
        {
            let ctx = egui::Context::default();
            let mut chart = chart(&[100.0], &[110.0, 120.0]);
            chart.config.show_volume = false;
            chart.chart_options.tracking_mode.exit_mode = exit_mode;
            if pane {
                let id = chart.add_series(Default::default());
                chart.set_data(id, chart.bars(crate::widget::SeriesId::MAIN).to_vec());
                let pane = chart.add_pane();
                assert!(chart.move_series_to_pane(id, pane));
            }
            frame(&ctx, &mut chart, 0.0, vec![]);
            chart.enable_tracking_mode();
            frame(&ctx, &mut chart, 0.1, vec![]);
            let map = chart.get_chart_mapping();
            let y = if pane {
                chart.pane_layout.panes.last().unwrap().rect.center().y
            } else {
                map.rect.center().y
            };
            let pos = Pos2::new(map.idx_to_x(50), y);
            let end = pos + egui::vec2(24.0, 0.0);
            frame(&ctx, &mut chart, 2.0, touch_events(Start, pos));
            if move_time > 0.5 {
                frame(&ctx, &mut chart, 2.6, vec![]);
            }
            frame(&ctx, &mut chart, 2.0 + move_time, touch_events(Move, end));
            assert_eq!(
                chart.is_tracking_mode_active(),
                move_time > 0.5,
                "pane={pane}, {exit_mode:?}, move={move_time}"
            );
            frame(&ctx, &mut chart, 3.2, touch_events(End, end));
            assert_eq!(
                chart.is_tracking_mode_active(),
                move_time > 0.5,
                "pane={pane}, {exit_mode:?}, move={move_time}: after the release"
            );
        }
    }
}

fn touch_frame(
    ctx: &egui::Context,
    chart: &mut crate::widget::Chart,
    time: f64,
    events: Vec<Event>,
    size: egui::Vec2,
    focused: bool,
) {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(time),
            events,
            focused,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                chart.show(ui);
            });
        },
    )
    .drop_without_applying_deltas();
}

#[test]
fn touch_readout_activates_without_keyboard_focus() {
    use egui::TouchPhase::{End, Start};
    for cancel in [false, true] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0, 120.0]);
        let size = egui::vec2(800.0, 600.0);
        touch_frame(&ctx, &mut chart, 0.0, vec![], size, false);
        chart.apply_synced_time_scale(6.0, -10.0);
        touch_frame(&ctx, &mut chart, 0.1, vec![], size, false);
        let map = chart.get_chart_mapping();
        let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
        let time = chart.state.shown()[50].time;
        touch_frame(&ctx, &mut chart, 1.0, touch_events(Start, pos), size, false);
        touch_frame(
            &ctx,
            &mut chart,
            1.2,
            if cancel {
                vec![Event::WindowFocused(false)]
            } else {
                vec![]
            },
            size,
            false,
        );
        touch_frame(&ctx, &mut chart, 1.6, vec![], size, false);
        assert_eq!(chart.hover_time(), (!cancel).then_some(time));
        touch_frame(&ctx, &mut chart, 1.7, touch_events(End, pos), size, false);
    }
}

#[test]
fn latched_touch_readout_left_outside_the_plot_does_not_capture_a_swipe() {
    use egui::TouchPhase::{End, Move, Start};
    for (width, held) in [(300.0, false), (780.0, false), (300.0, true), (780.0, true)] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0, 120.0]);
        chart.chart_options.tooltip.touch_exit_mode =
            crate::config::TouchTrackingExitMode::OnNextTap;
        frame(&ctx, &mut chart, 0.0, vec![]);
        chart.apply_synced_time_scale(6.0, -10.0);
        frame(&ctx, &mut chart, 0.1, vec![]);
        let map = chart.get_chart_mapping();
        let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
        frame(&ctx, &mut chart, 1.0, touch_events(Start, pos));
        frame(&ctx, &mut chart, 1.6, vec![]);
        if !held {
            frame(&ctx, &mut chart, 1.7, touch_events(End, pos));
        }
        let size = egui::vec2(width, 600.0);
        touch_frame(&ctx, &mut chart, 2.0, vec![], size, true);
        let inside = chart.last_rendered_price_rect.contains(pos);
        assert_eq!(inside, width > 300.0);
        let start = chart.last_rendered_price_rect.center();
        let end = start + egui::vec2(60.0, 0.0);
        let viewport = chart.get_time_scale_state();
        if !held {
            touch_frame(
                &ctx,
                &mut chart,
                2.1,
                touch_events(Start, start),
                size,
                true,
            );
        }
        touch_frame(&ctx, &mut chart, 2.2, touch_events(Move, end), size, true);
        touch_frame(&ctx, &mut chart, 2.3, touch_events(End, end), size, true);
        assert_eq!(
            chart.get_time_scale_state() == viewport,
            inside || held,
            "width={width}, held={held}"
        );
        assert_eq!(chart.hover_time().is_some(), inside || held);
    }
}

#[cfg(feature = "icons")]
#[test]
fn tapping_the_price_button_of_a_latched_touch_readout_opens_its_action() {
    use egui::TouchPhase::{End, Start};
    for button in [true, false] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0, 120.0]);
        chart.chart_options.tooltip.touch_exit_mode =
            crate::config::TouchTrackingExitMode::OnNextTap;
        frame(&ctx, &mut chart, 0.0, vec![]);
        chart.apply_synced_time_scale(6.0, -10.0);
        frame(&ctx, &mut chart, 0.1, vec![]);
        let map = chart.get_chart_mapping();
        let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
        frame(&ctx, &mut chart, 1.0, touch_events(Start, pos));
        frame(&ctx, &mut chart, 1.6, vec![]);
        frame(&ctx, &mut chart, 1.7, touch_events(End, pos));
        let (readout, tag) = chart.axis_hover.expect("latched price tag");
        let price = chart.last_price_map.y_to_price(readout.y);
        let tap = if button {
            crate::chart::rendering::axes::crosshair_price_button_rect(tag).center()
        } else {
            pos
        };
        frame(&ctx, &mut chart, 2.0, touch_events(Start, tap));
        frame(&ctx, &mut chart, 2.1, touch_events(End, tap));
        if button {
            let Some(crate::widget::RightClickTarget::Background { price: actual, .. }) =
                chart.take_right_click()
            else {
                panic!("price action was lost")
            };
            assert!((actual - price).abs() < 1e-8);
        } else {
            assert!(chart.take_right_click().is_none());
            assert!(chart.hover_time().is_none());
        }
    }
}

#[test]
fn latched_touch_readout_is_the_reported_crosshair() {
    use crate::widget::ChartEvent;
    use egui::TouchPhase::{End, Move, Start};
    for enabled in [true, false] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0, 120.0]);
        chart.chart_options.tooltip.touch_long_press = enabled;
        chart.chart_options.tooltip.touch_exit_mode =
            crate::config::TouchTrackingExitMode::OnNextTap;
        frame(&ctx, &mut chart, 0.0, vec![]);
        chart.apply_synced_time_scale(6.0, -10.0);
        frame(&ctx, &mut chart, 0.1, vec![]);
        let map = chart.get_chart_mapping();
        let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
        let time = chart.state.shown()[50].time;
        let moved = pos + egui::vec2(1.0, 1.0);
        let mut movement = touch_events(Move, moved);
        if let Event::Touch { force, .. } = &mut movement[0] {
            *force = Some(0.6);
        }
        movement.insert(0, Event::ModifiersChanged(egui::Modifiers::SHIFT));
        movement.push(Event::ModifiersChanged(egui::Modifiers::NONE));
        let mut reported = None;
        for (t, events, expected) in [
            (1.0, touch_events(Start, pos), (!enabled).then_some(time)),
            (1.6, vec![], Some(time)),
            (1.8, movement, Some(time)),
            (2.0, touch_events(End, moved), enabled.then_some(time)),
            (2.1, vec![], enabled.then_some(time)),
            (2.2, touch_events(Start, pos), Some(time)),
            (2.3, touch_events(End, pos), None),
        ] {
            let origin = events
                .iter()
                .find(|event| matches!(event, Event::Touch { .. }))
                .cloned();
            frame(&ctx, &mut chart, t, events);
            for event in chart.drain_events() {
                if let ChartEvent::CrosshairMoved(pointer) = event {
                    if t == 1.8 {
                        let pointer = pointer.as_ref().expect("moved readout");
                        assert_eq!(pointer.origin, origin);
                        assert_eq!(pointer.modifiers, egui::Modifiers::SHIFT);
                        if enabled {
                            assert!((pointer.pos.x - pos.x).abs() < 0.01);
                        }
                    }
                    reported = pointer.and_then(|pointer| pointer.time);
                }
            }
            assert_eq!(reported, expected, "enabled={enabled}, time={t}");
            if enabled {
                assert_eq!(reported, chart.hover_time());
            }
        }
    }
    for touch_long_press in [true, false] {
        let ctx = egui::Context::default();
        let mut chart = crate::widget::Chart::new(Default::default());
        chart.chart_options.tooltip.touch_long_press = touch_long_press;
        frame(&ctx, &mut chart, 0.0, vec![]);
        let pos = chart.last_rendered_price_rect.center();
        chart.drain_events().for_each(drop);
        frame(&ctx, &mut chart, 1.0, touch_events(Start, pos));
        assert_eq!(
            chart
                .drain_events()
                .any(|event| matches!(event, ChartEvent::CrosshairMoved(Some(_)))),
            !touch_long_press,
            "an empty plot has no held readout"
        );
    }
}

/// Study and plot titles on the legend, the axis tags, the floating tooltip and the data window
/// go through the translator, each plot name apart from its study's name, while the readout rows
/// a host reads keep the English names.
// `test` marks the `ui` import as test-only for the module cycle check.
#[cfg(all(test, feature = "ui"))]
#[test]
fn study_titles_reach_the_translator_apart_from_plot_names() {
    use crate::ui::widget_bar::panels::object_tree::{DataWindowInfo, show_data_window};
    let ctx = egui::Context::default();
    crate::localization::mark_keys(&ctx);
    let mut chart = chart(&[100.0], &[110.0, 120.0]);
    chart.config.price_axis.show_study_names = true;
    chart.add_indicator(Box::new(crate::studies::WilliamsAlligator::default()));
    // A study in its own pane paints its title in that pane's legend.
    chart.add_indicator(Box::new(crate::studies::OnBalanceVolume::default()));
    frame(&ctx, &mut chart, 0.0, vec![]);
    let map = chart.get_chart_mapping();
    let pos = Pos2::new(map.idx_to_x(50), map.rect.center().y);
    let mut texts: Vec<String> = shapes(&ctx, &mut chart, 0.1, vec![Event::PointerMoved(pos)])
        .iter()
        .filter_map(|shape| match shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    let data = DataWindowInfo::from_chart(&chart);
    let output = ctx.run_ui(Default::default(), |ui| {
        show_data_window(ui, &data, true);
    });
    let window: Vec<String> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    output.drop_without_applying_deltas();
    // Each caption is looked up as study and plot apart: the tooltip lists the three Alligator
    // plots and the volume study's two columns, the data window the Alligator plots alone, as its
    // volume row shows the columns' value.
    let captions = |texts: &[String]| texts.iter().filter(|text| *text == "~: ~").count();
    assert_eq!(
        (captions(&texts), captions(&window)),
        (5, 3),
        "{texts:?} {window:?}"
    );
    texts.extend(window);
    // Legend titles and axis tags included: no study or plot name is painted in English.
    for english in ["Alligator", "Jaw", "Teeth", "Lips", "olume", "OBV"] {
        assert!(
            !texts.iter().any(|text| text.contains(english)),
            "{english}: {texts:?}"
        );
    }
    let rows: Vec<_> = chart
        .study_values_at(50)
        .into_iter()
        .map(|row| (row.study, row.plot))
        .collect();
    assert_eq!(
        &rows[..3],
        [
            ("Williams Alligator".to_owned(), "Jaw".to_owned()),
            ("Williams Alligator".to_owned(), "Teeth".to_owned()),
            ("Williams Alligator".to_owned(), "Lips".to_owned()),
        ]
    );
}

/// The scale font sizes and styles the crosshair's time label like the other scale text, which
/// stays inside the time axis at every size the settings offer, and leaves other chart text,
/// such as the jump-to-latest button's, at the theme's sizes.
#[test]
fn scale_font_reaches_the_crosshair_time_label_and_nothing_else() {
    use egui::{Color32, FontFamily, FontId};

    const TAG: Color32 = Color32::from_rgb(1, 2, 3);
    for (size, family) in [
        (10.0, FontFamily::Proportional),
        (20.0, FontFamily::Proportional),
        (20.0, FontFamily::Monospace),
    ] {
        let ctx = egui::Context::default();
        let mut chart = chart(&[100.0], &[110.0]);
        chart.config.show_volume = false;
        chart.chart_options.tooltip.enabled = false;
        chart.chart_options.crosshair.vert_label_background_color = TAG;
        chart.config_mut().axis_font_size = Some(size);
        chart.config_mut().axis_font_family = family.clone();
        chart.config_mut().realtime_button_text = Some("Latest".into());
        frame(&ctx, &mut chart, 0.0, vec![]);
        // Scrolled back from the latest bar, the chart offers the jump-to-latest button.
        chart.scroll_to_position(-20.0, false);
        frame(&ctx, &mut chart, 0.1, vec![]);
        let plot = chart.get_rendered_price_rect();
        let pos = plot.center();
        let label = chart.format_time(chart.x_to_time(pos.x).unwrap());
        let painted = shapes(&ctx, &mut chart, 0.2, vec![Event::PointerMoved(pos)]);
        let font = |text: &str| {
            painted
                .iter()
                .find_map(|shape| match shape {
                    Shape::Text(shape) if shape.galley.text() == text => {
                        Some(shape.galley.job.sections[0].format.font_id.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{text:?} is painted"))
        };
        // The button keeps the default theme's label size.
        assert_eq!(
            (font(&label), font("Latest")),
            (
                FontId::new(size, family.clone()),
                FontId::proportional(12.0)
            )
        );
        let tag = painted
            .iter()
            .find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == TAG => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let axis = chart.time_axis_rect;
        assert!(
            axis.contains_rect(tag),
            "{tag:?} in {axis:?} at {size} {family:?}"
        );
    }
}

/// Hovering a study's mark or boundary shows the full name of every pattern it labels, and
/// hovering where none is shows no name. Target labels show their price and status on the text
/// as well as the line. Names of studies marking the same spot stack.
#[cfg(all(feature = "studies", feature = "drawings"))]
#[test]
fn pattern_marks_and_boundaries_name_their_patterns_on_hover() {
    use crate::model::{Bar, BarData};
    use crate::studies::{
        CandlestickPatterns, ChartPatterns, Indicator, PatternFamily, PatternTrend,
    };
    use chrono::{TimeZone, Utc};

    /// Texts and their screen bounds after the pointer from `at` has settled. `at` sees the
    /// chart and its first painted frame.
    fn hovered(
        ohlc: &[(f64, f64, f64, f64)],
        studies: Vec<Box<dyn Indicator>>,
        at: impl FnOnce(&crate::widget::Chart, &[Shape]) -> Pos2,
    ) -> Vec<(String, egui::Rect)> {
        let bars = ohlc
            .iter()
            .enumerate()
            .map(|(i, &(open, high, low, close))| {
                let t = Utc
                    .timestamp_opt(1_700_000_000 + i as i64 * 86_400, 0)
                    .unwrap();
                Bar::new(t, open, high, low, close, 1.0)
            })
            .collect();
        let ctx = egui::Context::default();
        let mut chart = crate::widget::Chart::new(BarData::from_bars(bars));
        chart.config.show_volume = false;
        chart.chart_options.tooltip.enabled = false;
        for study in studies {
            chart.add_indicator(study);
        }
        let initial = shapes(&ctx, &mut chart, 0.0, vec![Event::PointerGone]);
        let pos = at(&chart, &initial);
        let rect = chart.get_chart_mapping().rect;
        assert!(rect.contains(pos), "{pos:?} outside {rect:?}");
        // A tooltip is sized unseen on its first frame.
        let mut painted = Vec::new();
        for time in [0.1, 0.2, 0.3] {
            painted = shapes(&ctx, &mut chart, time, vec![Event::PointerMoved(pos)]);
        }
        painted
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    // Seven bars leave the 14-bar body average undefined, so only rules free of it fire: bar 1
    // a dragonfly doji with a long lower shadow, bar 3 a white spinning top, bar 5 a doji gapping
    // below bar 4, a falling window.
    let candles = [
        (99.5, 100.75, 99.25, 100.5),
        (100.0, 100.0, 96.0, 100.0),
        (99.5, 100.75, 99.25, 100.5),
        (99.0, 102.0, 97.0, 100.0),
        (99.5, 100.75, 99.25, 100.5),
        (90.0, 92.0, 88.0, 90.0),
        (90.5, 91.75, 90.25, 91.5),
    ];
    let rows: [(usize, f64, &[&str]); 7] = [
        (
            1,
            96.0,
            &["Dragonfly Doji - Bullish", "Long Lower Shadow - Bullish"],
        ),
        (1, 100.0, &[]),
        (3, 97.0, &["Spinning Top White"]),
        (5, 92.0, &["Falling Window - Bearish"]),
        (5, 88.0, &["Doji"]),
        (2, 100.75, &[]),
        (2, 99.25, &[]),
    ];
    for (bar, price, names) in rows {
        let study = CandlestickPatterns::new(PatternTrend::NoDetection);
        let texts: Vec<String> = hovered(&candles, vec![Box::new(study)], |chart, _| {
            let map = chart.get_chart_mapping();
            Pos2::new(map.idx_to_x(bar), map.price_to_y(price))
        })
        .into_iter()
        .map(|(text, _)| text)
        .collect();
        // Each pattern is its name over a line with its rule, a blank line apart.
        let named = |t: &String| {
            let entries: Vec<Vec<&str>> = t.split("\n\n").map(|e| e.lines().collect()).collect();
            entries.len() == names.len()
                && entries
                    .iter()
                    .zip(names)
                    .all(|(e, name)| matches!(e[..], [n, rule] if n == *name && !rule.is_empty()))
        };
        match names {
            [_, ..] => assert!(texts.iter().any(named), "{bar} {price}: {texts:?}"),
            [] => assert!(
                !texts.iter().any(|t| {
                    [" - Bullish", " - Bearish", "Doji", "Spinning Top"]
                        .iter()
                        .any(|name| t.contains(name))
                }),
                "{bar} {price}: {texts:?}"
            ),
        }
    }

    // Legs of five flat bars through 100, 120, 105, 119, 60: a double top over the valley at 105
    // on bar 10, confirmed bearish on bar 18, whose neckline runs from bar 10 to bar 18. Bar 18
    // is a gravestone doji, so a candlestick mark shares its high with the formation's mark.
    let anchors = [100.0, 120.0, 105.0, 119.0, 60.0];
    let closes: Vec<f64> = anchors
        .windows(2)
        .flat_map(|leg| (0..5).map(move |k| leg[0] + (leg[1] - leg[0]) * k as f64 / 5.0))
        .chain([60.0])
        .collect();
    let mut flat: Vec<_> = closes.iter().map(|&c| (c, c, c, c)).collect();
    flat[18].1 = 90.0;
    for (bar, price) in [(18, 90.0), (14, 105.0)] {
        let studies: Vec<Box<dyn Indicator>> = vec![
            Box::new(ChartPatterns::new(PatternFamily::Reversal).with_geometry(
                3,
                10..=200,
                10.0,
                2,
            )),
            Box::new(CandlestickPatterns::new(PatternTrend::NoDetection)),
        ];
        let texts = hovered(&flat, studies, |chart, _| {
            let map = chart.get_chart_mapping();
            Pos2::new(map.idx_to_x(bar), map.price_to_y(price))
        });
        let formation = texts.iter().find(|(t, _)| t == "Double Top");
        assert!(formation.is_some(), "{bar} {price}: {texts:?}");
        if bar == 18 {
            let candle = texts
                .iter()
                .find(|(t, _)| t.starts_with("Gravestone Doji - Bearish\n"));
            assert!(
                candle.is_some_and(|(_, at)| !at.intersects(formation.unwrap().1)),
                "{texts:?}"
            );
        }
    }

    // The target is 105 - (120 - 105) = 90, reached on its breakout bar. Its label is above
    // the zero-length target line: hovering the text itself must show its price and status.
    let texts = hovered(
        &flat,
        vec![Box::new(
            ChartPatterns::new(PatternFamily::Reversal).with_geometry(3, 10..=200, 10.0, 2),
        )],
        |_, painted| {
            painted
                .iter()
                .find_map(|shape| match shape {
                    Shape::Text(text) if text.galley.text() == "Target" => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                    }
                    _ => None,
                })
                .expect("target label")
        },
    );
    assert!(
        texts
            .iter()
            .any(|(text, _)| text == "Double Top\nTarget 90.00\nReached"),
        "{texts:?}"
    );
}
