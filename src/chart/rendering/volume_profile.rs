//! Horizontal price-row histograms shared by drawing and study profiles.

use crate::data::{ProfileDisplay, StudyProfile};
use egui::{Pos2, Rect};
use std::ops::Range;

pub(crate) fn profile_range(coords: &super::ChartMapping) -> Range<usize> {
    coords.x_to_idx(coords.rect.left())..coords.x_to_idx(coords.rect.right()).saturating_add(1)
}

pub(crate) fn profile_span(plot: &StudyProfile, coords: &super::ChartMapping) -> Range<f32> {
    if plot.bars.is_empty() {
        return 0.0..0.0;
    }
    if let Some(share) = plot.strip {
        if share.is_nan() || share <= 0.0 {
            return 0.0..0.0;
        }
        let width = coords.rect.width() * share.min(1.0);
        if plot.right_aligned {
            coords.rect.right() - width..coords.rect.right()
        } else {
            coords.rect.left()..coords.rect.left() + width
        }
    } else {
        coords.idx_to_x(plot.bars.start) - coords.bar_spacing * 0.5
            ..coords.idx_to_x(plot.bars.end - 1) + coords.bar_spacing * 0.5
    }
}

/// From the left edge of a level's first bar to the centre of its last.
pub(crate) fn level_span(
    level: &crate::data::ProfileLevel,
    coords: &super::ChartMapping,
) -> Range<f32> {
    if level.bars.is_empty() {
        return 0.0..0.0;
    }
    coords.idx_to_x(level.bars.start) - coords.bar_spacing * 0.5
        ..coords.idx_to_x(level.bars.end - 1)
}

pub(crate) fn hit_profile(
    point: Pos2,
    study: &dyn crate::studies::Indicator,
    coords: &super::ChartMapping,
    price_to_y: &dyn Fn(f64) -> f32,
) -> Option<usize> {
    let tolerance = crate::chart::hit_test::HIT_TOLERANCE;
    let profiles = study.volume_profiles(profile_range(coords));
    profiles.into_iter().find_map(|plot| {
        let profile = &plot.profile;
        let span = profile_span(&plot, coords);
        if span.start >= span.end {
            return None;
        }
        let in_span = (span.start..=span.end).contains(&point.x);
        // The point of control of a profile of the bars in view crosses the plot, past its rows.
        if !in_span
            && (profile.exposure.is_some()
                || !crate::painting::volume_profile::measures_view(profile, plot.strip.is_some()))
        {
            return None;
        }
        if profile.exposure.is_some() {
            use crate::painting::volume_profile::{
                cumulative_points, exposure_rects, hit_cumulative,
            };
            let on_bar = exposure_rects(
                profile,
                plot.config.display,
                span.clone(),
                plot.width,
                price_to_y,
            )
            .into_iter()
            .any(|(_, rect, _)| rect.expand(tolerance).contains(point));
            return (on_bar
                || hit_cumulative(
                    &cumulative_points(profile, &span, plot.width, price_to_y),
                    point,
                    tolerance,
                )
                .is_some())
            .then(|| {
                coords
                    .x_to_idx(point.x)
                    .clamp(plot.bars.start, plot.bars.end - 1)
            });
        }
        if profile.mirrored {
            return crate::painting::volume_profile::mirrored_rects(
                profile, span, plot.width, price_to_y,
            )
            .into_iter()
            .any(|(_, rect, _)| rect.expand(tolerance).contains(point))
            .then(|| {
                coords
                    .x_to_idx(point.x)
                    .clamp(plot.bars.start, plot.bars.end - 1)
            });
        }
        let (poc, (va_low, va_high)) = profile.poc_and_value_area(plot.config.value_area())?;
        let y_at = |row: usize| price_to_y(profile.low + row as f64 * profile.row_height);
        let levels = crate::painting::volume_profile::marks_levels(profile);
        let on_poc = plot.config.show_poc
            && levels
            && (point.y - (y_at(poc) + y_at(poc + 1)) * 0.5).abs() <= tolerance;
        // Value area lines select only where they are painted.
        let on_value_area = in_span
            && levels
            && [
                (
                    y_at(va_high + 1),
                    plot.config.show_value_area_lines || plot.config.show_value_area_high,
                ),
                (
                    y_at(va_low),
                    plot.config.show_value_area_lines || plot.config.show_value_area_low,
                ),
            ]
            .into_iter()
            .any(|(y, shown)| shown && (point.y - y).abs() <= tolerance);
        let on_row = plot.config.show_rows
            && profile.volume.iter().enumerate().any(|(row, &volume)| {
                let amount = if plot.config.display == ProfileDisplay::Delta {
                    (profile.up[row] - profile.down[row]).abs()
                } else {
                    volume
                };
                if amount <= 0.0 {
                    return false;
                }
                let width =
                    (amount / profile.volume[poc]) as f32 * (span.end - span.start) * plot.width;
                let left = if plot.right_aligned {
                    span.end - width
                } else {
                    span.start
                };
                let (a, b) = (y_at(row), y_at(row + 1));
                let top = a.min(b);
                let bottom = a.max(b);
                let bottom = bottom - ((bottom - top) * 0.5).min(1.0);
                Rect::from_min_max(Pos2::new(left, top), Pos2::new(left + width, bottom))
                    .expand(tolerance)
                    .contains(point)
            });
        (on_row || on_poc || on_value_area).then(|| {
            coords
                .x_to_idx(point.x)
                .clamp(plot.bars.start, plot.bars.end - 1)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{VolumeProfile, VolumeProfileConfig};
    use crate::model::Bar;
    use crate::scales::{PriceMap, PriceRange, PriceTransform};

    #[test]
    fn profile_geometry_keeps_its_bar_anchors_outside_the_view() {
        let config = VolumeProfileConfig::new(2, 0.7).unwrap();
        let profile = VolumeProfile::from_bars(
            &[Bar::new(
                chrono::DateTime::UNIX_EPOCH,
                10.0,
                12.0,
                10.0,
                12.0,
                10.0,
            )],
            config,
        )
        .unwrap();
        let rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 200.0));
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(9.0, 13.0),
            0.0,
            200.0,
            false,
        );
        let coords = super::super::ChartMapping {
            base_idx: 9,
            ..super::super::ChartMapping::new(rect, 40.0, 0, 0, 0.0, price)
        };
        // Session bars, placement, optional viewport strip and expected uncut span.
        for (bars, right_aligned, strip, expected) in [
            (0..10, false, None, -1.0..399.0),
            (0..10, true, None, -1.0..399.0),
            (0..12, false, None, -1.0..479.0),
            (0..12, true, None, -1.0..479.0),
            (0..1, false, None, -1.0..39.0),
            (0..10, false, Some(0.3), 0.0..120.0),
            (0..10, true, Some(0.3), 280.0..400.0),
        ] {
            let plot = StudyProfile {
                bars,
                profile: std::sync::Arc::new(profile.clone()),
                config,
                color: [0, 0, 0, 255],
                strip,
                width: 0.3,
                right_aligned,
                volume_decimals: None,
            };
            let span = profile_span(&plot, &coords);
            assert!(
                (span.start - expected.start).abs() < 1e-3
                    && (span.end - expected.end).abs() < 1e-3,
                "{span:?} != {expected:?}",
            );
        }
    }
}
