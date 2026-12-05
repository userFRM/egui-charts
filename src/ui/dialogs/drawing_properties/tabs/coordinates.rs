//! Coordinates tab - staged price, bar index and UTC time points; freehand strokes have none.

use crate::drawings::{ChartPoint, Drawing, DrawingInteractionMode, DrawingToolType};
use crate::localization as l10n;
use crate::theme::ThemeExt;
use crate::tokens::DESIGN_TOKENS;
use crate::ui_kit::FormGrid;
use crate::ui_kit::ext::UiExt;
use crate::widget::Chart;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use egui::Ui;

/// Distance from bar 0 beyond which no chart maps a bar index to a time; matches
/// `drawings::validation` when a chart has no bars yet.
const UNMAPPABLE_BAR_INDEX: f32 = 1e30;

/// Editable coordinate fields. Times are UTC and retain subsecond precision.
#[derive(Clone, Debug, Default)]
pub struct CoordinatePoint {
    /// Price as entered by the user.
    pub price: String,
    /// UTC calendar date, YYYY-MM-DD; empty for an unmapped anchor.
    pub date: String,
    /// UTC time, HH:MM[:SS[.fraction]].
    pub time: String,
    /// Fractional logical bar index, the alternative to the UTC date and time for placing the
    /// anchor; it may lie before the first bar or after the last.
    pub bar_index: String,
    original: Option<(ChartPoint, Option<DateTime<Utc>>)>,
    /// The drawing's line is fitted to the bars between its points, so their prices do not
    /// move it.
    fitted: bool,
    /// The position control last edited in the tab; price edits leave it as it is.
    source: Option<CoordinateSource>,
    /// A clicked end of a curve, listed before its bend controls without moving its anchors.
    endpoint_first: bool,
}

/// The way an anchor was last placed horizontally in the tab.
#[derive(Clone, Copy, Debug)]
enum CoordinateSource {
    /// At the entered logical bar index.
    BarIndex,
    /// At the entered UTC date and time.
    UtcTime,
}

/// Coordinates staged independently of the live drawing until Apply.
///
/// In the tab, the bar index or UTC time edited last places each anchor. A draft filled in
/// by code places an anchor at its date and time when either differs from the drawing's, at
/// its bar index when only that differs, and keeps the anchor where it is otherwise. A point
/// without a drawing behind it uses its date and time, or its bar index when both are empty.
///
/// ```
/// use egui_charts::ui::dialogs::drawing_properties::{CoordinatePoint, CoordinatesState};
///
/// // Halfway between bars 2 and 3; an empty date and time leave the bar index in charge.
/// let mut point = CoordinatePoint::default();
/// point.price = "101.25".into();
/// point.bar_index = "2.5".into();
/// let state = CoordinatesState { points: vec![point] };
/// ```
#[derive(Clone, Debug, Default)]
pub struct CoordinatesState {
    /// One entry for every anchor of the selected drawing; none for a freehand stroke, which
    /// moves only as a whole.
    pub points: Vec<CoordinatePoint>,
}

impl CoordinatesState {
    pub(crate) fn from_drawing(drawing: &Drawing, chart: &Chart) -> Self {
        if !CoordinatesTab::available(drawing.tool_type) {
            return Self::default();
        }
        Self {
            points: drawing
                .chart_points
                .iter()
                .enumerate()
                .map(|(i, point)| {
                    let time = chart.drawing_point_time(point);
                    let mut original = *point;
                    original.time_anchor = time.map(|time| (time, point.bar_idx));
                    CoordinatePoint {
                        price: point.price.to_string(),
                        bar_index: point.bar_idx.to_string(),
                        date: time.map_or_else(String::new, |t| t.format("%Y-%m-%d").to_string()),
                        time: time
                            .map_or_else(String::new, |t| t.format("%H:%M:%S%.f").to_string()),
                        original: Some((original, time)),
                        fitted: drawing.tool_type == DrawingToolType::RegressionTrend,
                        source: None,
                        // Stored as [start, controls.., end]; a registered tool keeps its own order.
                        endpoint_first: matches!(
                            drawing.tool_type,
                            DrawingToolType::Curve | DrawingToolType::DoubleCurve
                        ) && drawing.custom_tool.is_none()
                            && (i == 0 || i + 1 == drawing.chart_points.len()),
                    }
                })
                .collect(),
        }
    }

    pub(crate) fn resolve(&self, chart: &Chart) -> Result<Vec<ChartPoint>, &'static str> {
        if self.points.iter().all(|point| {
            point.source.is_none()
                && point.original.is_some_and(|(original, time)| {
                    point.price == original.price.to_string()
                        && point.bar_index == original.bar_idx.to_string()
                        && point.date
                            == time.map_or_else(String::new, |t| t.format("%Y-%m-%d").to_string())
                        && point.time
                            == time
                                .map_or_else(String::new, |t| t.format("%H:%M:%S%.f").to_string())
                })
        }) {
            return Ok(Vec::new());
        }

        self.points
            .iter()
            .map(|point| {
                let price = point
                    .price
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or("Enter a finite price for every point")?;
                let index = || {
                    point
                        .bar_index
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .ok_or("Enter a finite bar index for every point")
                };
                let by_index = match (point.source, point.original) {
                    (Some(CoordinateSource::BarIndex), _) => true,
                    (Some(CoordinateSource::UtcTime), _) | (None, None) => {
                        point.date.is_empty() && point.time.is_empty()
                    }
                    (None, Some((original, time))) => {
                        let time_edited = point.date
                            != time.map_or_else(String::new, |t| t.format("%Y-%m-%d").to_string())
                            || point.time
                                != time.map_or_else(String::new, |t| {
                                    t.format("%H:%M:%S%.f").to_string()
                                });
                        (point.date.is_empty() && point.time.is_empty())
                            || (!time_edited
                                && point.bar_index != original.bar_idx.to_string()
                                && index()? != original.bar_idx)
                    }
                };
                if by_index {
                    // A fresh point: the old time belongs to the old index, and mapping the new
                    // index's time back would lose its place among bars sharing that time.
                    let index = index()?;
                    let mut fresh = ChartPoint::new(index, price);
                    fresh.time_anchor = chart.drawing_point_time(&fresh).map(|t| (t, index));
                    let maps = if chart.time_at_index(0).is_some() {
                        fresh.time_anchor.is_some()
                    } else {
                        index.abs() < UNMAPPABLE_BAR_INDEX
                    };
                    let untouched_unmapped = point.source.is_none()
                        && point.original.is_some_and(|(original, old_time)| {
                            old_time.is_none() && original.bar_idx == index
                        });
                    if !maps && !untouched_unmapped {
                        return Err("Drawing anchors must map to a time");
                    }
                    return Ok(fresh);
                }
                let date = NaiveDate::parse_from_str(&point.date, "%Y-%m-%d")
                    .map_err(|_| "Enter dates as YYYY-MM-DD")?;
                let time = NaiveTime::parse_from_str(&point.time, "%H:%M:%S%.f")
                    .or_else(|_| NaiveTime::parse_from_str(&point.time, "%H:%M"))
                    .map_err(|_| "Enter UTC times as HH:MM or HH:MM:SS")?;
                let time = date.and_time(time).and_utc();
                if let Some((original, Some(old_time))) = point.original
                    && old_time == time
                {
                    let current = ChartPoint::new(original.bar_idx, price);
                    if chart
                        .drawing_point_time(&current)
                        .is_some_and(|current| current != time)
                    {
                        return chart
                            .drawing_point_at(time, price)
                            .ok_or("Load chart data before editing times");
                    }
                    return Ok(ChartPoint { price, ..original });
                }
                chart
                    .drawing_point_at(time, price)
                    .ok_or("Load chart data before editing times")
            })
            .collect()
    }
}

/// Coordinates tab renderer.
#[derive(Debug)]
pub struct CoordinatesTab;

impl CoordinatesTab {
    /// Whether the tab lists `tool`'s anchors. A freehand stroke has none to edit: moving one
    /// of its samples would break its shape, so it moves only as a whole.
    pub(crate) fn available(tool: DrawingToolType) -> bool {
        tool.interaction_mode() != DrawingInteractionMode::ContinuousDraw
    }

    /// Lists each anchor's price, bar index and UTC date and time; a curve lists its clicked
    /// ends before its bend controls.
    pub fn show(ui: &mut Ui, state: &mut CoordinatesState) {
        ui.space_md();
        if state.points.is_empty() {
            ui.label(l10n::text(
                ui.ctx(),
                "Open a drawing to edit its coordinates.",
            ));
        }
        if state.points.first().is_some_and(|point| point.fitted) {
            ui.label(l10n::text(
                ui.ctx(),
                "The line is fitted to the bars between the points; their prices do not move it.",
            ));
            ui.space_sm();
        }
        if !state.points.is_empty() {
            ui.label(l10n::text(
                ui.ctx(),
                "The last edited bar index or UTC time sets the position.",
            ));
            ui.space_sm();
        }
        let mut points: Vec<_> = state.points.iter_mut().enumerate().collect();
        points.sort_by_key(|(_, point)| !point.endpoint_first);
        for (shown, (i, point)) in points.into_iter().enumerate() {
            if shown > 0 {
                ui.space_sm();
            }
            ui.group(|ui| {
                ui.strong(l10n::format_text(
                    ui.ctx(),
                    "Point {0}",
                    &[("0", format!("{}", shown + 1))],
                ));
                ui.space_sm();
                FormGrid::new(format!("coord_grid_{i}"))
                    .spacing(ui.active_theme().spacing.lg, ui.active_theme().spacing.sm)
                    .show(ui, |ui| {
                        field(ui, "Price", &mut point.price, "");
                        if field(ui, "Bar index", &mut point.bar_index, "") {
                            point.source = Some(CoordinateSource::BarIndex);
                        }
                        let date = field(ui, "Date (UTC)", &mut point.date, "YYYY-MM-DD");
                        if field(ui, "Time (UTC)", &mut point.time, "HH:MM:SS") || date {
                            point.source = Some(CoordinateSource::UtcTime);
                        }
                    });
            });
        }
    }
}

/// A labelled text row; true when its text changed this frame.
fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> bool {
    let label = ui.label(l10n::text(ui.ctx(), label));
    let changed = ui
        .add(
            egui::TextEdit::singleline(value)
                .desired_width(DESIGN_TOKENS.sizing.dialog.input_width)
                .hint_text(l10n::text(ui.ctx(), hint)),
        )
        .labelled_by(label.id)
        .changed();
    ui.end_row();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BarData;

    /// A regression trend's points take prices and bars like any two-point tool's, under a note
    /// that the prices do not move its fitted line.
    #[test]
    fn regression_coordinates_edit_prices_and_bars_like_other_tools() {
        let chart = Chart::new(BarData::from_bars(Vec::new()));
        for tool in [DrawingToolType::RegressionTrend, DrawingToolType::TrendLine] {
            let mut drawing = Drawing::new(1, tool);
            drawing.chart_points = vec![ChartPoint::new(2.0, 123.5), ChartPoint::new(8.0, 90.0)];
            let mut state = CoordinatesState::from_drawing(&drawing, &chart);
            let ctx = egui::Context::default();
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                CoordinatesTab::show(ui, &mut state)
            });
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(texts.iter().filter(|t| *t == "Price").count(), 2);
            assert_eq!(
                texts.iter().any(|t| t.starts_with("The line is fitted")),
                tool == DrawingToolType::RegressionTrend
            );
            state.points[0].price = "NaN".into();
            state.points[0].bar_index = "3".into();
            assert!(state.resolve(&chart).is_err());
            state.points[0].price = "120".into();
            assert_eq!(
                state.resolve(&chart).unwrap(),
                vec![ChartPoint::new(3.0, 120.0), ChartPoint::new(8.0, 90.0)]
            );
        }
    }

    /// Bar index edits outside the chart's mappable time range (or past the universal bound on
    /// an empty chart) are refused, while untouched already-unmapped host anchors remain allowed.
    #[test]
    fn bar_index_edits_refuse_unmappable_indices_while_preserving_untouched_unmapped_anchors() {
        use crate::widget::test_frames::chart;

        // Daily chart: 1_700_000_000 days overflows DateTime<Utc>.
        let daily = chart(&[10.0], &[20.0]);
        let mut line = Drawing::new(1, DrawingToolType::TrendLine);
        line.chart_points = vec![ChartPoint::new(0.0, 10.0), ChartPoint::new(1.0, 15.0)];
        let mut state = CoordinatesState::from_drawing(&line, &daily);
        state.points[1].bar_index = "1700000000".into();
        assert_eq!(
            state.resolve(&daily),
            Err("Drawing anchors must map to a time")
        );

        // Programmatic unmappable draft on a daily chart is also refused.
        let fresh = CoordinatePoint {
            price: "15".into(),
            bar_index: "1700000000".into(),
            ..Default::default()
        };
        assert_eq!(
            CoordinatesState {
                points: vec![fresh],
            }
            .resolve(&daily),
            Err("Drawing anchors must map to a time")
        );

        // Empty chart: finite indices below 1e30 stay valid; 1e30 and -1e30 are refused.
        let empty = Chart::new(BarData::from_bars(Vec::new()));
        let mut state = CoordinatesState::from_drawing(&line, &empty);
        for unmappable in ["1e30", "-1e30"] {
            state.points[1].bar_index = unmappable.into();
            assert_eq!(
                state.resolve(&empty),
                Err("Drawing anchors must map to a time"),
                "{unmappable}"
            );
        }

        // Untouched already-unmapped host anchors allow editing peer anchors or their own price,
        // while moving them to another unmappable index is refused and moving them onto the chart
        // succeeds.
        for (target_chart, unmapped, other_unmapped) in
            [(&daily, 1e20_f32, "2e20"), (&empty, 1e30_f32, "2e30")]
        {
            let mut host = Drawing::new(2, DrawingToolType::TrendLine);
            host.chart_points = vec![ChartPoint::new(0.0, 10.0), ChartPoint::new(unmapped, 15.0)];

            let mut peer_edit = CoordinatesState::from_drawing(&host, target_chart);
            peer_edit.points[0].price = "12".into();
            let resolved = peer_edit.resolve(target_chart).unwrap();
            assert_eq!(resolved[0].price, 12.0);
            assert_eq!(resolved[1], ChartPoint::new(unmapped, 15.0));
            assert!(resolved[1].time_anchor.is_none());

            let mut price_edit = CoordinatesState::from_drawing(&host, target_chart);
            price_edit.points[1].price = "16".into();
            let resolved = price_edit.resolve(target_chart).unwrap();
            assert_eq!(resolved[1], ChartPoint::new(unmapped, 16.0));
            assert!(resolved[1].time_anchor.is_none());

            let mut still_unmapped = CoordinatesState::from_drawing(&host, target_chart);
            still_unmapped.points[1].bar_index = other_unmapped.into();
            assert_eq!(
                still_unmapped.resolve(target_chart),
                Err("Drawing anchors must map to a time")
            );

            let mut repaired = CoordinatesState::from_drawing(&host, target_chart);
            repaired.points[1].bar_index = "2.5".into();
            let resolved = repaired.resolve(target_chart).unwrap();
            assert_eq!(resolved[1].bar_idx, 2.5);
            assert_eq!(
                resolved[1].time_anchor.is_some(),
                target_chart.time_at_index(0).is_some()
            );
        }
    }

    /// An anchored text keeps its place in the pane through a scroll, and its coordinates
    /// follow it: the chart and the Coordinates tab report the bar under it, a whole bar when
    /// it is within half a pixel of one, and points set through the chart move it there as one
    /// undoable edit.
    #[test]
    fn anchored_text_coordinates_follow_where_it_is_drawn() {
        use crate::widget::test_frames::{chart, frame};
        let day = |bar: i64| DateTime::from_timestamp(1_700_000_000 + bar * 86_400, 0).unwrap();
        let ctx = egui::Context::default();
        let mut chart = chart(&[10.0], &[20.0]);
        let mut text = Drawing::new(0, DrawingToolType::AnchoredText);
        text.text = Some("Anchored".into());
        let id = chart.create_drawing(text, &[(day(50), 15.0)]).unwrap();
        frame(&ctx, &mut chart, 0.0, vec![]);
        // A quarter of a pixel right of bar 50, as a drag or a resize can leave it.
        let pane = chart.get_rendered_price_rect();
        let at = chart.drawings().drawings[0].points[0] + egui::vec2(0.25, 0.0);
        chart.drawings_mut().drawings[0].screen_anchor = Some([
            (at.x - pane.left()) / pane.width(),
            (at.y - pane.top()) / pane.height(),
        ]);
        frame(&ctx, &mut chart, 0.05, vec![]);
        let drawn = chart.drawings().drawings[0].points[0];
        let spacing = chart.state.time_scale().bar_spacing();
        let offset = chart.state.time_scale().right_offset_precise() as f32;
        // Ten more bars of space on the right move every bar ten slots to the left.
        chart.scroll_to_position(offset + 10.0, false);
        frame(&ctx, &mut chart, 0.1, vec![]);
        assert_eq!(chart.drawings().drawings[0].points[0], drawn);
        assert_eq!(chart.drawing_points(id), Some(vec![(day(60), 15.0)]));
        let tab = CoordinatesState::from_drawing(&chart.drawings().drawings[0], &chart);
        let point = &tab.points[0];
        assert_eq!(
            [&point.date, &point.time, &point.price],
            ["2024-01-13", "22:13:20", "15"]
        );

        chart.set_drawing_points(id, &[(day(80), 18.0)]).unwrap();
        frame(&ctx, &mut chart, 0.2, vec![]);
        let moved = chart.drawings().drawings[0].points[0];
        // Bar 60 is under the old x, so bar 80 is twenty slots to the right; 18 is above 15.
        assert!(
            (moved.x - drawn.x - 20.0 * spacing).abs() < 0.5 && moved.y < drawn.y,
            "{moved:?}"
        );
        assert_eq!(chart.drawing_points(id), Some(vec![(day(80), 18.0)]));
        assert!(chart.drawings_mut().undo());
        frame(&ctx, &mut chart, 0.3, vec![]);
        assert_eq!(chart.drawings().drawings[0].points[0], drawn);
        assert_eq!(chart.drawing_points(id), Some(vec![(day(60), 15.0)]));
    }

    /// An anchored text moved to a bar left of the view, through the chart or through the
    /// Coordinates tab, keeps the point it was given until that bar is scrolled into view, is
    /// painted over it inside the pane, and keeps that place in the pane from then on.
    #[test]
    fn anchored_text_moved_out_of_view_takes_its_pane_position_inside_the_pane() {
        use crate::ui::dialogs::drawing_properties::{DrawingId, DrawingProps};
        use crate::widget::test_frames::{chart, frame, shapes};
        let day = |bar: i64| DateTime::from_timestamp(1_700_000_000 + bar * 86_400, 0).unwrap();
        let painted_at = |shapes: &[egui::Shape]| {
            shapes.iter().find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.job.text == "Anchored" => Some(text.pos),
                _ => None,
            })
        };
        for coordinates_tab in [false, true] {
            let ctx = egui::Context::default();
            let mut chart = chart(&[10.0], &[20.0]);
            let mut text = Drawing::new(0, DrawingToolType::AnchoredText);
            text.text = Some("Anchored".into());
            let id = chart.create_drawing(text, &[(day(90), 15.0)]).unwrap();
            frame(&ctx, &mut chart, 0.0, vec![]);
            let start = chart.drawings().drawings[0].points[0];
            let spacing = chart.state.time_scale().bar_spacing();
            if coordinates_tab {
                let mut props = DrawingProps::from_drawing(&chart.drawings().drawings[0], &chart);
                // Bar 0 opens on 2023-11-14, so bar -60 on 2023-09-15 at the same time of day.
                props.coordinates.points[0].date = "2023-09-15".into();
                props.apply_to_chart(DrawingId(id), &mut chart).unwrap();
            } else {
                chart.set_drawing_points(id, &[(day(-60), 15.0)]).unwrap();
            }
            frame(&ctx, &mut chart, 0.1, vec![]);
            let moved = Some(vec![(day(-60), 15.0)]);
            assert_eq!(chart.drawing_points(id), moved, "tab {coordinates_tab}");
            // 100 bars less space on the right move every bar 100 slots to the right: bar -60
            // to where bar 40 was, 50 slots left of bar 90.
            let offset = chart.state.time_scale().right_offset_precise() as f32;
            chart.scroll_to_position(offset - 100.0, false);
            let at = painted_at(&shapes(&ctx, &mut chart, 0.2, vec![]));
            let pane = chart.get_rendered_price_rect();
            assert!(
                at.is_some_and(|at| pane.contains(at)
                    && (at.x - (start.x - 50.0 * spacing)).abs() < 0.5
                    && (at.y - start.y).abs() < 0.5),
                "tab {coordinates_tab}: {at:?} in {pane:?}, from {start:?}"
            );
            assert_eq!(chart.drawing_points(id), moved, "tab {coordinates_tab}");
            // Ten more bars of space on the right put bar -50 under the text, which stays.
            chart.scroll_to_position(offset - 90.0, false);
            assert_eq!(painted_at(&shapes(&ctx, &mut chart, 0.3, vec![])), at);
            assert_eq!(chart.drawing_points(id), Some(vec![(day(-50), 15.0)]));
        }
    }
}
