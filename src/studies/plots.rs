//! Bands between study outputs or fixed levels, and shapes stored per shape instead of per bar.

use egui::Color32;

/// One boundary of a study band, in the study's value scale.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum FillBoundary {
    /// A zero-based output line, including its offset. Its visibility does not hide the fill.
    Plot(usize),
    /// A constant level across the pane. Between two levels, an infinite level stands for the
    /// pane edge on its side, so `Level(f64::INFINITY)` and `Level(1.0)` shade everything above 1;
    /// against a plot it draws nothing.
    Level(f64),
}

/// A band between two plots or levels.
#[derive(Clone, Copy, Debug)]
pub struct StudyFill {
    /// First boundary.
    pub first: FillBoundary,
    /// Second boundary.
    pub second: FillBoundary,
    /// Colour when the first value is at least the second.
    pub color: Color32,
    /// Optional colour when the first value is below the second.
    pub inverted_color: Option<Color32>,
}

/// A vertical colour ramp between a plot and a fixed baseline, beneath the plot.
/// Values outside the ramp retain the nearest endpoint colour. Exhaustive, so that a custom study
/// can build it in [`Indicator::gradients`](crate::studies::Indicator::gradients).
#[derive(Clone, Copy, Debug)]
pub struct StudyGradient {
    /// Caption in the style editor.
    pub name: &'static str,
    /// Output bounding the fill. Its visibility does not hide the fill.
    pub plot: usize,
    /// Other boundary of the filled area.
    pub baseline: f64,
    /// Values at the two ends of the colour ramp, in either order.
    pub range: [f64; 2],
    /// Colours at the corresponding ends of the ramp.
    pub colors: [Color32; 2],
}

/// Prices of visible bands and ramps, even when their boundary plots are hidden. A band between
/// two levels where one is infinite holds its finite level on bars where the study has a value;
/// an infinite level, the pane edge, is never a price.
#[cfg(feature = "widget")]
pub(crate) fn fill_prices(
    study: &dyn super::Indicator,
    bars: std::ops::Range<usize>,
) -> impl Iterator<Item = f64> + '_ {
    let bands = study
        .fills()
        .into_iter()
        .filter(|fill| {
            fill.color != Color32::TRANSPARENT
                || fill
                    .inverted_color
                    .is_some_and(|color| color != Color32::TRANSPARENT)
        })
        .flat_map({
            let bars = bars.clone();
            move |fill| {
                bars.clone()
                    .filter_map(move |bar| {
                        let value = |boundary| match boundary {
                            FillBoundary::Plot(line) => study.plot_value(line, bar),
                            FillBoundary::Level(value) => Some(value),
                        };
                        let a = value(fill.first)?;
                        let b = value(fill.second)?;
                        if a.is_finite() && b.is_finite() {
                            return Some([a, b]);
                        }
                        // Between two levels an infinite one is the pane edge: the band holds its
                        // other level only on bars where the study has a value, so a view beyond
                        // the data does not pull the scale.
                        let levels = matches!(
                            (fill.first, fill.second),
                            (FillBoundary::Level(_), FillBoundary::Level(_))
                        );
                        (levels
                            && !a.is_nan()
                            && !b.is_nan()
                            && (0..study.line_count())
                                .any(|line| study.plot_value(line, bar).is_some()))
                        .then_some([a, b])
                    })
                    .flatten()
                    .filter(|price| price.is_finite())
            }
        });
    bands.chain(
        study
            .gradients()
            .into_iter()
            .filter(|fill| {
                fill.colors
                    .iter()
                    .any(|color| *color != Color32::TRANSPARENT)
            })
            .flat_map(move |fill| {
                bars.clone()
                    .filter_map(move |bar| study.plot_value(fill.plot, bar))
                    .filter(|value| value.is_finite())
                    .flat_map(move |value| [fill.baseline, value])
            })
            .filter(|value| value.is_finite()),
    )
}

/// One OHLCV candle spanning an exclusive range of source bar indices.
#[derive(Clone, Debug)]
pub struct StudyCandle {
    /// Loaded source bars covered by this candle; gaps do not invent positions.
    pub bars: std::ops::Range<usize>,
    /// Aggregated period, stamped with its opening calendar label.
    pub bar: crate::model::Bar,
    /// Output whose colour, stroke width and visibility apply to this candle.
    pub plot: usize,
}

/// A price band between two source bars, stored once instead of as a value on every bar.
#[derive(Clone, Debug, PartialEq)]
pub struct StudyZone {
    /// Source bars the band spans, from the centre of the first to the centre of the last, or
    /// from edge to edge when its study's zones cover whole bars.
    pub bars: std::ops::Range<usize>,
    /// Upper price.
    pub top: f64,
    /// Lower price.
    pub bottom: f64,
    /// Output whose colour, stroke width, line pattern and visibility apply to this zone: its
    /// edges in that colour and pattern, and its band at 15% opacity. An output of width 0
    /// fills the band in its colour as it is, without edges.
    pub plot: usize,
}

/// Where the text of a [`StudyLabel`] sits relative to its point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LabelPlacement {
    /// Above the point, starting at it and extending right.
    AboveRight,
    /// Above the point, ending at it and extending left.
    AboveLeft,
    /// Centred above the point.
    Above,
    /// Centred below the point.
    Below,
    /// Left of the point, ending just before it, centred on its price.
    Left,
    /// Right of the point, starting just after it, centred on its price.
    Right,
}

/// Text beside a study value, stored once per label instead of per bar.
///
/// The text is written when the study calculates, so drawing a frame formats nothing. Exhaustive,
/// so that a custom study can build it in [`Indicator::labels`](crate::studies::Indicator::labels).
#[derive(Clone, Debug, PartialEq)]
pub struct StudyLabel {
    /// Source bar the text is attached to; may lie past the last bar, in future whitespace.
    pub bar: usize,
    /// Price the text is attached to, in the study's value scale.
    pub price: f64,
    /// The text; a line break starts a new line.
    pub text: String,
    /// Where the text sits relative to `bar` and `price`.
    pub placement: LabelPlacement,
    /// Output whose colour and visibility apply to the text. The text is drawn opaque.
    pub plot: usize,
}

/// A straight line between two points, stored once instead of per bar: on the main price chart, or
/// among the plots of a study that turns
/// [`Indicator::segments_on_price`](crate::studies::Indicator::segments_on_price) off.
///
/// Exhaustive, so that a custom study can build it in
/// [`Indicator::price_segments`](crate::studies::Indicator::price_segments).
///
/// ```
/// use egui_charts::studies::StudySegment;
///
/// let segment = StudySegment {
///     start_bar: 1,
///     start_price: 8.0,
///     end_bar: 3,
///     end_price: 7.5,
///     plot: 1,
/// };
/// # let _ = segment;
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StudySegment {
    /// Source bar of the first point.
    pub start_bar: usize,
    /// Price of the first point, in the price scale the line is drawn in.
    pub start_price: f64,
    /// Source bar of the second point.
    pub end_bar: usize,
    /// Price of the second point, in the price scale the line is drawn in.
    pub end_price: f64,
    /// Output whose colour, stroke width, pattern and visibility apply to the line.
    pub plot: usize,
}

/// The plot style drawing `index` of `study` takes: plot 0's while the study's drawings use
/// its style, else that of the plot [`Indicator::drawing_plot`](super::Indicator::drawing_plot)
/// names, or `None` for a drawing that keeps its own. A hidden style hides the drawing.
#[cfg(feature = "drawings")]
pub(crate) fn drawing_style(
    study: &dyn super::Indicator,
    index: usize,
) -> Option<super::PlotStyle> {
    let plot = if study.drawings_use_plot_style() {
        Some(0)
    } else {
        study.drawing_plot(index)
    };
    plot.map(|plot| study.plot_style(plot))
}

/// Anchor and level prices of drawings reaching the visible `bars`, for all study scales: anchors
/// where the drawing's anchors and its own extensions reach, Fibonacci levels where their lines
/// and bands are drawn (see `Drawing::fib_level_x_range`).
#[cfg(feature = "drawings")]
pub(crate) fn drawing_prices(
    study: &dyn super::Indicator,
    bars: std::ops::Range<usize>,
) -> impl Iterator<Item = f64> + '_ {
    study
        .drawings()
        .iter()
        .enumerate()
        .filter_map(move |(index, drawing)| {
            if drawing_style(study, index).is_some_and(|style| !style.visible)
                || !drawing.visible
                || bars.is_empty()
            {
                return None;
            }
            let reaches = |extent: &[crate::drawings::ChartPoint], left: bool, right: bool| {
                let first = extent.iter().map(|p| p.bar_idx).reduce(f32::min);
                let last = extent.iter().map(|p| p.bar_idx).reduce(f32::max);
                first.zip(last).is_some_and(|(first, last)| {
                    (left || first < bars.end as f32) && (right || last >= bars.start as f32)
                })
            };
            let (mut extend_left, mut extend_right) = (drawing.extend_left, drawing.extend_right);
            if drawing.extends_past_anchors()
                && let [a, b, ..] = drawing.chart_points.as_slice()
            {
                // Reversed anchors exchange the sides reached; vertical lines stay at one bar.
                if a.bar_idx > b.bar_idx {
                    std::mem::swap(&mut extend_left, &mut extend_right);
                } else if a.bar_idx == b.bar_idx {
                    (extend_left, extend_right) = (false, false);
                }
            }
            let anchors = reaches(
                &drawing.chart_points,
                extend_left,
                extend_right
                    || matches!(
                        drawing.tool_type,
                        crate::drawings::DrawingToolType::Pitchfork
                            | crate::drawings::DrawingToolType::SchiffPitchfork
                            | crate::drawings::DrawingToolType::ModifiedSchiffPitchfork
                            | crate::drawings::DrawingToolType::InsidePitchfork
                    ),
            );
            let levels = drawing.fib_levels().filter(|(config, _)| {
                reaches(
                    drawing.fib_level_anchors(&drawing.chart_points),
                    config.extend_left,
                    config.extend_right,
                )
            });
            if !anchors && levels.is_none() {
                return None;
            }
            Some(
                drawing
                    .chart_points
                    .iter()
                    .filter(move |_| anchors)
                    .map(|p| p.price)
                    .chain(levels.into_iter().flat_map(|(_, prices)| prices)),
            )
        })
        .flatten()
        .filter(|price| price.is_finite())
}
