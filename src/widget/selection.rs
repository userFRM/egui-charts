//! Selection API, main-chart hit testing and selection handles.

use super::{Chart, RightClickTarget};
use crate::chart::indicators::{
    SelectionDotConfig, hit_test_indicator, render_indicator_selection_dots,
};
use crate::chart::rendering::{ChartMapping, PlotLayer};
use crate::chart::selection::{ChartElementId, SeriesId};
use crate::chart::series::{
    SelectionHandleConfig, calculate_dot_interval, hit_test_candles, hit_test_volume,
    render_candle_selection_dots,
};
use crate::studies::IndicatorRegistry;
use egui::Pos2;

impl Chart {
    // =========================================================================
    // Selection API
    // =========================================================================

    /// Returns the chart element the user has currently selected, if any.
    ///
    /// Selection is driven by clicking a series, an overlay indicator line, or a
    /// separate-pane indicator line. Host apps read this to open a settings
    /// dialog for, or delete, the selected object. Returns `None` when nothing
    /// is selected (for example after a click on empty chart area).
    pub fn selected_element(&self) -> Option<ChartElementId> {
        self.selection.selected_id()
    }

    /// Returns the index at which the current selection was made, if any.
    /// On price-based types it counts elements, otherwise source bars.
    ///
    /// This is the data-space index of the segment that was clicked, useful for
    /// anchoring tooltips or context menus near the click.
    pub fn selected_bar(&self) -> Option<usize> {
        self.selection.selected_bar()
    }

    /// Clears any current selection.
    ///
    /// Equivalent to clicking empty chart area. Call this after the host app has
    /// finished acting on a selection (e.g. closing a settings dialog).
    pub fn clear_selection(&mut self) {
        self.selection.deselect();
    }

    /// Drains the right-click target captured during the last frame, if any.
    ///
    /// Returns `Some` exactly once per right-click: the chart hit-tests the
    /// cursor against drawings, indicators, and series (same priority as
    /// left-click selection) and records where the click landed. The hit object
    /// is also selected, so selection handles and any context menu stay
    /// consistent.
    ///
    /// Hosts that build their own context menus read this each frame and open
    /// the appropriate menu at [`RightClickTarget`]`::pos`. With the `ui`
    /// feature, `ui::context_menu::ChartMenus` consumes it for you.
    ///
    /// Carries no `ui`-feature types, so it is available without the `ui`
    /// feature.
    pub fn take_right_click(&mut self) -> Option<RightClickTarget> {
        self.right_click.take()
    }

    /// Draws selection handles for the element currently selected on the main
    /// chart (an overlay indicator line or a price/volume series).
    ///
    /// Handles of a study in a pane are drawn with its pane, which lies outside
    /// the main chart rect.
    pub(super) fn render_main_chart_selection(
        &self,
        painter: &egui::Painter,
        coords: &ChartMapping,
        visible_data: &[crate::model::Bar],
        visible_range: std::ops::Range<usize>,
    ) {
        let Some(selected) = self.selection.selected_id() else {
            return;
        };

        match selected {
            ChartElementId::Indicator(id) => {
                let Some(indicator) = self
                    .study_ids
                    .iter()
                    .position(|study| *study == id)
                    .and_then(|at| self.rendered_studies().indicators().get(at))
                    .map(|study| study.as_ref())
                else {
                    return;
                };
                if !self.shows_study(indicator)
                    || self.series_pane(id) != Some(self.main_series_pane())
                    || (indicator.is_volume() && !self.shows_volume())
                {
                    return;
                }
                let volume_coords = (indicator.is_volume()
                    && !matches!(indicator.scale(), crate::studies::StudyScale::Shared(_)))
                .then(|| {
                    super::volume::mapping(
                        coords,
                        super::volume::overlay_rect(coords.rect, &self.config),
                        indicator,
                        &visible_range,
                        Some(&self.merge_groups),
                    )
                });
                let study_coords = crate::chart::rendering::study_mapping(indicator, coords);
                let coords = volume_coords.as_ref().unwrap_or(&study_coords);
                let config = SelectionDotConfig {
                    dot_interval: calculate_dot_interval(coords.bar_spacing),
                    ..Default::default()
                };
                // Multi-line indicators highlight every line so the whole study
                // reads as selected.
                for line_idx in 0..indicator.line_count() {
                    render_indicator_selection_dots(
                        painter,
                        indicator,
                        line_idx,
                        visible_range.clone(),
                        coords,
                        |price| coords.price_to_y(price),
                        &config,
                    );
                }
            }
            ChartElementId::Series(series_id) => {
                let config = SelectionHandleConfig {
                    dot_interval: calculate_dot_interval(coords.bar_spacing),
                    ..Default::default()
                };
                let values: Vec<f64> = visible_data
                    .iter()
                    .map(|b| {
                        if series_id == SeriesId::VOLUME {
                            b.volume
                        } else {
                            b.close
                        }
                    })
                    .collect();
                match series_id {
                    SeriesId::VOLUME => {
                        // Volume handles sit on the volume rect; render on the
                        // bar tops at the configured interval.
                        let volume_coords = coords.with_rect(self.last_rendered_volume_rect);
                        let max_volume = visible_data
                            .iter()
                            .map(|b| b.volume)
                            .fold(0.0_f64, f64::max);
                        if max_volume <= 0.0 {
                            return;
                        }
                        render_candle_selection_dots(
                            painter,
                            visible_range,
                            &volume_coords,
                            &values,
                            |volume| {
                                let norm = (volume / max_volume) as f32;
                                volume_coords.rect.bottom() - norm * volume_coords.rect.height()
                            },
                            &config,
                        );
                    }
                    _ => {
                        render_candle_selection_dots(
                            painter,
                            visible_range,
                            coords,
                            &values,
                            |price| coords.price_to_y(price),
                            &config,
                        );
                    }
                }
            }
        }
    }
}

/// Hit-test a click on the main chart area, applying selection priority.
///
/// Overlay indicator lines take priority over the series beneath them, matching
/// the visual stacking order in `order`, from back to front. Background colour plots
/// yield to every foreground plot and series. `study_ids` holds the id of each study in `studies`.
/// Returns the hit element and the bar index where the hit occurred, or `None`
/// when the click landed on empty chart area.
pub(super) fn hit_test_main_chart(
    click_pos: Pos2,
    studies: &IndicatorRegistry,
    study_ids: &[SeriesId],
    order: &[SeriesId],
    coords: &ChartMapping,
    volume_coords: Option<&ChartMapping>,
    bars: &[crate::model::Bar],
    max_volume: f64,
    visible_range: std::ops::Range<usize>,
    hit_tolerance: f32,
    groups: Option<&super::merge::Groups>,
) -> Option<(ChartElementId, usize)> {
    if bars.is_empty() {
        return None;
    }

    // Only bars within reach of the click can be hit, so a zoomed-out chart tests a few of them.
    let reach = hit_tolerance.max(crate::chart::hit_test::HIT_TOLERANCE) + coords.bar_spacing;
    let near = visible_range
        .start
        .max(coords.x_to_idx(click_pos.x - reach).saturating_sub(1))
        ..visible_range
            .end
            .min(coords.x_to_idx(click_pos.x + reach).saturating_add(2));

    let main = order
        .iter()
        .position(|id| *id == SeriesId::MAIN)
        .unwrap_or(0);
    let overlay_hit = |under_series: Option<bool>, layer| {
        for (at, id) in order.iter().enumerate().rev() {
            if under_series.is_some_and(|under| (at < main) != under) {
                continue;
            }
            let Some(idx) = study_ids.iter().position(|study| study == id) else {
                continue;
            };
            let indicator = &studies.indicators()[idx];
            let volume_mapping = if indicator.is_volume()
                && !matches!(indicator.scale(), crate::studies::StudyScale::Shared(_))
            {
                if !indicator.is_overlay() || !indicator.is_visible() {
                    continue;
                }
                let Some(volume) = volume_coords else {
                    continue;
                };
                Some(super::volume::mapping(
                    coords,
                    volume.rect,
                    indicator.as_ref(),
                    &visible_range,
                    groups,
                ))
            } else {
                None
            };
            let study_coords = crate::chart::rendering::study_mapping(indicator.as_ref(), coords);
            let coords = volume_mapping.as_ref().unwrap_or(&study_coords);
            if let Some(hit) = hit_test_indicator(
                click_pos,
                indicator.as_ref(),
                idx,
                visible_range.clone(),
                coords,
                |price| coords.price_to_y(price),
                layer,
            ) {
                return Some((
                    ChartElementId::Indicator(study_ids[hit.indicator_idx]),
                    hit.bar_idx,
                ));
            }
        }
        None
    };

    // 1. Overlay indicators drawn over the series.
    if let Some(hit) = overlay_hit(Some(false), PlotLayer::Foreground) {
        return Some(hit);
    }

    // 2. Volume is painted over the price series.
    if order.contains(&SeriesId::MAIN)
        && !studies
            .indicators()
            .iter()
            .any(|study| study.is_volume() && study.is_overlay())
        && let Some(volume_coords) = volume_coords
        && let Some(hit) = hit_test_volume(click_pos, bars, near.clone(), volume_coords, max_volume)
    {
        return Some((ChartElementId::Series(hit.series_id), hit.bar_idx));
    }

    // 3. Main price series (candles/bars/line).
    if order.contains(&SeriesId::MAIN)
        && let Some(hit) = hit_test_candles(
            click_pos,
            bars,
            near,
            coords,
            |price| coords.price_to_y(price),
            &crate::chart::series::HitTestConfig {
                line_tolerance: hit_tolerance,
                ..Default::default()
            },
        )
    {
        return Some((ChartElementId::Series(hit.series_id), hit.bar_idx));
    }

    // 4. Overlay indicators drawn under the series.
    if let Some(hit) = overlay_hit(Some(true), PlotLayer::Foreground) {
        return Some(hit);
    }

    // 5. Background colour plots lie beneath every series and study foreground.
    overlay_hit(None, PlotLayer::Backgrounds)
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::model::Bar;
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::studies::{CustomIndicator, IndicatorValue};
    use chrono::{TimeZone, Utc};
    use egui::{Pos2, Rect, Vec2};

    /// Build a deterministic mapping plus a small candle series.
    ///
    /// The series is flat OHLC at the integer prices `[10, 11, 12, 13, 14]` so
    /// every candle has a visible body and an exact price-to-screen mapping.
    fn fixture() -> (ChartMapping, Vec<Bar>) {
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(500.0, 400.0));
        let bars: Vec<Bar> = (0..5)
            .map(|i| {
                let close = 10.0 + i as f64;
                Bar::new(
                    Utc.timestamp_opt(i as i64, 0).unwrap(),
                    close - 0.4,
                    close + 0.5,
                    close - 0.5,
                    close + 0.4,
                    100.0,
                )
            })
            .collect();
        // base_idx = last bar, no scroll offset, price window covers the data.
        let range = PriceRange::new(8.0, 16.0);
        let price = PriceMap::new(
            PriceTransform::default(),
            range,
            rect.min.y,
            rect.max.y,
            false,
        );
        let mapping = ChartMapping::new(rect, 40.0, 0, bars.len() - 1, 0.0, price);
        (mapping, bars)
    }

    fn overlay_at(values: Vec<IndicatorValue>) -> IndicatorRegistry {
        let mut registry = IndicatorRegistry::new();
        let captured = values.clone();
        registry.add(Box::new(
            CustomIndicator::new("TestLine", move |_| captured.clone()).with_overlay(true),
        ));
        // Prime the cached values without needing real bar input.
        registry.calculate_all(&[]);
        registry
    }

    #[test]
    fn click_on_candle_or_near_its_wick_selects_main_series() {
        let (mapping, bars) = fixture();
        // The center of bar 2's body (close = 12.4, open = 11.6), and its upper wick at 12.45,
        // 8 points from the bar's centre: outside the default 5 point tolerance, inside 10.
        let bar = &bars[2];
        let mid_price = (bar.open + bar.close) / 2.0;
        let at = |dx, price| Pos2::new(mapping.idx_to_x(2) + dx, mapping.price_to_y(price));
        let tolerance = crate::chart::hit_test::HIT_TOLERANCE;
        let selected = Some((ChartElementId::Series(SeriesId::MAIN), 2));
        for (bars, pos, tolerance, expected) in [
            (bars.as_slice(), at(0.0, mid_price), tolerance, selected),
            (bars.as_slice(), at(8.0, 12.45), tolerance, None),
            (bars.as_slice(), at(8.0, 12.45), 10.0, selected),
            (
                bars.as_slice(),
                Pos2::new(mapping.idx_to_x(2), mapping.rect.min.y + 1.0),
                tolerance,
                None,
            ),
            (&[][..], mapping.rect.center(), tolerance, None),
        ] {
            let hit = hit_test_main_chart(
                pos,
                &IndicatorRegistry::new(),
                &[],
                &[SeriesId::MAIN],
                &mapping,
                None,
                bars,
                100.0,
                0..bars.len(),
                tolerance,
                None,
            );
            assert_eq!(hit, expected, "{pos:?}, {tolerance}, {} bars", bars.len());
        }
    }

    #[test]
    fn selection_follows_overlay_volume_and_price_paint_order() {
        let (mapping, bars) = fixture();
        // Place an indicator value at bar 2 and bar 3 exactly on the candle's
        // close price so its line passes through the body. A click there must
        // resolve to the overlay, not the series beneath it.
        let mut values = vec![IndicatorValue::None; bars.len()];
        values[2] = IndicatorValue::Single(bars[2].close);
        values[3] = IndicatorValue::Single(bars[3].close);
        let registry = overlay_at(values);

        let pos = Pos2::new(mapping.idx_to_x(2), mapping.price_to_y(bars[2].close));
        let volume = mapping.with_rect(egui::Rect::from_min_max(
            Pos2::new(mapping.rect.left(), pos.y - 10.0),
            Pos2::new(mapping.rect.right(), pos.y + 10.0),
        ));
        let empty = IndicatorRegistry::new();
        for (studies, order, volume, expected) in [
            (
                &registry,
                &[SeriesId::MAIN, SeriesId(2)][..],
                Some(&volume),
                ChartElementId::Indicator(SeriesId(2)),
            ),
            (
                &empty,
                &[SeriesId::MAIN],
                Some(&volume),
                ChartElementId::Series(SeriesId::VOLUME),
            ),
            (
                &empty,
                &[SeriesId::MAIN][..],
                None,
                ChartElementId::Series(SeriesId::MAIN),
            ),
            // Sent behind the series, the overlay yields to it.
            (
                &registry,
                &[SeriesId(2), SeriesId::MAIN],
                None,
                ChartElementId::Series(SeriesId::MAIN),
            ),
        ] {
            let hit = hit_test_main_chart(
                pos,
                studies,
                &[SeriesId(2)],
                order,
                &mapping,
                volume,
                &bars,
                100.0,
                0..bars.len(),
                crate::chart::hit_test::HIT_TOLERANCE,
                None,
            );
            assert_eq!(hit, Some((expected, 2)));
        }

        // A later study's background must yield even to an earlier study's foreground.
        let mut shaded = IndicatorRegistry::new();
        shaded.add(registry.indicators()[0].clone_box());
        shaded.add(Box::new(
            CustomIndicator::new("Background", |bars| {
                bars.iter()
                    .map(|bar| IndicatorValue::Single(bar.close))
                    .collect()
            })
            .with_plot_types(vec![crate::studies::PlotType::BackgroundColor]),
        ));
        shaded.calculate_all(&bars);
        let body = Pos2::new(mapping.idx_to_x(2), mapping.price_to_y(12.0));
        let blank = Pos2::new(mapping.idx_to_x(2), mapping.rect.top() + 1.0);
        let mut failures = Vec::new();
        for (pos, order, volume, expected) in [
            (
                pos,
                &[SeriesId::MAIN, SeriesId(2), SeriesId(3)][..],
                None,
                ChartElementId::Indicator(SeriesId(2)),
            ),
            (
                body,
                &[SeriesId::MAIN, SeriesId(3)],
                None,
                ChartElementId::Series(SeriesId::MAIN),
            ),
            (
                pos,
                &[SeriesId::MAIN, SeriesId(3)],
                Some(&volume),
                ChartElementId::Series(SeriesId::VOLUME),
            ),
            (
                blank,
                &[SeriesId::MAIN, SeriesId(3)],
                None,
                ChartElementId::Indicator(SeriesId(3)),
            ),
            (
                blank,
                &[SeriesId(3), SeriesId::MAIN],
                None,
                ChartElementId::Indicator(SeriesId(3)),
            ),
        ] {
            let hit = hit_test_main_chart(
                pos,
                &shaded,
                &[SeriesId(2), SeriesId(3)],
                order,
                &mapping,
                volume,
                &bars,
                100.0,
                0..bars.len(),
                crate::chart::hit_test::HIT_TOLERANCE,
                None,
            );
            if hit != Some((expected, 2)) {
                failures.push(format!(
                    "background at {pos:?}, order {order:?}: {hit:?}, expected {expected:?}"
                ));
            }
        }

        #[cfg(feature = "studies")]
        {
            use crate::studies::{
                ConfiguredStudy, Indicator, InputValue, LunarPhases, TradingSessions,
            };

            // Session boxes are foreground geometry styled past the three background outputs.
            for boxes in [false, true] {
                // Without lines, the box is the session's only foreground geometry.
                let mut sessions = TradingSessions::new()
                    .with_labels(true, false, false)
                    .with_lines(false, false, false);
                sessions
                    .set_input("boxes", InputValue::Toggle(boxes))
                    .unwrap();
                let mut studies = IndicatorRegistry::new();
                studies.add(Box::new(sessions));
                studies.calculate_all(&bars);
                let expected = if boxes {
                    ChartElementId::Indicator(SeriesId(2))
                } else {
                    ChartElementId::Series(SeriesId::MAIN)
                };
                let hit = hit_test_main_chart(
                    body,
                    &studies,
                    &[SeriesId(2)],
                    &[SeriesId::MAIN, SeriesId(2)],
                    &mapping,
                    None,
                    &bars,
                    100.0,
                    0..bars.len(),
                    crate::chart::hit_test::HIT_TOLERANCE,
                    None,
                );
                if hit != Some((expected, 2)) {
                    failures.push(format!(
                        "Trading Sessions boxes={boxes}: {hit:?}, expected {expected:?}"
                    ));
                }
            }

            // Jan 11 holds the new moon: both waning and waxing columns have candle bodies,
            // and the new moon's circle is far enough from its body to hit it separately.
            let mut bars = bars.clone();
            for (i, bar) in bars.iter_mut().enumerate() {
                bar.time = Utc
                    .with_ymd_and_hms(2024, 1, 9 + i as u32, 0, 0, 0)
                    .unwrap();
            }
            for visible in [false, true] {
                let mut lunar = ConfiguredStudy::new(Box::new(LunarPhases::new()));
                let mut settings = lunar.settings();
                for plot in settings.plots.iter_mut().skip(2) {
                    plot.visible = visible;
                }
                lunar.apply_settings(&[], settings).unwrap();
                let mut studies = IndicatorRegistry::new();
                studies.add(Box::new(lunar));
                studies.calculate_all(&bars);
                for (pos, bar, expected) in [
                    (
                        Pos2::new(mapping.idx_to_x(1), mapping.price_to_y(11.0)),
                        1,
                        Some(ChartElementId::Series(SeriesId::MAIN)),
                    ),
                    (body, 2, Some(ChartElementId::Series(SeriesId::MAIN))),
                    (
                        Pos2::new(mapping.idx_to_x(2), mapping.price_to_y(bars[2].low)),
                        2,
                        Some(ChartElementId::Indicator(SeriesId(2))),
                    ),
                    (
                        blank,
                        2,
                        visible.then_some(ChartElementId::Indicator(SeriesId(2))),
                    ),
                ] {
                    let hit = hit_test_main_chart(
                        pos,
                        &studies,
                        &[SeriesId(2)],
                        &[SeriesId::MAIN, SeriesId(2)],
                        &mapping,
                        None,
                        &bars,
                        100.0,
                        0..bars.len(),
                        crate::chart::hit_test::HIT_TOLERANCE,
                        None,
                    );
                    let expected = expected.map(|element| (element, bar));
                    if hit != expected {
                        failures.push(format!("Lunar Phases tints visible={visible}, at {pos:?}: {hit:?}, expected {expected:?}"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn pane_indicator_does_not_steal_overlay_priority() {
        let (mapping, bars) = fixture();
        // A non-overlay (pane) indicator must be ignored by the main-chart hit
        // test even though its values sit on the candle body.
        let mut values = vec![IndicatorValue::None; bars.len()];
        values[2] = IndicatorValue::Single(bars[2].close);
        let mut registry = IndicatorRegistry::new();
        let captured = values.clone();
        registry.add(Box::new(
            CustomIndicator::new("Pane", move |_| captured.clone()).with_overlay(false),
        ));
        registry.calculate_all(&[]);

        let bar = &bars[2];
        let mid_price = (bar.open + bar.close) / 2.0;
        let pos = Pos2::new(mapping.idx_to_x(2), mapping.price_to_y(mid_price));
        let hit = hit_test_main_chart(
            pos,
            &registry,
            &[SeriesId(2)],
            &[SeriesId::MAIN, SeriesId(2)],
            &mapping,
            None,
            &bars,
            100.0,
            0..bars.len(),
            crate::chart::hit_test::HIT_TOLERANCE,
            None,
        );
        // Falls through to the series, since the pane indicator is not an overlay.
        assert_eq!(hit, Some((ChartElementId::Series(SeriesId::MAIN), 2)));
    }

    /// Guards stable study ids: with ids taken from positions, removing a study moved the
    /// selection to the study after it, and removing the selected study must clear the
    /// selection instead of leaving it on a study that is gone.
    #[test]
    fn removing_a_study_keeps_the_selection_on_its_id() {
        use crate::model::BarData;

        let mut chart = Chart::new(BarData::default());
        let ids: Vec<SeriesId> = ["A", "B", "C"]
            .into_iter()
            .map(|name| {
                let study =
                    CustomIndicator::new(name, |bars| vec![IndicatorValue::None; bars.len()]);
                chart.add_indicator(Box::new(study.with_overlay(false)))
            })
            .collect();
        chart
            .selection
            .select(ChartElementId::Indicator(ids[2]), None);
        assert!(chart.remove_series(ids[0]));
        assert_eq!(
            chart.selected_element(),
            Some(ChartElementId::Indicator(ids[2]))
        );
        assert!(chart.remove_series(ids[2]));
        assert_eq!(chart.selected_element(), None);
    }
}
