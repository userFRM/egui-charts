//! The painted-geometry cache, painting and hit testing of the drawings.

use super::{DrawingManager, PaintedDrawing};
use crate::drawings::domain::{ChartPoint, Drawing, DrawingToolType};
use crate::drawings::rendering::ChartView;
use crate::drawings::services::{self, HandleService, in_z_order};
use egui::epaint::{ClippedShape, Mesh, TessellationOptions, Tessellator, emath::TSTransform};
use egui::{Color32, Pos2, Rect, Shape};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Shapes tessellated at a scale and with options, as what to paint in place of each shape: a
/// run of geometry becomes one mesh in place of its first shape and nothing in place of the rest,
/// and text, circles and textured shapes, which point into texture atlases that can change, stay
/// as they are (`None`).
pub(super) struct Tessellated {
    pixels_per_point: f32,
    options: TessellationOptions,
    shapes: Vec<Option<Shape>>,
}

impl Tessellated {
    fn new(shapes: &[ClippedShape], pixels_per_point: f32, options: TessellationOptions) -> Self {
        // Neither the font atlas size nor its prepared discs are used without text and circles.
        let mut tessellator = Tessellator::new(pixels_per_point, options, [1, 1], Vec::new());
        let mut out: Vec<Option<Shape>> = vec![None; shapes.len()];
        let mut run: Option<(usize, Mesh)> = None;
        for (i, clipped) in shapes.iter().enumerate() {
            let plain = is_plain(&clipped.shape)
                && clipped.transform_after_tessellation == TSTransform::IDENTITY;
            if (!plain
                || run
                    .as_ref()
                    .is_some_and(|(first, _)| shapes[*first].clip_rect != clipped.clip_rect))
                && let Some((first, mesh)) = run.take()
            {
                out[first] = Some(Shape::mesh(mesh));
            }
            if !plain {
                continue;
            }
            let (_, mesh) = run.get_or_insert_with(|| (i, Mesh::default()));
            tessellator.set_clip_rect(clipped.clip_rect);
            tessellator.tessellate_shape(clipped.shape.clone(), mesh);
            out[i] = Some(Shape::Noop);
        }
        if let Some((first, mesh)) = run {
            out[first] = Some(Shape::mesh(mesh));
        }
        Self {
            pixels_per_point,
            options,
            shapes: out,
        }
    }
}

/// Whether `a` tessellates as `b` does: the same plain shapes clipped alike, and the other shapes,
/// which paint as they are, in the same places.
fn same_geometry(a: &[ClippedShape], b: &[ClippedShape]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| match (is_plain(&a.shape), is_plain(&b.shape)) {
                (true, true) => a == b,
                (plain_a, plain_b) => !plain_a && !plain_b,
            })
}

/// Whether the tessellation of `shape` depends only on the shape, the scale and the options.
fn is_plain(shape: &Shape) -> bool {
    match shape {
        Shape::Vec(shapes) => shapes.iter().all(is_plain),
        Shape::Rect(rect) => rect.fill_texture_id() == egui::TextureId::default(),
        Shape::Noop
        | Shape::Ellipse(_)
        | Shape::LineSegment { .. }
        | Shape::Path(_)
        | Shape::Band(_)
        | Shape::QuadraticBezier(_)
        | Shape::CubicBezier(_) => true,
        Shape::Circle(_) | Shape::Text(_) | Shape::Mesh(_) | Shape::Callback(_) => false,
    }
}

impl DrawingManager {
    /// Uses the fitted endpoints kept with the last paint for data-driven handles, and the grid
    /// edges for a table's.
    pub(super) fn handle_drawing<'a>(&self, drawing: &'a Drawing) -> Cow<'a, Drawing> {
        let regression = drawing.tool_type == DrawingToolType::RegressionTrend;
        let laid_out = matches!(
            drawing.tool_type,
            DrawingToolType::AnchoredVWAP
                | DrawingToolType::FixedRangeVolumeProfile
                | DrawingToolType::AnchoredVolumeProfile
                | DrawingToolType::Table
        );
        if !(regression || laid_out) || drawing.custom_tool.is_some() {
            return Cow::Borrowed(drawing);
        }
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        let points = painted
            .iter()
            .find(|p| p.id == drawing.id && p.points == drawing.points)
            .and_then(|p| p.handle_points.clone());
        // A volume tool with nothing drawn keeps its handles on its anchors, to be dragged to bars,
        // and a table not yet painted its handle on its anchor.
        if points.is_none() && !regression {
            return Cow::Borrowed(drawing);
        }
        let mut projected = drawing.clone();
        projected.points = points.unwrap_or_default();
        Cow::Owned(projected)
    }

    /// Renders selection handles for a drawing, highlighting the currently
    /// dragged handle (if any).
    pub fn render_handles(&self, painter: &egui::Painter, drawing: &Drawing) {
        let dragging = self
            .dragging_handle
            .filter(|(id, _)| *id == drawing.id)
            .map(|(_, h)| h);
        HandleService::render_handles(
            painter,
            &self.handle_drawing(drawing),
            &self.options.handle_config,
            dragging,
        );
    }

    // === Hit testing ===

    /// Hit-tests a screen point against all visible drawings (back-to-front).
    ///
    /// Returns the ID of the topmost drawing at `point`, or `None` if no
    /// drawing was hit. Delegates to [`services::hit_test`], the single
    /// source of truth for per-segment / per-level geometry hit testing, so that
    /// channels, Fibonacci levels, fans, and pitchforks are selectable along
    /// their drawn geometry rather than only near a control point. Honors the
    /// active timeframe and group visibility, so hidden drawings are not hit.
    /// After [`Self::render_all`], uses the actual clipped paint geometry, including text and
    /// data-driven bodies. Before the first paint, falls back to the tool's geometric outline,
    /// except for the regression trend, the anchored VWAP and the volume profiles, which are laid
    /// out from their bars and are hit only on their paint.
    /// Series and studies cover drawings at the pointer positions the chart probes each frame.
    pub fn hit_test(&self, point: Pos2) -> Option<usize> {
        let floor = self
            .covers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(at, _)| *at == point)
            .map_or(0, |c| c.1);
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        in_z_order(&self.drawings)
            .into_iter()
            .rev()
            .filter(|d| d.selectable && self.shows(d))
            .filter(|d| d.series_layer.unwrap_or(usize::MAX) >= floor)
            .filter(|d| {
                self.pane_clips.is_empty()
                    || self
                        .pane_clips
                        .get(&d.pane)
                        .is_some_and(|rect| rect.contains(point))
                    || self.reaches_pane_at(d, point)
            })
            .find(|drawing| {
                if let Some(id) = &drawing.custom_tool {
                    return self
                        .registry
                        .get(id)
                        .is_some_and(|tool| tool.implementation.hit_test(drawing, point, 6.0));
                }
                let paint = painted
                    .iter()
                    .find(|p| p.id == drawing.id && p.points == drawing.points);
                if paint.is_some_and(|p| !p.shapes.iter().any(|s| s.clip_rect.contains(point)))
                    && !self.reaches_pane_at(drawing, point)
                {
                    return false;
                }
                // Tools laid out from their bars keep the clicked price in anchors that only
                // choose bars, so only their paint is hit.
                paint.is_some_and(|p| services::hit_test_painted(point, &p.shapes))
                    || (!matches!(
                        drawing.tool_type,
                        DrawingToolType::RegressionTrend
                            | DrawingToolType::AnchoredVWAP
                            | DrawingToolType::AnchoredVolumeProfile
                            | DrawingToolType::FixedRangeVolumeProfile
                    ) && services::hit_test(
                        point,
                        std::slice::from_ref(*drawing),
                        &self.curr_timeframe,
                    )
                    .is_some())
            })
            .map(|d| d.id)
    }

    /// Whether `drawing` runs through some pane at `point`. Its paint belongs to its own pane, so
    /// another pane's line is hit on its outline.
    fn reaches_pane_at(&self, drawing: &Drawing, point: Pos2) -> bool {
        drawing.reaches_other_panes() && self.pane_clips.values().any(|rect| rect.contains(point))
    }

    /// Position and layout of the first upright text shape painting exactly `text` for `id`.
    pub(crate) fn painted_text(&self, id: usize, text: &str) -> Option<(Pos2, Arc<egui::Galley>)> {
        fn find(shape: &Shape, text: &str) -> Option<(Pos2, Arc<egui::Galley>)> {
            match shape {
                Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, text)),
                Shape::Text(t) if t.angle == 0.0 && t.galley.text() == text => {
                    Some((t.pos, Arc::clone(&t.galley)))
                }
                _ => None,
            }
        }
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        painted
            .iter()
            .find(|p| p.id == id)?
            .shapes
            .iter()
            .find_map(|s| find(&s.shape, text))
    }

    /// The rectangle of the text a text annotation, price label, price note, comment or signpost
    /// last painted at its current anchors, with the badge, box or popup holding it, as clipped
    /// to its pane: what the selection toolbar keeps clear of. `None` for other tools, and when
    /// none of its text is on screen.
    #[cfg(feature = "ui")]
    pub(crate) fn painted_label_rect(&self, drawing: &Drawing) -> Option<Rect> {
        use DrawingToolType as T;
        if !(drawing.tool_type.is_text_annotation()
            || matches!(
                drawing.tool_type,
                T::PriceLabel | T::PriceNote | T::Comment | T::Signpost
            ))
        {
            return None;
        }
        fn flatten<'a>(shape: &'a Shape, clip: Rect, out: &mut Vec<(&'a Shape, Rect)>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|s| flatten(s, clip, out)),
                shape => out.push((shape, clip)),
            }
        }
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        let paint = painted
            .iter()
            .find(|p| p.id == drawing.id && p.points == drawing.points)?;
        let mut shapes = Vec::new();
        for clipped in &paint.shapes {
            flatten(&clipped.shape, clipped.clip_rect, &mut shapes);
        }
        let text = |shape: &Shape| match shape {
            Shape::Text(t) if !t.galley.is_empty() => Some(t.visual_bounding_rect()),
            _ => None,
        };
        let centres: Vec<Pos2> = shapes
            .iter()
            .filter_map(|(shape, _)| text(shape).map(|rect| rect.center()))
            .collect();
        // The text, and each box around it: a badge or callout with its pointer, a card, a popup.
        shapes
            .iter()
            .filter_map(|&(shape, clip)| {
                let rect = text(shape).or_else(|| {
                    match shape {
                        Shape::Rect(r) => Some(r.visual_bounding_rect()),
                        Shape::Path(p) if p.closed => Some(p.visual_bounding_rect()),
                        _ => None,
                    }
                    .filter(|rect| centres.iter().any(|c| rect.contains(*c)))
                })?;
                Some(rect.intersect(clip)).filter(|rect| rect.is_positive())
            })
            .reduce(|a, b| a.union(b))
    }

    fn render_drawing(
        &self,
        drawing: &Drawing,
        painter: &egui::Painter,
        rect: Rect,
        view: &ChartView,
    ) {
        if let Some(id) = &drawing.custom_tool {
            if let Some(tool) = self.registry.get(id) {
                tool.implementation.render(drawing, painter, rect, view);
            }
        } else {
            let selected = self.selection.is_selected(drawing.id);
            if selected && self.locked && !drawing.locked {
                // A selected drawing offers no text hints while every drawing is locked.
                let mut held = drawing.clone();
                held.locked = true;
                held.render_with_selection(painter, rect, view, true);
            } else {
                drawing.render_with_selection(painter, rect, view, selected);
            }
        }
    }

    /// Replaces the series and study covers inside a pane, keeping other panes' points.
    pub(crate) fn set_covers(&self, rect: Rect, covers: impl IntoIterator<Item = (Pos2, usize)>) {
        let mut points = self.covers.lock().unwrap_or_else(|e| e.into_inner());
        points.retain(|(at, _)| !rect.contains(*at));
        points.extend(covers);
    }

    /// The paint-list range of `id`'s shapes from the last paint of its pane.
    pub(crate) fn painted_range(&self, id: usize) -> Option<std::ops::Range<usize>> {
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        painted
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.start..p.start + p.shapes.len())
    }

    /// Render all drawings against the chart's bars and coordinate mapping
    pub fn render_all(&self, painter: &egui::Painter, price_rect: Rect, view: &ChartView) {
        let painter = &painter.with_clip_rect(price_rect);
        let mut painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        // The paints of the other panes' drawings stay; a set keeps this linear in the drawings.
        let others: HashSet<usize> = (self.drawings.iter())
            .filter(|d| !self.owns_pane(d))
            .map(|d| d.id)
            .collect();
        let mut last: HashMap<usize, PaintedDrawing> = HashMap::new();
        for paint in std::mem::take(&mut *painted) {
            if others.contains(&paint.id) {
                painted.push(paint);
            } else {
                last.insert(paint.id, paint);
            }
        }
        let pixels_per_point = painter.pixels_per_point();
        let options = painter.ctx().tessellation_options(|o| *o);
        // A transformed layer, such as an `egui::Scene`, has its shapes transformed before they
        // are tessellated, so a kept mesh would scale its feathering and rounding with the zoom.
        let untransformed = (painter.ctx())
            .layer_transform_to_global(painter.layer_id())
            .is_none();
        // Render completed drawings, bottom layer first
        for drawing in in_z_order(&self.drawings) {
            let editor = self
                .text_editor
                .as_ref()
                .filter(|e| e.inline && e.id == drawing.id);
            if self.shared_filter.hides(drawing) && !editor.is_some_and(|e| e.placed) {
                continue;
            }
            let preview = editor.map(|e| e.preview(drawing, painter.ctx()));
            let drawing = preview.as_ref().unwrap_or(drawing);
            let off_pane = drawing.custom_tool.is_none()
                && drawing
                    .paint_bounds()
                    .is_some_and(|bounds| !bounds.intersects(price_rect));
            if self.owns_pane(drawing)
                && drawing.is_visible_on_timeframe(&self.curr_timeframe)
                && (!self.hidden || preview.is_some())
                && !off_pane
            {
                let start = painter.ctx().graphics(|g| {
                    g.get(painter.layer_id())
                        .map_or(0, |list| list.next_idx().0)
                });
                self.render_drawing(drawing, painter, price_rect, view);
                let shapes: Vec<ClippedShape> = painter.ctx().graphics(|g| {
                    g.get(painter.layer_id())
                        .map(|list| list.all_entries().skip(start).cloned().collect())
                        .unwrap_or_default()
                });
                // The same shapes as last frame paint last frame's tessellation, made on the
                // second frame so that a drawing changing every frame is not tessellated twice.
                let tessellated = last
                    .remove(&drawing.id)
                    .filter(|paint| untransformed && same_geometry(&paint.shapes, &shapes))
                    .map(|paint| {
                        paint
                            .tessellated
                            .filter(|t| {
                                t.pixels_per_point == pixels_per_point && t.options == options
                            })
                            .unwrap_or_else(|| Tessellated::new(&shapes, pixels_per_point, options))
                    });
                if let Some(tessellated) = &tessellated {
                    painter.ctx().graphics_mut(|g| {
                        let list = g.entry(painter.layer_id());
                        for (i, shape) in tessellated.shapes.iter().enumerate() {
                            if let Some(shape) = shape {
                                list.set(
                                    egui::layers::ShapeIdx(start + i),
                                    shapes[i].clip_rect,
                                    shape.clone(),
                                );
                            }
                        }
                    });
                }
                painted.push(PaintedDrawing {
                    id: drawing.id,
                    start,
                    points: drawing.points.clone(),
                    handle_points: match drawing.tool_type {
                        DrawingToolType::RegressionTrend => {
                            drawing.regression_ends(view).map(Vec::from)
                        }
                        DrawingToolType::AnchoredVWAP
                        | DrawingToolType::FixedRangeVolumeProfile
                        | DrawingToolType::AnchoredVolumeProfile => {
                            drawing.volume_tool_handles(view)
                        }
                        DrawingToolType::Table => drawing.table_handle_points(painter),
                        _ => None,
                    },
                    shapes,
                    tessellated,
                });
            } else if !self.owns_pane(drawing)
                && drawing.reaches_other_panes()
                && self.shows(drawing)
            {
                drawing.render_line_from_other_pane(painter, price_rect);
            }
        }

        drop(painted);

        // Render current drawing being created
        if let Some(ref drawing) = self.curr_drawing
            && self.owns_pane(drawing)
        {
            self.render_drawing(drawing, painter, price_rect, view);
            if drawing.tool_type == DrawingToolType::Rect {
                drawing.render_rect_guides(painter, view.price_formatter, view.thousands_sep);
                self.render_handles(painter, drawing);
            }
        }

        if let Some(drawing) = &self.measurement
            && self.owns_pane(drawing)
        {
            self.render_drawing(drawing, painter, price_rect, view);
        }

        // Render handles for every visible selected drawing.
        for drawing in self.drawings.iter().filter(|d| {
            d.selectable && self.selection.is_selected(d.id) && self.owns_pane(d) && self.shows(d)
        }) {
            if drawing.tool_type == DrawingToolType::Rect {
                drawing.render_rect_guides(painter, view.price_formatter, view.thousands_sep);
            }
            self.render_handles(painter, drawing);
        }
    }
}

/// A tag a drawing puts on an axis of its pane.
#[derive(Clone, Copy)]
pub(crate) enum DrawingAxisTag {
    /// `price` on the price axis, on a `color` tag, at `decimals` places or the scale's.
    Price {
        price: f64,
        color: Color32,
        decimals: Option<u8>,
    },
    /// The time of `anchor` on the time axis at screen `x`, on an opaque `color` tag.
    Time {
        x: f32,
        anchor: ChartPoint,
        color: Color32,
    },
}

impl DrawingManager {
    /// The axis tags of visible drawings of the pane last handled, in drawing order: enabled
    /// price and time labels of horizontal, vertical and cross lines reaching `plot`, position
    /// levels, whose entry takes `entry_color`, the latest values of an anchored VWAP's tracked
    /// line and band lines over the pane's `bars` at `revision` with the chart's `executions`, and
    /// the time of a vertical line reaching that pane from another. Call after the pane handles
    /// input so tags follow a drag in the same frame. Line tags use opaque RGB so their text
    /// stays legible.
    pub(crate) fn axis_tags<'a>(
        &'a self,
        plot: Rect,
        entry_color: Color32,
        bars: &'a [crate::model::Bar],
        revision: u64,
        executions: Option<crate::data::FootprintView<'a>>,
    ) -> impl Iterator<Item = DrawingAxisTag> + 'a {
        self.drawings
            .iter()
            .filter(|drawing| {
                (self.owns_pane(drawing) || drawing.reaches_other_panes()) && self.shows(drawing)
            })
            .flat_map(move |drawing| {
                let (price, time) = Drawing::axis_labels_of(drawing.tool_type);
                let (price, time) = (
                    price
                        && drawing.price_axis_label
                        && !matches!(
                            drawing.tool_type,
                            DrawingToolType::LongPos | DrawingToolType::ShortPos
                        ),
                    time && drawing.time_axis_label,
                );
                let [r, g, b, _] = drawing.color;
                let color = Color32::from_rgb(r, g, b);
                let at = drawing.chart_points.first().zip(drawing.points.first());
                // A ray starting right of the plot draws nothing in it.
                let price = at
                    .filter(|(_, point)| {
                        price
                            && (drawing.tool_type != DrawingToolType::HorizontalRay
                                || point.x <= plot.right())
                    })
                    .map(|(anchor, _)| DrawingAxisTag::Price {
                        price: anchor.price,
                        color,
                        decimals: None,
                    });
                let decimals = drawing.vwap.and_then(|config| config.precision);
                let vwap = drawing
                    .anchored_vwap_tracked(bars, revision, executions)
                    .into_iter()
                    .map(move |(price, line)| {
                        let [r, g, b, _] = line.color;
                        DrawingAxisTag::Price {
                            price,
                            color: Color32::from_rgb(r, g, b),
                            decimals,
                        }
                    });
                let time = at
                    .filter(|(_, point)| time && plot.x_range().contains(point.x))
                    .map(|(anchor, point)| DrawingAxisTag::Time {
                        x: point.x,
                        anchor: *anchor,
                        color,
                    });
                drawing
                    .position_price_tags(entry_color)
                    .into_iter()
                    .map(|(price, color)| DrawingAxisTag::Price {
                        price,
                        color,
                        decimals: None,
                    })
                    .chain(price)
                    .chain(vwap)
                    .chain(time)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawings::domain::ChartPoint;

    /// Handles follow y = 11 + x for closes 10, 14, 12, regardless of clicked prices,
    /// anchor order or extension. Moving the range to closes 14, 12 gives y = 14 - 2x.
    #[test]
    fn regression_handles_follow_the_fit_and_refit_after_dragging() {
        use crate::drawings::{
            HandlePos,
            persistence::{drawing_to_stored, stored_to_drawing},
        };
        use crate::model::Bar;
        let bars: Vec<_> = [10.0, 14.0, 12.0]
            .into_iter()
            .map(|close| Bar::from_value(chrono::DateTime::UNIX_EPOCH, close))
            .collect();
        let pane = Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 500.0));
        let ctx = egui::Context::default();
        for (start, reverse) in [(0.0, false), (0.0, true), (-1.0, false), (0.4, true)] {
            let mut manager = DrawingManager::new();
            let mut drawing = Drawing::new(7, DrawingToolType::RegressionTrend);
            drawing.chart_points = vec![ChartPoint::new(start, 30.0), ChartPoint::new(2.0, 5.0)];
            if reverse {
                drawing.chart_points.reverse();
            }
            let saved = drawing_to_stored(&drawing, |b| 1_700_000_000_000 + (b * 60_000.0) as i64);
            let mut drawing =
                stored_to_drawing(&saved, |p| (p - 1_700_000_000_000) as f32 / 60_000.0, 7);
            assert_eq!(
                drawing
                    .chart_points
                    .iter()
                    .map(|p| p.bar_idx)
                    .collect::<Vec<_>>(),
                if reverse {
                    vec![2.0, start]
                } else {
                    vec![start, 2.0]
                }
            );
            drawing.extend_right = true;
            manager.drawings.push(drawing);
            manager.select(7);
            let render = |manager: &mut DrawingManager, bars: &[Bar]| {
                manager.update_all_screen_coords(
                    |b| 100.0 + b * 100.0,
                    |p| 500.0 - p as f32 * 10.0,
                    100.0,
                );
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(pane),
                        ..Default::default()
                    },
                    |ui| {
                        manager.render_all(
                            ui.painter(),
                            pane,
                            &ChartView {
                                price_formatter: None,
                                thousands_sep: None,
                                time_formatter: None,
                                bar_seconds: 0,
                                instrument: None,
                                bars,
                                revision: 0,
                                bar_to_x: &|b| 100.0 + b * 100.0,
                                bar_spacing: 100.0,
                                price_to_y: &|p| 500.0 - p as f32 * 10.0,
                                y_to_price: &|y| f64::from((500.0 - y) / 10.0),
                                time_axis: true,
                                executions: None,
                                timeframe: None,
                                finer: &[],
                            },
                        );
                    },
                )
                .drop_without_applying_deltas();
            };
            render(&mut manager, &bars);
            let (first, last) = if reverse { (1, 0) } else { (0, 1) };
            let handles = manager.get_handles(&manager.drawings[0]);
            assert_eq!(handles.len(), 2);
            for point in &manager.drawings[0].points {
                assert_eq!(manager.hit_test_handle(&manager.drawings[0], *point), None);
                assert_eq!(manager.hit_test(*point), None);
            }
            for (index, point) in [
                (first, Pos2::new(100.0, 390.0)),
                (last, Pos2::new(300.0, 370.0)),
            ] {
                assert!(handles.contains(&(HandlePos::Point(index), point)));
                assert_eq!(
                    manager.hit_test_handle(&manager.drawings[0], point),
                    Some(HandlePos::Point(index))
                );
            }
            let before = manager.drawings[0].chart_points.clone();
            manager.start_drag_handle(7, HandlePos::Point(first));
            manager.update_drag_handle(
                Pos2::new(100.0, 50.0),
                |x| (x - 100.0) / 100.0,
                |y| f64::from(500.0 - y) / 10.0,
                |p, from, to| p - f64::from(to - from) / 10.0,
            );
            assert_eq!(
                manager.drawings[0].chart_points, before,
                "vertical drag is a no-op"
            );
            manager.update_drag_handle(
                Pos2::new(200.0, 50.0),
                |x| (x - 100.0) / 100.0,
                |y| f64::from(500.0 - y) / 10.0,
                |p, from, to| p - f64::from(to - from) / 10.0,
            );
            manager.end_drag_handle();
            render(&mut manager, &bars);
            let handles = manager.get_handles(&manager.drawings[0]);
            assert!(handles.contains(&(HandlePos::Point(first), Pos2::new(200.0, 360.0))));
            assert!(handles.contains(&(HandlePos::Point(last), Pos2::new(300.0, 380.0))));
            assert!(
                manager.drawings[0]
                    .chart_points
                    .iter()
                    .zip(before)
                    .all(|(p, old)| p.price == old.price)
            );
            assert!(manager.undo());
            render(&mut manager, &bars);
            assert_eq!(manager.get_handles(&manager.drawings[0]).len(), 2);
            let mut live = bars.clone();
            live[2].close = 18.0;
            render(&mut manager, &live);
            // Perfect line 10, 14, 18 after a tick: slope 4, intercept 10.
            assert!(
                manager
                    .get_handles(&manager.drawings[0])
                    .contains(&(HandlePos::Point(last), Pos2::new(300.0, 320.0)))
            );
            render(&mut manager, &[]);
            assert!(manager.get_handles(&manager.drawings[0]).is_empty());
        }
    }

    /// Text extents, position zones, Fibonacci rings and repeating cycle lines are
    /// selectable away from every anchor, using their actual paint geometry.
    #[test]
    fn painted_bodies_are_hit_away_from_anchors() {
        use egui::{Context, RawInput};
        let pane = Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 400.0));
        for (tool, anchors, hit, miss) in [
            (
                DrawingToolType::Sector,
                vec![(100., 100.), (200., 100.), (100., 150.)],
                (170.71068, 170.71068),
                (220., 220.),
            ),
            (
                DrawingToolType::Sector,
                vec![(100., 100.), (200., 100.), (100., 50.)],
                (150., 50.),
                (50., 150.),
            ),
            (
                DrawingToolType::ArrowMarkLeft,
                vec![(100., 100.)],
                (110., 100.),
                (80., 100.),
            ),
            (
                DrawingToolType::ArrowMarkRight,
                vec![(100., 100.)],
                (90., 100.),
                (120., 100.),
            ),
            (
                DrawingToolType::TrendLine,
                vec![(50., 100.), (550., 100.)],
                (200., 100.),
                (510., 100.),
            ),
            (
                DrawingToolType::TextLabel,
                vec![(50., 100.)],
                (180., 105.),
                (180., 160.),
            ),
            (
                DrawingToolType::LongPos,
                vec![(50., 150.), (250., 50.), (250., 250.)],
                (180., 100.),
                (350., 300.),
            ),
            (
                DrawingToolType::FibonacciCircles,
                vec![(100., 100.), (200., 200.)],
                (150., 200.),
                (580., 390.),
            ),
            (
                DrawingToolType::CyclicLines,
                vec![(50., 100.), (150., 100.)],
                (250., 300.),
                (480., 390.),
            ),
        ] {
            let ctx = Context::default();
            let mut manager = DrawingManager::new();
            let mut drawing = Drawing::new(7, tool);
            drawing.points = anchors.into_iter().map(|(x, y)| Pos2::new(x, y)).collect();
            drawing.chart_points = drawing
                .points
                .iter()
                .map(|p| ChartPoint::new(p.x / 10.0, 500.0 - p.y as f64))
                .collect();
            if tool == DrawingToolType::Sector {
                drawing.fill_color = Some([30, 150, 180, 60]);
            }
            drawing.text = Some("A long text annotation".into());
            manager.drawings.push(drawing);
            let render = |manager: &DrawingManager| {
                ctx.run_ui(RawInput::default(), |ui| {
                    let view = ChartView {
                        price_formatter: None,
                        thousands_sep: None,
                        time_formatter: None,
                        bar_seconds: 0,
                        instrument: None,
                        bars: &[],
                        revision: 0,
                        bar_to_x: &|b| b * 10.0,
                        bar_spacing: 10.0,
                        price_to_y: &|p| 500.0 - p as f32,
                        y_to_price: &|y| 500.0 - f64::from(y),
                        time_axis: true,
                        executions: None,
                        timeframe: None,
                        finer: &[],
                    };
                    manager.render_all(ui.painter(), pane, &view);
                })
                .drop_without_applying_deltas();
            };
            render(&manager);
            assert_eq!(
                manager.hit_test(Pos2::new(hit.0, hit.1)),
                Some(7),
                "{tool:?}"
            );
            assert_eq!(
                manager.hit_test(Pos2::new(miss.0, miss.1)),
                None,
                "{tool:?}"
            );
            if tool == DrawingToolType::TextLabel {
                manager
                    .edit_drawing(7, |d| d.text = Some("x".into()))
                    .unwrap();
                assert_eq!(manager.hit_test(Pos2::new(hit.0, hit.1)), None);
            }
            manager.drawings[0].visible = false;
            assert_eq!(manager.hit_test(Pos2::new(hit.0, hit.1)), None);
            manager.delete_drawing(7);
            render(&manager);
            assert!(
                manager.painted.lock().unwrap().is_empty(),
                "deleted geometry is released"
            );
        }
    }

    /// The anchored VWAP and the volume profiles keep the clicked price in anchors that only
    /// choose bars. Over bars from 90 to 110 closing at 110, the VWAP is their HLC3, 310 / 3, and
    /// the profiles end at 110, so after placing them at 112 a click there selects nothing and a
    /// click on what they paint selects them.
    #[test]
    fn bar_laid_out_tools_are_hit_only_on_their_paint() {
        use crate::widget::test_frames::{chart, frame};
        use egui::{Context, Event, Modifiers, PointerButton};
        for tool in [
            DrawingToolType::AnchoredVWAP,
            DrawingToolType::AnchoredVolumeProfile,
            DrawingToolType::FixedRangeVolumeProfile,
        ] {
            let ctx = Context::default();
            let mut chart = chart(&[90.0], &[110.0]);
            let mut time = 0.0;
            frame(&ctx, &mut chart, time, vec![]);
            let map = chart.get_chart_mapping();
            let mut click = |chart: &mut crate::widget::Chart, pos: Pos2| {
                let button = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                for events in [
                    vec![Event::PointerMoved(pos)],
                    vec![button(true)],
                    vec![button(false)],
                    vec![],
                ] {
                    time += 0.5;
                    frame(&ctx, chart, time, events);
                }
            };
            let placed = Pos2::new(map.index_to_x(90.0), map.price_to_y(112.0));
            chart.drawings_mut().set_active_tool(Some(tool));
            click(&mut chart, placed);
            if tool == DrawingToolType::FixedRangeVolumeProfile {
                click(
                    &mut chart,
                    Pos2::new(map.index_to_x(95.0), map.price_to_y(112.0)),
                );
            }
            let manager = chart.drawings();
            let [drawing] = manager.drawings.as_slice() else {
                panic!("{tool:?} is placed once");
            };
            let id = drawing.id;
            let (_, handle) = manager.get_handles(drawing)[0];
            if tool == DrawingToolType::AnchoredVWAP {
                assert!(
                    (handle.y - map.price_to_y(310.0 / 3.0)).abs() < 0.5,
                    "{handle:?}"
                );
            }
            chart.drawings_mut().deselect();
            click(&mut chart, placed);
            assert_eq!(
                chart.drawings().selected_ids().count(),
                0,
                "{tool:?} at its placement"
            );
            click(&mut chart, handle + egui::vec2(20.0, 0.0));
            assert_eq!(
                chart.drawings().selected_ids().collect::<Vec<_>>(),
                [id],
                "{tool:?} on its paint"
            );
        }
    }

    /// Guards the tessellation cache: a drawing that paints the same shapes on consecutive frames
    /// paints last frame's tessellation, which must come out as the triangles of its shapes, and a
    /// moved drawing, or one in a layer that is then zoomed, must paint its shapes rather than the
    /// old mesh.
    #[test]
    fn cached_tessellation_matches_the_painted_shapes() {
        use egui::{Context, RawInput, epaint::Primitive};
        let ctx = Context::default();
        let pane = Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 400.0));
        let mut manager = DrawingManager::new();
        let mut drawing = Drawing::new(7, DrawingToolType::ElliottImpulse);
        drawing.points = [
            (50., 300.),
            (100., 200.),
            (150., 250.),
            (250., 80.),
            (300., 150.),
            (350., 60.),
        ]
        .map(|(x, y)| Pos2::new(x, y))
        .to_vec();
        manager.drawings.push(drawing);
        let meshes = |shapes: Vec<ClippedShape>| -> Vec<(Rect, Mesh)> {
            (ctx.tessellate(shapes, 1.0).into_iter())
                .filter_map(|p| match p.primitive {
                    Primitive::Mesh(mesh) => Some((p.clip_rect, mesh)),
                    Primitive::Callback(_) => None,
                })
                .collect()
        };
        for frame in 0..5 {
            if frame == 3 {
                manager.drawings[0].points[3].y = 40.0;
            }
            let layer = if frame == 4 {
                TSTransform::from_scaling(2.0)
            } else {
                TSTransform::IDENTITY
            };
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                ctx.set_transform_layer(ui.layer_id(), layer);
                let view = ChartView {
                    price_formatter: None,
                    thousands_sep: None,
                    time_formatter: None,
                    bar_seconds: 0,
                    instrument: None,
                    bars: &[],
                    revision: 0,
                    bar_to_x: &|b| b * 10.0,
                    bar_spacing: 10.0,
                    price_to_y: &|p| 500.0 - p as f32,
                    y_to_price: &|y| 500.0 - f64::from(y),
                    time_axis: true,
                    executions: None,
                    timeframe: None,
                    finer: &[],
                };
                manager.render_all(ui.painter(), pane, &view);
            });
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            if frame == 2 {
                assert!(
                    (shapes.iter()).any(|s| matches!(s.shape, Shape::Mesh(_))),
                    "an unchanged drawing paints its kept tessellation"
                );
            }
            let mut painted = manager.painted.lock().unwrap()[0].shapes.clone();
            painted.iter_mut().for_each(|s| s.transform(layer));
            assert!(meshes(shapes) == meshes(painted), "frame {frame}");
        }
    }
}
