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
    /// keeps each colour's own. A fork saved without levels is painted in the drawing colour
    /// alone, so only that changes and it still saves without levels. Level values, visibility,
    /// widths and patterns and the band opacity stay.
    pub(crate) fn recolor_fork(&mut self, hue: Option<[u8; 3]>, opacity: Option<u8>) {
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
