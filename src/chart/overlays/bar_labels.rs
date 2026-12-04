//! Optional execution totals on ordinary time charts.

use super::FootprintConfig;
use super::footprint::ladder_text;
use crate::chart::coords::ChartMapping;
use crate::data::FootprintView;
use crate::model::Bar;
use egui::{FontId, Painter, Rect, pos2};

pub(crate) fn render_bar_labels(
    painter: &Painter,
    mapping: &ChartMapping,
    bars: &[Bar],
    flow: FootprintView<'_>,
    config: &FootprintConfig,
    shown: [bool; 2],
) {
    // Avoid formatting thousands of values when even a short number cannot fit.
    if mapping.bar_spacing < 24.0 || !mapping.bar_spacing.is_finite() || shown == [false; 2] {
        return;
    }
    let clip = mapping.rect.intersect(painter.clip_rect());
    let painter = painter.with_clip_rect(clip);
    let first = mapping
        .x_to_idx(clip.left())
        .saturating_sub(1)
        .min(bars.len());
    let end = mapping
        .x_to_idx(clip.right())
        .saturating_add(2)
        .min(bars.len());
    let mut text_config = config.clone();
    text_config.show_zero = true;
    for (index, bar) in bars.iter().enumerate().take(end).skip(first) {
        // A partial history cannot supply a whole bar's total or delta.
        let Some(source) = flow.complete_bar_at(bar.time) else {
            continue;
        };
        let delta = source.delta();
        let color = if delta > 0.0 {
            config.ask_color
        } else if delta < 0.0 {
            config.bid_color
        } else {
            config.text_color
        };
        let values = [(source.volume(), config.text_color), (delta, color)];
        let mut galleys = Vec::new();
        for ((value, color), enabled) in values.into_iter().zip(shown) {
            if enabled {
                let text = ladder_text(value, &text_config, true);
                galleys.push(painter.layout_no_wrap(text, FontId::proportional(11.0), color));
            }
        }
        let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
        let height = galleys.iter().map(|g| g.size().y).sum::<f32>() + 2.0;
        if width + 4.0 > mapping.bar_spacing {
            continue;
        }
        let (a, b) = (mapping.price_to_y(bar.low), mapping.price_to_y(bar.high));
        if !a.is_finite() || !b.is_finite() {
            continue;
        }
        let x = mapping.idx_to_x(index);
        let top = if a.min(b) - height - 4.0 >= clip.top() {
            a.min(b) - height - 4.0
        } else {
            a.max(b) + 4.0
        };
        let bounds = Rect::from_min_size(pos2(x - width * 0.5, top), egui::vec2(width, height));
        if !clip.contains_rect(bounds) {
            continue;
        }
        let mut y = top;
        for galley in galleys {
            let color = galley.job.sections[0].format.color;
            let pos = pos2(x - galley.size().x * 0.5, y);
            y += galley.size().y + 2.0;
            painter.galley(pos, galley, color);
        }
    }
}
