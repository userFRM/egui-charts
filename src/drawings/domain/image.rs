//! Size, opacity and angle of the image tool's frame.

use serde::{Deserialize, Serialize};

/// Size, opacity and angle of an [`Image`](crate::drawings::DrawingToolType::Image) drawing's frame.
///
/// The upright frame's top-left corner is the drawing's anchor. Its size is in points, so the
/// picture keeps its size and proportions when the chart zooms or scrolls.
///
/// ```
/// use egui_charts::drawings::{Drawing, DrawingToolType, ImageConfig};
///
/// let mut image = ImageConfig::default();
/// image.size = Some([240.0, 135.0]);
/// image.opacity = 200;
/// image.angle = 30.0;
/// let mut drawing = Drawing::new(1, DrawingToolType::Image);
/// drawing.image = Some(image);
/// assert_eq!(drawing.image.unwrap().angle, 30.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ImageConfig {
    /// Width and height of the frame in points, each from 1 to 10,000. `None` draws the
    /// default 120 x 90 frame with the picture fitted inside it, as before frames were sized.
    pub size: Option<[f32; 2]>,
    /// Opacity of the picture, from 0 (hidden) to 255 (opaque). The border and the
    /// placeholder are not affected.
    pub opacity: u8,
    /// Clockwise turn of the picture and its frame about the frame's centre, in degrees; 0 is
    /// upright. The handles and the area that selects the drawing turn with it, and the anchor
    /// stays the top-left corner of the upright frame. The rotation handle and the settings store
    /// values from 0 up to 360; any finite value draws, and a non-finite one draws upright and
    /// cannot be saved. Images saved without it load upright.
    pub angle: f32,
}

impl Default for ImageConfig {
    fn default() -> Self {
        Self {
            size: None,
            opacity: 255,
            angle: 0.0,
        }
    }
}

impl ImageConfig {
    /// Clockwise radians for painting; a non-finite angle draws upright.
    pub(crate) fn radians(self) -> f32 {
        if self.angle.is_finite() {
            self.angle.to_radians()
        } else {
            0.0
        }
    }

    /// Stores a clockwise angle in degrees in [0, 360).
    pub(crate) fn set_angle(&mut self, degrees: f32) {
        let degrees = degrees.rem_euclid(360.0);
        // A negative value just below zero can round its remainder up to 360.
        self.angle = if degrees < 360.0 { degrees } else { 0.0 };
    }
}
