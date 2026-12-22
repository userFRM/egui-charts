//! Behavioral queries for [`DrawingToolType`].
//!
//! Provides methods that describe *how* each tool type behaves: whether it is
//! a cursor, what interaction mode it uses, and how many points it requires.

use super::{DrawingInteractionMode, DrawingToolType};

impl DrawingToolType {
    /// Returns `true` if this tool is a cursor/utility tool rather than a
    /// drawing tool.
    ///
    /// Cursor tools (`CrossCursor`, `DotCursor`, `ArrowCursor`, `Eraser`)
    /// do not create `Drawing` objects. They modify
    /// the cursor appearance or provide utility functions (e.g., erasing).
    #[inline]
    pub fn is_cursor(&self) -> bool {
        matches!(
            self,
            Self::CrossCursor | Self::DotCursor | Self::ArrowCursor | Self::Eraser
        )
    }

    /// Whether the renderer paints a filled area that takes the drawing's fill colour.
    pub fn supports_fill(&self) -> bool {
        !matches!(
            self,
            Self::CrossCursor
                | Self::DotCursor
                | Self::ArrowCursor
                | Self::Eraser
                | Self::TrendLine
                | Self::TrendAngle
                | Self::InfoLine
                | Self::ABCDPattern
                | Self::ThreeDrivesPattern
                | Self::ElliottImpulse
                | Self::ElliottCorrection
                | Self::ElliottTriangle
                | Self::ElliottDoubleCombo
                | Self::ElliottTripleCombo
                | Self::GannFan
                | Self::GannBox
                | Self::GannSquare
                | Self::GannFixed
                | Self::Ray
                | Self::ExtendedLine
                | Self::HorizontalLine
                | Self::HorizontalRay
                | Self::VerticalLine
                | Self::CrossLine
                | Self::FibonacciRetracement
                | Self::FibonacciExtension
                | Self::FibonacciTimeZones
                | Self::TrendBasedFibTime
                | Self::FibonacciCircles
                | Self::FibonacciSpiral
                | Self::FibonacciSpeedResistanceArcs
                | Self::FibonacciWedge
                // Projections fill their sectors from their own settings.
                | Self::ProjectionTool
                // Forecasts colour their cards and badges from their own settings.
                | Self::Forecast
                // Forks fill their bands from their level settings.
                | Self::Pitchfork
                | Self::SchiffPitchfork
                | Self::ModifiedSchiffPitchfork
                | Self::InsidePitchfork
                | Self::Pitchfan
                | Self::GhostFeed
                | Self::BarsPattern
                | Self::LongPos
                | Self::ShortPos
                | Self::AnchoredVWAP
                | Self::FixedRangeVolumeProfile
                | Self::AnchoredVolumeProfile
                | Self::Highlighter
                | Self::ArrowMarker
                | Self::Arrow
                | Self::Path
                | Self::CyclicLines
                | Self::SineLine
                // Text boxes are coloured with their background, in the Text tab.
                | Self::TextLabel
                | Self::AnchoredText
                | Self::AnchoredNote
                | Self::FontIcon
                | Self::ArrowMarkUp
                | Self::ArrowMarkDown
                | Self::ArrowMarkLeft
                | Self::ArrowMarkRight
                | Self::Sticker
                // A picture covers its frame, and its placeholder follows the theme.
                | Self::Image
        )
    }

    /// Whether the drawing's left and right extension flags change its geometry.
    pub fn supports_extend(&self) -> bool {
        matches!(
            self,
            Self::TrendLine
                | Self::Ray
                | Self::ExtendedLine
                | Self::Curve
                | Self::DoubleCurve
                | Self::Rect
                | Self::InfoLine
                | Self::TrendAngle
                | Self::Arrow
                | Self::ParallelChannel
                | Self::FlatTopBottom
                | Self::DisjointChannel
                | Self::PriceRange
                | Self::DateAndPriceRange
                | Self::Pitchfork
                | Self::SchiffPitchfork
                | Self::ModifiedSchiffPitchfork
                | Self::InsidePitchfork
                | Self::RegressionTrend
        )
    }

    /// Whether the drawing is a text annotation, whose text is its content.
    pub(crate) fn is_text_annotation(&self) -> bool {
        matches!(
            self,
            Self::TextLabel
                | Self::AnchoredText
                | Self::Note
                | Self::AnchoredNote
                | Self::Callout
                | Self::FlagNote
                | Self::Table
                | Self::Tweet
                | Self::Idea
        )
    }

    /// Whether the renderer displays the drawing's editable text.
    pub fn supports_text(&self) -> bool {
        self.is_text_annotation()
            || matches!(
                self,
                Self::PriceNote
                    | Self::Comment
                    | Self::Signpost
                    | Self::TrendLine
                    | Self::Ray
                    | Self::InfoLine
                    | Self::ExtendedLine
                    | Self::HorizontalLine
                    | Self::HorizontalRay
                    | Self::VerticalLine
                    | Self::CrossLine
                    | Self::ParallelChannel
                    | Self::RegressionTrend
                    | Self::FlatTopBottom
                    | Self::DisjointChannel
                    | Self::Rect
                    | Self::Circle
                    | Self::Ellipse
                    | Self::PriceRange
                    | Self::DateRange
                    | Self::DateAndPriceRange
                    | Self::Arrow
                    | Self::ArrowMarker
                    | Self::ArrowMarkUp
                    | Self::ArrowMarkDown
                    | Self::ArrowMarkLeft
                    | Self::ArrowMarkRight
            )
    }

    /// Whether the renderer draws the drawing's line start and line end styles.
    pub fn supports_line_ends(&self) -> bool {
        matches!(
            self,
            Self::TrendLine
                | Self::Ray
                | Self::ExtendedLine
                | Self::InfoLine
                | Self::TrendAngle
                | Self::HorizontalLine
                | Self::HorizontalRay
                | Self::VerticalLine
                | Self::Arrow
                | Self::Path
                | Self::Polyline
                | Self::FlatTopBottom
                | Self::DisjointChannel
                | Self::Curve
                | Self::DoubleCurve
                | Self::Brush
        )
    }

    /// Whether the renderer draws a middle line when the drawing's middle line flag is on.
    pub fn supports_middle_line(&self) -> bool {
        matches!(self, Self::Rect | Self::ParallelChannel)
    }

    /// Whether the renderer shows the drawing's line measurements and midpoint.
    pub fn supports_line_measurements(&self) -> bool {
        matches!(
            self,
            Self::TrendLine
                | Self::Ray
                | Self::ExtendedLine
                | Self::InfoLine
                | Self::TrendAngle
                | Self::Arrow
        )
    }

    /// Whether the renderer draws the drawing's line width, so the Style tab and the floating
    /// toolbar offer it. Cards keep their fixed borders.
    pub fn supports_line_width(&self) -> bool {
        self.draws_line() && !matches!(self, Self::Image | Self::Tweet | Self::Idea)
    }

    /// Whether the renderer draws the drawing's line style, so the Style tab and the floating
    /// toolbar offer it. Pitchfork levels, the regression trend's lines and the projection's sector
    /// and levels set their own.
    pub fn supports_line_style(&self) -> bool {
        self.draws_line()
            && !matches!(
                self,
                Self::Pitchfork
                    | Self::SchiffPitchfork
                    | Self::ModifiedSchiffPitchfork
                    | Self::InsidePitchfork
                    | Self::Pitchfan
                    | Self::RegressionTrend
                    | Self::ProjectionTool
            )
    }

    /// Whether the renderer paints the drawing's colour, so the Style tab and the floating
    /// toolbar offer it. Post and idea cards follow the theme, a sticker's art and the ghost
    /// feed's candles keep their own colours, the pitchfan, Gann squares and fans, the Fib channel
    /// and the Fib speed resistance fan draw each level in its own colour, and a position draws in
    /// its target and stop colours. Pitchforks draw each level in its own colour too and take one
    /// colour for all of them from their shared colour control.
    pub fn supports_color(&self) -> bool {
        !self.is_cursor()
            && !matches!(
                self,
                Self::Tweet
                    | Self::Idea
                    | Self::Sticker
                    | Self::GhostFeed
                    | Self::Pitchfork
                    | Self::SchiffPitchfork
                    | Self::ModifiedSchiffPitchfork
                    | Self::InsidePitchfork
                    | Self::Pitchfan
                    | Self::GannSquare
                    | Self::GannFixed
                    | Self::GannFan
                    | Self::FibonacciChannel
                    | Self::FibonacciSpeedFan
                    | Self::LongPos
                    | Self::ShortPos
            )
    }

    /// Whether one colour control recolours every level line, construction leg and band of the
    /// drawing at once, beside each level's own colour: the four pitchforks, which
    /// [`Self::supports_color`] leaves out because their levels paint in their own colours.
    #[cfg(feature = "ui")]
    pub(crate) fn has_shared_level_color(&self) -> bool {
        matches!(
            self,
            Self::Pitchfork
                | Self::SchiffPitchfork
                | Self::ModifiedSchiffPitchfork
                | Self::InsidePitchfork
        )
    }

    /// Whether the drawing paints lines in the common width or style. Cursors, solid marks,
    /// annotations with fixed borders or guides, icons, stickers and the ghost feed do not, nor do
    /// tools whose levels or zones set every line's width and style.
    fn draws_line(&self) -> bool {
        !matches!(
            self,
            Self::CrossCursor
                | Self::DotCursor
                | Self::ArrowCursor
                | Self::Eraser
                | Self::TextLabel
                | Self::AnchoredText
                | Self::Note
                | Self::PriceNote
                | Self::AnchoredNote
                | Self::Table
                | Self::Comment
                | Self::PriceLabel
                | Self::Signpost
                | Self::FlagNote
                | Self::ArrowMarker
                | Self::ArrowMarkUp
                | Self::ArrowMarkDown
                | Self::ArrowMarkLeft
                | Self::ArrowMarkRight
                | Self::FontIcon
                | Self::Sticker
                | Self::GhostFeed
                | Self::FibonacciChannel
                | Self::FibonacciSpeedFan
                | Self::LongPos
                | Self::ShortPos
        )
    }

    /// Whether the drawing's text follows the Show text switch, `marker.show_text`: a horizontal
    /// line, a horizontal ray, an arrow mark and the parallel, flat top/bottom and disjoint
    /// channels. A pin's popup reads the same switch itself; other tools always show their text.
    #[cfg(feature = "drawings")]
    pub(crate) fn has_text_switch(&self) -> bool {
        matches!(
            self,
            Self::HorizontalLine
                | Self::HorizontalRay
                | Self::ArrowMarkUp
                | Self::ArrowMarkDown
                | Self::ArrowMarkLeft
                | Self::ArrowMarkRight
                | Self::ParallelChannel
                | Self::FlatTopBottom
                | Self::DisjointChannel
        )
    }

    /// Whether a double click edits the drawing's text in place instead of opening its settings.
    pub fn edits_text_inline(&self) -> bool {
        self.is_text_annotation()
            || matches!(
                self,
                Self::Image | Self::PriceNote | Self::Comment | Self::Signpost
            )
    }

    /// Returns the [`DrawingInteractionMode`] that governs how mouse input is
    /// captured when creating a drawing of this type.
    ///
    /// See [`DrawingInteractionMode`] for details on each mode.
    pub fn interaction_mode(&self) -> DrawingInteractionMode {
        match self {
            // Cursors - not drawing tools
            Self::CrossCursor | Self::DotCursor | Self::ArrowCursor | Self::Eraser => {
                DrawingInteractionMode::NotDrawing
            }

            // Single-click tools
            Self::LongPos
            | Self::ShortPos
            | Self::HorizontalLine
            | Self::VerticalLine
            | Self::CrossLine
            | Self::HorizontalRay
            | Self::TextLabel
            | Self::AnchoredText
            | Self::AnchoredNote
            | Self::PriceLabel
            | Self::FlagNote
            | Self::ArrowMarkUp
            | Self::ArrowMarkDown
            | Self::ArrowMarkLeft
            | Self::ArrowMarkRight
            | Self::Sticker
            | Self::AnchoredVWAP
            | Self::AnchoredVolumeProfile
            | Self::Table
            | Self::Comment
            | Self::FontIcon
            | Self::Image
            | Self::Tweet
            | Self::Idea => DrawingInteractionMode::SingleClick,

            // Drag-to-draw tools also accept two successive clicks.
            Self::Rect
            | Self::Circle
            | Self::Ellipse
            | Self::Measure
            | Self::PriceRange
            | Self::DateRange
            | Self::DateAndPriceRange
            | Self::GannBox
            | Self::GannSquare
            | Self::GannFixed
            | Self::Forecast
            | Self::FixedRangeVolumeProfile
            | Self::FibonacciRetracement
            | Self::FibonacciSpeedResistanceArcs
            | Self::FibonacciTimeZones
            | Self::FibonacciCircles
            | Self::FibonacciSpeedFan
            | Self::FibonacciSpiral
            | Self::GannFan
            | Self::RegressionTrend
            | Self::CyclicLines
            | Self::TimeCycles
            | Self::SineLine
            | Self::Callout
            | Self::Arrow => DrawingInteractionMode::DragToDraw,

            // Continuous drawing tools
            Self::Brush | Self::Highlighter => DrawingInteractionMode::ContinuousDraw,

            // Multi-point tools
            Self::RotatedRect
            | Self::Arc
            | Self::Sector
            | Self::FibonacciExtension
            | Self::FibonacciWedge
            | Self::TrendBasedFibTime
            | Self::Pitchfan
            | Self::Curve
            | Self::DoubleCurve
            | Self::ProjectionTool
            | Self::Polyline
            | Self::Path
            | Self::Triangle
            | Self::ParallelChannel
            | Self::FlatTopBottom
            | Self::DisjointChannel
            | Self::FibonacciChannel
            | Self::Pitchfork
            | Self::SchiffPitchfork
            | Self::ModifiedSchiffPitchfork
            | Self::InsidePitchfork
            | Self::XABCDPattern
            | Self::CypherPattern
            | Self::HeadAndShoulders
            | Self::ABCDPattern
            | Self::TrianglePattern
            | Self::ThreeDrivesPattern
            | Self::ElliottImpulse
            | Self::ElliottCorrection
            | Self::ElliottTriangle
            | Self::ElliottDoubleCombo
            | Self::ElliottTripleCombo
            | Self::GhostFeed => DrawingInteractionMode::MultiPoint,

            // Click-click tools
            Self::BarsPattern
            | Self::ArrowMarker
            | Self::Note
            | Self::Signpost
            | Self::PriceNote
            | Self::TrendLine
            | Self::Ray
            | Self::InfoLine
            | Self::ExtendedLine
            | Self::TrendAngle => DrawingInteractionMode::ClickClick,
        }
    }

    /// Anchors a drawing of this tool needs to be drawn and selected: what its renderer reads, not
    /// what the toolbar collects, so a drawing finished early or saved by an earlier release
    /// still counts. Tools without a meaningful partial construction require all their
    /// geometry anchors; the other multi-point tools can draw partial paths.
    #[cfg(feature = "drawings")]
    pub(crate) fn anchors_needed(&self) -> usize {
        match self {
            Self::ParallelChannel
            | Self::RotatedRect
            | Self::FibonacciWedge
            | Self::Pitchfork
            | Self::SchiffPitchfork
            | Self::ModifiedSchiffPitchfork
            | Self::InsidePitchfork
            | Self::Pitchfan
            | Self::Sector => 3,
            Self::DoubleCurve => 4,
            Self::Triangle
            | Self::FlatTopBottom
            | Self::DisjointChannel
            | Self::Polyline
            | Self::Path
            | Self::GhostFeed
            | Self::XABCDPattern
            | Self::CypherPattern
            | Self::HeadAndShoulders
            | Self::ABCDPattern
            | Self::TrianglePattern
            | Self::ThreeDrivesPattern
            | Self::ElliottImpulse
            | Self::ElliottCorrection
            | Self::ElliottDoubleCombo
            | Self::ElliottTripleCombo => 1,
            Self::ElliottTriangle => 6,
            // Saved before the label had its own anchor.
            Self::Note | Self::Signpost => 1,
            _ if self.interaction_mode() == DrawingInteractionMode::SingleClick => 1,
            _ => 2,
        }
    }

    /// Returns the number of points placed to complete a drawing of this type, or `None` for
    /// tools with no fixed count (`Polyline`, `Path`, `Brush`, cursors). Some tools store more
    /// anchors than they are placed with: a long or short position adds its target and stop,
    /// three anchors in all, and a curve and a double curve add their controls between their
    /// ends, three and four. A bars pattern adds its copy anchor, three anchors in all.
    ///
    /// | Mode | Typical count |
    /// |---|---|
    /// | `SingleClick` | 1 |
    /// | `ClickClick` / `DragToDraw` | 2 |
    /// | `MultiPoint` | 2 to 7 depending on tool |
    /// | `ContinuousDraw` | `None` (unlimited) |
    /// | `NotDrawing` | `None` |
    pub fn required_points(&self) -> Option<usize> {
        match self.interaction_mode() {
            DrawingInteractionMode::SingleClick => Some(1),
            DrawingInteractionMode::ClickClick | DrawingInteractionMode::DragToDraw => Some(2),
            DrawingInteractionMode::MultiPoint => {
                // Multi-point tools have varying requirements
                match self {
                    Self::Curve | Self::DoubleCurve => Some(2),
                    Self::FibonacciExtension
                    | Self::FibonacciWedge
                    | Self::TrendBasedFibTime
                    | Self::Pitchfan
                    | Self::Arc
                    | Self::Sector
                    | Self::RotatedRect
                    | Self::ProjectionTool
                    | Self::FlatTopBottom
                    | Self::DisjointChannel
                    | Self::FibonacciChannel
                    | Self::Triangle
                    | Self::ParallelChannel
                    | Self::Pitchfork
                    | Self::SchiffPitchfork
                    | Self::ModifiedSchiffPitchfork
                    | Self::InsidePitchfork => Some(3),
                    Self::ABCDPattern
                    | Self::ElliottCorrection
                    | Self::ElliottDoubleCombo
                    | Self::TrianglePattern => Some(4),
                    Self::XABCDPattern | Self::CypherPattern => Some(5),
                    Self::ElliottImpulse | Self::ElliottTriangle | Self::ElliottTripleCombo => {
                        Some(6)
                    }
                    Self::HeadAndShoulders | Self::ThreeDrivesPattern => Some(7),
                    // Polyline, Path and Ghost Feed have no fixed limit
                    _ => None,
                }
            }
            DrawingInteractionMode::ContinuousDraw => None,
            DrawingInteractionMode::NotDrawing => None,
        }
    }
}

#[cfg(all(test, feature = "drawings"))]
mod tests {
    use super::*;

    #[test]
    fn placement_collects_every_construction_anchor() {
        use DrawingToolType::*;
        for (tool, mode, count) in [
            (FibonacciExtension, DrawingInteractionMode::MultiPoint, 3),
            (TrendBasedFibTime, DrawingInteractionMode::MultiPoint, 3),
            (FibonacciWedge, DrawingInteractionMode::MultiPoint, 3),
            (Pitchfan, DrawingInteractionMode::MultiPoint, 3),
            (Arc, DrawingInteractionMode::MultiPoint, 3),
            (Sector, DrawingInteractionMode::MultiPoint, 3),
            (ArrowMarkLeft, DrawingInteractionMode::SingleClick, 1),
            (ArrowMarkRight, DrawingInteractionMode::SingleClick, 1),
            (Sticker, DrawingInteractionMode::SingleClick, 1),
            (RotatedRect, DrawingInteractionMode::MultiPoint, 3),
            (ProjectionTool, DrawingInteractionMode::MultiPoint, 3),
            (FlatTopBottom, DrawingInteractionMode::MultiPoint, 3),
            (DisjointChannel, DrawingInteractionMode::MultiPoint, 3),
            (FibonacciChannel, DrawingInteractionMode::MultiPoint, 3),
            (Curve, DrawingInteractionMode::MultiPoint, 2),
            (DoubleCurve, DrawingInteractionMode::MultiPoint, 2),
            (TrianglePattern, DrawingInteractionMode::MultiPoint, 4),
            (ThreeDrivesPattern, DrawingInteractionMode::MultiPoint, 7),
            (ElliottDoubleCombo, DrawingInteractionMode::MultiPoint, 4),
            (ElliottTriangle, DrawingInteractionMode::MultiPoint, 6),
            (ElliottTripleCombo, DrawingInteractionMode::MultiPoint, 6),
            (Note, DrawingInteractionMode::ClickClick, 2),
            (Signpost, DrawingInteractionMode::ClickClick, 2),
            (PriceNote, DrawingInteractionMode::ClickClick, 2),
            (ArrowMarker, DrawingInteractionMode::ClickClick, 2),
            (LongPos, DrawingInteractionMode::SingleClick, 1),
            (ShortPos, DrawingInteractionMode::SingleClick, 1),
            (GhostFeed, DrawingInteractionMode::MultiPoint, 5),
        ] {
            assert_eq!(tool.interaction_mode(), mode, "{tool:?}");
            let required = if tool == GhostFeed { None } else { Some(count) };
            assert_eq!(tool.required_points(), required, "{tool:?}");
            let mut manager = crate::drawings::DrawingManager::new();
            manager.start_drawing_with_coords(
                tool,
                egui::pos2(10.0, 500.0),
                |x| x,
                |y| 1000.0 - f64::from(y),
            );
            for i in 1..count {
                assert!(manager.drawings.is_empty(), "{tool:?} completed too soon");
                manager.add_point_with_coords(
                    egui::pos2(10.0 + i as f32 * 100.0, 400.0),
                    |x| x,
                    |y| 1000.0 - f64::from(y),
                );
            }
            if required.is_none() {
                assert!(manager.drawings.is_empty(), "{tool:?} completed too soon");
                manager.complete_curr_drawing();
            }
            assert_eq!(manager.drawings.len(), 1, "{tool:?}");
            // A curve placed by its ends stores the bend it is drawn with between them: the
            // curve's control 0.3 of the chord to the side of its middle, the double curve's at
            // the chord's thirds, half the chord to either side.
            let stored: &[(f32, f64)] = match tool {
                Curve => &[(10.0, 500.0), (90.0, 520.0), (110.0, 600.0)],
                DoubleCurve => &[
                    (10.0, 500.0),
                    (280.0 / 3.0, 1450.0 / 3.0),
                    (80.0 / 3.0, 1850.0 / 3.0),
                    (110.0, 600.0),
                ],
                _ => &[],
            };
            if !stored.is_empty() {
                let points = &manager.drawings[0].chart_points;
                assert_eq!(points.len(), stored.len(), "{tool:?}");
                for (point, &(bar, price)) in points.iter().zip(stored) {
                    assert!(
                        (point.bar_idx - bar).abs() < 1e-3 && (point.price - price).abs() < 1e-3,
                        "{tool:?}: {point:?}"
                    );
                }
            }

            if required.is_none() {
                assert_eq!(manager.drawings[0].chart_points.len(), count, "{tool:?}");
            }
            // Position and channel handles can sit away from their stored anchors;
            // `HandleService`'s `get_handles_by_tool` covers them.
            if matches!(
                tool,
                LongPos | ShortPos | ParallelChannel | FlatTopBottom | DisjointChannel
            ) {
                continue;
            }
            let drawing = &manager.drawings[0];
            let handles = crate::drawings::services::HandleService::get_handles(drawing);
            for point in &drawing.points {
                assert!(
                    handles.iter().any(|(_, p)| p == point),
                    "{tool:?}: no handle for {point:?}"
                );
            }
        }
    }
}
