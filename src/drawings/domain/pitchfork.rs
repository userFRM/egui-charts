//! Saved level and background settings for the pitchfork tools.

use crate::model::LineStyle;
use serde::{Deserialize, Serialize};

/// A multiple of the median-to-tine distance, mirrored on both sides of the median.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PitchforkLevel {
    /// Distance multiple: 0 is the median and 1 is the pair of tines.
    pub value: f32,
    /// Whether the level and its adjacent bands are drawn.
    pub visible: bool,
    /// Line colour as RGBA.
    pub color: [u8; 4],
    /// Stroke style of this level.
    pub line_style: LineStyle,
    /// Stroke width in points. `None` inherits the drawing width, as older files do.
    #[serde(default)]
    pub width: Option<f32>,
}

/// The pitchfork's level lines, the fill between adjacent levels and their reach.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PitchforkConfig {
    /// Levels, ordered by distance when rendered; negative and non-finite values are ignored.
    pub levels: Vec<PitchforkLevel>,
    /// Whether bands between adjacent visible levels are filled.
    pub show_background: bool,
    /// Band opacity, from 0 to 255.
    pub background_opacity: u8,
    /// Whether levels and bands run forward to the pane edge. Off ends each at the median's
    /// length past its start: from the median's origin to the second and third anchors' midpoint,
    /// or for the inside fork from the first leg's midpoint to the third anchor. Extend left and
    /// right still reach back to the pane edge. The pitchfan ignores it. New forks start with it
    /// off; forks saved without it extend.
    #[serde(default = "super::drawing::enabled")]
    pub extend_lines: bool,
}

impl Default for PitchforkConfig {
    /// The median in red and nine levels in their own colours, of which 0.5 and 1 are shown,
    /// with bands at 20%, each line and band ending the median's length past its start.
    fn default() -> Self {
        use super::drawing::{BLUE, CYAN, PINK, PURPLE, RED, TEAL};
        let level = |value, color, visible| PitchforkLevel {
            value,
            visible,
            color,
            line_style: LineStyle::Solid,
            width: None,
        };
        Self {
            levels: vec![
                level(0.0, RED, true),
                level(0.25, [255, 183, 77, 255], false),
                level(0.382, [129, 199, 132, 255], false),
                level(0.5, TEAL, true),
                level(0.618, TEAL, false),
                level(0.75, CYAN, false),
                level(1.0, BLUE, true),
                level(1.5, PURPLE, false),
                level(1.75, PINK, false),
                level(2.0, [247, 124, 128, 255], false),
            ],
            show_background: true,
            background_opacity: 51,
            extend_lines: false,
        }
    }
}

impl PitchforkConfig {
    /// The levels a new `tool` starts with: the defaults, with the pitchfan's 0.5 level in cyan.
    /// The pitchfan ignores Extend lines and keeps it on, as earlier pitchfans were saved.
    pub(crate) fn for_tool(tool: super::DrawingToolType) -> Self {
        let mut config = Self::default();
        if tool == super::DrawingToolType::Pitchfan {
            let half = config.levels.iter_mut().find(|level| level.value == 0.5);
            if let Some(level) = half {
                level.color = super::drawing::CYAN;
            }
            config.extend_lines = true;
        }
        config
    }

    /// The levels of pitchforks saved without a config: 0, 0.5, 1 and 1.5, all shown, with
    /// faint bands. Renderers draw them in the drawing colour.
    pub(crate) fn legacy() -> Self {
        Self {
            levels: [0.0, 0.5, 1.0, 1.5]
                .map(|value| PitchforkLevel {
                    value,
                    visible: true,
                    color: [33, 150, 243, 255],
                    line_style: LineStyle::Solid,
                    width: None,
                })
                .to_vec(),
            show_background: true,
            background_opacity: 20,
            extend_lines: true,
        }
    }
}

#[cfg(feature = "ui")]
impl super::Drawing {
    /// Give a fork one colour, as its shared colour control does. `hue` sets the red, green and
    /// blue and `opacity` the alpha of the drawing colour and of every level, shown or hidden,
    /// and with the levels the construction legs and the bands between them; a part left `None`
    /// keeps each colour's own. Picking a hue turns [`Self::theme_shade`] off so every level and
    /// band paints in the exact chosen RGB rather than shading only levels whose default colour
    /// matched that hue. A fork saved without levels is painted in the drawing colour alone, so
    /// only that changes and it still saves without levels. Level values, visibility, widths and
    /// patterns and the band opacity stay.
    pub(crate) fn recolor_fork(&mut self, hue: Option<[u8; 3]>, opacity: Option<u8>) {
        if hue.is_some() {
            self.theme_shade = false;
        }
        let levels = self
            .pitchfork
            .iter_mut()
            .flat_map(|config| &mut config.levels)
            .map(|level| &mut level.color);
        for color in std::iter::once(&mut self.color).chain(levels) {
            if let Some(hue) = hue {
                color[..3].copy_from_slice(&hue);
            }
            if let Some(opacity) = opacity {
                color[3] = opacity;
            }
        }
    }
}

#[cfg(all(test, feature = "ui"))]
mod tests {
    use super::super::{ChartPoint, Drawing, DrawingToolType};
    use crate::drawings::rendering::ChartView;
    use crate::theme::Theme;
    use egui::{Color32, Pos2, Rect, Shape};

    /// A recoloured pitchfork paints every visible level line, construction leg and band in the
    /// exact chosen RGB on both light and dark themes rather than shading only levels whose
    /// default colour matched that hue.
    #[test]
    fn recolor_fork_paints_exact_chosen_rgb_on_light_and_dark_themes() {
        fn collect(shape: &Shape, out: &mut Vec<Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => out.push(shape.clone()),
            }
        }
        let pane = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        for (label, theme, hue, show_1_5) in [
            ("light teal", Theme::light(), [8, 153, 129], false),
            ("light red", Theme::light(), [242, 54, 69], false),
            ("dark purple", Theme::dark(), [156, 39, 176], true),
        ] {
            let mut fork = Drawing::new(1, DrawingToolType::Pitchfork);
            fork.chart_points = [(100.0, 300.0), (200.0, 220.0), (280.0, 340.0)]
                .map(|(bar, price)| ChartPoint::new(bar, price))
                .to_vec();
            fork.update_screen_coords(|x| x, |p| p as f32);
            if show_1_5 {
                let level = fork
                    .pitchfork
                    .as_mut()
                    .unwrap()
                    .levels
                    .iter_mut()
                    .find(|level| level.value == 1.5)
                    .unwrap();
                level.visible = true;
            }
            let band_alpha = fork.pitchfork.as_ref().unwrap().background_opacity;
            fork.recolor_fork(Some(hue), None);

            let ctx = egui::Context::default();
            crate::theme::apply_to_egui(&ctx, &theme);
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(pane),
                    ..Default::default()
                },
                |ui| {
                    fork.render_with_selection(
                        ui.painter(),
                        pane,
                        &ChartView {
                            price_formatter: None,
                            thousands_sep: None,
                            time_formatter: None,
                            bar_seconds: 0,
                            instrument: None,
                            bars: &[],
                            revision: 0,
                            bar_to_x: &|x| x,
                            bar_spacing: 1.0,
                            price_to_y: &|p| p as f32,
                            y_to_price: &f64::from,
                            time_axis: true,
                            executions: None,
                            timeframe: None,
                            finer: &[],
                        },
                        false,
                    );
                },
            );
            let mut shapes = Vec::new();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut shapes);
            }
            output.drop_without_applying_deltas();

            let want_line = Color32::from_rgb(hue[0], hue[1], hue[2]);
            let want_band = Color32::from_rgba_unmultiplied(hue[0], hue[1], hue[2], band_alpha);
            let (mut lines, mut bands) = (0usize, 0usize);
            for shape in &shapes {
                match shape {
                    Shape::LineSegment { stroke, .. } => {
                        lines += 1;
                        assert_eq!(
                            stroke.color, want_line,
                            "{label}: line stroke should match chosen RGB"
                        );
                    }
                    Shape::Path(path) if path.fill != Color32::TRANSPARENT => {
                        bands += 1;
                        assert_eq!(
                            path.fill, want_band,
                            "{label}: band fill should match chosen RGB"
                        );
                    }
                    _ => {}
                }
            }
            assert!(lines > 0, "{label}: expected painted fork lines");
            assert!(bands > 0, "{label}: expected painted fork bands");
        }
    }
}
