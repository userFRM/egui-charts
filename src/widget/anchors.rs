//! Time anchors behind editable chart coordinates.

use super::Chart;
use crate::drawings::persistence::{
    DrawingStorage, LoadError, SaveError, SkipReason, SkippedDrawing, StoredCoord, StoredDrawing,
    drawing_to_stored_with, stored_to_drawing_with,
};
use crate::drawings::{ChartPoint, Drawing, DrawingManager};
use crate::model::{index_at_with_timeframe, time_at_with_timeframe};

impl Chart {
    /// UTC time behind a drawing anchor, retaining fractional and repeated-time positions.
    /// Uses the current rendered bars when its index was edited.
    pub fn drawing_point_time(&self, point: &ChartPoint) -> Option<chrono::DateTime<chrono::Utc>> {
        point
            .time_anchor
            .filter(|(_, index)| *index == point.bar_idx)
            .map(|(time, _)| time)
            .or_else(|| self.index_to_time(point.bar_idx as f64))
    }

    /// Map a UTC time and price into drawing coordinates, including times outside loaded bars.
    /// Returns `None` without displayed bars or for a non-finite price or projected index.
    pub fn drawing_point_at(
        &self,
        time: chrono::DateTime<chrono::Utc>,
        price: f64,
    ) -> Option<ChartPoint> {
        let index = self.time_to_index(time)? as f32;
        if !index.is_finite() || !price.is_finite() {
            return None;
        }
        let mut point = ChartPoint::new(index, price);
        point.time_anchor = Some((time, index));
        Some(point)
    }

    /// Gives the drawing manager the indices this chart can date, as saving needs for anchors
    /// without their restored time. Recomputes only when the bars, interval or zone change.
    pub(super) fn map_drawing_bars(&mut self) {
        let timeframe = self.calendar_timeframe();
        let timezone = self.calendar_timezone();
        let bars = self.state.shown();
        let key = (
            bars.len(),
            self.state.revision(),
            bars.first().map(|bar| bar.time),
            bars.last().map(|bar| bar.time),
            timeframe,
            timezone.clone(),
        );
        if self.drawings.mapped_key.as_ref() == Some(&key) {
            return;
        }
        self.drawings.mapped_bars = (!bars.is_empty()).then(|| {
            crate::drawings::validation::mapped_bars(bars.len() - 1, |index| {
                time_at_with_timeframe(bars, index, timeframe, timezone.as_ref()).is_some()
            })
        });
        self.drawings.mapped_key = Some(key);
    }

    /// Captures edited indices before the bars or the rendered element sequence change.
    pub(super) fn anchor_drawing_points(&mut self) {
        let bars = self.state.shown();
        let timeframe = self.calendar_timeframe();
        let timezone = self.calendar_timezone();
        let mut anchor = |point: &mut ChartPoint| {
            if point
                .time_anchor
                .is_none_or(|(_, projected)| projected != point.bar_idx)
            {
                point.time_anchor = time_at_with_timeframe(
                    bars,
                    point.bar_idx as f64,
                    timeframe,
                    timezone.as_ref(),
                )
                .map(|time| (time, point.bar_idx));
            }
        };
        self.drawings.visit_chart_points(&mut anchor);
        self.history.visit_chart_points(&mut anchor);
    }

    /// Projects retained timestamps against the current rendered bars, including whitespace.
    pub(super) fn project_drawing_points(&mut self) {
        let bars = self.state.shown();
        let timeframe = self.calendar_timeframe();
        let timezone = self.calendar_timezone();
        let state = &self.state;
        let chart_type = self.chart_type;
        let params = &self.chart_type_params;
        let older_bars_drawn = self.older_bars_drawn;
        let mut project = |point: &mut ChartPoint| {
            if let Some((time, _)) = point.time_anchor {
                let index = crate::chart::rendering::candles::price_based::element_index_at(
                    state,
                    chart_type,
                    params,
                    older_bars_drawn,
                    time,
                )
                .map(|index| index as f64)
                .or_else(|| index_at_with_timeframe(bars, time, timeframe, timezone.as_ref()));
                if let Some(index) = index {
                    // Keep the rank of an anchor already on one of several equal-time elements.
                    if time_at_with_timeframe(
                        bars,
                        point.bar_idx as f64,
                        timeframe,
                        timezone.as_ref(),
                    ) != Some(time)
                    {
                        point.bar_idx = index as f32;
                        point.time_anchor = Some((time, point.bar_idx));
                    }
                }
            }
        };
        self.drawings.visit_chart_points(&mut project);
        self.history.visit_chart_points(&mut project);
    }

    /// Exports the current symbol's drawings with timestamps, using the chart's own mapping.
    /// Between bars time is interpolated; outside them the known timeframe duration or most
    /// common positive spacing among the outermost 16 bars is extended (shorter spacing breaks
    /// ties, one second if none), retaining repeated-edge ranks. Known month and year intervals
    /// step by calendar months in the display time zone. Numeric and custom axes use key
    /// spacing regardless of the chart timeframe. Empty charts export retained
    /// anchors; an index with no loaded mapping returns an error rather than clamping or
    /// inventing time. The document names this chart as its writer in
    /// [`DrawingStorage::saved_by`].
    pub fn save_drawings(&self) -> Result<DrawingStorage, SaveError> {
        self.store_drawings(
            self.symbol(),
            self.drawings
                .drawings
                .iter()
                .filter(|drawing| drawing.saveable),
        )
    }

    pub(super) fn store_drawings<'a>(
        &self,
        symbol: &str,
        drawings: impl IntoIterator<Item = &'a Drawing>,
    ) -> Result<DrawingStorage, SaveError> {
        let mut storage = DrawingStorage::new(symbol);
        storage.timeframe = self
            .timeframe()
            .map(|timeframe| timeframe.as_str().into_owned());
        storage.saved_by = Some(self.data_table_identity);
        let manager = if symbol == self.symbol() {
            Some(&self.drawings)
        } else {
            self.symbol_drawings.get(symbol).map(|(manager, _)| manager)
        };
        for drawing in drawings {
            for (at, point) in drawing.chart_points.iter().enumerate() {
                if point
                    .time_anchor
                    .is_none_or(|(_, index)| index != point.bar_idx)
                    && self.index_to_time(point.bar_idx as f64).is_none()
                {
                    return Err(SaveError::UnmappedAnchor {
                        id: drawing
                            .stored_id
                            .clone()
                            .unwrap_or_else(|| drawing.id.to_string()),
                        point: at,
                    });
                }
            }
            let mut stored = drawing_to_stored_with(drawing, |index, price| {
                StoredCoord::from_time(
                    self.index_to_time(index as f64).expect("validated anchor"),
                    price,
                )
            });
            self.set_record_pane(symbol, drawing, manager, &mut stored);
            storage.add_drawing(stored);
        }
        // Validate all settings too, before a host replaces its last good save.
        storage.to_json()?;
        Ok(storage)
    }

    /// Replaces the current symbol's drawings from a saved file, clears chart undo history
    /// and reports skipped records.
    /// Rejects a different symbol or an unreadable file without changing the current drawings,
    /// with a [`LoadError`] that tells a file from a newer release
    /// ([`LoadError::UnsupportedVersion`]) from damaged data; each skipped record carries its
    /// [`SkipReason`].
    /// Can run before history arrives: timestamp anchors are projected when bars load.
    /// Restored drawings do not queue writes or enter undo history. Screen coordinates follow
    /// on the next frame. Account, filesystem and cloud storage remain the host's responsibility.
    pub fn load_drawings(&mut self, json: &str) -> Result<Vec<SkippedDrawing>, LoadError> {
        let skipped = self.load_drawings_remapped(json, false)?;
        self.drawing_resets += 1;
        Ok(skipped)
    }

    /// [`Self::load_drawings`]; with `remap`, a drawing whose study was replaced when a snapshot
    /// was restored takes the replacement before its stored pane is matched, since a study's
    /// input naming another study as its source holds that study's local id. Pass `remap` only
    /// for drawings whose study ids are those of the chart that took that snapshot.
    pub(super) fn load_drawings_remapped(
        &mut self,
        json: &str,
        remap: bool,
    ) -> Result<Vec<SkippedDrawing>, LoadError> {
        let (storage, skipped) = self.parse_drawing_file(json)?;
        let own_snapshot = remap
            && self.keeps_stored_drawings()
            && self.restored_from == Some(self.data_table_identity)
            && storage.saved_by == self.restored_from;
        let skipped = self.apply_drawing_file(&storage, skipped, remap, own_snapshot);
        self.remember_read_panes(&storage);
        Ok(skipped)
    }

    pub(super) fn parse_drawing_file(
        &self,
        json: &str,
    ) -> Result<(DrawingStorage, Vec<SkippedDrawing>), LoadError> {
        let (storage, skipped) = DrawingStorage::from_json(json)?;
        if storage.symbol != self.symbol() {
            return Err(LoadError::OtherSymbol);
        }
        Ok((storage, skipped))
    }

    pub(super) fn apply_drawing_file(
        &mut self,
        storage: &DrawingStorage,
        mut skipped: Vec<SkippedDrawing>,
        remap: bool,
        keep_snapshot_links: bool,
    ) -> Vec<SkippedDrawing> {
        let drawings = storage
            .drawings()
            .iter()
            .map(|stored| self.restored_drawing(stored, remap))
            .collect();
        // The n-th loaded drawing is the n-th entry of the file that was not skipped.
        let read: Vec<usize> = (0..)
            .filter(|index| skipped.iter().all(|s| s.index != *index))
            .take(storage.drawings().len())
            .collect();
        for (at, error) in self.replace_drawings(drawings, keep_snapshot_links) {
            skipped.push(SkippedDrawing {
                index: read[at],
                id: Some(storage.drawings()[at].id.clone()),
                error: SkipReason::Invalid(serde::de::Error::custom(error)),
            });
        }
        skipped.sort_by_key(|skipped| skipped.index);
        skipped
    }

    /// Replaces the drawings with `drawings`, in their order, keeping the drawing tools, options
    /// and defaults and the studies removed while shared drawings were hidden, and clears undo
    /// history. Returns the position in `drawings` and the reason of each drawing the manager
    /// refused, which it leaves out.
    pub(super) fn replace_drawings(
        &mut self,
        drawings: Vec<Drawing>,
        keep_snapshot_links: bool,
    ) -> Vec<(usize, &'static str)> {
        self.flush_change_events();
        let mut manager = DrawingManager::new();
        manager.set_sync_enabled(self.drawings.sync_enabled);
        manager.registry = self.drawings.registry.clone();
        manager.options = self.drawings.options.clone();
        manager.tool_defaults = self.drawings.tool_defaults.clone();
        manager.custom_tool_defaults = self.drawings.custom_tool_defaults.clone();
        manager.active_tool = self.drawings.active_tool;
        if let Some(id) = self.drawings.active_custom_tool() {
            let _ = manager.set_custom_tool(id);
        }
        manager.stay_in_drawing_mode = self.drawings.stay_in_drawing_mode;
        manager.eraser_mode = self.drawings.eraser_mode;
        manager.set_hidden(self.drawings.is_hidden());
        manager.shared_filter = self.drawings.shared_filter;
        manager.set_locked(self.drawings.is_locked());
        manager.curr_timeframe = self.drawings.curr_timeframe.clone();
        // The studies removed while shared drawings were hidden stay removed on this chart.
        manager.removed_owners = std::mem::take(&mut self.drawings.removed_owners);
        manager.removed_panes = std::mem::take(&mut self.drawings.removed_panes);
        let refused = drawings
            .into_iter()
            .enumerate()
            .filter_map(|(at, drawing)| Some((at, manager.add_synced_drawing(drawing).err()?)))
            .collect();
        manager.events.clear();
        manager.events_dropped = 0;
        if keep_snapshot_links {
            manager.keep_snapshot_links(&self.drawings);
        }
        self.drawings = manager;
        self.history.clear();
        refused
    }

    /// `stored` as a drawing of this chart: anchors at the bars of their times, exact once bars
    /// load, and in the pane of its study when the chart shows that study, else in the price pane.
    /// With `remap`, see [`Self::load_drawings_remapped`].
    pub(super) fn restored_drawing(&self, stored: &StoredDrawing, remap: bool) -> Drawing {
        let mut drawing = stored_to_drawing_with(
            stored,
            |point| {
                point
                    .time()
                    .and_then(|time| self.time_to_index(time))
                    .unwrap_or(0.0) as f32
            },
            0,
        );
        if let Some(id) = drawing
            .pane
            .filter(|_| remap)
            .and_then(|pane| self.restored_studies.get(&pane))
        {
            drawing.pane = Some(*id);
        } else if let Some(pane) = &stored.pane {
            drawing.pane = self.stored_pane_owner(pane);
        }
        drawing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawings::{Drawing, DrawingToolType};
    use crate::model::{Bar, BarData};
    use crate::widget::SeriesId;
    use chrono::{TimeZone, Utc};

    #[test]
    fn custom_key_drawing_anchors_ignore_the_timeframe() {
        use crate::model::Timeframe;
        use chrono::Duration;

        let date = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap();
        let hourly = [
            (4, 9, 30),
            (4, 10, 0),
            (4, 11, 0),
            (4, 12, 0),
            (4, 13, 0),
            (4, 14, 0),
            (4, 15, 0),
            (5, 9, 30),
            (5, 10, 0),
            (5, 11, 0),
        ]
        .map(|(day, hour, minute)| Utc.with_ymd_and_hms(2024, 3, day, hour, minute, 0).unwrap())
        .to_vec();
        let bar = |time| Bar::new(time, 10.0, 12.0, 9.0, 11.0, 1.0);
        for ((times, timeframe, timezone, expected_left, expected_right, next), custom) in [
            // Thursday, Friday, Monday: the weekend cannot turn one slot into three days.
            (
                vec![date(2024, 2, 8), date(2024, 2, 9), date(2024, 2, 12)],
                None,
                "UTC",
                date(2024, 2, 7),
                date(2024, 2, 13),
                date(2024, 2, 13),
            ),
            // Friday, Monday, Tuesday: the same rule applies to prepended history.
            (
                vec![date(2024, 2, 2), date(2024, 2, 5), date(2024, 2, 6)],
                None,
                "UTC",
                date(2024, 2, 1),
                date(2024, 2, 7),
                date(2024, 2, 7),
            ),
            (
                vec![
                    date(2024, 1, 2) + Duration::minutes(1258),
                    date(2024, 1, 2) + Duration::minutes(1259),
                    date(2024, 1, 3) + Duration::minutes(870),
                ],
                Some(Timeframe::Min1),
                "UTC",
                date(2024, 1, 2) + Duration::minutes(1257),
                date(2024, 1, 3) + Duration::minutes(871),
                date(2024, 1, 3) + Duration::minutes(871),
            ),
            (
                vec![date(2024, 2, 1), date(2024, 3, 1), date(2024, 4, 1)],
                Some(Timeframe::Month1),
                "UTC",
                date(2024, 1, 1),
                date(2024, 5, 1),
                date(2024, 5, 1),
            ),
            (
                vec![date(2024, 7, 1), date(2024, 10, 1), date(2025, 1, 1)],
                Some("3month".parse().unwrap()),
                "UTC",
                date(2024, 4, 1),
                date(2025, 4, 1),
                date(2025, 4, 1),
            ),
            (
                vec![date(2023, 12, 31), date(2024, 1, 31), date(2024, 2, 29)],
                Some(Timeframe::Month1),
                "UTC",
                date(2023, 11, 30),
                date(2024, 3, 31),
                date(2024, 3, 31),
            ),
            (
                vec![date(2023, 1, 1), date(2024, 1, 1), date(2025, 1, 1)],
                Some("12month".parse().unwrap()),
                "UTC",
                date(2022, 1, 1),
                date(2026, 1, 1),
                date(2026, 1, 1),
            ),
            // Local month starts follow the clock change in November.
            #[cfg(feature = "timezones")]
            (
                vec![
                    date(2024, 9, 1) + Duration::hours(4),
                    date(2024, 10, 1) + Duration::hours(4),
                    date(2024, 11, 1) + Duration::hours(4),
                ],
                Some(Timeframe::Month1),
                "America/New_York",
                date(2024, 8, 1) + Duration::hours(4),
                date(2024, 12, 1) + Duration::hours(5),
                date(2024, 12, 1) + Duration::hours(5),
            ),
            // Months keyed at UTC midnight stay at UTC midnight across the clock change.
            #[cfg(feature = "timezones")]
            (
                vec![date(2024, 1, 1), date(2024, 2, 1), date(2024, 3, 1)],
                Some(Timeframe::Month1),
                "America/New_York",
                date(2023, 12, 1),
                date(2024, 4, 1),
                date(2024, 4, 1),
            ),
            // The half-hour opening bar as the last bar keeps the slots on the hourly grid.
            (
                hourly[..8].to_vec(),
                Some(Timeframe::Hour1),
                "UTC",
                Utc.with_ymd_and_hms(2024, 3, 4, 9, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 10, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 10, 0, 0).unwrap(),
            ),
            (
                hourly[..8].to_vec(),
                None,
                "UTC",
                Utc.with_ymd_and_hms(2024, 3, 4, 9, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 10, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 10, 0, 0).unwrap(),
            ),
            // Clock-aligned hours keep the half-hour opening bar out of the step.
            (
                hourly.clone(),
                Some(Timeframe::Hour1),
                "UTC",
                Utc.with_ymd_and_hms(2024, 3, 4, 9, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 12, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 12, 0, 0).unwrap(),
            ),
            (
                hourly,
                None,
                "UTC",
                Utc.with_ymd_and_hms(2024, 3, 4, 9, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 12, 0, 0).unwrap(),
                Utc.with_ymd_and_hms(2024, 3, 5, 12, 0, 0).unwrap(),
            ),
            // A holiday shifts the weekly keys without changing the known duration.
            (
                vec![date(2024, 1, 8), date(2024, 1, 16), date(2024, 1, 22)],
                Some(Timeframe::Week1),
                "UTC",
                date(2024, 1, 1),
                date(2024, 1, 29),
                date(2024, 1, 29),
            ),
            // Quarter-second bars keep their milliseconds on both sides.
            (
                [0, 250, 500]
                    .map(|ms| date(2024, 3, 4) + Duration::milliseconds(ms))
                    .to_vec(),
                Some(Timeframe::Ms250),
                "UTC",
                date(2024, 3, 4) - Duration::milliseconds(250),
                date(2024, 3, 4) + Duration::milliseconds(750),
                date(2024, 3, 4) + Duration::milliseconds(750),
            ),
        ]
        .into_iter()
        .map(|row| (row, false))
        // Custom ranks remain one second apart under any displayed calendar interval.
        .chain(
            [None, Some(Timeframe::Day1), Some(Timeframe::Month1)].map(|timeframe| {
                let key = |rank| Utc.timestamp_opt(rank, 0).unwrap();
                (
                    (
                        (0..3).map(key).collect(),
                        timeframe,
                        "UTC",
                        key(-1),
                        key(4),
                        key(3),
                    ),
                    true,
                )
            }),
        ) {
            let last = times.len() - 1;
            let right_index = (last + if custom { 2 } else { 1 }) as f32;
            let mut chart = Chart::new(BarData::from_bars(times.into_iter().map(bar).collect()));
            if custom {
                chart.set_horizontal_scale(Some(std::sync::Arc::new(
                    crate::scales::CustomHorizontalScale::new(0..6_u8, |key| key.to_string()),
                )));
            }
            if let Some(timeframe) = timeframe {
                chart.set_timeframe(timeframe);
            }
            chart.chart_options.time_scale.timezone =
                crate::scales::TimezoneMode::Timezone(timezone.parse().unwrap());
            let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
            drawing.chart_points = vec![
                ChartPoint::new(-1.0, 10.0),
                ChartPoint::new(right_index, 11.0),
            ];
            drawing.completed = true;
            chart.drawings_mut().drawings.push(drawing);
            for (index, expected) in [(right_index, expected_right), (-1.0, expected_left)] {
                assert_eq!(
                    chart.drawing_point_time(&ChartPoint::new(index, 10.0)),
                    Some(expected),
                    "{timeframe:?}"
                );
                assert_eq!(
                    chart.drawing_point_at(expected, 10.0).unwrap().bar_idx,
                    index
                );
                assert_eq!(chart.index_to_time(index as f64), Some(expected));
            }
            for (index, left, right) in [
                (-0.5, expected_left, chart.state.shown()[0].time),
                (
                    (last as f64 + f64::from(right_index)) / 2.0,
                    chart.state.shown()[last].time,
                    expected_right,
                ),
            ] {
                let midpoint = left + (right - left) / 2;
                assert_eq!(chart.index_to_time(index), Some(midpoint));
                assert_eq!(chart.time_to_index(midpoint), Some(index));
            }
            // The label keys must agree on both sides even if only the final bar is visible.
            let ctx = egui::Context::default();
            let painter =
                egui::Painter::new(ctx, egui::LayerId::background(), egui::Rect::EVERYTHING);
            // 20 slots of 100 points reach before the first bar of every series here.
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2000.0, 300.0));
            let price = crate::scales::PriceMap::new(
                crate::scales::PriceTransform::default(),
                crate::scales::PriceRange::new(9.0, 12.0),
                0.0,
                300.0,
                false,
            );
            for start in [0, last].into_iter().filter(|_| !custom) {
                let coords = crate::chart::rendering::ChartMapping::new(
                    rect, 100.0, start, last, 5.0, price,
                );
                let (_, keys, axis) = crate::chart::rendering::time_axis_marks(
                    &crate::chart::rendering::RenderContext::new(&painter, rect),
                    &chart.state.shown()[start..],
                    &coords,
                    &chart.build_time_formatter(),
                    &chart.chart_options.time_scale,
                    Chart::calendar_zone(chart.label_timezone(|| chart.time_label_seconds()))
                        .as_ref(),
                    |index| chart.index_to_time(index),
                );
                // Key indices are shifted by the slots the keys reach before the first bar.
                let shift = (axis.base_idx - coords.base_idx) as f32;
                for (index, expected) in [(-1.0, expected_left), (right_index, expected_right)] {
                    assert_eq!(
                        keys.iter()
                            .find(|(_, key)| *key as f32 - shift == index)
                            .map(|(time, _)| *time),
                        Some(expected),
                        "{timeframe:?}, key {index}"
                    );
                }
            }
            chart.update(SeriesId::MAIN, bar(next));
            assert_eq!(
                chart.drawings().drawings[0].chart_points[1].bar_idx,
                right_index,
                "custom={custom}, {timeframe:?}, before save/load"
            );
            assert_eq!(
                chart.drawing_points(7).unwrap()[1].0,
                expected_right,
                "custom={custom}, {timeframe:?}"
            );
            let saved = chart.save_drawings().unwrap().to_json().unwrap();
            chart.load_drawings(&saved).unwrap();
            assert_eq!(
                chart.drawings().drawings[0].chart_points[1].bar_idx,
                right_index
            );
            let mut extended = vec![bar(expected_left)];
            extended.extend_from_slice(&chart.state.data().bars);
            chart.set_data(SeriesId::MAIN, extended);
            assert_eq!(chart.drawings().drawings[0].chart_points[0].bar_idx, 0.0);
            assert_eq!(
                chart.drawings().drawings[0].chart_points[1].bar_idx,
                right_index + 1.0
            );
        }
    }

    /// Millisecond JSON fields must not collapse execution bars one nanosecond apart.
    #[test]
    fn drawing_storage_preserves_submillisecond_anchors() {
        for start in [
            Utc.timestamp_opt(1_704_067_200, 0).unwrap(),
            Utc.timestamp_opt(-1, 999_999_999).unwrap(),
        ] {
            let bars = crate::data::aggregate_trades(
                &(0..3)
                    .map(|id| crate::model::Tick::new(start, 10.0, 1.0, None).with_id(id))
                    .collect::<Vec<_>>(),
                "1t".parse::<crate::model::Timeframe>().unwrap(),
            )
            .unwrap();
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
            drawing.chart_points = vec![ChartPoint::new(1.0, 10.0), ChartPoint::new(2.0, 11.0)];
            drawing.completed = true;
            chart.drawings_mut().drawings.push(drawing);
            let saved = chart.save_drawings().unwrap().to_json().unwrap();
            chart.load_drawings(&saved).unwrap();
            assert_eq!(
                chart.drawings().drawings[0]
                    .chart_points
                    .iter()
                    .map(|p| p.bar_idx)
                    .collect::<Vec<_>>(),
                [1.0, 2.0]
            );
            assert_eq!(
                chart.drawing_point_time(&chart.drawings().drawings[0].chart_points[1]),
                Some(start + chrono::Duration::nanoseconds(2))
            );
            let id = chart.drawings().drawings[0].id;
            chart.drawings_mut().select(id);
            let copied = chart.copy_selected_drawings().unwrap().unwrap();
            chart.paste_drawings(&copied).unwrap();
            assert_eq!(
                chart
                    .drawings()
                    .drawings
                    .last()
                    .unwrap()
                    .chart_points
                    .iter()
                    .map(|point| point.bar_idx)
                    .collect::<Vec<_>>(),
                [4.0, 5.0]
            );
            assert!(chart.undo());
            // Retained anchors also survive a save while history is absent.
            chart.set_data(SeriesId::MAIN, Vec::new());
            let saved = chart.save_drawings().unwrap().to_json().unwrap();
            chart.load_drawings(&saved).unwrap();
            chart.set_data(SeriesId::MAIN, bars);
            assert_eq!(
                chart.drawings().drawings[0]
                    .chart_points
                    .iter()
                    .map(|p| p.bar_idx)
                    .collect::<Vec<_>>(),
                [1.0, 2.0]
            );
        }
    }

    #[test]
    fn saved_drawings_restore_before_bars_and_report_skipped_records() {
        let bars = || {
            [0, 60, 180]
                .map(|seconds| {
                    Bar::new(
                        Utc.timestamp_opt(seconds, 0).unwrap(),
                        10.0,
                        11.0,
                        9.0,
                        10.0,
                        1.0,
                    )
                })
                .to_vec()
        };
        let mut chart = Chart::new(BarData::from_bars(bars()));
        chart.set_symbol("A");
        let mut drawing = Drawing::new(7, DrawingToolType::TrendLine);
        drawing.chart_points = [-0.5, 1.5, 3.5]
            .map(|index| ChartPoint::new(index, 10.0))
            .to_vec();
        drawing.completed = true;
        chart.drawings_mut().drawings.push(drawing);
        let saved = chart.save_drawings().unwrap();
        chart.drawings_mut().select(7);
        let mut unrelated = chart.drawings().drawings[0].clone();
        unrelated.id = 8;
        unrelated.font_size = f32::NAN;
        chart.drawings_mut().drawings.push(unrelated);
        assert!(chart.save_drawings().is_err());
        let copied = chart.copy_selected_drawings().unwrap().unwrap();
        chart.drawings_mut().drawings.pop();
        chart.paste_drawings(&copied).unwrap();
        assert_eq!(chart.drawings().drawings.len(), 2);
        assert!(chart.undo());
        assert_eq!(chart.drawings().drawings.len(), 1);
        // -0.5 * 60 = -30 s; 60 + 0.5 * 120 = 120 s; 180 + 1.5 * 60 = 270 s.
        assert_eq!(
            saved.drawings[0]
                .points
                .iter()
                .map(|p| p.ts_ms)
                .collect::<Vec<_>>(),
            [-30_000, 120_000, 270_000]
        );
        let mut json = serde_json::to_value(&saved).unwrap();
        let valid = json["drawings"][0].clone();
        let mut bad_time = valid.clone();
        bad_time["id"] = "bad-time".into();
        bad_time["points"][0]["ts_ms"] = i64::MAX.into();
        json["drawings"]
            .as_array_mut()
            .unwrap()
            .extend([serde_json::json!({"id": "broken"}), bad_time]);
        let mut restored = Chart::new(BarData::new());
        restored.set_symbol("A");
        restored.drawings_mut().stay_in_drawing_mode = true;
        restored.drawings_mut().eraser_mode = true;
        restored.drawings_mut().set_hidden(true);
        restored.drawings_mut().set_locked(true);
        let skipped = restored.load_drawings(&json.to_string()).unwrap();
        assert_eq!(skipped.iter().map(|s| s.index).collect::<Vec<_>>(), [1, 2]);
        assert!(restored.drawings().pending_sync.lock().unwrap().is_empty());
        assert!(!restored.can_undo());
        assert!(restored.drawings().stay_in_drawing_mode);
        assert!(restored.drawings().eraser_mode);
        assert!(restored.drawings().is_hidden());
        assert!(restored.drawings().is_locked());
        // Timestamp-only drawings can be saved while history is still pending.
        assert_eq!(
            serde_json::to_value(&restored.save_drawings().unwrap().drawings[0].points).unwrap(),
            serde_json::to_value(&saved.drawings[0].points).unwrap()
        );
        restored.set_data(SeriesId::MAIN, bars());
        assert_eq!(
            restored.drawings().drawings[0].chart_points,
            chart.drawings().drawings[0].chart_points
        );
        json["symbol"] = "B".into();
        assert!(matches!(
            restored.load_drawings(&json.to_string()),
            Err(LoadError::OtherSymbol)
        ));
        assert_eq!(restored.drawings().drawings.len(), 1);
        let mut empty = Chart::new(BarData::new());
        empty.drawings_mut().drawings = chart.drawings().drawings.clone();
        assert!(empty.save_drawings().is_err());
    }

    /// A paste refuses other text, drawings that could not all be read and a chart without
    /// bars to place them, each with its own reason, before changing any drawing.
    #[test]
    fn a_refused_paste_reports_why() {
        use crate::drawings::persistence::{LoadError, SkipReason};
        use crate::widget::test_frames;
        let mut source = test_frames::chart(&[100.0], &[110.0]);
        source.set_symbol("A");
        let mut line = Drawing::new(0, DrawingToolType::TrendLine);
        line.chart_points = vec![ChartPoint::new(1.0, 105.0), ChartPoint::new(2.0, 106.0)];
        let id = source.drawings_mut().add_drawing(line).unwrap();
        source.drawings_mut().select(id);
        let copied = source.copy_selected_drawings().unwrap().unwrap();
        let newer = copied.replace("\"TrendLine\"", "\"NewerTool\"");
        type Refused = fn(&LoadError) -> bool;
        let cases: [(&str, &str, bool, Refused); 3] = [
            ("hello", "A", true, |e| matches!(e, LoadError::NotClipboard)),
            (&newer, "A", true, |e| {
                matches!(e, LoadError::Skipped(s) if s.len() == 1
                    && matches!(&s[0].error, SkipReason::UnknownTool(t) if t.input == "NewerTool"))
            }),
            (&copied, "A", false, |e| {
                matches!(e, LoadError::NeedsHistory)
            }),
        ];
        for (text, symbol, bars, refused) in cases {
            let mut target = if bars {
                test_frames::chart(&[100.0], &[110.0])
            } else {
                Chart::new(BarData::new())
            };
            target.set_symbol(symbol);
            let error = target.paste_drawings(text).unwrap_err();
            assert!(refused(&error), "{symbol}: {error:?}");
            assert!(target.drawings().drawings.is_empty(), "{error}");
        }
    }

    /// A drawing stored in a study pane opens in that pane after a later release changes the
    /// study's inputs. Inputs renamed since, such as the RSI average's `ma_type` and `ma_length`,
    /// are read as a study template reads them; then an input the record does not list must hold
    /// the default its study declares. A different value puts the drawing in the price pane, and
    /// a host study under a built-in's name, which never had the renamed inputs, is matched as
    /// stored. An SMI record with equal `smooth1` and `smooth2`, as written before an equal pair
    /// shared one input, matches the SMI that lists them as `smoothing`. A study restored under
    /// host defaults that set the missing input for new studies matches too. A Knoxville record
    /// from before the window rule, with pivot sides, matches the study without them. A Doji
    /// record from before the patterns without a trend condition dropped the trend rule matches
    /// the Doji without it. An ADX record from before the smoothing had an input matches the ADX
    /// whose smoothing equals its period. A Knoxville record stored while the study offered
    /// Symbol and Interval matches the Knoxville that offers neither. A Trading Sessions record
    /// from before session hours were times of day matches the study that reports them so.
    /// A Multi MA record from before its number of averages had an input matches the Multi MA
    /// of four averages restored from it, even with a six-average pane before it, and never
    /// selects a six-average pane alone. Loading, pasting and linked panes agree.
    #[cfg(feature = "studies")]
    #[test]
    fn stored_pane_survives_a_new_study_input() {
        use crate::studies::{
            ADX, ConfiguredStudy, CustomIndicator, Indicator, IndicatorFactory, IndicatorValue,
            InputValue, KlingerMethod, KlingerOscillator, KnoxvilleDivergence, RSI,
            StochasticMomentumIndex, StudyTemplate, TradingSessions,
        };
        let bars = [0, 60, 180]
            .map(|s| Bar::new(Utc.timestamp_opt(s, 0).unwrap(), 10.0, 11.0, 9.0, 10.0, 1.0))
            .to_vec();
        type Study = fn() -> Box<dyn Indicator>;
        let rsi: Study = || Box::new(RSI::new(14));
        let host: Study = || {
            Box::new(
                CustomIndicator::new("RSI", |bars: &[Bar]| {
                    vec![IndicatorValue::Single(50.0); bars.len()]
                })
                .with_overlay(false),
            )
        };
        let four: Study = || {
            // Restored from a save with four averages, moved into its own pane.
            let mut averages = crate::studies::MultipleMA::new();
            averages
                .set_input("average_count", InputValue::Length(4))
                .unwrap();
            let mut study = ConfiguredStudy::new(Box::new(averages));
            study.set_overlay(false);
            Box::new(study)
        };
        let double: Study = || {
            let mut study = ConfiguredStudy::new(Box::new(crate::studies::DoubleMA::default()));
            study.set_input("method", InputValue::Choice(1)).unwrap();
            study.set_overlay(false);
            Box::new(study)
        };
        let klinger: Study =
            || Box::new(KlingerOscillator::new().with_method(KlingerMethod::VolumeForce));
        let smi: Study = || Box::new(StochasticMomentumIndex::new(10, 3, 3, 10));
        let adx: Study = || Box::new(ADX::new(20));
        let knoxville: Study = || {
            // Layouts saved before the window rule keep the study in its own pane.
            let mut study = ConfiguredStudy::new(Box::new(KnoxvilleDivergence::default()));
            study.set_overlay(false);
            Box::new(study)
        };
        let doji: Study = || {
            // In a pane of its own, where drawings are stored with its inputs.
            let mut study = ConfiguredStudy::new(IndicatorFactory::new().create("Doji").unwrap());
            study.set_overlay(false);
            Box::new(study)
        };
        let sessions: Study = || {
            // Moved into a pane of its own, as a user can move any study.
            let mut study = ConfiguredStudy::new(Box::new(TradingSessions::new()));
            study.set_overlay(false);
            Box::new(study)
        };
        // Hours and zones as written before inputs had a time of day and a time zone.
        let minute_counts = |inputs: &mut Vec<serde_json::Value>| {
            let mut written = 0;
            for input in inputs.iter_mut() {
                let value = &mut input[1];
                if let Some((hours, minutes)) = value["TimeOfDay"]
                    .as_str()
                    .and_then(|time| time.split_once(':'))
                {
                    let minutes =
                        hours.parse::<usize>().unwrap() * 60 + minutes.parse::<usize>().unwrap();
                    *value = serde_json::to_value(InputValue::Length(minutes)).unwrap();
                    written += 1;
                } else if let Some(zone) = value["TimeZone"].as_str() {
                    *value = serde_json::to_value(InputValue::Text(zone.into())).unwrap();
                    written += 1;
                }
            }
            // Start, end and zone of each of the three sessions.
            assert_eq!(written, 9);
        };
        let pivots = |inputs: &mut Vec<serde_json::Value>| {
            inputs.retain(|input| input[0] != "left" && input[0] != "right");
            let side = serde_json::to_value(InputValue::Length(5)).unwrap();
            inputs.splice(
                2..2,
                [
                    serde_json::json!(["left", side]),
                    serde_json::json!(["right", side]),
                ],
            );
        };
        let other_bars = |inputs: &mut Vec<serde_json::Value>| {
            inputs.retain(|input| {
                !matches!(
                    input[0].as_str(),
                    Some("calculation_symbol" | "calculation_timeframe" | "wait_for_close")
                )
            });
            for (id, value) in [
                ("calculation_symbol", InputValue::Symbol("OTHER".into())),
                (
                    "calculation_timeframe",
                    InputValue::Timeframe(Some(crate::model::Timeframe::Day1)),
                ),
                ("wait_for_close", InputValue::Toggle(false)),
            ] {
                inputs.push(serde_json::json!([
                    id,
                    serde_json::to_value(value).unwrap()
                ]));
            }
        };
        // A Doji record from before the trendless patterns dropped the trend rule.
        let trend_rule = |inputs: &mut Vec<serde_json::Value>| {
            inputs.retain(|input| input[0] != "trend");
            let rule = serde_json::to_value(InputValue::Choice(2)).unwrap();
            inputs.insert(0, serde_json::json!(["trend", rule]));
        };
        // Saved without `wait_for_close`, then restored by a factory whose defaults turn it off.
        let restored: Study = || {
            let mut factory = IndicatorFactory::new();
            let mut defaults = StudyTemplate::from_study(factory.create("RSI").unwrap().as_ref());
            defaults.inputs = vec![("wait_for_close".into(), InputValue::Toggle(false))];
            factory.set_defaults(&[defaults]).unwrap();
            let mut saved = StudyTemplate::from_study(factory.create("RSI").unwrap().as_ref());
            saved.inputs.retain(|(id, _)| id != "wait_for_close");
            saved.create_with(&factory).unwrap()
        };
        // Restored from a save made before Woodies CCI read the close alone: its Source input
        // stays shown.
        let woodies: Study = || {
            let mut saved = StudyTemplate::from_study(&crate::studies::WoodiesCCI::default());
            saved
                .inputs
                .retain(|(id, _)| id != "original_source" && id != "source");
            saved.create().unwrap()
        };
        let chart = |study: Study| {
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            chart.set_symbol("A");
            let pane = chart.add_indicator(study());
            (chart, pane)
        };
        let copied = |study: Study| {
            let (mut source, pane) = chart(study);
            let mut line = Drawing::new(0, DrawingToolType::HorizontalLine);
            line.chart_points = vec![ChartPoint::new(1.0, 50.0)];
            line.completed = true;
            line.pane = Some(pane.0);
            let id = source.drawings_mut().add_drawing(line).unwrap();
            source.drawings_mut().select(id);
            source.copy_selected_drawings().unwrap().unwrap()
        };
        // A record written before the study had input `id`.
        let without = |id: &'static str| {
            move |inputs: &mut Vec<serde_json::Value>| {
                let before = inputs.len();
                inputs.retain(|input| input[0] != id);
                assert_eq!(inputs.len() + 1, before, "{id}");
            }
        };
        // The RSI average as written before the shared smoothing inputs: `choice` of None, SMA
        // and EMA under `ma_type`, its length under `ma_length`, and no band deviation.
        let earlier = |choice: usize| {
            move |inputs: &mut Vec<serde_json::Value>| {
                without("smoothing_deviation")(inputs);
                let average = serde_json::to_value(InputValue::Choice(choice)).unwrap();
                for (from, to) in [("smoothing", "ma_type"), ("smoothing_length", "ma_length")] {
                    let input = inputs.iter_mut().find(|input| input[0] == from).unwrap();
                    input[0] = to.into();
                    if to == "ma_type" {
                        input[1] = average.clone();
                    }
                }
            }
        };
        let other_period = |inputs: &mut Vec<serde_json::Value>| {
            let period = inputs
                .iter_mut()
                .find(|input| input[0] == "period")
                .unwrap();
            period[1] = serde_json::to_value(InputValue::Length(21)).unwrap();
        };
        let unchanged = |_: &mut Vec<serde_json::Value>| {};
        // The SMI smoothing as written before an equal pair shared one input: the stored length
        // under `smooth1`, and `second` under `smooth2`.
        let split = |second: usize| {
            move |inputs: &mut Vec<serde_json::Value>| {
                let at = inputs
                    .iter()
                    .position(|input| input[0] == "smoothing")
                    .unwrap();
                inputs[at][0] = "smooth1".into();
                let second = serde_json::to_value(InputValue::Length(second)).unwrap();
                inputs.insert(at + 1, serde_json::json!(["smooth2", second]));
            }
        };
        let (last, inner) = (without("wait_for_close"), without("smoothing_deviation"));
        let no_smoothing = without("adx_smoothing");
        let no_count = without("average_count");
        let no_method = without("method");
        let no_volume_method = without("volume_method");
        let no_original_source = without("original_source");
        let (no_average, sma, ema) = (without("smoothing"), earlier(1), earlier(2));
        let (equal, unequal) = (split(3), split(4));
        let wait = |on| Some(("wait_for_close", InputValue::Toggle(on)));
        let smoothing = |choice| Some(("smoothing", InputValue::Choice(choice)));
        let length = |id, length| Some((id, InputValue::Length(length)));
        // (chart's study, stored inputs edit, chart's input, study pane expected)
        type Case<'a> = (
            Study,
            &'a dyn Fn(&mut Vec<serde_json::Value>),
            Option<(&'a str, InputValue)>,
            bool,
        );
        let cases: [Case<'_>; 22] = [
            // From before an input existed: the last one, which the chart adds after the study's
            // own, or one of the study's own, which comes before the chart's.
            (rsi, &last, None, true),
            (rsi, &inner, None, true),
            (rsi, &last, wait(false), false),
            (restored, &last, None, true),
            (knoxville, &pivots, None, true),
            // Stored while it listed Symbol and Interval, with values set.
            (knoxville, &other_bars, None, true),
            (doji, &trend_rule, None, true),
            // Before the ADX smoothing had an input, the DI period set it too.
            (adx, &no_smoothing, None, true),
            (rsi, &other_period, None, false),
            // From before the RSI average took the shared smoothing inputs, where EMA was 2.
            (rsi, &sma, smoothing(1), true),
            (rsi, &ema, smoothing(3), true),
            // From before the RSI had an average: it drew none, whatever the default is now.
            (rsi, &no_average, smoothing(1), false),
            // A host study named like the built-in, without the inputs its upgrade adds.
            (host, &unchanged, None, true),
            // From before an SMI with equal smoothing lengths listed them as one input. Unequal
            // lengths are listed apart still, and must equal the chart's.
            (smi, &equal, None, true),
            (smi, &unequal, length("smooth2", 4), true),
            (smi, &equal, length("smoothing", 4), false),
            // From before session hours were times of day and zones were time zones.
            (sessions, &minute_counts, None, true),
            (four, &no_count, None, true),
            (double, &no_method, None, true),
            (klinger, &no_volume_method, None, true),
            (woodies, &no_original_source, None, true),
            (
                || {
                    Box::new(
                        crate::studies::RelativeVolumeAtTime::new(10)
                            .with_anchor(crate::studies::RelativeVolumeAnchor::Week),
                    )
                },
                &|inputs| {
                    let anchor = inputs
                        .iter_mut()
                        .find(|input| input[0] == "anchor")
                        .unwrap();
                    anchor[1] = serde_json::json!({"Choice": 1});
                },
                None,
                true,
            ),
        ];
        for (at, (study, edit, input, shown)) in cases.into_iter().enumerate() {
            let text = copied(study);
            let (prefix, json) = text.split_once('\n').unwrap();
            let mut json: serde_json::Value = serde_json::from_str(json).unwrap();
            let inputs = &mut json["drawings"][0]["pane"]["studies"][0][1];
            edit(inputs.as_array_mut().unwrap());
            for paste in [false, true] {
                let (mut target, pane) = chart(study);
                if let Some((id, value)) = &input {
                    let study = target.indicator_mut(pane).unwrap();
                    study.set_input(id, value.clone()).unwrap();
                }
                if paste {
                    target.paste_drawings(&format!("{prefix}\n{json}")).unwrap();
                } else {
                    target.load_drawings(&json.to_string()).unwrap();
                }
                let drawn = target.drawings().drawings[0].pane;
                assert_eq!(drawn, shown.then_some(pane.0), "case {at}, paste {paste}");
            }
        }
        // Default and edited four-average pane records captured on origin/main 8f93e7379.
        // The six-average candidate shares every saved input; its extra averages keep defaults.
        for record in [
            r#"{"studies":[["Multi MA",[["cross_first",{"Choice":0}],["cross_second",{"Choice":0}],["period_0",{"Length":20}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":50}],["kind_1",{"Choice":0}],["source_1",{"Choice":3}],["period_2",{"Length":100}],["kind_2",{"Choice":0}],["source_2",{"Choice":3}],["period_3",{"Length":200}],["kind_3",{"Choice":0}],["source_3",{"Choice":3}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]]]],"rank":0}"#,
            r#"{"studies":[["Multi MA",[["cross_first",{"Choice":1}],["cross_second",{"Choice":4}],["period_0",{"Length":5}],["kind_0",{"Choice":0}],["source_0",{"Choice":0}],["period_1",{"Length":8}],["kind_1",{"Choice":1}],["source_1",{"Choice":1}],["period_2",{"Length":11}],["kind_2",{"Choice":2}],["source_2",{"Choice":2}],["period_3",{"Length":14}],["kind_3",{"Choice":0}],["source_3",{"Choice":3}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]]]],"rank":0}"#,
        ] {
            let stored: serde_json::Value = serde_json::from_str(record).unwrap();
            let inputs: Vec<(String, InputValue)> =
                serde_json::from_value(stored["studies"][0][1].clone()).unwrap();
            let candidate = |count| {
                let mut study = ConfiguredStudy::new(Box::new(crate::studies::MultipleMA::new()));
                study
                    .set_input("average_count", InputValue::Length(count))
                    .unwrap();
                for (id, value) in &inputs {
                    study.set_input(id, value.clone()).unwrap();
                }
                study.set_overlay(false);
                study
            };
            // A host supplies the legacy input schema to exercise linked_pane without adding
            // the new count. Its chart inputs must match the literal record too.
            let schema = candidate(4)
                .declared_study()
                .inputs()
                .into_iter()
                .filter(|input| {
                    !matches!(
                        input.id.as_str(),
                        "average_count" | "touch_crosses" | "method" | "weighted_delay"
                    )
                })
                .collect();
            let mut legacy = CustomIndicator::new("Multi MA", |_| Vec::new())
                .with_inputs(schema, |_, _, _, _| Vec::new())
                .unwrap()
                .with_overlay(false);
            if !inputs.iter().any(|(id, _)| id == "plot_offset") {
                legacy = legacy.with_data_requests(|_| Vec::new());
            }
            let mut source = Chart::new(BarData::from_bars(bars.clone()));
            let legacy = source.add_indicator(Box::new(legacy));
            let source_pane = source.series_pane(legacy).unwrap();
            assert_eq!(
                serde_json::to_value(source.stored_pane(source_pane).unwrap()).unwrap(),
                stored
            );
            let text = copied(four);
            let (prefix, json) = text.split_once('\n').unwrap();
            let mut json: serde_json::Value = serde_json::from_str(json).unwrap();
            json["drawings"][0]["pane"] = stored;
            for counts in [&[6, 4][..], &[4, 6], &[6]] {
                for paste in [false, true] {
                    let mut target = Chart::new(BarData::from_bars(bars.clone()));
                    target.set_symbol("A");
                    let mut owner = None;
                    for &count in counts {
                        let id = target.add_indicator(Box::new(candidate(count)));
                        if count == 4 {
                            owner = Some(id);
                        }
                    }
                    if paste {
                        target.paste_drawings(&format!("{prefix}\n{json}")).unwrap();
                    } else {
                        target.load_drawings(&json.to_string()).unwrap();
                    }
                    assert_eq!(
                        target.drawings().drawings[0].pane,
                        owner.map(|id| id.0),
                        "{record}, counts {counts:?}, paste {paste}"
                    );
                    assert_eq!(
                        source.linked_pane(source_pane, &target),
                        owner.and_then(|id| target.series_pane(id)),
                        "{record}, counts {counts:?}, linked"
                    );
                }
            }
        }
        // Pane records saved before the custom timeframe switch existed, with and without a
        // chosen interval. The same saved-input upgrade must restore the study and its identity.
        for record in [
            r#"{"studies":[["Up/Down Volume",[["lower_interval",{"Timeframe":"Min1"}]]]],"rank":0}"#,
            r#"{"studies":[["Up/Down Volume",[["lower_interval",{"Timeframe":null}]]]],"rank":0}"#,
            r#"{"studies":[["Volume Delta",[["lower_interval",{"Timeframe":"Min1"}]]]],"rank":0}"#,
            r#"{"studies":[["Volume Delta",[["lower_interval",{"Timeframe":null}]]]],"rank":0}"#,
            r#"{"studies":[["Cumulative Volume Delta",[["lower_interval",{"Timeframe":"Min1"}],["anchor",{"Choice":0}]]]],"rank":0}"#,
            r#"{"studies":[["Cumulative Volume Delta",[["lower_interval",{"Timeframe":null}],["anchor",{"Choice":0}]]]],"rank":0}"#,
        ] {
            for explicit_off in [false, true] {
                let mut stored: serde_json::Value = serde_json::from_str(record).unwrap();
                if explicit_off {
                    stored["studies"][0][1]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!(["custom_interval", {"Toggle": false}]));
                }
                let factory = IndicatorFactory::new();
                let name = stored["studies"][0][0].as_str().unwrap();
                let mut template =
                    StudyTemplate::from_study(factory.create(name).unwrap().as_ref());
                template.inputs = serde_json::from_value(stored["studies"][0][1].clone()).unwrap();
                let enabled =
                    !explicit_off && stored["studies"][0][1][0][1]["Timeframe"].is_string();
                let restored = template.create_with(&factory).unwrap();
                let switch = restored
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == "custom_interval")
                    .unwrap();
                assert_eq!(switch.value, InputValue::Toggle(enabled));
                assert_eq!(switch.default, InputValue::Toggle(false));
                let text = copied(rsi);
                let (prefix, json) = text.split_once('\n').unwrap();
                let mut json: serde_json::Value = serde_json::from_str(json).unwrap();
                json["drawings"][0]["pane"] = stored;
                for paste in [false, true] {
                    let mut target = Chart::new(BarData::from_bars(bars.clone()));
                    target.set_symbol("A");
                    let mut owner = None;
                    // A pane keeping the same interval with the switch off must not capture a
                    // drawing saved when that interval was in use.
                    for custom in [false, true] {
                        let mut study = template.create_with(&factory).unwrap();
                        study
                            .set_input("custom_interval", InputValue::Toggle(custom))
                            .unwrap();
                        let pane = target.add_indicator(study);
                        if custom == enabled {
                            owner = Some(pane.0);
                        }
                    }
                    if paste {
                        target.paste_drawings(&format!("{prefix}\n{json}")).unwrap();
                    } else {
                        target.load_drawings(&json.to_string()).unwrap();
                    }
                    assert_eq!(
                        target.drawings().drawings[0].pane,
                        owner,
                        "{record}, explicit off {explicit_off}, paste {paste}"
                    );
                }
            }
        }
        // Earlier built-in pane names resolve, while host studies keep their own name.
        let pvt: Study = || IndicatorFactory::new().create("PVT").unwrap();
        let host_vpt: Study = || {
            Box::new(
                CustomIndicator::new("VPT", |bars: &[Bar]| {
                    vec![IndicatorValue::Single(0.0); bars.len()]
                })
                .with_overlay(false),
            )
        };
        for study in [pvt, host_vpt] {
            let text = copied(study);
            let (prefix, json) = text.split_once('\n').unwrap();
            let mut json: serde_json::Value = serde_json::from_str(json).unwrap();
            json["drawings"][0]["pane"]["studies"][0][0] = "VPT".into();
            for paste in [false, true] {
                let (mut target, pane) = chart(study);
                if paste {
                    target.paste_drawings(&format!("{prefix}\n{json}")).unwrap();
                } else {
                    target.load_drawings(&json.to_string()).unwrap();
                }
                assert_eq!(
                    target.drawings().drawings[0].pane,
                    Some(pane.0),
                    "{}, paste {paste}",
                    target.indicators().next().unwrap().1.name()
                );
            }
        }
    }
}
