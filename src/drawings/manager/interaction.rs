//! Pointer interaction: handles and drags, tool selection and drawing creation.

use super::{DrawingEventKind, DrawingManager, DrawingSyncAction, sync_id};
use crate::drawings::domain::{
    ChartPoint, Drawing, DrawingInteractionMode, DrawingToolType, HandlePos,
};
use crate::drawings::services::{DrawingCommand, HandleService};
use crate::model::PostLink;
use crate::painting::point_to_segment_distance;
use egui::{Pos2, Rect};

/// What one Ctrl or Command eraser drag has changed so far.
#[derive(Debug, Clone)]
pub(crate) struct PartialErase {
    /// The pane whose pointer owns this gesture.
    pub(crate) pane: Option<usize>,
    last: Pos2,
    /// Original list order, before any stroke was split or removed.
    order: Vec<usize>,
    /// Each original stroke before the gesture first cut it.
    pub(super) before: Vec<Drawing>,
    /// Every added piece, including those erased again during the gesture.
    added: Vec<usize>,
}

/// Parameters bounding the part of `a`..`b` within reach of the eraser segment.
/// Distance to a segment is convex, so the erased part is a single interval.
fn erased_span(a: Pos2, b: Pos2, e0: Pos2, e1: Pos2, reach: f32) -> Option<(f32, f32)> {
    if !Rect::from_two_pos(a, b)
        .expand(reach)
        .intersects(Rect::from_two_pos(e0, e1))
    {
        return None;
    }
    let gap = |t: f32| point_to_segment_distance(a.lerp(b, t), e0, e1);
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..40 {
        let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if gap(m1) < gap(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    let closest = (lo + hi) / 2.0;
    if gap(closest) > reach {
        return None;
    }
    // Keep each cut end outside the reach so a stationary pointer does not cut it again.
    let kept = |mut kept: f32, mut erased: f32| {
        for _ in 0..40 {
            let mid = (kept + erased) / 2.0;
            if gap(mid) > reach {
                kept = mid;
            } else {
                erased = mid;
            }
        }
        kept
    };
    Some((kept(0.0, closest), kept(1.0, closest)))
}

fn push_stroke_sample(piece: &mut Vec<(Pos2, ChartPoint)>, sample: (Pos2, ChartPoint)) {
    if piece.last().is_none_or(|last| last.0 != sample.0) {
        piece.push(sample);
    }
}

fn finish_stroke_piece(
    original: &Drawing,
    piece: &mut Vec<(Pos2, ChartPoint)>,
    pieces: &mut Vec<Drawing>,
) {
    if piece.len() >= 2
        && piece
            .windows(2)
            .map(|p| p[0].0.distance(p[1].0))
            .sum::<f32>()
            >= 1.0
    {
        let mut drawing = original.clone();
        drawing.points = piece.iter().map(|p| p.0).collect();
        drawing.chart_points = piece.iter().map(|p| p.1).collect();
        pieces.push(drawing);
    }
    piece.clear();
}

/// `None` leaves the stroke exactly as it was, including duplicate samples.
fn cut_stroke(drawing: &Drawing, from: Pos2, to: Pos2) -> Option<Vec<Drawing>> {
    const ERASER_REACH: f32 = 5.0;
    let reach = ERASER_REACH.max(drawing.stroke_width / 2.0);
    let outside = |p| point_to_segment_distance(p, from, to) > reach;
    let mut piece = Vec::new();
    let mut pieces = Vec::new();
    let mut cut = false;
    if outside(drawing.points[0]) {
        piece.push((drawing.points[0], drawing.chart_points[0]));
    }
    for i in 0..drawing.points.len() - 1 {
        let (a, b) = (drawing.points[i], drawing.points[i + 1]);
        let (ca, cb) = (drawing.chart_points[i], drawing.chart_points[i + 1]);
        let at = |t| {
            // shortcut: the price is interpolated linearly, so on a log scale a cut end can sit slightly off the painted chord; map the screen point back through the price scale if that shows.
            (
                a.lerp(b, t),
                ChartPoint::new(
                    ca.bar_idx + (cb.bar_idx - ca.bar_idx) * t,
                    ca.price + (cb.price - ca.price) * f64::from(t),
                ),
            )
        };
        if let Some((left, right)) = erased_span(a, b, from, to, reach) {
            cut = true;
            if outside(a) {
                push_stroke_sample(&mut piece, at(left));
                finish_stroke_piece(drawing, &mut piece, &mut pieces);
            }
            if outside(b) {
                push_stroke_sample(&mut piece, at(right));
                push_stroke_sample(&mut piece, (b, cb));
            }
        } else {
            push_stroke_sample(&mut piece, (b, cb));
        }
    }
    if !cut {
        return None;
    }
    finish_stroke_piece(drawing, &mut piece, &mut pieces);
    Some(pieces)
}

impl DrawingManager {
    /// Whether a modifier area gesture owns the pointer, including after modifier release
    /// or cancellation until the primary button is released.
    pub(crate) fn box_selection_input(&mut self, ui: &egui::Ui) -> bool {
        let frame = ui.ctx().cumulative_frame_nr();
        if let Some(area) = &mut self.selection.area {
            // Give the owner the release frame, then free input even if no pane handled it.
            match area.release_frame {
                Some(released) if released != frame => self.end_selection_area(),
                None if !ui.input(|i| i.pointer.primary_down()) => {
                    area.release_frame = Some(frame);
                    ui.ctx().request_repaint();
                }
                _ => {}
            }
        }
        let (pressed, held, modifier, origin) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down() || i.pointer.primary_released(),
                i.modifiers.ctrl || i.modifiers.command,
                i.pointer.press_origin(),
            )
        });
        if pressed && self.selection.area_press.is_none_or(|(at, _)| at != frame) {
            let empty = self.active_tool.is_none()
                && !self.eraser_mode
                && modifier
                && origin.is_some_and(|p| {
                    (if self.pane_clips.is_empty() {
                        self.pane_rect.contains(p)
                    } else {
                        self.pane_clips.values().any(|rect| rect.contains(p))
                    }) && self.hit_test(p).is_none()
                });
            self.selection.area_press = Some((frame, empty));
        }
        held && (self.selection.area.is_some()
            || (modifier && self.selection.area_press.is_some_and(|(_, empty)| empty)))
    }

    /// The live selection area, if a gesture owns the pointer.
    pub(crate) fn selection_area(&self) -> Option<&crate::drawings::services::SelectionArea> {
        self.selection.area.as_ref()
    }

    /// Starts an area gesture in `pane` at `origin`, remembering the selection it adds to.
    pub(crate) fn begin_selection_area(&mut self, origin: Pos2, pane: Option<usize>) {
        self.selection.begin_area(origin, pane);
    }

    /// Ends the area gesture, keeping the selection it made.
    pub(crate) fn end_selection_area(&mut self) {
        self.selection.area = None;
    }

    /// Selects the visible drawings of this pane whose painted geometry meets `rect`, on top of
    /// the selection the gesture began with.
    pub(crate) fn update_selection_area(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let painted = self.painted.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<_> = self
            .drawings
            .iter()
            .filter(|drawing| {
                drawing.selectable
                    && self.shows(drawing)
                    && if self.owns_pane(drawing) {
                        painted
                            .iter()
                            .find(|p| p.id == drawing.id && p.points == drawing.points)
                            .is_some_and(|p| {
                                crate::drawings::services::SelectionService::intersects_painted(
                                    ctx, &p.shapes, rect,
                                )
                            })
                    } else {
                        drawing.reaches_other_panes()
                            && (drawing.points.first())
                                .is_some_and(|point| rect.x_range().contains(point.x))
                    }
            })
            .map(|d| d.id)
            .collect();
        drop(painted);
        self.selection.update_area(ids);
    }

    /// Erases the stroke parts crossed since the previous call, or since `start` for a new
    /// gesture. [`Self::end_drag_handle`] records the whole gesture and queues its saves.
    pub(crate) fn erase_strokes_to(&mut self, start: Pos2, to: Pos2, pane: Option<usize>) {
        if !start.is_finite() || !to.is_finite() {
            return;
        }
        let mut erase = self.partial_erase.take().unwrap_or_else(|| PartialErase {
            pane,
            last: start,
            order: self.drawings.iter().map(|d| d.id).collect(),
            before: Vec::new(),
            added: Vec::new(),
        });
        let candidates: Vec<_> = self
            .drawings
            .iter()
            .filter(|d| {
                matches!(
                    d.tool_type,
                    DrawingToolType::Brush | DrawingToolType::Highlighter
                ) && d.custom_tool.is_none()
                    && self.accepts_user_edits(d)
                    && d.selectable
                    && self.shows(d)
                    && self.owns_pane(d)
                    && d.points.len() >= 2
                    && d.points.len() == d.chart_points.len()
                    && d.points.iter().all(|p| p.is_finite())
                    && d.chart_points
                        .iter()
                        .all(|p| p.bar_idx.is_finite() && p.price.is_finite())
            })
            .map(|d| d.id)
            .collect();
        for id in candidates {
            let Some(index) = self.drawings.iter().position(|d| d.id == id) else {
                continue;
            };
            let Some(pieces) = cut_stroke(&self.drawings[index], erase.last, to) else {
                continue;
            };
            let original = self.drawings.remove(index);
            if !erase.before.iter().any(|d| d.id == id) && !erase.added.contains(&id) {
                erase.before.push(original);
            }
            if pieces.is_empty() {
                self.selection.deselect(id);
            }
            for (offset, mut piece) in pieces.into_iter().enumerate() {
                if offset > 0 {
                    piece.id = self.take_id();
                    piece.stored_id = None;
                    piece.created_at = None;
                    erase.added.push(piece.id);
                }
                self.drawings.insert(index + offset, piece);
            }
        }
        erase.last = to;
        self.partial_erase = Some(erase);
    }

    fn end_partial_erase(&mut self) {
        let Some(erase) = self.partial_erase.take() else {
            return;
        };
        if erase.before.is_empty() {
            return;
        }
        for old in &erase.before {
            if self.drawings.iter().any(|d| d.id == old.id) {
                self.queue_edit(old);
            } else {
                if old.saveable {
                    self.queue(DrawingSyncAction::Delete(sync_id(old)));
                }
                self.report(old.id, DrawingEventKind::Removed);
            }
        }
        for id in &erase.added {
            if self.drawings.iter().any(|d| d.id == *id) {
                self.queue(DrawingSyncAction::SaveDrawing(*id));
                self.report(*id, DrawingEventKind::Created);
            }
        }
        let ids = erase
            .before
            .iter()
            .map(|d| d.id)
            .chain(erase.added)
            .collect();
        let mut drawings: Vec<_> = erase
            .before
            .into_iter()
            .map(|d| {
                // A stroke added while the drag ran goes back after the others.
                let index = erase.order.iter().position(|id| *id == d.id);
                (index.unwrap_or(erase.order.len()), d)
            })
            .collect();
        drawings.sort_by_key(|(index, _)| *index);
        self.history.push_command(DrawingCommand::Snapshot {
            drawings,
            ids,
            moved: false,
        });
    }

    // === Handle delegation ===

    /// Returns the selection handle positions for a drawing (tool-type-aware).
    /// Regression trends use the fitted endpoints from the last [`Self::render_all`].
    pub fn get_handles(&self, drawing: &Drawing) -> Vec<(HandlePos, Pos2)> {
        HandleService::get_handles(&self.handle_drawing(drawing))
    }

    /// Hit-tests a point against the handles of a drawing.
    ///
    /// Returns the [`HandlePos`] if a handle was hit, `None` otherwise.
    pub fn hit_test_handle(&self, drawing: &Drawing, point: Pos2) -> Option<HandlePos> {
        if !drawing.selectable
            || !self.accepts_user_edits(drawing)
            || !self.shows(drawing)
            || (!self.pane_clips.is_empty()
                && !self
                    .pane_clips
                    .get(&drawing.pane)
                    .is_some_and(|rect| rect.contains(point)))
        {
            return None;
        }
        HandleService::hit_test_handle(
            &self.handle_drawing(drawing),
            point,
            self.options.handle_config.size,
        )
    }

    /// Begins a handle drag operation, saving the drawing's current state for undo. A locked
    /// drawing, one whose user edits are off, or any drawing while [`Self::set_locked`] locks them
    /// all, is not dragged.
    pub fn start_drag_handle(&mut self, drawing_id: usize, handle: HandlePos) {
        if let Some(drawing) = self.drawings.iter().find(|d| {
            d.id == drawing_id && d.selectable && self.accepts_user_edits(d) && self.shows(d)
        }) {
            self.dragging_handle = Some((drawing_id, handle));
            self.drag_old_state = Some(drawing.clone());
            self.drag_origin = (handle == HandlePos::Middle)
                .then(|| {
                    HandleService::get_handles(drawing)
                        .into_iter()
                        .find(|(h, _)| *h == handle)
                        .map(|(_, p)| p)
                })
                .flatten();
        }
    }

    /// Begins moving the anchors that move with the body (all but a bars pattern's source)
    /// from a grab at `origin`, retaining the grab offset.
    /// Locked drawings, those whose user edits are off, and every drawing while
    /// [`Self::set_locked`] locks them all ignore the grab. The move shares the
    /// handle drag's undo and sync lifecycle.
    pub fn start_drag_body(&mut self, drawing_id: usize, origin: Pos2) {
        self.start_drag_handle(drawing_id, HandlePos::Middle);
        if self.dragging_handle == Some((drawing_id, HandlePos::Middle)) {
            self.drag_origin = Some(origin);
            self.drag_group = self
                .drawings
                .iter()
                .filter(|d| {
                    d.id != drawing_id
                        && self.pane_members.contains(&d.pane)
                        && d.selectable
                        && self.selection.is_selected(d.id)
                        && self.accepts_user_edits(d)
                        && self.shows(d)
                })
                .cloned()
                .collect();
        }
    }

    /// Swaps a body or move handle drag onto copies of the drawings it moves, leaving the
    /// originals in place. An anchor handle drag reshapes its drawing and copies nothing.
    pub(crate) fn copy_dragged_drawings(&mut self) {
        let Some((_, handle @ HandlePos::Middle)) = self.dragging_handle else {
            return;
        };
        let Some(old) = self.drag_old_state.take() else {
            return;
        };
        let primary_id = old.id;
        let mut copies = std::mem::take(&mut self.drag_group);
        copies.push(old);
        copies.sort_by_key(|copy| {
            (
                copy.z_order,
                self.drawings.iter().position(|d| d.id == copy.id),
            )
        });
        // A copy that could not be created ends the gesture, as a grab of a locked drawing does.
        if copies
            .iter()
            .any(|copy| self.validate_created(copy).is_err())
        {
            self.dragging_handle = None;
            self.drag_origin = None;
            return;
        }
        let primary = copies.iter().position(|d| d.id == primary_id).unwrap();
        for copy in &mut copies {
            copy.id = self.take_id();
            copy.stored_id = None;
            copy.created_at = None;
            copy.z_order = self.top_z_order();
            self.place_locally(copy);
            self.drawings.push(copy.clone());
        }
        let old = copies.remove(primary);
        self.dragging_handle = Some((old.id, handle));
        self.drag_old_state = Some(old.clone());
        self.drag_group = copies;
        self.select_drawings(
            self.drag_group
                .iter()
                .map(|d| d.id)
                .chain([old.id])
                .collect::<Vec<_>>(),
        );
        self.drag_copy = true;
    }

    pub(crate) fn constrains_angle(tool: DrawingToolType) -> bool {
        use DrawingToolType as T;
        matches!(
            tool,
            T::TrendLine
                | T::Ray
                | T::ExtendedLine
                | T::InfoLine
                | T::TrendAngle
                | T::Arrow
                | T::ParallelChannel
                | T::DisjointChannel
                | T::FlatTopBottom
                | T::RegressionTrend
                | T::FibonacciChannel
        )
    }

    /// Tools whose first two anchors span a box that Shift keeps square on screen, while the
    /// drawing is placed and while one of its corners is dragged: a Fib circle comes out round
    /// and a Gann 1x1 line runs at 45 degrees.
    pub(crate) fn squares_box(tool: DrawingToolType) -> bool {
        use DrawingToolType as T;
        matches!(
            tool,
            T::Rect
                | T::Ellipse
                | T::FibonacciCircles
                | T::GannBox
                | T::GannSquare
                | T::GannFixed
                | T::GannFan
        )
    }

    /// The far corner of the square on `anchor` toward `point`: its side is the larger of the
    /// two distances, cut to the room a positive `bounds` leaves in that direction.
    pub(crate) fn square_corner(anchor: Pos2, point: Pos2, bounds: egui::Rect) -> Pos2 {
        let delta = point - anchor;
        let direction = egui::vec2(
            if delta.x < 0.0 { -1.0 } else { 1.0 },
            if delta.y < 0.0 { -1.0 } else { 1.0 },
        );
        let mut side = delta.x.abs().max(delta.y.abs());
        if bounds.is_positive() {
            let room = egui::vec2(
                if direction.x < 0.0 {
                    anchor.x - bounds.left()
                } else {
                    bounds.right() - anchor.x
                },
                if direction.y < 0.0 {
                    anchor.y - bounds.top()
                } else {
                    bounds.bottom() - anchor.y
                },
            );
            side = side.min(room.x).min(room.y).max(0.0);
        }
        anchor + direction * side
    }

    /// The corner a Shift drag of `handle` keeps fixed while it squares the box, and the price at
    /// that corner's screen y: the other anchor, or for a box's mixed corner the opposite one.
    fn square_anchor(&self, drawing: &Drawing, handle: HandlePos) -> Option<(Pos2, f64)> {
        if !self.interaction_modifiers.shift
            || drawing.custom_tool.is_some()
            || !Self::squares_box(drawing.tool_type)
        {
            return None;
        }
        let ([first, second, ..], [a, b, ..]) =
            (drawing.points.as_slice(), drawing.chart_points.as_slice())
        else {
            return None;
        };
        match handle {
            HandlePos::Start | HandlePos::Point(0) | HandlePos::TopLeft => Some((*second, b.price)),
            HandlePos::End | HandlePos::Point(1) | HandlePos::BottomRight => {
                Some((*first, a.price))
            }
            HandlePos::TopRight => Some((Pos2::new(first.x, second.y), b.price)),
            HandlePos::BottomLeft => Some((Pos2::new(second.x, first.y), a.price)),
            _ => None,
        }
    }

    // Project onto the nearest 45-degree direction. Integer directions keep diagonals exact.
    fn constrain_angle(&self, drawing: &Drawing, index: usize, point: Pos2) -> Pos2 {
        if !self.interaction_modifiers.shift
            || drawing.custom_tool.is_some()
            || !Self::constrains_angle(drawing.tool_type)
        {
            return point;
        }
        let anchor_index = if index == 0 { 1 } else { index - 1 };
        let Some(&anchor) = drawing.points.get(anchor_index) else {
            return point;
        };
        let delta = point - anchor;
        let angle =
            (delta.angle() / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4;
        let direction = egui::vec2(angle.cos().round(), angle.sin().round());
        let mut offset = direction * (delta.dot(direction) / direction.length_sq());
        // Clip along the ray so an off-pane anchor keeps the same angle at the pane edge.
        if self.pane_rect.is_positive() {
            let mut first = 0.0_f32;
            let mut last = f32::INFINITY;
            for (start, step, min, max) in [
                (
                    anchor.x,
                    direction.x,
                    self.pane_rect.left(),
                    self.pane_rect.right(),
                ),
                (
                    anchor.y,
                    direction.y,
                    self.pane_rect.top(),
                    self.pane_rect.bottom(),
                ),
            ] {
                if step == 0.0 {
                    if start < min || start > max {
                        last = f32::NEG_INFINITY;
                    }
                } else {
                    let a = (min - start) / step;
                    let b = (max - start) / step;
                    first = first.max(a.min(b));
                    last = last.min(a.max(b));
                }
            }
            if first <= last {
                let distance = delta.dot(direction) / direction.length_sq();
                offset = direction * distance.clamp(first, last);
            }
        }
        anchor + offset
    }

    fn constrain_preview(&self, point: Pos2) -> Pos2 {
        self.curr_drawing.as_ref().map_or(point, |drawing| {
            let index = drawing
                .points
                .len()
                .saturating_sub(usize::from(self.preview_point));
            self.constrain_angle(drawing, index, point)
        })
    }

    /// Updates the position of the currently dragged handle to `new_pos`,
    /// applying snap behavior and coordinate conversion.
    /// `translate_price(price, from_y, to_y)` shifts whole-drawing prices in scale units;
    /// `y_to_price` retains the pointer bounds for individual handles.
    pub fn update_drag_handle<F, G, H>(
        &mut self,
        new_pos: Pos2,
        x_to_bar: F,
        y_to_price: G,
        translate_price: H,
    ) where
        F: Fn(f32) -> f32,
        G: Fn(f32) -> f64,
        H: Fn(f64, f32, f32) -> f64,
    {
        if let Some((id, handle)) = self.dragging_handle {
            let all_locked = self.locked;
            // A derived handle can be rounded, clamped or shifted away from its stored anchor,
            // so a drag that stays within the handle's bar leaves the drawing as it is.
            let Some(drawing) = self.drawings.iter().find(|d| d.id == id) else {
                return;
            };
            if self.shared_filter.hides(drawing) {
                return;
            }
            if matches!(
                drawing.tool_type,
                DrawingToolType::RegressionTrend | DrawingToolType::AnchoredVWAP
            ) && self.get_handles(drawing).into_iter().any(|(h, point)| {
                h == handle
                    && x_to_bar(new_pos.x).round() == x_to_bar(point.x).round()
                    && (drawing.tool_type == DrawingToolType::RegressionTrend
                        || drawing.points.first().is_some_and(|p| p.x != point.x))
            }) {
                return;
            }
            let table_edge = matches!(
                handle,
                HandlePos::Column(_) | HandlePos::Row(_) | HandlePos::BottomRight
            );
            // Size and rotation handles follow the pointer rather than a bar's price.
            let free = handle != HandlePos::Middle
                && self.drawings.iter().any(|d| {
                    d.id == id
                        && (matches!(
                            d.tool_type,
                            DrawingToolType::FontIcon
                                | DrawingToolType::Sticker
                                | DrawingToolType::Image
                        ) || (d.tool_type == DrawingToolType::Table && table_edge))
                });
            let mut snapped = if free {
                new_pos
            } else {
                self.snap_point(new_pos, &self.drawings)
            };
            let mut constrained_price = None;
            if self.interaction_modifiers.shift
                && let Some(origin) = self.drag_origin
            {
                let delta = snapped - origin;
                if delta.x.abs() >= delta.y.abs() {
                    snapped.y = origin.y;
                } else {
                    snapped.x = origin.x;
                }
            } else if let Some(drawing) = self.drawings.iter().find(|d| d.id == id) {
                let index = match handle {
                    HandlePos::Start => Some(0),
                    HandlePos::End => Some(1),
                    HandlePos::Point(index) => Some(index),
                    _ => None,
                };
                if let Some(index) = index {
                    snapped = self.constrain_angle(drawing, index, snapped);
                    let anchor_index = if index == 0 { 1 } else { index - 1 };
                    if self.interaction_modifiers.shift
                        && Self::constrains_angle(drawing.tool_type)
                        && drawing.custom_tool.is_none()
                        && let Some((anchor, chart_anchor)) = drawing
                            .points
                            .get(anchor_index)
                            .zip(drawing.chart_points.get(anchor_index))
                    {
                        // Use the fixed anchor's current projection, including after a view change.
                        constrained_price = Some((chart_anchor.price, anchor.y));
                    }
                }
                if let Some((anchor, price)) = self.square_anchor(drawing, handle) {
                    snapped = Self::square_corner(anchor, snapped, self.pane_rect);
                    constrained_price = Some((price, anchor.y));
                }
            }
            // Shift edits receive precise bars for the angle or the square; other Shift edits
            // keep whole bars while anchors snap to bars in time.
            let whole_bars = self.interaction_modifiers.shift
                && constrained_price.is_none()
                && self.options.snap_to_time;
            let x_to_bar = |x| {
                let bar = x_to_bar(x);
                if whole_bars { bar.round() } else { bar }
            };
            if let Some(origin) = self.drag_origin {
                let bars = x_to_bar(snapped.x) - x_to_bar(origin.x);
                for old in &self.drag_group {
                    if let Some(drawing) = self.drawings.iter_mut().find(|d| {
                        d.id == old.id
                            && !all_locked
                            && d.accepts_user_edits()
                            && !self.shared_filter.hides(d)
                    }) {
                        let first = old.first_moved_anchor();
                        for (point, before) in drawing
                            .chart_points
                            .iter_mut()
                            .zip(&old.chart_points)
                            .skip(first)
                        {
                            *point = ChartPoint::new(
                                before.bar_idx + bars,
                                translate_price(before.price, origin.y, snapped.y),
                            );
                        }
                        for (point, before) in
                            drawing.points.iter_mut().zip(&old.points).skip(first)
                        {
                            *point = *before + (snapped - origin);
                        }
                        if let Some([x, y]) = old.screen_anchor {
                            drawing.screen_anchor = Some([
                                x + (snapped.x - origin.x) / self.pane_rect.width(),
                                y + (snapped.y - origin.y) / self.pane_rect.height(),
                            ]);
                        }
                    }
                }
            }
            // A table sizes itself from the grid it was last painted with.
            let table_edges = self
                .drawings
                .iter()
                .find(|d| d.id == id && d.tool_type == DrawingToolType::Table && table_edge)
                .map(|d| self.handle_drawing(d).into_owned().points);
            if let Some(drawing) = self
                .drawings
                .iter_mut()
                .find(|d| d.id == id && !all_locked && d.accepts_user_edits())
            {
                if let (Some(origin), Some(old)) = (self.drag_origin, &self.drag_old_state) {
                    let bars = x_to_bar(snapped.x) - x_to_bar(origin.x);
                    // Dragging a label leaves the point it annotates; a selection, a copy or a
                    // note saved without a label anchor moves whole.
                    let skip = usize::from(
                        self.drag_group.is_empty()
                            && !self.drag_copy
                            && old.points.len() > 1
                            && matches!(
                                drawing.tool_type,
                                DrawingToolType::Callout
                                    | DrawingToolType::Note
                                    | DrawingToolType::PriceNote
                            ),
                    );
                    let skip = skip.max(old.first_moved_anchor());
                    // A line moved from a pane it only reaches moves in time: that pane's price
                    // scale is not its own.
                    let keeps_price = !self.pane_members.contains(&drawing.pane);
                    for (point, before) in drawing
                        .chart_points
                        .iter_mut()
                        .zip(&old.chart_points)
                        .skip(skip)
                    {
                        *point = ChartPoint::new(
                            before.bar_idx + bars,
                            if keeps_price {
                                before.price
                            } else {
                                translate_price(before.price, origin.y, snapped.y)
                            },
                        );
                    }
                    let moved = snapped - origin;
                    let moved = if keeps_price {
                        egui::vec2(moved.x, 0.0)
                    } else {
                        moved
                    };
                    for (point, before) in drawing.points.iter_mut().zip(&old.points).skip(skip) {
                        *point = *before + moved;
                    }
                } else if let Some(edges) = &table_edges {
                    drawing.resize_table(handle, snapped, edges);
                } else {
                    HandleService::update_handle(
                        drawing,
                        handle,
                        snapped,
                        x_to_bar,
                        |y| {
                            constrained_price.map_or_else(
                                || y_to_price(y),
                                |(price, from)| translate_price(price, from, y),
                            )
                        },
                        &translate_price,
                    );
                }
                if drawing.screen_anchor.is_some()
                    && let Some(pos) = drawing.points.first()
                {
                    drawing.screen_anchor = Some([
                        (pos.x - self.pane_rect.left()) / self.pane_rect.width(),
                        (pos.y - self.pane_rect.top()) / self.pane_rect.height(),
                    ]);
                }
                // A drawing moved in time from a pane it only reaches keeps its prices, and a
                // regression trend or anchored VWAP takes them from its bars.
                self.drag_crosshair = (self.pane_members.contains(&drawing.pane)
                    && !matches!(
                        drawing.tool_type,
                        DrawingToolType::RegressionTrend | DrawingToolType::AnchoredVWAP
                    ))
                .then_some(snapped.y);
            }
        }
    }

    /// Keeps each anchored text and each table anchored to the screen of this pane on the bar
    /// and price under the point it is drawn at, so its coordinates follow its pane position
    /// through pans, zooms and resizes, and a table taken off the screen stays where it is shown.
    /// A bar or price already within half a pixel of that point is kept, so an exact time or price
    /// set from code stays exact, and a whole bar within half a pixel is taken over a fraction.
    /// Called by the chart after the pane's screen coordinates are updated; the pane position is
    /// left as it is, and nothing is queued for saving.
    pub(crate) fn place_anchored_text(
        &mut self,
        bar_to_x: impl Fn(f32) -> f32,
        x_to_bar: impl Fn(f32) -> f32,
        price_to_y: impl Fn(f64) -> f32,
        y_to_price: impl Fn(f32) -> f64,
    ) {
        let near = |a: f32, b: f32| (a - b).abs() <= 0.5;
        for drawing in self.drawings.iter_mut().chain(&mut self.curr_drawing) {
            if !drawing.pins_to_pane()
                || drawing.screen_anchor.is_none()
                || !self.pane_members.contains(&drawing.pane)
            {
                continue;
            }
            let (Some(&pos), Some(point)) =
                (drawing.points.first(), drawing.chart_points.first_mut())
            else {
                continue;
            };
            if !near(bar_to_x(point.bar_idx), pos.x) {
                let index = x_to_bar(pos.x);
                let whole = index.round();
                let bar = if near(bar_to_x(whole), pos.x) {
                    whole
                } else {
                    index
                };
                if bar.is_finite() {
                    point.bar_idx = bar;
                }
            }
            if !near(price_to_y(point.price), pos.y) {
                let price = y_to_price(pos.y);
                if price.is_finite() {
                    point.price = price;
                }
            }
        }
    }

    /// Puts each pin of this pane that still carries a pane position on the bar and price under
    /// that position, and clears the position, so pins saved by earlier releases stay where they
    /// were shown. Called by the chart after the pane's screen coordinates are updated.
    pub(crate) fn anchor_pins_to_bars(
        &mut self,
        x_to_bar: impl Fn(f32) -> f32,
        y_to_price: impl Fn(f32) -> f64,
    ) {
        let pane = self.pane_rect;
        if !pane.is_finite() || pane.width() <= 0.0 || pane.height() <= 0.0 {
            return;
        }
        let mut converted = Vec::new();
        for drawing in self.drawings.iter_mut().chain(&mut self.curr_drawing) {
            let Some([x, y]) = drawing.screen_anchor else {
                continue;
            };
            if drawing.tool_type != DrawingToolType::AnchoredNote
                || !self.pane_members.contains(&drawing.pane)
            {
                continue;
            }
            let pos = pane.min + egui::vec2(x * pane.width(), y * pane.height());
            let anchor = ChartPoint::new(x_to_bar(pos.x), y_to_price(pos.y));
            if let (Some(point), Some(chart_point), true) = (
                drawing.points.first_mut(),
                drawing.chart_points.first_mut(),
                anchor.bar_idx.is_finite() && anchor.price.is_finite(),
            ) {
                *point = pos;
                *chart_point = anchor;
                drawing.screen_anchor = None;
                converted.push(drawing.id);
            }
        }
        for id in converted {
            self.queue_update(id);
            if self.drawings.iter().any(|d| d.id == id) {
                self.report(id, DrawingEventKind::AnchorsChanged);
            }
        }
    }

    /// Ends the current handle drag, [`Self::drag_edit_drawing`] gesture or Ctrl/Command
    /// eraser drag, pushing one command to the undo history and queuing the whole edit for saving.
    /// A copy drag records the additions instead, so undo removes every copy.
    pub fn end_drag_handle(&mut self) {
        self.end_partial_erase();
        let moved = self.drag_origin.is_some();
        if let Some(old_state) = self.drag_old_state.take() {
            if std::mem::take(&mut self.drag_copy) {
                let mut ids: Vec<_> = std::mem::take(&mut self.drag_group)
                    .iter()
                    .map(|d| d.id)
                    .collect();
                ids.push(old_state.id);
                ids.sort_by_key(|id| self.drawings.iter().position(|d| d.id == *id));
                for &id in &ids {
                    self.queue(DrawingSyncAction::SaveDrawing(id));
                    self.report(id, DrawingEventKind::Created);
                }
                self.history
                    .push_command(crate::drawings::services::DrawingCommand::Snapshot {
                        drawings: Vec::new(),
                        ids,
                        moved: false,
                    });
                self.dragging_handle = None;
                self.drag_origin = None;
                return;
            }
            self.queue_change(&old_state, moved);
            if self.drag_group.is_empty() {
                if moved {
                    self.history.push_moved(old_state.id, old_state);
                } else {
                    self.history.push_modify(old_state.id, old_state);
                }
            } else {
                let mut before = std::mem::take(&mut self.drag_group);
                for drawing in &before {
                    self.queue_change(drawing, moved);
                }
                before.push(old_state);
                let snapshot = self
                    .drawings
                    .iter()
                    .enumerate()
                    .filter_map(|(index, drawing)| {
                        let old = before.iter().find(|old| old.id == drawing.id)?;
                        Some((index, old.clone()))
                    })
                    .collect();
                if moved {
                    self.history.push_moved_snapshot(snapshot);
                } else {
                    self.history.push_snapshot(snapshot);
                }
            }
        }
        self.dragging_handle = None;
        self.drag_origin = None;
    }

    // === Tool management ===

    /// Sets the active drawing tool and returns whether it is now active. Pass `None` to exit
    /// drawing mode and return to selection/pointer mode. A tool cancels any in-progress
    /// drawing and leaves eraser mode. A built-in tool the [`registry`](Self::registry)
    /// disables is not set: the manager returns to selection mode, as with `None`, and the
    /// call returns `false`.
    pub fn set_active_tool(&mut self, tool: Option<DrawingToolType>) -> bool {
        self.active_custom_tool = None;
        let set = tool.filter(|tool| self.registry.availability(*tool).enabled);
        self.active_tool = set;
        self.cancel_curr_drawing();
        if set.is_some() {
            self.eraser_mode = false;
        }
        set == tool
    }

    /// The registered tool selected for the next placement, or `None` for a built-in tool.
    pub fn active_custom_tool(&self) -> Option<&str> {
        self.active_custom_tool.as_deref()
    }

    /// The built-in tool the next pointer placement uses, or `None` in selection mode. A
    /// registered tool is active as [`DrawingToolType::Polyline`] with its id in
    /// [`Self::active_custom_tool`]. Set it with [`Self::set_active_tool`] or
    /// [`Self::set_custom_tool`].
    pub fn active_tool(&self) -> Option<DrawingToolType> {
        self.active_tool
    }

    /// Whether a click deletes the drawing under the pointer instead of selecting it. Switch
    /// it with [`Self::set_eraser_mode`]. With Ctrl or Command held, a drag erases parts of
    /// unlocked brush and highlighter strokes, keeping the rest in the same style as one undo step.
    pub fn is_eraser_mode(&self) -> bool {
        self.eraser_mode
    }

    /// The drawing being placed. It joins [`Self::drawings`] when completed, except for the
    /// temporary [`DrawingToolType::Measure`] ruler.
    pub fn curr_drawing(&self) -> Option<&Drawing> {
        self.curr_drawing.as_ref()
    }

    /// The drawing being placed, to adjust its settings before it is completed, such as the
    /// glyph size of an icon that [`Self::start_icon_insertion`] prepared.
    pub fn curr_drawing_mut(&mut self) -> Option<&mut Drawing> {
        self.curr_drawing.as_mut()
    }

    /// The drawing and handle being dragged, as `(drawing_id, handle)`, from
    /// [`Self::start_drag_handle`] or [`Self::start_drag_body`] until [`Self::end_drag_handle`].
    pub fn dragging_handle(&self) -> Option<(usize, HandlePos)> {
        self.dragging_handle
    }

    /// Whether a drag, continuous edit or Ctrl/Command eraser drag is in progress, which
    /// [`Self::end_drag_handle`] records as one step from the state it started in.
    pub(crate) fn drag_in_progress(&self) -> bool {
        self.drag_old_state.is_some() || self.partial_erase.is_some()
    }

    /// Starts a registered tool's multi-click construction. One-anchor tools complete on the
    /// first click. The host picker uses `registry.custom_tools()` for its ids and names.
    /// An unknown or disabled tool returns an error and leaves the state unchanged.
    pub fn set_custom_tool(&mut self, id: &str) -> Result<(), &'static str> {
        if self.registry.get(id).is_none() {
            return Err("Unknown drawing tool");
        }
        if !self.registry.custom_availability(id).enabled {
            return Err("Drawing tool is disabled");
        }
        self.cancel_curr_drawing();
        self.eraser_mode = false;
        self.active_tool = Some(DrawingToolType::Polyline);
        self.active_custom_tool = Some(id.into());
        Ok(())
    }

    /// Shows a registered tool's settings and records a changed draft as one undoable edit.
    /// Unknown tools, locked drawings, drawings whose user edits are off and every drawing while
    /// all are locked show no editor and return false.
    pub fn show_custom_settings(&mut self, ui: &mut egui::Ui, id: usize) -> bool {
        let Some(drawing) = self
            .drawings
            .iter()
            .find(|d| d.id == id && self.accepts_user_edits(d))
        else {
            return false;
        };
        let Some(tool) = drawing
            .custom_tool
            .as_deref()
            .and_then(|id| self.registry.get(id))
        else {
            return false;
        };
        let mut settings = drawing.custom_settings.clone();
        if !tool.implementation.settings(ui, &mut settings) || settings == drawing.custom_settings {
            return false;
        }
        self.edit_drawing(id, |drawing| drawing.custom_settings = settings)
            .is_ok()
    }

    /// Switches eraser mode on or off. In eraser mode a click on the chart deletes the
    /// drawing under the pointer, unless it is locked. Switching it on leaves the active tool
    /// and cancels any in-progress drawing; choosing a tool with [`Self::set_active_tool`]
    /// switches it off. With Ctrl or Command held at the press, a drag erases parts of unlocked
    /// brush and highlighter strokes, keeping the rest in the same style as one undo step.
    pub fn set_eraser_mode(&mut self, on: bool) {
        self.eraser_mode = on;
        if on {
            self.active_custom_tool = None;
            self.active_tool = None;
            self.cancel_curr_drawing();
        }
    }

    /// Start text annotation mode
    ///
    /// Activates the Note drawing tool, allowing the user to click the bar and price to
    /// annotate, then where the label goes.
    pub fn start_text_annotation(&mut self) {
        self.set_active_tool(Some(DrawingToolType::Note));
    }

    /// Start icon/emoji insertion mode
    ///
    /// Prepares a bundled icon, Unicode emoji or `sticker:` glyph,
    /// allowing the user to click on the chart to place it.
    pub fn start_icon_insertion(&mut self, icon_name: String) {
        let tool = if icon_name.starts_with("sticker:") {
            DrawingToolType::Sticker
        } else {
            DrawingToolType::FontIcon
        };
        if !self.registry.availability(tool).enabled {
            return;
        }
        self.set_active_tool(Some(tool));

        // Create a new drawing with the icon name
        let id = self.take_id();
        let mut drawing = self.new_drawing(id, tool);
        drawing.text = Some(icon_name);
        drawing.completed = false; // Not complete until user clicks

        // Set as current drawing (will be placed on next click)
        self.curr_drawing = Some(drawing);
    }

    /// Prepares a post or idea card showing `post`, placed by the next click on the chart, as
    /// [`Self::start_icon_insertion`] does for a picked icon. The tool's saved defaults apply,
    /// and the inline editor does not open, since the card has its content. Does nothing for
    /// other tools or a disabled one. On a chart, the card stands on the bar of the time its
    /// content was published, at the clicked price, as
    /// [`Chart::set_post_source`](crate::widget::Chart::set_post_source) describes.
    pub fn start_post_insertion(&mut self, tool: DrawingToolType, post: PostLink) {
        if !matches!(tool, DrawingToolType::Tweet | DrawingToolType::Idea)
            || !self.registry.availability(tool).enabled
        {
            return;
        }
        self.set_active_tool(Some(tool));
        let id = self.take_id();
        let mut drawing = self.new_drawing(id, tool);
        drawing.post = Some(post);
        drawing.completed = false;
        self.curr_drawing = Some(drawing);
    }

    // === Drawing lifecycle ===

    /// `point` with the magnet applied, except for freehand samples, which follow the pointer.
    pub(crate) fn snap_placement(&self, tool: Option<DrawingToolType>, point: Pos2) -> Pos2 {
        if tool
            .is_some_and(|tool| tool.interaction_mode() == DrawingInteractionMode::ContinuousDraw)
        {
            point
        } else {
            self.snap_point(point, &self.drawings)
        }
    }

    /// Starts a new drawing of the given tool type at the given screen position, or places the
    /// drawing [`Self::start_icon_insertion`] prepared for it. Does nothing for a cursor tool
    /// or a disabled built-in tool. A completed drawing that saving would refuse, such as one
    /// whose anchor maps to a non-finite position, is dropped.
    ///
    /// The coordinate conversion closures (`x_to_bar`, `y_to_price`) convert
    /// screen coordinates to chart coordinates for persistent storage. If the
    /// tool requires only one point, the drawing is immediately completed and
    /// added to the drawing list.
    pub fn start_drawing_with_coords<F, G>(
        &mut self,
        tool_type: DrawingToolType,
        point: Pos2,
        x_to_bar: F,
        y_to_price: G,
    ) where
        F: Fn(f32) -> f32,
        G: Fn(f32) -> f64,
    {
        if tool_type.is_cursor()
            || !self
                .registry
                .creates(self.active_custom_tool.as_deref(), tool_type)
        {
            return;
        }
        let point = self.snap_placement(Some(tool_type), point);
        // A drawing prepared before its first anchor, such as a picked icon, starts here.
        let mut drawing = match self.curr_drawing.take() {
            Some(prepared) if prepared.tool_type == tool_type && prepared.points.is_empty() => {
                prepared
            }
            _ => {
                let id = self.take_id();
                match self.active_custom_tool.clone() {
                    Some(tool) => self.new_custom_drawing(id, &tool),
                    None => self.new_drawing(id, tool_type),
                }
            }
        };
        if let Some(id) = &self.active_custom_tool {
            drawing.custom_tool = Some(id.clone());
        }
        drawing.pane = self.pane;
        drawing.z_order = self.top_z_order();
        self.preview_point = false;
        drawing.add_point_with_chart_coords(point, &x_to_bar, &y_to_price);
        if matches!(
            tool_type,
            DrawingToolType::LongPos | DrawingToolType::ShortPos
        ) {
            let side = if tool_type == DrawingToolType::LongPos {
                -1.0
            } else {
                1.0
            };
            let target = point + egui::vec2(100.0, side * 50.0);
            let target_price = y_to_price(target.y);
            let entry_price = drawing.chart_points[0].price;
            let stop = Pos2::new(target.x, point.y - side * 50.0);
            drawing.points.extend([target, stop]);
            drawing.chart_points.extend([
                ChartPoint::new(x_to_bar(target.x), target_price),
                ChartPoint::new(x_to_bar(target.x), 2.0 * entry_price - target_price),
            ]);
        }

        if let Some(tool) = drawing
            .custom_tool
            .as_deref()
            .and_then(|id| self.registry.get(id))
        {
            drawing.completed = drawing.chart_points.len() == tool.anchors;
        }
        let completed = drawing.completed;
        self.curr_drawing = Some(drawing);
        if completed {
            self.finish_curr_drawing();
        }
    }

    /// Adds a subsequent point to the in-progress drawing.
    ///
    /// If the added point completes the drawing (based on
    /// [`DrawingToolType::required_points`]), the drawing is finalized, pushed
    /// to the drawing list, and a cloud sync action is queued.
    pub fn add_point_with_coords<F, G>(&mut self, point: Pos2, x_to_bar: F, y_to_price: G)
    where
        F: Fn(f32) -> f32,
        G: Fn(f32) -> f64,
    {
        let point = self.constrain_preview(
            self.snap_placement(self.curr_drawing.as_ref().map(|d| d.tool_type), point),
        );
        if let Some(ref mut drawing) = self.curr_drawing {
            // The click takes the place of the pointer preview.
            if std::mem::take(&mut self.preview_point) {
                drawing.points.pop();
                drawing.chart_points.pop();
            }
            drawing.add_point_with_chart_coords(point, &x_to_bar, &y_to_price);
            drawing.align_second_anchor();
            if drawing.completed {
                drawing.store_default_curve_controls(&x_to_bar, &y_to_price);
            }
            if let Some(tool) = drawing
                .custom_tool
                .as_deref()
                .and_then(|id| self.registry.get(id))
            {
                drawing.completed = drawing.chart_points.len() == tool.anchors;
            }
            if drawing.completed {
                self.finish_curr_drawing();
            }
        }
    }

    /// Moves the pointer preview of the in-progress drawing to `point`, adding it after the
    /// placed anchors if there is none yet. The next click or the end of a drag replaces it
    /// with an anchor; finishing a multi-point drawing drops it.
    pub fn update_last_point_with_coords<F, G>(&mut self, point: Pos2, x_to_bar: F, y_to_price: G)
    where
        F: Fn(f32) -> f32,
        G: Fn(f32) -> f64,
    {
        let point = self.constrain_preview(
            self.snap_placement(self.curr_drawing.as_ref().map(|d| d.tool_type), point),
        );
        if let Some(ref mut drawing) = self.curr_drawing
            && !drawing.points.is_empty()
            && !drawing.completed
        {
            if self.preview_point {
                drawing.update_last_point_with_chart_coords(point, x_to_bar, y_to_price);
            } else {
                drawing.add_point_with_chart_coords(point, &x_to_bar, &y_to_price);
                drawing.completed = false;
                self.preview_point = true;
            }
            drawing.align_second_anchor();
        }
    }

    /// Manually completes the in-progress drawing (e.g., on double-click or Enter
    /// for multi-point tools), without its pointer preview. Requires at least 2 points, and
    /// as many as the tool draws with, so that what it adds can be saved. A drawing that saving
    /// would still refuse is dropped, and the tool stays active.
    pub fn complete_curr_drawing(&mut self) {
        if let Some(drawing) = &mut self.curr_drawing
            && std::mem::take(&mut self.preview_point)
        {
            drawing.points.pop();
            drawing.chart_points.pop();
        }
        if let Some(ref mut drawing) = self.curr_drawing
            && drawing.custom_tool.as_deref().map_or_else(
                || drawing.points.len() >= drawing.tool_type.anchors_needed().max(2),
                |id| {
                    self.registry
                        .get(id)
                        .is_some_and(|tool| drawing.points.len() == tool.anchors)
                },
            )
        {
            drawing.completed = true;
            self.finish_curr_drawing();
        }
    }

    /// Closes the built-in polyline being placed when `point` is within reach of its first
    /// anchor's handle and at least three anchors are placed. Returns whether it finished.
    pub(crate) fn close_curr_polyline(&mut self, point: Pos2) -> bool {
        let reach = self.options.handle_config.size * 1.5;
        let preview = usize::from(self.preview_point);
        let Some(drawing) = self.curr_drawing.as_mut().filter(|d| {
            d.tool_type == DrawingToolType::Polyline
                && d.custom_tool.is_none()
                && d.points.len().saturating_sub(preview) >= 3
                && d.points[0].distance(point) <= reach
        }) else {
            return false;
        };
        drawing.closed = true;
        self.complete_curr_drawing();
        true
    }

    /// Moves the completed current drawing to the drawing list and queues it to be saved, or
    /// keeps the measurement until the next click. Drops a drawing when its tool was disabled
    /// meanwhile or saving would refuse it.
    /// In keep-drawing mode the icon tool goes on placing the icon that was picked.
    fn finish_curr_drawing(&mut self) {
        if let Some(mut drawing) = self.curr_drawing.take() {
            // A bars pattern's copy starts over its source: on the left source bar, at the
            // first anchor's price. Moving the pattern then moves only this anchor.
            if drawing.tool_type == DrawingToolType::BarsPattern
                && let (&[first, second], &[first_at, second_at]) =
                    (drawing.chart_points.as_slice(), drawing.points.as_slice())
            {
                let (bar, x) = if second.bar_idx < first.bar_idx {
                    (second.bar_idx, second_at.x)
                } else {
                    (first.bar_idx, first_at.x)
                };
                drawing.chart_points.push(ChartPoint::new(bar, first.price));
                drawing.points.push(Pos2::new(x, first_at.y));
            }
            drawing.update_pane_coords(self.pane_rect);
            if self.validate_created(&drawing).is_err() {
                return;
            }
            // A measurement is a ruler for the moment: kept until the next click, never stored.
            if drawing.tool_type == DrawingToolType::Measure {
                self.measurement = Some(drawing);
                self.active_tool = None;
                return;
            }
            let icon = matches!(
                drawing.tool_type,
                DrawingToolType::FontIcon | DrawingToolType::Sticker
            )
            .then(|| drawing.text.clone())
            .flatten();
            let glyph_size = drawing.font_size;
            self.history.push_add(drawing.clone());
            let id = drawing.id;
            self.drawings.push(drawing);
            self.select(id);
            // A saved tool default can hold an interval filter.
            self.deselect_off_interval();
            self.queue(DrawingSyncAction::SaveDrawing(id));
            self.report(id, DrawingEventKind::Created);
            if !self.stay_in_drawing_mode {
                self.active_tool = None;
                self.active_custom_tool = None;
            } else if let Some(icon) = icon {
                self.start_icon_insertion(icon);
                if let Some(prepared) = &mut self.curr_drawing {
                    prepared.font_size = glyph_size;
                }
            }
        }
    }

    /// Cancels the in-progress drawing without adding it to the drawing list,
    /// and clears a finished measurement.
    pub fn cancel_curr_drawing(&mut self) {
        self.selection.cancel_area();
        self.curr_drawing = None;
        self.preview_point = false;
        self.measurement = None;
    }

    // === Compatibility methods for old DrawingManager API ===

    /// Complete a drag-to-draw drawing (see [`Self::complete_curr_drawing`])
    pub fn complete_drag_drawing(&mut self) {
        // The pointer preview is where the drag ended: the drawing's last anchor.
        self.preview_point = false;
        // A position's stop starts mirrored around the entry, as an anchor of
        // its own so it can be moved without moving the target.
        if let Some(drawing) = &mut self.curr_drawing
            && matches!(
                drawing.tool_type,
                DrawingToolType::LongPos | DrawingToolType::ShortPos
            )
            && let (&[entry, target], &[entry_at, target_at]) =
                (drawing.chart_points.as_slice(), drawing.points.as_slice())
        {
            let stop = 2.0 * entry.price - target.price;
            drawing
                .chart_points
                .push(ChartPoint::new(target.bar_idx, stop));
            drawing
                .points
                .push(Pos2::new(target_at.x, 2.0 * entry_at.y - target_at.y));
        }
        self.complete_curr_drawing();
    }

    /// Alias for [`Self::update_drag_handle`], with the same pointer mapping and price translation.
    pub fn update_drag_handle_with_coords<F, G, H>(
        &mut self,
        new_pos: Pos2,
        x_to_bar: F,
        y_to_price: G,
        translate_price: H,
    ) where
        F: Fn(f32) -> f32,
        G: Fn(f32) -> f64,
        H: Fn(f64, f32, f32) -> f64,
    {
        self.update_drag_handle(new_pos, x_to_bar, y_to_price, translate_price);
    }

    /// Hit test a handle by drawing ID
    /// Returns the handle position if hit, None otherwise
    pub fn hit_test_handle_by_id(&self, point: Pos2, drawing_id: usize) -> Option<HandlePos> {
        if let Some(drawing) = self.drawings.iter().find(|d| d.id == drawing_id) {
            self.hit_test_handle(drawing, point)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two clicks copy the bars between them in place, right to left as well, and dragging the
    /// pattern moves its copy while the source anchors stay on the bars it copies.
    #[test]
    fn a_bars_pattern_is_copied_on_two_clicks_and_moved_by_its_copy() {
        let mut manager = DrawingManager::new();
        let x_to_bar = |x: f32| x / 10.0;
        let y_to_price = |y: f32| 1000.0 - f64::from(y);
        manager.start_drawing_with_coords(
            DrawingToolType::BarsPattern,
            Pos2::new(300.0, 200.0),
            x_to_bar,
            y_to_price,
        );
        manager.add_point_with_coords(Pos2::new(100.0, 400.0), x_to_bar, y_to_price);
        assert_eq!(manager.drawings.len(), 1);
        let drawing = &manager.drawings[0];
        assert_eq!(
            drawing.chart_points,
            [
                ChartPoint::new(30.0, 800.0),
                ChartPoint::new(10.0, 600.0),
                ChartPoint::new(10.0, 800.0)
            ]
        );
        assert_eq!(drawing.points[2], Pos2::new(100.0, 200.0));
        let id = drawing.id;
        manager.start_drag_body(id, Pos2::new(150.0, 250.0));
        manager.update_drag_handle(
            Pos2::new(250.0, 150.0),
            x_to_bar,
            y_to_price,
            |price, from, to| price - f64::from(to - from),
        );
        manager.end_drag_handle();
        assert_eq!(
            manager.drawings[0].chart_points,
            [
                ChartPoint::new(30.0, 800.0),
                ChartPoint::new(10.0, 600.0),
                ChartPoint::new(20.0, 900.0)
            ]
        );
    }

    #[test]
    fn copied_groups_keep_their_layers_locally_and_when_synced() {
        fn top_tool(manager: &DrawingManager) -> DrawingToolType {
            let id = manager.hit_test(Pos2::new(75.0, 100.0)).unwrap();
            manager
                .drawings
                .iter()
                .find(|d| d.id == id)
                .unwrap()
                .tool_type
        }
        for (background_layer, line_layer, expected) in [
            (2, 5, DrawingToolType::TrendLine),
            (5, 5, DrawingToolType::TrendLine),
            (5, 2, DrawingToolType::Rect),
        ] {
            let mut manager = DrawingManager::new();
            for (id, tool, layer, points) in [
                (
                    7,
                    DrawingToolType::Rect,
                    background_layer,
                    [Pos2::new(50.0, 50.0), Pos2::new(150.0, 150.0)],
                ),
                (
                    8,
                    DrawingToolType::TrendLine,
                    line_layer,
                    [Pos2::new(50.0, 100.0), Pos2::new(150.0, 100.0)],
                ),
            ] {
                let mut drawing = Drawing::new(id, tool);
                drawing.z_order = layer;
                drawing.completed = true;
                drawing.fill_color = Some([30, 60, 95, 255]);
                drawing.points = points.to_vec();
                drawing.chart_points = points
                    .iter()
                    .map(|p| ChartPoint::new(p.x / 10.0, 200.0 - f64::from(p.y)))
                    .collect();
                manager.drawings.push(drawing);
            }
            manager.select_drawings([7, 8]);
            manager.start_drag_body(7, Pos2::new(75.0, 75.0));
            manager.copy_dragged_drawings();
            manager.end_drag_handle();
            manager.deselect();
            assert_eq!(manager.drawings.len(), 4);
            assert_eq!(top_tool(&manager), expected);
            let mut peer = DrawingManager::new();
            for action in manager.pending_sync.lock().unwrap().iter() {
                if let DrawingSyncAction::SaveDrawing(id) = action {
                    let mut copy = manager
                        .drawings
                        .iter()
                        .find(|d| d.id == *id)
                        .unwrap()
                        .clone();
                    copy.stored_id = Some(id.to_string());
                    peer.add_synced_drawing(copy).unwrap();
                }
            }
            peer.update_all_screen_coords(|bar| bar * 10.0, |price| (200.0 - price) as f32, 10.0);
            assert_eq!(peer.drawings.len(), 2);
            assert_eq!(top_tool(&peer), expected);
            assert!(manager.undo());
            assert_eq!(manager.drawings.len(), 2);
            assert!(!manager.undo());
            assert!(manager.redo());
            assert_eq!(manager.drawings.len(), 4);
            manager.update_all_screen_coords(
                |bar| bar * 10.0,
                |price| (200.0 - price) as f32,
                10.0,
            );
            assert_eq!(top_tool(&manager), expected);
        }
    }

    #[test]
    fn copy_drag_ignores_non_pointer_edits() {
        let mut manager = DrawingManager::new();
        manager
            .drawings
            .push(Drawing::new(7, DrawingToolType::TrendLine));
        manager
            .drag_edit_drawing(7, |drawing| drawing.text = Some("Draft".into()))
            .unwrap();
        manager.copy_dragged_drawings();
        assert_eq!(manager.drawings.len(), 1);
        manager.end_drag_handle();
        assert!(manager.undo());
        assert_eq!(manager.drawings[0].text, None);
        assert!(!manager.undo());
    }

    /// A stroke added while an eraser drag runs, as a host or a storage read can, is cut like
    /// the others, and undo of the drag puts it back whole.
    #[test]
    fn a_partial_erase_restores_a_stroke_added_during_the_drag() {
        let mut manager = DrawingManager::new();
        manager.erase_strokes_to(Pos2::ZERO, Pos2::ZERO, None);
        let mut stroke = Drawing::new(0, DrawingToolType::Brush);
        stroke.chart_points = vec![ChartPoint::new(0.0, 100.0), ChartPoint::new(10.0, 100.0)];
        let id = manager.add_drawing(stroke.clone()).unwrap();
        // Where the next paint puts its samples.
        manager.drawings[0].points = vec![Pos2::new(0.0, 100.0), Pos2::new(100.0, 100.0)];
        manager.erase_strokes_to(Pos2::ZERO, Pos2::new(50.0, 200.0), None);
        assert_eq!(manager.drawings.len(), 2);
        manager.end_drag_handle();
        assert!(manager.undo());
        assert_eq!(manager.drawings.len(), 1);
        assert_eq!(manager.drawings[0].id, id);
        assert_eq!(manager.drawings[0].chart_points, stroke.chart_points);
    }

    /// Dragging the label of a tool that annotates a point leaves that point on its bar and price,
    /// in one undo step. Other drawings, a selection and a copy move whole.
    #[test]
    fn annotation_boxes_move_without_their_anchor() {
        let x_to_bar = |x: f32| x / 10.0;
        let y_to_price = |y: f32| 1000.0 - f64::from(y);
        let translate = |price: f64, from: f32, to: f32| price - f64::from(to - from);
        let start_points = [Pos2::new(100.0, 200.0), Pos2::new(200.0, 100.0)];
        let start_chart = [ChartPoint::new(10.0, 800.0), ChartPoint::new(20.0, 900.0)];
        let label = (
            vec![Pos2::new(100.0, 200.0), Pos2::new(250.0, 140.0)],
            vec![ChartPoint::new(10.0, 800.0), ChartPoint::new(25.0, 860.0)],
        );
        let whole = (
            vec![Pos2::new(150.0, 240.0), Pos2::new(250.0, 140.0)],
            vec![ChartPoint::new(15.0, 760.0), ChartPoint::new(25.0, 860.0)],
        );
        // A note saved before its label had an anchor has only the one it annotates.
        for (tool, anchors, group, copy, expected) in [
            (DrawingToolType::Callout, 2, false, false, &label),
            (DrawingToolType::Note, 2, false, false, &label),
            (DrawingToolType::PriceNote, 2, false, false, &label),
            (DrawingToolType::Note, 1, false, false, &whole),
            (DrawingToolType::TrendLine, 2, false, false, &whole),
            (DrawingToolType::Callout, 2, true, false, &whole),
            (DrawingToolType::Callout, 2, false, true, &whole),
        ] {
            let mut manager = DrawingManager::new();
            for id in [7, 8] {
                let mut drawing = Drawing::new(id, tool);
                drawing.points = start_points[..anchors].to_vec();
                drawing.chart_points = start_chart[..anchors].to_vec();
                manager.drawings.push(drawing);
            }
            if group {
                manager.select_drawings([7, 8]);
            }
            manager.start_drag_body(7, Pos2::new(205.0, 105.0));
            if copy {
                manager.copy_dragged_drawings();
            }
            manager.update_drag_handle(Pos2::new(255.0, 145.0), x_to_bar, y_to_price, translate);
            manager.end_drag_handle();
            let moved = manager
                .drawings
                .last()
                .filter(|_| copy)
                .unwrap_or(&manager.drawings[0]);
            assert_eq!(
                moved.points,
                expected.0[..anchors],
                "{tool:?} {group} {copy}"
            );
            assert_eq!(
                moved.chart_points,
                expected.1[..anchors],
                "{tool:?} {group} {copy}"
            );
            if !copy {
                assert!(manager.undo());
                assert_eq!(
                    manager.drawings[0].chart_points,
                    start_chart[..anchors],
                    "{tool:?}"
                );
            }
        }
    }

    /// The second anchor of Time cycles sets only the period, and a Signpost's only the label's
    /// height, in the preview and when placed.
    #[test]
    fn second_anchors_follow_the_first_during_placement() {
        let same_price: fn(Pos2) -> Pos2 = |p| Pos2::new(p.x, 200.0);
        let same_bar: fn(Pos2) -> Pos2 = |p| Pos2::new(100.0, p.y);
        let chart = |p: Pos2| ChartPoint::new(p.x / 10.0, 1000.0 - f64::from(p.y));
        for (tool, aligned) in [
            (DrawingToolType::TimeCycles, same_price),
            (DrawingToolType::Signpost, same_bar),
        ] {
            for (preview, drag) in [(false, false), (true, false), (true, true)] {
                let mut manager = DrawingManager::new();
                let x_to_bar = |x: f32| x / 10.0;
                let y_to_price = |y: f32| 1000.0 - f64::from(y);
                let start = Pos2::new(100.0, 200.0);
                manager.start_drawing_with_coords(tool, start, x_to_bar, y_to_price);
                if preview {
                    for point in [Pos2::new(150.0, 100.0), Pos2::new(300.0, 250.0)] {
                        manager.update_last_point_with_coords(point, x_to_bar, y_to_price);
                        let drawing = manager.curr_drawing.as_ref().unwrap();
                        assert_eq!(drawing.points[1], aligned(point), "{tool:?}");
                        assert_eq!(drawing.chart_points[1], chart(aligned(point)), "{tool:?}");
                    }
                }
                let end = Pos2::new(300.0, 250.0);
                if drag {
                    manager.complete_drag_drawing();
                } else {
                    manager.add_point_with_coords(end, x_to_bar, y_to_price);
                }
                assert_eq!(manager.drawings.len(), 1);
                assert!(manager.is_selected(manager.drawings[0].id));
                assert_eq!(
                    manager.drawings[0].points,
                    vec![start, aligned(end)],
                    "{tool:?}"
                );
                assert_eq!(
                    manager.drawings[0].chart_points,
                    vec![chart(start), chart(aligned(end))],
                    "{tool:?}"
                );
            }
        }
    }

    /// A rectangle and a trend line start in their own colours, the rectangle filled with a tint
    /// of its border; a host colour recolours both and the tint; a default saved for a tool wins.
    #[test]
    fn new_drawings_take_their_tool_style_then_the_saved_default() {
        let place = |manager: &mut DrawingManager, tool| {
            manager.start_drawing_with_coords(tool, Pos2::new(10.0, 10.0), |x| x, f64::from);
            manager
                .curr_drawing
                .take()
                .or_else(|| manager.drawings.pop())
                .unwrap()
        };
        let mut manager = DrawingManager::new();
        let line = place(&mut manager, DrawingToolType::TrendLine);
        let rect = place(&mut manager, DrawingToolType::Rect);
        assert_ne!(line.color, rect.color);
        assert_eq!(line.fill_color, None);
        assert_eq!(rect.fill_color.unwrap()[..3], rect.color[..3]);

        for (tool, color, width, fill) in [
            (
                DrawingToolType::Polyline,
                [0, 188, 212, 255],
                2.0,
                Some([0, 188, 212, 51]),
            ),
            (
                DrawingToolType::Arc,
                [233, 30, 99, 255],
                2.0,
                Some([233, 30, 99, 51]),
            ),
            (
                DrawingToolType::PriceRange,
                [41, 98, 255, 255],
                2.0,
                Some([41, 98, 255, 38]),
            ),
            (
                DrawingToolType::Measure,
                [41, 98, 255, 255],
                2.0,
                Some([41, 98, 255, 38]),
            ),
            (
                DrawingToolType::AnchoredVWAP,
                [30, 136, 229, 255],
                1.0,
                None,
            ),
            (
                DrawingToolType::FixedRangeVolumeProfile,
                [83, 196, 216, 255],
                2.0,
                None,
            ),
            (
                DrawingToolType::AnchoredVolumeProfile,
                [83, 196, 216, 255],
                2.0,
                None,
            ),
            (DrawingToolType::Pitchfan, [242, 54, 69, 255], 2.0, None),
        ] {
            let drawing = place(&mut manager, tool);
            assert_eq!(
                (drawing.color, drawing.stroke_width, drawing.fill_color),
                (color, width, fill),
                "{tool:?}"
            );
            if tool == DrawingToolType::AnchoredVWAP {
                assert_eq!(drawing.line_style, crate::model::LineStyle::Solid);
            }
            if tool == DrawingToolType::Pitchfan {
                let config = drawing.pitchfork.as_ref().unwrap();
                let visible: Vec<_> = config
                    .levels
                    .iter()
                    .filter(|level| level.visible)
                    .map(|level| (level.value, level.color))
                    .collect();
                assert_eq!(
                    visible,
                    [
                        (0.0, [242, 54, 69, 255]),
                        (0.5, [0, 188, 212, 255]),
                        (1.0, [41, 98, 255, 255])
                    ]
                );
            }
        }

        manager.options.default_color = Some([1, 2, 3, 255]);
        let rect = place(&mut manager, DrawingToolType::Rect);
        assert_eq!(
            (rect.color, rect.fill_color),
            ([1, 2, 3, 255], Some([1, 2, 3, 51]))
        );

        let mut saved = Drawing::new(0, DrawingToolType::Rect);
        (saved.color, saved.fill_color) = ([9, 9, 9, 255], None);
        let saved = crate::drawings::DrawingTemplate::from_drawing(&saved);
        manager.tool_defaults.insert(DrawingToolType::Rect, saved);
        let rect = place(&mut manager, DrawingToolType::Rect);
        assert_eq!((rect.color, rect.fill_color), ([9, 9, 9, 255], None));

        for color in [[41, 98, 255, 255], [9, 9, 9, 255]] {
            let saved = Drawing::with_color(0, DrawingToolType::AnchoredVWAP, color);
            let template = crate::drawings::DrawingTemplate::from_drawing(&saved);
            let template: crate::drawings::DrawingTemplate =
                serde_json::from_value(serde_json::to_value(template).unwrap()).unwrap();
            assert_eq!(template.settings.color, color);
            if color == [41, 98, 255, 255] {
                assert!(template.settings.has_default_color());
            }
            manager
                .tool_defaults
                .insert(DrawingToolType::AnchoredVWAP, template);
            let drawing = place(&mut manager, DrawingToolType::AnchoredVWAP);
            assert_eq!(drawing.color, color);
        }

        for tool in [DrawingToolType::GannSquare, DrawingToolType::GannFixed] {
            let mut drawing = place(&mut manager, tool);
            let config = drawing
                .gann
                .as_ref()
                .expect("new square stores its defaults");
            assert_eq!(config.arc_ratios.len(), 11, "{tool:?}");
            assert_eq!(config.arc_ratios[2].value, 1.5);
            assert_eq!(config.fan_ratios[0].color, [179, 157, 219, 255]);

            // A template and a per-tool default saved without settings keep the former look.
            for gann in [serde_json::Value::Null, serde_json::json!({})] {
                let template = crate::drawings::DrawingTemplate::from_drawing(&drawing);
                let mut saved = serde_json::to_value(template).unwrap();
                saved["settings"]["gann"] = gann;
                let template: crate::drawings::DrawingTemplate =
                    serde_json::from_value(saved).unwrap();
                template.apply_to(&mut drawing).unwrap();
                assert_eq!(
                    drawing.gann_config().arc_ratios.len(),
                    10,
                    "{tool:?}: template"
                );
                manager.tool_defaults.insert(tool, template);
                let placed = place(&mut manager, tool);
                assert_eq!(
                    placed.gann_config().arc_ratios.len(),
                    10,
                    "{tool:?}: saved default"
                );
                assert_eq!(
                    placed.gann_config().fan_ratios[0].color,
                    [128, 128, 128, 255]
                );
            }
        }

        // Closure belongs to the outline, so a saved default cannot close a new polyline.
        let mut closed = Drawing::new(0, DrawingToolType::Polyline);
        closed.closed = true;
        manager.tool_defaults.insert(
            DrawingToolType::Polyline,
            crate::drawings::DrawingTemplate::from_drawing(&closed),
        );
        assert!(!place(&mut manager, DrawingToolType::Polyline).closed);
        let open = Drawing::new(0, DrawingToolType::Polyline);
        crate::drawings::DrawingTemplate::from_drawing(&open)
            .apply_to(&mut closed)
            .unwrap();
        assert!(closed.closed);
    }
}
