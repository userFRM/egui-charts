//! Host control of the time scale: fitting, scrolling, logical ranges and coordinate conversions.

use super::{Chart, MismatchDirection};
use crate::model::LogicalRange;
use chrono::{DateTime, Utc};
use egui::{Ui, Vec2};

/// A scroll moving the right offset linearly to `to` over `duration` seconds.
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollAnimation {
    /// The target right offset, or `None` for the live edge at the spacing of each frame.
    to: Option<f32>,
    duration: f64,
    /// Start time and offset, taken on the first frame, and the offset the last frame set.
    progress: Option<(f64, f64, f64)>,
}

/// A visible range set before the first layout, fitted again once the plot has its width.
#[derive(Debug, Clone, Copy)]
pub(super) enum PendingRange {
    Logical(LogicalRange),
    Time(super::VisibleTimeRange),
    /// A range from a start to the newest bar, followed by a margin.
    Newest(DateTime<Utc>, super::VisibleRangeMargin),
    /// A range from another chart, with the interval and slots of its source.
    Synced(
        super::VisibleTimeRange,
        Option<(crate::model::Timeframe, f64)>,
    ),
    /// Every loaded series, as [`Chart::fit_content`] fits them.
    Content,
}

impl Chart {
    /// Fits all loaded bar series across every pane, including hidden series and whitespace.
    ///
    /// The configured right offset, in bars or pixels, follows the latest participating point.
    /// Spacing and fixed-edge limits still apply. Without a main horizontal domain, the union
    /// of added-series timestamps supplies whitespace slots for the shared mapping;
    /// values remain in their added series. With no loaded points the view is unchanged.
    /// Before the first frame the content is fitted again once the plot has its size, as a
    /// range set with [`Chart::set_visible_logical_range`] is.
    pub fn fit_content(&mut self) {
        self.cancel_view_motion();
        if self.fit_loaded_content() {
            self.defer_visible_range(PendingRange::Content);
        }
    }

    /// Fits every loaded series across the time scale's width, or returns `false` without
    /// changing the view when nothing is loaded.
    fn fit_loaded_content(&mut self) -> bool {
        self.refresh_time_scale_content();
        self.state.time_scale_mut().fit_content();
        !self.state.shown().is_empty()
    }

    /// Keep fitting and edge limits on the same mapping used to paint added series.
    pub(super) fn refresh_time_scale_content(&mut self) {
        let tail = self
            .state
            .shows_fallback()
            .then(|| self.state.shown().last().map(|bar| bar.time))
            .flatten()
            .map(|tail| {
                (
                    tail,
                    self.right_edge(),
                    self.state.time_scale().is_near_live_edge(),
                )
            });
        self.state.set_fallback_series(
            self.price_series
                .iter()
                .map(|item| (item.bars.as_slice(), item.revision)),
        );
        let shown = self.state.shown();
        let scale = self.state.time_scale();
        let range = shown.first().map(|_| {
            self.price_series
                .iter()
                .flat_map(|item| item.bars.first().into_iter().chain(item.bars.last()))
                .filter_map(|bar| crate::model::index_at(shown, bar.time))
                .map(|index| scale.position(index))
                .fold(
                    (scale.position(0.0), scale.base_idx() as f64),
                    |(left, right), index| (left.min(index), right.max(index)),
                )
        });
        self.state.time_scale_mut().set_content_range(range);
        if let Some((tail, right_edge, near_live)) = tail {
            self.added_slots_arrived(tail, right_edge, near_live);
        }
    }

    /// Restores the configured bar spacing and right offset, leaving the price scale unchanged.
    pub fn reset_time_scale(&mut self) {
        self.cancel_view_motion();
        let scale = self.state.time_scale_mut();
        scale.set_bar_spacing(self.chart_options.time_scale.bar_spacing);
        scale.scroll_to_realtime();
    }

    /// Restores the configured bar spacing and right margin, scrolls to the latest bar and
    /// returns every price scale in every pane to auto-scaling. Scale modes and inversion stay.
    /// Pending scrolls, animations and requested visible-bar counts are cancelled.
    pub fn reset_chart_view(&mut self) {
        self.apply_visible_bars_once = false;
        self.desired_visible_bars = None;
        self.tracking_mode_active = false;
        self.reset_time_scale();
        self.state.price_scale_mut().reset();
        for scale in self.series_scales.values_mut() {
            scale.reset();
        }
        for pane in &mut self.pane_layout.panes {
            pane.scale.reset();
            for (_, scale) in &mut pane.scales {
                scale.reset();
            }
        }
    }

    /// Scrolls to the latest bar with the configured right offset, keeping the zoom.
    ///
    /// Unlike [`Chart::enable_tracking_mode`], the view does not keep returning to the latest
    /// bar afterwards. `animated` scrolls over 400 ms instead of jumping.
    pub fn scroll_to_real_time(&mut self, animated: bool) {
        self.cancel_view_motion();
        self.scroll_to(None, 0.4, animated);
    }

    /// Scrolls the latest bar `position` bars from the right edge, keeping the zoom.
    ///
    /// Positive positions leave empty space on the right and negative ones scroll into
    /// history; the edge limits of the time scale options still apply. `animated` scrolls
    /// over one second instead of jumping. Ignores non-finite positions.
    pub fn scroll_to_position(&mut self, position: f32, animated: bool) {
        if position.is_finite() {
            self.cancel_view_motion();
            self.tracking_mode_active = false;
            self.scroll_to(Some(position), 1.0, animated);
        }
    }

    /// The visible range of logical indices, `None` without data.
    ///
    /// Index `0` is the oldest bar, or the oldest element on price-based chart types. Both
    /// bounds are fractional and may lie outside the data, in whitespace before the first bar
    /// or after the last. `right` is the index at the right edge less half a bar, so a range
    /// spans `right - left + 1` bar widths of plot on an ordinal axis. Numeric axes apply
    /// those margins in their spacing units before converting the bounds to fractional rows.
    pub fn visible_logical_range(&self) -> Option<LogicalRange> {
        (!self.state.shown().is_empty()).then(|| self.state.time_scale().visible_logical_range())
    }

    /// Shows the logical range across the plot width, setting both the bar spacing and the
    /// scroll position, so [`Chart::visible_logical_range`] returns it.
    ///
    /// The width is the plot's at the last frame. Before the first frame the range is fitted
    /// again once the plot has its size, unless the view is changed or a visible-bar count is
    /// requested before then, so a range set right after building the chart is the first one
    /// shown. Bars merged in between keep it on the same bars, at their new indices when older
    /// bars arrive or a bar limit evicts some.
    ///
    /// Returns `false` without changing the view for empty data, non-finite bounds or a
    /// `right` below `left`. The bar spacing and edge limits still apply.
    pub fn set_visible_logical_range(&mut self, range: LogicalRange) -> bool {
        if !self.fit_visible_logical_range(range) {
            return false;
        }
        self.cancel_view_motion();
        self.tracking_mode_active = false;
        self.defer_visible_range(PendingRange::Logical(range));
        true
    }

    /// Fits `range` across the time scale's width, or returns `false` without changing the view
    /// for empty data, non-finite bounds or a `right` below `left`.
    fn fit_visible_logical_range(&mut self, range: LogicalRange) -> bool {
        let ts = self.state.time_scale();
        let left = ts.position(f64::from(range.left));
        let right = ts.position(f64::from(range.right));
        let bars = (right - left + 1.0) as f32;
        if self.state.shown().is_empty() || !bars.is_finite() || range.right < range.left {
            return false;
        }
        let scale = self.state.time_scale_mut();
        scale.set_bar_spacing((scale.width() - 1.0) / bars);
        scale.set_right_offset(right - scale.base_idx() as f64);
        true
    }

    /// Keeps a range fitted before the first layout, across the placeholder width of the time
    /// scale, so the frames that size the plot fit it again. It replaces a visible-bar count
    /// requested before it.
    pub(super) fn defer_visible_range(&mut self, range: PendingRange) {
        if self.prev_width.is_none() {
            self.apply_visible_bars_once = false;
            self.pending_visible_range = Some((range, self.time_scale_view()));
        }
    }

    /// The bar spacing, the right offset and whether tracking mode keeps the view at the live
    /// edge, to tell whether anything changed the view.
    pub(super) fn time_scale_view(&self) -> (f32, f64, bool) {
        let scale = self.state.time_scale();
        (
            scale.bar_spacing(),
            scale.right_offset_precise(),
            self.tracking_mode_active,
        )
    }

    /// The range deferred before the first layout, unless a later call or frame changed the
    /// view its last fit or the last merge of bars left, or requested a visible-bar count.
    /// Read before the width changes.
    pub(super) fn take_pending_range(&mut self) -> Option<PendingRange> {
        let (range, view) = self.pending_visible_range.take()?;
        (!self.apply_visible_bars_once && view == self.time_scale_view()).then_some(range)
    }

    /// Fits a deferred range at the current width and keeps it for the next pass while it fits.
    pub(super) fn refit_pending_range(&mut self, range: PendingRange) {
        let fitted = match range {
            PendingRange::Logical(range) => self.fit_visible_logical_range(range),
            PendingRange::Time(range) => self.fit_time_range(range, f64::INFINITY),
            PendingRange::Newest(from, margin) => self.fit_newest_range(from, margin),
            PendingRange::Synced(range, source) => self.apply_synced_time_range_from(range, source),
            PendingRange::Content => self.fit_loaded_content(),
        };
        if fitted {
            self.pending_visible_range = Some((range, self.time_scale_view()));
        }
    }

    /// The interval for calendar arithmetic; numeric and custom keys keep their own slots.
    pub(super) fn calendar_timeframe(&self) -> Option<crate::model::Timeframe> {
        if self.state.time_scale().numeric_positions().is_some() {
            None
        } else {
            self.timeframe()
        }
    }

    /// Calendar zone of the time conversions; `None` selects the system's local zone.
    pub(super) fn calendar_timezone(&self) -> Option<crate::model::TimezoneId> {
        // Only an interval steps by calendar months; without one the zone is unread, and dating
        // the bars would sample their spacing on every conversion.
        Self::calendar_zone(if self.calendar_timeframe().is_some() {
            self.label_timezone(|| self.time_label_seconds())
        } else {
            self.display_timezone()
        })
    }

    /// The calendar of `timezone`; `None` selects the system's local zone.
    pub(super) fn calendar_zone(
        timezone: crate::scales::TimezoneMode,
    ) -> Option<crate::model::TimezoneId> {
        match timezone {
            crate::scales::TimezoneMode::Local => None,
            _ => Some(timezone.to_tz().unwrap_or_default()),
        }
    }

    /// The UTC time at a logical index, `None` without data or for a non-finite index.
    ///
    /// Between bars the time is interpolated, and in whitespace it is extrapolated, as in
    /// [`Chart::visible_time_range`], by the known timeframe duration or the most common positive
    /// spacing among the outermost 16 bars (shorter spacing breaks ties, one second if none).
    /// A step that divides an hour keeps the slots on the grid of the regular bars nearest the
    /// edge, so a partial edge bar does not shift them. Known month and year timeframes step by
    /// calendar months in the display time zone when the edge bars fall at its midnight, and in
    /// UTC otherwise. Numeric and custom axes use key spacing regardless of the timeframe.
    pub fn index_to_time(&self, index: f64) -> Option<DateTime<Utc>> {
        crate::model::time_at_with_timeframe(
            self.state.shown(),
            index,
            self.calendar_timeframe(),
            self.calendar_timezone().as_ref(),
        )
    }

    /// The fractional logical index of a UTC time, `None` without data.
    ///
    /// The inverse of [`Chart::index_to_time`]: a time between two bars lies between their
    /// indices, and a time outside the data is extrapolated into whitespace.
    pub fn time_to_index(&self, time: DateTime<Utc>) -> Option<f64> {
        crate::model::index_at_with_timeframe(
            self.state.shown(),
            time,
            self.calendar_timeframe(),
            self.calendar_timezone().as_ref(),
        )
    }

    /// The stored UTC time at a whole logical index of the horizontal scale, including
    /// whitespace points, or `None` outside the loaded scale. On price-based charts the index
    /// addresses a displayed element. Unlike [`index_to_time`](Self::index_to_time), this never
    /// interpolates or extrapolates.
    pub fn time_at_index(&self, index: usize) -> Option<DateTime<Utc>> {
        self.state.shown().get(index).map(|bar| bar.time)
    }

    /// The whole logical index of a stored horizontal-scale point at `time`, or of its nearest
    /// neighbour in `direction`. An exact match returns its first index when displayed elements
    /// share a timestamp. Includes whitespace points and returns `None` for an empty scale or
    /// when no point lies in the requested direction.
    ///
    /// Unlike [`time_to_index`](Self::time_to_index), this never interpolates or extrapolates;
    /// unlike [`bar_index_at`](Self::bar_index_at), it addresses the shared scale, not a series'
    /// stored rows.
    pub fn time_index_at(
        &self,
        time: DateTime<Utc>,
        direction: MismatchDirection,
    ) -> Option<usize> {
        super::series::index_at_time(self.state.shown(), time, direction)
    }

    /// Gives the horizontal axis a meaning other than time, such as option strikes or bond
    /// maturities. The [`time`](crate::model::Bar::time) of each bar, marker and drawing then
    /// holds a key of `scale`, which labels the axis and the crosshair; everything placed by
    /// time is placed by key. `None` restores the time scale.
    ///
    /// Session breaks and extended-hours shading are periods of time, drawn on the time scale
    /// only. Numeric scales space actual samples proportionally, retaining row indices for
    /// data access; spacing and scroll offsets use the initial mean numeric gap as one unit.
    /// [`CustomHorizontalScale`](crate::scales::CustomHorizontalScale) accepts categorical and
    /// structured keys directly, using their ordered ranks for positions. New data retains
    /// that unit, the pixel distance per key and a scrolled-back view's keys.
    pub fn set_horizontal_scale(
        &mut self,
        scale: Option<std::sync::Arc<dyn crate::scales::HorizontalScale>>,
    ) {
        let numeric = scale.as_ref().is_some_and(|scale| scale.is_numeric());
        let positions = numeric.then(|| crate::model::numeric_positions(self.state.shown(), None));
        self.state.time_scale_mut().set_numeric_positions(positions);
        self.horizontal_scale = scale;
        // The data table writes its time column through the scale.
        self.readout_revision = crate::model::next_revision();
    }

    /// Finds a bar by its host key in the shared custom horizontal domain. Returns `None` for
    /// an unknown key, absent bar or removed series. Use the same `scale` installed on this chart.
    pub fn bar_at_key<K: Ord>(
        &self,
        series: super::SeriesId,
        scale: &crate::scales::CustomHorizontalScale<K>,
        key: &K,
    ) -> Option<&crate::model::Bar> {
        let index = self.bar_index_at(series, scale.time(key)?, super::MismatchDirection::Exact)?;
        self.bars(series).get(index)
    }

    /// The screen x of a host key in the shared custom horizontal domain, using the last frame.
    /// Missing categories interpolate between loaded neighbours; known keys outside the data
    /// extrapolate. Returns `None` for an unknown key, empty chart or before the first frame.
    /// Use the same `scale` installed on this chart for bars and annotations.
    pub fn key_to_x<K: Ord>(
        &self,
        scale: &crate::scales::CustomHorizontalScale<K>,
        key: &K,
    ) -> Option<f32> {
        self.index_to_x(self.time_to_index(scale.time(key)?)?)
    }

    /// The screen x of a logical index in the last frame, at the centre of its bar.
    ///
    /// `None` before the chart is shown or for a non-finite index.
    pub fn index_to_x(&self, index: f64) -> Option<f32> {
        let plot = self.last_rendered_price_rect;
        (index.is_finite() && plot.width() > 0.0).then(|| {
            self.state
                .time_scale()
                .idx_to_coord_precise(index, plot.left(), plot.width())
        })
    }

    /// The fractional logical index at a screen x in the last frame, the inverse of
    /// [`Chart::index_to_x`]. Round it for the nearest bar.
    ///
    /// `None` before the chart is shown or for a non-finite x.
    pub fn x_to_index(&self, x: f32) -> Option<f64> {
        let plot = self.last_rendered_price_rect;
        (x.is_finite() && plot.width() > 0.0).then(|| {
            self.state
                .time_scale()
                .coord_to_idx_precise(x, plot.left(), plot.width())
        })
    }

    /// The screen x of the first horizontal-scale point stored at `time` in the last frame.
    /// Includes whitespace points. `None` for an absent timestamp or before the chart is shown;
    /// loaded points outside the visible range still have coordinates.
    pub fn time_to_x(&self, time: DateTime<Utc>) -> Option<f32> {
        self.index_to_x(self.time_index_at(time, MismatchDirection::Exact)? as f64)
    }

    /// The stored UTC time of the horizontal-scale point nearest to a screen x in the last
    /// frame, including whitespace points. Halfway between points selects the one on the right.
    /// `None` before the chart is shown, for a non-finite x or when the rounded logical index
    /// lies outside the loaded scale. Use [`x_to_index`](Self::x_to_index) and
    /// [`index_to_time`](Self::index_to_time) for continuous interpolation and extrapolation.
    pub fn x_to_time(&self, x: f32) -> Option<DateTime<Utc>> {
        let index = (self.x_to_index(x)? + 0.5).floor();
        if !(0.0..self.state.shown().len() as f64).contains(&index) {
            return None;
        }
        self.time_at_index(index as usize)
    }

    /// The size of the time axis below the plots in the last frame, in points.
    ///
    /// The width is the plot width; the height is zero while time labels are hidden.
    pub fn time_scale_size(&self) -> Vec2 {
        Vec2::new(
            self.last_rendered_price_rect.width().max(0.0),
            self.time_axis_rect.height().max(0.0),
        )
    }

    /// The time axis height: the label row, or the configured minimum when larger, and zero
    /// while time labels are hidden.
    pub(super) fn time_axis_height(&self) -> f32 {
        if self.config.show_time_labels {
            crate::styles::sizing::chart::BOTTOM_PADDING_WITH_TIME
                .max(self.chart_options.time_scale.minimum_height)
        } else {
            0.0
        }
    }

    /// The x, relative to the plot, that a zoom keeps in place: `x`, or the last pixel, which
    /// keeps the right offset, while the right bar stays on scroll.
    pub(super) fn zoom_anchor(&self, x: f32, width: f32) -> f32 {
        if self.chart_options.time_scale.right_bar_stays_on_scroll {
            width - 1.0
        } else {
            x
        }
    }

    /// Moves the right offset this frame of a scroll animation; any other change of the
    /// offset since the previous frame, by the user or the host, ends it. Data changes carry it
    /// along (see [`carry_scroll_animation`](Self::carry_scroll_animation)).
    pub(super) fn advance_scroll_animation(&mut self, ui: &Ui) {
        let Some(mut animation) = self.scroll_animation.take() else {
            return;
        };
        let now = ui.input(|input| input.time);
        let scale = self.state.time_scale_mut();
        let (start, from, last) = *animation.progress.get_or_insert((
            now,
            scale.right_offset_precise(),
            scale.right_offset_precise(),
        ));
        if scale.right_offset_precise() != last {
            return;
        }
        let to = animation.to.unwrap_or_else(|| scale.live_edge_offset());
        let elapsed = ((now - start) / animation.duration) as f32;
        if elapsed >= 1.0 {
            scale.set_right_offset(to);
            return;
        }
        scale.set_right_offset(from + (f64::from(to) - from) * f64::from(elapsed));
        animation.progress = Some((start, from, scale.right_offset_precise()));
        self.scroll_animation = Some(animation);
        ui.ctx().request_repaint();
    }

    /// Moves a running scroll animation with the view by the right offset a change of the data
    /// made since `before`, so the bars it passes keep their place and it still ends at its
    /// target. A scroll not yet started takes its start from the moved view anyway, and one whose
    /// view the user or the host moved since its last frame is left to end on its next frame.
    pub(super) fn carry_scroll_animation(&mut self, before: f64) {
        let now = self.state.time_scale().right_offset_precise();
        if let Some(ScrollAnimation {
            progress: Some((_, from, last)),
            ..
        }) = &mut self.scroll_animation
            && *last == before
        {
            *from += now - before;
            // The offset itself, not `last` plus the move, which can differ in the last bit.
            *last = now;
        }
    }

    /// Scrolls to `offset`, or to the live edge for `None`.
    fn scroll_to(&mut self, offset: Option<f32>, duration: f64, animated: bool) {
        if animated {
            self.scroll_animation = Some(ScrollAnimation {
                to: offset,
                duration,
                progress: None,
            });
        } else {
            let scale = self.state.time_scale_mut();
            scale.set_right_offset(offset.unwrap_or_else(|| scale.live_edge_offset()));
        }
    }

    /// Ends pending scrolls, animations and momentum, so a programmatic view replaces them.
    pub(super) fn cancel_view_motion(&mut self) {
        self.history.clear_view_restore();
        self.pending_scroll_time = None;
        self.pending_start_idx = None;
        self.scroll_animation = None;
        self.kinetic_scroll = super::state::KineticScrollState::new();
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{Bar, BarData, LogicalRange};
    use crate::scales::{PriceHorizontalScale, key_time};
    use crate::widget::test_frames::{chart, frame, shapes};
    use crate::widget::{Chart, ChartEvent, MismatchDirection, SeriesId};
    use chrono::Duration;

    fn assert_close(actual: f64, expected: f64, what: &str) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "{what}: {actual} != {expected}"
        );
    }

    fn assert_range(chart: &Chart, left: f32, right: f32, what: &str) {
        let range = chart.visible_logical_range().unwrap();
        assert_close(range.left.into(), left.into(), what);
        assert_close(range.right.into(), right.into(), what);
    }

    fn volume_bodies(
        painted: &[egui::Shape],
        plot: egui::Rect,
        ctx: &egui::Context,
    ) -> Vec<egui::Rect> {
        use crate::theme::ThemeExt;
        let color = ctx.active_theme().chart.volume_up();
        painted
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == color
                        && rect.rect.height() > 1.0
                        && plot.contains(rect.rect.center()) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect()
    }

    /// Category order comes from the key, not its label or arrival order. Inserting the middle
    /// category moves its annotation to the new slot without changing its identity.
    #[test]
    fn custom_keys_align_insertion_lookup_axis_crosshair_and_annotations() {
        use crate::model::MarkerPos;
        use crate::scales::{CustomHorizontalScale, HorizontalScale};
        use crate::theme::{Theme, apply_to_egui};
        use std::sync::Arc;

        // Structured keys with labels whose alphabetic order differs from their key order.
        let keys = [(1, "Zulu"), (2, "Alpha"), (3, "Mike")];
        let scale = Arc::new(CustomHorizontalScale::new(
            [keys[2], keys[0], keys[1], keys[1]],
            |key| key.1.to_owned(),
        ));
        assert_eq!(scale.time(&(4, "Unknown")), None);
        assert!(scale.value(&(4, "Unknown"), 12.0).is_none());
        assert!(scale.marker(&(4, "Unknown")).is_none());
        for theme in [Theme::light(), Theme::dark()] {
            let ctx = egui::Context::default();
            apply_to_egui(&ctx, &theme);
            let mut chart = Chart::new(BarData::new());
            chart.set_horizontal_scale(Some(scale.clone()));
            chart.set_chart_type(crate::ChartType::LineWithMarkers);
            // Calendar intervals must not change category spacing or extrapolation.
            chart.set_timeframe(crate::model::Timeframe::Month1);
            let marker_color = egui::Color32::from_rgb(177, 52, 210);
            chart.set_markers(
                SeriesId::MAIN,
                vec![
                    scale
                        .marker(&keys[1])
                        .unwrap()
                        .with_pos(MarkerPos::InBar)
                        .with_color(marker_color),
                ],
            );
            // Last duplicate wins, and streaming inserts an older missing key in order.
            chart.set_data(
                SeriesId::MAIN,
                vec![
                    scale.value(&keys[2], 13.0).unwrap(),
                    scale.value(&keys[0], 9.0).unwrap(),
                    scale.value(&keys[0], 10.0).unwrap(),
                ],
            );
            assert!(chart.bar_at_key(SeriesId::MAIN, &scale, &keys[1]).is_none());
            assert!(chart.key_to_x(&scale, &keys[1]).is_none());
            frame(&ctx, &mut chart, 0.0, vec![]);
            // Ranks 0 and 2 leave rank 1 exactly halfway, even before it has a bar.
            let x = |key| chart.key_to_x(&scale, key).unwrap();
            assert_close(
                x(&keys[1]).into(),
                ((x(&keys[0]) + x(&keys[2])) / 2.0).into(),
                "missing category",
            );
            chart.update(SeriesId::MAIN, scale.value(&keys[1], 11.0).unwrap());
            chart.update(SeriesId::MAIN, scale.value(&keys[1], 12.0).unwrap());
            assert_eq!(chart.bars(SeriesId::MAIN).len(), 3);
            assert_eq!(
                chart.index_to_time(-1.0),
                Some(scale.time(&keys[0]).unwrap() - Duration::seconds(1))
            );
            for (key, value) in keys.iter().zip([10.0, 12.0, 13.0]) {
                let bar = chart.bar_at_key(SeriesId::MAIN, &scale, key).unwrap();
                assert_eq!(bar.close, value);
                assert_eq!(scale.key(bar.time), Some(key));
                assert_eq!(scale.format_crosshair(bar.time, 60), key.1);
            }
            assert!(
                chart
                    .bar_at_key(SeriesId::MAIN, &scale, &(4, "Unknown"))
                    .is_none()
            );
            assert!(chart.set_visible_logical_range(LogicalRange::new(-1.0, 3.0)));
            let painted = shapes(&ctx, &mut chart, 0.1, vec![]);
            let plot = chart.get_rendered_price_rect();
            let xs: Vec<_> = keys
                .iter()
                .map(|key| chart.key_to_x(&scale, key).unwrap())
                .collect();
            assert_close(
                (xs[1] - xs[0]).into(),
                (xs[2] - xs[1]).into(),
                "category spacing",
            );
            assert!(chart.key_to_x(&scale, &(4, "Unknown")).is_none());
            for (key, x) in keys.iter().zip(&xs) {
                assert!(
                    painted.iter().any(|shape| matches!(shape,
                        egui::Shape::Text(text) if text.galley.text() == key.1
                            && text.pos.y >= plot.bottom()
                            && (text.pos.x + text.galley.size().x / 2.0 - x).abs() < 0.01
                    )),
                    "axis {}",
                    key.1
                );
            }
            assert!(
                painted.iter().any(|shape| matches!(shape,
                    egui::Shape::Circle(circle) if circle.fill == marker_color
                        && (circle.center.x - xs[1]).abs() < 0.01
                )),
                "marker at the inserted category"
            );
            let axis_y = painted
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == "Alpha" && text.pos.y >= plot.bottom() =>
                    {
                        Some(text.pos.y)
                    }
                    _ => None,
                })
                .unwrap();
            let hovered = shapes(
                &ctx,
                &mut chart,
                0.2,
                vec![egui::Event::PointerMoved(egui::pos2(
                    xs[1],
                    plot.center().y,
                ))],
            );
            assert!(hovered.iter().any(|shape| matches!(shape,
                egui::Shape::Text(text) if text.galley.text() == "Alpha"
                    && text.pos.y >= plot.bottom() && text.pos.y < axis_y
            )));
            assert_eq!(chart.last_hover_bar_idx, Some(1.0));
            for unknown in [
                scale.time(&keys[0]).unwrap() - Duration::seconds(1),
                scale.time(&keys[2]).unwrap() + Duration::seconds(1),
                scale.time(&keys[0]).unwrap() + Duration::milliseconds(500),
            ] {
                assert_eq!(scale.key(unknown), None);
                assert_eq!(scale.format_crosshair(unknown, 60), "");
            }
        }
    }

    #[test]
    fn zero_margin_keeps_the_latest_bar_and_its_live_updates_visible() {
        let ctx = egui::Context::default();
        let mut chart = chart(&[95.0], &[105.0]);
        let first = chart.bars(SeriesId::MAIN)[0].time;
        chart.set_data(
            SeriesId::MAIN,
            (0..1000)
                .map(|index| {
                    Bar::new(
                        first + Duration::minutes(index),
                        95.0,
                        105.0,
                        95.0,
                        105.0,
                        100.0,
                    )
                })
                .collect(),
        );
        let mut options = chart.chart_options().clone();
        options.time_scale.right_offset = 0.0;
        options.time_scale.fix_right_edge = true;
        chart.set_chart_options(options);
        for time in [0.0, 0.1, 0.2] {
            frame(&ctx, &mut chart, time, vec![]);
        }
        let last = chart.bars(SeriesId::MAIN).len() - 1;
        let plot = chart.get_rendered_price_rect();
        assert!((plot.left()..plot.right()).contains(&chart.index_to_x(last as f64).unwrap()));
        assert_eq!(chart.state().visible_range().1, last + 1);
        let mut update = chart.bars(SeriesId::MAIN)[last].clone();
        update.close = 110.0;
        update.high = 110.0;
        chart.update(SeriesId::MAIN, update);
        frame(&ctx, &mut chart, 0.3, vec![]);
        assert_eq!(chart.state().visible_data().last().unwrap().close, 110.0);
        assert!(
            chart
                .series_price_map(SeriesId::MAIN)
                .unwrap()
                .range()
                .contains(110.0)
        );
    }

    #[test]
    fn host_coordinates_retain_fractions_on_large_histories() {
        let bars = (0..1_000_000)
            .map(|i| {
                Bar::from_value(
                    chrono::DateTime::from_timestamp(1_700_000_000 + i * 60, 0).unwrap(),
                    10.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        let ctx = egui::Context::default();
        frame(&ctx, &mut chart, 0.0, vec![]);
        chart.state.time_scale_mut().set_bar_spacing(200.0);
        chart.state.time_scale_mut().set_right_offset(0.0);
        let x = chart.index_to_x(999_999.0).unwrap();
        let fractional = chart.index_to_x(999_999.005).unwrap();
        assert!((fractional - x - 1.0).abs() < 1e-4);
        assert!((chart.x_to_index(fractional).unwrap() - 999_999.005).abs() < 1e-6);
        let scale = chart.state.time_scale();
        let distance = (f64::from(scale.width()) - 1.0) / 200.0 - 0.5;
        let expected = chart.bars(SeriesId::MAIN).last().unwrap().time
            - Duration::nanoseconds((distance * 60e9).round() as i64);
        assert!(
            (chart.visible_time_range().unwrap().from - expected)
                .num_nanoseconds()
                .unwrap()
                .abs()
                < 1_000
        );
        let plot = chart.get_rendered_price_rect();
        for (step, (index, nearest)) in [(999_997.49, 999_997), (999_997.51, 999_998)]
            .into_iter()
            .enumerate()
        {
            let pos = egui::pos2(chart.index_to_x(index).unwrap(), plot.center().y);
            frame(
                &ctx,
                &mut chart,
                0.1 + step as f64 * 0.1,
                vec![egui::Event::PointerMoved(pos)],
            );
            assert!(
                chart.drain_events().any(|event| matches!(
                    event,
                    ChartEvent::CrosshairMoved(Some(pointer)) if pointer.index == nearest
                )),
                "index {index} must select bar {nearest}"
            );
        }
        let time = chart.bars(SeriesId::MAIN)[999_997].time + Duration::milliseconds(300);
        let added = chart.add_series(crate::widget::SeriesOptions {
            chart_type: crate::model::ChartType::Candles,
            up_color: egui::Color32::BLUE,
            ..Default::default()
        });
        chart.set_data(added, vec![Bar::new(time, 9.0, 11.0, 9.0, 11.0, 100.0)]);
        let painted = shapes(&ctx, &mut chart, 0.3, vec![]);
        let x = chart.index_to_x(999_997.005).unwrap();
        assert!(
            painted.iter().any(|shape| matches!(shape,
                egui::Shape::Rect(body)
                    if body.fill == egui::Color32::BLUE && (body.rect.center().x - x).abs() < 1e-3
            )),
            "an added series must retain its fractional time position"
        );
        let plot = chart.get_rendered_price_rect();
        let center = 999_997.137;
        let x = chart.index_to_x(center).unwrap();
        assert!(chart.execute_box_zoom(
            egui::pos2(x - 125.0, plot.top() + 100.0),
            egui::pos2(x + 125.0, plot.top() + 200.0),
            plot,
            plot.width(),
        ));
        // The box centre lands mid-way between the first pixel and the last, at width - 1.
        assert!((chart.index_to_x(center).unwrap() - (plot.center().x - 0.5)).abs() < 1e-3);
        chart.state.time_scale_mut().set_bar_spacing(200.0);
        chart.state.time_scale_mut().set_right_offset(-500_000.005);
        let x = chart.index_to_x(499_999.0).unwrap();
        assert_eq!(chart.get_chart_mapping().idx_to_x(499_999), x);
        chart.state.time_scale_mut().scroll_pixels(1.0);
        assert!((chart.index_to_x(499_999.0).unwrap() - x - 1.0).abs() < 1e-4);

        // 1 ns / 60 s is below the precision of a floating-point index near one million.
        let time = chart.time_at_index(999_997).unwrap() + Duration::nanoseconds(1);
        let near = Bar::from_value(time, 10.0);
        chart.set_data(added, vec![near.clone()]);
        for (direction, expected) in [
            (MismatchDirection::Exact, None),
            (MismatchDirection::NearestLeft, None),
            (MismatchDirection::NearestRight, Some(&near)),
        ] {
            assert_eq!(chart.bar_at_index(added, 999_997.0, direction), expected);
        }
    }

    /// Expected values follow from the time scale's definition on 100 daily bars: a logical
    /// range spans `right - left + 1` bar widths, bar `i` is centred `right + 0.5 - i` bar
    /// widths left of the plot's last pixel, and the defaults are a spacing of 6 and a right
    /// offset of 2.5 bars.
    #[test]
    fn time_scale_methods_set_read_and_convert_the_view() {
        let ctx = egui::Context::default();
        let mut chart = chart(&[95.0], &[105.0]);
        for t in [0.0, 0.1] {
            frame(&ctx, &mut chart, t, vec![]);
        }
        let plot = chart.get_rendered_price_rect();
        let width = plot.width();
        let events: Vec<_> = chart.drain_events().collect();
        assert_eq!(chart.time_scale_size(), egui::vec2(width, 35.0));
        assert!(events.contains(&ChartEvent::TimeScaleResized(chart.time_scale_size())));
        assert!(events.contains(&ChartEvent::VisibleLogicalRangeChanged(
            chart.visible_logical_range()
        )));

        // 40 bar widths across the plot, with bar 49 the last whole bar.
        assert!(chart.set_visible_logical_range(LogicalRange::new(10.0, 49.0)));
        let spacing = chart.get_time_scale_state().0;
        assert_close(spacing.into(), ((width - 1.0) / 40.0).into(), "spacing");
        assert_close(chart.get_time_scale_state().1.into(), -50.0, "offset");
        assert_range(&chart, 10.0, 49.0, "set range");
        // Bar 10 is centred half a bar in from the first pixel, as the last pixel is width - 1.
        let x = chart.index_to_x(10.0).unwrap();
        assert_close(x.into(), (plot.left() + spacing / 2.0).into(), "x");
        assert_close(chart.x_to_index(x).unwrap(), 10.0, "index");
        frame(&ctx, &mut chart, 0.2, vec![]);
        let range = chart.visible_logical_range();
        assert!(
            chart
                .drain_events()
                .any(|event| event == ChartEvent::VisibleLogicalRangeChanged(range))
        );
        for invalid in [
            LogicalRange::new(5.0, 4.0),
            LogicalRange::new(f32::NAN, 4.0),
        ] {
            assert!(!chart.set_visible_logical_range(invalid));
        }
        assert_range(&chart, 10.0, 49.0, "invalid ranges");

        // Daily bars: 10.5 is noon of day 10, and 105 extrapolates past the last bar.
        let first = chart.bars(SeriesId::MAIN)[0].time;
        let noon = first + Duration::hours(10 * 24 + 12);
        assert_eq!(chart.index_to_time(10.5), Some(noon));
        assert_close(chart.time_to_index(noon).unwrap(), 10.5, "time");
        assert_eq!(
            chart.index_to_time(105.0),
            Some(first + Duration::days(105))
        );

        // 100 bars and the 2.5-bar right offset share the width.
        chart.fit_content();
        assert_close(
            chart.get_time_scale_state().0.into(),
            ((width - 1.0) / 102.5).into(),
            "fit",
        );
        assert_range(&chart, 0.0, 101.5, "fit");
        chart.reset_time_scale();
        assert_eq!(chart.get_time_scale_state(), (6.0, 2.5));

        chart.scroll_to_position(-20.0, false);
        assert_eq!(chart.get_time_scale_state().1, -20.0);
        // Animations start on the next frame and move linearly: one second to a position,
        // 400 ms back to the live edge.
        chart.scroll_to_position(10.0, true);
        for (t, offset) in [(1.0, -20.0), (1.5, -5.0), (2.0, 10.0), (2.1, 10.0)] {
            frame(&ctx, &mut chart, t, vec![]);
            assert_close(chart.get_time_scale_state().1.into(), offset, "position");
        }
        chart.scroll_to_real_time(true);
        for (t, offset) in [(3.0, 10.0), (3.2, 6.25), (3.4, 2.5)] {
            frame(&ctx, &mut chart, t, vec![]);
            assert_close(chart.get_time_scale_state().1.into(), offset, "real time");
        }
        // Any other change of the view ends an animation.
        chart.scroll_to_position(-20.0, true);
        frame(&ctx, &mut chart, 4.0, vec![]);
        chart.apply_synced_time_scale(6.0, 0.0);
        frame(&ctx, &mut chart, 4.5, vec![]);
        assert_eq!(chart.get_time_scale_state().1, 0.0);
        // A right margin set before the next frame replaces a scroll queued before it, animated,
        // by start index or by time, in bars or in pixels (60 points at 6 per bar are 10 bars),
        // and a scroll queued after it runs. The rows take the requests and the margins in turn,
        // so the six pairs each change the margin. Bar 20 ends at the left edge for the start
        // index and in the middle for its time.
        type Move = (&'static str, fn(&mut Chart), f64);
        let slots = f64::from(width - 1.0) / 6.0;
        let requests: [Move; 3] = [
            (
                "position",
                |chart| chart.scroll_to_position(-20.0, true),
                -20.0,
            ),
            (
                "start index",
                |chart| {
                    // The setter skips the index the view already starts at.
                    assert_ne!(chart.get_start_idx(), 20);
                    chart.set_start_idx(20);
                },
                20.0 + slots - 1.0 - 99.0,
            ),
            (
                "time",
                |chart| {
                    let time = chart.bars(SeriesId::MAIN)[20].time;
                    chart.scroll_to_time(time);
                },
                20.0 + (slots - 1.0) / 2.0 - 99.0,
            ),
        ];
        let margins: [Move; 2] = [
            ("bars", |chart| chart.set_right_margin(7.5), 7.5),
            (
                "pixels",
                |chart| {
                    let mut options = chart.chart_options().clone();
                    options.time_scale.right_offset_pixels = Some(60.0);
                    chart.set_chart_options(options);
                },
                10.0,
            ),
        ];
        for row in 0..6 {
            let (request, scroll, scrolled) = requests[row % 3];
            let (margin, set_margin, margin_offset) = margins[row % 2];
            let what = format!("{request} and {margin}");
            let t = 5.0 + 3.0 * row as f64;
            assert_eq!(chart.get_time_scale_state().0, 6.0, "{what}");
            scroll(&mut chart);
            set_margin(&mut chart);
            frame(&ctx, &mut chart, t, vec![]);
            frame(&ctx, &mut chart, t + 1.1, vec![]);
            assert_close(chart.get_time_scale_state().1.into(), margin_offset, &what);
            scroll(&mut chart);
            frame(&ctx, &mut chart, t + 1.2, vec![]);
            frame(&ctx, &mut chart, t + 2.3, vec![]);
            assert_close(chart.get_time_scale_state().1.into(), scrolled, &what);
        }

        let mut options = chart.chart_options().clone();
        options.time_scale.minimum_height = 40.0;
        options.time_scale.right_offset_pixels = Some(60.0);
        let mut chart = chart.with_chart_options(options);
        frame(&ctx, &mut chart, 23.0, vec![]);
        assert_eq!(chart.time_scale_size(), egui::vec2(width, 40.0));
        assert!(
            chart
                .drain_events()
                .any(|event| event == ChartEvent::TimeScaleResized(egui::vec2(width, 40.0)))
        );
        // A pixel offset is kept free of bars, so all 100 fit the remaining width.
        chart.fit_content();
        assert_close(
            chart.get_time_scale_state().0.into(),
            ((width - 1.0 - 60.0) / 100.0).into(),
            "fit with pixels",
        );
        assert_range(
            &chart,
            0.0,
            99.0 + 60.0 / chart.get_time_scale_state().0,
            "fit with pixels",
        );
    }

    /// Each range setter and the fit to the content, called before the first frame, show their
    /// range on the sized plot, as after a frame, and a later scroll or tracking mode before
    /// that frame replaces it. Daily bar `i` opens `i` days after bar 0, so days 40 to 60 span
    /// the plot from the open of bar 40 to the open of bar 60, and the fit spans the 100 bars
    /// and the right offset of 2.5 bars. The scroll keeps the spacing of 20 slots across the
    /// placeholder width of 800 points the time scale has before its first layout: 799 / 20.
    /// Days 80 to 102 end 2.5 slots past the last bar, at the live edge, where tracking mode
    /// keeps the view. Prices of nine digits widen the price axis on the first frame, which
    /// reruns at a narrower plot. A bar merged in between keeps the range on its bars: a newer
    /// bar leaves bars 40 to 59 and days 40 to 60 in view, an older one moves the bars to 41 to
    /// 60, and a bar limit of 100, keeping 88 of 101 bars, to 27 to 46. A range at the live edge
    /// stays as set when a bar is appended, although a shown view would follow it. A range to the
    /// newest bar with the margin ends at the newer bar 100: from bar 40 to the end of its slot
    /// and 2.5 bars after it, 63 slots, so the logical range is 40.5 to 102.5.
    #[test]
    fn ranges_set_before_the_first_frame_are_shown() {
        use crate::widget::VisibleTimeRange;
        type Row = (&'static str, fn(&mut Chart) -> bool, fn(&Chart, &str));
        fn days(chart: &Chart) -> VisibleTimeRange {
            let first = chart.bars(SeriesId::MAIN)[0].time;
            VisibleTimeRange::new(first + Duration::days(40), first + Duration::days(60))
        }
        fn shows_days(chart: &Chart, what: &str) {
            let (shown, expected) = (chart.visible_time_range().unwrap(), days(chart));
            for (actual, expected) in [(shown.from, expected.from), (shown.to, expected.to)] {
                assert!(
                    (actual - expected).num_milliseconds().abs() < 1,
                    "{what}: {shown:?}"
                );
            }
        }
        /// Merges a copy of bar 0 opened `days` days after it.
        fn merge(chart: &mut Chart, days: i64) -> bool {
            let mut bar = chart.bars(SeriesId::MAIN)[0].clone();
            bar.time += Duration::days(days);
            chart.update(SeriesId::MAIN, bar)
        }
        let rows: [Row; 13] = [
            (
                "logical",
                |chart| chart.set_visible_logical_range(LogicalRange::new(40.0, 59.0)),
                |chart, what| assert_range(chart, 40.0, 59.0, what),
            ),
            (
                "time",
                |chart| chart.set_visible_time_range(days(chart)),
                shows_days,
            ),
            (
                "synced",
                |chart| chart.apply_synced_time_range(days(chart)),
                shows_days,
            ),
            (
                "content",
                |chart| {
                    chart.fit_content();
                    true
                },
                |chart, what| assert_range(chart, 0.0, 101.5, what),
            ),
            (
                "scrolled after",
                |chart| {
                    let set = chart.set_visible_logical_range(LogicalRange::new(40.0, 59.0));
                    chart.scroll_to_position(-20.0, false);
                    set
                },
                |chart, what| {
                    let (spacing, offset) = chart.get_time_scale_state();
                    assert_close(spacing.into(), 799.0 / 20.0, what);
                    assert_close(offset.into(), -20.0, what);
                },
            ),
            (
                "tracked after",
                |chart| {
                    let first = chart.bars(SeriesId::MAIN)[0].time;
                    let set = chart.set_visible_time_range(VisibleTimeRange::new(
                        first + Duration::days(80),
                        first + Duration::days(102),
                    ));
                    chart.enable_tracking_mode();
                    set
                },
                |chart, what| assert!(chart.is_tracking_mode_active(), "{what}"),
            ),
            (
                "logical, newer bar merged",
                |chart| {
                    chart.set_visible_logical_range(LogicalRange::new(40.0, 59.0))
                        && merge(chart, 100)
                },
                |chart, what| assert_range(chart, 40.0, 59.0, what),
            ),
            (
                "time, newer bar merged",
                |chart| chart.set_visible_time_range(days(chart)) && merge(chart, 100),
                shows_days,
            ),
            (
                "time to the newest bar with the margin, newer bar merged",
                |chart| {
                    let first = chart.bars(SeriesId::MAIN)[0].time;
                    chart.set_visible_time_range_with(
                        VisibleTimeRange::new(
                            first + Duration::days(40),
                            first + Duration::days(99),
                        ),
                        crate::widget::VisibleRangeMargin::Configured,
                    ) && merge(chart, 100)
                },
                |chart, what| assert_range(chart, 40.5, 102.5, what),
            ),
            (
                "synced, newer bar merged",
                |chart| chart.apply_synced_time_range(days(chart)) && merge(chart, 100),
                shows_days,
            ),
            (
                "logical, older bar merged",
                |chart| {
                    chart.set_visible_logical_range(LogicalRange::new(40.0, 59.0))
                        && merge(chart, -1)
                },
                |chart, what| assert_range(chart, 41.0, 60.0, what),
            ),
            (
                "logical, newer bar merged at the bar limit",
                |chart| {
                    chart.set_bar_limit(SeriesId::MAIN, std::num::NonZeroUsize::new(100));
                    chart.set_visible_logical_range(LogicalRange::new(40.0, 59.0))
                        && merge(chart, 100)
                },
                |chart, what| assert_range(chart, 27.0, 46.0, what),
            ),
            (
                "logical at the live edge, newer bar merged",
                |chart| {
                    chart.set_visible_logical_range(LogicalRange::new(80.0, 100.0))
                        && merge(chart, 100)
                },
                |chart, what| assert_range(chart, 80.0, 100.0, what),
            ),
        ];
        for (name, set, check) in rows {
            let ctx = egui::Context::default();
            let mut chart = chart(&[95_000_000.0], &[105_000_000.0]);
            assert!(set(&mut chart), "{name}");
            for t in [0.0, 0.1] {
                frame(&ctx, &mut chart, t, vec![]);
                check(&chart, &format!("{name} after the frame at {t}"));
            }
        }
    }

    /// An affine axis preserves differences: strikes have gaps 10:30 and maturities 9:24.
    /// Secondary samples, edge keys, markers, panes and the cursor share that same line.
    #[test]
    fn numeric_curves_use_key_distances_for_rendering_and_coordinates() {
        use crate::model::{Marker, MarkerPos, MarkerShape};
        use crate::scales::{HorizontalScale, MaturityScale};
        use crate::studies::{CustomIndicator, IndicatorValue};
        use crate::theme::{Theme, apply_to_egui};
        use crate::widget::SeriesOptions;
        use std::sync::Arc;

        let cases: [(Arc<dyn HorizontalScale>, &[f64]); 7] = [
            (
                Arc::new(PriceHorizontalScale::new(1)),
                &[100.0, 110.0, 140.0],
            ),
            (Arc::new(MaturityScale::default()), &[3.0, 12.0, 36.0]),
            (
                Arc::new(PriceHorizontalScale::default()),
                &[-2.0, -1.75, 0.5],
            ),
            // The first whitespace step differs from subsequent steps at the right edge.
            (Arc::new(PriceHorizontalScale::default()), &[0.0, 0.25, 1.1]),
            (Arc::new(MaturityScale::default()), &[3.0]),
            (Arc::new(PriceHorizontalScale::default()), &[100.0]),
            (Arc::new(PriceHorizontalScale::default()), &[]),
        ];
        for theme in [Theme::light(), Theme::dark()] {
            for (scale, keys) in &cases {
                let bars = keys
                    .iter()
                    .enumerate()
                    .map(|(i, &key)| Bar::from_value(key_time(key).unwrap(), 10.0 + i as f64))
                    .collect();
                let mut chart = Chart::new(BarData::from_bars(bars));
                chart.set_chart_type(crate::ChartType::LineWithMarkers);
                chart.set_horizontal_scale(Some(scale.clone()));
                chart.config_mut().conflation_threshold = Some(4.0);
                assert_eq!(chart.prepare_conflation(0.01, 1.0), 1);
                assert!(chart.merge_groups.groups.is_empty());
                chart
                    .chart_options
                    .time_scale
                    .tick_mark_max_character_length = 4;
                chart.chart_options.time_scale.ticks_visible = true;
                chart.add_indicator(Box::new(
                    CustomIndicator::new("Numeric pane", |bars| {
                        bars.iter()
                            .map(|bar| IndicatorValue::Single(bar.close))
                            .collect()
                    })
                    .with_overlay(false),
                ));
                let color = egui::Color32::from_rgb(133, 77, 211);
                let secondary = chart.add_series(SeriesOptions {
                    color,
                    ..Default::default()
                });
                let ctx = egui::Context::default();
                apply_to_egui(&ctx, &theme);
                frame(&ctx, &mut chart, 0.0, vec![]);
                chart.fit_content();
                frame(&ctx, &mut chart, 0.1, vec![]);
                if keys.is_empty() {
                    assert_eq!(chart.visible_logical_range(), None);
                    assert_eq!(chart.index_to_time(0.0), None);
                    // A scale installed before data must pick up the first streamed samples.
                    for key in [100.0, 110.0, 140.0] {
                        chart.update(
                            SeriesId::MAIN,
                            Bar::from_value(key_time(key).unwrap(), 10.0),
                        );
                    }
                    let x = |i| chart.index_to_x(i).unwrap();
                    assert_close(
                        f64::from((x(2.0) - x(1.0)) / (x(1.0) - x(0.0))),
                        3.0,
                        "streamed gaps",
                    );
                    // A lone first key has no gap to retain, so the first gap is the unit.
                    assert_close(
                        f64::from(x(1.0) - x(0.0)),
                        chart.get_time_scale_state().0.into(),
                        "streamed unit",
                    );
                    continue;
                }
                let xs: Vec<_> = (0..keys.len())
                    .map(|i| chart.index_to_x(i as f64).unwrap())
                    .collect();
                let plot = chart.get_rendered_price_rect();
                for (i, &x) in xs.iter().enumerate() {
                    assert!(plot.x_range().contains(x), "{keys:?}: {x}");
                    assert_close(chart.x_to_index(x).unwrap(), i as f64, "inverse x");
                    assert_close(
                        chart.get_chart_mapping().idx_to_x(i).into(),
                        x.into(),
                        "rendering mapping",
                    );
                    let pane = &chart.get_rendered_indicator_panes()[0];
                    assert_close(pane.mapping.idx_to_x(i).into(), x.into(), "pane mapping");
                    assert_eq!(chart.index_to_time(i as f64), key_time(keys[i]));
                    assert_eq!(chart.time_at_index(i), key_time(keys[i]));
                    assert_eq!(
                        chart.time_index_at(key_time(keys[i]).unwrap(), MismatchDirection::Exact),
                        Some(i)
                    );
                    assert_eq!(chart.time_to_x(key_time(keys[i]).unwrap()), Some(x));
                    assert_eq!(chart.x_to_time(x), key_time(keys[i]));
                }
                if keys.len() >= 3 {
                    let expected = (keys[2] - keys[1]) / (keys[1] - keys[0]);
                    assert_close(
                        f64::from((xs[2] - xs[1]) / (xs[1] - xs[0])),
                        expected,
                        "numeric gap ratio",
                    );
                }
                // A single point uses one key unit per spacing unit.
                let unit = if keys.len() == 1 {
                    1.0
                } else {
                    (keys[keys.len() - 1] - keys[0]) / (keys.len() - 1) as f64
                };
                let samples = [
                    keys[0] - 2.0 * unit,
                    keys[0] + unit / 2.0,
                    keys[keys.len() - 1] + 2.0 * unit,
                ];
                chart.set_data(
                    secondary,
                    samples
                        .iter()
                        .map(|&key| Bar::from_value(key_time(key).unwrap(), 15.0))
                        .collect(),
                );
                let range = LogicalRange::new(
                    chart.time_to_index(key_time(samples[0]).unwrap()).unwrap() as f32 - 1.0,
                    chart.time_to_index(key_time(samples[2]).unwrap()).unwrap() as f32 + 1.0,
                );
                assert!(chart.set_visible_logical_range(range));
                assert_range(&chart, range.left, range.right, "numeric bounds");
                let marker_key = keys[keys.len() / 2];
                for (id, marker_color) in [
                    (SeriesId::MAIN, egui::Color32::GREEN),
                    (secondary, egui::Color32::RED),
                ] {
                    chart.set_markers(
                        id,
                        vec![
                            Marker::new(key_time(marker_key).unwrap())
                                .with_shape(MarkerShape::Circle)
                                .with_pos(MarkerPos::InBar)
                                .with_color(marker_color),
                        ],
                    );
                }
                let painted = shapes(&ctx, &mut chart, 0.2, vec![]);
                let first = chart.index_to_x(0.0).unwrap();
                let spacing = chart.get_time_scale_state().0;
                let expected_x = |key: f64| first + ((key - keys[0]) / unit) as f32 * spacing;
                let tick_x = |key: f64| {
                    let label = scale.format_crosshair(key_time(key).unwrap(), 0);
                    let x = painted.iter().find_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text() == label && text.pos.y >= plot.bottom() =>
                        {
                            Some(text.pos.x + text.galley.size().x / 2.0)
                        }
                        _ => None,
                    });
                    (label, x)
                };
                for &key in *keys {
                    let (label, tick) = tick_x(key);
                    if let Some(x) = tick {
                        assert_close(x.into(), expected_x(key).into(), "numeric tick position");
                    } else if keys[0] == 100.0 && keys.len() == 3 {
                        panic!("missing numeric tick {label}");
                    }
                }
                if keys[0] == 100.0 && keys.len() == 3 {
                    for key in [90.0, 150.0] {
                        let (label, x) = tick_x(key);
                        let x = x.unwrap_or_else(|| panic!("numeric whitespace tick {label}"));
                        assert_close(
                            x.into(),
                            expected_x(key).into(),
                            "numeric whitespace position",
                        );
                    }
                }
                for key in samples {
                    let index = chart.time_to_index(key_time(key).unwrap()).unwrap();
                    let actual = chart.index_to_x(index).unwrap();
                    assert_close(
                        actual.into(),
                        expected_x(key).into(),
                        "numeric edge and fractional key",
                    );
                    assert_close(
                        crate::scales::time_key(
                            chart
                                .index_to_time(chart.x_to_index(actual).unwrap())
                                .unwrap(),
                        ),
                        key,
                        "inverse numeric key",
                    );
                }
                let paths: Vec<_> = painted
                    .iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Path(path)
                            if path.stroke.color == egui::epaint::ColorMode::Solid(color) =>
                        {
                            Some(path)
                        }
                        _ => None,
                    })
                    .collect();
                assert!(
                    paths.iter().any(|path| samples.iter().all(|&key| path
                        .points
                        .iter()
                        .any(|p| (p.x - expected_x(key)).abs() < 0.01))),
                    "secondary curve: {paths:?}"
                );
                for color in [egui::Color32::GREEN, egui::Color32::RED] {
                    assert!(painted.iter().any(|shape| matches!(shape,
                        egui::Shape::Circle(circle) if circle.fill == color && (circle.center.x - expected_x(marker_key)).abs() < 0.01)), "marker {color:?}");
                }
                let hover = egui::pos2(expected_x(marker_key), plot.center().y);
                let hovered = shapes(
                    &ctx,
                    &mut chart,
                    0.3,
                    vec![egui::Event::PointerMoved(hover)],
                );
                let label = scale.format_crosshair(key_time(marker_key).unwrap(), 0);
                assert!(hovered.iter().any(|shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == label && text.pos.y >= plot.bottom())), "numeric crosshair {label}");
                assert_close(
                    chart.last_hover_bar_idx.unwrap(),
                    (keys.len() / 2) as f64,
                    "crosshair index",
                );
                chart.set_horizontal_scale(None);
                frame(&ctx, &mut chart, 0.4, vec![]);
                if keys.len() >= 3 {
                    let x = |i| chart.index_to_x(i).unwrap();
                    assert_close(
                        f64::from(x(2.0) - x(1.0)),
                        f64::from(x(1.0) - x(0.0)),
                        "ordinal time spacing",
                    );
                }
            }
        }
        // Both keys fit key_time, but their difference exceeds an i64 count of nanoseconds.
        // -9e9 + 0.75 * (8e9 - -9e9) = 3.75e9.
        let mut wide = Chart::new(BarData::from_bars(
            [-9e9, 8e9, 9e9]
                .into_iter()
                .map(|key| Bar::from_value(key_time(key).unwrap(), 10.0))
                .collect(),
        ));
        wide.set_horizontal_scale(Some(Arc::new(PriceHorizontalScale::default())));
        assert_eq!(wide.index_to_time(0.75), key_time(3.75e9));
    }

    /// Strikes 4400 to 4600 in steps of 25 across the plot are about 80 points apart, so the
    /// axis labels every other one, the multiples of 50, by the scale's weights; the crosshair
    /// on 4475 reads it, the CSV export writes strikes, and no time is formatted anywhere.
    #[test]
    fn a_horizontal_scale_labels_the_axis_and_the_crosshair_by_key() {
        let bars = (0..=8)
            .map(|i| Bar::from_value(key_time(4400.0 + 25.0 * f64::from(i)).unwrap(), 20.0))
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_horizontal_scale(Some(std::sync::Arc::new(PriceHorizontalScale::new(0))));
        let ctx = egui::Context::default();
        frame(&ctx, &mut chart, 0.0, vec![]);
        assert!(chart.set_visible_logical_range(LogicalRange::new(0.0, 8.0)));
        frame(&ctx, &mut chart, 0.1, vec![]);
        let plot = chart.get_rendered_price_rect();
        let hover = egui::pos2(chart.index_to_x(3.0).unwrap(), plot.center().y);
        let texts = |painted: Vec<egui::Shape>| -> Vec<String> {
            painted
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.pos.y >= plot.bottom() => {
                        Some(text.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect()
        };
        let axis = texts(shapes(&ctx, &mut chart, 0.2, vec![]));
        assert_eq!(axis, ["4400", "4450", "4500", "4550", "4600"]);
        let hovered = texts(shapes(
            &ctx,
            &mut chart,
            0.3,
            vec![egui::Event::PointerMoved(hover)],
        ));
        assert!(hovered.contains(&"4475".to_owned()), "{hovered:?}");
        #[cfg(feature = "csv")]
        {
            let csv = chart.export_csv().unwrap();
            assert_eq!(
                csv.lines()
                    .nth(1)
                    .and_then(|row| row.split_once(','))
                    .map(|(key, _)| key),
                Some("4400")
            );
        }
    }

    /// Bars loaded between frames keep a view at the live edge there: a history page or older
    /// bars in front, newer bars it follows, and a chart type switch to many more bricks.
    #[test]
    fn bars_loaded_between_frames_keep_the_live_edge() {
        use crate::data::merge::Origin;
        use crate::model::{ChartType, ChartTypeParams};
        let flat = |time, close| Bar::new(time, close, close, close, close, 1.0);
        for (fix_right_edge, offset) in [(false, 2.5), (true, 0.0)] {
            for case in ["history page", "older bars", "newer bars", "both", "renko"] {
                let ctx = egui::Context::default();
                let mut chart = chart(&[1.0], &[2.0]);
                let bars = chart.bars(SeriesId::MAIN).to_vec();
                let (first, last) = (bars[0].time, bars[99].time);
                let older = |count| -> Vec<Bar> {
                    (1..=count)
                        .rev()
                        .map(|day| flat(first - Duration::days(day), 1.5))
                        .collect()
                };
                let newer = |count| (1..=count).map(|day| flat(last + Duration::days(day), 1.5));
                if case == "renko" {
                    // Each bar after the first rises by 1000, which makes 100 bricks of 10 per step.
                    chart.set_data(
                        SeriesId::MAIN,
                        bars.iter()
                            .enumerate()
                            .map(|(i, bar)| flat(bar.time, 100.0 + 1000.0 * i as f64))
                            .collect(),
                    );
                }
                let mut options = chart.chart_options().clone();
                options.time_scale.fix_right_edge = fix_right_edge;
                chart.set_chart_options(options);
                frame(&ctx, &mut chart, 0.0, vec![]);
                match case {
                    "history page" => {
                        let page = older(1500).into_iter().map(|bar| (bar, Origin::History));
                        chart.apply(page.collect());
                    }
                    "older bars" => {
                        let all = older(5000).into_iter().chain(bars).collect();
                        chart.set_data(SeriesId::MAIN, all);
                    }
                    "newer bars" => {
                        let all = bars.into_iter().chain(newer(3000)).collect();
                        chart.set_data(SeriesId::MAIN, all);
                    }
                    "both" => {
                        let all = older(5000).into_iter().chain(bars).chain(newer(3000));
                        chart.set_data(SeriesId::MAIN, all.collect());
                    }
                    _ => {
                        chart.set_chart_type(ChartType::Renko);
                        chart.set_chart_type_params(ChartTypeParams {
                            renko_brick_size: 10.0,
                            ..Default::default()
                        });
                    }
                }
                frame(&ctx, &mut chart, 0.1, vec![]);
                frame(&ctx, &mut chart, 0.2, vec![]);
                assert_eq!(
                    chart.get_time_scale_state().1,
                    offset,
                    "{case}, fix_right_edge {fix_right_edge}"
                );
            }
        }
    }

    /// With a fixed right edge, every frame ends at the newest bar, one or two per frame.
    #[test]
    fn fixed_right_edge_keeps_streamed_bars_at_the_edge() {
        let ctx = egui::Context::default();
        let mut chart = chart(&[1.0], &[2.0]);
        let first = chart.bars(SeriesId::MAIN)[0].time;
        let day = |day: i64| Bar::new(first + Duration::days(day), 1.0, 2.0, 1.0, 2.0, 1.0);
        let mut options = chart.chart_options().clone();
        options.time_scale.fix_right_edge = true;
        chart.set_chart_options(options);
        frame(&ctx, &mut chart, 0.0, vec![]);
        let mut observed = vec![chart.get_time_scale_state().1];
        for (time, days) in [(0.1, 100..101), (0.2, 101..103), (0.3, 103..104)] {
            for index in days {
                chart.update(SeriesId::MAIN, day(index));
            }
            frame(&ctx, &mut chart, time, vec![]);
            observed.push(chart.get_time_scale_state().1);
        }
        assert_eq!(observed, [0.0; 4]);
    }

    /// Missing categories, historical insertions and a changed mean gap keep the same keys
    /// at the same pixels, including a domain supplied entirely by an added series.
    #[test]
    fn custom_keys_keep_a_scrolled_back_view_past_missing_categories() {
        use crate::scales::{CustomHorizontalScale, HorizontalScale, MaturityScale};
        use std::sync::Arc;

        let custom = Arc::new(CustomHorizontalScale::new(0..2000, |key| key.to_string()));
        let scales: [Arc<dyn HorizontalScale>; 3] = [
            custom,
            Arc::new(PriceHorizontalScale::default()),
            Arc::new(MaturityScale::default()),
        ];
        for scale in scales {
            for added_only in [false, true] {
                for (follow, offset) in [false, true].into_iter().flat_map(|follow| {
                    [Some(-20.0), Some(-30.0), Some(-50.0), None].map(|offset| (follow, offset))
                }) {
                    let ctx = egui::Context::default();
                    let mut chart = Chart::new(BarData::new());
                    chart.set_horizontal_scale(Some(scale.clone()));
                    let series = if added_only {
                        chart.add_series(crate::widget::SeriesOptions {
                            chart_type: crate::ChartType::Candles,
                            ..Default::default()
                        })
                    } else {
                        SeriesId::MAIN
                    };
                    let color = egui::Color32::from_rgb(177, 52, 210);
                    let bar = |key| {
                        let mut bar = Bar::from_value(key_time(key).unwrap(), 10.0);
                        bar.volume = 1.0;
                        bar.colors = Some(Box::new(crate::model::BarColors {
                            color: Some(color),
                            ..Default::default()
                        }));
                        bar
                    };
                    chart.set_data(series, (20..=80).map(|key| bar(key.into())).collect());
                    let mut options = chart.chart_options().clone();
                    options.time_scale.bar_spacing = 20.0;
                    options.time_scale.max_bar_spacing = 20.0;
                    options.time_scale.shift_visible_range_on_new_bar = follow;
                    chart.set_chart_options(options);
                    frame(&ctx, &mut chart, 0.0, vec![]);
                    // Half a slot of left whitespace must not become a full plot on refresh.
                    let offset = offset.unwrap_or(chart.state.time_scale().width() / 20.0 - 61.5);
                    chart.scroll_to_position(offset, false);
                    frame(&ctx, &mut chart, 0.1, vec![]);
                    let before = chart.visible_time_range().unwrap();
                    let x = chart.time_to_x(key_time(60.0).unwrap()).unwrap();
                    // The boundary lies half a key after the requested offset from key 80.
                    assert_eq!(before.to, key_time(80.5 + f64::from(offset)).unwrap());
                    let visible_key = (80.0 + f64::from(offset)).floor();
                    for (step, key) in [90.0, 85.0, 1000.0, 999.0, 10.0].into_iter().enumerate() {
                        if step == 2 || step == 3 {
                            let mut bars = chart.bars(series).to_vec();
                            if step == 3 {
                                bars.extend((81..1000).map(|key| bar(f64::from(key))));
                            } else {
                                bars.push(bar(key));
                            }
                            chart.set_data(series, bars);
                        } else {
                            chart.update(series, bar(key));
                        }
                        let painted = shapes(&ctx, &mut chart, 0.2 + step as f64 * 0.1, vec![]);
                        assert_eq!(chart.get_time_scale_state().0, 20.0);
                        let after = chart.visible_time_range().unwrap();
                        assert!(
                            (after.from - before.from).abs() < Duration::microseconds(100)
                                && (after.to - before.to).abs() < Duration::microseconds(100),
                            "added_only {added_only}, follow {follow}, key {key}: \
                             {before:?} became {after:?}"
                        );
                        let key_x = |key| chart.time_to_x(key_time(key).unwrap()).unwrap();
                        let plot = chart.get_rendered_price_rect();
                        assert!(
                            painted.iter().any(|shape| matches!(shape,
                            egui::Shape::Rect(rect) if rect.fill == color
                                && plot.contains(rect.rect.center())
                                && (rect.rect.center().x - key_x(visible_key)).abs() < 0.01)),
                            "visible key {visible_key} was culled after key {key}"
                        );
                        if !added_only && step == 2 {
                            let volume = volume_bodies(&painted, plot, &ctx);
                            assert!(!volume.is_empty(), "missing volume bars");
                            assert!(
                                volume.iter().all(|bar| bar.width() <= 16.001),
                                "volume bars changed their 20 * 0.8 width: {volume:?}"
                            );
                        }
                        assert_close(key_x(60.0).into(), x.into(), "retained key position");
                        assert_close(
                            (key_x(60.0) - key_x(59.0)).into(),
                            20.0,
                            "retained key spacing",
                        );
                        #[cfg(feature = "ui")]
                        if !added_only && step == 2 {
                            let saved = serde_json::to_string(&chart.snapshot().unwrap()).unwrap();
                            for data_first in [false, true] {
                                let mut restored = Chart::new(BarData::from_bars(if data_first {
                                    chart.bars(series).to_vec()
                                } else {
                                    Vec::new()
                                }));
                                restored.set_horizontal_scale(Some(scale.clone()));
                                restored
                                    .restore(&serde_json::from_str(&saved).unwrap())
                                    .unwrap();
                                if !data_first {
                                    restored.set_data(series, chart.bars(series).to_vec());
                                }
                                frame(&ctx, &mut restored, 0.5, vec![]);
                                let range = restored.visible_time_range().unwrap();
                                assert!(
                                    (range.from - before.from).abs() < Duration::microseconds(100)
                                );
                                assert!((range.to - before.to).abs() < Duration::microseconds(100));
                                assert_close(
                                    restored.time_to_x(key_time(60.0).unwrap()).unwrap().into(),
                                    x.into(),
                                    "restored key position",
                                );
                                // Older layouts expressed spacing in the current loaded mean gap.
                                let mut legacy: serde_json::Value =
                                    serde_json::from_str(&saved).unwrap();
                                legacy.as_object_mut().unwrap().remove("numeric_unit");
                                restored
                                    .restore(&serde_json::from_value(legacy).unwrap())
                                    .unwrap();
                                frame(&ctx, &mut restored, 0.5, vec![]);
                                let key_x =
                                    |key| restored.time_to_x(key_time(key).unwrap()).unwrap();
                                assert_close(
                                    (key_x(60.0) - key_x(59.0)).into(),
                                    20.0 / ((1000.0 - 20.0) / 63.0),
                                    "legacy mean-gap spacing",
                                );
                            }
                        }
                    }
                    let mut options = chart.chart_options().clone();
                    options.time_scale.right_offset_pixels = Some(60.0);
                    chart.set_chart_options(options);
                    chart.scroll_to_real_time(false);
                    frame(&ctx, &mut chart, 0.7, vec![]);
                    let live = chart.visible_time_range().unwrap();
                    chart.update(series, bar(1100.0));
                    frame(&ctx, &mut chart, 0.8, vec![]);
                    if follow {
                        let (spacing, offset) = chart.get_time_scale_state();
                        assert_close(
                            offset.into(),
                            f64::from(60.0 / spacing),
                            "live pixel margin",
                        );
                        let last_x = chart.time_to_x(key_time(1100.0).unwrap()).unwrap();
                        assert!(chart.get_rendered_price_rect().x_range().contains(last_x));
                    } else {
                        let after = chart.visible_time_range().unwrap();
                        assert!(
                            (after.from - live.from).abs() < Duration::microseconds(100)
                                && (after.to - live.to).abs() < Duration::microseconds(100)
                        );
                    }
                    let key_x = |key| {
                        chart
                            .index_to_x(chart.time_to_index(key_time(key).unwrap()).unwrap())
                            .unwrap()
                    };
                    let key = if follow { 1100.0 } else { 1000.0 };
                    assert_close(
                        (key_x(key) - key_x(key - 1.0)).into(),
                        20.0,
                        "live key spacing",
                    );
                }
            }
        }
    }

    /// Body widths follow the closest loaded keys, rather than a mean inflated by gaps, and
    /// volume bars the same gap, painted where they are selected, also where dense keys lie
    /// outside the view.
    #[test]
    fn custom_key_columns_of_neighbouring_categories_do_not_overlap() {
        use crate::model::{BarColors, ChartType};
        use crate::scales::{CustomHorizontalScale, HorizontalScale};
        use crate::theme::{Theme, apply_to_egui};
        use crate::widget::ChartElementId;
        use std::sync::Arc;

        let custom = Arc::new(CustomHorizontalScale::new(0..50, |key| key.to_string()));
        let scales: [Arc<dyn HorizontalScale>; 2] =
            [custom, Arc::new(PriceHorizontalScale::default())];
        let color = egui::Color32::from_rgb(177, 52, 210);
        // Keys, bar spacing, view, the closest gap between neighbouring keys, if it is the one
        // the bars take, and the second bar shown. Mean gap 3: 30 / 3 = 10 points per key. The
        // second view holds sparse keys while the dense ones lie to its left.
        let dense = &[0.0, 1.0, 6.0][..];
        let sparse = &[0.0, 1.0, 2.0, 3.0, 13.0, 23.0, 33.0, 43.0][..];
        let cases = [
            (dense, 30.0, None, Some(10.0), 1),
            (sparse, 60.0, Some(LogicalRange::new(4.5, 7.5)), None, 6),
        ];
        for (keys, bar_spacing, view, gap, shown) in cases {
            for theme in [Theme::light(), Theme::dark()] {
                for scale in &scales {
                    for (chart_type, added) in [ChartType::Columns, ChartType::Candles]
                        .into_iter()
                        .flat_map(|chart_type| [false, true].map(|added| (chart_type, added)))
                    {
                        let ctx = egui::Context::default();
                        apply_to_egui(&ctx, &theme);
                        let bars = keys
                            .iter()
                            .map(|&key| {
                                let mut bar =
                                    Bar::new(key_time(key).unwrap(), 10.0, 13.0, 9.0, 12.0, 1.0);
                                bar.colors = Some(Box::new(BarColors {
                                    color: Some(color),
                                    ..Default::default()
                                }));
                                bar
                            })
                            .collect();
                        let mut chart = Chart::new(BarData::from_bars(bars));
                        chart.config_mut().navigation_buttons =
                            crate::config::NavigationButtons::Never;
                        let series = if added {
                            let series = chart.add_series(crate::widget::SeriesOptions {
                                chart_type,
                                ..Default::default()
                            });
                            chart.set_data(series, chart.bars(SeriesId::MAIN).to_vec());
                            chart.set_main_series_visible(false);
                            series
                        } else {
                            SeriesId::MAIN
                        };
                        chart.set_horizontal_scale(Some(scale.clone()));
                        chart.set_chart_type(chart_type);
                        let mut options = chart.chart_options().clone();
                        options.time_scale.bar_spacing = bar_spacing;
                        chart.set_chart_options(options);
                        if let Some(view) = view {
                            assert!(chart.set_visible_logical_range(view));
                        }
                        let painted = shapes(&ctx, &mut chart, 0.0, vec![]);
                        let plot = chart.get_rendered_price_rect();
                        let mut bodies: Vec<_> = painted
                            .iter()
                            .filter_map(|shape| match shape {
                                egui::Shape::Rect(rect)
                                    if rect.fill == color && plot.contains(rect.rect.center()) =>
                                {
                                    Some(rect.rect)
                                }
                                _ => None,
                            })
                            .collect();
                        bodies.sort_by(|a, b| a.left().total_cmp(&b.left()));
                        assert_eq!(bodies.len(), 3, "{chart_type:?}");
                        if let Some(gap) = gap {
                            for body in &bodies {
                                assert_close(body.width().into(), gap * 0.6, "numeric body width");
                            }
                            assert_close(
                                (bodies[1].center().x - bodies[0].center().x).into(),
                                gap,
                                "neighbouring key gap",
                            );
                        }
                        assert!(bodies[0].right() < bodies[1].left(), "{bodies:?}");
                        // A click inside the second body, where a mean-gap body of the first would reach.
                        let mut clicks = vec![(
                            egui::pos2(bodies[1].left() + 1.5, bodies[1].top() + 1.0),
                            ChartElementId::Series(series),
                        )];
                        if !added {
                            let volume = volume_bodies(&painted, plot, &ctx);
                            assert!(!volume.is_empty(), "missing volume bars");
                            // 0.8 against the bodies' 0.6 of the same gap.
                            for bar in &volume {
                                assert_close(
                                    bar.width().into(),
                                    f64::from(bodies[1].width()) * 4.0 / 3.0,
                                    "numeric volume width",
                                );
                            }
                            let second = volume
                                .iter()
                                .find(|bar| (bar.center().x - bodies[1].center().x).abs() < 0.01)
                                .expect("second volume bar");
                            // Builds with studies paint volume as a study, others as the series.
                            let id = chart
                                .indicators()
                                .find(|(_, study)| study.is_volume())
                                .map_or(ChartElementId::Series(SeriesId::VOLUME), |(id, _)| {
                                    ChartElementId::Indicator(id)
                                });
                            // Just inside its right edge, past the tolerance band of the first.
                            clicks.push((
                                egui::pos2(second.right() - 1.0, second.bottom() - 1.0),
                                id,
                            ));
                        }
                        for (step, (pos, hit)) in clicks.into_iter().enumerate() {
                            let time = 0.1 + step as f64 * 0.1;
                            frame(&ctx, &mut chart, time, vec![egui::Event::PointerMoved(pos)]);
                            for pressed in [true, false] {
                                let button = egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Secondary,
                                    pressed,
                                    modifiers: Default::default(),
                                };
                                frame(&ctx, &mut chart, time + 0.05, vec![button]);
                            }
                            let target = chart.take_right_click();
                            assert!(
                                matches!(target, Some(crate::widget::RightClickTarget::Element {
                                id,
                                bar_idx,
                                ..
                            }) if id == hit && bar_idx == shown),
                                "{chart_type:?}, added {added}: {target:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// A view 30 bars back keeps its times when older, newer or both kinds of bars arrive in
    /// one replacement, with a fixed right edge or without one.
    #[test]
    fn bars_loaded_between_frames_keep_a_scrolled_back_view() {
        for fix_right_edge in [false, true] {
            for (older, newer) in [(5000, 0), (0, 3000), (5000, 3000)] {
                let ctx = egui::Context::default();
                let mut chart = chart(&[1.0], &[2.0]);
                let bars = chart.bars(SeriesId::MAIN).to_vec();
                let (first, last) = (bars[0].time, bars[99].time);
                let flat = |time| Bar::new(time, 1.5, 1.5, 1.5, 1.5, 1.0);
                let mut options = chart.chart_options().clone();
                options.time_scale.fix_right_edge = fix_right_edge;
                options.time_scale.bar_spacing = 20.0;
                chart.set_chart_options(options);
                frame(&ctx, &mut chart, 0.0, vec![]);
                chart.scroll_to_position(-30.0, false);
                frame(&ctx, &mut chart, 0.1, vec![]);
                let before = chart.visible_time_range().unwrap();
                let all = (1..=older)
                    .rev()
                    .map(|day| flat(first - Duration::days(day)))
                    .chain(bars)
                    .chain((1..=newer).map(|day| flat(last + Duration::days(day))));
                chart.set_data(SeriesId::MAIN, all.collect());
                frame(&ctx, &mut chart, 0.2, vec![]);
                // The logical range is narrowed to f32, which rounds below a second here.
                let after = chart.visible_time_range().unwrap();
                assert!(
                    (after.from - before.from).abs() < Duration::seconds(1)
                        && (after.to - before.to).abs() < Duration::seconds(1),
                    "{older} older, {newer} newer, fix_right_edge {fix_right_edge}: \
                     {before:?} became {after:?}"
                );
            }
        }
    }
}
