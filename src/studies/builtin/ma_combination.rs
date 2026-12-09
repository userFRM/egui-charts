//! Moving average combinations and their crossing markers.

use super::{EMA, HMA, SMA, SmoothedMA, VWMA, WMA};
use crate::model::{Bar, PriceSource};
use crate::studies::stepper::Stepper;
use crate::studies::{
    CrossDirection, Indicator, IndicatorFill, IndicatorLineStyle, IndicatorMarker, IndicatorValue,
    IndicatorValues, InputKind, PlotStyle, PlotType, StudyInput,
};
use egui::Color32;

/// Average formula used by a line of [`MACombination`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AverageType {
    /// Arithmetic mean of a complete window.
    Simple,
    /// Exponential smoothing with alpha 2/(period+1), seeded by the mean of the first
    /// `period` prices, with no value before it.
    Exponential,
    /// Linear weights 1 through period, newest heaviest.
    Weighted,
    /// Wilder smoothing with alpha 1/period, seeded by a complete SMA.
    Smoothed,
    /// Price weighted by volume over a complete window.
    VolumeWeighted,
    /// Hull's weighted average of twice the half-length WMA minus the full WMA.
    Hull,
}

impl AverageType {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Simple => "SMA",
            Self::Exponential => "EMA",
            Self::Weighted => "WMA",
            Self::Smoothed => "SMMA",
            Self::VolumeWeighted => "VWMA",
            Self::Hull => "HMA",
        }
    }

    pub(super) fn build(self, period: usize) -> Box<dyn Indicator> {
        match self {
            Self::Simple => Box::new(SMA::new(period)),
            Self::Exponential => Box::new(EMA::new(period)),
            Self::Weighted => Box::new(WMA::new(period)),
            Self::Smoothed => Box::new(SmoothedMA::new(period)),
            Self::VolumeWeighted => Box::new(VWMA::new(period)),
            Self::Hull => Box::new(HMA::new(period)),
        }
    }
}

/// One moving average's formula, length, input price and colour.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AverageLine {
    /// Average formula.
    pub kind: AverageType,
    /// Window length; zero is treated as one (Hull requires two).
    pub period: usize,
    /// Source price; defaults to close.
    pub source: PriceSource,
    /// Line colour.
    pub color: Color32,
}

impl AverageLine {
    /// A moving average of closing prices.
    pub fn new(kind: AverageType, period: usize, color: Color32) -> Self {
        Self {
            kind,
            period: period.max(1),
            source: PriceSource::Close,
            color,
        }
    }

    /// Select this line's input price independently of the other lines.
    pub fn with_source(mut self, source: PriceSource) -> Self {
        self.source = source;
        self
    }
}

/// The most averages a combination holds.
const MAX_AVERAGES: usize = 14;

/// The average index of a per-average input id such as `period_2`.
fn average_slot(id: &str) -> Option<usize> {
    let (field, index) = id.rsplit_once('_')?;
    if matches!(field, "period" | "kind" | "source") {
        index.parse().ok()
    } else {
        None
    }
}

/// The common Simple, Exponential or Weighted formula, or Simple for mixed formulas.
fn shared(lines: &[AverageLine]) -> usize {
    let kind = lines[0].kind;
    if lines.iter().all(|line| line.kind == kind) {
        [
            AverageType::Simple,
            AverageType::Exponential,
            AverageType::Weighted,
        ]
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(0)
    } else {
        0
    }
}

/// Two to fourteen independently configured averages. Two to four form a
/// combination; longer configurations form a ribbon. Each line keeps its
/// standalone study's seed and warm-up. A missing line is NaN.
///
/// Crossings of lines 0 and 1 are marked by default. A touch does not cross: a mark appears
/// only when the last nonzero difference changes sign. With Mark touches, a mark appears on
/// every bar whose difference sign (below, equal, above) differs from the previous bar's, so a
/// touch is marked where it starts and where it ends. A missing value breaks the comparison
/// in both modes. Equality on the first bar the two averages are compared, at the start or
/// after a missing value, is not a touch.
///
/// Its inputs hold the number of averages, the crossing pair and the colouring by direction,
/// then the length, formula and price of each average, so that a template recreates it.
#[derive(Clone)]
pub struct MACombination {
    lines: Vec<AverageLine>,
    defaults: Vec<AverageLine>,
    values: IndicatorValues,
    averages: Vec<Box<dyn Indicator>>,
    sourced: Vec<Vec<Bar>>,
    crossing: Stepper<(usize, Option<std::cmp::Ordering>)>,
    markers: Vec<IndicatorMarker>,
    /// The two averages whose crossings are marked, numbered from 1; 0 picks none.
    cross: [usize; 2],
    default_cross: [usize; 2],
    touch_crosses: bool,
    crosses: Option<Color32>,
    legacy_crosses: bool,
    max_period: usize,
    shared_method: bool,
    weighted_delay: bool,
    /// Whether each line is coloured by its own direction, the slowest wide and filled.
    directional: bool,
    default_directional: bool,
    visible: bool,
}

impl std::fmt::Debug for MACombination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MACombination")
            .field("lines", &self.lines)
            .field("defaults", &self.defaults)
            .field("values", &self.values)
            .field("crossing", &self.crossing)
            .field("markers", &self.markers)
            .field("cross", &self.cross)
            .field("default_cross", &self.default_cross)
            .field("touch_crosses", &self.touch_crosses)
            .field("crosses", &self.crosses)
            .field("legacy_crosses", &self.legacy_crosses)
            .field("max_period", &self.max_period)
            .field("shared_method", &self.shared_method)
            .field("weighted_delay", &self.weighted_delay)
            .field("directional", &self.directional)
            .field("default_directional", &self.default_directional)
            .field("visible", &self.visible)
            .finish_non_exhaustive()
    }
}

impl MACombination {
    /// Create two to fourteen lines. Returns an error for any other count.
    pub fn new(lines: Vec<AverageLine>) -> Result<Self, &'static str> {
        if !(2..=MAX_AVERAGES).contains(&lines.len()) {
            return Err("a combination needs 2 to 14 averages");
        }
        let lines: Vec<_> = lines
            .into_iter()
            .map(|mut line| {
                line.period = line
                    .period
                    .max(if line.kind == AverageType::Hull { 2 } else { 1 });
                line
            })
            .collect();
        Ok(Self {
            defaults: lines.clone(),
            lines,
            values: IndicatorValues::new(),
            averages: Vec::new(),
            sourced: Vec::new(),
            crossing: Stepper::default(),
            markers: Vec::new(),
            cross: [1, 2],
            default_cross: [1, 2],
            touch_crosses: false,
            crosses: None,
            legacy_crosses: false,
            max_period: usize::MAX,
            shared_method: false,
            weighted_delay: false,
            directional: false,
            default_directional: false,
            visible: true,
        })
    }

    /// Choose the ordered pair to mark. Up means the first crosses above the
    /// second. Both indices must exist and differ.
    pub fn with_crossing_pair(mut self, first: usize, second: usize) -> Result<Self, &'static str> {
        if first == second || first >= self.lines.len() || second >= self.lines.len() {
            return Err("crossing indices must name two different averages");
        }
        self.cross = [first + 1, second + 1];
        self.default_cross = self.cross;
        Ok(self)
    }

    /// Twelve exponential averages of lengths 5, 10, ..., 60, coloured by their
    /// own direction. The slowest is 3 px with a purple fill fading to the bottom.
    pub fn ribbon() -> Self {
        let purple = Color32::from_rgb(98, 55, 174);
        let mut study = Self::new(
            (1..=12)
                .map(|i| AverageLine::new(AverageType::Exponential, i * 5, purple))
                .collect(),
        )
        .unwrap();
        study.directional = true;
        study.default_directional = true;
        study.without_crossings()
    }

    /// Mark no crossings until a pair is chosen.
    pub(super) fn without_crossings(mut self) -> Self {
        self.cross = [0, 0];
        self.default_cross = [0, 0];
        self
    }

    pub(super) fn with_crosses(mut self, color: Color32) -> Self {
        self.crosses = Some(color);
        self
    }

    pub(super) fn with_shared_method(mut self) -> Self {
        self.shared_method = true;
        // Presets with a shared Method start a weighted average one bar later.
        self.weighted_delay = true;
        self
    }

    pub(super) fn with_max_period(mut self, max: usize) -> Self {
        self.max_period = max;
        self
    }

    /// A single-hue ribbon, all lines 1 px, without a fill or crossing markers.
    pub fn muted_ribbon() -> Self {
        let mut study = Self::ribbon();
        study.directional = false;
        study.default_directional = false;
        for (i, line) in study.lines.iter_mut().enumerate() {
            line.color = Color32::from_rgb(
                75 + (44 * i / 11) as u8,
                13 + (8 * i / 11) as u8,
                76 + (45 * i / 11) as u8,
            );
        }
        study.defaults = study.lines.clone();
        study
    }

    /// The zero-based averages whose crossings are marked: two different picks among the lines.
    fn crossing_pair(&self) -> Option<(usize, usize)> {
        let [first, second] = self.cross;
        let picked = |pick: usize| (1..=self.lines.len()).contains(&pick);
        if first != second && picked(first) && picked(second) {
            Some((first - 1, second - 1))
        } else {
            None
        }
    }

    /// The inputs a preset offers: those of its averages, its crossing pair among them or None,
    /// and, for a ribbon, its colouring by direction. A preset keeps its number of averages;
    /// `counted` lists that number as an input no editor shows, so that a save made while the
    /// preset drew another number restores as saved.
    pub(super) fn preset_inputs(&self, ribbon: bool, counted: bool) -> Vec<StudyInput> {
        self.inputs()
            .into_iter()
            .filter(|input| match input.id.as_str() {
                "average_count" => counted,
                "directional" => ribbon,
                _ => true,
            })
            .map(|mut input| {
                if input.id == "average_count"
                    || (self.shared_method && input.id.starts_with("kind_"))
                {
                    input = input.shown_when("cross_first", Vec::new());
                }
                if let ("cross_first" | "cross_second", InputKind::Choice(picks)) =
                    (input.id.as_str(), &mut input.kind)
                {
                    picks.truncate(self.lines.len() + 1);
                }
                input
            })
            .collect()
    }
}

impl Indicator for MACombination {
    /// Crossing markers stay on their bars, so only an unmarked combination can be offset.
    fn draws_only_plots(&self) -> bool {
        self.crossing_pair().is_none()
    }

    fn inputs(&self) -> Vec<crate::studies::StudyInput> {
        use crate::studies::InputValue;
        let kinds = [
            AverageType::Simple,
            AverageType::Exponential,
            AverageType::Weighted,
            AverageType::Smoothed,
            AverageType::VolumeWeighted,
            AverageType::Hull,
        ];
        let sources = PriceSource::all();
        let picks: Vec<String> = (0..=MAX_AVERAGES)
            .map(|pick| {
                if pick == 0 {
                    "None".to_owned()
                } else {
                    pick.to_string()
                }
            })
            .collect();
        let mut inputs = vec![
            StudyInput::new(
                "average_count",
                "Averages",
                InputValue::Length(self.lines.len()),
                InputKind::Length(2, MAX_AVERAGES),
            )
            .with_default(InputValue::Length(self.defaults.len())),
            StudyInput::new(
                "directional",
                "Colour by direction",
                InputValue::Toggle(self.directional),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(self.default_directional)),
            StudyInput::new(
                "cross_first",
                "Crossing average",
                InputValue::Choice(self.cross[0]),
                InputKind::Choice(picks.clone()),
            )
            .with_default(InputValue::Choice(self.default_cross[0])),
            StudyInput::new(
                "cross_second",
                "Crossed average",
                InputValue::Choice(self.cross[1]),
                InputKind::Choice(picks),
            )
            .with_default(InputValue::Choice(self.default_cross[1])),
            StudyInput::new(
                "touch_crosses",
                "Mark touches",
                InputValue::Toggle(self.touch_crosses),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
        ];
        if self.crosses.is_some() {
            // Older two-plot saves keep their fixed crossing markers across later saves.
            inputs.push(
                StudyInput::new(
                    "legacy_crosses",
                    "Legacy crossing markers",
                    InputValue::Toggle(self.legacy_crosses),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(false))
                .shown_when("cross_first", Vec::new()),
            );
        }
        inputs.extend(self.lines.iter().enumerate().flat_map(|(index, line)| {
            // An average added after construction has no construction default; it is its own.
            let default = self.defaults.get(index).unwrap_or(line);
            [
                crate::studies::inputs::holding(
                    StudyInput::new(
                        format!("period_{index}"),
                        format!("Length {}", index + 1),
                        InputValue::Length(line.period),
                        InputKind::Length(
                            if line.kind == AverageType::Hull { 2 } else { 1 },
                            self.max_period,
                        ),
                    )
                    .with_default(InputValue::Length(default.period)),
                ),
                StudyInput::new(
                    format!("kind_{index}"),
                    format!("Average {}", index + 1),
                    InputValue::Choice(kinds.iter().position(|kind| *kind == line.kind).unwrap()),
                    InputKind::Choice(kinds.iter().map(|kind| kind.label().to_owned()).collect()),
                )
                .with_default(InputValue::Choice(
                    kinds.iter().position(|kind| *kind == default.kind).unwrap(),
                )),
                StudyInput::new(
                    format!("source_{index}"),
                    format!("Source {}", index + 1),
                    InputValue::Choice(
                        sources
                            .iter()
                            .position(|source| *source == line.source)
                            .unwrap(),
                    ),
                    InputKind::Choice(
                        sources
                            .iter()
                            .map(|source| source.label().to_owned())
                            .collect(),
                    ),
                )
                .with_default(InputValue::Choice(
                    sources
                        .iter()
                        .position(|source| *source == default.source)
                        .unwrap(),
                )),
            ]
        }));
        if self.shared_method {
            inputs.extend([
                StudyInput::new(
                    "method",
                    "Method",
                    InputValue::Choice(shared(&self.lines)),
                    InputKind::Choice(
                        ["Simple", "Exponential", "Weighted"]
                            .map(String::from)
                            .to_vec(),
                    ),
                )
                .with_default(InputValue::Choice(shared(&self.defaults))),
                StudyInput::new(
                    "weighted_delay",
                    "Weighted starts one bar later",
                    InputValue::Toggle(self.weighted_delay),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(true))
                .shown_when("method", vec![2]),
            ]);
        }
        inputs
    }

    /// `average_count` resizes the averages, so it comes first in an applied set of inputs; an
    /// input of an average past the last has nothing to edit and is accepted unchanged. Averages
    /// added take the settings the study was built with at their place, or copy the last one.
    /// A crossing pick past the averages, or the same average twice, marks no crossings.
    fn set_input(
        &mut self,
        id: &str,
        value: crate::studies::InputValue,
    ) -> Result<(), crate::studies::StudyError> {
        use crate::studies::InputValue;
        if average_slot(id).is_some_and(|index| (self.lines.len()..MAX_AVERAGES).contains(&index)) {
            return Ok(());
        }
        let mut schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
        // The editor can show a held older length; new edits still use the declared bound.
        if id.starts_with("period_")
            && let InputKind::Length(_, max) = &mut schema.kind
        {
            *max = self.max_period;
        }
        if value != schema.value
            && !schema.accepts(&value)
            && !crate::studies::inputs::restores(id, &value)
        {
            return Err(crate::studies::StudyError::invalid_input(id));
        }
        match (id, value) {
            ("average_count", InputValue::Length(count)) => {
                self.lines.truncate(count);
                while self.lines.len() < count {
                    let index = self.lines.len();
                    let line = self
                        .defaults
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| self.lines[index - 1].clone());
                    self.lines.push(line);
                }
            }
            ("method", InputValue::Choice(method)) => {
                if method != shared(&self.lines) {
                    for line in &mut self.lines {
                        line.kind = [
                            AverageType::Simple,
                            AverageType::Exponential,
                            AverageType::Weighted,
                        ][method];
                    }
                }
            }
            ("weighted_delay", InputValue::Toggle(delay)) => self.weighted_delay = delay,
            ("directional", InputValue::Toggle(directional)) => self.directional = directional,
            ("cross_first", InputValue::Choice(pick)) => self.cross[0] = pick,
            ("cross_second", InputValue::Choice(pick)) => self.cross[1] = pick,
            ("touch_crosses", InputValue::Toggle(touches)) => self.touch_crosses = touches,
            ("legacy_crosses", InputValue::Toggle(legacy)) => self.legacy_crosses = legacy,
            (id, value) => {
                let (field, index) = id
                    .rsplit_once('_')
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
                let index: usize = index
                    .parse()
                    .map_err(|_| crate::studies::StudyError::UnknownInput(id.into()))?;
                let line = self
                    .lines
                    .get_mut(index)
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
                match (field, value) {
                    ("period", InputValue::Length(period)) => line.period = period,
                    ("kind", InputValue::Choice(kind)) => {
                        line.kind = [
                            AverageType::Simple,
                            AverageType::Exponential,
                            AverageType::Weighted,
                            AverageType::Smoothed,
                            AverageType::VolumeWeighted,
                            AverageType::Hull,
                        ][kind];
                        line.period =
                            line.period
                                .max(if line.kind == AverageType::Hull { 2 } else { 1 });
                    }
                    ("source", InputValue::Choice(source)) => {
                        line.source = PriceSource::all()[source]
                    }
                    _ => return Err(crate::studies::StudyError::UnknownInput(id.into())),
                }
            }
        }
        self.calculate(&[]);
        Ok(())
    }

    fn name(&self) -> &str {
        "MA Combination"
    }
    fn desc(&self) -> &str {
        "Independently configured moving averages and crossing markers"
    }
    fn calculate(&mut self, data: &[Bar]) {
        self.update(data, 0);
    }
    fn update(&mut self, data: &[Bar], from: usize) {
        let len = self.values.len();
        let start = if len > 0 && from >= len - 1 && data.len() >= len {
            from.min(len)
        } else {
            0
        };
        if start == 0 {
            self.averages = self
                .lines
                .iter()
                .map(|line| line.kind.build(line.period))
                .collect();
            self.sourced = vec![Vec::new(); self.lines.len()];
        }
        for ((line, average), sourced) in self
            .lines
            .iter()
            .zip(&mut self.averages)
            .zip(&mut self.sourced)
        {
            if line.source == PriceSource::Close {
                average.update(data, start);
            } else {
                sourced.truncate(start);
                sourced.extend(data[start..].iter().map(|bar| {
                    let mut bar = bar.clone();
                    bar.close = line.source.compute(bar.open, bar.high, bar.low, bar.close);
                    bar
                }));
                average.update(sourced, start);
            }
        }
        let pair = self.crossing_pair();
        let crosses_plot = self.crosses.is_some() && !self.legacy_crosses;
        self.markers
            .truncate(self.markers.partition_point(|marker| marker.bar < start));
        self.crossing
            .run(data, start, &mut self.values, |state, _bar| {
                let i = state.0;
                state.0 += 1;
                let mut lines: Vec<_> = self
                    .averages
                    .iter()
                    .zip(&self.lines)
                    .map(|(average, line)| {
                        if self.weighted_delay
                            && line.kind == AverageType::Weighted
                            && i < line.period
                        {
                            f64::NAN
                        } else {
                            average.values().value(0, i).unwrap_or(f64::NAN)
                        }
                    })
                    .collect();
                if lines.iter().all(|v| !v.is_finite()) {
                    state.1 = None;
                    return IndicatorValue::None;
                }
                let mut cross = f64::NAN;
                if let Some((first, second)) = pair {
                    if lines[first].is_finite() && lines[second].is_finite() {
                        let direction = lines[first].partial_cmp(&lines[second]).unwrap();
                        // Equality where the comparison starts is no touch: the averages met
                        // from no side.
                        if direction != std::cmp::Ordering::Equal
                            || (self.touch_crosses && state.1.is_some())
                        {
                            if let Some(previous) = state.1.filter(|p| *p != direction) {
                                cross = lines[first];
                                if !crosses_plot {
                                    self.markers.push(IndicatorMarker {
                                        bar: i,
                                        value: cross,
                                        direction: if direction > previous {
                                            CrossDirection::Up
                                        } else {
                                            CrossDirection::Down
                                        },
                                    });
                                }
                            }
                            state.1 = Some(direction);
                        }
                    } else {
                        state.1 = None;
                    }
                }
                if crosses_plot {
                    lines.push(cross);
                }
                IndicatorValue::Multiple(lines)
            });
    }
    fn is_incremental(&self) -> bool {
        true
    }
    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn colors(&self) -> Vec<Color32> {
        self.lines
            .iter()
            .map(|line| line.color)
            .chain(self.crosses.filter(|_| !self.legacy_crosses))
            .collect()
    }
    fn set_colors(&mut self, colors: Vec<Color32>) {
        if let Some(color) = colors.get(self.lines.len())
            && self.crosses.is_some()
        {
            self.crosses = Some(*color);
        }
        for (line, color) in self.lines.iter_mut().zip(colors) {
            line.color = color;
        }
    }
    fn line_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                format!(
                    "{}({})",
                    line.kind.label(),
                    line.period
                        .max(if line.kind == AverageType::Hull { 2 } else { 1 })
                )
            })
            .collect();
        if self.crosses.is_some() && !self.legacy_crosses {
            names.push("Crosses".to_owned());
        }
        names
    }
    fn plot_style(&self, line: usize) -> PlotStyle {
        if !self.legacy_crosses
            && line == self.lines.len()
            && let Some(color) = self.crosses
        {
            return PlotStyle {
                color,
                width: 4.0,
                pattern: crate::model::LineStyle::Solid,
                plot_type: PlotType::Crosses,
                visible: true,
            };
        }
        PlotStyle {
            color: self
                .lines
                .get(line)
                .map_or(Color32::WHITE, |average| average.color),
            width: self.line_style(line).width,
            pattern: crate::model::LineStyle::Solid,
            plot_type: PlotType::Line,
            visible: true,
        }
    }
    fn plot_tagged(&self, line: usize) -> bool {
        line < self.lines.len() && self.line_count() <= 4
    }
    fn marker_style(&self) -> Option<PlotStyle> {
        self.crosses
            .filter(|_| self.legacy_crosses)
            .map(|color| PlotStyle {
                color,
                width: 4.0,
                pattern: crate::model::LineStyle::Solid,
                plot_type: PlotType::Crosses,
                visible: true,
            })
    }
    fn markers(&self) -> &[IndicatorMarker] {
        &self.markers
    }
    fn line_style(&self, line: usize) -> IndicatorLineStyle {
        match self.lines.get(line) {
            Some(average) if self.directional => {
                let slowest = line + 1 == self.lines.len();
                IndicatorLineStyle {
                    width: if slowest { 3.0 } else { 1.0 },
                    rising: Some(average.color),
                    falling: Some(Color32::from_rgb(38, 198, 218)),
                    fill: slowest.then_some(IndicatorFill {
                        color: Color32::from_rgb(98, 55, 174),
                        top_alpha: 38,
                        bottom_alpha: 10,
                    }),
                }
            }
            _ => IndicatorLineStyle::default(),
        }
    }

    fn is_visible(&self) -> bool {
        self.visible
    }
    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

// Preserve the existing public preset types and their constructors while sharing all calculation.
macro_rules! impl_ma_preset {
    ($ty:ident, $name:literal, $description:literal) => {
        impl crate::studies::Indicator for $ty {
            fn inputs(&self) -> Vec<crate::studies::StudyInput> {
                self.inner.preset_inputs(
                    matches!($name, "MA Ribbon"),
                    matches!($name, "Multi MA" | "MA Ribbon"),
                )
            }
            fn set_input(
                &mut self,
                id: &str,
                value: crate::studies::InputValue,
            ) -> Result<(), crate::studies::StudyError> {
                let schema = self
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == id)
                    .ok_or_else(|| crate::studies::StudyError::UnknownInput(id.into()))?;
                if value != schema.value
                    && !schema.accepts(&value)
                    && !crate::studies::inputs::restores(id, &value)
                {
                    return Err(crate::studies::StudyError::invalid_input(id));
                }
                self.inner.set_input(id, value)
            }
            fn name(&self) -> &str {
                $name
            }
            fn desc(&self) -> &str {
                $description
            }
            fn calculate(&mut self, data: &[crate::model::Bar]) {
                self.inner.calculate(data);
            }
            fn update(&mut self, data: &[crate::model::Bar], from: usize) {
                self.inner.update(data, from);
            }
            fn is_incremental(&self) -> bool {
                self.inner.is_incremental()
            }
            fn values(&self) -> &crate::studies::IndicatorValues {
                self.inner.values()
            }
            fn colors(&self) -> Vec<egui::Color32> {
                self.inner.colors()
            }
            fn set_colors(&mut self, colors: Vec<egui::Color32>) {
                if colors.len() >= self.inner.line_count() {
                    self.inner.set_colors(colors);
                }
            }
            fn line_names(&self) -> Vec<String> {
                let mut names = self.inner.line_names();
                if matches!($name, "MA Cross" | "EMA Cross") {
                    names[0] = format!("Fast {}", names[0]);
                    names[1] = format!("Slow {}", names[1]);
                }
                names
            }
            fn plot_style(&self, line: usize) -> crate::studies::PlotStyle {
                self.inner.plot_style(line)
            }
            fn plot_tagged(&self, line: usize) -> bool {
                // Multi MA tags every average, however many it draws; ribbons of more than four
                // do not.
                if matches!($name, "Multi MA") {
                    line < self.inner.line_count()
                } else {
                    self.inner.plot_tagged(line)
                }
            }
            fn marker_style(&self) -> Option<crate::studies::PlotStyle> {
                self.inner.marker_style()
            }
            fn markers(&self) -> &[crate::studies::IndicatorMarker] {
                self.inner.markers()
            }
            fn draws_only_plots(&self) -> bool {
                self.inner.draws_only_plots()
            }
            fn line_style(&self, line: usize) -> crate::studies::IndicatorLineStyle {
                self.inner.line_style(line)
            }
            fn is_visible(&self) -> bool {
                self.inner.is_visible()
            }
            fn set_visible(&mut self, visible: bool) {
                self.inner.set_visible(visible);
            }
            fn clone_box(&self) -> Box<dyn crate::studies::Indicator> {
                Box::new(self.clone())
            }
        }
    };
}
pub(super) use impl_ma_preset;

#[cfg(test)]
mod tests {
    use crate::model::Bar;
    use crate::studies::test_support::make_bar;
    use crate::studies::{IndicatorFactory, InputKind, InputValue};

    /// Closes rise from 0 to 59, fall from 60 to 1, then rise from 2 to 60. The first two
    /// averages cross on the fall except the equal 10-bar means, which first part on the fall
    /// and cross on bar 120: the simple mean 4.7 drops below the exponential one, about 4.864.
    #[test]
    fn presets_offer_their_crossing_pair_with_none() {
        use crate::studies::{ConfiguredStudy, Indicator, StudyTemplate};
        use InputValue::Choice;
        use egui::Color32;
        let bars: Vec<Bar> = (0..60)
            .chain((1..=60).rev())
            .chain(2..=60)
            .map(|close| make_bar(f64::from(close)))
            .collect();
        let orange = Color32::from_rgb(0xFF, 0x6D, 0x00);
        let green = Color32::from_rgb(0x43, 0xA0, 0x47);
        let blue = Color32::from_rgb(0x21, 0x96, 0xF3);
        let cyan = Color32::from_rgb(0x26, 0xC6, 0xDA);
        for (name, names, colors, marked) in [
            (
                "MA Cross",
                vec!["Fast SMA(9)", "Slow SMA(21)", "Crosses"],
                vec![orange, green, crate::studies::palette::BLUE],
                true,
            ),
            (
                "EMA Cross",
                vec!["Fast EMA(9)", "Slow EMA(26)", "Crosses"],
                vec![orange, green, crate::studies::palette::LIGHT_BLUE],
                true,
            ),
            (
                "SMA/EMA Cross",
                vec!["SMA(10)", "EMA(10)", "Crosses"],
                vec![orange, green, crate::studies::palette::LIGHT_BLUE],
                true,
            ),
            (
                "Double MA",
                vec!["SMA(14)", "SMA(21)"],
                vec![orange, blue],
                false,
            ),
            (
                "Triple MA",
                vec!["SMA(14)", "SMA(21)", "SMA(35)"],
                vec![orange, blue, cyan],
                false,
            ),
            (
                "Multi MA",
                vec![
                    "SMA(14)", "SMA(21)", "SMA(35)", "SMA(50)", "SMA(100)", "SMA(200)",
                ],
                vec![
                    Color32::from_rgb(0x9C, 0x27, 0xB0),
                    orange,
                    green,
                    cyan,
                    Color32::from_rgb(0xF5, 0x00, 0x57),
                    blue,
                ],
                false,
            ),
            (
                "MA Ribbon",
                vec!["SMA(20)", "SMA(50)", "SMA(100)", "SMA(200)"],
                vec![
                    Color32::from_rgb(246, 195, 9),
                    Color32::from_rgb(251, 152, 0),
                    Color32::from_rgb(251, 101, 0),
                    Color32::from_rgb(246, 12, 12),
                ],
                false,
            ),
        ] {
            let crossed = matches!(name, "MA Cross" | "EMA Cross" | "SMA/EMA Cross");
            let averages = names.len() - usize::from(crossed);
            let has_marks = |study: &dyn Indicator| {
                if crossed {
                    (0..study.values().len()).any(|i| study.values().value(2, i).is_some())
                } else {
                    !study.markers().is_empty()
                }
            };
            let mut study = IndicatorFactory::new().create(name).unwrap();
            assert_eq!(study.name(), name);
            assert_eq!(study.line_names(), names, "{name}");
            assert_eq!(study.colors(), colors, "{name}");
            assert!((0..averages).all(|line| study.plot_tagged(line)), "{name}");
            let inputs = study.inputs();
            if matches!(name, "Multi MA" | "MA Ribbon") {
                let count = inputs
                    .iter()
                    .find(|input| input.id == "average_count")
                    .unwrap();
                assert_eq!(
                    (&count.value, &count.default),
                    (&InputValue::Length(averages), &InputValue::Length(averages))
                );
                assert!(
                    !count.is_shown(&inputs),
                    "the saved count stays out of the editor"
                );
            }
            for id in ["cross_first", "cross_second"] {
                let input = inputs.iter().find(|input| input.id == id).unwrap();
                let InputKind::Choice(picks) = &input.kind else {
                    panic!("{name} {id}: {:?}", input.kind)
                };
                assert_eq!(
                    (picks.len(), picks[0].as_str()),
                    (averages + 1, "None"),
                    "{name}"
                );
            }
            study.calculate(&bars);
            assert_eq!(has_marks(study.as_ref()), marked, "{name} by default");
            if name == "MA Ribbon" {
                study.set_input("period_0", InputValue::Length(1)).unwrap();
                study.set_input("period_1", InputValue::Length(2)).unwrap();
            }
            study.set_input("cross_first", Choice(1)).unwrap();
            study.set_input("cross_second", Choice(2)).unwrap();
            study.calculate(&bars);
            assert!(has_marks(study.as_ref()), "{name} with its first two");
            study.set_input("cross_first", Choice(0)).unwrap();
            study.calculate(&bars);
            assert!(!has_marks(study.as_ref()), "{name} with None");
            assert!(
                study
                    .set_input("cross_first", Choice(averages + 1))
                    .is_err(),
                "{name} past its averages"
            );
            study.set_input("period_0", InputValue::Length(99)).unwrap();
            for input in study.inputs() {
                study.set_input(&input.id, input.default).unwrap();
            }
            study.calculate(&bars);
            assert_eq!(study.line_names(), names, "{name} reset");
            assert_eq!(has_marks(study.as_ref()), marked, "{name} reset");
            let mut configured = ConfiguredStudy::new(study);
            let mut edited = colors;
            *edited.last_mut().unwrap() = Color32::from_rgb(1, 2, 3);
            configured.set_colors(edited.clone());
            let restored = StudyTemplate::from_study(&configured).create().unwrap();
            assert_eq!(restored.name(), name);
            assert_eq!(restored.line_names(), names, "{name} saved");
            assert_eq!(restored.colors(), edited, "{name} saved");
            assert_eq!(restored.settings(), configured.settings(), "{name} saved");
        }
    }

    /// Each average draws from its own warm-up and crossings wait until both exist. On closes
    /// 0 to 59 then 60 to 1, SMA(9) starts at 4 on bar 8 and SMA(21) at 10 on bar 20. Their
    /// crossing is down on bar 70 at 54. SMA(10) and EMA(10) both seed at 4.5 on bar 9; they
    /// stay equal on the rise, then the exponential mean stays below, so neither crosses.
    #[test]
    fn crossing_presets_draw_each_average_from_its_own_warm_up() {
        use super::AverageType::{self, Exponential, Simple};
        let bars: Vec<Bar> = (0..60)
            .chain((1..=60).rev())
            .map(|close| make_bar(f64::from(close)))
            .collect();
        type Row<'a> = (
            &'a str,
            &'a [(AverageType, usize)],
            &'a [(usize, usize, Option<f64>)],
            &'a [(usize, f64)],
        );
        let rows: &[Row<'_>] = &[
            (
                "MA Cross",
                &[(Simple, 9), (Simple, 21)],
                &[
                    (0, 7, None),
                    (0, 8, Some(4.0)),
                    (0, 19, Some(15.0)),
                    (1, 19, None),
                    (1, 20, Some(10.0)),
                ],
                &[(70, 54.0)],
            ),
            (
                "SMA/EMA Cross",
                &[(Simple, 10), (Exponential, 10)],
                &[
                    (0, 8, None),
                    (0, 9, Some(4.5)),
                    (1, 8, None),
                    (1, 9, Some(4.5)),
                ],
                &[],
            ),
        ];
        for &(name, lines, probes, crossings) in rows {
            let mut study = IndicatorFactory::new().create(name).unwrap();
            let inputs = study.inputs();
            for (line, &(kind, period)) in lines.iter().enumerate() {
                for (id, expected) in [
                    (format!("period_{line}"), InputValue::Length(period)),
                    (
                        format!("kind_{line}"),
                        InputValue::Choice(usize::from(kind == Exponential)),
                    ),
                ] {
                    let input = inputs.iter().find(|input| input.id == id).unwrap();
                    assert_eq!(
                        (&input.value, &input.default),
                        (&expected, &expected),
                        "{name} {id}"
                    );
                }
            }
            study.calculate(&bars);
            for &(line, bar, expected) in probes {
                assert_eq!(
                    study.values().value(line, bar),
                    expected,
                    "{name} line {line} bar {bar}"
                );
            }
            for (line, &(kind, period)) in lines.iter().enumerate() {
                let mut average = kind.build(period);
                average.calculate(&bars);
                for bar in 0..bars.len() {
                    assert_eq!(
                        study.values().value(line, bar),
                        average.values().value(0, bar),
                        "{name} line {line} bar {bar}"
                    );
                }
            }
            let actual: Vec<_> = study
                .values()
                .line(2)
                .iter()
                .enumerate()
                .filter(|(_, v)| v.is_finite())
                .map(|(bar, value)| (bar, *value))
                .collect();
            assert_eq!(actual, crossings, "{name}");
        }
    }

    /// Each EMA starts at its simple seed; no crossing is marked before both exist.
    /// EMA(3) seeds at 24/3 on bar 2 and EMA(7) at 56/7 on bar 6. The fast line stays below
    /// the slow one until bar 8, where 339/32 exceeds 149/16.
    #[test]
    fn ema_cross_starts_each_average_from_its_simple_seed() {
        use crate::studies::{EMACross, Indicator};
        let bars: Vec<_> = [7., 5., 12., 10., 4., 13., 5., 7., 14.]
            .into_iter()
            .map(make_bar)
            .collect();
        let mut study = EMACross::new(3, 7);
        study.calculate(&bars);
        for (line, expected) in [
            [
                None,
                None,
                Some(8.),
                Some(9.),
                Some(13. / 2.),
                Some(39. / 4.),
                Some(59. / 8.),
                Some(115. / 16.),
                Some(339. / 32.),
            ],
            [
                None,
                None,
                None,
                None,
                None,
                None,
                Some(8.),
                Some(31. / 4.),
                Some(149. / 16.),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            for (bar, expected) in expected.into_iter().enumerate() {
                assert_eq!(
                    study.values().value(line, bar),
                    expected,
                    "line {line}, bar {bar}"
                );
            }
        }
        assert_eq!(study.values().value(2, 8), Some(339. / 32.));
        assert!(study.markers().is_empty());
    }
    /// A touch marks both its entry and exit; a return to the same side is not a strict cross;
    /// equality where both averages start is no touch.
    #[test]
    fn cross_presets_mark_touches_and_draw_their_own_crosses() {
        use crate::studies::{ConfiguredStudy, Indicator, PlotType, StudyTemplate};
        use InputValue::{Length, Toggle};
        type Row<'a> = (&'a str, &'a [f64], &'a [(usize, f64)], &'a [(usize, f64)]);
        let rows: &[Row<'_>] = &[
            (
                "EMA Cross",
                &[1., 2., 3., 4., 3.5, 2.],
                &[(5, 2.)],
                &[(4, 3.5), (5, 2.)],
            ),
            (
                "MA Cross",
                &[1., 2., 3., 4., 4., 2.],
                &[(5, 2.)],
                &[(4, 4.), (5, 2.)],
            ),
            (
                "MA Cross",
                &[1., 2., 3., 4., 4., 5.],
                &[],
                &[(4, 4.), (5, 5.)],
            ),
            ("EMA Cross", &[1., 2., 3., 4., f64::NAN, 2.], &[], &[]),
            (
                "SMA/EMA Cross",
                &[1., 2., 3., 4., 3.5, 2.],
                &[(5, 2.)],
                &[(4, 3.5), (5, 2.)],
            ),
            ("SMA/EMA Cross", &[3., 3., 4., 5., 6.], &[], &[]),
        ];
        for &(name, closes, strict, touches) in rows {
            let bars: Vec<_> = closes.iter().copied().map(make_bar).collect();
            for (touch, expected) in [(false, strict), (true, touches)] {
                let mut study = IndicatorFactory::new().create(name).unwrap();
                for (id, value) in [
                    ("period_0", Length(1)),
                    ("period_1", Length(2)),
                    ("touch_crosses", Toggle(touch)),
                ] {
                    study.set_input(id, value).unwrap();
                }
                study.calculate(&bars);
                for bar in 0..bars.len() {
                    assert_eq!(
                        study.values().value(2, bar),
                        expected.iter().find(|(i, _)| *i == bar).map(|(_, v)| *v),
                        "{name} {touch} bar {bar}"
                    );
                }
                assert!(study.markers().is_empty());
                assert_eq!(study.line_names()[2], "Crosses");
                assert_eq!(study.plot_style(2).plot_type, PlotType::Crosses);
                assert_eq!(study.plot_style(2).width, 4.);
                assert!(!study.plot_tagged(2));
                let mut resumed = study.clone_box();
                resumed.calculate(&bars[..5]);
                resumed.update(&bars, 4);
                assert_eq!(
                    format!("{:?}", resumed.values()),
                    format!("{:?}", study.values())
                );
            }
            let mut study = ConfiguredStudy::new(IndicatorFactory::new().create(name).unwrap());
            for length in [1, 2000] {
                study.set_input("period_0", Length(length)).unwrap();
            }
            for length in [0, 2001] {
                assert!(study.set_input("period_0", Length(length)).is_err());
            }
            study.set_input("touch_crosses", Toggle(true)).unwrap();
            let mut settings = study.settings();
            settings.plots[0].visible = false;
            settings.plots[1].visible = false;
            settings.plots[2].color = egui::Color32::from_rgb(1, 2, 3);
            settings.plots[2].width = 2.;
            settings.plots[2].plot_type = PlotType::Circles;
            study.apply_settings(&[], settings).unwrap();
            let saved = StudyTemplate::from_study(&study);
            let restored = saved.create().unwrap();
            assert_eq!(
                format!("{:?}", restored.inputs()),
                format!("{:?}", study.inputs())
            );
            assert_eq!(restored.settings(), study.settings());
        }
        for (last, direction) in [
            (2., crate::studies::CrossDirection::Down),
            (5., crate::studies::CrossDirection::Up),
        ] {
            let mut study = IndicatorFactory::new().create("Double MA").unwrap();
            for (id, value) in [
                ("period_0", Length(1)),
                ("period_1", Length(2)),
                ("cross_first", InputValue::Choice(1)),
                ("cross_second", InputValue::Choice(2)),
                ("touch_crosses", Toggle(true)),
            ] {
                study.set_input(id, value).unwrap();
            }
            study.calculate(&[1., 2., 3., 4., 4., last].map(make_bar));
            let actual: Vec<_> = study
                .markers()
                .iter()
                .map(|m| (m.bar, m.direction))
                .collect();
            assert_eq!(
                actual,
                [(4, crate::studies::CrossDirection::Down), (5, direction)]
            );
        }
    }
    /// The shared method applies after hidden per-line settings, including a dialog snapshot.
    #[test]
    fn multi_average_presets_share_one_method() {
        use crate::studies::{ConfiguredStudy, Indicator, StudyTemplate, WMA};
        use InputValue::{Choice, Length, Toggle};
        let bars: Vec<_> = (0..=210).map(|v| make_bar(f64::from(v))).collect();
        for name in ["Double MA", "Triple MA", "Multi MA"] {
            let mut study = ConfiguredStudy::new(IndicatorFactory::new().create(name).unwrap());
            if name == "Double MA" {
                study.set_input("period_0", Length(1)).unwrap();
                study.set_input("period_1", Length(14)).unwrap();
            }
            let mut snapshot: Vec<_> = study
                .inputs()
                .into_iter()
                .map(|i| (i.id, i.value))
                .collect();
            snapshot
                .iter_mut()
                .find(|(id, _)| id == "method")
                .unwrap()
                .1 = Choice(1);
            study.apply_settings(&snapshot, study.settings()).unwrap();
            assert!(study.line_names().iter().all(|n| n.starts_with("EMA(")));
            study.set_input("method", Choice(2)).unwrap();
            let inputs = study.inputs();
            for input in &inputs {
                if input.id.starts_with("kind_") {
                    assert!(!input.is_shown(&inputs));
                    assert_eq!(input.value, Choice(2));
                }
            }
            assert!(
                inputs
                    .iter()
                    .find(|i| i.id == "method")
                    .unwrap()
                    .is_shown(&inputs)
            );
            assert!(
                inputs
                    .iter()
                    .find(|i| i.id == "weighted_delay")
                    .unwrap()
                    .is_shown(&inputs)
            );
            study.calculate(&bars);
            let periods: Vec<_> = inputs
                .iter()
                .filter_map(|i| match i.value {
                    Length(n) if i.id.starts_with("period_") => Some(n),
                    _ => None,
                })
                .collect();
            for (line, &period) in periods.iter().enumerate() {
                let mut wma = WMA::new(period);
                wma.calculate(&bars);
                assert_eq!(study.values().value(line, period - 1), None);
                assert_eq!(
                    study.values().value(line, period),
                    wma.values().value(0, period)
                );
                assert_eq!(study.line_names()[line], format!("WMA({period})"));
            }
            if name == "Double MA" {
                assert_eq!(study.values().value(0, 1), Some(1.));
                assert_eq!(study.values().value(1, 14), Some(1015. / 105.));
            }
            study.set_input("weighted_delay", Toggle(false)).unwrap();
            study.calculate(&bars);
            for (line, &period) in periods.iter().enumerate() {
                assert!(study.values().value(line, period - 1).is_some());
            }
            if name == "Double MA" {
                assert_eq!(study.values().value(0, 0), Some(0.));
                assert_eq!(study.values().value(1, 13), Some(910. / 105.));
            }
            study
                .set_input("calculation_symbol", InputValue::Symbol("EXAMPLE".into()))
                .unwrap();
            study.set_input("source_0", Choice(0)).unwrap();
            study.set_input("method", Choice(1)).unwrap();
            study.set_input("method", Choice(2)).unwrap();
            let inputs = study.inputs();
            assert_eq!(
                inputs
                    .iter()
                    .find(|i| i.id == "calculation_symbol")
                    .unwrap()
                    .value,
                InputValue::Symbol("EXAMPLE".into())
            );
            assert_eq!(
                inputs.iter().find(|i| i.id == "source_0").unwrap().value,
                Choice(0)
            );
            let restored = StudyTemplate::from_study(&study).create().unwrap();
            assert_eq!(
                format!("{:?}", restored.inputs()),
                format!("{:?}", study.inputs())
            );
            for line in 0..periods.len() {
                let id = format!("period_{line}");
                study.set_input(&id, Length(10000)).unwrap();
                for n in [0, 10001] {
                    assert!(study.set_input(&id, Length(n)).is_err());
                }
            }
        }
        let mut mixed = IndicatorFactory::new().create("Double MA").unwrap();
        mixed.set_input("kind_1", Choice(5)).unwrap();
        assert_eq!(
            mixed
                .inputs()
                .iter()
                .find(|i| i.id == "method")
                .unwrap()
                .value,
            Choice(0)
        );
        assert_eq!(
            StudyTemplate::from_study(mixed.as_ref())
                .create()
                .unwrap()
                .line_names(),
            mixed.line_names()
        );
    }
}
