//! Drawing studies anchored on confirmed bar pivots or Zig Zag reversal swings.

use super::swings::Swings;
use super::{ATR, ZigZag, ZigZagPivot};
use crate::drawings::{
    ChartPoint, Drawing, DrawingToolType, FibonacciConfig, FibonacciLevel, PitchforkConfig,
    PitchforkLevel,
};
use crate::model::{Bar, LineStyle};
use crate::studies::{
    Indicator, IndicatorValue, IndicatorValues, InputKind, InputValue, Stepper, StudyInput,
};
use egui::Color32;
use std::collections::VecDeque;

/// The study catalogue's swing size: a multiple of the average true range over a period.
const ATR_MULTIPLE: f64 = 3.0;
const ATR_PERIOD: usize = 10;

/// The least share of the leg before it that an extension's last leg takes back.
const MIN_RETRACEMENT: f64 = 0.236;

/// The most Fibonacci levels that the study inputs can hold.
const MAX_FIB_LEVELS: usize = 24;

/// The nine pitchfork levels configured beside the median in the Style tab.
const FORK_LEVELS: usize = 9;

/// The pitchfork's type choices and the drawing tool of each, in the order `fork_type` saves.
const FORK_TYPES: [(&str, DrawingToolType); 4] = [
    ("Original", DrawingToolType::Pitchfork),
    ("Schiff", DrawingToolType::SchiffPitchfork),
    ("Modified Schiff", DrawingToolType::ModifiedSchiffPitchfork),
    ("Inside", DrawingToolType::InsidePitchfork),
];

/// The fields of each Fibonacci level among the inputs, as in `fib_ratio_2`.
const LEVEL_FIELDS: [&str; 5] = [
    "fib_visible",
    "fib_ratio",
    "fib_label",
    "fib_color",
    "fib_price",
];

/// The level index of a per-level input id such as `fib_ratio_2`.
fn level_slot(id: &str) -> Option<usize> {
    let (field, index) = id.rsplit_once('_')?;
    if LEVEL_FIELDS.contains(&field) {
        index.parse().ok()
    } else {
        None
    }
}

/// The pitchfork's default median (slot 0) and nine levels (slots 1 to 9), each solid and one
/// point wide in its own colour, with 0.5 and 1 shown.
fn default_fork_levels() -> Vec<PitchforkLevel> {
    [
        (0.0, true, [244, 67, 54, 255]),
        (0.25, false, [255, 183, 77, 255]),
        (0.382, false, [129, 199, 132, 255]),
        (0.5, true, [76, 175, 80, 255]),
        (0.618, false, [0, 150, 136, 255]),
        (0.75, false, [100, 181, 246, 255]),
        (1.0, true, [41, 98, 255, 255]),
        (1.5, false, [156, 39, 176, 255]),
        (1.75, false, [233, 30, 99, 255]),
        (2.0, false, [233, 30, 99, 255]),
    ]
    .into_iter()
    .map(|(value, visible, color)| PitchforkLevel {
        value,
        visible,
        color,
        line_style: LineStyle::Solid,
        width: Some(1.0),
    })
    .collect()
}

/// The slot among the pitchfork's median (0) and levels (1 to 9) and the field that an input such
/// as `fork_ratio_2` or `fork_median_width` edits.
fn fork_field(id: &str) -> Option<(usize, &str)> {
    let rest = id.strip_prefix("fork_")?;
    if let Some(field) = rest.strip_prefix("median_") {
        return Some((0, field));
    }
    let (field, index) = rest.rsplit_once('_')?;
    let index: usize = index.parse().ok()?;
    (index < FORK_LEVELS).then_some((index + 1, field))
}

/// Construction to place on the latest swing pivots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AutoDrawingKind {
    /// Last three pivots, with the base through the first and third and the parallel through the second.
    ParallelChannel,
    /// Latest two symmetric, ATR-filtered confirmed pivots in the catalogue; reversal-based
    /// modes exclude their current unfinished swing.
    FibonacciRetracement,
    /// Latest three confirmed pivots whose last leg takes back 23.6% to 100% of the leg before
    /// it, stepping back one pivot at a time until three qualify; the levels project the first
    /// leg from the third pivot.
    FibonacciExtension,
    /// Last three pivots, in the catalogue the three confirmed pivots before the newest, drawn as
    /// the chosen fork type, by default the original fork with the median from the first to the
    /// midpoint of the other two.
    Pitchfork,
}

impl AutoDrawingKind {
    pub(crate) const ALL: [Self; 4] = [
        Self::ParallelChannel,
        Self::FibonacciRetracement,
        Self::FibonacciExtension,
        Self::Pitchfork,
    ];

    /// Whether the construction is a Fibonacci one, set up by a [`FibonacciConfig`].
    fn fibonacci(self) -> bool {
        matches!(self, Self::FibonacciRetracement | Self::FibonacciExtension)
    }

    /// The Fibonacci levels and options a study of this kind starts with.
    fn default_fibonacci(self) -> FibonacciConfig {
        let mut config = FibonacciConfig {
            extend_right: true,
            ..FibonacciConfig::for_tool(self.tool())
        };
        if self.fibonacci() {
            config.levels = [
                (0.0, 0x787B86),
                (0.236, 0xF44336),
                (0.382, 0x81C784),
                (0.5, 0x4CAF50),
                (0.618, 0x009688),
                (0.786, 0x64B5F6),
                (1.0, 0x787B86),
                (1.618, 0x2962FF),
                (2.618, 0xF44336),
                (3.618, 0x9C27B0),
                (4.236, 0xE91E63),
                (0.65, 0x009688),
                (1.272, 0x81C784),
                (1.414, 0xF44336),
                (1.65, 0x2962FF),
                (2.65, 0xF44336),
                (3.65, 0x9C27B0),
                (4.618, 0x81C784),
                (-0.236, 0xF44336),
                (-0.382, 0x81C784),
                (-0.618, 0x009688),
                (-0.65, 0x009688),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (ratio, rgb))| {
                let mut level = FibonacciLevel::new(
                    ratio,
                    "",
                    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255],
                );
                level.visible = i < 11;
                level
            })
            .collect();
            config.background_opacity = 38;
        }
        config
    }

    /// How the catalogue's study of this kind finds its swings.
    fn default_swing_size(self) -> SwingSize {
        match self {
            Self::FibonacciRetracement => SwingSize::AtrPivots,
            Self::FibonacciExtension => SwingSize::Bars,
            Self::Pitchfork => SwingSize::Pivots,
            Self::ParallelChannel => SwingSize::Atr,
        }
    }

    /// Saved choice indices retain their meaning for each construction.
    fn swing_sizes(self) -> &'static [(SwingSize, &'static str)] {
        match self {
            Self::FibonacciRetracement => &[
                (SwingSize::Atr, "ATR multiple"),
                (SwingSize::Percent, "Percent"),
                (SwingSize::AtrPivots, "ATR-filtered pivots"),
            ],
            Self::FibonacciExtension => &[
                (SwingSize::Atr, "ATR multiple"),
                (SwingSize::Percent, "Percent"),
                (SwingSize::Bars, "Bars"),
            ],
            Self::Pitchfork => &[
                (SwingSize::Atr, "ATR multiple"),
                (SwingSize::Percent, "Percent"),
                (SwingSize::Pivots, "Pivots"),
            ],
            Self::ParallelChannel => &[
                (SwingSize::Atr, "ATR multiple"),
                (SwingSize::Percent, "Percent"),
            ],
        }
    }

    fn tool(self) -> DrawingToolType {
        match self {
            Self::ParallelChannel => DrawingToolType::ParallelChannel,
            Self::FibonacciRetracement => DrawingToolType::FibonacciRetracement,
            Self::FibonacciExtension => DrawingToolType::FibonacciExtension,
            Self::Pitchfork => DrawingToolType::Pitchfork,
        }
    }
}

/// How the swings an automatic drawing is anchored on are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwingSize {
    /// Zig Zag reversals of a multiple of the average true range, as a percentage of the close.
    Atr,
    /// Zig Zag reversals of the fixed deviation percentage.
    Percent,
    /// Highs and lows found by half the depth of bars on each side, as the pattern studies find
    /// them; offered for the extension only.
    Bars,
    /// Highs and lows found by half the depth of bars, at least two, on each side, where a bar can
    /// be both, with opposite swings filtered by ATR; offered for the retracement only.
    AtrPivots,
    /// Highs and lows found as for `AtrPivots`, accepting any opposite pivot beyond the last one,
    /// without a deviation filter; offered for the pitchfork only.
    Pivots,
}

/// The study's latest usable bars, as source index, high and low, its latest accepted pivots, two
/// for a retracement and four for a pitchfork, and the next source index, including skipped bars.
#[derive(Clone, Debug, Default)]
struct Legs {
    window: VecDeque<(usize, f64, f64)>,
    pivots: Vec<ZigZagPivot>,
    source: usize,
}

/// The latest three consecutive alternating pivots, oldest first, whose last leg takes back
/// between 23.6% and 100% of the leg before it, stepping back one pivot at a time.
fn extension_anchors(
    count: usize,
    pivot: impl Fn(usize) -> ZigZagPivot,
) -> Option<[ZigZagPivot; 3]> {
    (2..count)
        .rev()
        .map(|c| [pivot(c - 2), pivot(c - 1), pivot(c)])
        .find(|[a, b, c]| {
            // Measured towards the second pivot, so both moves are positive for a valid leg.
            let sign = if a.is_high { 1.0 } else { -1.0 };
            let (leg, back) = (sign * (a.price - b.price), sign * (c.price - b.price));
            leg > 0.0 && back >= MIN_RETRACEMENT * leg && back <= leg
        })
}

/// A drawing recalculated from host bars on Zig Zag reversal swings: a reversal counts once price
/// has moved the deviation from the last extreme, at least `depth` bars after it. The deviation is
/// the fixed Zig Zag percentage unless [`with_atr`](Self::with_atr) sizes it by the average true
/// range. The catalogue's Fibonacci studies find their swings by bars instead: a high or low by
/// half the depth on each side, strict on the left, inclusive on the right, keeping the more
/// extreme of consecutive same-side pivots. Retracement's "ATR-filtered pivots" choice takes at
/// least two bars on each side and lets one bar confirm a high and then a low. It accepts an
/// opposite pivot when the move from the last accepted one, as a percentage of that pivot, is at
/// least the ATR multiple times the confirming bar's average true range as a percentage of its
/// close, and joins the latest two accepted pivots. Pitchfork's "Pivots" choice finds the same
/// pivots without the ATR filter, accepting any opposite pivot beyond the last one, and draws the
/// three before the newest, which a more extreme pivot can still replace. Extension's "Bars"
/// choice uses symmetric pivots without an ATR filter.
///
/// Add through the normal study API or calculate directly and read [`Indicator::drawings`].
/// No drawing is emitted until enough pivots exist. A channel includes the moving last extreme;
/// a retracement uses the latest accepted leg. An extension uses the latest three confirmed
/// pivots whose last leg takes back 23.6% to 100% of the leg before it, steps back one pivot at a
/// time until three qualify and draws nothing when none do; its levels project the first leg
/// from the third pivot. A pitchfork follows the latest three Zig Zag pivots, or the three settled
/// pivots in Pivots mode, as an Original, Schiff,
/// Modified Schiff or Inside fork, chosen by the `fork_type` input in that order (Original by
/// default), and runs its median and tines back to the pane's left edge when the
/// `fork_extend_left` toggle is on (off by default). Updating or replacing bars
/// rebuilds the anchors; generated drawings belong to the study, not the editable drawing list.
/// Output 0 contains anchor prices for scaling and readouts; the drawing renderer paints the
/// construction instead of joining these values. Its colour, width and visibility use plot 0;
/// the pitchfork's median and levels take their own Style tab styles.
#[derive(Clone, Debug)]
pub struct AutoDrawing {
    kind: AutoDrawingKind,
    zigzag: ZigZag,
    /// Reversal-based or symmetric confirmed swings, optionally sized by volatility.
    swing_size: SwingSize,
    atr_multiple: f64,
    atr_period: usize,
    atr: ATR,
    fibonacci: FibonacciConfig,
    /// The pitchfork's median, then its nine levels, as their Style tab inputs set them.
    fork_levels: Vec<PitchforkLevel>,
    fork_transparency: usize,
    /// Index of the chosen fork type in `FORK_TYPES`.
    fork_type: usize,
    /// Whether the fork's median and tines run back to the pane's left edge.
    fork_extend_left: bool,
    /// The swings found by bars, for [`SwingSize::Bars`].
    bar_swings: Stepper<Swings>,
    /// The accepted pivots for [`SwingSize::AtrPivots`] and [`SwingSize::Pivots`].
    legs: Stepper<Legs>,
    /// Source bars whose values hold the drawn anchors.
    anchors: Vec<usize>,
    drawings: Vec<Drawing>,
    values: IndicatorValues,
}

impl AutoDrawing {
    /// Construct with a fixed Zig Zag deviation in percent, bounded as in [`ZigZag::new`], and a
    /// depth of at least 1 bar from an extreme to the bar that confirms a reversal from it. Bars
    /// are skipped as the Zig Zag skips them.
    /// [`with_atr`](Self::with_atr) sizes these reversals by volatility instead. Catalogue
    /// Fibonacci studies use symmetric confirmed pivots.
    pub fn new(kind: AutoDrawingKind, deviation_percent: f64, depth: usize) -> Self {
        Self {
            kind,
            zigzag: ZigZag::new(deviation_percent, depth).with_color(
                if kind == AutoDrawingKind::Pitchfork {
                    crate::studies::palette::BRIGHT_RED
                } else {
                    crate::studies::palette::BLUE
                },
            ),
            swing_size: SwingSize::Percent,
            atr_multiple: ATR_MULTIPLE,
            atr_period: ATR_PERIOD,
            atr: ATR::new(ATR_PERIOD),
            fibonacci: kind.default_fibonacci(),
            fork_levels: default_fork_levels(),
            fork_transparency: 85,
            fork_type: 0,
            fork_extend_left: false,
            bar_swings: Stepper::default(),
            legs: Stepper::default(),
            anchors: Vec::new(),
            drawings: Vec::new(),
            values: IndicatorValues::new(),
        }
    }

    /// Size swings by recent volatility instead of the fixed percentage: a reversal counts when
    /// it moves from the last extreme by at least `multiple` times the average true range over
    /// `period` bars ([`ATR`]), taken as a percentage of the confirming bar's close. Bars before
    /// the average is defined, and bars without a finite positive close, confirm no reversal.
    /// `multiple` is clamped into 0 to `f64::MAX`, NaN to 0, where no swing is found; `period`
    /// is at least 1.
    pub fn with_atr(mut self, multiple: f64, period: usize) -> Self {
        self.swing_size = SwingSize::Atr;
        self.atr_multiple = super::clamp_param(multiple, 0.0, f64::MAX);
        self.atr_period = period.max(1);
        self.atr = ATR::new(self.atr_period);
        self
    }

    /// Catalogue defaults: depth 10, ATR multiple 3 and period 10. Fibonacci studies and the
    /// pitchfork use symmetric confirmed pivots, with an ATR deviation filter for retracement
    /// only.
    pub(crate) fn catalogue(kind: AutoDrawingKind) -> Self {
        let mut study = Self::new(kind, 5.0, 10).with_atr(ATR_MULTIPLE, ATR_PERIOD);
        study.swing_size = kind.default_swing_size();
        study
    }

    /// Restore the defaults used by Fibonacci saves that omit input fields.
    pub(crate) fn restore_fibonacci_defaults(&mut self) {
        if !self.kind.fibonacci() {
            return;
        }
        self.fibonacci = FibonacciConfig {
            extend_right: true,
            ..FibonacciConfig::for_tool(self.kind.tool())
        };
        self.swing_size = match self.kind {
            AutoDrawingKind::FibonacciRetracement => SwingSize::Atr,
            _ => SwingSize::Bars,
        };
    }

    /// Set the median and levels a pitchfork saved before they had inputs drew, from its plot 0
    /// `color` and `width`: the median in that colour, 0.5 and 1 shown and 1.5 hidden, 0.5 in
    /// green and 1 and 1.5 in blue unless the line colour had been changed from the former
    /// default, which then coloured all of them; every level in that width and solid.
    pub(crate) fn restore_fork_levels(&mut self, color: Color32, width: f32) {
        let shared = |default| {
            if color == crate::studies::palette::BRIGHT_RED {
                default
            } else {
                color
            }
        };
        let mut levels = default_fork_levels();
        for level in &mut levels {
            level.width = Some(width);
        }
        levels[0].color = color.to_srgba_unmultiplied();
        levels[3].color = shared(crate::studies::palette::GREEN).to_srgba_unmultiplied();
        for slot in [6, 7] {
            levels[slot].color = shared(crate::studies::palette::BLUE).to_srgba_unmultiplied();
        }
        self.fork_levels = levels;
    }

    fn fork_config(&self) -> PitchforkConfig {
        let mut config = PitchforkConfig::legacy();
        config.levels = self.fork_levels.clone();
        // Convert percent transparency to the nearest byte of opacity.
        config.background_opacity = (((100 - self.fork_transparency) * 255 + 50) / 100) as u8;
        config
    }

    /// Set the levels, orientation and price measurement of a Fibonacci construction. As the
    /// study inputs hold them, levels whose ratio is not finite are dropped, at most 24 are kept,
    /// and each label is kept on one line, without control characters or surrounding spaces.
    pub fn with_fibonacci_config(mut self, mut config: FibonacciConfig) -> Self {
        config.levels.retain(|level| level.value.is_finite());
        config.levels.truncate(MAX_FIB_LEVELS);
        for level in &mut config.levels {
            level.label = level.label.replace(char::is_control, " ").trim().to_owned();
        }
        self.fibonacci = config;
        self
    }
}

impl Indicator for AutoDrawing {
    fn name(&self) -> &str {
        match self.kind {
            AutoDrawingKind::ParallelChannel => "Auto Parallel Channel",
            AutoDrawingKind::FibonacciRetracement => "Auto Fibonacci Retracement",
            AutoDrawingKind::FibonacciExtension => "Auto Fibonacci Extension",
            AutoDrawingKind::Pitchfork => "Auto Pitchfork",
        }
    }

    fn desc(&self) -> &str {
        if self.kind == AutoDrawingKind::FibonacciRetracement {
            "Fibonacci levels on the latest confirmed swing"
        } else {
            "Drawing anchored on Zig Zag swing extremes"
        }
    }

    /// Swing detection, including symmetric ATR-filtered pivots for retracement, Bars for
    /// extension and settled pivots for the pitchfork, ATR multiple and period, fixed reversal
    /// deviation and depth, and Fibonacci options, its number of levels and each level's
    /// visibility, ratio, label, colour and price label, or the pitchfork's type, left extension,
    /// background transparency, and in the Style tab, its only Style tab inputs, the median's
    /// colour, width and pattern and each of nine levels' visibility, ratio, colour, width and
    /// pattern.
    fn inputs(&self) -> Vec<StudyInput> {
        let sizes = self.kind.swing_sizes();
        let choice = |size| sizes.iter().position(|&(mode, _)| mode == size).unwrap();
        let mut inputs = vec![
            StudyInput::new(
                "swing_size",
                "Swing size",
                InputValue::Choice(choice(self.swing_size)),
                InputKind::Choice(sizes.iter().map(|&(_, label)| label.to_owned()).collect()),
            )
            .with_default(InputValue::Choice(choice(self.kind.default_swing_size()))),
            StudyInput::new(
                "atr_multiple",
                "ATR multiple",
                InputValue::Number(self.atr_multiple),
                InputKind::Number(0.0, f64::MAX),
            )
            .with_default(InputValue::Number(ATR_MULTIPLE)),
            StudyInput::new(
                "atr_period",
                "ATR period",
                InputValue::Length(self.atr_period),
                InputKind::Length(1, usize::MAX),
            )
            .with_default(InputValue::Length(ATR_PERIOD)),
        ];
        inputs.extend(
            self.zigzag
                .inputs()
                .into_iter()
                .filter(|input| input.id == "deviation_percent"),
        );
        // Reversals keep their own depth from 1, unlike the study's pivot legs.
        inputs.push(
            StudyInput::new(
                "depth",
                "Depth",
                InputValue::Length(self.zigzag.depth()),
                InputKind::Length(1, usize::MAX),
            )
            .with_default(InputValue::Length(10)),
        );
        let colour = |[r, g, b, a]: [u8; 4]| Color32::from_rgba_unmultiplied(r, g, b, a);
        if self.kind == AutoDrawingKind::Pitchfork {
            let defaults = default_fork_levels();
            let patterns = || {
                LineStyle::all()
                    .iter()
                    .map(|style| style.name().to_owned())
                    .collect::<Vec<_>>()
            };
            let pattern = |style| {
                LineStyle::all()
                    .iter()
                    .position(|candidate| *candidate == style)
                    .unwrap_or(0)
            };
            let (median, default_median) = (&self.fork_levels[0], &defaults[0]);
            inputs.extend([
                StudyInput::new(
                    "fork_type",
                    "Type",
                    InputValue::Choice(self.fork_type),
                    InputKind::Choice(FORK_TYPES.map(|(label, _)| label.to_owned()).to_vec()),
                )
                .with_default(InputValue::Choice(0)),
                StudyInput::new(
                    "fork_extend_left",
                    "Extend left",
                    InputValue::Toggle(self.fork_extend_left),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(false)),
                StudyInput::new(
                    "fork_transparency",
                    "Background transparency",
                    InputValue::Length(self.fork_transparency),
                    InputKind::Length(0, 100),
                )
                .with_default(InputValue::Length(85)),
                StudyInput::new(
                    "fork_median_color",
                    "Median colour",
                    InputValue::Color(colour(median.color)),
                    InputKind::Color,
                )
                .with_default(InputValue::Color(colour(default_median.color)))
                .in_style_tab(),
                StudyInput::new(
                    "fork_median_width",
                    "Median width",
                    InputValue::Number(f64::from(median.width.unwrap_or(1.0))),
                    InputKind::Number(0.5, 10.0),
                )
                .with_step(1.0)
                .with_default(InputValue::Number(f64::from(
                    default_median.width.unwrap_or(1.0),
                )))
                .in_style_tab(),
                StudyInput::new(
                    "fork_median_pattern",
                    "Median pattern",
                    InputValue::Choice(pattern(median.line_style)),
                    InputKind::Choice(patterns()),
                )
                .with_default(InputValue::Choice(pattern(default_median.line_style)))
                .in_style_tab(),
            ]);
            for i in 0..FORK_LEVELS {
                let (level, default) = (&self.fork_levels[i + 1], &defaults[i + 1]);
                let n = i + 1;
                inputs.extend([
                    StudyInput::new(
                        format!("fork_visible_{i}"),
                        format!("Level {n} visible"),
                        InputValue::Toggle(level.visible),
                        InputKind::Toggle,
                    )
                    .with_default(InputValue::Toggle(default.visible))
                    .in_style_tab(),
                    StudyInput::new(
                        format!("fork_ratio_{i}"),
                        format!("Level {n} ratio"),
                        InputValue::Number(f64::from(level.value)),
                        InputKind::Number(
                            0.0,
                            f64::from(crate::drawings::validation::MAX_PITCHFORK_LEVEL),
                        ),
                    )
                    .with_step(0.1)
                    .with_default(InputValue::Number(f64::from(default.value)))
                    .in_style_tab(),
                    StudyInput::new(
                        format!("fork_color_{i}"),
                        format!("Level {n} colour"),
                        InputValue::Color(colour(level.color)),
                        InputKind::Color,
                    )
                    .with_default(InputValue::Color(colour(default.color)))
                    .in_style_tab(),
                    StudyInput::new(
                        format!("fork_width_{i}"),
                        format!("Level {n} width"),
                        InputValue::Number(f64::from(level.width.unwrap_or(1.0))),
                        InputKind::Number(0.5, 10.0),
                    )
                    .with_step(1.0)
                    .with_default(InputValue::Number(f64::from(default.width.unwrap_or(1.0))))
                    .in_style_tab(),
                    StudyInput::new(
                        format!("fork_pattern_{i}"),
                        format!("Level {n} pattern"),
                        InputValue::Choice(pattern(level.line_style)),
                        InputKind::Choice(patterns()),
                    )
                    .with_default(InputValue::Choice(pattern(default.line_style)))
                    .in_style_tab(),
                ]);
            }
        }
        if !self.kind.fibonacci() {
            return inputs;
        }
        let config = &self.fibonacci;
        let defaults = self.kind.default_fibonacci();
        let toggle = |id: String, label: String, value: bool, default: bool| {
            StudyInput::new(id, label, InputValue::Toggle(value), InputKind::Toggle)
                .with_default(InputValue::Toggle(default))
        };
        let optional = |id, label, value: Option<bool>, default: Option<bool>| {
            let index = |value| match value {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            };
            StudyInput::new(
                id,
                label,
                InputValue::Choice(index(value)),
                InputKind::Choice(["Default", "Hidden", "Shown"].map(str::to_owned).to_vec()),
            )
            .with_default(InputValue::Choice(index(default)))
        };
        inputs.extend([
            optional(
                "fib_show_prices",
                "Price labels",
                config.show_prices,
                defaults.show_prices,
            ),
            optional(
                "fib_show_levels",
                "Level labels",
                config.show_levels,
                defaults.show_levels,
            ),
            toggle(
                "fib_levels_as_percent".into(),
                "Levels as percentages".into(),
                config.levels_as_percent,
                defaults.levels_as_percent,
            ),
            toggle(
                "fib_labels_on_left".into(),
                "Labels on left".into(),
                config.labels_on_left,
                defaults.labels_on_left,
            ),
            toggle(
                "fib_reverse".into(),
                "Reverse".into(),
                config.reverse,
                defaults.reverse,
            ),
            toggle(
                "fib_extend_left".into(),
                "Extend left".into(),
                config.extend_left,
                defaults.extend_left,
            ),
            toggle(
                "fib_extend_right".into(),
                "Extend right".into(),
                config.extend_right,
                defaults.extend_right,
            ),
            toggle(
                "fib_background".into(),
                "Background".into(),
                config.show_background,
                defaults.show_background,
            ),
            StudyInput::new(
                "fib_background_opacity",
                "Background opacity",
                InputValue::Length(config.background_opacity.into()),
                InputKind::Length(0, 255),
            )
            .with_default(InputValue::Length(defaults.background_opacity.into())),
            toggle(
                "fib_logarithmic".into(),
                "Logarithmic levels".into(),
                config.logarithmic,
                defaults.logarithmic,
            ),
            StudyInput::new(
                "fib_level_count",
                "Levels",
                InputValue::Length(config.levels.len()),
                InputKind::Length(0, MAX_FIB_LEVELS),
            )
            .with_default(InputValue::Length(defaults.levels.len())),
        ]);
        for (i, level) in config.levels.iter().enumerate() {
            // A level added after construction has no construction default; it is its own.
            let default = defaults.levels.get(i).unwrap_or(level);
            let n = i + 1;
            inputs.extend([
                toggle(
                    format!("fib_visible_{i}"),
                    format!("Level {n} visible"),
                    level.visible,
                    default.visible,
                ),
                StudyInput::new(
                    format!("fib_ratio_{i}"),
                    format!("Level {n} ratio"),
                    InputValue::Number(level.value.into()),
                    InputKind::Number((-f32::MAX).into(), f32::MAX.into()),
                )
                .with_default(InputValue::Number(default.value.into())),
                StudyInput::new(
                    format!("fib_label_{i}"),
                    format!("Level {n} label"),
                    InputValue::Text(level.label.clone()),
                    InputKind::Text,
                )
                .with_default(InputValue::Text(default.label.clone())),
                StudyInput::new(
                    format!("fib_color_{i}"),
                    format!("Level {n} colour"),
                    InputValue::Color(colour(level.color)),
                    InputKind::Color,
                )
                .with_default(InputValue::Color(colour(default.color))),
                toggle(
                    format!("fib_price_{i}"),
                    format!("Level {n} price visible"),
                    level.show_price,
                    default.show_price,
                ),
            ]);
        }
        inputs
    }

    /// `fib_level_count` resizes the Fibonacci levels, so it comes first among the level inputs of
    /// an applied set; an input of a level past the last has nothing to edit and is accepted
    /// unchanged. Levels added take the kind's default level at their place, or 100% in the
    /// study's colour, as the drawing properties add one.
    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        if id == "deviation_percent" {
            self.zigzag.set_input(id, value)?;
            self.calculate(&[]);
            return Ok(());
        }
        if self.kind.fibonacci()
            && level_slot(id)
                .is_some_and(|i| (self.fibonacci.levels.len()..MAX_FIB_LEVELS).contains(&i))
        {
            return Ok(());
        }
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        if !schema.accepts(&value) {
            return Err(crate::studies::StudyError::invalid_input(id));
        }
        let config = &mut self.fibonacci;
        match (id, value) {
            ("swing_size", InputValue::Choice(index)) => {
                self.swing_size = self.kind.swing_sizes()[index].0;
            }
            ("fork_transparency", InputValue::Length(transparency)) => {
                self.fork_transparency = transparency;
            }
            ("fork_type", InputValue::Choice(index)) => self.fork_type = index,
            ("fork_extend_left", InputValue::Toggle(on)) => self.fork_extend_left = on,
            ("atr_multiple", InputValue::Number(multiple)) => self.atr_multiple = multiple,
            ("depth", InputValue::Length(depth)) => self.zigzag.set_depth(depth),
            ("atr_period", InputValue::Length(period)) => {
                self.atr_period = period;
                self.atr = ATR::new(period);
            }
            ("fib_show_prices", InputValue::Choice(index)) => {
                config.show_prices = [None, Some(false), Some(true)][index]
            }
            ("fib_show_levels", InputValue::Choice(index)) => {
                config.show_levels = [None, Some(false), Some(true)][index]
            }
            ("fib_levels_as_percent", InputValue::Toggle(on)) => config.levels_as_percent = on,
            ("fib_labels_on_left", InputValue::Toggle(on)) => config.labels_on_left = on,
            ("fib_reverse", InputValue::Toggle(on)) => config.reverse = on,
            ("fib_extend_left", InputValue::Toggle(on)) => config.extend_left = on,
            ("fib_extend_right", InputValue::Toggle(on)) => config.extend_right = on,
            ("fib_background", InputValue::Toggle(on)) => config.show_background = on,
            // The input bounds the opacity to 0..=255.
            ("fib_background_opacity", InputValue::Length(opacity)) => {
                config.background_opacity = opacity as u8;
            }
            ("fib_logarithmic", InputValue::Toggle(on)) => config.logarithmic = on,
            ("fib_level_count", InputValue::Length(count)) => {
                let defaults = self.kind.default_fibonacci().levels;
                let color = self.zigzag.colors()[0].to_srgba_unmultiplied();
                config.levels.truncate(count);
                while config.levels.len() < count {
                    let level = defaults
                        .get(config.levels.len())
                        .cloned()
                        .unwrap_or_else(|| FibonacciLevel::new(1.0, "100%", color));
                    config.levels.push(level);
                }
            }
            (id, value) if self.kind == AutoDrawingKind::Pitchfork => {
                let (slot, field) = fork_field(id)
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
                let level = &mut self.fork_levels[slot];
                match (field, value) {
                    ("visible", InputValue::Toggle(on)) => level.visible = on,
                    ("ratio", InputValue::Number(ratio)) => level.value = ratio as f32,
                    ("color", InputValue::Color(color)) => {
                        level.color = color.to_srgba_unmultiplied();
                    }
                    ("width", InputValue::Number(width)) => level.width = Some(width as f32),
                    ("pattern", InputValue::Choice(index)) => {
                        level.line_style = LineStyle::all()[index];
                    }
                    _ => return Err(crate::studies::StudyError::UnknownInput(id.into())),
                }
            }
            (id, value) => {
                let level = &mut config.levels[level_slot(id)
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?];
                match (id.rsplit_once('_').map(|(field, _)| field), value) {
                    (Some("fib_visible"), InputValue::Toggle(on)) => level.visible = on,
                    (Some("fib_ratio"), InputValue::Number(ratio)) => level.value = ratio as f32,
                    (Some("fib_label"), InputValue::Text(label)) => level.label = label,
                    (Some("fib_color"), InputValue::Color(color)) => {
                        level.color = color.to_srgba_unmultiplied();
                    }
                    (Some("fib_price"), InputValue::Toggle(on)) => level.show_price = on,
                    _ => return Err(crate::studies::StudyError::UnknownInput(id.into())),
                }
            }
        }
        self.calculate(&[]);
        Ok(())
    }

    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        if from == 0 {
            self.values = IndicatorValues::missing(data.len());
        } else {
            // Clear the old anchors by their exact source indices before the swings move.
            for &bar in &self.anchors {
                if bar < self.values.len() {
                    self.values.set(bar, IndicatorValue::None);
                }
            }
            self.values.resize(data.len(), IndicatorValue::None);
        }
        self.anchors.clear();
        self.drawings.clear();
        let recent: Vec<ZigZagPivot> =
            if matches!(self.swing_size, SwingSize::AtrPivots | SwingSize::Pivots) {
                let filtered = self.swing_size == SwingSize::AtrPivots;
                if filtered {
                    self.atr.update(data, from);
                }
                // A pitchfork keeps one pivot more than it draws: the newest can still move.
                let kept = if self.kind == AutoDrawingKind::Pitchfork {
                    4
                } else {
                    2
                };
                let half = (self.zigzag.depth() / 2).max(2);
                let (atr, multiple) = (&self.atr, self.atr_multiple);
                self.legs
                    .run(data, from, &mut IndicatorValues::new(), |legs, bar| {
                        let source = legs.source;
                        legs.source += 1;
                        if ![bar.high, bar.low, bar.close]
                            .iter()
                            .all(|p| p.is_finite() && (!filtered || *p > 0.0))
                        {
                            return IndicatorValue::None;
                        }
                        legs.window.push_back((source, bar.high, bar.low));
                        if legs.window.len() > 2 * half + 1 {
                            legs.window.pop_front();
                        }
                        if legs.window.len() <= 2 * half {
                            return IndicatorValue::None;
                        }
                        let (index, high, low) = legs.window[half];
                        // The average true range as a percentage of the confirming close. A zero
                        // multiple skips the percentage, which can overflow for a tiny close.
                        let threshold = if filtered {
                            atr.values().value(0, source).map_or(f64::NAN, |a| {
                                if multiple == 0.0 {
                                    0.0
                                } else {
                                    a / bar.close * 100.0 * multiple
                                }
                            })
                        } else {
                            0.0
                        };
                        // A high above the bars before it and not below those after it, then a low
                        // the other way round, so that one bar can confirm both.
                        for (is_high, price) in [(true, high), (false, low)] {
                            let level =
                                |&(_, h, l): &(usize, f64, f64)| if is_high { h } else { -l };
                            let extreme = if is_high { price } else { -price };
                            if legs.window.range(..half).any(|b| level(b) >= extreme)
                                || legs.window.range(half + 1..).any(|b| level(b) > extreme)
                            {
                                continue;
                            }
                            let accepted = match legs.pivots.last().copied() {
                                None => true,
                                // Of two in a row of a kind, the more extreme replaces the other.
                                Some(last) if last.is_high == is_high => {
                                    let further = if is_high {
                                        price > last.price
                                    } else {
                                        price < last.price
                                    };
                                    if further {
                                        legs.pivots.pop();
                                    }
                                    further
                                }
                                // Any opposite pivot beyond the last one counts without a filter.
                                Some(last) if !filtered => {
                                    if is_high {
                                        price >= last.price
                                    } else {
                                        price <= last.price
                                    }
                                }
                                // The move in percent of the last pivot, in the pivot's direction.
                                Some(last) => {
                                    let deviation = (price - last.price) / last.price * 100.0;
                                    if is_high {
                                        deviation >= threshold
                                    } else {
                                        deviation <= -threshold
                                    }
                                }
                            };
                            if accepted {
                                legs.pivots.push(ZigZagPivot {
                                    bar_index: index,
                                    price,
                                    is_high,
                                });
                                if legs.pivots.len() > kept {
                                    legs.pivots.remove(0);
                                }
                            }
                        }
                        IndicatorValue::None
                    });
                let pivots = &self.legs.state().pivots;
                if pivots.len() < kept {
                    return;
                }
                pivots[..kept.min(3)].to_vec()
            } else if self.swing_size == SwingSize::Bars {
                let half = (self.zigzag.depth() / 2).max(1);
                // shortcut: the stepper copies every pivot on each update, about 50 bytes a pivot;
                // keep a checkpoint of the newest pivot only if long histories make ticks slow.
                self.bar_swings
                    .run(data, from, &mut IndicatorValues::new(), |swings, bar| {
                        if bar.high.is_finite() && bar.low.is_finite() {
                            swings.push(bar, half, half, usize::MAX);
                        } else {
                            swings.skip();
                        }
                        IndicatorValue::None
                    });
                let pivots = &self.bar_swings.state().pivots;
                let Some(anchors) = extension_anchors(pivots.len(), |i| ZigZagPivot {
                    bar_index: pivots[i].index,
                    price: pivots[i].price,
                    is_high: pivots[i].high,
                }) else {
                    return;
                };
                anchors.to_vec()
            } else {
                if self.swing_size == SwingSize::Atr {
                    self.atr.update(data, from);
                }
                let (atr, multiple) = (&self.atr, self.atr_multiple);
                let by_atr = |source: usize| {
                    atr.values()
                        .value(0, source)
                        .map_or(f64::NAN, |atr| 100.0 * multiple * atr / data[source].close)
                };
                self.zigzag.update_swings(
                    data,
                    from,
                    (self.swing_size == SwingSize::Atr).then_some(&by_atr as &dyn Fn(usize) -> f64),
                );
                let pivots = self.zigzag.pivots();
                // The retracement and extension leave out the last pivot, which still moves.
                let pivots = match self.kind {
                    AutoDrawingKind::FibonacciRetracement | AutoDrawingKind::FibonacciExtension => {
                        &pivots[..pivots.len().saturating_sub(1)]
                    }
                    _ => pivots,
                };
                if self.kind == AutoDrawingKind::FibonacciExtension {
                    let Some(anchors) = extension_anchors(pivots.len(), |i| pivots[i]) else {
                        return;
                    };
                    anchors.to_vec()
                } else {
                    let needed = if self.kind == AutoDrawingKind::FibonacciRetracement {
                        2
                    } else {
                        3
                    };
                    let Some(start) = pivots.len().checked_sub(needed) else {
                        return;
                    };
                    pivots[start..].to_vec()
                }
            };
        let order: &[usize] = match self.kind {
            AutoDrawingKind::ParallelChannel => &[0, 2, 1],
            AutoDrawingKind::FibonacciRetracement => &[0, 1],
            AutoDrawingKind::FibonacciExtension | AutoDrawingKind::Pitchfork => &[0, 1, 2],
        };
        let tool = if self.kind == AutoDrawingKind::Pitchfork {
            FORK_TYPES[self.fork_type].1
        } else {
            self.kind.tool()
        };
        let mut drawing = Drawing::new(0, tool);
        drawing.completed = true;
        drawing.color = self.zigzag.colors()[0].to_srgba_unmultiplied();
        drawing.chart_points = order
            .iter()
            .map(|&i| {
                let pivot = recent[i];
                self.values.set_value(0, pivot.bar_index, pivot.price);
                self.anchors.push(pivot.bar_index);
                ChartPoint::new(pivot.bar_index as f32, pivot.price)
            })
            .collect();
        if self.kind.fibonacci() {
            drawing.fib_config = Some(self.fibonacci.clone());
        }
        if self.kind == AutoDrawingKind::Pitchfork {
            drawing.pitchfork = Some(self.fork_config());
            drawing.extend_left = self.fork_extend_left;
        }
        self.drawings.push(drawing);
    }

    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }
    fn colors(&self) -> Vec<Color32> {
        self.zigzag.colors()
    }
    fn set_colors(&mut self, colors: Vec<Color32>) {
        self.zigzag.set_colors(colors);
    }
    fn set_color(&mut self, line: usize, color: Color32) {
        if line == 0 {
            self.set_colors(vec![color]);
        }
    }
    fn is_overlay(&self) -> bool {
        true
    }
    fn is_visible(&self) -> bool {
        self.zigzag.is_visible()
    }
    fn set_visible(&mut self, visible: bool) {
        self.zigzag.set_visible(visible);
    }
    // Its drawings sit on source bars, which another symbol or interval does not place.
    fn draws_on_other_bars(&self) -> bool {
        false
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studies::{ConfiguredStudy, IndicatorFactory};

    fn bars() -> Vec<Bar> {
        // At deviation 5%, depth 3: confirmed lows 100 at 0 and 5, high 113 at 3;
        // the high 118 at 9 is still moving. The reversal confirms bar 5 on bar 6.
        [
            (101.0, 100.0),
            (105.0, 104.0),
            (108.0, 107.0),
            (113.0, 112.0),
            (110.0, 104.0),
            (103.0, 100.0),
            (107.0, 106.0),
            (110.0, 109.0),
            (114.0, 113.0),
            (118.0, 117.0),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (h, l))| {
            Bar::new(
                chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                l,
                h,
                l,
                l,
                1.0,
            )
        })
        .collect()
    }

    /// Correct anchors, completed swings and replacement on live changes at the study API.
    #[test]
    fn automatic_drawings_follow_shared_swings() {
        for (kind, tool, initial, updated) in [
            (
                AutoDrawingKind::ParallelChannel,
                DrawingToolType::ParallelChannel,
                vec![(3, 113.0), (9, 118.0), (5, 100.0)],
                vec![(5, 100.0), (12, 93.0), (9, 122.0)],
            ),
            (
                AutoDrawingKind::FibonacciRetracement,
                DrawingToolType::FibonacciRetracement,
                vec![(3, 113.0), (5, 100.0)],
                vec![(5, 100.0), (9, 122.0)],
            ),
            // The moving high at bar 9 takes no part; once confirmed, its leg takes back 22 of
            // 13 and the extension steps back to the swing before.
            (
                AutoDrawingKind::FibonacciExtension,
                DrawingToolType::FibonacciExtension,
                vec![(0, 100.0), (3, 113.0), (5, 100.0)],
                vec![(0, 100.0), (3, 113.0), (5, 100.0)],
            ),
            (
                AutoDrawingKind::Pitchfork,
                DrawingToolType::Pitchfork,
                vec![(3, 113.0), (5, 100.0), (9, 118.0)],
                vec![(5, 100.0), (9, 122.0), (12, 93.0)],
            ),
        ] {
            let mut data = bars();
            let name = AutoDrawing::new(kind, 5.0, 3).name().to_owned();
            let mut study = ConfiguredStudy::new(IndicatorFactory::new().create(&name).unwrap());
            study
                .set_input("swing_size", InputValue::Choice(1))
                .unwrap();
            // Reversals keep a depth from 1, unlike the pivot legs of the Zig Zag study.
            let depth = study
                .inputs()
                .into_iter()
                .find(|i| i.id == "depth")
                .unwrap();
            assert_eq!(depth.label, "Depth");
            assert!(matches!(depth.kind, InputKind::Length(1, usize::MAX)));
            study.set_input("depth", InputValue::Length(1)).unwrap();
            study.set_input("depth", InputValue::Length(3)).unwrap();
            if kind == AutoDrawingKind::Pitchfork {
                let input = study
                    .inputs()
                    .into_iter()
                    .find(|i| i.id == "fork_transparency")
                    .unwrap();
                assert_eq!(input.value, InputValue::Length(85));
                assert!(
                    study
                        .set_input("fork_transparency", InputValue::Length(101))
                        .is_err()
                );
                study
                    .set_input("fork_transparency", InputValue::Length(50))
                    .unwrap();
            }
            let check = |study: &ConfiguredStudy, expected: &[(usize, f64)]| {
                assert_eq!(study.drawings().len(), 1, "{name}");
                let drawing = &study.drawings()[0];
                assert_eq!(drawing.tool_type, tool);
                let points: Vec<_> = drawing
                    .chart_points
                    .iter()
                    .map(|p| (p.bar_idx as usize, p.price))
                    .collect();
                assert_eq!(points, expected, "{name}");
                if kind == AutoDrawingKind::Pitchfork {
                    assert_eq!(drawing.pitchfork.as_ref().unwrap().background_opacity, 128);
                }
                if kind.fibonacci() {
                    let config = drawing.fib_config.as_ref().unwrap();
                    assert_eq!(config.levels.len(), 22, "{name}: listed levels");
                    assert_eq!(
                        config
                            .visible_levels()
                            .map(|level| level.value)
                            .collect::<Vec<_>>(),
                        [
                            0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0, 1.618, 2.618, 3.618, 4.236
                        ]
                    );
                    let expected = [
                        (0.0, [120, 123, 134, 255]),
                        (0.236, [244, 67, 54, 255]),
                        (0.382, [129, 199, 132, 255]),
                        (0.5, [76, 175, 80, 255]),
                        (0.618, [0, 150, 136, 255]),
                        (0.786, [100, 181, 246, 255]),
                        (1.0, [120, 123, 134, 255]),
                        (1.618, [41, 98, 255, 255]),
                        (2.618, [244, 67, 54, 255]),
                        (3.618, [156, 39, 176, 255]),
                        (4.236, [233, 30, 99, 255]),
                        (0.65, [0, 150, 136, 255]),
                        (1.272, [129, 199, 132, 255]),
                        (1.414, [244, 67, 54, 255]),
                        (1.65, [41, 98, 255, 255]),
                        (2.65, [244, 67, 54, 255]),
                        (3.65, [156, 39, 176, 255]),
                        (4.618, [129, 199, 132, 255]),
                        (-0.236, [244, 67, 54, 255]),
                        (-0.382, [129, 199, 132, 255]),
                        (-0.618, [0, 150, 136, 255]),
                        (-0.65, [0, 150, 136, 255]),
                    ];
                    for (i, (level, (ratio, color))) in
                        config.levels.iter().zip(expected).enumerate()
                    {
                        assert_eq!(
                            (
                                level.value,
                                level.color,
                                level.visible,
                                level.label.as_str(),
                                level.show_price
                            ),
                            (ratio, color, i < 11, "", true),
                            "{name} level {i}"
                        );
                    }
                    assert!(config.show_background && config.extend_right);
                    assert_eq!(config.background_opacity, 38);
                }
                if kind == AutoDrawingKind::FibonacciRetracement {
                    let mut drawing = drawing.clone();
                    drawing.update_screen_coords(|b| b, |p| p as f32);
                    // 0 at the end, 50% at the arithmetic midpoint, 100% at the start.
                    assert_eq!(drawing.level_ys[0], expected[1].1 as f32);
                    assert_eq!(
                        drawing.level_ys[3],
                        ((expected[0].1 + expected[1].1) / 2.0) as f32
                    );
                    assert_eq!(drawing.level_ys[6], expected[0].1 as f32);
                }
            };
            if kind.fibonacci() {
                let preset = study.inputs();
                for (id, expected) in [
                    ("fib_level_count", InputValue::Length(22)),
                    ("fib_background_opacity", InputValue::Length(38)),
                ] {
                    let input = preset.iter().find(|i| i.id == id).unwrap();
                    assert_eq!((&input.value, &input.default), (&expected, &expected));
                }
                study
                    .set_input("fib_level_count", InputValue::Length(24))
                    .unwrap();
                study
                    .set_input("fib_background_opacity", InputValue::Length(200))
                    .unwrap();
                study
                    .set_input("fib_color_2", InputValue::Color(Color32::WHITE))
                    .unwrap();
                study
                    .set_input("fib_ratio_23", InputValue::Number(-2.0))
                    .unwrap();
                assert_eq!(
                    study
                        .inputs()
                        .iter()
                        .find(|i| i.id == "fib_ratio_22")
                        .unwrap()
                        .value,
                    InputValue::Number(1.0)
                );
                for input in preset.into_iter().filter(|i| i.id.starts_with("fib_")) {
                    study.set_input(&input.id, input.default).unwrap();
                }
                let manual = Drawing::new(0, tool).fib_config.unwrap();
                assert_eq!(
                    (
                        manual.levels.len(),
                        manual.background_opacity,
                        manual.levels[2].color
                    ),
                    (24, 51, [255, 152, 0, 255])
                );
            }
            study.calculate(&data[..1]);
            assert!(study.drawings().is_empty());
            study.calculate(&data);
            check(&study, &initial);
            data[9].high = 122.0;
            study.update(&data, 9);
            let moved: Vec<_> = initial
                .iter()
                .map(|&(bar, p)| (bar, if bar == 9 { 122.0 } else { p }))
                .collect();
            check(&study, &moved);
            for (i, low) in [95.0, 94.0, 93.0].into_iter().enumerate() {
                data.push(Bar::new(
                    chrono::DateTime::from_timestamp((10 + i) as i64 * 60, 0).unwrap(),
                    low,
                    100.0,
                    low,
                    low,
                    1.0,
                ));
            }
            study.update(&data, 10);
            check(&study, &updated);
            study
                .set_input("deviation_percent", InputValue::Number(50.0))
                .unwrap();
            study.calculate(&data);
            assert!(study.drawings().is_empty());
            study
                .set_input("deviation_percent", InputValue::Number(5.0))
                .unwrap();
            study.set_input("depth", InputValue::Length(100)).unwrap();
            study.calculate(&data);
            assert!(study.drawings().is_empty());
            study.calculate(&[]);
            assert!(study.drawings().is_empty() && study.values().is_empty());
        }
    }

    /// Confirmed retracement pivots take at least two bars on each side, let one bar confirm a
    /// high and then a low, use the confirming ATR percentage and retain the newest accepted leg,
    /// equally through appends, live replacements, corrections and skipped bars. Reversal-based
    /// constructions, the extension's unfiltered triples and the pitchfork's settled pivots retain
    /// their anchors.
    #[test]
    fn automatic_drawings_size_swings_by_average_true_range() {
        let series = |count: usize, seconds: i64, h: f64, mid: &dyn Fn(usize) -> f64| {
            (0..count)
                .map(|i| {
                    let mid = mid(i);
                    let time = chrono::DateTime::from_timestamp(i as i64 * seconds, 0).unwrap();
                    Bar::new(time, mid, mid + h, mid - h, mid, 1.0)
                })
                .collect::<Vec<_>>()
        };
        // Lows of 99.984375 at bars 0, 20 and 40, highs of 100.328125 at 10 and 30: 0.34%
        // swings against a threshold near 300 * 0.0469 / 100.2 = 0.14%.
        let minute = series(50, 60, 1.0 / 64.0, &|i| {
            let t = if i % 20 < 10 { i % 20 } else { 20 - i % 20 };
            100.0 + t as f64 / 32.0
        });
        // Every true range is 2, so a reversal needs 600 / close percent: the fall from 111 at
        // bar 40 reaches 5.518% at bar 51 against 5.667%, and the last pivot stays provisional.
        let daily = series(52, 86_400, 1.0, &|i| match i {
            0..=11 => 100.0 + i as f64,
            12..=26 => 111.0 - (i - 11) as f64,
            27..=40 => 96.0 + (i - 26) as f64,
            _ => 110.0 - 0.375 * (i - 40) as f64,
        });
        let (low, high) = (99.984375, 100.328125);
        for (label, bars, split, expected) in [
            (
                "minute",
                minute,
                25,
                [
                    vec![(20, low), (40, low), (30, high)],
                    vec![(30, high), (40, low)],
                    vec![(20, low), (30, high), (40, low)],
                    vec![(10, high), (20, low), (30, high)],
                ],
            ),
            (
                "daily",
                daily,
                45,
                [
                    vec![(11, 112.0), (40, 111.0), (26, 95.0)],
                    vec![(26, 95.0), (40, 111.0)],
                    vec![(11, 112.0), (26, 95.0), (40, 111.0)],
                    vec![],
                ],
            ),
        ] {
            for (kind, expected) in AutoDrawingKind::ALL.into_iter().zip(expected) {
                let name = AutoDrawing::new(kind, 5.0, 10).name().to_owned();
                let mut study = IndicatorFactory::new().create(&name).unwrap();
                let points = |study: &dyn Indicator| -> Vec<(usize, f64)> {
                    study
                        .drawings()
                        .iter()
                        .flat_map(|drawing| &drawing.chart_points)
                        .map(|p| (p.bar_idx as usize, p.price))
                        .collect()
                };
                study.calculate(&bars);
                assert_eq!(points(study.as_ref()), expected, "{label} {name}");
                study.calculate(&bars[..split]);
                study.update(&bars, split);
                assert_eq!(points(study.as_ref()), expected, "{label} {name} updated");
                if kind == AutoDrawingKind::FibonacciRetracement {
                    study.calculate(&[]);
                    for end in 1..=bars.len() {
                        study.update(&bars[..end], end - 1);
                        let mut fresh = IndicatorFactory::new().create(&name).unwrap();
                        fresh.calculate(&bars[..end]);
                        let anchors = |s: &dyn Indicator| {
                            s.drawings()
                                .iter()
                                .flat_map(|d| &d.chart_points)
                                .map(|p| (p.bar_idx as usize, p.price))
                                .collect::<Vec<_>>()
                        };
                        assert_eq!(
                            anchors(study.as_ref()),
                            anchors(fresh.as_ref()),
                            "{label} prefix {end}"
                        );
                        let mut live = bars[..end].to_vec();
                        live[end - 1].low -= 0.01;
                        study.update(&live, end - 1);
                        fresh.calculate(&live);
                        assert_eq!(
                            anchors(study.as_ref()),
                            anchors(fresh.as_ref()),
                            "{label} live {end}"
                        );
                        study.update(&bars[..end], end - 1);
                    }
                    assert_eq!(points(study.as_ref()), expected);
                }
            }
        }
        let create = |depth, period, multiple| {
            let mut study = IndicatorFactory::new()
                .create("Auto Fibonacci Retracement")
                .unwrap();
            for (id, value) in [
                ("depth", InputValue::Length(depth)),
                ("atr_period", InputValue::Length(period)),
                ("atr_multiple", InputValue::Number(multiple)),
            ] {
                study.set_input(id, value).unwrap();
            }
            study
        };
        let points = |study: &dyn Indicator| -> Vec<(usize, f64)> {
            study
                .drawings()
                .iter()
                .flat_map(|d| &d.chart_points)
                .map(|p| (p.bar_idx as usize, p.price))
                .collect()
        };
        let fixture = |rows: &[(f64, f64, f64)]| {
            rows.iter()
                .enumerate()
                .map(|(i, &(h, l, c))| {
                    Bar::new(
                        chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                        c,
                        h,
                        l,
                        c,
                        1.0,
                    )
                })
                .collect::<Vec<_>>()
        };
        // High 10 at bar 2 is confirmed by bar 4 and the low at bar 4 by bar 6, whose ATR(1) of 2.5
        // against its close of 10 asks for a 25% fall from 10.
        let base = |low| {
            fixture(&[
                (9.0, 8.0, 8.5),
                (9.5, 8.5, 9.0),
                (10.0, 9.0, 9.5),
                (9.5, 8.5, 9.0),
                (9.0, low, 8.0),
                (8.5, 7.875, 8.0),
                (10.5, 8.5, 10.0),
            ])
        };
        let check_stream = |study: &mut dyn Indicator, data: &[Bar], expected: &[(usize, f64)]| {
            study.calculate(&[]);
            assert!(study.drawings().is_empty() && study.values().is_empty());
            let values = |s: &dyn Indicator| {
                (0..s.values().len())
                    .map(|i| s.values().value(0, i))
                    .collect::<Vec<_>>()
            };
            for end in 1..=data.len() {
                study.update(&data[..end], end - 1);
                assert_eq!(study.values().len(), end);
                let mut fresh = study.clone_box();
                fresh.calculate(&data[..end]);
                assert_eq!(points(study), points(fresh.as_ref()), "append {end}");
                for i in 0..end {
                    let at: Vec<f64> = points(study)
                        .into_iter()
                        .filter(|p| p.0 == i)
                        .map(|p| p.1)
                        .collect();
                    assert!(
                        study
                            .values()
                            .value(0, i)
                            .map_or(at.is_empty(), |v| at.contains(&v)),
                        "anchor value {i} at prefix {end}"
                    );
                }
                let mut live = data[..end].to_vec();
                live[end - 1].high += 0.125;
                live[end - 1].low -= 0.125;
                study.update(&live, end - 1);
                fresh.calculate(&live);
                assert_eq!(points(study), points(fresh.as_ref()), "live {end}");
                assert_eq!(values(study), values(fresh.as_ref()), "live values {end}");
                study.update(&data[..end], end - 1);
            }
            assert_eq!(points(study), expected);
            let mut corrected = data.to_vec();
            if let Some(bar) = corrected.get_mut(1) {
                bar.high += 0.25;
            }
            study.update(&corrected, 1);
            let mut fresh = study.clone_box();
            fresh.calculate(&corrected);
            assert_eq!(
                points(study),
                points(fresh.as_ref()),
                "historical correction"
            );
            assert_eq!(values(study), values(fresh.as_ref()), "corrected values");
            study.update(
                &data[..data.len().saturating_sub(2)],
                data.len().saturating_sub(2),
            );
            fresh.calculate(&data[..data.len().saturating_sub(2)]);
            assert_eq!(points(study), points(fresh.as_ref()), "truncate");
            assert_eq!(values(study), values(fresh.as_ref()), "truncated values");
            study.calculate(&[]);
            study.update(data, 0);
            assert_eq!(points(study), expected, "reuse");
        };
        // A 22.5% fall is rejected and 25% is enough; depths below 4 still take two bars a side.
        for (low, accepted) in [(7.75, false), (7.5, true), (7.25, true)] {
            for depth in 1..=5 {
                let expected = if accepted {
                    vec![(2, 10.0), (4, low)]
                } else {
                    vec![]
                };
                check_stream(create(depth, 1, 1.0).as_mut(), &base(low), &expected);
            }
        }
        // A rejected opposite pivot cannot evict the old leg or prevent same-side replacement:
        // high 6 replaces high 2 after the rejected low 4 and the weaker high 9 changes nothing;
        // low 12 and high 15 are accepted, and low 17 (12.5% against 16.7%) is rejected.
        let mut replacement = base(7.75);
        let more = fixture(&[
            (9.5, 8.75, 9.0),
            (9.0, 8.5, 8.75),
            (10.0, 9.0, 9.5),
            (9.5, 8.75, 9.0),
            (9.0, 8.25, 8.5),
            (8.75, 8.0, 8.25),
            (9.0, 8.25, 8.75),
            (9.5, 8.5, 9.25),
            (10.0, 9.0, 9.75),
            (9.75, 9.0, 9.25),
            (9.5, 8.75, 9.0),
            (9.5, 9.0, 9.25),
            (11.0, 9.25, 10.5),
        ]);
        for (i, mut bar) in more.into_iter().enumerate() {
            bar.time = chrono::DateTime::from_timestamp((i + 7) as i64 * 60, 0).unwrap();
            replacement.push(bar);
        }
        for (end, expected) in [
            (15, vec![(6, 10.5), (12, 8.0)]),
            (18, vec![(12, 8.0), (15, 10.0)]),
            (20, vec![(12, 8.0), (15, 10.0)]),
        ] {
            let mut study = create(4, 1, 1.0);
            check_stream(study.as_mut(), &replacement[..end], &expected);
            if end == 20 {
                assert_eq!(study.values().value(0, 6), None);
            }
        }
        // No deviation, or a flat confirming bar, accepts any opposite pivot in its direction; a
        // huge depth, the ATR warm-up or an overflowing multiple accepts none.
        let mut flat = base(7.75);
        flat[6] = Bar::new(flat[6].time, 8.0, 8.0, 8.0, 8.0, 1.0);
        // Low 7 at bar 2, then high 11 at bar 4 confirmed by bar 6, whose ATR(1) is 10.5.
        let steep = |low, close| {
            fixture(&[
                (9.5, 8.5, 9.0),
                (9.0, 8.0, 8.5),
                (8.5, 7.0, 7.5),
                (9.0, 8.0, 8.5),
                (11.0, 7.75, 8.0),
                (10.0, 8.0, 9.0),
                (10.5, low, close),
            ])
        };
        for (depth, period, multiple, data, expected) in [
            (4, 1, 0.0, base(7.75), vec![(2, 10.0), (4, 7.75)]),
            // A zero multiple still accepts the leg when the ATR dwarfs a tiny confirming close.
            (4, 1, 0.0, steep(1e-307, 1e-307), vec![(2, 7.0), (4, 11.0)]),
            (4, 1, 0.0, steep(1e-308, 1e-308), vec![(2, 7.0), (4, 11.0)]),
            (4, 1, 0.0, steep(1e-307, 9.0), vec![(2, 7.0), (4, 11.0)]),
            (4, 10, 0.0, steep(1e-307, 1e-307), vec![]),
            (4, 1, 1.0, flat, vec![(2, 10.0), (4, 7.75)]),
            (usize::MAX, 1, 1.0, base(7.5), vec![]),
            (4, 10, 1.0, base(7.5), vec![]),
            (4, 1, f64::MAX, base(7.5), vec![]),
            // Large finite prices still require a 200% move at this multiple.
            (
                4,
                1,
                8.0,
                base(7.5)
                    .into_iter()
                    .map(|mut bar| {
                        bar.high *= 1e307;
                        bar.low *= 1e307;
                        bar.close *= 1e307;
                        bar.open = bar.close;
                        bar
                    })
                    .collect(),
                vec![],
            ),
        ] {
            check_stream(create(depth, period, multiple).as_mut(), &data, &expected);
        }
        // An equal high after the pivot leaves it a pivot; one before it does not.
        for (bar, expected) in [(3, vec![(2, 10.0), (4, 7.5)]), (1, vec![])] {
            let mut tied = base(7.5);
            tied[bar].high = 10.0;
            check_stream(create(4, 1, 1.0).as_mut(), &tied, &expected);
        }
        for invalid in 0..6 {
            let mut data = base(7.5);
            let mut missing = data[5].clone();
            missing.time += chrono::TimeDelta::seconds(30);
            match invalid {
                0 => missing = Bar::whitespace(missing.time),
                1 => missing.high = f64::NAN,
                2 => missing.low = f64::INFINITY,
                3 => missing.close = f64::NEG_INFINITY,
                4 => missing.high = 0.0,
                _ => missing.close = 0.0,
            }
            data.insert(6, missing);
            // ATR independently admits a zero close: the next true range is 10.5, so no leg.
            let expected = if invalid == 5 {
                vec![]
            } else {
                vec![(2, 10.0), (4, 7.5)]
            };
            check_stream(create(4, 1, 1.0).as_mut(), &data, &expected);
        }
        let mut unused = base(7.5);
        unused[6].open = f64::NAN;
        unused[6].volume = f64::INFINITY;
        check_stream(create(4, 1, 1.0).as_mut(), &unused, &[(2, 10.0), (4, 7.5)]);
        // Bar 6 is both a high and a low: its high is accepted from low 2 (57% against 30%), then
        // its low from that high (34%).
        let outside = fixture(&[
            (9.5, 8.5, 9.0),
            (9.0, 8.0, 8.5),
            (8.5, 7.0, 7.5),
            (9.0, 7.5, 8.5),
            (9.5, 8.0, 9.0),
            (9.25, 7.75, 8.5),
            (11.0, 7.25, 8.0),
            (10.0, 8.0, 9.0),
            (10.5, 7.5, 10.0),
        ]);
        check_stream(
            create(4, 1, 1.0).as_mut(),
            &outside,
            &[(6, 11.0), (6, 7.25)],
        );
        // After a gap, high 7 lies below the accepted low 2: its 7.1% distance exceeds the 5.4%
        // threshold, but in the wrong direction. The reflected series gaps up.
        let gap = fixture(&[
            (10.0, 9.5, 9.75),
            (9.75, 9.25, 9.5),
            (9.0, 7.0, 8.0),
            (8.0, 7.5, 7.75),
            (7.75, 7.25, 7.5),
            (6.0, 5.0, 5.5),
            (6.25, 4.875, 5.75),
            (6.5, 4.75, 6.0),
            (5.0, 4.625, 4.75),
            (4.75, 4.5, 4.625),
        ]);
        let reflected = gap
            .iter()
            .map(|bar| {
                Bar::new(
                    bar.time,
                    20.0 - bar.open,
                    20.0 - bar.low,
                    20.0 - bar.high,
                    20.0 - bar.close,
                    bar.volume,
                )
            })
            .collect::<Vec<_>>();
        for data in [&gap, &reflected] {
            check_stream(create(4, 1, 1.0).as_mut(), data, &[]);
        }
        let mut study = create(4, 1, 1.0);
        assert_eq!(
            study
                .inputs()
                .iter()
                .find(|i| i.id == "swing_size")
                .map(|i| (&i.value, &i.default)),
            Some((&InputValue::Choice(2), &InputValue::Choice(2)))
        );
        study.calculate(&base(7.5));
        study
            .set_input("atr_multiple", InputValue::Number(2.0))
            .unwrap();
        assert!(study.drawings().is_empty() && study.values().is_empty());
    }

    /// A configured automatic line is painted and selectable through the ordinary study path.
    #[test]
    fn automatic_drawing_uses_the_study_renderer_and_hit_test() {
        use crate::chart::coords::ChartMapping;
        use crate::chart::indicators::hit_test_indicator;
        use crate::chart::rendering::{IndicatorRenderer, RenderContext};
        use crate::scales::{PriceMap, PriceRange, PriceTransform};
        use egui::{Pos2, Rect};
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 300.0));
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(90.0, 130.0),
            0.0,
            300.0,
            false,
        );
        let coords = ChartMapping::new(rect, 30.0, 0, 9, 0.0, price);
        let data = bars();
        let mut automatic = AutoDrawing::new(AutoDrawingKind::ParallelChannel, 5.0, 3);
        let mut line = Drawing::new(0, DrawingToolType::TrendLine);
        line.completed = true;
        line.chart_points = vec![ChartPoint::new(3.0, 113.0), ChartPoint::new(9.0, 118.0)];
        automatic.drawings = vec![line];
        let a = Pos2::new(coords.idx_to_x(3), price.price_to_y(113.0));
        let b = Pos2::new(coords.idx_to_x(9), price.price_to_y(118.0));
        let midpoint = a.lerp(b, 0.5);
        for (drawing_visible, plot_visible) in [(true, true), (true, false), (false, true)] {
            automatic.drawings[0].visible = drawing_visible;
            let mut study = ConfiguredStudy::new(Box::new(automatic.clone()));
            let mut settings = study.settings();
            settings.plots[0].visible = plot_visible;
            study.apply_settings(&[], settings).unwrap();
            let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                IndicatorRenderer::render_study(
                    &RenderContext::new(ui.painter(), rect),
                    &study,
                    &data,
                    0,
                    &price,
                    &coords,
                );
            });
            let painted = output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::LineSegment{points,..} if points[0].distance(a)<0.01 && points[1].distance(b)<0.01));
            // Anchors scale the study; only the construction, not their plot geometry, is painted.
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|s| matches!(s.shape, egui::Shape::Circle(_) | egui::Shape::Path(_)))
            );
            output.drop_without_applying_deltas();
            let visible = drawing_visible && plot_visible;
            assert_eq!(painted, visible);
            assert_eq!(
                hit_test_indicator(
                    midpoint,
                    &study,
                    0,
                    0..10,
                    &coords,
                    |p| price.price_to_y(p),
                    crate::chart::rendering::PlotLayer::Foreground,
                )
                .is_some(),
                visible
            );
            assert_eq!(
                crate::studies::plots::drawing_prices(&study, 0..10)
                    .next()
                    .is_some(),
                visible
            );
        }

        // Literal study colours survive either theme, including an explicitly saved palette.
        for theme in [crate::theme::Theme::light(), crate::theme::Theme::dark()] {
            for (legacy, color) in [
                (false, Color32::from_rgb(129, 199, 132)),
                (true, Color32::from_rgb(255, 152, 0)),
            ] {
                let mut retracement =
                    AutoDrawing::new(AutoDrawingKind::FibonacciRetracement, 5.0, 3);
                if legacy {
                    retracement = retracement.with_fibonacci_config(FibonacciConfig::for_tool(
                        DrawingToolType::FibonacciRetracement,
                    ));
                }
                retracement.calculate(&data);
                let study = ConfiguredStudy::new(Box::new(retracement));
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    IndicatorRenderer::render_study(
                        &RenderContext::new(ui.painter(), rect),
                        &study,
                        &data,
                        0,
                        &price,
                        &coords,
                    );
                });
                let painted = output.shapes.iter().any(|s| {
                    matches!(&s.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == color)
                });
                output.drop_without_applying_deltas();
                assert!(painted, "legacy palette {legacy}");
            }
        }

        // Zoom between anchors: the construction still supplies the independent scale's range.
        automatic.drawings[0].visible = true;
        let mut study = ConfiguredStudy::new(Box::new(automatic));
        study.set_scale(crate::studies::StudyScale::Independent);
        let zoomed = ChartMapping::new(rect, 400.0, 6, 7, 0.0, price);
        let mapped = crate::chart::rendering::study_mapping(&study, &zoomed);
        for value in [113.0, 118.0] {
            assert!((0.0..=300.0).contains(&mapped.price_to_y(value)));
        }

        // Projected levels must fit even when none of the swing anchors are in view.
        let mut extension = AutoDrawing::new(AutoDrawingKind::FibonacciExtension, 5.0, 3);
        extension.calculate(&data);
        let prices: Vec<_> = crate::studies::plots::drawing_prices(&extension, 10..12).collect();
        // C + 2.618*(B-A) = 100 + 2.618*(113-100) = 134.034.
        assert!(prices.iter().any(|p| (p - 134.034).abs() < 1e-4));
        let mut state = crate::studies::ChartState::new(crate::model::BarData::from_bars(data));
        state.time_scale_mut().set_width(400.0);
        let transform = state.fit_price_scale([&extension as &dyn Indicator]);
        let range = state.price_scale().range();
        // The 4.236 level: 100 + 4.236*13 = 155.068.
        assert!(transform.to_price(range.min) <= 100.0);
        assert!(transform.to_price(range.max) >= 155.068);
        let mut extension = ConfiguredStudy::new(Box::new(extension));
        let mut hidden = extension.settings();
        hidden.plots[0].visible = false;
        extension.apply_settings(&[], hidden).unwrap();
        assert!(
            crate::studies::plots::drawing_prices(&extension, 10..12)
                .next()
                .is_none()
        );

        // Levels fit where they are drawn, between B and C or on to an extended side, whatever
        // the Background; the anchors fit where the A to B to C trend runs.
        let data: Vec<_> = (0..80)
            .map(|i| {
                let p = 100.0 + (i % 20).min(20 - i % 20) as f64;
                let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
                Bar::new(time, p, p + 0.5, p - 0.5, p, 1.0)
            })
            .collect();
        let color = [0, 0, 0, 255];
        // Levels at 110.5 + (99.5 - 110.5) * r: 0.5 for r = 10, 220.5 for r = -10.
        let (low, high) = (0.5, 220.5);
        let none = FibonacciConfig {
            levels: vec![
                FibonacciLevel::new(10.0, "10", color),
                FibonacciLevel::new(-10.0, "-10", color),
            ],
            show_background: false,
            extend_left: false,
            extend_right: false,
            ..FibonacciConfig::extension_default()
        };
        // Views before C's leg, inside it and after it: chart logical range, independent base
        // bar, and whether the levels fit there.
        let views = [
            ("before", 51.0, 59.0, 57),
            ("inside", 63.0, 67.0, 67),
            ("after", 72.0, 79.0, 82),
        ];
        let configs = [
            ("none", none.clone(), [false, true, false]),
            (
                "extend left",
                FibonacciConfig {
                    extend_left: true,
                    ..none.clone()
                },
                [true, true, false],
            ),
            (
                "extend right",
                FibonacciConfig {
                    extend_right: true,
                    ..none.clone()
                },
                [false, true, true],
            ),
            (
                "background",
                FibonacciConfig {
                    show_background: true,
                    ..none.clone()
                },
                [false, true, false],
            ),
        ];
        for (name, config, fits) in configs {
            let mut extension = AutoDrawing::catalogue(AutoDrawingKind::FibonacciExtension)
                .with_fibonacci_config(config);
            extension.calculate(&data);
            let anchors: Vec<_> = extension.drawings[0]
                .chart_points
                .iter()
                .map(|p| (p.bar_idx, p.price))
                .collect();
            assert_eq!(anchors, [(50.0, 110.5), (60.0, 99.5), (70.0, 110.5)]);
            for ((view, left, right, base), fits) in views.into_iter().zip(fits) {
                for scale in ["main", "pane", "independent"] {
                    let (bottom, top) = if scale == "independent" {
                        let mut study = ConfiguredStudy::new(Box::new(extension.clone()));
                        study.set_scale(crate::studies::StudyScale::Independent);
                        let view = ChartMapping::new(rect, 40.0, 0, base, 0.0, price);
                        let mapped = crate::chart::rendering::study_mapping(&study, &view);
                        let (transform, range) = (mapped.price.transform(), mapped.price.range());
                        (transform.to_price(range.min), transform.to_price(range.max))
                    } else {
                        let mut chart =
                            crate::Chart::new(crate::model::BarData::from_bars(data.clone()));
                        let id = chart.add_indicator(Box::new(extension.clone()));
                        if scale == "pane" {
                            let pane = chart.add_pane();
                            assert!(chart.move_series_to_pane(id, pane));
                        }
                        // A pane also fits the bar whose edge is on its border: before ends at 58.
                        let right = right - f32::from(scale == "pane" && view == "before");
                        let ctx = egui::Context::default();
                        for _ in 0..2 {
                            chart.set_visible_logical_range(crate::model::LogicalRange::new(
                                left, right,
                            ));
                            crate::widget::test_frames::frame(&ctx, &mut chart, 0.0, Vec::new());
                        }
                        let axis =
                            crate::widget::PaneScale::Named(crate::model::SeriesScale::Right);
                        let scale = chart
                            .pane_scale(chart.series_pane(id).unwrap(), axis)
                            .unwrap();
                        let (transform, range) = (scale.transform(), scale.range());
                        (transform.to_price(range.min), transform.to_price(range.max))
                    };
                    let row = format!("{scale} {name} {view}: {bottom}..{top}");
                    assert_eq!(top >= high, fits, "{row}");
                    if fits {
                        assert!(bottom <= low, "{row}");
                    }
                    if view == "before" && scale != "main" {
                        assert!(bottom <= 99.5 && top >= 110.5, "{row}");
                    }
                }
            }
        }
    }

    /// Each fork type draws what its placed tool draws on the same pivots with Extend lines on, and
    /// Extend left runs the median and every tine back to the pane's left edge.
    #[test]
    fn auto_pitchfork_types_draw_as_the_fork_tools() {
        use DrawingToolType as T;
        use egui::{Rect, pos2};
        let rect = Rect::from_min_max(pos2(-100.0, -1000.0), pos2(200.0, 1000.0));
        let outline = |drawing: &Drawing| {
            let mut drawing = drawing.clone();
            drawing.update_screen_coords(|bar| bar * 10.0, |price| (120.0 - price) as f32 * 10.0);
            drawing.outline(rect).unwrap()
        };
        let anchors = [(3.0, 113.0), (5.0, 100.0), (9.0, 118.0)];
        // Pivots at (30, 70), (50, 200) and (90, 20): where the median starts, and its heights at
        // the pane's left and right edges.
        for (choice, tool, start, left, right) in [
            (0, T::Pitchfork, pos2(30.0, 70.0), -60.0, 240.0),
            (1, T::SchiffPitchfork, pos2(30.0, 135.0), 216.25, 28.75),
            // Falls 25 over 30: 135 + 140 * 25 / 30 and 135 - 160 * 25 / 30.
            (
                2,
                T::ModifiedSchiffPitchfork,
                pos2(40.0, 135.0),
                251.66667,
                1.66667,
            ),
            // Falls 115 over 50: 110 + 170 * 115 / 50 and 110 - 130 * 115 / 50.
            (3, T::InsidePitchfork, pos2(70.0, 110.0), 501.0, -189.0),
        ] {
            for extend_left in [false, true] {
                let row = format!("{tool:?}, extend left {extend_left}");
                let mut study =
                    ConfiguredStudy::new(IndicatorFactory::new().create("Auto Pitchfork").unwrap());
                for (id, value) in [
                    ("swing_size", InputValue::Choice(1)),
                    ("depth", InputValue::Length(3)),
                    ("fork_type", InputValue::Choice(choice)),
                    ("fork_extend_left", InputValue::Toggle(extend_left)),
                ] {
                    study.set_input(id, value).unwrap();
                }
                study.calculate(&bars());
                let [drawing] = study.drawings() else {
                    panic!("{row}: {:?}", study.drawings());
                };
                assert_eq!(drawing.tool_type, tool, "{row}");
                let points: Vec<_> = drawing
                    .chart_points
                    .iter()
                    .map(|p| (p.bar_idx, p.price))
                    .collect();
                assert_eq!(points, anchors, "{row}");

                let drawn = outline(drawing);
                let mut placed = Drawing::new(1, tool);
                placed.chart_points = anchors
                    .map(|(bar, price)| ChartPoint::new(bar, price))
                    .to_vec();
                placed.extend_left = extend_left;
                placed.pitchfork.as_mut().unwrap().extend_lines = true;
                let placed = outline(&placed);
                assert_eq!(drawn.lines, placed.lines, "{row}");
                assert_eq!(drawn.areas, placed.areas, "{row}");

                let start = if extend_left {
                    pos2(-100.0, left)
                } else {
                    start
                };
                let median = drawn.lines[0];
                for (got, want) in median.into_iter().zip([start, pos2(200.0, right)]) {
                    assert!(got.distance(want) < 1e-3, "{row}: {median:?}");
                }
                // The median, the half-distance pair and the tines, before the construction legs.
                for line in &drawn.lines[..5] {
                    assert_eq!(
                        (line[0].x + 100.0).abs() < 1e-3,
                        extend_left,
                        "{row}: {line:?}"
                    );
                    assert!((line[1].x - 200.0).abs() < 1e-3, "{row}: {line:?}");
                }
            }
        }
    }

    /// A study's trend line, ray, extended line, info line or trend angle extends past the anchor each side
    /// names. Drawn right to left from bar 9 to bar 3, Right runs on past bar 3 towards bar 0
    /// and Left past bar 9 towards later bars, so its prices count in a view over bars 0..2 or
    /// in one over bars 20..30, never both, and always in bars 4..6 between its anchors. A
    /// vertical one at bar 5 extends along the price axis and reaches neither view. A rectangle
    /// extends towards the pane's sides whichever way it was drawn. A pitchfork of any type runs
    /// on past its last pivot, and back past its first only with Extend left.
    #[test]
    fn study_lines_drawn_right_to_left_scale_to_the_side_they_extend() {
        use crate::drawings::DrawingToolType as T;
        let (reversed, forward) = ([(9.0, 118.0), (3.0, 113.0)], [(3.0, 113.0), (9.0, 118.0)]);
        let vertical = [(5.0, 113.0), (5.0, 118.0)];
        let (right, left) = ((false, true), (true, false));
        // Counted in bars 0..2 and in bars 20..30: for the lines, then for the rectangle.
        for (anchors, flags, lines, sides) in [
            (reversed, right, (true, false), (false, true)),
            (reversed, left, (false, true), (true, false)),
            (forward, right, (false, true), (false, true)),
            (forward, left, (true, false), (true, false)),
            (vertical, right, (false, false), (false, true)),
            (vertical, left, (false, false), (true, false)),
        ] {
            for tool in [
                T::TrendLine,
                T::Ray,
                T::ExtendedLine,
                T::InfoLine,
                T::TrendAngle,
                T::Rect,
            ] {
                let mut drawing = Drawing::new(1, tool);
                drawing.chart_points = anchors
                    .iter()
                    .map(|&(bar, price)| ChartPoint::new(bar, price))
                    .collect();
                (drawing.extend_left, drawing.extend_right) = flags;
                drawing.completed = true;
                let mut study = AutoDrawing::new(AutoDrawingKind::ParallelChannel, 5.0, 3);
                study.drawings = vec![drawing];
                let (before, after) = if tool == T::Rect { sides } else { lines };
                for (bars, visible) in [(0..2, before), (4..6, true), (20..30, after)] {
                    let prices: Vec<_> =
                        crate::studies::plots::drawing_prices(&study, bars.clone()).collect();
                    let want = if visible {
                        anchors.map(|(_, price)| price).to_vec()
                    } else {
                        Vec::new()
                    };
                    assert_eq!(prices, want, "{tool:?} {anchors:?} {flags:?} {bars:?}");
                }
            }
        }
        for tool in [
            T::Pitchfork,
            T::SchiffPitchfork,
            T::ModifiedSchiffPitchfork,
            T::InsidePitchfork,
        ] {
            for extend_left in [false, true] {
                let mut drawing = Drawing::new(1, tool);
                drawing.chart_points = [(3.0, 113.0), (5.0, 100.0), (9.0, 118.0)]
                    .map(|(bar, price)| ChartPoint::new(bar, price))
                    .to_vec();
                drawing.pitchfork.as_mut().unwrap().extend_lines = true;
                drawing.extend_left = extend_left;
                drawing.completed = true;
                let mut study = AutoDrawing::new(AutoDrawingKind::Pitchfork, 5.0, 3);
                study.drawings = vec![drawing];
                for (bars, visible) in [
                    (0..2, extend_left),
                    (4..6, true),
                    (20..30, true),
                    (4..4, false),
                ] {
                    let prices: Vec<_> =
                        crate::studies::plots::drawing_prices(&study, bars.clone()).collect();
                    let want = if visible {
                        vec![113.0, 100.0, 118.0]
                    } else {
                        Vec::new()
                    };
                    assert_eq!(prices, want, "{tool:?} {extend_left} {bars:?}");
                }
            }
        }
    }

    /// The extension anchors on the latest three confirmed pivots whose last leg takes back
    /// 23.6% to 100% of the leg before it, which the catalogue's study finds by bars alone:
    /// small regular swings draw, a leg past the start of the one before draws nothing, a new
    /// extreme of the forming bar moves nothing, and a study saved with ATR swings keeps them.
    #[test]
    fn extension_anchors_on_confirmed_swings_that_retrace_their_leg() {
        let series = |count: usize, close: &dyn Fn(usize) -> f64| {
            (0..count)
                .map(|i| {
                    let c = close(i);
                    let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
                    Bar::new(time, c, c + 0.5, c - 0.5, c, 1.0)
                })
                .collect::<Vec<_>>()
        };
        // Swing high 120.5 at bar 20, low 118 at 26 and high 119.9 at 32, each confirmed 5 bars
        // later: the last leg takes back 1.9 of the first leg's 2.5, 76%.
        let small = series(40, &|i| match i {
            0..=20 => 100.0 + i as f64,
            21..=26 => 120.0 - 0.25 * (i - 20) as f64,
            27..=32 => 118.5 + 0.15 * (i - 26) as f64,
            _ => 119.4 - 0.1 * (i - 32) as f64,
        });
        // Highs 130.5 at bar 15 and 140.5 at 45 around the low 109.5 at 30: the last leg takes
        // back 31 of the first leg's 21. The low at bar 0 has no bars before it.
        let overshoot = series(56, &|i| match i {
            0..=15 => 100.0 + 2.0 * i as f64,
            16..=30 => 130.0 - 4.0 * (i - 15) as f64 / 3.0,
            31..=45 => 110.0 + 2.0 * (i - 30) as f64,
            _ => 140.0 - 0.8 * (i - 45) as f64,
        });
        let anchors = |study: &dyn Indicator| -> Vec<(usize, f64)> {
            study
                .drawings()
                .iter()
                .flat_map(|drawing| &drawing.chart_points)
                .map(|p| (p.bar_idx as usize, p.price))
                .collect()
        };
        let near = |got: &[(usize, f64)], want: &[(usize, f64)]| {
            got.len() == want.len()
                && got
                    .iter()
                    .zip(want)
                    .all(|(g, w)| g.0 == w.0 && (g.1 - w.1).abs() < 1e-9)
        };
        let expected = [(20, 120.5), (26, 118.0), (32, 119.9)];
        let mut study = IndicatorFactory::new()
            .create("Auto Fibonacci Extension")
            .unwrap();
        study.calculate(&overshoot);
        assert_eq!(anchors(study.as_ref()), [], "overshoot");
        study.calculate(&small);
        assert!(
            near(&anchors(study.as_ref()), &expected),
            "{:?}",
            anchors(study.as_ref())
        );
        let (config, prices) = study.drawings()[0].fib_levels().unwrap();
        let one = config
            .visible_levels()
            .zip(prices)
            .find(|(level, _)| level.value == 1.0)
            .unwrap()
            .1;
        assert!((one - 117.4).abs() < 1e-9, "level 1 at {one}");
        // A new high, then a new low, on the forming bar is not confirmed and moves nothing.
        let mut forming = small.clone();
        for low in [forming[39].low, 100.0] {
            (forming[39].high, forming[39].low) = (130.0, low);
            study.update(&forming, 39);
            assert!(
                near(&anchors(study.as_ref()), &expected),
                "forming low {low}"
            );
        }
        // New studies find swings by bars, and reset to it.
        let swing_size = |study: &dyn Indicator| {
            let input = study
                .inputs()
                .into_iter()
                .find(|i| i.id == "swing_size")
                .unwrap();
            (input.value, input.default)
        };
        assert_eq!(
            swing_size(study.as_ref()),
            (InputValue::Choice(2), InputValue::Choice(2))
        );
        // Choice 0 is still the ATR multiple, so a study saved with it keeps Zig Zag swings,
        // which three average true ranges filter out of the small swings.
        study
            .set_input("swing_size", InputValue::Choice(0))
            .unwrap();
        study.calculate(&small);
        assert_eq!(anchors(study.as_ref()), []);
        assert!(
            study
                .set_input("swing_size", InputValue::Choice(3))
                .is_err()
        );
        let mut pitchfork = IndicatorFactory::new().create("Auto Pitchfork").unwrap();
        assert!(
            pitchfork
                .set_input("swing_size", InputValue::Choice(3))
                .is_err()
        );
    }

    /// A new Auto Pitchfork anchors on the three confirmed pivots before the newest one,
    /// without a deviation filter, identically from a fresh calculation and streaming updates.
    #[test]
    fn auto_pitchfork_draws_the_three_settled_pivots() {
        let series = |shift: f64| {
            (0..46)
                .map(|i| {
                    let t = if i % 20 < 10 { i % 20 } else { 20 - i % 20 };
                    let c = 100.0 + t as f64 - shift;
                    Bar::new(
                        chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                        c,
                        c + 0.5,
                        c - 0.5,
                        c,
                        1.0,
                    )
                })
                .collect::<Vec<_>>()
        };
        let bars = series(0.0);
        let mut study =
            ConfiguredStudy::new(IndicatorFactory::new().create("Auto Pitchfork").unwrap());
        assert_eq!(
            study
                .inputs()
                .iter()
                .find(|input| input.id == "swing_size")
                .map(|input| (&input.value, &input.default)),
            Some((&InputValue::Choice(2), &InputValue::Choice(2)))
        );
        assert!(
            study
                .set_input("swing_size", InputValue::Choice(3))
                .is_err()
        );

        // Depth 10 checks 5 bars a side: high 10 confirms on bar 15, low 20 on 25, high 30 on 35
        // and low 40 on 45, so 45 bars hold three pivots and draw nothing.
        study.calculate(&bars[..45]);
        assert!(study.drawings().is_empty());
        assert!((0..45).all(|i| study.values().value(0, i).is_none()));

        let anchors = |study: &ConfiguredStudy| -> Vec<(f32, f64)> {
            study.drawings()[0]
                .chart_points
                .iter()
                .map(|p| (p.bar_idx, p.price))
                .collect()
        };
        let expected = [(10.0, 110.5), (20.0, 99.5), (30.0, 110.5)];
        study.calculate(&bars);
        assert_eq!(study.drawings().len(), 1);
        assert_eq!(study.drawings()[0].tool_type, DrawingToolType::Pitchfork);
        assert_eq!(anchors(&study), expected);
        for i in 0..bars.len() {
            let want = match i {
                10 | 30 => Some(110.5),
                20 => Some(99.5),
                _ => None,
            };
            assert_eq!(study.values().value(0, i), want, "bar {i}");
        }

        // Incremental update at bar 45 confirms the fourth pivot and matches fresh calculation.
        let mut streamed =
            ConfiguredStudy::new(IndicatorFactory::new().create("Auto Pitchfork").unwrap());
        streamed.calculate(&bars[..45]);
        assert!(streamed.drawings().is_empty());
        streamed.update(&bars, 45);
        assert_eq!(streamed.drawings().len(), 1);
        assert_eq!(streamed.drawings()[0].tool_type, DrawingToolType::Pitchfork);
        assert_eq!(anchors(&streamed), expected);
        for i in 0..bars.len() {
            assert_eq!(
                streamed.values().value(0, i),
                study.values().value(0, i),
                "streamed bar {i}"
            );
        }

        // Negative and zero prices work without a percentage filter.
        let signed = series(105.0);
        study.calculate(&signed);
        assert_eq!(anchors(&study), [(10.0, 5.5), (20.0, -5.5), (30.0, 5.5)]);

        // A non-finite bar is skipped while source indices stay aligned to the remaining bars.
        let mut with_gap = bars.clone();
        let mut bad = bars[42].clone();
        bad.time += chrono::TimeDelta::seconds(30);
        bad.close = f64::NAN;
        with_gap.insert(43, bad);
        study.calculate(&with_gap);
        assert_eq!(anchors(&study), expected);
    }

    /// The pitchfork's median and nine levels each take their own saved style, independent of the
    /// study's line colour.
    #[test]
    fn auto_pitchfork_levels_follow_their_inputs_and_saves() {
        use crate::studies::StudyTemplate;
        let level = |value, visible, color, line_style, width| PitchforkLevel {
            value,
            visible,
            color,
            line_style,
            width: Some(width),
        };
        let expected_defaults = vec![
            level(0.0, true, [244, 67, 54, 255], LineStyle::Solid, 1.0),
            level(0.25, false, [255, 183, 77, 255], LineStyle::Solid, 1.0),
            level(0.382, false, [129, 199, 132, 255], LineStyle::Solid, 1.0),
            level(0.5, true, [76, 175, 80, 255], LineStyle::Solid, 1.0),
            level(0.618, false, [0, 150, 136, 255], LineStyle::Solid, 1.0),
            level(0.75, false, [100, 181, 246, 255], LineStyle::Solid, 1.0),
            level(1.0, true, [41, 98, 255, 255], LineStyle::Solid, 1.0),
            level(1.5, false, [156, 39, 176, 255], LineStyle::Solid, 1.0),
            level(1.75, false, [233, 30, 99, 255], LineStyle::Solid, 1.0),
            level(2.0, false, [233, 30, 99, 255], LineStyle::Solid, 1.0),
        ];
        let data = bars();
        let mut study =
            ConfiguredStudy::new(IndicatorFactory::new().create("Auto Pitchfork").unwrap());
        study
            .set_input("swing_size", InputValue::Choice(1))
            .unwrap();
        study.set_input("depth", InputValue::Length(3)).unwrap();
        study.calculate(&data);
        assert_eq!(
            study.drawings()[0].pitchfork.as_ref().unwrap().levels,
            expected_defaults
        );

        for (id, value) in [
            ("fork_median_width", InputValue::Number(2.0)),
            ("fork_median_pattern", InputValue::Choice(1)),
            ("fork_visible_0", InputValue::Toggle(true)),
            ("fork_ratio_0", InputValue::Number(0.3)),
            (
                "fork_color_0",
                InputValue::Color(Color32::from_rgb(10, 20, 30)),
            ),
            ("fork_width_0", InputValue::Number(3.0)),
            ("fork_pattern_0", InputValue::Choice(2)),
            ("fork_visible_5", InputValue::Toggle(false)),
        ] {
            study.set_input(id, value).unwrap();
        }
        study.set_color(0, Color32::from_rgb(1, 2, 3));
        study.calculate(&data);

        let mut expected_edited = expected_defaults;
        expected_edited[0] = level(0.0, true, [244, 67, 54, 255], LineStyle::Dashed, 2.0);
        expected_edited[1] = level(0.3, true, [10, 20, 30, 255], LineStyle::Dotted, 3.0);
        expected_edited[6] = level(1.0, false, [41, 98, 255, 255], LineStyle::Solid, 1.0);
        assert_eq!(
            study.drawings()[0].pitchfork.as_ref().unwrap().levels,
            expected_edited
        );

        for (id, value) in [
            ("fork_ratio_0", InputValue::Number(100.5)),
            ("fork_width_0", InputValue::Number(0.25)),
            ("fork_pattern_0", InputValue::Choice(5)),
            ("fork_ratio_9", InputValue::Number(1.0)),
        ] {
            assert!(study.set_input(id, value).is_err(), "{id}");
        }

        let json = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
        let saved: StudyTemplate = serde_json::from_str(&json).unwrap();
        let mut restored = saved.create().unwrap();
        restored.calculate(&data);
        assert_eq!(
            restored.drawings()[0].pitchfork.as_ref().unwrap().levels,
            expected_edited
        );
    }

    // Literal study saves from the previous defaults.
    const LEGACY_FIBONACCI: &str = r#"{"name":"Auto Fibonacci Extension","inputs":[["swing_size",{"Choice":0}],["atr_multiple",{"Number":3.0}],["atr_period",{"Length":10}],["deviation_percent",{"Number":5.0}],["depth",{"Length":10}],["fib_show_prices",{"Choice":0}],["fib_show_levels",{"Choice":0}],["fib_levels_as_percent",{"Toggle":false}],["fib_labels_on_left",{"Toggle":true}],["fib_reverse",{"Toggle":false}],["fib_extend_left",{"Toggle":false}],["fib_extend_right",{"Toggle":true}],["fib_background",{"Toggle":true}],["fib_background_opacity",{"Length":51}],["fib_logarithmic",{"Toggle":false}],["fib_level_count",{"Length":24}],["fib_visible_0",{"Toggle":true}],["fib_ratio_0",{"Number":0.0}],["fib_label_0",{"Text":""}],["fib_color_0",{"Color":[128,128,128,255]}],["fib_price_0",{"Toggle":true}],["fib_visible_1",{"Toggle":true}],["fib_ratio_1",{"Number":0.23600000143051147}],["fib_label_1",{"Text":""}],["fib_color_1",{"Color":[242,54,69,255]}],["fib_price_1",{"Toggle":true}],["fib_visible_2",{"Toggle":true}],["fib_ratio_2",{"Number":0.38199999928474426}],["fib_label_2",{"Text":""}],["fib_color_2",{"Color":[255,152,0,255]}],["fib_price_2",{"Toggle":true}],["fib_visible_3",{"Toggle":true}],["fib_ratio_3",{"Number":0.5}],["fib_label_3",{"Text":""}],["fib_color_3",{"Color":[76,175,80,255]}],["fib_price_3",{"Toggle":true}],["fib_visible_4",{"Toggle":true}],["fib_ratio_4",{"Number":0.6179999709129333}],["fib_label_4",{"Text":""}],["fib_color_4",{"Color":[8,153,129,255]}],["fib_price_4",{"Toggle":true}],["fib_visible_5",{"Toggle":true}],["fib_ratio_5",{"Number":0.7860000133514404}],["fib_label_5",{"Text":""}],["fib_color_5",{"Color":[0,188,212,255]}],["fib_price_5",{"Toggle":true}],["fib_visible_6",{"Toggle":true}],["fib_ratio_6",{"Number":1.0}],["fib_label_6",{"Text":""}],["fib_color_6",{"Color":[128,128,128,255]}],["fib_price_6",{"Toggle":true}],["fib_visible_7",{"Toggle":true}],["fib_ratio_7",{"Number":1.6180000305175781}],["fib_label_7",{"Text":""}],["fib_color_7",{"Color":[41,98,255,255]}],["fib_price_7",{"Toggle":true}],["fib_visible_8",{"Toggle":true}],["fib_ratio_8",{"Number":2.618000030517578}],["fib_label_8",{"Text":""}],["fib_color_8",{"Color":[242,54,69,255]}],["fib_price_8",{"Toggle":true}],["fib_visible_9",{"Toggle":true}],["fib_ratio_9",{"Number":3.618000030517578}],["fib_label_9",{"Text":""}],["fib_color_9",{"Color":[156,39,176,255]}],["fib_price_9",{"Toggle":true}],["fib_visible_10",{"Toggle":true}],["fib_ratio_10",{"Number":4.236000061035156}],["fib_label_10",{"Text":""}],["fib_color_10",{"Color":[233,30,99,255]}],["fib_price_10",{"Toggle":true}],["fib_visible_11",{"Toggle":false}],["fib_ratio_11",{"Number":1.2719999551773071}],["fib_label_11",{"Text":""}],["fib_color_11",{"Color":[255,152,0,255]}],["fib_price_11",{"Toggle":true}],["fib_visible_12",{"Toggle":false}],["fib_ratio_12",{"Number":1.4140000343322754}],["fib_label_12",{"Text":""}],["fib_color_12",{"Color":[242,54,69,255]}],["fib_price_12",{"Toggle":true}],["fib_visible_13",{"Toggle":false}],["fib_ratio_13",{"Number":2.2720000743865967}],["fib_label_13",{"Text":""}],["fib_color_13",{"Color":[255,152,0,255]}],["fib_price_13",{"Toggle":true}],["fib_visible_14",{"Toggle":false}],["fib_ratio_14",{"Number":2.4140000343322754}],["fib_label_14",{"Text":""}],["fib_color_14",{"Color":[76,175,80,255]}],["fib_price_14",{"Toggle":true}],["fib_visible_15",{"Toggle":false}],["fib_ratio_15",{"Number":2.0}],["fib_label_15",{"Text":""}],["fib_color_15",{"Color":[8,153,129,255]}],["fib_price_15",{"Toggle":true}],["fib_visible_16",{"Toggle":false}],["fib_ratio_16",{"Number":3.0}],["fib_label_16",{"Text":""}],["fib_color_16",{"Color":[0,188,212,255]}],["fib_price_16",{"Toggle":true}],["fib_visible_17",{"Toggle":false}],["fib_ratio_17",{"Number":3.2720000743865967}],["fib_label_17",{"Text":""}],["fib_color_17",{"Color":[128,128,128,255]}],["fib_price_17",{"Toggle":true}],["fib_visible_18",{"Toggle":false}],["fib_ratio_18",{"Number":3.4140000343322754}],["fib_label_18",{"Text":""}],["fib_color_18",{"Color":[41,98,255,255]}],["fib_price_18",{"Toggle":true}],["fib_visible_19",{"Toggle":false}],["fib_ratio_19",{"Number":4.0}],["fib_label_19",{"Text":""}],["fib_color_19",{"Color":[242,54,69,255]}],["fib_price_19",{"Toggle":true}],["fib_visible_20",{"Toggle":false}],["fib_ratio_20",{"Number":4.271999835968018}],["fib_label_20",{"Text":""}],["fib_color_20",{"Color":[156,39,176,255]}],["fib_price_20",{"Toggle":true}],["fib_visible_21",{"Toggle":false}],["fib_ratio_21",{"Number":4.414000034332275}],["fib_label_21",{"Text":""}],["fib_color_21",{"Color":[233,30,99,255]}],["fib_price_21",{"Toggle":true}],["fib_visible_22",{"Toggle":false}],["fib_ratio_22",{"Number":4.618000030517578}],["fib_label_22",{"Text":""}],["fib_color_22",{"Color":[255,152,0,255]}],["fib_price_22",{"Toggle":true}],["fib_visible_23",{"Toggle":false}],["fib_ratio_23",{"Number":4.763999938964844}],["fib_label_23",{"Text":""}],["fib_color_23",{"Color":[8,153,129,255]}],["fib_price_23",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
    const OMITTED_FIBONACCI: &str = r#"{"name":"Auto Fibonacci Retracement","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
    const LEGACY_PITCHFORK: &str = r#"{"name":"Auto Pitchfork","inputs":[["swing_size",{"Choice":1}],["atr_multiple",{"Number":3.0}],["atr_period",{"Length":10}],["deviation_percent",{"Number":5.0}],["depth",{"Length":3}],["fork_transparency",{"Length":60}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,4,3,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;

    /// Older complete and partial saves retain their levels, options and drawing pane identity, and
    /// a pitchfork saved before its fork type stays Original without a left extension.
    #[test]
    fn automatic_drawing_saves_keep_explicit_and_omitted_inputs() {
        use crate::studies::{CustomIndicator, StudyTemplate, StudyTemplateSet};
        use crate::{Chart, model::BarData};
        use InputValue::{Choice, Color, Length, Number, Text, Toggle};
        let complete: StudyTemplate = serde_json::from_str(LEGACY_FIBONACCI).unwrap();
        let omitted: StudyTemplate = serde_json::from_str(OMITTED_FIBONACCI).unwrap();
        let history = (0..50)
            .map(|i| {
                let t = if i % 20 < 10 { i % 20 } else { 20 - i % 20 };
                let c = 100.0 + t as f64 / 32.0;
                Bar::new(
                    chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    c,
                    c + 1.0 / 64.0,
                    c - 1.0 / 64.0,
                    c,
                    1.0,
                )
            })
            .collect::<Vec<_>>();
        let factory = IndicatorFactory::new();
        let input_values = |study: &dyn Indicator| {
            study
                .inputs()
                .into_iter()
                .map(|i| (i.id, i.value))
                .collect::<Vec<_>>()
        };
        let fork: StudyTemplate = serde_json::from_str(LEGACY_PITCHFORK).unwrap();
        let mut restored = fork.create().unwrap();
        restored.calculate(&bars());
        let inputs = restored.inputs();
        for (id, value) in fork.inputs.iter().cloned().chain([
            ("fork_type".to_owned(), Choice(0)),
            ("fork_extend_left".to_owned(), Toggle(false)),
        ]) {
            let input = inputs.iter().find(|input| input.id == id);
            assert_eq!(input.map(|input| &input.value), Some(&value), "{id}");
        }
        assert_eq!(restored.settings(), fork.settings);
        let [drawing] = restored.drawings() else {
            panic!("{:?}", restored.drawings());
        };
        assert_eq!(drawing.tool_type, DrawingToolType::Pitchfork);
        assert!(!drawing.extend_left);
        let config = drawing.pitchfork.as_ref().unwrap();
        assert!(config.extend_lines);
        assert_eq!(config.background_opacity, 102);
        let drawn_levels = |study: &dyn Indicator, plot_width: f32| {
            let levels = &study.drawings()[0].pitchfork.as_ref().unwrap().levels;
            let visible: Vec<_> = levels
                .iter()
                .filter(|level| level.visible)
                .map(|level| {
                    (
                        level.value,
                        level.color,
                        level.width.unwrap_or(plot_width),
                        level.line_style,
                    )
                })
                .collect();
            let hidden_15 = levels
                .iter()
                .find(|level| (level.value - 1.5).abs() < 1e-6)
                .map(|level| {
                    (
                        level.visible,
                        level.color,
                        level.width.unwrap_or(plot_width),
                        level.line_style,
                    )
                });
            (visible, hidden_15)
        };
        assert_eq!(
            drawn_levels(restored.as_ref(), 1.0),
            (
                vec![
                    (0.0, [244, 67, 54, 255], 1.0, LineStyle::Solid),
                    (0.5, [76, 175, 80, 255], 1.0, LineStyle::Solid),
                    (1.0, [41, 98, 255, 255], 1.0, LineStyle::Solid),
                ],
                Some((false, [41, 98, 255, 255], 1.0, LineStyle::Solid)),
            )
        );
        let mut recoloured_fork = fork.clone();
        recoloured_fork.settings.plots[0].color = Color32::from_rgb(156, 39, 176);
        recoloured_fork.settings.plots[0].width = 2.0;
        let mut restored_recoloured = recoloured_fork.create().unwrap();
        restored_recoloured.calculate(&bars());
        let purple = [156, 39, 176, 255];
        assert_eq!(
            drawn_levels(restored_recoloured.as_ref(), 2.0),
            (
                vec![
                    (0.0, purple, 2.0, LineStyle::Solid),
                    (0.5, purple, 2.0, LineStyle::Solid),
                    (1.0, purple, 2.0, LineStyle::Solid),
                ],
                Some((false, purple, 2.0, LineStyle::Solid)),
            )
        );

        for name in ["Auto Fibonacci Retracement", "Auto Fibonacci Extension"] {
            let mut legacy = complete.clone();
            legacy.name = name.into();
            let mut all_omitted = omitted.clone();
            all_omitted.name = name.into();
            let mut rows = vec![legacy.clone(), all_omitted];
            for missing in [
                vec!["fib_level_count"],
                vec!["fib_background_opacity", "fib_color_2"],
            ] {
                let mut save = legacy.clone();
                save.inputs
                    .retain(|(id, _)| !missing.contains(&id.as_str()));
                // An explicit field after an absent count must be applied after the injected count.
                save.inputs.push(("fib_ratio_23".into(), Number(-4.5)));
                save.inputs
                    .retain(|(id, value)| id != "fib_ratio_23" || *value == Number(-4.5));
                rows.push(save);
            }
            for count in [0, 23, 24] {
                let mut save = legacy.clone();
                save.inputs.retain(|(id, _)| !id.starts_with("fib_"));
                save.inputs.extend([
                    ("fib_level_count".into(), Length(count)),
                    ("fib_background_opacity".into(), Length(0)),
                    ("fib_background".into(), Toggle(false)),
                    ("fib_reverse".into(), Toggle(true)),
                    ("fib_extend_right".into(), Toggle(false)),
                    ("fib_show_prices".into(), Choice(1)),
                    ("fib_show_levels".into(), Choice(2)),
                    ("fib_logarithmic".into(), Toggle(true)),
                ]);
                if count > 0 {
                    save.inputs.extend([
                        (format!("fib_ratio_{}", count - 1), Number(-1.25)),
                        (
                            format!("fib_color_{}", count - 1),
                            Color(Color32::from_rgba_unmultiplied(30, 80, 140, 170)),
                        ),
                        (format!("fib_visible_{}", count - 1), Toggle(false)),
                        (format!("fib_label_{}", count - 1), Text("custom".into())),
                        (format!("fib_price_{}", count - 1), Toggle(false)),
                    ]);
                }
                rows.push(save);
            }
            // Refused deviation repair must compose with omitted-level restoration.
            let mut repaired = omitted.clone();
            repaired.name = name.into();
            repaired
                .inputs
                .push(("deviation_percent".into(), Number(0.0)));
            rows.push(repaired);
            for (row, save) in rows.iter().enumerate() {
                let mut restored = save.create().unwrap();
                let count = save
                    .inputs
                    .iter()
                    .find_map(|(id, v)| match (id.as_str(), v) {
                        ("fib_level_count", Length(n)) => Some(*n),
                        _ => None,
                    })
                    .unwrap_or(24);
                let inputs = input_values(restored.as_ref());
                let get = |id: &str| inputs.iter().find(|(key, _)| key == id).unwrap().1.clone();
                assert_eq!(get("fib_level_count"), Length(count), "{name} row {row}");
                for (id, value) in &save.inputs {
                    if id != "deviation_percent" {
                        assert_eq!(get(id), *value, "{name} row {row}: {id}");
                    }
                }
                let expected = |id: &str| {
                    save.inputs
                        .iter()
                        .find(|(key, _)| key == id)
                        .or_else(|| legacy.inputs.iter().find(|(key, _)| key == id))
                        .unwrap()
                        .1
                        .clone()
                };
                for id in [
                    "fib_background_opacity",
                    "fib_color_2",
                    "fib_ratio_22",
                    "fib_ratio_23",
                    "fib_color_23",
                ] {
                    if !id.ends_with("_2") || count > 2 {
                        if id.ends_with("_22") && count <= 22 || id.ends_with("_23") && count <= 23
                        {
                            continue;
                        }
                        assert_eq!(get(id), expected(id), "{name} row {row}: {id}");
                    }
                }
                restored.calculate(&history);
                let saved_again = StudyTemplate::from_study(restored.as_ref());
                let mut again = saved_again.create().unwrap();
                again.calculate(&history);
                assert_eq!(input_values(again.as_ref()), inputs);
                assert_eq!(
                    format!("{:?}", again.drawings()),
                    format!("{:?}", restored.drawings())
                );
            }
            let fresh = factory.create(name).unwrap();
            let new_save = StudyTemplate::from_study(fresh.as_ref());
            assert_eq!(
                input_values(new_save.create().unwrap().as_ref()),
                input_values(fresh.as_ref())
            );
            assert_eq!(
                fresh
                    .inputs()
                    .iter()
                    .find(|i| i.id == "fib_level_count")
                    .unwrap()
                    .value,
                Length(22)
            );

            let (low, high) = (99.984375, 100.328125);
            for (mode, deviation, expected_mode) in [
                (Some(0), false, 0),
                (Some(1), false, 1),
                (None, true, 1),
                (
                    None,
                    false,
                    if name == "Auto Fibonacci Retracement" {
                        0
                    } else {
                        2
                    },
                ),
                (Some(2), false, 2),
            ] {
                let mut save = if mode == Some(2) {
                    new_save.clone()
                } else {
                    omitted_with_name(&omitted, name)
                };
                save.inputs.retain(|(id, _)| id != "swing_size");
                if let Some(mode) = mode {
                    save.inputs.push(("swing_size".into(), Choice(mode)));
                }
                if deviation {
                    save.inputs.push(("deviation_percent".into(), Number(5.0)));
                }
                let mut restored = save.create().unwrap();
                restored.calculate(&history);
                assert_eq!(
                    restored
                        .inputs()
                        .iter()
                        .find(|i| i.id == "swing_size")
                        .unwrap()
                        .value,
                    Choice(expected_mode)
                );
                let anchors = |study: &dyn Indicator| {
                    study
                        .drawings()
                        .iter()
                        .flat_map(|d| &d.chart_points)
                        .map(|p| (p.bar_idx as usize, p.price))
                        .collect::<Vec<_>>()
                };
                let expected = match (name, expected_mode) {
                    (_, 1) => vec![],
                    ("Auto Fibonacci Retracement", 0) => vec![(20, low), (30, high)],
                    ("Auto Fibonacci Retracement", _) => vec![(30, high), (40, low)],
                    (_, 0) => vec![(10, high), (20, low), (30, high)],
                    _ => vec![(20, low), (30, high), (40, low)],
                };
                assert_eq!(
                    anchors(restored.as_ref()),
                    expected,
                    "{name} mode {mode:?}, deviation {deviation}"
                );
                let mut again = StudyTemplate::from_study(restored.as_ref())
                    .create()
                    .unwrap();
                again.calculate(&history);
                assert_eq!(anchors(again.as_ref()), expected);
            }

            let mut chart = Chart::new(BarData::from_bars(bars()));
            let id = chart.add_indicator(omitted_with_name(&omitted, name).create().unwrap());
            let pane = chart.add_pane();
            assert!(chart.move_series_to_pane(id, pane));
            let mut line = Drawing::new(0, DrawingToolType::TrendLine);
            line.pane = Some(pane.0);
            let data = bars();
            let drawing = chart
                .create_drawing(line, &[(data[3].time, 113.0), (data[5].time, 100.0)])
                .unwrap();
            let mut stored = serde_json::to_value(chart.save_drawings().unwrap()).unwrap();
            let inputs = stored["drawings"][0]["pane"]["studies"][0][1]
                .as_array_mut()
                .unwrap();
            // Without a mode or a saved percentage this identity used the old ATR default.
            inputs.retain(|i| {
                !i[0].as_str().unwrap().starts_with("fib_")
                    && i[0] != "swing_size"
                    && i[0] != "deviation_percent"
            });
            let mut destination = Chart::new(BarData::from_bars(data));
            let mut set = StudyTemplateSet::default();
            set.studies.push(omitted_with_name(&omitted, name));
            set.panes.push(vec![0]);
            let installed = destination.apply_study_template_set(&set).unwrap()[0];
            assert!(
                destination
                    .load_drawings(&stored.to_string())
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                destination.drawing_pane(drawing),
                Some(destination.series_pane(installed).unwrap())
            );
            #[cfg(feature = "ui")]
            {
                let snapshot = destination.snapshot().unwrap();
                let mut layout = Chart::new(BarData::from_bars(bars()));
                assert!(layout.restore(&snapshot).unwrap().is_empty());
                let restored = layout
                    .indicators()
                    .find(|(_, study)| study.name() == name)
                    .unwrap()
                    .0;
                assert_eq!(
                    layout.drawing_pane(drawing),
                    Some(layout.series_pane(restored).unwrap())
                );
            }
            let mut host = IndicatorFactory::new();
            host.register(name, move || {
                Box::new(
                    CustomIndicator::new(name, |bars: &[Bar]| {
                        vec![IndicatorValue::Single(1.0); bars.len()]
                    })
                    .with_inputs(
                        vec![
                            StudyInput::new(
                                "fib_level_count",
                                "Custom count",
                                Length(4),
                                InputKind::Length(0, 24),
                            ),
                            StudyInput::new(
                                "swing_size",
                                "Custom mode",
                                Choice(1),
                                InputKind::Choice(vec!["A".into(), "B".into()]),
                            ),
                        ],
                        |bars, _, _, _| vec![IndicatorValue::Single(1.0); bars.len()],
                    )
                    .unwrap(),
                )
            });
            let save = StudyTemplate::from_study(host.create(name).unwrap().as_ref());
            assert_eq!(
                input_values(save.create_with(&host).unwrap().as_ref()),
                input_values(&ConfiguredStudy::new(host.create(name).unwrap()))
            );
        }
        fn omitted_with_name(saved: &StudyTemplate, name: &str) -> StudyTemplate {
            let mut saved = saved.clone();
            saved.name = name.into();
            saved
        }
    }
}
