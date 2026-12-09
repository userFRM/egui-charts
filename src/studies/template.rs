//! Serializable inputs and presentation of studies, alone or as a chart's set.

use crate::model::Timeframe;
use crate::studies::{
    BollingerBands, CCI, ConfiguredStudy, EMA, Indicator, IndicatorFactory, InputValue, MACD,
    MARibbon, MoneyFlowIndex, OnBalanceVolume, RSI, Stochastic, StochasticRSI, StudyInput,
    StudyScale, StudySettings, TechnicalRatings, Volume, WilliamsAlligator,
};

/// Serializable inputs and presentation of one study. Hosts may resolve `name` through their
/// own study factory when they supply custom studies.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct StudyTemplate {
    /// Study factory name.
    pub name: String,
    /// Typed inputs keyed by their stable study-local identifiers.
    pub inputs: Vec<(String, InputValue)>,
    /// Plot styles, precision and interval visibility.
    pub settings: StudySettings,
    /// Whether the user has the study shown. Its interval visibility in
    /// [`settings`](Self::settings) still hides it on the intervals it leaves out.
    pub visible: bool,
    /// The value scale, or `None` to keep the study's own, as templates saved before the scale
    /// was kept do.
    #[serde(default)]
    pub scale: Option<StudyScale>,
    /// A metric's host key, display name, unit, format and declared plot and colours. Restored without requiring a
    /// catalogue entry; its history is requested again from the host. Absent in older saves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<crate::data::MetricSeries>,
}

/// The studies of a chart, with the links between them and the panes they share, as
/// `Chart::study_template_set` saves them and `Chart::apply_study_template_set` applies them.
///
/// An input that reads another study's plot (`StudySource::Study`) names that study by its
/// position in [`studies`](Self::studies), and a position past the end names no study. A
/// position appears at most once in [`price_pane`](Self::price_pane) and
/// [`panes`](Self::panes) together; a study listed in neither is placed where
/// `Chart::add_indicator` places a new study. Legend captions, the price auto-scale choice,
/// pane heights and the place of the price pane among the panes are not kept.
///
/// A list of study templates also reads as a set: its sources name positions in the list and
/// every study takes its default place. Sets saved without a [`symbol`](Self::symbol) or an
/// [`interval`](Self::interval) keep the chart's when applied.
#[derive(Clone, Debug, Default, serde::Serialize)]
#[non_exhaustive]
pub struct StudyTemplateSet {
    /// The studies, in the order they were added to the chart.
    pub studies: Vec<StudyTemplate>,
    /// Positions in `studies` of the studies drawn on the price pane.
    pub price_pane: Vec<usize>,
    /// The other panes that hold studies of the set, from top to bottom, each with the
    /// positions in `studies` of its studies in legend order.
    pub panes: Vec<Vec<usize>>,
    /// The symbol the chart shows when the set is applied, or `None` to keep the chart's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// The interval the chart shows when the set is applied, or `None` to keep the chart's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<Timeframe>,
}

impl<'de> serde::Deserialize<'de> for StudyTemplateSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Fields {
            studies: Vec<StudyTemplate>,
            #[serde(default)]
            price_pane: Vec<usize>,
            #[serde(default)]
            panes: Vec<Vec<usize>>,
            #[serde(default)]
            symbol: Option<String>,
            #[serde(default)]
            interval: Option<Timeframe>,
        }
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = StudyTemplateSet;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a study template set or a list of study templates")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                seq: A,
            ) -> Result<Self::Value, A::Error> {
                let studies = serde::Deserialize::deserialize(
                    serde::de::value::SeqAccessDeserializer::new(seq),
                )?;
                Ok(StudyTemplateSet {
                    studies,
                    ..StudyTemplateSet::default()
                })
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let Fields {
                    studies,
                    price_pane,
                    panes,
                    symbol,
                    interval,
                } = serde::Deserialize::deserialize(serde::de::value::MapAccessDeserializer::new(
                    map,
                ))?;
                Ok(StudyTemplateSet {
                    studies,
                    price_pane,
                    panes,
                    symbol,
                    interval,
                })
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl StudyTemplateSet {
    /// Find a built-in set by its menu name or an earlier name kept by a host.
    pub fn builtin_named(name: &str) -> Option<Self> {
        let name = match name {
            "Williams Alligator" => "Bill Williams' 3 Lines",
            "Moving average ribbon" => "MA Exp Ribbon",
            "Swing trading" => "Swing Trading",
            "Volume analysis" => "Volume Based",
            name => name,
        };
        Self::builtin()
            .into_iter()
            .find_map(|(label, set)| (label == name).then_some(set))
    }

    /// The built-in sets with their names, in the order a menu lists them, for a host to offer
    /// beside the user's own sets and apply as it applies those, for example with
    /// `Chart::apply_chosen_study_template_set`:
    ///
    /// - "Bill Williams' 3 Lines": [`WilliamsAlligator`].
    /// - "Displaced EMA": an [`EMA`] drawn 5 bars ahead.
    /// - "MA Exp Ribbon": [`MARibbon::exponential`].
    /// - "Oscillators": [`RSI`], [`StochasticRSI`] and [`CCI`].
    /// - "Swing Trading": [`BollingerBands`], [`MACD`] and [`Stochastic`].
    /// - "Volume Based": [`OnBalanceVolume`] and [`MoneyFlowIndex`].
    ///
    /// Each set starts with a [`Volume`] study, so that applying it keeps the chart's volume,
    /// and its studies take their default inputs, apart from the displaced EMA's offset. The
    /// overlays are drawn on the price pane and every other study has a pane of its own. No set
    /// keeps a symbol or an interval.
    pub fn builtin() -> Vec<(&'static str, Self)> {
        let mut displaced = ConfiguredStudy::new(Box::new(EMA::default()));
        displaced
            .set_input("plot_offset", InputValue::Integer(5))
            .expect("an EMA reads a price, so it takes an offset");
        let sets: [(&'static str, Vec<Box<dyn Indicator>>); 6] = [
            (
                "Bill Williams' 3 Lines",
                vec![Box::new(WilliamsAlligator::default())],
            ),
            ("Displaced EMA", vec![Box::new(displaced)]),
            ("MA Exp Ribbon", vec![Box::new(MARibbon::exponential())]),
            (
                "Oscillators",
                vec![
                    Box::new(RSI::default()),
                    Box::new(StochasticRSI::default()),
                    Box::new(CCI::default()),
                ],
            ),
            (
                "Swing Trading",
                vec![
                    Box::new(BollingerBands::default()),
                    Box::new(MACD::default()),
                    Box::new(Stochastic::default()),
                ],
            ),
            (
                "Volume Based",
                vec![
                    Box::new(OnBalanceVolume::default()),
                    Box::new(MoneyFlowIndex::default()),
                ],
            ),
        ];
        sets.into_iter()
            .map(|(name, studies)| {
                // Configured as a chart configures a study it adds, so that the set applies as one
                // saved from a chart: a bare volume study would keep its average plot hidden.
                let studies: Vec<Box<dyn Indicator>> =
                    std::iter::once(Box::new(Volume::default()) as Box<dyn Indicator>)
                        .chain(studies)
                        .map(|study| {
                            if study.has_settings() {
                                study
                            } else {
                                Box::new(ConfiguredStudy::new(study))
                            }
                        })
                        .collect();
                let (price_pane, own): (Vec<_>, Vec<_>) =
                    (0..studies.len()).partition(|&at| studies[at].is_overlay());
                let set = Self {
                    studies: studies
                        .iter()
                        .map(|study| StudyTemplate::from_study(study.as_ref()))
                        .collect(),
                    price_pane,
                    panes: own.into_iter().map(|at| vec![at]).collect(),
                    ..Self::default()
                };
                (name, set)
            })
            .collect()
    }
}

impl StudyTemplate {
    /// Capture the factory key, [`Indicator::registered_name`], calculation inputs, presentation
    /// and value scale, without computed values. A raw study also keeps its declared source.
    /// A host metric keeps its descriptor too.
    /// An input that reads another study's plot keeps that study's chart id;
    /// `Chart::study_template_set` saves a chart's studies with the links between them.
    pub fn from_study(study: &dyn Indicator) -> Self {
        let mut inputs: Vec<_> = study
            .inputs()
            .into_iter()
            .map(|input| (input.id, input.value))
            .collect();
        // Raw studies declare their source without listing its configured input.
        if let Some(source) = study.source()
            && !inputs.iter().any(|(id, _)| id == "source")
        {
            inputs.push(("source".to_owned(), InputValue::Source(source)));
        }
        // Raw studies do not list the wrapper's hidden close-only switch.
        if !study.has_settings()
            && super::settings::offers_closes_only_raw(study)
            && !inputs.iter().any(|(id, _)| id == "closes_only")
        {
            inputs.push(("closes_only".to_owned(), InputValue::Toggle(true)));
        }
        Self {
            name: study.registered_name().into(),
            inputs,
            settings: study.settings(),
            visible: study.user_visible(),
            scale: Some(study.scale()),
            metric: study.metric().cloned(),
        }
    }

    /// Reconstruct a built-in study or a saved host metric. Unknown names or invalid inputs
    /// leave the host chart intact.
    /// Hosts reconstruct the entire set successfully before replacing their current studies.
    pub fn create(&self) -> Result<Box<dyn Indicator>, crate::studies::StudyError> {
        self.create_with(&IndicatorFactory::new())
    }

    /// Reconstruct a study through `factory`, which resolves [`name`](Self::name) to a built-in
    /// or host-registered study. Uses the saved settings rather than the factory's host defaults,
    /// which each input the template names reports as its default instead.
    /// Fails like [`create`](Self::create).
    /// A saved metric is reconstructed from its descriptor, even without a catalogue entry.
    /// The study retains the factory key it was restored under, including a built-in's new key
    /// when an upgrade replaces an older study.
    pub fn create_with(
        &self,
        factory: &IndicatorFactory,
    ) -> Result<Box<dyn Indicator>, crate::studies::StudyError> {
        self.build(factory, true)
    }

    /// [`create_with`](Self::create_with), with the inputs reporting the factory's host defaults
    /// as their defaults only when `host_defaults` is set.
    pub(crate) fn build(
        &self,
        factory: &IndicatorFactory,
        host_defaults: bool,
    ) -> Result<Box<dyn Indicator>, crate::studies::StudyError> {
        // A host study registered under a built-in's name takes its own template as saved,
        // where an upgrade for that built-in would rename or convert its inputs.
        let mut own = self
            .metric
            .as_ref()
            .map(|metric| Box::new(super::MetricStudy::new(metric.clone())) as Box<dyn Indicator>)
            .or_else(|| factory.create_registered(&self.name));
        // Omitted inputs in a twelve-plot ribbon predate the four-average defaults.
        if self.metric.is_none()
            && !factory.is_host(&self.name)
            && self.name == "MA Ribbon"
            && own.is_some()
            && self.settings.plots.len() == 12
            && !self.inputs.iter().any(|(id, _)| id == "average_count")
        {
            own = Some(Box::new(MARibbon::exponential()));
        }
        #[cfg(feature = "drawings")]
        if self.metric.is_none()
            && !factory.is_host(&self.name)
            && let Some(study) = own.as_mut()
            && let Some(automatic) = study.concrete_mut::<crate::studies::AutoDrawing>()
        {
            automatic.restore_fibonacci_defaults();
        }
        let own_inputs = own.as_ref().map_or_else(Vec::new, |study| study.inputs());
        let study_name = own
            .as_ref()
            .map_or(self.name.as_str(), |study| study.name());
        if study_name == "Relative Volume at Time"
            && own_inputs.iter().any(|input| {
                input.id == "anchor" && matches!(input.kind, crate::studies::InputKind::Timeframe)
            })
            && self
                .inputs
                .iter()
                .filter(|(id, _)| id == "anchor")
                .nth(1)
                .is_some()
        {
            return Err(crate::studies::StudyError::InvalidInput {
                id: "anchor".to_owned(),
                reason: "is saved more than once".to_owned(),
            });
        }
        let builtin_source = self.metric.is_none() && !factory.is_host(&self.name);
        // BandWidth's deviation was already decimal before its edit range narrowed.
        if builtin_source
            && study_name == "BBW"
            && self.inputs.iter().any(|(id, value)| {
                id == "std_dev"
                    && !matches!(value, InputValue::Number(v) if v.is_finite() && *v >= 0.0)
            })
        {
            return Err(crate::studies::StudyError::invalid_input("std_dev"));
        }
        let upgraded = if self.metric.is_none() {
            self.upgraded(study_name, &own_inputs, builtin_source)
        } else {
            None
        };
        let template = upgraded.as_ref().unwrap_or(self);
        let registered = template.name.as_str();
        let (mut study, declared) = match own {
            Some(study) if template.name == self.name => (study, own_inputs),
            _ => {
                let study = factory.create_registered(&template.name).ok_or_else(|| {
                    crate::studies::StudyError::UnknownStudy(template.name.clone())
                })?;
                let declared = study.inputs();
                (study, declared)
            }
        };
        // A host study registered under a built-in's name never had the inputs an upgrade adds
        // for that built-in.
        let template = if template.inputs.iter().all(|(id, _)| {
            self.inputs.iter().any(|(saved, _)| saved == id)
                || if id == "source" {
                    // Built-in sources are supplied by the configuration wrapper, while a
                    // host study keeps its own source when the save leaves it out.
                    !factory.is_host(&self.name)
                        && (study.source().is_some()
                            || declared.iter().any(|input| input.id == *id))
                } else if id == "closes_only" {
                    // Built-in close-only mode is supplied by the configuration wrapper.
                    !factory.is_host(&self.name)
                        && super::settings::offers_closes_only_raw(study.as_ref())
                } else {
                    declared.iter().any(|input| input.id == *id)
                }
        }) {
            template
        } else {
            self
        };
        // Automatic drawings saved before their swings could follow volatility used the fixed
        // percentage they were saved with.
        let saved = |id| template.inputs.iter().any(|(saved, _)| saved == id);
        let percent_swings = (declared.iter().any(|input| input.id == "swing_size")
            && !saved("swing_size")
            && saved("deviation_percent"))
        .then(|| ("swing_size".to_owned(), InputValue::Choice(1)));
        let mut inputs: Vec<_> = percent_swings
            .into_iter()
            .chain(template.inputs.iter().cloned())
            .collect();
        // Templates carry saved plot styles, even when a host supplies only some inputs.
        // Pane identities have no saved styles and infer the count from their complete inputs.
        if matches!(study.name(), "Multi MA" | "MA Ribbon")
            && !self.inputs.iter().any(|(id, _)| id == "average_count")
            && let Some((_, count)) = inputs.iter_mut().find(|(id, _)| id == "average_count")
        {
            *count = InputValue::Length(self.settings.plots.len());
        }
        // Resetting the inputs restores what a study created under the host's defaults starts
        // with. An input the template leaves out, such as one added after it was saved, keeps its
        // constructor's value and declared default, which a drawing stored with the study matches
        // to find its pane.
        let mut defaults = host_defaults
            .then(|| factory.input_defaults(registered))
            .flatten()
            .unwrap_or_default();
        defaults.retain(|(id, _)| inputs.iter().any(|(named, _)| named == id));
        // Keep a host's presentation wrapper when it can retain the factory key too.
        let mut study = if study.has_settings()
            && (study.registered_name() == registered || study.set_registered_name(registered))
        {
            study
        } else {
            Box::new(ConfiguredStudy::new(study))
        };
        study.set_registered_name(registered);
        #[cfg(feature = "widget")]
        if let Some(configured) = study.concrete_mut::<ConfiguredStudy>() {
            configured.builtin_source = Some(builtin_source);
        }
        if !defaults.is_empty() {
            study.set_input_defaults(&defaults);
        }
        // A study's own Source input once kept another study's output that never reached its
        // calculation, which read the input's default instead. An output the study now refuses
        // there, or in `source` while it runs on other bars, keeps that default.
        let output = |value: &InputValue| {
            matches!(
                value,
                InputValue::Source(crate::studies::StudySource::Study { .. })
            )
        };
        if inputs.iter().any(|(_, value)| output(value)) {
            let mut probe = study.clone_box();
            for (id, value) in &inputs {
                if matches!(id.as_str(), "calculation_symbol" | "calculation_timeframe") {
                    let _ = probe.set_input(id, value.clone());
                }
            }
            for (id, value) in &mut inputs {
                let declared = declared.iter().find(|input| {
                    input.id == *id && matches!(input.kind, crate::studies::InputKind::Source)
                });
                if let Some(input) = declared
                    && output(value)
                    && probe.set_input(id, value.clone()).is_err()
                {
                    *value = input.default.clone();
                }
            }
        }
        // A host study registered under a built-in's name never had the presentation an upgrade
        // gives that built-in's older templates either. The options profile reads the host's
        // option chain, so only a host registers it, and its own older templates are upgraded,
        // as are those of the chart pattern detector under any name.
        let settings = if factory.is_host(&self.name)
            && self.name != "Options Volume Profile"
            && !detects_chart_patterns(&declared)
        {
            &self.settings
        } else {
            &template.settings
        };
        // A study whose outputs cannot follow another symbol or interval restores on the chart's
        // bars, without the inputs it saved for them.
        if !study.draws_on_other_bars() {
            inputs.retain(|(id, _)| !super::settings::CHART_INPUT_IDS[1..].contains(&id.as_str()));
        }
        // Studies saved before an input's range narrowed restore with the value they were saved
        // with, from the bottom of the range the input took then; only edits are bounded.
        // The former input kind and finite-number contract still apply to those saved values.
        use InputValue::{Integer, Length, Number};
        const NARROWED: [(&str, &str, InputValue); 33] = [
            ("BB", "std_dev", Number(0.0)),
            ("BBW", "std_dev", Number(0.0)),
            ("BBTrend", "multiplier", Number(0.0)),
            ("LinReg Slope", "period", Length(1)),
            ("MFI", "period", Length(1)),
            ("Mass Index", "sum_period", Length(1)),
            ("RCI", "smoothing_deviation", Number(0.0)),
            ("SuperTrend", "multiplier", Number(0.0)),
            ("Woodies CCI", "turbo_length", Length(1)),
            ("Woodies CCI", "cci_length", Length(1)),
            ("Vortex", "period", Length(1)),
            ("C2C Vol", "period", Length(1)),
            ("C2C Vol", "trading_days", Number(0.0)),
            ("Volatility Stop", "length", Length(1)),
            ("Volatility Stop", "multiplier", Number(0.0)),
            ("ASI", "limit_move", Number(f64::EPSILON)),
            ("Advance/Decline", "period", Length(1)),
            ("VWAP", "plot_offset", Integer(i32::MIN)),
            ("VWMA", "plot_offset", Integer(i32::MIN)),
            ("CHOP", "offset", Integer(i32::MIN)),
            ("Volume", "period", Length(1)),
            ("ZigZag", "depth", Length(1)),
            ("SMI", "period", Length(1)),
            ("SMI", "smoothing", Length(1)),
            ("SMI", "smooth1", Length(1)),
            ("SMI", "smooth2", Length(1)),
            ("SMI", "signal_period", Length(1)),
            ("SMA", "smoothing_deviation", Number(0.0)),
            ("SMA", "plot_offset", Integer(i32::MIN)),
            ("EMA", "smoothing_deviation", Number(0.0)),
            ("EMA", "plot_offset", Integer(i32::MIN)),
            ("RSI", "smoothing_deviation", Number(0.0)),
            ("Williams %R", "smoothing_deviation", Number(0.0)),
        ];
        let saved = inputs
            .iter()
            .filter(|(id, value)| {
                // These presets bounded lengths after older studies were saved.
                (matches!(
                    study.name(),
                    "MA Cross"
                        | "EMA Cross"
                        | "SMA/EMA Cross"
                        | "Double MA"
                        | "Triple MA"
                        | "Multi MA"
                ) && id
                    .strip_prefix("period_")
                    .is_some_and(|index| index.parse::<usize>().is_ok())
                    && matches!(value, Length(v) if *v >= 1))
                    || NARROWED.iter().any(|(name, input, bottom)| {
                        *name == study.name()
                            && (*name != "BBW" || builtin_source)
                            && *input == id
                            && match (value, bottom) {
                                (Length(value), Length(bottom)) => value >= bottom,
                                (Number(value), Number(bottom)) => {
                                    value.is_finite() && value >= bottom
                                }
                                (Integer(value), Integer(bottom)) => value >= bottom,
                                _ => false,
                            }
                    })
            })
            .cloned()
            .collect();
        super::settings::as_saved(|| {
            crate::studies::inputs::restoring(saved, || {
                study.apply_settings(&inputs, settings.clone())
            })
        })?;
        // Technical Ratings shaded its columns in fixed colours before its rating colours did. A
        // study saved then keeps them where those colours differ. Its save lists its basis, or the
        // lengths it had before that, while a host's defaults for new studies may list the colours
        // alone.
        let listed = |id: &str| self.inputs.iter().any(|(saved, _)| saved == id);
        if study.name() == "Technical Ratings"
            && !listed("original_columns")
            && (listed("basis") || listed("fast"))
            && study.inputs().iter().any(|input| {
                TechnicalRatings::ORIGINAL_COLORS
                    .iter()
                    .any(|(id, color)| input.id == *id && input.value != InputValue::Color(*color))
            })
        {
            // A host study of that name may not take the input.
            let _ = study.set_input("original_columns", InputValue::Toggle(true));
        }
        study.set_visible(template.visible);
        if let Some(scale) = template.scale {
            study.set_scale(scale);
        }
        Ok(study)
    }

    /// This template under the current input ids of a built-in study whose inputs changed after
    /// it was saved, with inputs added since set to draw what it drew, or `None` when it needs no
    /// change. Hours saved as minute counts, zones saved as text and whole numbers are converted
    /// for the inputs `own` declares as a time of day, a time zone or a decimal. `study` names
    /// the study being restored, which a host may register under another name. `own` holds the
    /// inputs of the study registered under the saved name, or the chart's study a stored pane is
    /// matched against; a saved input that study takes as saved is neither renamed nor converted.
    /// `builtin_source` permits built-in upgrades without changing a host study of the same name.
    pub(crate) fn upgraded(
        &self,
        study: &str,
        own: &[StudyInput],
        builtin_source: bool,
    ) -> Option<Self> {
        let has = |id: &str| self.inputs.iter().any(|(input, _)| input == id);
        let declares = |id: &str| own.iter().any(|input| input.id == id);
        let out_of_range = |id: &str| {
            self.inputs.iter().any(|(saved, value)| {
                saved == id
                    && matches!(value, InputValue::Number(_))
                    && own
                        .iter()
                        .any(|input| input.id == id && !input.accepts(value))
            })
        };
        // Profile endpoints saved in Unix milliseconds that the study does not take as numbers.
        let millis = |id: &str, value: &InputValue| match (id, value) {
            ("start_time" | "end_time", InputValue::Number(ms))
                if !own
                    .iter()
                    .any(|input| input.id == id && input.accepts(value)) =>
            {
                Some(*ms)
            }
            _ => None,
        };
        let bands = self
            .inputs
            .iter()
            .find_map(|(id, value)| match (id.as_str(), value) {
                ("band_count", InputValue::Length(count)) => Some(*count),
                _ => None,
            })
            .unwrap_or(0);
        // Guides a study drew none of before it declared them stay hidden, and their band
        // unfilled; both keep the styles they take once shown.
        let hidden_levels = |settings: &mut StudySettings, declared: &dyn Indicator| {
            let (levels, _, color) = super::settings::declared_levels(declared);
            settings.levels = levels
                .into_iter()
                .map(|level| crate::studies::LevelStyle {
                    visible: false,
                    ..level
                })
                .collect();
            settings.fill_between_levels = false;
            settings.level_fill_color = color;
        };
        let hidden_fills = |declared: &dyn Indicator| {
            declared
                .fills()
                .iter()
                .map(|fill| crate::studies::FillStyle {
                    inverted_color: fill.inverted_color,
                    visible: false,
                    ..crate::studies::FillStyle::new(fill.color)
                })
                .collect()
        };
        let value = |id: &str| {
            self.inputs
                .iter()
                .find_map(|(input, value)| (input == id).then_some(value))
        };
        let shared_smoothing = declares("smoothing")
            && value("smooth1").is_some()
            && value("smooth1") == value("smooth2");
        // A saved Zig Zag deviation that the study declares but now refuses.
        let refused_deviation = value("deviation_percent").and_then(|saved| match saved {
            InputValue::Number(deviation)
                if own
                    .iter()
                    .any(|input| input.id == "deviation_percent" && !input.accepts(saved)) =>
            {
                Some(*deviation)
            }
            _ => None,
        });
        let mut template = self.clone();
        let mut changed = true;
        match study {
            // Older BandWidth saves retain their zero-basis values and percent readouts.
            "BBW" if builtin_source && declares("original_values") && !has("original_values") => {
                template
                    .inputs
                    .push(("original_values".to_owned(), InputValue::Toggle(true)));
            }
            // Gaps saved with a trail limit before the limit followed the usual rule keep their
            // zones.
            "Gaps"
                if builtin_source
                    && declares("original_calculation")
                    && !has("original_calculation")
                    && value("limit_trail") == Some(&InputValue::Toggle(true)) =>
            {
                template
                    .inputs
                    .push(("original_calculation".to_owned(), InputValue::Toggle(true)));
            }
            // Before the switch existed, a chosen lower interval was always in use, including
            // in the input identity a drawing saved for its study pane. Volume Delta and its
            // cumulative form read Auto before a new study held one minute.
            "Up/Down Volume" | "Volume Delta" | "Cumulative Volume Delta"
                if (declares("custom_interval") && !has("custom_interval"))
                    || (study != "Up/Down Volume"
                        && declares("lower_interval")
                        && !has("lower_interval")) =>
            {
                if study != "Up/Down Volume" && !has("lower_interval") {
                    template.inputs.insert(
                        0,
                        ("lower_interval".to_owned(), InputValue::Timeframe(None)),
                    );
                }
                if declares("custom_interval") && !has("custom_interval") {
                    let custom = matches!(
                        value("lower_interval"),
                        Some(InputValue::Timeframe(Some(_)))
                    );
                    template
                        .inputs
                        .push(("custom_interval".to_owned(), InputValue::Toggle(custom)));
                }
            }
            // Before the anchor took any interval it chose a day, a week or a month.
            "Relative Volume at Time"
                if own.iter().any(|input| {
                    input.id == "anchor"
                        && matches!(input.kind, crate::studies::InputKind::Timeframe)
                }) && matches!(value("anchor"), Some(InputValue::Choice(0..=2))) =>
            {
                for (id, value) in &mut template.inputs {
                    if let ("anchor", InputValue::Choice(choice @ 0..=2)) = (id.as_str(), &*value) {
                        let interval =
                            [Timeframe::Day1, Timeframe::Week1, Timeframe::Month1][*choice];
                        *value = InputValue::Timeframe(Some(interval));
                    }
                }
            }
            // Older Knoxville saves drew only momentum and its confirmation marks, and saves
            // from before the window rule took pivot sides and the momentum pane's own scale.
            "Knoxville Divergence"
                if (declares("price_lines") && !has("price_lines"))
                    || ((has("left") || has("right")) && !declares("left")) =>
            {
                if declares("price_lines") && !has("price_lines") {
                    template
                        .inputs
                        .push(("price_lines".to_owned(), InputValue::Toggle(false)));
                }
                if !declares("left") {
                    template
                        .inputs
                        .retain(|(id, _)| !matches!(id.as_str(), "left" | "right"));
                    // Marks at prices must share their pane's price scale.
                    if template.scale == Some(StudyScale::Independent) {
                        template.scale = None;
                    }
                }
            }
            // One multiplier set both bands before each had its own.
            "LinReg Channel" if has("multiplier") => {
                template.inputs = self
                    .inputs
                    .iter()
                    .flat_map(|(id, value)| match id.as_str() {
                        "multiplier" => vec![
                            ("upper_multiplier".to_owned(), value.clone()),
                            ("lower_multiplier".to_owned(), value.clone()),
                        ],
                        _ => vec![(id.clone(), value.clone())],
                    })
                    .collect();
            }
            // `period` also set the ADX smoothing before the smoothing had an input of its
            // own. The last `period` saved is the one the study applied.
            "ADX" | "DMI" if has("period") && !has("adx_smoothing") => {
                let period = self.inputs.iter().rev().find(|(id, _)| id == "period");
                template
                    .inputs
                    .extend(period.map(|(_, value)| ("adx_smoothing".to_owned(), value.clone())));
            }
            // `period` also set the ATR period before that had an input of its own.
            "Chandelier" if has("period") && !has("atr_period") => {
                let period = self.inputs.iter().rev().find(|(id, _)| id == "period");
                template
                    .inputs
                    .extend(period.map(|(_, value)| ("atr_period".to_owned(), value.clone())));
            }
            // Before it averaged highs and lows, MA Channel drew the close average with percentage
            // bands, which Envelopes draws with a simple average.
            "MA Channel" if has("offset_percent") && !declares("offset_percent") => {
                template.name = "Envelopes".to_owned();
                for (id, _) in &mut template.inputs {
                    if id == "offset_percent" {
                        *id = "percent".to_owned();
                    }
                }
            }
            // A Moving Average Channel saved before band styles were saved fills its band as it
            // opened then, fainter than it opens now.
            "MA Channel" if self.settings.fills.is_empty() => {
                template.settings.fills = vec![crate::studies::FillStyle::new(
                    crate::studies::palette::LIGHT_BLUE.gamma_multiply_u8(13),
                )];
            }
            // Intraday Pivot Points drew the eleven levels of one source period before it drew the
            // pivots of three periods together; a study saved then keeps its single period, and one
            // saved before levels were labelled keeps them unlabelled.
            "Intraday Pivot Points"
                if builtin_source
                    && declares("single_period")
                    && !has("single_period")
                    && !["look_back", "period_one", "period_two", "period_three"]
                        .into_iter()
                        .any(&has)
                    && ([
                        "method",
                        "minutes",
                        "show_labels",
                        "show_prices",
                        "label_side",
                    ]
                    .into_iter()
                    .any(&has)
                        || self.settings.plots.len() == 11) =>
            {
                template
                    .inputs
                    .push(("single_period".to_owned(), InputValue::Toggle(true)));
                if !has("show_labels") {
                    template
                        .inputs
                        .push(("show_labels".to_owned(), InputValue::Toggle(false)));
                }
            }
            // Pivot levels had no labels before they could be labelled. Pivot Points Standard and
            // Projected Pivot Points named their levels alone and read the chart's own bars before
            // prices and daily-based values were on by default.
            "Pivot Points Standard" | "Intraday Pivot Points" | "Projected Pivot Points"
                if !has("show_labels")
                    || (builtin_source
                        && study != "Intraday Pivot Points"
                        && ["show_prices", "daily_bars"]
                            .into_iter()
                            .any(|id| declares(id) && !has(id))) =>
            {
                if !has("show_labels") {
                    template
                        .inputs
                        .push(("show_labels".to_owned(), InputValue::Toggle(false)));
                }
                if builtin_source && study != "Intraday Pivot Points" {
                    for id in ["show_prices", "daily_bars"] {
                        if declares(id) && !has(id) {
                            template
                                .inputs
                                .push((id.to_owned(), InputValue::Toggle(false)));
                        }
                    }
                }
            }
            // Sessions were only highlighted before they could be boxed and named, drew solid open,
            // close and average lines before those had styles, and edged their boxes, with no band
            // between the open and the close and a separate average line switch, before boxes were
            // tints.
            "Trading Sessions"
                if !has("boxes")
                    || !has("open_line_style")
                    || (declares("legacy_style") && !has("legacy_style")) =>
            {
                if !has("boxes") {
                    for id in ["boxes", "name_labels"] {
                        template
                            .inputs
                            .push((id.to_owned(), InputValue::Toggle(false)));
                    }
                }
                for id in ["open_line_style", "close_line_style", "average_line_style"] {
                    if !has(id) {
                        template.inputs.push((id.to_owned(), InputValue::Choice(0)));
                    }
                }
                if declares("legacy_style") && !has("legacy_style") {
                    template
                        .inputs
                        .push(("legacy_style".to_owned(), InputValue::Toggle(true)));
                }
            }
            // Older profiles keep their midpoint, volume shading, extreme single prints and layers.
            "Time Price Opportunity"
                if [
                    "midpoint",
                    "volume_tpo_value_area",
                    "include_extreme_single_prints",
                    "join_disjoint_custom_sessions",
                ]
                .iter()
                .any(|id| !has(id)) =>
            {
                for (id, value) in [
                    ("midpoint", true),
                    ("volume_tpo_value_area", true),
                    ("include_extreme_single_prints", true),
                    ("join_disjoint_custom_sessions", false),
                ] {
                    if !has(id) && declares(id) {
                        template
                            .inputs
                            .push((id.to_owned(), InputValue::Toggle(value)));
                    }
                }
            }
            // Missed pivots were swings before they could follow a period.
            "Missed Pivot Levels" if !has("period") => {
                template
                    .inputs
                    .push(("period".to_owned(), InputValue::Choice(0)));
            }
            // Higher-interval candles drew their saved interval before one could follow the
            // chart's, and chose one day before the manual interval opened at one month.
            "Higher Interval Candles" if !has("auto_interval") || !has("interval") => {
                if !has("auto_interval") {
                    template
                        .inputs
                        .push(("auto_interval".to_owned(), InputValue::Toggle(false)));
                }
                if !has("interval") {
                    // One day in the interval list of a study restored at one month.
                    template
                        .inputs
                        .push(("interval".to_owned(), InputValue::Choice(14)));
                }
            }
            // A majority rule drew the signed direction before it could report the percentage, and
            // no guide before it opened with one at 50; hidden, the guide leaves the pane as saved.
            "MajRule" if !has("mode") || self.settings.levels.is_empty() => {
                if !has("mode") {
                    template
                        .inputs
                        .push(("mode".to_owned(), InputValue::Choice(1)));
                }
                if self.settings.levels.is_empty() {
                    let declared = crate::studies::MajorityRule::default();
                    let (levels, ..) = super::settings::declared_levels(&declared);
                    template.settings.levels = levels
                        .into_iter()
                        .map(|level| crate::studies::LevelStyle {
                            visible: false,
                            ..level
                        })
                        .collect();
                }
            }
            // An RSI drew no average and no middle line before it opened with both; the hidden
            // level keeps the styles saved for the other two and stays within their band. Its
            // average then chose from None, SMA and EMA, under ids of its own, before it took the
            // shared smoothing inputs.
            // It drew no overbought or oversold shading before it declared them; hidden, the
            // shading keeps the colours it takes once shown.
            "RSI" if !has("smoothing") || self.settings.gradients.is_empty() => {
                if self.settings.gradients.is_empty() {
                    template.settings.gradients = crate::studies::RSI::new(14)
                        .gradients()
                        .iter()
                        .map(|fill| crate::studies::GradientStyle {
                            colors: fill.colors,
                            visible: false,
                        })
                        .collect();
                }
                if !has("smoothing") {
                    template.inputs.retain(|(id, _)| id != "ma_type");
                    for (id, _) in &mut template.inputs {
                        if id == "ma_length" {
                            *id = "smoothing_length".to_owned();
                        }
                    }
                    let smoothing = self.inputs.iter().find_map(|(id, value)| match value {
                        InputValue::Choice(2) if id == "ma_type" => Some(3),
                        InputValue::Choice(choice) if id == "ma_type" => Some(*choice),
                        _ => None,
                    });
                    template.inputs.push((
                        "smoothing".to_owned(),
                        InputValue::Choice(smoothing.unwrap_or(0)),
                    ));
                    let declared = crate::studies::RSI::new(14);
                    if template.settings.levels.is_empty() {
                        let (levels, fill, color) = super::settings::declared_levels(&declared);
                        template.settings.levels = levels.into_iter().take(2).collect();
                        template.settings.fill_between_levels = fill;
                        template.settings.level_fill_color = color;
                    }
                    if let [upper, lower] = template.settings.levels[..] {
                        let pane = declared.pane();
                        let upper = upper.value.unwrap_or(pane.levels[0].0);
                        let lower = lower.value.unwrap_or(pane.levels[1].0);
                        let band = upper.min(lower)..=upper.max(lower);
                        template.settings.levels.push(crate::studies::LevelStyle {
                            value: (!band.contains(&pane.levels[2].0)).then_some(upper),
                            color: pane.levels[2].1,
                            pattern: crate::model::LineStyle::Dashed,
                            width: 1.0,
                            visible: false,
                            price_line: false,
                        });
                    }
                }
            }
            // An SMI drew no guides and no shading before it declared them. It listed its two
            // smoothing lengths under ids of their own before an equal pair shared one input.
            "SMI"
                if self.settings.levels.is_empty()
                    || self.settings.gradients.is_empty()
                    || shared_smoothing =>
            {
                if shared_smoothing {
                    template.inputs.retain(|(id, _)| id != "smooth2");
                    for (id, _) in &mut template.inputs {
                        if id == "smooth1" {
                            *id = "smoothing".to_owned();
                        }
                    }
                }
                let declared = crate::studies::StochasticMomentumIndex::default();
                if self.settings.levels.is_empty() {
                    hidden_levels(&mut template.settings, &declared);
                }
                if self.settings.gradients.is_empty() {
                    template.settings.gradients = declared
                        .gradients()
                        .iter()
                        .map(|fill| crate::studies::GradientStyle {
                            colors: fill.colors,
                            visible: false,
                        })
                        .collect();
                }
            }
            // A Stochastic RSI and a Connors RSI drew no guides before they declared them.
            "StochRSI" if self.settings.levels.is_empty() => {
                hidden_levels(
                    &mut template.settings,
                    &crate::studies::StochasticRSI::default(),
                );
            }
            "Connors RSI" if self.settings.levels.is_empty() => {
                hidden_levels(
                    &mut template.settings,
                    &crate::studies::ConnorsRSI::default(),
                );
            }
            // A Stochastic saved before its guides had styles drew the two it declared then,
            // without a band; the middle guide is added hidden as for one saved with those two.
            "Stochastic" if self.settings.levels.is_empty() => {
                let declared = crate::studies::Stochastic::default();
                let (levels, _, color) = super::settings::declared_levels(&declared);
                template.settings.levels = levels.into_iter().take(2).collect();
                template.settings.fill_between_levels = false;
                template.settings.level_fill_color = color;
            }
            // A Donchian channel filled no band before it declared one; hidden, the band keeps the
            // colour it is filled in once shown.
            "Donchian" if self.settings.fills.is_empty() => {
                template.settings.fills = crate::studies::DonchianChannels::default()
                    .fills()
                    .iter()
                    .map(|fill| crate::studies::FillStyle {
                        visible: false,
                        ..crate::studies::FillStyle::new(fill.color)
                    })
                    .collect();
            }
            // Older oscillators keep their unshaded appearance until their new fills are shown.
            "Aroon Oscillator" if self.settings.fills.is_empty() => {
                template.settings.fills = hidden_fills(&crate::studies::AroonOscillator::default());
            }
            "%B" if self.settings.fills.is_empty() || out_of_range("multiplier") => {
                if self.settings.fills.is_empty() {
                    template.settings.fills = hidden_fills(&crate::studies::PercentB::default());
                }
                if out_of_range("multiplier") {
                    for (id, value) in &mut template.inputs {
                        if let ("multiplier", InputValue::Number(v)) = (id.as_str(), value) {
                            *v = v.clamp(0.001, 50.0);
                        }
                    }
                }
            }
            // A VWAP opened without bands, and no band was filled, before it opened with a filled
            // one.
            "VWAP" if !has("band_count") || (self.settings.fills.is_empty() && bands > 0) => {
                if !has("band_count") {
                    template
                        .inputs
                        .push(("band_count".to_owned(), InputValue::Length(0)));
                }
                // Hidden, each fill keeps the colour its band is filled in once shown. Each band
                // draws two of the saved lines, so their number also bounds a corrupt band count.
                template.settings.fills = (0..bands.min(self.settings.plots.len()))
                    .map(|band| crate::studies::FillStyle {
                        visible: false,
                        ..crate::studies::FillStyle::new(
                            self.settings
                                .plots
                                .get(1 + 2 * band)
                                .map_or(egui::Color32::TRANSPARENT, |plot| {
                                    plot.color.gamma_multiply_u8(13)
                                }),
                        )
                    })
                    .collect();
            }
            // A CCI drew no average before it opened with one.
            "CCI" if !has("smoothing") => {
                template
                    .inputs
                    .push(("smoothing".to_owned(), InputValue::Choice(0)));
            }
            // A Woodies CCI saved before it read the close alone keeps its source and the input
            // for it: the typical price since it opened on it, the close before, as saved.
            "Woodies CCI"
                if builtin_source && declares("original_source") && !has("original_source") =>
            {
                template
                    .inputs
                    .insert(0, ("original_source".to_owned(), InputValue::Toggle(true)));
            }
            // A Rank Correlation had no average, and drew no levels, before it opened with an
            // average, three levels and the band between them filled.
            "RCI" if !has("smoothing") || self.settings.levels.is_empty() => {
                if !has("smoothing") {
                    template
                        .inputs
                        .push(("smoothing".to_owned(), InputValue::Choice(0)));
                }
                if self.settings.levels.is_empty() {
                    let declared = crate::studies::RankCorrelationIndex::default();
                    let (levels, ..) = super::settings::declared_levels(&declared);
                    template.settings.levels = levels
                        .into_iter()
                        .map(|level| crate::studies::LevelStyle {
                            visible: false,
                            ..level
                        })
                        .collect();
                }
            }
            // An auto anchored VWAP drew one line before it had bands; hidden, the bands and their
            // fill keep the styles they take once shown.
            "VWAP Auto Anchored" if !has("band_multiplier") && self.settings.plots.len() == 1 => {
                let declared = crate::studies::VwapAutoAnchored::new().settings();
                template.inputs.extend([
                    ("percentage_bands".to_owned(), InputValue::Toggle(false)),
                    ("band_multiplier".to_owned(), InputValue::Number(1.0)),
                ]);
                for mut plot in declared.plots.into_iter().skip(1) {
                    plot.visible = false;
                    template.settings.plots.push(plot);
                }
                template
                    .settings
                    .untagged_plots
                    .extend(declared.untagged_plots);
                template.settings.fills = declared.fills;
                for fill in &mut template.settings.fills {
                    fill.visible = false;
                }
            }
            // An auto anchored VWAP with one multiplier drew its pairs at one, two and three times
            // it, shown or hidden by their plot styles alone, before each pair had its own switch
            // and multiplier.
            "VWAP Auto Anchored"
                if has("band_multiplier")
                    && declares("band_multiplier_2")
                    && !has("band_multiplier_2") =>
            {
                let multiplier = match value("band_multiplier") {
                    Some(InputValue::Number(m)) if m.is_finite() => *m,
                    _ => 1.0,
                };
                let drawn = |pair: usize| {
                    [2 * pair - 1, 2 * pair].iter().any(|&plot| {
                        self.settings
                            .plots
                            .get(plot)
                            .is_some_and(|style| style.visible)
                    })
                };
                template.inputs.extend([
                    ("show_band_1".to_owned(), InputValue::Toggle(true)),
                    ("show_band_2".to_owned(), InputValue::Toggle(drawn(2))),
                    (
                        "band_multiplier_2".to_owned(),
                        InputValue::Number((2.0 * multiplier).min(f64::MAX)),
                    ),
                    ("show_band_3".to_owned(), InputValue::Toggle(drawn(3))),
                    (
                        "band_multiplier_3".to_owned(),
                        InputValue::Number((3.0 * multiplier).min(f64::MAX)),
                    ),
                ]);
            }
            // An Elliott Wave saved before its swings could be sized by price counted bars, showed
            // the developing wave and drew no projections or impulse drawings. One saved before
            // Invert pattern found impulses in both directions and no corrections, and one saved
            // before main waves drew its sub-waves alone. One saved before the age limit lists
            // constructions of any age, and one saved with Percent swings before percentage wave
            // lengths compares them in price.
            "Elliott Wave"
                if !has("swing_mode")
                    || (declares("invert") && !has("invert"))
                    || (declares("main_waves") && !has("main_waves"))
                    || (declares("keep_aged") && !has("keep_aged")) =>
            {
                let mut added = vec![
                    ("swing_mode", InputValue::Choice(0)),
                    ("swing_move", InputValue::Number(5.0)),
                    ("show_developing", InputValue::Toggle(true)),
                    ("projections", InputValue::Toggle(false)),
                    ("as_drawings", InputValue::Toggle(false)),
                ];
                if declares("invert") && !has("invert") {
                    added.push(("legacy_impulses", InputValue::Toggle(true)));
                }
                if declares("main_waves") {
                    added.push(("main_waves", InputValue::Toggle(false)));
                }
                if declares("keep_aged") {
                    added.push(("keep_aged", InputValue::Toggle(true)));
                }
                let percent = self
                    .inputs
                    .iter()
                    .any(|(id, value)| id == "swing_mode" && *value == InputValue::Choice(2));
                if declares("price_lengths") && percent {
                    added.push(("price_lengths", InputValue::Toggle(true)));
                }
                for (id, value) in added {
                    if !has(id) {
                        template.inputs.push((id.to_owned(), value));
                    }
                }
            }
            // Seasonality saved before its Positive colour input coloured rising months with its
            // Expected plot. One saved before placement inputs also counted from 1900, sat at the
            // lower right fitted to its cells and drew falling months in their original red.
            "Seasonality" if !has("positive_color") => {
                let positive = self
                    .settings
                    .plots
                    .first()
                    .map_or(crate::studies::palette::UP, |plot| plot.color);
                let mut added = vec![("positive_color", InputValue::Color(positive))];
                if !has("table_position") {
                    added.extend([
                        ("start_year", InputValue::Integer(1900)),
                        ("table_position", InputValue::Choice(8)),
                        ("table_width", InputValue::Number(0.0)),
                        ("table_height", InputValue::Number(0.0)),
                        (
                            "negative_color",
                            InputValue::Color(egui::Color32::from_rgb(242, 55, 69)),
                        ),
                    ]);
                }
                for (id, value) in added {
                    if !has(id) {
                        template.inputs.push((id.to_owned(), value));
                    }
                }
            }
            // Performance saved before it took inputs showed the chart symbol alone over the six
            // standard periods, fitted at the lower right, falling changes in the palette red.
            "Performance" if !has("periods") => {
                for (id, value) in [
                    ("symbols", InputValue::Text(String::new())),
                    (
                        "periods",
                        InputValue::Text("1W, 1M, 3M, 6M, YTD, 1Y".into()),
                    ),
                    (
                        "negative_color",
                        InputValue::Color(crate::studies::palette::DOWN),
                    ),
                    ("table_position", InputValue::Choice(8)),
                    ("table_width", InputValue::Number(0.0)),
                    ("table_height", InputValue::Number(0.0)),
                ] {
                    if !has(id) {
                        template.inputs.push((id.to_owned(), value));
                    }
                }
            }
            // Before source inputs, 52 Week High/Low read the bars' highs and lows.
            "52W High/Low" if declares("high_source") && !has("high_source") => {
                for id in ["high_source", "low_source"] {
                    if !has(id) {
                        template.inputs.push((id.to_owned(), InputValue::Choice(1)));
                    }
                }
            }
            // Chart patterns saved before developing boundaries had their own plot drew them
            // in its default style.
            "Continuation Chart Patterns" | "Reversal Chart Patterns"
                if self.settings.plots.len() == 2 =>
            {
                template.settings.plots.push(
                    crate::studies::ChartPatterns::new(crate::studies::PatternFamily::Reversal)
                        .plot_style(2),
                );
            }
            // SuperTrend drew no background before it had a body middle; hidden, the bands keep
            // the colours they take once shown.
            "SuperTrend" if self.settings.plots.len() == 2 => {
                let declared = crate::studies::SuperTrend::default();
                template.settings.plots.push(declared.plot_style(2));
                template.settings.fills = hidden_fills(&declared);
            }
            // Lunar Phases drew only its two circles before it tinted the waxing and waning
            // bars; hidden, the tints keep the styles they take once shown.
            "Lunar Phases" if self.settings.plots.len() == 2 => {
                let declared = crate::studies::LunarPhases::new();
                template
                    .settings
                    .plots
                    .extend((2..4).map(|line| crate::studies::PlotStyle {
                        visible: false,
                        ..declared.plot_style(line)
                    }));
            }
            // Volume drew three plots before its smoothing line; shown once a type is chosen.
            "Volume" if self.settings.plots.len() == 3 => {
                template.settings.plots.push(crate::studies::PlotStyle {
                    visible: true,
                    ..crate::studies::Volume::default().plot_style(3)
                });
            }
            // The unused navy plot colour in older saves still drew rising columns green.
            "Accelerator Oscillator"
                if self.settings.plot_variants.iter().all(Vec::is_empty)
                    && self.settings.plots.first().map(|plot| plot.color)
                        == Some(egui::Color32::from_rgb(0, 0, 128)) =>
            {
                template.settings.plots[0].color = crate::studies::AcceleratorOscillator::new()
                    .plot_style(0)
                    .color;
            }
            // Before state colours were editable every impulse used the saved plot's style.
            "Impulse"
                if self.settings.plot_variants.iter().all(Vec::is_empty)
                    && !self.settings.plots.is_empty() =>
            {
                let plot = self.settings.plots[0];
                template.settings.plot_variants = vec![
                    crate::studies::ElderImpulseSystem::default()
                        .plot_variants(0)
                        .into_iter()
                        .map(|mut variant| {
                            variant.color = plot.color;
                            variant.width = plot.width;
                            variant
                        })
                        .collect(),
                ];
            }
            // An options profile kept one Sides choice for every measure, coloured its bars with
            // its first two line colours and showed its readouts with their lines unticked in the
            // style tab, before each measure kept its own choice, the bars took colours of their
            // own and the readouts followed a switch and the style tab.
            "Options Volume Profile" if has("expiry") && !has("put_call") => {
                template.inputs = self
                    .inputs
                    .iter()
                    .flat_map(|(id, value)| match id.as_str() {
                        "sides" => ["volume_sides", "interest_sides", "gamma_sides"]
                            .map(|id| (id.to_owned(), value.clone()))
                            .to_vec(),
                        _ => vec![(id.clone(), value.clone())],
                    })
                    .collect();
                template
                    .inputs
                    .push(("put_call".to_owned(), InputValue::Toggle(true)));
                if let [calls, puts, _, _, _, _, _, _] = template.settings.plots.as_slice() {
                    for (id, color) in [
                        ("call_color", calls.color),
                        ("put_color", puts.color),
                        ("net_positive_color", calls.color),
                        ("net_negative_color", puts.color),
                    ] {
                        template
                            .inputs
                            .push((id.to_owned(), InputValue::Color(color)));
                    }
                }
                if let [ratio, _, net, _, _, _, _, _] = template.settings.plots.as_mut_slice() {
                    ratio.visible = true;
                    net.visible = true;
                }
            }
            // Profile endpoints were Unix milliseconds before they read as UTC dates and times.
            "Vol Profile FR" | "Vol Profile Anchored"
                if self
                    .inputs
                    .iter()
                    .any(|(id, value)| millis(id, value).is_some()) =>
            {
                for (id, value) in &mut template.inputs {
                    if let Some(ms) = millis(id, value) {
                        *value = InputValue::Text(super::builtin::time_text(ms));
                    }
                }
            }
            // Older ratings saved their configurable component lengths and switches.
            "Technical Ratings" if has("fast") && !declares("fast") => {
                const REMOVED: [&str; 17] = [
                    "fast",
                    "medium",
                    "slow",
                    "simple",
                    "exponential",
                    "rsi",
                    "rsi_period",
                    "stochastic",
                    "stochastic_period",
                    "cci",
                    "cci_period",
                    "macd",
                    "macd_fast",
                    "macd_slow",
                    "macd_signal",
                    "momentum",
                    "momentum_period",
                ];
                template
                    .inputs
                    .retain(|(id, _)| !REMOVED.contains(&id.as_str()));
                // Older panes showed all groups; now they show the rating selected by the basis.
                for plot in template.settings.plots.iter_mut().take(2) {
                    plot.visible = false;
                }
            }
            // Multi-Range Delta ranges included their largest size before they excluded their
            // limit. The smallest number above that size with one more decimal place, 9.1 for 9,
            // keeps each saved range counting the sizes it counted that are written to that
            // precision and stays short; where that rounds back to the size, the next larger
            // number keeps the range exact.
            "Multi-Range Delta"
                if !declares("max0") && ["max0", "max1", "max2"].into_iter().any(has) =>
            {
                for (id, value) in &mut template.inputs {
                    if let Some(index) = id.strip_prefix("max") {
                        *id = format!("limit{index}");
                        if let InputValue::Number(max) = value
                            && *max < f64::MAX
                        {
                            let text = max.to_string();
                            let point = if text.contains('.') { "" } else { "." };
                            *max = match format!("{text}{point}1").parse::<f64>() {
                                Ok(limit) if limit > *max => limit,
                                _ => max.next_up(),
                            };
                        }
                    }
                }
            }
            // Zig Zag took deviations from 0 up, drew no labels and stopped at its last pivot
            // before either had a setting, and drew its labels in the line colour before they had
            // colours of their own; the automatic drawings share its deviation.
            "ZigZag"
            | "Auto Trend Line"
            | "Auto Parallel Channel"
            | "Auto Fibonacci Retracement"
            | "Auto Fibonacci Extension"
            | "Auto Pitchfork"
                if refused_deviation.is_some()
                    || (study == "ZigZag" && !has("extend_to_last_bar"))
                    || (study == "ZigZag"
                        && declares("labels_in_line_color")
                        && !has("labels_in_line_color")) =>
            {
                if let Some(deviation) = refused_deviation {
                    for (id, value) in &mut template.inputs {
                        if id == "deviation_percent" {
                            *value = InputValue::Number(deviation.clamp(
                                crate::studies::ZigZag::MIN_DEVIATION,
                                crate::studies::ZigZag::MAX_DEVIATION,
                            ));
                        }
                    }
                }
                if study == "ZigZag" && !has("extend_to_last_bar") {
                    for (id, value) in [
                        ("extend_to_last_bar", InputValue::Toggle(false)),
                        ("price_labels", InputValue::Toggle(false)),
                        ("change_labels", InputValue::Toggle(false)),
                        ("change_mode", InputValue::Choice(1)),
                        ("volume_labels", InputValue::Toggle(false)),
                    ] {
                        if !has(id) {
                            template.inputs.push((id.to_owned(), value));
                        }
                    }
                }
                if study == "ZigZag"
                    && declares("labels_in_line_color")
                    && !has("labels_in_line_color")
                {
                    template
                        .inputs
                        .push(("labels_in_line_color".to_owned(), InputValue::Toggle(true)));
                }
            }
            // The former Zig Zag construction's inputs and single plot give way to the
            // defaults and separate support/resistance styles of the breakout study.
            #[cfg(feature = "drawings")]
            "Auto Trend Line" if has("deviation_percent") && !declares("deviation_percent") => {
                const REMOVED: [&str; 5] = [
                    "swing_size",
                    "atr_multiple",
                    "atr_period",
                    "deviation_percent",
                    "depth",
                ];
                template
                    .inputs
                    .retain(|(id, _)| !REMOVED.contains(&id.as_str()));
                let declared = crate::studies::AutoTrendLines::new().settings();
                template.settings.plots = declared.plots;
                template.settings.plot_variants = declared.plot_variants;
                if self
                    .settings
                    .help_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("/struct.AutoDrawing.html"))
                {
                    template.settings.help_url = declared.help_url;
                }
            }
            // A legacy pane identity lists each average but has no saved plot styles. The
            // candidate study's styles must not determine how many averages the record held.
            "Multi MA" | "MA Ribbon" if declares("average_count") && !has("average_count") => {
                template.inputs.insert(
                    0,
                    (
                        "average_count".to_owned(),
                        InputValue::Length(
                            self.inputs
                                .iter()
                                .filter(|(id, _)| id.starts_with("period_"))
                                .count(),
                        ),
                    ),
                );
            }
            // A Parabolic SAR drew its uptrend and downtrend bars as two plots, Up Trend and Down
            // Trend, before it drew one. The plot carries over the one that was shown, or both
            // when both or neither were: their style, Up Trend's of two, and a latest value line
            // or a price scale tag if one of them had it.
            "PSAR" if self.settings.plots.len() == 2 => {
                let settings = &mut template.settings;
                let shown: &[usize] = match (settings.plots[0].visible, settings.plots[1].visible) {
                    (true, false) => &[0],
                    (false, true) => &[1],
                    _ => &[0, 1],
                };
                let line = shown
                    .iter()
                    .any(|plot| settings.price_line_plots.contains(plot));
                let tag = !shown
                    .iter()
                    .all(|plot| settings.untagged_plots.contains(plot));
                settings.plots = vec![settings.plots[shown[0]]];
                settings.plot_variants.truncate(1);
                settings.price_line_plots = if line { vec![0] } else { Vec::new() };
                settings.untagged_plots = if tag { Vec::new() } else { vec![0] };
            }
            // An earlier key migrates only when it still resolves to the renamed built-in.
            now if IndicatorFactory::renamed(&self.name) == Some(now) => {
                template.name = now.to_owned();
            }
            _ => changed = false,
        }
        // Gaps saved before early gaps, the far-edge piece and outlines keep the zones they drew.
        if builtin_source && study == "Gaps" && declares("original_zones") && !has("original_zones")
        {
            template
                .inputs
                .push(("original_zones".to_owned(), InputValue::Toggle(true)));
            changed = true;
        }
        // Saved trend lines keep adjacent pivots until all pairs are enabled.
        if study == "Auto Trend Line" && declares("all_pivot_pairs") && !has("all_pivot_pairs") {
            template
                .inputs
                .push(("all_pivot_pairs".to_owned(), InputValue::Toggle(false)));
            changed = true;
        }
        // Older wedges keep post-discovery lines and unnamed marks, including omitted defaults.
        if builtin_source
            && matches!(study, "Rising Wedge" | "Falling Wedge")
            && declares("draw_pattern")
            && !has("draw_pattern")
        {
            template
                .inputs
                .push(("draw_pattern".to_owned(), InputValue::Toggle(false)));
            if !has("touches") {
                template
                    .inputs
                    .push(("touches".to_owned(), InputValue::Length(3)));
            }
            changed = true;
        }
        // Wedges saved before targets and the 600-bar limit draw no target and keep every wedge; a
        // target style follows their three plot styles.
        if builtin_source
            && matches!(study, "Rising Wedge" | "Falling Wedge")
            && declares("price_targets")
        {
            for (id, value) in [
                ("price_targets", InputValue::Choice(3)),
                ("recent", InputValue::Toggle(false)),
                ("held_boundaries", InputValue::Toggle(false)),
            ] {
                if !has(id) {
                    template.inputs.push((id.to_owned(), value));
                    changed = true;
                }
            }
            if template.settings.plots.len() == 3 {
                let declared = crate::studies::RisingWedge::default();
                template.settings.plots.push(declared.plot_style(3));
                if !template.settings.untagged_plots.contains(&3) {
                    template.settings.untagged_plots.push(3);
                }
                changed = true;
            }
        }
        // Omitted Fibonacci fields keep the study defaults they were saved with, including
        // the input identities used to place ordinary drawings on their study panes.
        #[cfg(feature = "drawings")]
        if builtin_source
            && matches!(
                study,
                "Auto Fibonacci Retracement" | "Auto Fibonacci Extension"
            )
            && declares("fib_level_count")
        {
            use crate::studies::{AutoDrawing, AutoDrawingKind};
            let kind = if study == "Auto Fibonacci Retracement" {
                AutoDrawingKind::FibonacciRetracement
            } else {
                AutoDrawingKind::FibonacciExtension
            };
            let mut legacy = AutoDrawing::catalogue(kind);
            legacy.restore_fibonacci_defaults();
            let count = match value("fib_level_count") {
                Some(InputValue::Length(count)) => *count,
                _ => 24,
            };
            if !has("fib_level_count") {
                template
                    .inputs
                    .insert(0, ("fib_level_count".to_owned(), InputValue::Length(count)));
                changed = true;
            }
            for input in legacy.inputs() {
                if input.id.starts_with("fib_")
                    && input.id != "fib_level_count"
                    && !has(&input.id)
                    && input
                        .id
                        .rsplit_once('_')
                        .and_then(|(_, n)| n.parse::<usize>().ok())
                        .is_none_or(|slot| slot < count)
                {
                    template.inputs.push((input.id, input.value));
                    changed = true;
                }
            }
            if !has("swing_size") {
                let choice = if has("deviation_percent") {
                    1
                } else if kind == AutoDrawingKind::FibonacciRetracement {
                    0
                } else {
                    2
                };
                template
                    .inputs
                    .push(("swing_size".to_owned(), InputValue::Choice(choice)));
                changed = true;
            }
        }
        // Pitchforks saved before their settled pivots and level styles keep the reversal swings
        // and the levels they drew, in plot 0's colour and width where the study's line colour was
        // changed.
        #[cfg(feature = "drawings")]
        if builtin_source && study == "Auto Pitchfork" && declares("fork_median_color") {
            if !has("swing_size") {
                let choice = if has("deviation_percent") { 1 } else { 0 };
                template
                    .inputs
                    .push(("swing_size".to_owned(), InputValue::Choice(choice)));
                changed = true;
            }
            let (color, width) = self
                .settings
                .plots
                .first()
                .map_or((crate::studies::palette::BRIGHT_RED, 1.0), |plot| {
                    (plot.color, plot.width)
                });
            let mut legacy =
                crate::studies::AutoDrawing::catalogue(crate::studies::AutoDrawingKind::Pitchfork);
            legacy.restore_fork_levels(color, width);
            for input in legacy.inputs() {
                if input.style && !has(&input.id) {
                    template.inputs.push((input.id, input.value));
                    changed = true;
                }
            }
        }
        // Two-plot saves keep the fixed crossing geometry and visibility they were saved with.
        if matches!(study, "MA Cross" | "EMA Cross" | "SMA/EMA Cross")
            && declares("legacy_crosses")
            && !has("legacy_crosses")
            && template.settings.plots.len() == 2
        {
            template
                .inputs
                .push(("legacy_crosses".to_owned(), InputValue::Toggle(true)));
            changed = true;
        }
        // Pane identities saved before Method derive it from their per-average formulas.
        if matches!(study, "Double MA" | "Triple MA" | "Multi MA")
            && declares("method")
            && !has("method")
            && (0..self.settings.plots.len()).all(|i| has(&format!("kind_{i}")))
        {
            let kinds: Vec<_> = self
                .inputs
                .iter()
                .filter_map(|(id, value)| {
                    if id.starts_with("kind_")
                        && let InputValue::Choice(kind) = value
                    {
                        Some(*kind)
                    } else {
                        None
                    }
                })
                .collect();
            let method = kinds
                .first()
                .copied()
                .filter(|kind| *kind <= 2 && kinds.iter().all(|k| k == kind))
                .unwrap_or(0);
            template
                .inputs
                .push(("method".to_owned(), InputValue::Choice(method)));
            changed = true;
        }
        // Hours saved as minute counts and zones saved as text, before inputs had a time of day
        // and a time zone, and whole numbers saved for inputs that now take decimals, in the
        // form `own` declares them now.
        for (id, value) in &mut template.inputs {
            if let Some(input) = own.iter().find(|input| input.id == *id) {
                let upgraded = super::inputs::upgrade_saved_value(&input.kind, value.clone());
                changed |= upgraded != *value;
                *value = upgraded;
            }
        }
        // Profile inputs added since a save, set to draw what it drew.
        if matches!(
            study,
            "Vol Profile VR"
                | "Vol Profile FR"
                | "Vol Profile Session"
                | "Vol Profile Session HD"
                | "Vol Profile Periodic"
                | "Vol Profile Anchored"
                | "Vol Profile Auto Anchored"
        ) && declares("show_rows")
        {
            if matches!(study, "Vol Profile Session" | "Vol Profile Session HD")
                && declares("legacy_value_area")
                && !has("legacy_value_area")
            {
                template
                    .inputs
                    .push(("legacy_value_area".to_owned(), InputValue::Toggle(true)));
                changed = true;
            }
            // Session profiles saved before candles became their default source kept executions.
            if matches!(study, "Vol Profile Session" | "Vol Profile Session HD")
                && declares("volume_source")
                && !has("volume_source")
            {
                template
                    .inputs
                    .push(("volume_source".to_owned(), InputValue::Choice(1)));
                changed = true;
            }
            if declares("advertised_source") && !has("advertised_source") {
                template
                    .inputs
                    .push(("advertised_source".to_owned(), InputValue::Toggle(false)));
                changed = true;
            }
            // Fixed range profiles saved before the span rule read advertised detail by the
            // chart interval.
            if study == "Vol Profile FR" && declares("legacy_fallback") && !has("legacy_fallback") {
                template
                    .inputs
                    .push(("legacy_fallback".to_owned(), InputValue::Toggle(true)));
                changed = true;
            }
            if declares("whole_tick_rows") && !has("whole_tick_rows") {
                template
                    .inputs
                    .push(("whole_tick_rows".to_owned(), InputValue::Toggle(false)));
                changed = true;
            }
            if study == "Vol Profile Periodic" && !has("restart_yearly") {
                template
                    .inputs
                    .push(("restart_yearly".to_owned(), InputValue::Toggle(false)));
                changed = true;
            }
            // Minute and hour periods saved before they restarted each year span year ends.
            if study == "Vol Profile Periodic"
                && declares("legacy_clock_periods")
                && !has("legacy_clock_periods")
            {
                template
                    .inputs
                    .push(("legacy_clock_periods".to_owned(), InputValue::Toggle(true)));
                changed = true;
            }
            // Anchored profiles saved before candle direction became their default counted
            // executions by aggressor side.
            if matches!(study, "Vol Profile Anchored" | "Vol Profile Auto Anchored")
                && declares("candle_sides")
                && !has("candle_sides")
            {
                template
                    .inputs
                    .push(("candle_sides".to_owned(), InputValue::Toggle(false)));
                changed = true;
            }
            // Auto anchored profiles saved without a lookback looked back 100 bars.
            if study == "Vol Profile Auto Anchored" && declares("length") && !has("length") {
                template
                    .inputs
                    .push(("length".to_owned(), InputValue::Length(100)));
                changed = true;
            }
            if self.settings.plots.is_empty() {
                let declared = crate::studies::VolProfileSession::default();
                template.settings.plots = (0..3).map(|line| declared.plot_style(line)).collect();
                template.settings.untagged_plots.clear();
                changed = true;
            }
        }
        // Options profile inputs added since a save, set to draw what it drew: every strike
        // unless a limit was saved, and no current price line, whose style it lacks.
        if study == "Options Volume Profile" && declares("current_price") {
            for (id, value) in [
                ("strikes_around_price", InputValue::Length(0)),
                ("current_price", InputValue::Toggle(false)),
            ] {
                if !has(id) {
                    template.inputs.push((id.to_owned(), value));
                    changed = true;
                }
            }
            if template.settings.plots.len() == 8 {
                template.settings.plots.push(crate::studies::PlotStyle {
                    visible: true,
                    color: crate::studies::palette::GRAY,
                    width: 1.0,
                    pattern: crate::model::LineStyle::Dotted,
                    plot_type: crate::studies::PlotType::Line,
                });
                template.settings.untagged_plots.push(8);
                changed = true;
            }
        }
        // Profiles saved before the layout and figure switches drew the nearest expiry at
        // the plot's edge without figures.
        if study == "Options Volume Profile" && declares("layout") {
            for (id, value) in [
                ("layout", InputValue::Choice(0)),
                ("show_values", InputValue::Toggle(false)),
            ] {
                if !has(id) {
                    template.inputs.push((id.to_owned(), value));
                    changed = true;
                }
            }
        }
        // An options profile drew puts divided by calls in its puts colour before they had one
        // of their own.
        if study == "Options Volume Profile" && declares("ratio_color") && !has("ratio_color") {
            let puts = template
                .inputs
                .iter()
                .find_map(|(id, value)| (id == "put_color").then_some(value))
                .or_else(|| {
                    own.iter()
                        .find(|input| input.id == "put_color")
                        .map(|input| &input.default)
                })
                .cloned();
            if let Some(puts) = puts {
                template.inputs.push(("ratio_color".to_owned(), puts));
                changed = true;
            }
        }
        // An options profile drew a wall while its Call wall or Put wall input, off by default,
        // and its line in the style tab were both on, before the line alone switched it. A save
        // with neither the inputs nor the put/call switch, listed since walls were listed for
        // every measure, had its walls off.
        if study == "Options Volume Profile" && declares("expiry") && !declares("call_wall") {
            for (line, id) in [(3, "call_wall"), (4, "put_wall")] {
                let saved = self.inputs.iter().find_map(|(saved, value)| match value {
                    InputValue::Toggle(on) if saved == id => Some(*on),
                    _ => None,
                });
                if let Some(plot) = template.settings.plots.get_mut(line)
                    && plot.visible
                    && !saved.unwrap_or(has("put_call"))
                {
                    plot.visible = false;
                    changed = true;
                }
            }
            let listed = template.inputs.len();
            template
                .inputs
                .retain(|(id, _)| id != "call_wall" && id != "put_wall");
            changed |= template.inputs.len() != listed;
        }
        // Earlier path-only saves insert a target style before their two path styles.
        if detects_chart_patterns(own) && !has("price_targets") {
            template
                .inputs
                .push(("price_targets".to_owned(), InputValue::Choice(3)));
            if has("original_calculation") && (4..6).contains(&template.settings.plots.len()) {
                let settings = &mut template.settings;
                settings
                    .plots
                    .insert(3, crate::studies::ChartPatterns::all().plot_style(3));
                if settings.plot_variants.len() > 3 {
                    settings.plot_variants.insert(3, Vec::new());
                }
                for line in settings
                    .untagged_plots
                    .iter_mut()
                    .chain(&mut settings.price_line_plots)
                {
                    if *line >= 3 {
                        *line += 1;
                    }
                }
                settings.untagged_plots.push(3);
            }
            if template.settings.plots.len() == 3 {
                template.settings.plots.push(
                    crate::studies::ChartPatterns::new(crate::studies::PatternFamily::Reversal)
                        .plot_style(3),
                );
                template.settings.plots.push(crate::studies::PlotStyle {
                    visible: false,
                    ..crate::studies::ChartPatterns::new(crate::studies::PatternFamily::Reversal)
                        .plot_style(4)
                });
                template.settings.untagged_plots.extend([3, 4]);
            }
            changed = true;
        }
        // A single candlestick pattern study saved while it drew the bullish, bearish and
        // neutral lines of All Candlestick Patterns, and took a trend rule or body average its
        // rule no longer reads, keeps the style of its side's line and drops those inputs.
        if let Some(line) = crate::studies::CandlestickPatterns::pattern_line(study) {
            use crate::studies::CandlestickPatterns;
            // A saved trend rule or body average the pattern's rule no longer reads is dropped.
            for id in ["trend", CandlestickPatterns::BODY_AVERAGE_ID] {
                if has(id) && !declares(id) {
                    template.inputs.retain(|(saved, _)| saved != id);
                    changed = true;
                }
            }
            // Earlier single patterns used the 14-candle seed, candle-edge marks and an
            // immediate full-formation Background.
            for (id, earlier) in [
                (CandlestickPatterns::BODY_AVERAGE_ID, InputValue::Choice(1)),
                (
                    CandlestickPatterns::LABEL_OFFSET_ID,
                    InputValue::Toggle(false),
                ),
                (
                    CandlestickPatterns::BACKGROUND_REVEAL_ID,
                    InputValue::Toggle(false),
                ),
            ] {
                if declares(id) && !has(id) {
                    template.inputs.push((id.to_owned(), earlier));
                    changed = true;
                }
            }
            // Earlier single patterns labelled every detection from the first candle and skipped
            // unavailable candles within a formation. Explicit saved choices still win.
            for id in ["recent_labels", "atr_ready", "consecutive_candles"] {
                if declares(id) && !has(id) {
                    template
                        .inputs
                        .push((id.to_owned(), InputValue::Toggle(false)));
                    changed = true;
                }
            }
            if self.settings.plots.len() == 3 {
                let settings = &mut template.settings;
                settings.plots = vec![self.settings.plots[line]];
                settings.plot_variants = vec![
                    self.settings
                        .plot_variants
                        .get(line)
                        .cloned()
                        .unwrap_or_default(),
                ];
                for flagged in [&mut settings.untagged_plots, &mut settings.price_line_plots] {
                    *flagged = if flagged.contains(&line) {
                        vec![0]
                    } else {
                        Vec::new()
                    };
                }
                changed = true;
            }
            // Single patterns saved before candle tinting keep their Background hidden.
            if template.settings.plots.len() == 1
                && let Some(fresh) =
                    crate::studies::CandlestickPatterns::single(study).map(|s| s.settings())
            {
                let settings = &mut template.settings;
                settings.plots.push(crate::studies::PlotStyle {
                    visible: false,
                    ..fresh.plots[1]
                });
                settings.plot_variants.resize(1, Vec::new());
                settings.plot_variants.push(fresh.plot_variants[1].clone());
                if fresh.untagged_plots.contains(&1) {
                    settings.untagged_plots.push(1);
                }
                changed = true;
            }
        }
        // Chart patterns saved without the switch, or with it on, keep their original rules, with
        // the swing and span defaults of their family then, and inputs added since set so as not
        // to change what they find. Their paths stay hidden, in the styles they take once shown.
        if detects_chart_patterns(own) {
            // Reversal saves declare a depth and no pole, every formation both.
            let (min_length, max_length, tolerance) = match (declares("depth"), declares("pole")) {
                (true, false) => (10, 200, 3.0),
                (true, true) => (8, 200, 1.0),
                _ => (8, 120, 1.0),
            };
            if !matches!(
                value("original_calculation"),
                Some(InputValue::Toggle(false))
            ) {
                for (id, value) in [
                    ("original_calculation", InputValue::Toggle(true)),
                    ("strength", InputValue::Length(3)),
                    ("min_length", InputValue::Length(min_length)),
                    ("max_length", InputValue::Length(max_length)),
                    ("tolerance", InputValue::Number(tolerance)),
                    ("touches", InputValue::Length(2)),
                    ("pole", InputValue::Number(5.0)),
                    ("depth", InputValue::Number(3.0)),
                    ("handle", InputValue::Number(50.0)),
                    ("deviation", InputValue::Number(10.0)),
                    ("rollback", InputValue::Number(50.0)),
                    ("in_progress", InputValue::Toggle(false)),
                    ("tops_tolerance", InputValue::Number(10.0)),
                    ("intermediate_tolerance", InputValue::Number(10.0)),
                ] {
                    if declares(id) && !has(id) {
                        template.inputs.push((id.to_owned(), value));
                        changed = true;
                    }
                }
            } else if declares("price_tolerance") && !has("price_tolerance") && !has("tolerance") {
                template
                    .inputs
                    .push(("tolerance".to_owned(), InputValue::Number(tolerance)));
                changed = true;
            }
            // Saves from before tolerance and depth measured the formation's height, and cups
            // broke out on their handle's line, keep the price measure and the rim.
            for (id, earlier) in [
                ("price_tolerance", InputValue::Toggle(true)),
                ("handle_line", InputValue::Toggle(false)),
                ("held_boundaries", InputValue::Toggle(false)),
            ] {
                if declares(id) && !has(id) {
                    template.inputs.push((id.to_owned(), earlier));
                    changed = true;
                }
            }
            // A single formation's earlier saves drop the inputs its rule never read.
            let listed = template.inputs.len();
            template.inputs.retain(|(id, _)| {
                declares(id) || !matches!(id.as_str(), "touches" | "pole" | "handle" | "tolerance")
            });
            changed |= template.inputs.len() != listed;
            // Saves from before the 600-bar limit keep every formation, one shared set of inputs
            // in a combined study, no trend rule, previews of flags and pennants only and their
            // pivot default.
            if !has("recent") {
                let current = matches!(
                    value("original_calculation"),
                    Some(InputValue::Toggle(false))
                );
                for (id, value, when) in [
                    ("recent", InputValue::Toggle(false), true),
                    ("pattern_defaults", InputValue::Toggle(false), true),
                    ("trend_height", InputValue::Number(0.0), true),
                    (
                        "in_progress",
                        InputValue::Toggle(false),
                        current && !declares("rollback"),
                    ),
                    (
                        "strength",
                        InputValue::Length(if declares("rollback") { 5 } else { 3 }),
                        current,
                    ),
                ] {
                    if when && declares(id) && !has(id) {
                        template.inputs.push((id.to_owned(), value));
                        changed = true;
                    }
                }
            }
            if (3..6).contains(&template.settings.plots.len()) {
                let declared = crate::studies::ChartPatterns::all();
                for line in template.settings.plots.len()..6 {
                    template.settings.plots.push(crate::studies::PlotStyle {
                        visible: false,
                        ..declared.plot_style(line)
                    });
                    template.settings.untagged_plots.push(line);
                }
                changed = true;
            }
        }
        // These studies changed calculation and presentation defaults. A save without the
        // switch keeps its original behavior, including when a host uses another study name.
        if matches!(
            study,
            "Performance"
                | "Advance/Decline Line"
                | "Advance/Decline Ratio"
                | "Cumulative Volume Index"
                | "Higher Interval Candles"
                | "52W High/Low"
        ) && declares("original_calculation")
            && !has("original_calculation")
        {
            template
                .inputs
                .push(("original_calculation".to_owned(), InputValue::Toggle(true)));
            changed = true;
        }
        // Klinger Oscillators saved before the Method input weighed volume by the volume force.
        if study == "Klinger" && declares("volume_method") && !has("volume_method") {
            template
                .inputs
                .push(("volume_method".to_owned(), InputValue::Choice(1)));
            changed = true;
        }
        // Older period lists skipped units without a count.
        if study == "Performance" && declares("bare_periods") && !has("bare_periods") {
            template
                .inputs
                .push(("bare_periods".to_owned(), InputValue::Toggle(false)));
            changed = true;
        }
        // Older Seasonality cells ran from transparent to opaque at the cutoff, without a tint
        // behind standard deviations.
        if study == "Seasonality"
            && builtin_source
            && declares("original_cells")
            && !has("original_cells")
        {
            template
                .inputs
                .push(("original_cells".to_owned(), InputValue::Toggle(true)));
            changed = true;
        }
        // A pane stored before the study had this input holds it whichever columns it draws.
        if study == "Technical Ratings"
            && !has("original_columns")
            && let Some(input) = own.iter().find(|input| input.id == "original_columns")
        {
            template
                .inputs
                .push((input.id.clone(), input.value.clone()));
            changed = true;
        }
        // Technical Ratings guided at 0.5 and -0.5 alone before it opened with solid guides at
        // 1 and -1. A study saved then keeps the guides it drew, as saved or, saved without
        // levels, as declared, and adds the outer two hidden.
        if study == "Technical Ratings"
            && declares("table_buy_color")
            && matches!(template.settings.levels.len(), 0 | 2)
        {
            let (levels, fill, color) = super::settings::declared_levels(&TechnicalRatings::new());
            if template.settings.levels.is_empty() {
                template.settings.levels = levels[..2].to_vec();
                template.settings.fill_between_levels = fill;
                template.settings.level_fill_color = color;
            }
            template
                .settings
                .levels
                .extend(levels[2..].iter().map(|level| crate::studies::LevelStyle {
                    visible: false,
                    ..*level
                }));
            changed = true;
        }
        // Built-in studies that now show a longer Interval only at its closes repeated the last
        // closed value before this hidden switch existed.
        if builtin_source && super::settings::CLOSES_ONLY.contains(&study) && !has("closes_only") {
            template
                .inputs
                .push(("closes_only".to_owned(), InputValue::Toggle(false)));
            changed = true;
        }
        // Restore the preset before explicit sources so saved symbols win over its side effects.
        if study == "Cumulative Volume Index"
            && declares("exchange")
            && declares("original_calculation")
            && let Some(at) = template.inputs.iter().position(|(id, _)| id == "exchange")
            && at > 0
        {
            let exchange = template.inputs.remove(at);
            template.inputs.insert(0, exchange);
            changed = true;
        }
        // Omitted sums retain the opening length used when these studies were saved.
        if builtin_source
            && study == "Mass Index"
            && declares("ema_period")
            && declares("sum_period")
            && !has("sum_period")
        {
            template
                .inputs
                .push(("sum_period".to_owned(), InputValue::Length(25)));
            changed = true;
        }
        // Earlier Automatic readings used two decimals, including saves that omitted precision.
        if builtin_source && study == "BBTrend" && !template.settings.bbtrend_symbol_precision {
            template.settings.precision.get_or_insert(2);
            template.settings.bbtrend_symbol_precision = true;
            changed = true;
        }
        changed.then_some(template)
    }

    /// The output of `parent` that a saved study input on its output `plot` reads. Parabolic
    /// SAR's former Down Trend output reads its one plot, which draws the downtrend bars too.
    #[cfg(feature = "widget")]
    pub(crate) fn upgraded_output(parent: &dyn Indicator, plot: usize) -> usize {
        if plot == 1 && parent.line_count() == 1 && parent.name() == "PSAR" {
            0
        } else {
            plot
        }
    }
}

/// Whether a study declaring `inputs` is the chart pattern detector, whatever name it is
/// registered under.
fn detects_chart_patterns(inputs: &[StudyInput]) -> bool {
    crate::studies::ChartPatterns::declared_by(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bar, PriceSource, SeriesScale, Session, SessionWindow, TimezoneId};
    use crate::studies::{
        AverageLine, AverageType, CVD, CloseToCloseVol, EhlersFisher, HL2, HLC3, MACombination,
        MARibbon, PriceChannel, RSI, RankCorrelationIndex, TradingSessions, VolumeWeightedAvgPrice,
        WilliamsR,
    };
    use chrono::{NaiveTime, TimeZone, Utc, Weekday};
    use egui::Color32;

    /// Literal main saves retain calculations, host requests and table presentation, including
    /// after a chart set restore and after saving the restored study again.
    #[test]
    fn saved_calendar_and_breadth_studies_keep_values_and_presentation() {
        use crate::model::{BarClock, Timeframe};
        use crate::studies::{StudyCell, StudyData};
        let mut saves: Vec<StudyTemplate> = [
            r#"{"name":"Performance","inputs":[["symbols",{"Text":"AAPL, NASDAQ:AMZN, EURUSD, ES1!, BTCUSD"}],["include_chart_symbol",{"Toggle":true}],["periods",{"Text":"1W, 1M, 3M, 6M, 12M, YTD, 5Y"}],["positive_color",{"Color":[8,153,129,255]}],["negative_color",{"Color":[242,55,69,255]}],["color_cutoff",{"Number":10.0}],["table_position",{"Choice":4}],["table_width",{"Number":100.0}],["table_height",{"Number":95.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Performance.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"None"}"#,
            r#"{"name":"Advance/Decline Line","inputs":[["advancing_symbol",{"Symbol":"ADVANCING_ISSUES"}],["declining_symbol",{"Symbol":"DECLINING_ISSUES"}],["timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.AdvanceDeclineLine.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
            r#"{"name":"Advance/Decline Ratio","inputs":[["advancing_symbol",{"Symbol":"ADVANCING_ISSUES"}],["declining_symbol",{"Symbol":"DECLINING_ISSUES"}],["timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.AdvanceDeclineRatio.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
            r#"{"name":"Cumulative Volume Index","inputs":[["advancing_symbol",{"Symbol":"ADVANCING_VOLUME"}],["declining_symbol",{"Symbol":"DECLINING_VOLUME"}],["timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.CumulativeVolumeIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
            r#"{"name":"52W High/Low","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Week52HighLowLevels.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[233,30,99,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Higher Interval Candles","inputs":[["auto_interval",{"Toggle":true}],["interval",{"Choice":14}],["extended_hours",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.HigherIntervalCandles.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#
        ].into_iter().map(|text| serde_json::from_str(text).unwrap()).collect();
        // An older custom source can have the same key as a newly offered exchange preset.
        let mut custom = saves
            .iter()
            .find(|save| save.name == "Cumulative Volume Index")
            .unwrap()
            .clone();
        for (id, value) in &mut custom.inputs {
            if id == "advancing_symbol" {
                *value = InputValue::Symbol("ADVANCING_VOLUME_NASDAQ".into());
            }
            if id == "declining_symbol" {
                *value = InputValue::Symbol("DECLINING_VOLUME_NASDAQ".into());
            }
        }
        saves.push(custom);
        let bar =
            |time: &str, close| Bar::new(time.parse().unwrap(), close, close, close, close, 1.0);
        let chart = [
            bar("2024-12-31T00:00:00Z", 100.0),
            bar("2025-01-01T10:00:00Z", 110.0),
            bar("2025-03-01T00:00:00Z", 121.0),
        ];
        let advancing = [bar("2024-12-31T00:00:00Z", 10.0)];
        let declining = [
            bar("2024-12-31T00:00:00Z", 4.0),
            bar("2025-01-01T00:00:00Z", 7.0),
        ];
        let mut failures = Vec::new();
        for saved in saves {
            let restored = vec![saved.create().unwrap()];
            #[cfg(feature = "widget")]
            let restored = {
                let mut restored = restored;
                let mut host = crate::widget::Chart::new(crate::model::BarData::new());
                let set = crate::studies::StudyTemplateSet {
                    studies: vec![saved.clone()],
                    ..Default::default()
                };
                let ids = host.apply_study_template_set(&set).unwrap();
                restored.push(host.indicator_mut(ids[0]).unwrap().clone_box());
                restored
            };
            for initial in restored {
                let again = StudyTemplate::from_study(initial.as_ref())
                    .create()
                    .unwrap();
                for mut study in [initial, again] {
                    let mut expected = saved.settings.clone();
                    if saved.name == "Higher Interval Candles" {
                        expected.plot_variants = vec![
                            vec![crate::studies::PlotVariant::new(
                                "Fill",
                                Color32::from_rgba_premultiplied(0, 45, 41, 77),
                            )],
                            vec![crate::studies::PlotVariant::new(
                                "Fill",
                                Color32::from_rgba_premultiplied(74, 20, 16, 77),
                            )],
                        ];
                    }
                    assert_eq!(study.settings(), expected, "{} styles", saved.name);
                    assert_eq!(Some(study.scale()), saved.scale);
                    study.set_timeframe(Timeframe::Day1);
                    study.set_bar_clock(&BarClock::new(Timeframe::Day1));
                    match saved.name.as_str() {
                        "Performance" => {
                            study.set_chart_symbol("EURUSD");
                            study.calculate(&chart);
                            let table = study.table().unwrap();
                            if table.title != "Performance"
                                || table.columns[0] != "Symbol"
                                || table.omit_plus_sign
                                || !table.heading_colors.is_empty()
                                || table.rows[0][0] != StudyCell::Text("EURUSD".into())
                                || !table.cell_tooltips[0][0].is_empty()
                            {
                                failures.push("Performance presentation".to_owned());
                            }
                            if study.values().value(4, 2) != Some(10.0) {
                                failures.push("Performance saved YTD".into());
                            }
                            let days: Vec<_> = (0..517)
                                .map(|day| {
                                    Bar::new(
                                        "2023-01-01T00:00:00Z"
                                            .parse::<chrono::DateTime<chrono::Utc>>()
                                            .unwrap()
                                            + chrono::Duration::days(day),
                                        100.0,
                                        100.0,
                                        100.0,
                                        100.0,
                                        1.0,
                                    )
                                })
                                .collect();
                            study.calculate(&days);
                            if study.table().unwrap().cell_tooltips[0][2] != "30 Apr 2024" {
                                failures.push("Performance saved month".into());
                            }
                        }
                        "Advance/Decline Line"
                        | "Advance/Decline Ratio"
                        | "Cumulative Volume Index" => {
                            let inputs = study
                                .inputs()
                                .into_iter()
                                .map(|input| (input.id, input.value))
                                .collect::<Vec<_>>();
                            let settings = study.settings();
                            study.apply_settings(&inputs, settings).unwrap();
                            let requests = study.data_requests();
                            for (request, id) in requests
                                .iter()
                                .zip(["advancing_symbol", "declining_symbol"])
                            {
                                let expected =
                                    saved.inputs.iter().find(|(saved, _)| saved == id).unwrap();
                                if InputValue::Symbol(request.symbol.clone()) != expected.1 {
                                    failures.push(format!(
                                        "{} saved {id}: {}",
                                        saved.name, request.symbol
                                    ));
                                }
                            }
                            if requests.len() != 2 {
                                failures.push(format!("{} requests", saved.name));
                            }
                            let sources: Vec<_> = requests
                                .into_iter()
                                .zip([&advancing[..], &declining[..]])
                                .map(|(request, bars)| StudyData {
                                    request,
                                    bars,
                                    clock: BarClock::new(Timeframe::Day1),
                                    instrument: None,
                                    timeframe: Timeframe::Day1,
                                    chart: None,
                                })
                                .collect();
                            study.update_data(&chart, 0, &sources);
                            let first = if saved.name == "Advance/Decline Ratio" {
                                2.5
                            } else {
                                6.0
                            };
                            if study.values().value(0, 0) != Some(first)
                                || study.values().value(0, 1).is_some()
                            {
                                failures.push(format!("{} values", saved.name));
                            }
                        }
                        "Higher Interval Candles" => {
                            study.set_timeframe("7s".parse().unwrap());
                            let bars = [
                                bar("2024-03-08T01:59:42Z", 10.0),
                                bar("2024-03-08T01:59:56Z", 11.0),
                                bar("2024-03-08T02:00:03Z", 12.0),
                                bar("2024-03-08T02:00:10Z", 13.0),
                            ];
                            study.calculate(&bars);
                            if study.candles().len() != 1
                                || study.candles()[0].bars != (0..4)
                                || study.candles()[0].bar.close != 13.0
                            {
                                failures.push("Higher Interval Candles grouping".into());
                            }
                        }
                        "52W High/Low" => {
                            let bars = [
                                Bar::new(
                                    "2024-01-01T00:00:00Z".parse().unwrap(),
                                    10.0,
                                    20.0,
                                    5.0,
                                    12.0,
                                    1.0,
                                ),
                                Bar::new(
                                    "2024-12-30T00:00:00Z".parse().unwrap(),
                                    11.0,
                                    15.0,
                                    8.0,
                                    14.0,
                                    1.0,
                                ),
                            ];
                            study.calculate(&bars);
                            assert_eq!(study.values().value(0, 1), Some(20.0));
                            assert_eq!(study.values().value(1, 1), Some(5.0));
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join(", "));
    }

    /// Missing permissions inherit the study's declaration; explicit permissions survive saves.
    #[test]
    fn legacy_settings_keep_a_read_only_host_study() {
        #[derive(Clone, Default)]
        struct Locked(crate::studies::IndicatorValues);
        impl Indicator for Locked {
            fn name(&self) -> &str {
                "Locked"
            }
            fn user_edit_enabled(&self) -> bool {
                false
            }
            fn calculate(&mut self, _: &[Bar]) {}
            fn values(&self) -> &crate::studies::IndicatorValues {
                &self.0
            }
            fn colors(&self) -> Vec<Color32> {
                vec![Color32::RED]
            }
            fn set_colors(&mut self, _: Vec<Color32>) {}
            fn set_visible(&mut self, _: bool) {}
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(self.clone())
            }
        }
        let mut factory = IndicatorFactory::new();
        factory.register("Locked", || Box::<Locked>::default());
        for (name, declared) in [("Locked", false), ("SMA", true)] {
            for saved in [None, Some(true), Some(false)] {
                let study = factory.create(name).unwrap();
                let mut json =
                    serde_json::to_value(StudyTemplate::from_study(study.as_ref())).unwrap();
                if let Some(enabled) = saved {
                    json["settings"]["user_edit_enabled"] = enabled.into();
                } else {
                    json["settings"]
                        .as_object_mut()
                        .unwrap()
                        .remove("user_edit_enabled");
                }
                let template: StudyTemplate = serde_json::from_value(json).unwrap();
                let restored = template.create_with(&factory).unwrap();
                let expected = saved.unwrap_or(declared);
                assert_eq!(restored.user_edit_enabled(), expected, "{name} {saved:?}");
                let captured = StudyTemplate::from_study(restored.as_ref());
                let json = serde_json::to_value(&captured).unwrap();
                assert_eq!(json["settings"]["user_edit_enabled"], expected);
                assert_eq!(
                    captured.create_with(&factory).unwrap().user_edit_enabled(),
                    expected
                );
            }
        }
    }

    /// A study the chart wraps saves the switch its own `user_visible` reports, not whether its
    /// other rule hides it.
    #[test]
    fn templates_save_the_user_switch_of_a_wrapped_study() {
        #[derive(Clone, Default)]
        struct Muted(crate::studies::IndicatorValues);
        impl Indicator for Muted {
            fn name(&self) -> &str {
                "Muted"
            }
            fn calculate(&mut self, _: &[Bar]) {}
            fn values(&self) -> &crate::studies::IndicatorValues {
                &self.0
            }
            fn colors(&self) -> Vec<Color32> {
                vec![Color32::RED]
            }
            fn set_colors(&mut self, _: Vec<Color32>) {}
            fn is_visible(&self) -> bool {
                false
            }
            fn set_visible(&mut self, _: bool) {}
            fn user_visible(&self) -> bool {
                true
            }
            fn clone_box(&self) -> Box<dyn Indicator> {
                Box::new(self.clone())
            }
        }
        let study = ConfiguredStudy::new(Box::new(Muted::default()));
        assert!(StudyTemplate::from_study(&study).visible);
    }

    /// What a chart shows of a calculated study: its name, values, line names, crossing
    /// markers, line styles, value scale and drawings, as text.
    fn shown(study: &dyn Indicator) -> String {
        let styles: Vec<_> = (0..study.line_count())
            .map(|line| study.line_style(line))
            .collect();
        #[cfg(feature = "drawings")]
        let drawings = format!("{:?}", study.drawings());
        #[cfg(not(feature = "drawings"))]
        let drawings = "";
        format!(
            "{} {:?} {:?} {:?} {:?} {:?} {drawings}",
            study.name(),
            study.values(),
            study.line_names(),
            study.markers(),
            styles,
            study.scale(),
        )
    }

    /// Omitted pairing inputs keep saved geometry and styles through templates and layouts.
    #[cfg(feature = "drawings")]
    #[test]
    fn saved_auto_trend_lines_keep_their_pairing_rule() {
        use InputValue::Toggle;
        // Captured on origin/main with edited Support and Resistance styles.
        const SAVED: &str = r#"{"name":"Auto Trend Line","inputs":[["bars_to_breakout",{"Length":3}],["line_size",{"Choice":0}],["show_pivots",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoTrendLines.html","plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Dashed","plot_type":"TriangleUp","visible":true},{"color":[210,80,40,255],"width":3.0,"pattern":"Dotted","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let turns = [
            (0, 110.0),
            (20, 100.0),
            (30, 106.0),
            (40, 102.0),
            (50, 110.0),
            (60, 104.0),
            (80, 112.0),
            (100, 112.0),
        ];
        let bars: Vec<_> = (0..=100)
            .map(|k| {
                let pair = turns.windows(2).find(|p| k <= p[1].0).unwrap();
                let (a, b) = (pair[0], pair[1]);
                let p = a.1 + (b.1 - a.1) * (k - a.0) as f64 / (b.0 - a.0) as f64;
                Bar::new(
                    Utc.timestamp_opt(k * 60, 0).unwrap(),
                    p,
                    p + 1.0,
                    p - 1.0,
                    p,
                    1.0,
                )
            })
            .collect();
        let check = |study: &mut dyn Indicator, all: bool, pivots: bool| {
            study.calculate(&bars);
            let lines: Vec<_> = study
                .drawings()
                .iter()
                .enumerate()
                .filter(|(i, _)| study.drawing_plot(*i) == Some(0))
                .map(|(_, d)| {
                    (
                        d.chart_points[0].bar_idx,
                        d.chart_points[0].price,
                        d.chart_points[1].bar_idx,
                        d.chart_points[1].price,
                        d.extend_right,
                    )
                })
                .collect();
            let expected = if all {
                vec![(20.0, 99.0, 60.0, 103.0, true)]
            } else {
                vec![
                    (20.0, 99.0, 40.0, 101.0, false),
                    (40.0, 101.0, 60.0, 103.0, true),
                ]
            };
            assert_eq!(lines, expected);
            for k in 0..bars.len() {
                let mark = if !pivots {
                    None
                } else {
                    match k {
                        20 => Some(99.0),
                        40 if !all => Some(101.0),
                        60 => Some(103.0),
                        _ => None,
                    }
                };
                assert_eq!(
                    study.values().value(0, k).filter(|p| p.is_finite()),
                    mark,
                    "mark {k}"
                );
            }
        };
        let mut fresh = IndicatorFactory::new().create("Auto Trend Line").unwrap();
        check(fresh.as_mut(), true, false);
        for (inputs, all, pivots) in [
            (None, false, true),
            (Some(r#"[]"#), false, false),
            (
                Some(
                    r#"[["bars_to_breakout",{"Length":3}],["line_size",{"Choice":0}],["show_pivots",{"Toggle":true}],["all_pivot_pairs",{"Toggle":false}]]"#,
                ),
                false,
                true,
            ),
            (
                Some(
                    r#"[["bars_to_breakout",{"Length":3}],["line_size",{"Choice":0}],["show_pivots",{"Toggle":true}],["all_pivot_pairs",{"Toggle":true}]]"#,
                ),
                true,
                true,
            ),
        ] {
            let mut saved: StudyTemplate = serde_json::from_str(SAVED).unwrap();
            if let Some(inputs) = inputs {
                saved.inputs = serde_json::from_str(inputs).unwrap();
            }
            let mut restored = saved.create().unwrap();
            for _ in 0..2 {
                assert_eq!(restored.settings(), saved.settings);
                check(restored.as_mut(), all, pivots);
                let captured = StudyTemplate::from_study(restored.as_ref());
                assert_eq!(
                    captured
                        .inputs
                        .iter()
                        .find(|(id, _)| id == "all_pivot_pairs")
                        .unwrap()
                        .1,
                    Toggle(all)
                );
                restored = captured.create().unwrap();
            }
            let declared = crate::studies::AutoTrendLines::new().inputs();
            if saved.inputs.iter().all(|(id, _)| id != "all_pivot_pairs") {
                let identity = saved.upgraded("Auto Trend Line", &declared, false).unwrap();
                assert!(
                    identity
                        .inputs
                        .contains(&("all_pivot_pairs".into(), Toggle(false)))
                );
                assert!(
                    identity
                        .upgraded("Auto Trend Line", &declared, false)
                        .is_none()
                );
            } else {
                assert!(
                    saved
                        .upgraded("Auto Trend Line", &declared, false)
                        .is_none()
                );
            }
            #[cfg(feature = "ui")]
            {
                // This envelope was captured before All pivot pairs existed.
                let mut snapshot: crate::widget::ChartSnapshot =
                    serde_json::from_str(r#"{"main_scale":"Right","symbol":"","interval":null,"extended_hours":false,"overnight_hours":false,"chart_type":"Candles","chart_type_params":{"footprint_modes":["Ladder"],"footprint_profile":false,"footprint_color_by":"VolumeSteps","footprint_intensity":"Bar","footprint_colors":[null,null,null,null],"footprint_imbalance_colors":[null,null],"footprint_step_colors":[[null,null,null,null],[null,null,null,null]],"footprint_row_ticks":0,"footprint_row_atr":false,"footprint_row_atr_length":14,"footprint_auto_row_height":16.0,"footprint_min_text_height":12.0,"footprint_imbalance":true,"footprint_poc":true,"footprint_value_area":0.7,"footprint_imbalance_ratio":3.0,"footprint_imbalance_min_volume":0.0,"footprint_diagonal":true,"footprint_stacked_imbalances":false,"footprint_stack":3,"footprint_zones_until_broken":false,"footprint_naked_poc":false,"footprint_delta_poc":false,"footprint_unfinished_auctions":false,"footprint_cluster_share":null,"footprint_single_print_max":null,"footprint_delta_percent":null,"footprint_ratio":null,"footprint_extend_bars":null,"footprint_extreme_ratio":false,"footprint_pullback":false,"footprint_abbreviate":true,"footprint_show_zero":true,"footprint_font_size":[10.0,10.0],"footprint_info_box":true,"footprint_statistics":false,"footprint_statistics_rows":["Volume","Delta","DeltaPercent"],"footprint_session_cumulative_delta":false,"profile":{"session":"Chart","rows":{"Count":24},"mode":"BidAsk","developing_poc":false,"developing_value_area":false,"extend_poc":false,"extend_vah":false,"extend_val":false,"nodes":null,"value_area":0.7,"value_area_guides":false,"poc":true,"poc_color":null,"value_area_high":true,"value_area_high_color":null,"value_area_low":true,"value_area_low_color":null,"up_volume_color":null,"down_volume_color":null,"value_area_up_color":null,"value_area_down_color":null,"right_aligned":false,"width":1.0,"values":false,"values_color":null,"session_box":true,"session_box_color":null},"styles":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_gradient":false,"line_gradient_start":[41,98,255,255],"line_gradient_end":[156,39,176,255],"step_line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_with_markers":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":3.0,"area":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"top_fill":[18,44,115,115],"bottom_fill":[0,0,0,0],"relative_gradient":true,"invert_filled_area":false},"baseline":{"above":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"below":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"above_fill":[2,43,36,71],"below_fill":[67,15,19,71],"above_fill_at_base":[0,8,7,13],"below_fill_at_base":[12,3,4,13]},"line_price_source":null,"step_line_price_source":null,"line_with_markers_price_source":null,"area_price_source":null,"baseline_price_source":null,"hlc_area":{"high_line_visible":true,"high_line":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"low_line_visible":true,"low_line":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"close_line":{"color":[134,137,147,255],"width":2.0,"style":"Solid","line_type":"Simple"},"high_to_close_fill_visible":true,"high_to_close_fill":[2,31,26,51],"close_to_low_fill_visible":true,"close_to_low_fill":[48,11,14,51]},"candles":{"body_visible":true,"wick_visible":true,"color_by_previous_close":false},"hollow":{"body_visible":true,"border_visible":true,"wick_visible":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"volume_candles":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"heikin":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255],"real_price_only":false},"bars":{"open_visible":true,"thin_bars":true,"color_by_previous_close":false},"columns":{"price_source":"Close","color_by_previous_close":true,"up_color":[4,77,65,128],"down_color":[121,27,35,128]},"high_low":{"bar_color":[41,98,255,255],"labels_visible":true,"label_color":[64,254,0,128],"label_font_size":7.0},"renko":{"border_visible":true,"border_up":null,"border_down":null,"wick_up":null,"wick_down":null},"line_break":{"border_visible":true,"border_up":null,"border_down":null},"kagi":{"thick_width":2.5,"thin_width":1.5,"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"point_figure":{"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"range":{"thin_bars":true,"blocks":false,"phantom_bars":false,"legacy_gap_bars":false,"up_color":[8,153,129,255],"down_color":[242,54,69,255],"forming_up":[169,220,195,255],"forming_down":[245,166,174,255]},"tpo_line":{"color":[64,254,0,128],"width":1.0,"style":"Solid","line_type":"Simple"},"tpo_price_source":"Close","crosshair_marker_radius":0.0,"crosshair_marker_fill":null,"crosshair_marker_border_color":null,"crosshair_marker_border_width":2.0,"last_price_animation":"Disabled"},"renko_size_method":"Fixed","kagi_size_method":"Fixed","range_size_method":"Fixed","pnf_size_method":"Fixed","renko_source":"Close","kagi_source":"Close","line_break_source":"Close","pnf_source":"HighLow","renko_wicks":false,"renko_brick_size":1.0,"kagi_reversal":1.0,"range_size":1.0,"pnf_box_size":1.0,"pnf_reversal":3,"line_break_count":3,"pnf_one_step_back":false,"renko_real_price":true,"kagi_real_price":true,"line_break_real_price":true,"pnf_real_price":true,"baseline":{"PercentOfPane":50.0},"columns_base":null,"tpo_period_minutes":30,"tpo_initial_balance_minutes":60,"tpo_initial_balance_periods":0,"tpo_poor_highs_lows":false,"tpo_poor_high":false,"tpo_poor_low":false,"tpo_extend_poor":false,"tpo_extend_poc":false,"tpo_extend_vah":false,"tpo_extend_val":false,"tpo_extend_single_prints":false,"tpo_initial_balance_extensions":false,"tpo_row_ticks":0,"tpo_auto_rows_nearest":false,"tpo_value_area":70.0,"tpo_split_sessions":false,"tpo_session":"Chart","tpo_single_prints":false,"tpo_midpoint":false,"tpo_letters":true,"tpo_blocks":true,"tpo_statistics":false,"tpo_statistics_rows":{"high_low_range":false,"poc":true,"value_area_high":true,"value_area_low":true,"value_area_range":false,"initial_balance_high":false,"initial_balance_low":false,"initial_balance_range":true,"tpos_above":true,"tpos_below":true,"total_tpos":false,"total_volume":false,"rotation_factor":true,"range_extension":true},"tpo_colored_blocks":true,"tpo_block_colors":[[214,56,100,255],[90,197,97,255],[84,185,209,255],[93,36,245,255]],"tpo_block_color":[189,189,189,255],"tpo_outside_value_area_opacity":45,"tpo_profile_period":"Session","tpo_profile_periods":1,"tpo_split_periods":false,"tpo_initial_balance":true,"tpo_labels":{"poc":true,"value_area_high":true,"value_area_low":true,"midpoint":true,"initial_balance_high":false,"initial_balance_low":false,"opening_price":false,"closing_price":false,"poor_high":false,"poor_low":false,"single_prints":false,"prices":false},"tpo_level_tags":false,"tpo_poc":true,"tpo_value_area_levels":true,"tpo_open_price":true,"tpo_close_price":false,"tpo_volume_profile":false,"tpo_volume":{"poc":false,"poc_color":null,"poc_style":"Solid","value_area_high":false,"value_area_high_color":null,"value_area_high_style":"Solid","value_area_low":false,"value_area_low_color":null,"value_area_low_style":"Solid","values":false,"values_color":null,"color":null,"value_area_color":null,"left":false,"tpo_value_area_rows":false},"tpo_composites":[],"tpo_splits":[]},"main_series_visible":true,"main_series_alerts":{"visible":true,"labels":true},"settings":{"chart_type":"Candles","chart_type_params":{"footprint_modes":["Ladder"],"footprint_profile":false,"footprint_color_by":"VolumeSteps","footprint_intensity":"Bar","footprint_colors":[null,null,null,null],"footprint_imbalance_colors":[null,null],"footprint_step_colors":[[null,null,null,null],[null,null,null,null]],"footprint_row_ticks":0,"footprint_row_atr":false,"footprint_row_atr_length":14,"footprint_auto_row_height":16.0,"footprint_min_text_height":12.0,"footprint_imbalance":true,"footprint_poc":true,"footprint_value_area":0.7,"footprint_imbalance_ratio":3.0,"footprint_imbalance_min_volume":0.0,"footprint_diagonal":true,"footprint_stacked_imbalances":false,"footprint_stack":3,"footprint_zones_until_broken":false,"footprint_naked_poc":false,"footprint_delta_poc":false,"footprint_unfinished_auctions":false,"footprint_cluster_share":null,"footprint_single_print_max":null,"footprint_delta_percent":null,"footprint_ratio":null,"footprint_extend_bars":null,"footprint_extreme_ratio":false,"footprint_pullback":false,"footprint_abbreviate":true,"footprint_show_zero":true,"footprint_font_size":[10.0,10.0],"footprint_info_box":true,"footprint_statistics":false,"footprint_statistics_rows":["Volume","Delta","DeltaPercent"],"footprint_session_cumulative_delta":false,"profile":{"session":"Chart","rows":{"Count":24},"mode":"BidAsk","developing_poc":false,"developing_value_area":false,"extend_poc":false,"extend_vah":false,"extend_val":false,"nodes":null,"value_area":0.7,"value_area_guides":false,"poc":true,"poc_color":null,"value_area_high":true,"value_area_high_color":null,"value_area_low":true,"value_area_low_color":null,"up_volume_color":null,"down_volume_color":null,"value_area_up_color":null,"value_area_down_color":null,"right_aligned":false,"width":1.0,"values":false,"values_color":null,"session_box":true,"session_box_color":null},"styles":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_gradient":false,"line_gradient_start":[41,98,255,255],"line_gradient_end":[156,39,176,255],"step_line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_with_markers":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":3.0,"area":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"top_fill":[18,44,115,115],"bottom_fill":[0,0,0,0],"relative_gradient":true,"invert_filled_area":false},"baseline":{"above":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"below":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"above_fill":[2,43,36,71],"below_fill":[67,15,19,71],"above_fill_at_base":[0,8,7,13],"below_fill_at_base":[12,3,4,13]},"line_price_source":null,"step_line_price_source":null,"line_with_markers_price_source":null,"area_price_source":null,"baseline_price_source":null,"hlc_area":{"high_line_visible":true,"high_line":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"low_line_visible":true,"low_line":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"close_line":{"color":[134,137,147,255],"width":2.0,"style":"Solid","line_type":"Simple"},"high_to_close_fill_visible":true,"high_to_close_fill":[2,31,26,51],"close_to_low_fill_visible":true,"close_to_low_fill":[48,11,14,51]},"candles":{"body_visible":true,"wick_visible":true,"color_by_previous_close":false},"hollow":{"body_visible":true,"border_visible":true,"wick_visible":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"volume_candles":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"heikin":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255],"real_price_only":false},"bars":{"open_visible":true,"thin_bars":true,"color_by_previous_close":false},"columns":{"price_source":"Close","color_by_previous_close":true,"up_color":[4,77,65,128],"down_color":[121,27,35,128]},"high_low":{"bar_color":[41,98,255,255],"labels_visible":true,"label_color":[64,254,0,128],"label_font_size":7.0},"renko":{"border_visible":true,"border_up":null,"border_down":null,"wick_up":null,"wick_down":null},"line_break":{"border_visible":true,"border_up":null,"border_down":null},"kagi":{"thick_width":2.5,"thin_width":1.5,"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"point_figure":{"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"range":{"thin_bars":true,"blocks":false,"phantom_bars":false,"legacy_gap_bars":false,"up_color":[8,153,129,255],"down_color":[242,54,69,255],"forming_up":[169,220,195,255],"forming_down":[245,166,174,255]},"tpo_line":{"color":[64,254,0,128],"width":1.0,"style":"Solid","line_type":"Simple"},"tpo_price_source":"Close","crosshair_marker_radius":0.0,"crosshair_marker_fill":null,"crosshair_marker_border_color":null,"crosshair_marker_border_width":2.0,"last_price_animation":"Disabled"},"renko_size_method":"Fixed","kagi_size_method":"Fixed","range_size_method":"Fixed","pnf_size_method":"Fixed","renko_source":"Close","kagi_source":"Close","line_break_source":"Close","pnf_source":"HighLow","renko_wicks":false,"renko_brick_size":1.0,"kagi_reversal":1.0,"range_size":1.0,"pnf_box_size":1.0,"pnf_reversal":3,"line_break_count":3,"pnf_one_step_back":false,"renko_real_price":true,"kagi_real_price":true,"line_break_real_price":true,"pnf_real_price":true,"baseline":{"PercentOfPane":50.0},"columns_base":null,"tpo_period_minutes":30,"tpo_initial_balance_minutes":60,"tpo_initial_balance_periods":0,"tpo_poor_highs_lows":false,"tpo_poor_high":false,"tpo_poor_low":false,"tpo_extend_poor":false,"tpo_extend_poc":false,"tpo_extend_vah":false,"tpo_extend_val":false,"tpo_extend_single_prints":false,"tpo_initial_balance_extensions":false,"tpo_row_ticks":0,"tpo_auto_rows_nearest":false,"tpo_value_area":70.0,"tpo_split_sessions":false,"tpo_session":"Chart","tpo_single_prints":false,"tpo_midpoint":false,"tpo_letters":true,"tpo_blocks":true,"tpo_statistics":false,"tpo_statistics_rows":{"high_low_range":false,"poc":true,"value_area_high":true,"value_area_low":true,"value_area_range":false,"initial_balance_high":false,"initial_balance_low":false,"initial_balance_range":true,"tpos_above":true,"tpos_below":true,"total_tpos":false,"total_volume":false,"rotation_factor":true,"range_extension":true},"tpo_colored_blocks":true,"tpo_block_colors":[[214,56,100,255],[90,197,97,255],[84,185,209,255],[93,36,245,255]],"tpo_block_color":[189,189,189,255],"tpo_outside_value_area_opacity":45,"tpo_profile_period":"Session","tpo_profile_periods":1,"tpo_split_periods":false,"tpo_initial_balance":true,"tpo_labels":{"poc":true,"value_area_high":true,"value_area_low":true,"midpoint":true,"initial_balance_high":false,"initial_balance_low":false,"opening_price":false,"closing_price":false,"poor_high":false,"poor_low":false,"single_prints":false,"prices":false},"tpo_level_tags":false,"tpo_poc":true,"tpo_value_area_levels":true,"tpo_open_price":true,"tpo_close_price":false,"tpo_volume_profile":false,"tpo_volume":{"poc":false,"poc_color":null,"poc_style":"Solid","value_area_high":false,"value_area_high_color":null,"value_area_high_style":"Solid","value_area_low":false,"value_area_low_color":null,"value_area_low_style":"Solid","values":false,"values_color":null,"color":null,"value_area_color":null,"left":false,"tpo_value_area_rows":false},"tpo_composites":[],"tpo_splits":[]},"price_source":"Close","candle_colors":{"color_by_previous_close":false,"show_body":true,"show_border":false,"show_wick":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"precision":"Default","timezone":"UTC","show_price_targets":false,"price_target_positive_color":[64,254,0,128],"price_target_negative_color":[64,254,0,128],"adjust_for_dividends":false,"session_background":{"show_extended_hours":true,"extended_hours_color":[64,254,0,128],"premarket_color":[20,12,0,20],"postmarket_color":[3,8,20,20],"shade_premarket":true,"shade_postmarket":true,"shade_overnight":true,"overnight_hours_color":[17,0,20,20]},"back_adjust_futures":false,"settlement_as_close":true,"order_flow":{"show_heatmap":false,"heatmap":{"brightness":1.0,"lower_cutoff":0.0,"full_intensity_size":null},"heatmap_retention":null,"show_order_book":false,"order_book":{"filter":{"min_size":0.0,"min_age":null,"max_age":null,"exclude_participants":[]},"profile":"Total","quantity_unit":null,"tiers":null,"tier_colors":null},"show_volume_bubbles":false,"volume_bubbles":{"min_diameter":4.0,"max_diameter":40.0,"opacity":128,"buy_color":[8,153,129,255],"sell_color":[242,54,69,255],"neutral_color":[150,150,150,255],"color_by":"Side","scaling_mode":"Area","clamp_std_devs":null,"show_border":false,"border_color":[100,100,100,100],"min_size_filter":null,"grouping":"Ungrouped","shaded":true}},"status_line":{"show_logo":true,"show_symbol":true,"title_as_description":true,"show_market_status":true,"show_quote_boxes":true,"quote_panel":false,"show_indicator_titles":true,"show_indicator_inputs":true,"show_indicator_values":true,"show_ohlc":true,"show_change":true,"show_change_percent":true,"show_volume":false,"show_last_day_change":false,"compact_legend":true,"compact_legend_day_change":true,"show_indicator_background":true,"indicator_background_opacity":60},"scales_and_lines":{"axis_layout":{"side":null,"hide_unused":true},"show_currency":true,"show_unit":true,"currency_unit_on_hover":true,"show_scale_mode_buttons":true,"show_plus_button":true,"allow_label_overlap":false,"lock_price_to_bar_ratio":false,"price_to_bar_ratio":1.0,"symbol_price_color":null,"price_line_width":1.0,"price_line_style":"Dashed","show_last_price_change":false,"show_study_values":true,"study_value_color":null,"show_symbol_name":false,"show_study_names":false,"show_extended_session_price":true,"extended_session_price_color":[251,142,1,255],"auto_scale":true,"log_scale":false,"percentage_scale":false,"indexed_to_100":false,"invert_scale":false,"price_scale_left":false,"show_last_price_label":true,"show_prev_close_label":false,"show_price_line":true,"price_line_source":"LastBar","thousands_sep":"Comma","date_format":"Default","use_24_hour":true,"weekday_names":"Default","keep_left_edge_on_interval_change":false,"show_countdown":true,"show_bid_ask":false,"show_bid_ask_lines":null,"show_high_low":false,"show_high_low_lines":null,"show_prev_close":false,"prev_close_line":{"color":null,"width":1.0,"style":"Dotted"}},"chart_basic_styles":{"background_type":"Solid","background_color":[0,0,0,255],"background_gradient_top":[0,0,0,255],"background_gradient_bottom":[0,0,0,255]},"grid_lines":{"mode":"Both","horizontal_color":[34,34,34,255],"vertical_color":[34,34,34,255]},"crosshair":{"color":[64,254,0,128],"line_width":1.0,"line_style":"Dashed"},"crosshair_lines":{"vertical_line":true,"horizontal_line":true,"time_label":true,"price_label":true},"conflation":{"Threshold":1.0},"watermark":{"mode":"ReplayMode","color":[34,34,34,255]},"scales_appearance":{"text_color":[255,255,255,255],"font_size":12,"font_family":"Proportional","lines_color":[0,0,0,0]},"btns":{"navigation":"VisibleOnMouseOver","pane":"VisibleOnMouseOver"},"margins":{"top_percent":10.0,"bottom_percent":8.0,"right_bars":2.5},"trading":{"instant_orders":false,"compact_ticket":false,"undocked_ticket":false,"bid_ask_labels":false,"play_execution_sound":false,"execution_sound":"","execution_sound_volume":1.0,"notifications":"All","show_positions":true,"position_pnl":true,"position_pnl_unit":"Money","reverse_button":true,"extend_lines":true,"label_alignment":"Right","separate_labels":false,"include_in_image":false,"show_orders":true,"bracket_pnl":true,"bracket_pnl_unit":"Money","show_executions":true,"show_execution_labels":true,"show_execution_prices":false},"alerts":{"sound":"","sound_volume":1.0,"show_alerts":true,"show_alert_labels":true,"alert_color":[255,152,0,255],"show_active_only":true,"notification_seconds":20,"close_toasts":true,"desktop_notifications":false},"events":{"show_dividends":true,"show_splits":true,"show_earnings":false,"show_earnings_breaks":false,"show_economic_events":false,"show_news":true,"show_news_notifications":false,"show_ideas":true},"show_session_breaks":false},"config":null,"palette":null,"options":null,"price_scale":null,"maximized":null,"studies":[{"id":2,"study":{"name":"Auto Trend Line","inputs":[["bars_to_breakout",{"Length":3}],["line_size",{"Choice":0}],["show_pivots",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoTrendLines.html","plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Dashed","plot_type":"TriangleUp","visible":true},{"color":[210,80,40,255],"width":3.0,"pattern":"Dotted","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"},"caption":"","autoscale":true,"pane":0}],"series":[],"main_annotations":{"markers":[],"options":{"auto_scale":true,"z_order":"Normal"},"price_lines":[]},"panes":[{"main":true,"stretch":3.0,"collapsed":null,"preserve":false,"members":[0,2],"scale":null,"scales":[],"axes":{"side":null,"hide_unused":true}}],"bar_spacing":7.7198067,"right_offset":2.5,"drawings":{"drawings":[],"metadata":{"app_version":null,"created_at":1796295681227,"modified_at":1796295681227},"saved_by":12833647172116278394,"symbol":"","timeframe":null,"version":11},"saved_by":12833647172116278394}"#).unwrap();
                snapshot.studies[0].study = saved.clone();
                let mut chart = crate::widget::Chart::new(crate::model::BarData::new());
                chart
                    .restore_with(&snapshot, &IndicatorFactory::new())
                    .unwrap();
                assert_eq!(chart.indicators().count(), 1);
                let id = chart.indicators().next().unwrap().0;
                let study = chart.indicator_mut(id).unwrap();
                assert_eq!(study.settings(), saved.settings);
                check(study, all, pivots);
            }
        }
        let mut alias: StudyTemplate = serde_json::from_str(SAVED).unwrap();
        alias.name = "Host trend lines".into();
        let mut host = IndicatorFactory::new();
        host.register("Host trend lines", || {
            Box::new(crate::studies::AutoTrendLines::new())
        });
        let mut restored = alias.create_with(&host).unwrap();
        check(restored.as_mut(), false, true);
        // A replacement with no pairing input is restored with its own input contract.
        host.register("Auto Trend Line", || {
            Box::new(
                crate::studies::CustomIndicator::new("Auto Trend Line", |_| Vec::new())
                    .with_line_count(2),
            )
        });
        let mut replacement: StudyTemplate = serde_json::from_str(SAVED).unwrap();
        replacement.inputs.clear();
        let restored = replacement.create_with(&host).unwrap();
        assert!(restored.inputs().iter().all(|i| i.id != "all_pivot_pairs"));
        assert!(
            replacement
                .upgraded("Auto Trend Line", &restored.inputs(), false)
                .is_none()
        );
    }

    /// A study written out as a template and read back is recreated as it was, with its
    /// builder settings and scale, also when the catalogue does not list it.
    #[test]
    fn templates_recreate_studies_with_their_settings() {
        let bars: Vec<Bar> = (0..400)
            .map(|i| {
                let c = 100.0 + 10.0 * (i as f64 / 9.0).sin();
                let time = Utc.timestamp_opt(i * 3600, 0).unwrap();
                Bar::new(time, c - 0.5, c + 1.0, c - 1.0, c, 1000.0 + i as f64)
            })
            .collect();
        let line = |kind, period| AverageLine::new(kind, period, Color32::RED);
        let hour = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let tokyo = TimezoneId::fixed_offset(9 * 3600).unwrap();
        let weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        let rows: Vec<Box<dyn Indicator>> = vec![
            // Exported studies outside the catalogue.
            Box::new(CVD::default()),
            Box::new(HL2::default()),
            Box::new(HLC3::default()),
            Box::new(EhlersFisher::default()),
            // A catalogue study whose saved copies were written while it was outside the catalogue.
            Box::new(PriceChannel::default()),
            // A catalogue study with the bars per year it is annualized over.
            Box::new(CloseToCloseVol::default().with_trading_days(365.0)),
            // Fewer averages than the ribbon that the name creates, with a crossing pair.
            Box::new(
                MACombination::new(vec![
                    line(AverageType::Simple, 5),
                    line(AverageType::Hull, 9).with_source(PriceSource::HLC3),
                    line(AverageType::Exponential, 21),
                ])
                .unwrap()
                .with_crossing_pair(2, 0)
                .unwrap(),
            ),
            // More averages than that ribbon.
            Box::new(
                MACombination::new((1..=14).map(|i| line(AverageType::Simple, 3 * i)).collect())
                    .unwrap(),
            ),
            // Settings made through builder methods.
            Box::new(TradingSessions::new().with_session(
                1,
                "Night",
                hour(1),
                hour(5),
                tokyo.clone(),
            )),
            Box::new(
                VolumeWeightedAvgPrice::new()
                    .with_time_zone(tokyo)
                    .with_session(Session::new([SessionWindow::new(
                        weekdays,
                        hour(17),
                        hour(16),
                    )])),
            ),
            Box::new(MARibbon::muted()),
        ];
        let mut studies: Vec<ConfiguredStudy> =
            rows.into_iter().map(ConfiguredStudy::new).collect();
        #[cfg(feature = "drawings")]
        studies.push(ConfiguredStudy::new({
            use crate::drawings::{FibonacciConfig, FibonacciLevel};
            use crate::studies::{AutoDrawing, AutoDrawingKind};
            let mut fibonacci = FibonacciConfig {
                reverse: true,
                show_prices: Some(false),
                show_levels: Some(true),
                levels_as_percent: false,
                labels_on_left: true,
                show_background: true,
                ..FibonacciConfig::default()
            };
            fibonacci.levels.truncate(2);
            fibonacci.levels[0].show_price = false;
            fibonacci
                .levels
                .push(FibonacciLevel::new(1.5, "150%", [10, 20, 30, 255]));
            Box::new(
                AutoDrawing::new(AutoDrawingKind::FibonacciRetracement, 2.0, 5)
                    .with_fibonacci_config(fibonacci),
            )
        }));
        let mut tpo = crate::studies::TimePriceOpportunity::default();
        // A literal save from before these controls keeps its palette, levels and boundaries.
        let legacy: StudyTemplate = serde_json::from_str(r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["row_ticks",{"Length":0}],["value_area",{"Number":70.0}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":false}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["display",{"Choice":0}],["sessions",{"Choice":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let restored = legacy.create().unwrap();
        assert_eq!(restored.settings(), legacy.settings);
        let before = crate::model::TPOConfig {
            tick_size: 0.0,
            period_minutes: 30,
            initial_balance_minutes: 60,
            initial_balance_periods: 0,
            auto_rows_nearest: false,
            value_area_pct: 0.70,
            display_mode: crate::model::TPODisplayMode::Letters,
            split_periods: false,
            color_mode: crate::model::TPOColorMode::ByPeriod,
            period_colors: [
                Color32::from_rgb(214, 56, 100),
                Color32::from_rgb(90, 197, 97),
                Color32::from_rgb(84, 185, 209),
                Color32::from_rgb(93, 36, 245),
            ],
            solid_color: Color32::from_rgb(189, 189, 189),
            letter_color: None,
            outside_value_area_opacity: 0.45,
            show_poc: true,
            poc_color: None,
            show_value_area: true,
            show_value_area_high: true,
            show_value_area_low: true,
            show_midpoint: false,
            show_initial_balance: true,
            show_initial_balance_extensions: false,
            show_poor_high: false,
            show_poor_low: false,
            extend_poor_extremes: false,
            extend_poc: false,
            extend_value_area_high: false,
            extend_value_area_low: false,
            extend_single_prints: false,
            show_single_prints: false,
            include_extreme_single_prints: true,
            join_disjoint_custom_sessions: false,
            show_statistics: false,
            statistics_rows: crate::model::TPOStatisticsRows::default(),
            show_opening_range: true,
            labels: crate::model::TPOLabels::default(),
            show_closing_price: false,
            show_volume_profile: false,
            volume_profile: crate::model::TPOVolumeProfile::saved_without_settings(),
            split_sessions: false,
            session: crate::model::ProfileSession::Chart,
            regular_hours: None,
            profile_period: crate::model::TPOProfilePeriod::Session,
            profile_periods: 1,
            custom_letters: None,
            composites: Vec::new(),
            splits: Vec::new(),
            latest_session_only: false,
            instrument_tick: None,
        };
        assert_eq!(
            format!("{:?}", restored.tpo()),
            format!("{:?}", Some(&before))
        );
        for (id, value) in [
            ("split_periods", InputValue::Toggle(true)),
            ("coloring", InputValue::Choice(1)),
            ("period_color_1", InputValue::Color(Color32::RED)),
            ("period_color_2", InputValue::Color(Color32::GREEN)),
            ("period_color_3", InputValue::Color(Color32::BLUE)),
            ("period_color_4", InputValue::Color(Color32::YELLOW)),
            ("block_color", InputValue::Color(Color32::GOLD)),
            ("outside_value_area_opacity", InputValue::Length(80)),
            ("poc", InputValue::Toggle(false)),
            ("value_area_levels", InputValue::Toggle(false)),
            ("initial_balance", InputValue::Toggle(false)),
            ("initial_balance_minutes", InputValue::Length(30)),
            ("initial_balance_extensions", InputValue::Toggle(true)),
            ("open_price", InputValue::Toggle(false)),
            ("close_price", InputValue::Toggle(true)),
            ("poor_high", InputValue::Toggle(true)),
            ("poor_low", InputValue::Toggle(true)),
            ("extend_poor", InputValue::Toggle(true)),
            ("extend_poc", InputValue::Toggle(true)),
            ("extend_vah", InputValue::Toggle(true)),
            ("extend_val", InputValue::Toggle(true)),
            ("extend_single_prints", InputValue::Toggle(true)),
            ("volume_profile", InputValue::Toggle(true)),
            ("profile_period", InputValue::Choice(2)),
            ("profile_periods", InputValue::Length(3)),
            ("value_area_high", InputValue::Toggle(false)),
            ("value_area_low", InputValue::Toggle(false)),
            ("letters_color", InputValue::Color(Color32::RED)),
            ("poc_color", InputValue::Color(Color32::GREEN)),
            ("volume_poc", InputValue::Toggle(true)),
            ("volume_poc_color", InputValue::Color(Color32::BLUE)),
            ("volume_poc_style", InputValue::Choice(1)),
            ("volume_value_area_high", InputValue::Toggle(true)),
            (
                "volume_value_area_high_color",
                InputValue::Color(Color32::KHAKI),
            ),
            ("volume_value_area_high_style", InputValue::Choice(2)),
            ("volume_value_area_low", InputValue::Toggle(true)),
            (
                "volume_value_area_low_color",
                InputValue::Color(Color32::BROWN),
            ),
            ("volume_value_area_low_style", InputValue::Choice(1)),
            ("volume_values", InputValue::Toggle(true)),
            ("volume_values_color", InputValue::Color(Color32::GRAY)),
            ("volume_profile_color", InputValue::Color(Color32::DARK_RED)),
            (
                "volume_value_area_color",
                InputValue::Color(Color32::DARK_BLUE),
            ),
            ("volume_placement", InputValue::Choice(0)),
            ("volume_tpo_value_area", InputValue::Toggle(true)),
            ("statistics_high_low_range", InputValue::Toggle(true)),
            ("statistics_poc", InputValue::Toggle(false)),
            ("statistics_value_area_high", InputValue::Toggle(false)),
            ("statistics_value_area_low", InputValue::Toggle(true)),
            ("statistics_value_area_range", InputValue::Toggle(true)),
            ("statistics_initial_balance_high", InputValue::Toggle(true)),
            ("statistics_initial_balance_low", InputValue::Toggle(true)),
            (
                "statistics_initial_balance_range",
                InputValue::Toggle(false),
            ),
            ("statistics_tpos_above", InputValue::Toggle(true)),
            ("statistics_tpos_below", InputValue::Toggle(false)),
            ("statistics_total_tpos", InputValue::Toggle(true)),
            ("statistics_total_volume", InputValue::Toggle(true)),
            ("statistics_rotation_factor", InputValue::Toggle(false)),
            ("statistics_range_extension", InputValue::Toggle(false)),
            // Merges and splits follow the period, row size and profile period they were made for.
            (
                "composites",
                InputValue::Text("30,0,2,3|1970-01-01T00:00:00Z/1970-01-02T00:00:00Z".into()),
            ),
            (
                "splits",
                InputValue::Text("30,0,2,3|1970-01-02T01:00:00Z".into()),
            ),
        ] {
            tpo.set_input(id, value.clone()).unwrap();
            assert_eq!(
                tpo.inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .unwrap()
                    .value,
                value,
                "{id}"
            );
        }
        studies.push(ConfiguredStudy::new(Box::new(tpo)));

        // A two-week study saved before edit lists recorded the profile period keeps them.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":60}],["profile_period",{"Choice":1}],["profile_periods",{"Length":2}],["row_ticks",{"Length":0}],["value_area",{"Number":70.0}],["hours",{"Choice":0}],["session_start",{"TimeOfDay":"00:00"}],["session_end",{"TimeOfDay":"00:00"}],["session_zone",{"TimeZone":""}],["custom_sessions",{"Choice":0}],["session_2_start",{"TimeOfDay":"00:00"}],["session_2_end",{"TimeOfDay":"00:00"}],["session_2_zone",{"TimeZone":""}],["session_3_start",{"TimeOfDay":"00:00"}],["session_3_end",{"TimeOfDay":"00:00"}],["session_3_zone",{"TimeZone":""}],["session_4_start",{"TimeOfDay":"00:00"}],["session_4_end",{"TimeOfDay":"00:00"}],["session_4_zone",{"TimeZone":""}],["session_5_start",{"TimeOfDay":"00:00"}],["session_5_end",{"TimeOfDay":"00:00"}],["session_5_zone",{"TimeZone":""}],["session_overlap",{"Choice":0}],["clip_hours",{"Toggle":false}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":false}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["statistics_high_low_range",{"Toggle":false}],["statistics_poc",{"Toggle":true}],["statistics_value_area_high",{"Toggle":true}],["statistics_value_area_low",{"Toggle":true}],["statistics_value_area_range",{"Toggle":false}],["statistics_initial_balance_high",{"Toggle":false}],["statistics_initial_balance_low",{"Toggle":false}],["statistics_initial_balance_range",{"Toggle":true}],["statistics_tpos_above",{"Toggle":true}],["statistics_tpos_below",{"Toggle":true}],["statistics_total_tpos",{"Toggle":false}],["statistics_total_volume",{"Toggle":false}],["statistics_rotation_factor",{"Toggle":true}],["statistics_range_extension",{"Toggle":true}],["display",{"Choice":0}],["letters_color",{"Color":[64,254,0,128]}],["sessions",{"Choice":0}],["split_periods",{"Toggle":false}],["coloring",{"Choice":0}],["period_color_1",{"Color":[214,56,100,255]}],["period_color_2",{"Color":[90,197,97,255]}],["period_color_3",{"Color":[84,185,209,255]}],["period_color_4",{"Color":[93,36,245,255]}],["block_color",{"Color":[189,189,189,255]}],["outside_value_area_opacity",{"Length":45}],["poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["value_area_levels",{"Toggle":true}],["value_area_high",{"Toggle":true}],["value_area_low",{"Toggle":true}],["initial_balance",{"Toggle":true}],["initial_balance_minutes",{"Length":60}],["initial_balance_extensions",{"Toggle":false}],["open_price",{"Toggle":true}],["close_price",{"Toggle":false}],["poor_high",{"Toggle":false}],["poor_low",{"Toggle":false}],["extend_poor",{"Toggle":false}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}],["extend_single_prints",{"Toggle":false}],["volume_profile",{"Toggle":false}],["volume_poc",{"Toggle":false}],["volume_poc_color",{"Color":[64,254,0,128]}],["volume_poc_style",{"Choice":0}],["volume_value_area_high",{"Toggle":false}],["volume_value_area_high_color",{"Color":[64,254,0,128]}],["volume_value_area_high_style",{"Choice":0}],["volume_value_area_low",{"Toggle":false}],["volume_value_area_low_color",{"Color":[64,254,0,128]}],["volume_value_area_low_style",{"Choice":0}],["volume_values",{"Toggle":false}],["volume_values_color",{"Color":[64,254,0,128]}],["volume_profile_color",{"Color":[64,254,0,128]}],["volume_value_area_color",{"Color":[64,254,0,128]}],["volume_placement",{"Choice":1}],["volume_tpo_value_area",{"Toggle":false}],["composites",{"Text":"60,0|1970-01-01T00:00:00Z/1970-01-02T00:00:00Z"}],["splits",{"Text":"60,0|1970-01-03T01:00:00Z"}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let restored = saved.create().unwrap();
        let config = restored.tpo().unwrap();
        assert_eq!(config.profile_period, crate::model::TPOProfilePeriod::Week);
        assert_eq!(config.profile_periods, 2);
        let start = chrono::DateTime::UNIX_EPOCH;
        assert_eq!(
            config.composites,
            [start..=start + chrono::Duration::days(1)]
        );
        assert_eq!(
            config.splits,
            [start + chrono::Duration::days(2) + chrono::Duration::minutes(60)]
        );
        assert_eq!(restored.settings(), saved.settings);
        let mut scaled = ConfiguredStudy::new(Box::new(RSI::new(14)));
        scaled.set_scale(crate::studies::StudyScale::Shared(SeriesScale::Left));
        studies.push(scaled);

        let mut differing = Vec::new();
        for (row, mut study) in studies.into_iter().enumerate() {
            let json = serde_json::to_string(&StudyTemplate::from_study(&study)).unwrap();
            let template: StudyTemplate = serde_json::from_str(&json).unwrap();
            match template.create() {
                Ok(mut restored) => {
                    study.calculate(&bars);
                    restored.calculate(&bars);
                    if study.tpo().is_some() {
                        assert_eq!(
                            format!("{:?}", restored.tpo()),
                            format!("{:?}", study.tpo())
                        );
                    }
                    if shown(restored.as_ref()) != shown(&study) {
                        differing.push(format!("{row} {}", study.name()));
                    }
                }
                Err(error) => differing.push(format!("{row} {}: {error}", study.name())),
            }
        }
        assert_eq!(differing, Vec::<String>::new());

        // Default sessions saved with `timezones` name their zones, and load without it.
        let mut sessions = StudyTemplate::from_study(&TradingSessions::new());
        let zones = sessions
            .inputs
            .iter_mut()
            .filter(|(id, _)| id.starts_with("zone "));
        for ((_, value), name) in zones.zip(["Asia/Tokyo", "Europe/London", "America/New_York"]) {
            *value = InputValue::Text(name.to_owned());
        }
        let mut restored = sessions.create().unwrap();
        let mut study = TradingSessions::new();
        restored.calculate(&bars);
        study.calculate(&bars);
        assert_eq!(shown(restored.as_ref()), shown(&study));

        // Session names saved with spaces around them, or spaces alone, restore as saved.
        let mut sessions = StudyTemplate::from_study(&TradingSessions::new());
        let names = [("name [0]", " Tokyo "), ("name [1]", "   ")];
        for (id, name) in names {
            let saved = sessions.inputs.iter_mut().find(|(saved, _)| saved == id);
            saved.unwrap().1 = InputValue::Text(name.to_owned());
        }
        let json = serde_json::to_string(&sessions).unwrap();
        let restored = serde_json::from_str::<StudyTemplate>(&json)
            .unwrap()
            .create()
            .unwrap();
        let inputs = restored.inputs();
        for (id, name) in names {
            let value = inputs.iter().find(|input| input.id == id);
            let value = value.map(|input| &input.value);
            assert_eq!(value, Some(&InputValue::Text(name.to_owned())), "{id}");
        }

        // Automatic drawings keep their swing inputs, and those saved before swings could be
        // sized by volatility restore on the fixed percentage with their saved deviation.
        #[cfg(feature = "drawings")]
        {
            let mut study =
                ConfiguredStudy::new(IndicatorFactory::new().create("Auto Pitchfork").unwrap());
            let edited = [
                ("swing_size", InputValue::Choice(1)),
                ("atr_multiple", InputValue::Number(2.5)),
                ("atr_period", InputValue::Length(7)),
                ("deviation_percent", InputValue::Number(1.5)),
                ("depth", InputValue::Length(4)),
            ];
            for (id, value) in &edited {
                study.set_input(id, value.clone()).unwrap();
            }
            let saved = StudyTemplate::from_study(&study);
            let mut before_atr = saved.clone();
            before_atr.inputs.retain(|(id, _)| {
                !matches!(id.as_str(), "swing_size" | "atr_multiple" | "atr_period")
            });
            for (template, expected) in [
                (saved, &edited[..]),
                // A literal save from before drawings could keep their own style restores its
                // settings and the input ids that identify its study pane unchanged.
                (
                    serde_json::from_str(r#"{"name":"Auto Parallel Channel","inputs":[["swing_size",{"Choice":1}],["atr_multiple",{"Number":3.0}],["atr_period",{"Length":10}],["deviation_percent",{"Number":5.0}],["depth",{"Length":3}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap(),
                    &[
                        ("swing_size", InputValue::Choice(1)),
                        ("deviation_percent", InputValue::Number(5.0)),
                        ("depth", InputValue::Length(3)),
                    ][..],
                ),
                (
                    before_atr,
                    &[edited[0].clone(), edited[3].clone(), edited[4].clone()][..],
                ),
                // A literal extension save from before swings could be found by bars keeps the
                // ATR multiple it was saved with.
                (
                    serde_json::from_str(r#"{"name":"Auto Fibonacci Extension","inputs":[["swing_size",{"Choice":0}],["atr_multiple",{"Number":3.0}],["atr_period",{"Length":10}],["deviation_percent",{"Number":5.0}],["depth",{"Length":10}],["fib_show_prices",{"Choice":0}],["fib_show_levels",{"Choice":0}],["fib_levels_as_percent",{"Toggle":false}],["fib_labels_on_left",{"Toggle":true}],["fib_reverse",{"Toggle":false}],["fib_extend_left",{"Toggle":false}],["fib_extend_right",{"Toggle":true}],["fib_background",{"Toggle":true}],["fib_background_opacity",{"Length":51}],["fib_logarithmic",{"Toggle":false}],["fib_level_count",{"Length":24}],["fib_visible_0",{"Toggle":true}],["fib_ratio_0",{"Number":0.0}],["fib_label_0",{"Text":""}],["fib_color_0",{"Color":[128,128,128,255]}],["fib_price_0",{"Toggle":true}],["fib_visible_1",{"Toggle":true}],["fib_ratio_1",{"Number":0.23600000143051147}],["fib_label_1",{"Text":""}],["fib_color_1",{"Color":[242,54,69,255]}],["fib_price_1",{"Toggle":true}],["fib_visible_2",{"Toggle":true}],["fib_ratio_2",{"Number":0.38199999928474426}],["fib_label_2",{"Text":""}],["fib_color_2",{"Color":[255,152,0,255]}],["fib_price_2",{"Toggle":true}],["fib_visible_3",{"Toggle":true}],["fib_ratio_3",{"Number":0.5}],["fib_label_3",{"Text":""}],["fib_color_3",{"Color":[76,175,80,255]}],["fib_price_3",{"Toggle":true}],["fib_visible_4",{"Toggle":true}],["fib_ratio_4",{"Number":0.6179999709129333}],["fib_label_4",{"Text":""}],["fib_color_4",{"Color":[8,153,129,255]}],["fib_price_4",{"Toggle":true}],["fib_visible_5",{"Toggle":true}],["fib_ratio_5",{"Number":0.7860000133514404}],["fib_label_5",{"Text":""}],["fib_color_5",{"Color":[0,188,212,255]}],["fib_price_5",{"Toggle":true}],["fib_visible_6",{"Toggle":true}],["fib_ratio_6",{"Number":1.0}],["fib_label_6",{"Text":""}],["fib_color_6",{"Color":[128,128,128,255]}],["fib_price_6",{"Toggle":true}],["fib_visible_7",{"Toggle":true}],["fib_ratio_7",{"Number":1.6180000305175781}],["fib_label_7",{"Text":""}],["fib_color_7",{"Color":[41,98,255,255]}],["fib_price_7",{"Toggle":true}],["fib_visible_8",{"Toggle":true}],["fib_ratio_8",{"Number":2.618000030517578}],["fib_label_8",{"Text":""}],["fib_color_8",{"Color":[242,54,69,255]}],["fib_price_8",{"Toggle":true}],["fib_visible_9",{"Toggle":true}],["fib_ratio_9",{"Number":3.618000030517578}],["fib_label_9",{"Text":""}],["fib_color_9",{"Color":[156,39,176,255]}],["fib_price_9",{"Toggle":true}],["fib_visible_10",{"Toggle":true}],["fib_ratio_10",{"Number":4.236000061035156}],["fib_label_10",{"Text":""}],["fib_color_10",{"Color":[233,30,99,255]}],["fib_price_10",{"Toggle":true}],["fib_visible_11",{"Toggle":false}],["fib_ratio_11",{"Number":1.2719999551773071}],["fib_label_11",{"Text":""}],["fib_color_11",{"Color":[255,152,0,255]}],["fib_price_11",{"Toggle":true}],["fib_visible_12",{"Toggle":false}],["fib_ratio_12",{"Number":1.4140000343322754}],["fib_label_12",{"Text":""}],["fib_color_12",{"Color":[242,54,69,255]}],["fib_price_12",{"Toggle":true}],["fib_visible_13",{"Toggle":false}],["fib_ratio_13",{"Number":2.2720000743865967}],["fib_label_13",{"Text":""}],["fib_color_13",{"Color":[255,152,0,255]}],["fib_price_13",{"Toggle":true}],["fib_visible_14",{"Toggle":false}],["fib_ratio_14",{"Number":2.4140000343322754}],["fib_label_14",{"Text":""}],["fib_color_14",{"Color":[76,175,80,255]}],["fib_price_14",{"Toggle":true}],["fib_visible_15",{"Toggle":false}],["fib_ratio_15",{"Number":2.0}],["fib_label_15",{"Text":""}],["fib_color_15",{"Color":[8,153,129,255]}],["fib_price_15",{"Toggle":true}],["fib_visible_16",{"Toggle":false}],["fib_ratio_16",{"Number":3.0}],["fib_label_16",{"Text":""}],["fib_color_16",{"Color":[0,188,212,255]}],["fib_price_16",{"Toggle":true}],["fib_visible_17",{"Toggle":false}],["fib_ratio_17",{"Number":3.2720000743865967}],["fib_label_17",{"Text":""}],["fib_color_17",{"Color":[128,128,128,255]}],["fib_price_17",{"Toggle":true}],["fib_visible_18",{"Toggle":false}],["fib_ratio_18",{"Number":3.4140000343322754}],["fib_label_18",{"Text":""}],["fib_color_18",{"Color":[41,98,255,255]}],["fib_price_18",{"Toggle":true}],["fib_visible_19",{"Toggle":false}],["fib_ratio_19",{"Number":4.0}],["fib_label_19",{"Text":""}],["fib_color_19",{"Color":[242,54,69,255]}],["fib_price_19",{"Toggle":true}],["fib_visible_20",{"Toggle":false}],["fib_ratio_20",{"Number":4.271999835968018}],["fib_label_20",{"Text":""}],["fib_color_20",{"Color":[156,39,176,255]}],["fib_price_20",{"Toggle":true}],["fib_visible_21",{"Toggle":false}],["fib_ratio_21",{"Number":4.414000034332275}],["fib_label_21",{"Text":""}],["fib_color_21",{"Color":[233,30,99,255]}],["fib_price_21",{"Toggle":true}],["fib_visible_22",{"Toggle":false}],["fib_ratio_22",{"Number":4.618000030517578}],["fib_label_22",{"Text":""}],["fib_color_22",{"Color":[255,152,0,255]}],["fib_price_22",{"Toggle":true}],["fib_visible_23",{"Toggle":false}],["fib_ratio_23",{"Number":4.763999938964844}],["fib_label_23",{"Text":""}],["fib_color_23",{"Color":[8,153,129,255]}],["fib_price_23",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap(),
                    &[
                        ("swing_size", InputValue::Choice(0)),
                        ("atr_multiple", InputValue::Number(3.0)),
                        ("depth", InputValue::Length(10)),
                    ][..],
                ),
            ] {
                let restored = template.create().unwrap();
                assert_eq!(restored.settings(), template.settings);
                let inputs = restored.inputs();
                for (id, value) in expected {
                    let restored = inputs.iter().find(|input| input.id == *id).unwrap();
                    assert_eq!(&restored.value, value, "{id}");
                }
            }
        }
        #[cfg(feature = "drawings")]
        {
            // The literal single-line save on origin/main upgrades to the breakout study.
            let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Auto Trend Line","inputs":[["swing_size",{"Choice":1}],["atr_multiple",{"Number":3.0}],["atr_period",{"Length":10}],["deviation_percent",{"Number":5.0}],["depth",{"Length":3}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AutoDrawing.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
            let restored = saved.create().unwrap();
            let defaults = crate::studies::AutoTrendLines::new().settings();
            assert_eq!(restored.settings().plots, defaults.plots);
            assert_eq!(restored.settings().help_url, defaults.help_url);
            let inputs = restored.inputs();
            for (id, expected) in [
                ("bars_to_breakout", InputValue::Length(3)),
                ("line_size", InputValue::Choice(2)),
                ("all_pivot_pairs", InputValue::Toggle(false)),
                ("show_pivots", InputValue::Toggle(false)),
            ] {
                assert_eq!(
                    inputs.iter().find(|input| input.id == id).unwrap().value,
                    expected
                );
            }
            for id in [
                "swing_size",
                "atr_multiple",
                "atr_period",
                "deviation_percent",
                "depth",
            ] {
                assert!(inputs.iter().all(|input| input.id != id));
            }
        }
        // Literal two-plot saves from before developing boundaries had their own style keep
        // their input ids and styles, with the third plot in the style they already drew and
        // the paths drawn since hidden.
        for saved in [
            r#"{"name":"Continuation Chart Patterns","inputs":[["strength",{"Length":3}],["min_length",{"Length":8}],["max_length",{"Length":120}],["tolerance",{"Number":1.0}],["touches",{"Length":2}],["pole",{"Number":5.0}],["patterns[0]",{"Toggle":true}],["patterns[1]",{"Toggle":true}],["patterns[2]",{"Toggle":true}],["patterns[3]",{"Toggle":true}],["patterns[4]",{"Toggle":true}],["patterns[5]",{"Toggle":true}],["patterns[6]",{"Toggle":true}],["patterns[7]",{"Toggle":true}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false},{"color":[200,0,120,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Reversal Chart Patterns","inputs":[["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":3.0}],["depth",{"Number":3.0}],["handle",{"Number":50.0}],["patterns[0]",{"Toggle":true}],["patterns[1]",{"Toggle":true}],["patterns[2]",{"Toggle":true}],["patterns[3]",{"Toggle":true}],["patterns[4]",{"Toggle":true}],["patterns[5]",{"Toggle":true}],["patterns[6]",{"Toggle":true}],["patterns[7]",{"Toggle":true}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false},{"color":[200,0,120,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        ] {
            let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
            let restored = saved.create().unwrap();
            let mut expected = saved.settings.clone();
            expected.plots.push(crate::studies::PlotStyle {
                color: Color32::from_rgb(120, 123, 134),
                width: 1.0,
                pattern: crate::model::LineStyle::Dashed,
                plot_type: crate::studies::PlotType::Line,
                visible: true,
            });
            expected.plots.push(
                crate::studies::ChartPatterns::new(crate::studies::PatternFamily::Reversal)
                    .plot_style(3),
            );
            expected.plots.push(crate::studies::PlotStyle {
                visible: false,
                ..crate::studies::ChartPatterns::new(crate::studies::PatternFamily::Reversal)
                    .plot_style(4)
            });
            expected
                .plot_variants
                .extend([Vec::new(), Vec::new(), Vec::new(), Vec::new()]);
            expected.plots.push(crate::studies::PlotStyle {
                visible: false,
                ..crate::studies::ChartPatterns::all().plot_style(5)
            });
            expected.untagged_plots = vec![3, 4, 5];
            assert_eq!(restored.settings(), expected, "{}", saved.name);
            let inputs = restored.inputs();
            assert_eq!(
                inputs
                    .iter()
                    .find(|input| input.id == "price_targets")
                    .unwrap()
                    .value,
                InputValue::Choice(3)
            );
            if saved.name == "Missed Pivot Levels" {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == "period")
                        .unwrap()
                        .value,
                    InputValue::Choice(0)
                );
                assert_eq!(Some(restored.scale()), saved.scale);
            }
            for (id, value) in &saved.inputs {
                // The saved calculation controls no longer apply to the pattern's drawings.
                if matches!(
                    id.as_str(),
                    "calculation_symbol" | "calculation_timeframe" | "wait_for_close"
                ) {
                    assert!(
                        !inputs.iter().any(|input| input.id == *id),
                        "{} {id}",
                        saved.name
                    );
                    continue;
                }
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == *id)
                        .map(|input| &input.value),
                    Some(value),
                    "{} {id}",
                    saved.name
                );
            }
        }
        let mut old = StudyTemplate::from_study(&crate::studies::ChartPatterns::only(
            crate::studies::FormationKind::BullFlag,
        ));
        old.inputs
            .retain(|(id, _)| !matches!(id.as_str(), "price_targets" | "pattern_filter"));
        old.settings.plots.truncate(3);
        old.settings.plot_variants.truncate(3);
        let restored = old.create().unwrap();
        for (id, expected) in [("price_targets", 3), ("pattern_filter", 0)] {
            assert_eq!(
                restored.inputs().iter().find(|i| i.id == id).unwrap().value,
                InputValue::Choice(expected)
            );
        }
        assert_eq!(&restored.settings().plots[..3], &old.settings.plots);
        assert!(restored.settings().plots[3].visible);
        assert!(!restored.settings().plots[4].visible);
    }

    /// Literal chart pattern saves from before the original calculation switch keep the rules
    /// they ran with, the swing and span defaults they omit, their inputs, legend captions, styles
    /// and confirmations, with the paths drawn since hidden: restored twice, beside the fresh styles
    /// an alert supplies, under a host's name for the detector and in the identity a stored pane
    /// matches. Saves made since keep every new choice.
    #[cfg(feature = "widget")]
    #[test]
    fn saved_chart_patterns_restore_original_rules_and_paths() {
        use crate::model::LineStyle;
        use crate::studies::{
            ChartPatterns, FormationKind, FormationStatus, PatternFamily, PlotStyle, PlotType,
        };
        use FormationKind::{BullFlag, DoubleTop, TripleTop};
        use InputValue::{Length, Number, Toggle};
        let path = |anchors: &[f64]| -> Vec<Bar> {
            let mut closes = vec![anchors[0]];
            for pair in anchors.windows(2) {
                closes.extend((1..=5).map(|i| pair[0] + (pair[1] - pair[0]) * f64::from(i) / 5.0));
            }
            closes
                .iter()
                .enumerate()
                .map(|(i, &c)| {
                    Bar::new(
                        Utc.timestamp_opt(i as i64 * 60, 0).unwrap(),
                        c,
                        c,
                        c,
                        c,
                        1.0,
                    )
                })
                .collect()
        };
        // With pivots of 3 bars the flag confirms on bar 28 and is not found a bar before its last
        // pivot is known; the triple top, its valleys 7 apart, confirms on bar 28 by the tops
        // alone; the double top confirms on bar 18 without a preceding trend.
        let flag = path(&[105.0, 100.0, 130.0, 122.0, 127.0, 119.0, 135.0]);
        let triple = path(&[100.0, 120.0, 105.0, 119.5, 112.0, 119.0, 60.0]);
        let double = path(&[100.0, 120.0, 105.0, 119.0, 60.0]);
        let formations = |study: &mut Box<dyn Indicator>, bars: &[Bar]| {
            study.calculate(bars);
            let study = study.as_ref();
            study
                .concrete::<ConfiguredStudy>()
                .map_or(study, ConfiguredStudy::declared_study)
                .concrete::<ChartPatterns>()
                .unwrap()
                .formations()
        };
        let value = |study: &dyn Indicator, id: &str| {
            study
                .inputs()
                .into_iter()
                .find(|input| input.id == id)
                .map(|input| input.value)
        };
        let parse = |text: &str| -> StudyTemplate { serde_json::from_str(text).unwrap() };
        let bull_flag = parse(
            r#"{"name":"Bull Flag","inputs":[["strength",{"Length":3}],["min_length",{"Length":8}],["max_length",{"Length":150}],["tolerance",{"Number":1.0}],["touches",{"Length":2}],["pole",{"Number":6.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[0,160,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false},{"color":[200,0,120,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[230,150,0,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        );
        let triple_top = parse(
            r#"{"name":"Triple Top","inputs":[["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":3.0}],["depth",{"Number":3.0}],["handle",{"Number":40.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[0,160,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false},{"color":[200,0,120,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[230,150,0,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        );
        let double_top = parse(
            r#"{"name":"Double Top","inputs":[["pattern_filter",{"Choice":0}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":3.0}],["depth",{"Number":3.0}],["handle",{"Number":50.0}],["original_calculation",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"Line","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"Line","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        );
        let all = parse(
            r#"{"name":"All Chart Patterns","inputs":[["strength",{"Length":3}],["min_length",{"Length":8}],["max_length",{"Length":200}],["tolerance",{"Number":2.0}],["touches",{"Length":2}],["pole",{"Number":5.0}],["depth",{"Number":3.0}],["handle",{"Number":50.0}],["patterns[0]",{"Toggle":true}],["patterns[1]",{"Toggle":true}],["patterns[2]",{"Toggle":true}],["patterns[3]",{"Toggle":true}],["patterns[4]",{"Toggle":true}],["patterns[5]",{"Toggle":true}],["patterns[6]",{"Toggle":true}],["patterns[7]",{"Toggle":true}],["patterns[8]",{"Toggle":true}],["patterns[9]",{"Toggle":true}],["patterns[10]",{"Toggle":true}],["patterns[11]",{"Toggle":true}],["patterns[12]",{"Toggle":true}],["patterns[13]",{"Toggle":true}],["patterns[14]",{"Toggle":true}],["patterns[15]",{"Toggle":true}],["patterns[16]",{"Toggle":false}],["patterns[17]",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[0,160,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":false},{"color":[200,0,120,255],"width":2.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[230,150,0,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        );
        let without = |saved: &StudyTemplate, ids: &[&str]| {
            let mut saved = saved.clone();
            saved.inputs.retain(|(id, _)| !ids.contains(&id.as_str()));
            saved
        };
        let mut fresh_styles = bull_flag.clone();
        fresh_styles.settings =
            ConfiguredStudy::new(IndicatorFactory::new().create("Bull Flag").unwrap()).settings();
        let original = [
            ("original_calculation", Toggle(true)),
            ("strength", Length(3)),
            ("recent", Toggle(false)),
        ];
        let flags = [
            ("deviation", Number(10.0)),
            ("rollback", Number(50.0)),
            ("in_progress", Toggle(false)),
        ];
        let triples = [
            ("in_progress", Toggle(false)),
            ("tops_tolerance", Number(10.0)),
            ("intermediate_tolerance", Number(10.0)),
        ];
        // A label, the save, the inputs it restores with, dropped inputs, the bars, the formation
        // and bar they confirm on, and the legend caption it had without the inputs added since.
        type Row<'a> = (
            &'a str,
            StudyTemplate,
            Vec<(&'a str, InputValue)>,
            &'a [&'a str],
            &'a [Bar],
            FormationKind,
            usize,
            &'a str,
        );
        let flag_inputs = [
            "strength",
            "min_length",
            "max_length",
            "tolerance",
            "touches",
            "pole",
        ];
        let triple_inputs = [
            "strength",
            "min_length",
            "max_length",
            "tolerance",
            "depth",
            "handle",
        ];
        #[rustfmt::skip]
        let rows: [Row<'_>; 9] = [
            ("flag", bull_flag.clone(), [&original[..], &flags, &[("max_length", Length(150)), ("pole", Number(6.0))]].concat(), &["touches", "tolerance"], &flag, BullFlag, 28, "3 8 150 6"),
            ("flag without inputs", without(&bull_flag, &flag_inputs), [&original[..], &flags, &[("min_length", Length(8)), ("max_length", Length(120)), ("pole", Number(5.0))]].concat(), &["touches", "tolerance"], &flag, BullFlag, 28, "3 8 120 5"),
            ("flag without its strength", without(&bull_flag, &["strength"]), [&original[..], &[("max_length", Length(150))]].concat(), &["touches", "tolerance"], &flag, BullFlag, 28, "3 8 150 6"),
            ("flag without its span", without(&bull_flag, &["max_length"]), [&original[..], &[("max_length", Length(120))]].concat(), &["touches", "tolerance"], &flag, BullFlag, 28, "3 8 120 6"),
            ("flag with fresh styles", fresh_styles, [&original[..], &flags, &[("max_length", Length(150))]].concat(), &["touches", "tolerance"], &flag, BullFlag, 28, "3 8 150 6"),
            ("triple top", triple_top.clone(), [&original[..], &triples, &[("max_length", Length(200))]].concat(), &["handle"], &triple, TripleTop, 28, "3 10 200 3 3"),
            ("triple top without inputs", without(&triple_top, &triple_inputs), [&original[..], &triples, &[("min_length", Length(10)), ("max_length", Length(200)), ("tolerance", Number(3.0)), ("depth", Number(3.0))]].concat(), &["handle"], &triple, TripleTop, 28, "3 10 200 3 3"),
            ("current double top", double_top, vec![("original_calculation", Toggle(false)), ("strength", Length(3)), ("trend_height", Number(0.0)), ("in_progress", Toggle(false)), ("recent", Toggle(false))], &["handle"], &double, DoubleTop, 18, "3 10 200 3 3"),
            ("every formation", all.clone(), [&original[..], &flags, &triples, &[("pattern_defaults", Toggle(false)), ("max_length", Length(200)), ("tolerance", Number(2.0)), ("patterns[16]", Toggle(false))]].concat(), &[], &triple, TripleTop, 28, "3 8 200 2 2 5 3 50"),
        ];
        let hidden = |pattern| PlotStyle {
            color: Color32::from_rgb(120, 123, 134),
            width: 1.0,
            pattern,
            plot_type: PlotType::Line,
            visible: false,
        };
        for (label, saved, inputs, dropped, bars, kind, confirmed, caption) in rows {
            let mut restored = saved.create().unwrap();
            let mut again = StudyTemplate::from_study(restored.as_ref())
                .create()
                .unwrap();
            for study in [&restored, &again] {
                let mut chart = crate::widget::Chart::new(crate::model::BarData::new());
                let id = chart.add_indicator(study.clone_box());
                assert_eq!(chart.indicator_inputs(id), Some(caption), "{label}");
            }
            for study in [&restored, &again] {
                for (id, expected) in &inputs {
                    assert_eq!(
                        value(study.as_ref(), id).as_ref(),
                        Some(expected),
                        "{label} {id}"
                    );
                }
                for id in dropped {
                    assert_eq!(value(study.as_ref(), id), None, "{label} dropped {id}");
                }
            }
            assert_eq!(again.settings(), restored.settings(), "{label}");
            let settings = restored.settings();
            if saved.settings.plots.len() == 3 {
                assert_eq!(settings.plots[..3], saved.settings.plots, "{label}");
                assert_eq!(
                    settings.plots[3..],
                    [
                        ChartPatterns::all().plot_style(3),
                        hidden(LineStyle::Solid),
                        hidden(LineStyle::Dotted)
                    ],
                    "{label}"
                );
            } else {
                assert_eq!(settings, saved.settings, "{label}");
            }
            for study in [&mut restored, &mut again] {
                let found = formations(study, bars);
                assert!(
                    found
                        .iter()
                        .any(|f| (f.kind, f.confirmed_at) == (kind, Some(confirmed))),
                    "{label}"
                );
                let early = formations(study, &bars[..confirmed - 1]);
                assert!(
                    early
                        .iter()
                        .all(|f| f.status != FormationStatus::InProgress),
                    "{label}"
                );
            }
            // A stored pane's identity of the same save, upgraded beside the restored study, holds
            // the values that study restored with.
            let declared = restored
                .concrete::<ConfiguredStudy>()
                .map_or(restored.as_ref(), ConfiguredStudy::declared_study)
                .inputs();
            let identity = StudyTemplate {
                settings: restored.settings(),
                ..saved.clone()
            }
            .upgraded(&saved.name, &declared, true)
            .unwrap();
            for (id, stored) in &identity.inputs {
                assert_eq!(
                    value(restored.as_ref(), id).as_ref(),
                    Some(stored),
                    "{label} {id}"
                );
            }
        }

        // Enabling Each pattern's defaults and In Progress on a restored combined save ignores its
        // hidden Original calculation state so previews appear and triple-top valley bounds apply.
        let mut upgraded_all = all.create().unwrap();
        upgraded_all
            .set_input("pattern_defaults", Toggle(true))
            .unwrap();
        upgraded_all.set_input("in_progress", Toggle(true)).unwrap();
        let upgraded_inputs = upgraded_all.inputs();
        assert!(
            !upgraded_inputs
                .iter()
                .find(|input| input.id == "original_calculation")
                .unwrap()
                .is_shown(&upgraded_inputs)
        );
        let mut double_preview = path(&[110.0, 100.0, 120.0, 105.0, 119.0]);
        for (bar, price) in [(21, 118.0), (22, 117.0)] {
            double_preview.push(Bar::new(
                Utc.timestamp_opt(bar * 60, 0).unwrap(),
                price,
                price,
                price,
                price,
                1.0,
            ));
        }
        assert!(
            formations(&mut upgraded_all, &double_preview)
                .iter()
                .any(|f| f.kind == DoubleTop && f.status == FormationStatus::InProgress)
        );
        assert!(
            formations(&mut upgraded_all, &triple)
                .iter()
                .all(|f| !(f.kind == TripleTop && f.confirmed_at.is_some()))
        );
        upgraded_all
            .set_input("pattern_defaults", Toggle(false))
            .unwrap();
        assert!(
            formations(&mut upgraded_all, &triple)
                .iter()
                .any(|f| (f.kind, f.confirmed_at) == (TripleTop, Some(28)))
        );

        // A host that registers the detector under its own name restores it the same way.
        let mut host = IndicatorFactory::new();
        host.register("Swing Patterns", || {
            Box::new(ChartPatterns::new(PatternFamily::Continuation))
        });
        let mut mine = bull_flag.clone();
        mine.name = "Swing Patterns".into();
        let mut restored = mine.create_with(&host).unwrap();
        assert_eq!(value(restored.as_ref(), "strength"), Some(Length(3)));
        assert_eq!(
            restored.settings().plots[3..],
            [
                ChartPatterns::all().plot_style(3),
                hidden(LineStyle::Solid),
                hidden(LineStyle::Dotted)
            ]
        );
        assert!(
            formations(&mut restored, &flag)
                .iter()
                .any(|f| (f.kind, f.confirmed_at) == (BullFlag, Some(28)))
        );

        // A save made since keeps its new inputs and path styles through two restores, and one
        // with a path style but no style for the last leg keeps the path as saved.
        let mut since = ConfiguredStudy::new(
            IndicatorFactory::new()
                .create("All Chart Patterns")
                .unwrap(),
        );
        for (id, value) in [
            ("deviation", Number(12.5)),
            ("rollback", Number(38.2)),
            ("in_progress", Toggle(false)),
            ("tops_tolerance", Number(20.0)),
            ("intermediate_tolerance", Number(30.0)),
        ] {
            since.set_input(id, value).unwrap();
        }
        let mut settings = since.settings();
        settings.plots[3] = PlotStyle {
            color: Color32::from_rgb(0, 160, 80),
            width: 2.0,
            ..settings.plots[3]
        };
        settings.plots[4] = PlotStyle {
            pattern: LineStyle::Dashed,
            visible: false,
            ..settings.plots[4]
        };
        since.apply_settings(&[], settings.clone()).unwrap();
        let saved = StudyTemplate::from_study(&since);
        let once = saved.create().unwrap();
        let twice = StudyTemplate::from_study(once.as_ref()).create().unwrap();
        let inputs = |study: &dyn Indicator| -> Vec<_> {
            study
                .inputs()
                .into_iter()
                .map(|input| (input.id, input.value))
                .collect()
        };
        for study in [&once, &twice] {
            assert_eq!(inputs(study.as_ref()), inputs(&since));
            assert_eq!(study.settings(), since.settings());
        }
        let mut path_only = saved;
        path_only.settings.plots.truncate(5);
        assert_eq!(
            path_only.create().unwrap().settings().plots[3..],
            [
                settings.plots[3],
                settings.plots[4],
                hidden(LineStyle::Dotted)
            ]
        );
    }

    #[test]
    fn host_pattern_choice_schemas_keep_their_defaults_and_styles() {
        use crate::studies::{ChartPatterns, CustomIndicator, InputKind};
        for id in ["pattern_filter", "price_targets"] {
            let mut schema = ChartPatterns::all().inputs();
            schema.iter_mut().find(|input| input.id == id).unwrap().kind =
                InputKind::Choice(vec!["All".into(), "None".into()]);
            let mut factory = IndicatorFactory::new();
            factory.register("All Chart Patterns", move || {
                Box::new(
                    CustomIndicator::new("All Chart Patterns", |_| Vec::new())
                        .with_line_count(3)
                        .with_inputs(schema.clone(), |_, _, _, _| Vec::new())
                        .unwrap(),
                )
            });
            let original = factory.create("All Chart Patterns").unwrap();
            let mut saved = StudyTemplate::from_study(original.as_ref());
            saved.inputs.retain(|(input, _)| input != id);
            let restored = saved.create_with(&factory).unwrap();
            assert_eq!(restored.settings(), saved.settings);
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .unwrap()
                    .value,
                InputValue::Choice(0)
            );
        }
    }

    #[test]
    fn saved_pattern_targets_and_paths_keep_their_styles() {
        use crate::studies::ChartPatterns;
        let mut current = StudyTemplate::from_study(&ChartPatterns::all());
        current.settings.precision = Some(4);
        for (line, style) in current.settings.plots.iter_mut().enumerate() {
            style.color = Color32::from_rgb(line as u8 * 30, 60, 90);
            style.width = line as f32 + 1.0;
            style.visible = line % 2 == 0;
        }
        // A path-only save has no target input or style; its two paths keep their settings
        // when the target style is inserted, including plot-indexed presentation choices.
        let mut paths = current.clone();
        paths
            .inputs
            .retain(|(id, _)| !matches!(id.as_str(), "pattern_filter" | "price_targets"));
        paths.settings.plots.remove(3);
        paths.settings.plot_variants = vec![Vec::new(); 5];
        paths.settings.untagged_plots = vec![0, 2, 3];
        paths.settings.price_line_plots = vec![1, 4];
        for count in [4, 5] {
            let mut saved = paths.clone();
            saved.settings.plots.truncate(count);
            saved.settings.price_line_plots.retain(|&line| line < count);
            let restored = saved.create().unwrap();
            let settings = restored.settings();
            assert_eq!(&settings.plots[..3], &saved.settings.plots[..3]);
            assert_eq!(&settings.plots[4..count + 1], &saved.settings.plots[3..]);
            assert_eq!(settings.plot_variants[4], saved.settings.plot_variants[3]);
            assert_eq!(
                settings.untagged_plots,
                if count == 4 {
                    vec![0, 2, 3, 4, 5]
                } else {
                    vec![0, 2, 3, 4]
                }
            );
            assert_eq!(
                settings.price_line_plots,
                if count == 5 { vec![1, 5] } else { vec![1] }
            );
            assert_eq!(settings.precision, Some(4));
            assert_eq!(
                StudyTemplate::from_study(restored.as_ref())
                    .create()
                    .unwrap()
                    .settings(),
                settings
            );
        }
        // A target save predates the preview leg and retains all five original plot styles.
        let mut targets = current;
        targets.inputs.retain(|(id, _)| {
            !matches!(
                id.as_str(),
                "original_calculation"
                    | "deviation"
                    | "rollback"
                    | "in_progress"
                    | "tops_tolerance"
                    | "intermediate_tolerance"
            )
        });
        targets.settings.plots.truncate(5);
        let restored = targets.create().unwrap();
        assert_eq!(&restored.settings().plots[..5], &targets.settings.plots);
        assert!(!restored.settings().plots[5].visible);
        assert_eq!(
            StudyTemplate::from_study(restored.as_ref())
                .create()
                .unwrap()
                .settings(),
            restored.settings()
        );
    }

    /// Older twelve-plot ribbons may omit any default input and retain explicit overrides.
    #[test]
    fn saved_ribbon_with_omitted_inputs_keeps_legacy_defaults() {
        let literal = r#"{"inputs":[],"name":"MA Ribbon","scale":"Main","settings":{"background":null,"background_visible":true,"fill_between_levels":false,"fills":[],"gradients":[],"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MARibbon.html","hidden_intervals":[],"level_fill_color":[6,3,11,16],"levels":[],"plot_variants":[[],[],[],[],[],[],[],[],[],[],[],[]],"plots":[{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":1.0},{"color":[98,55,174,255],"pattern":"Solid","plot_type":"JoinedLine","visible":true,"width":3.0}],"precision":null,"price_line_plots":[],"show_legend_values":true,"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"untagged_plots":[0,1,2,3,4,5,6,7,8,9,10,11],"user_edit_enabled":true},"visible":true}"#;
        let original: StudyTemplate = serde_json::from_str(literal).unwrap();
        let bars: Vec<_> = (1..=80)
            .map(|i| {
                let close = f64::from(i);
                Bar::new(
                    Utc.timestamp_opt(i64::from(i) * 60, 0).unwrap(),
                    close - 1.,
                    close + 1.,
                    close - 2.,
                    close,
                    1.,
                )
            })
            .collect();
        for overrides in [false, true] {
            let mut saved = original.clone();
            if overrides {
                saved.inputs = vec![
                    ("period_3".into(), InputValue::Length(7)),
                    ("kind_6".into(), InputValue::Choice(2)),
                    ("source_8".into(), InputValue::Choice(1)),
                    ("directional".into(), InputValue::Toggle(false)),
                ];
                saved.settings.plots[3].color = Color32::RED;
                saved.settings.plots[6].visible = false;
                saved.settings.plots[8].width = 2.;
            }
            let mut study = saved.create().unwrap();
            let inputs = study.inputs();
            assert_eq!(study.line_count(), 12);
            for index in 0..12 {
                for (field, expected) in [
                    (
                        "period",
                        InputValue::Length(if overrides && index == 3 {
                            7
                        } else {
                            (index + 1) * 5
                        }),
                    ),
                    (
                        "kind",
                        InputValue::Choice(if overrides && index == 6 { 2 } else { 1 }),
                    ),
                    (
                        "source",
                        InputValue::Choice(if overrides && index == 8 { 1 } else { 3 }),
                    ),
                ] {
                    let id = format!("{field}_{index}");
                    assert_eq!(
                        inputs.iter().find(|input| input.id == id).unwrap().value,
                        expected,
                        "{id}"
                    );
                }
            }
            assert_eq!(study.settings().plots, saved.settings.plots);
            assert_eq!(study.line_style(11).fill.is_some(), !overrides);
            study.calculate(&bars);
            assert_eq!(study.values().value(0, 4), Some(3.));
            let mut restored = StudyTemplate::from_study(study.as_ref()).create().unwrap();
            restored.calculate(&bars);
            assert_eq!(shown(restored.as_ref()), shown(study.as_ref()));
            assert_eq!(restored.settings(), study.settings());
        }
    }

    /// Main templates without Symbol or Offset keep every saved input, style and value.
    /// ZigZag and Trading Sessions, whose labels cannot follow another symbol or interval,
    /// restore without those inputs, and Parabolic SAR, saved with two identical plots, with one.
    #[test]
    fn templates_saved_before_symbol_and_offset_restore_unchanged() {
        let ribbon = StudyTemplateSet::builtin_named("MA Exp Ribbon").unwrap();
        assert_eq!(
            ribbon
                .studies
                .iter()
                .find(|study| study.name == "MA Ribbon")
                .unwrap()
                .create()
                .unwrap()
                .line_count(),
            12
        );
        let factory = IndicatorFactory::new();
        // Two bars per session over more than 52 weeks warm up every saved study.
        let bars: Vec<_> = (0..800)
            .map(|i: i64| {
                let x = i as f64;
                let close = 100.0
                    + (x * 0.13).sin() * 8.0
                    + (x * 0.029).cos() * 5.0
                    + (i / 160) as f64 * 6.0;
                let open = close - (x * 0.7).sin() * 1.5;
                crate::model::Bar::new(
                    chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::hours(i / 2 * 48 + i % 2),
                    open,
                    close.max(open) + 0.5 + (x * 0.3).sin().abs(),
                    close.min(open) - 0.5 - (x * 0.5).cos().abs(),
                    close,
                    1_000.0 + ((i * 37) % 211) as f64 * 9.0,
                )
            })
            .collect();
        // Literal saves captured on origin/main 1b270ce51, each with one edited input.
        for text in [
            // Preset saves captured on origin/main 834e0d769.
            r#"{"name":"EMA Cross","inputs":[["cross_first",{"Choice":1}],["cross_second",{"Choice":2}],["period_0",{"Length":9}],["kind_0",{"Choice":1}],["source_0",{"Choice":3}],["period_1",{"Length":26}],["kind_1",{"Choice":1}],["source_1",{"Choice":3}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.EMACross.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[67,160,71,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"SMA/EMA Cross","inputs":[["cross_first",{"Choice":1}],["cross_second",{"Choice":2}],["period_0",{"Length":10}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":10}],["kind_1",{"Choice":1}],["source_1",{"Choice":3}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MixedMACross.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[67,160,71,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Double MA","inputs":[["kind_0",{"Choice":1}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.DoubleMA.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Double MA","inputs":[["cross_first",{"Choice":0}],["cross_second",{"Choice":0}],["period_0",{"Length":14}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":21}],["kind_1",{"Choice":0}],["source_1",{"Choice":3}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.DoubleMA.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Triple MA","inputs":[["cross_first",{"Choice":0}],["cross_second",{"Choice":0}],["period_0",{"Length":14}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":21}],["kind_1",{"Choice":0}],["source_1",{"Choice":3}],["period_2",{"Length":35}],["kind_2",{"Choice":0}],["source_2",{"Choice":3}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TripleMA.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[38,198,218,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            // Saved on origin/main 834e0d769 before moving-average smoothing inputs.
            r#"{"name":"SMA","inputs":[["period",{"Length":9}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.SMA.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"EMA","inputs":[["period",{"Length":9}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.EMA.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            // Saved on origin/main 834e0d769 with twelve exponential averages.
            r#"{"name":"MA Ribbon","inputs":[["directional",{"Toggle":true}],["cross_first",{"Choice":0}],["cross_second",{"Choice":0}],["period_0",{"Length":5}],["kind_0",{"Choice":1}],["source_0",{"Choice":3}],["period_1",{"Length":10}],["kind_1",{"Choice":1}],["source_1",{"Choice":3}],["period_2",{"Length":15}],["kind_2",{"Choice":1}],["source_2",{"Choice":3}],["period_3",{"Length":22}],["kind_3",{"Choice":1}],["source_3",{"Choice":3}],["period_4",{"Length":25}],["kind_4",{"Choice":1}],["source_4",{"Choice":3}],["period_5",{"Length":30}],["kind_5",{"Choice":1}],["source_5",{"Choice":3}],["period_6",{"Length":35}],["kind_6",{"Choice":1}],["source_6",{"Choice":3}],["period_7",{"Length":40}],["kind_7",{"Choice":1}],["source_7",{"Choice":3}],["period_8",{"Length":45}],["kind_8",{"Choice":1}],["source_8",{"Choice":3}],["period_9",{"Length":50}],["kind_9",{"Choice":1}],["source_9",{"Choice":3}],["period_10",{"Length":55}],["kind_10",{"Choice":1}],["source_10",{"Choice":3}],["period_11",{"Length":60}],["kind_11",{"Choice":1}],["source_11",{"Choice":3}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MARibbon.html","plots":[{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[98,55,174,255],"width":3.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[6,3,11,16],"untagged_plots":[0,1,2,3,4,5,6,7,8,9,10,11],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"PSAR","inputs":[["initial_af",{"Number":0.03}],["af_step",{"Number":0.02}],["max_af",{"Number":0.2}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ParabolicSAR.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"MA Cross","inputs":[["cross_first",{"Choice":0}],["cross_second",{"Choice":2}],["period_0",{"Length":9}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":21}],["kind_1",{"Choice":0}],["source_1",{"Choice":3}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MACross.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[67,160,71,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"VWAP Auto Anchored","inputs":[["anchor",{"Choice":0}],["length",{"Length":5}],["source",{"Choice":5}],["percentage_bands",{"Toggle":false}],["band_multiplier",{"Number":1.0}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VwapAutoAnchored.html","plots":[{"color":[30,136,229,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[128,128,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[128,128,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[0,137,123,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[0,137,123,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,14,16],"untagged_plots":[3,4,5,6],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[4,9,4,13],"inverted_color":null,"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"Multi MA","inputs":[["cross_first",{"Choice":0}],["cross_second",{"Choice":0}],["period_0",{"Length":10}],["kind_0",{"Choice":0}],["source_0",{"Choice":3}],["period_1",{"Length":50}],["kind_1",{"Choice":0}],["source_1",{"Choice":3}],["period_2",{"Length":100}],["kind_2",{"Choice":0}],["source_2",{"Choice":3}],["period_3",{"Length":200}],["kind_3",{"Choice":0}],["source_3",{"Choice":3}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MultipleMA.html","plots":[{"color":[246,195,9,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[251,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[251,101,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[246,12,12,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,12,1,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            r#"{"name":"ZigZag","inputs":[["deviation_percent",{"Number":5.0}],["depth",{"Length":11}],["mode",{"Choice":0}],["price_labels",{"Toggle":false}],["change_labels",{"Toggle":false}],["change_mode",{"Choice":1}],["volume_labels",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ZigZag.html","plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            #[cfg(feature = "timezones")]
            r#"{"name":"Trading Sessions","inputs":[["show [0]",{"Toggle":false}],["name [0]",{"Text":"Tokyo"}],["start [0]",{"Length":540}],["end [0]",{"Length":900}],["zone [0]",{"Text":"Asia/Tokyo"}],["show [1]",{"Toggle":true}],["name [1]",{"Text":"London"}],["start [1]",{"Length":510}],["end [1]",{"Length":990}],["zone [1]",{"Text":"Europe/London"}],["show [2]",{"Toggle":true}],["name [2]",{"Text":"New York"}],["start [2]",{"Length":570}],["end [2]",{"Length":960}],["zone [2]",{"Text":"America/New_York"}],["boxes",{"Toggle":true}],["name_labels",{"Toggle":true}],["range_labels",{"Toggle":false}],["average_labels",{"Toggle":false}],["open_lines",{"Toggle":false}],["close_lines",{"Toggle":false}],["average_lines",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TradingSessions.html","plots":[{"color":[6,15,38,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[38,23,0,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[1,23,19,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":0,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,1,2,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
            #[cfg(not(feature = "timezones"))]
            r#"{"name":"Trading Sessions","inputs":[["show [0]",{"Toggle":false}],["name [0]",{"Text":"Tokyo"}],["start [0]",{"Length":540}],["end [0]",{"Length":900}],["zone [0]",{"Text":"+09:00"}],["show [1]",{"Toggle":true}],["name [1]",{"Text":"London"}],["start [1]",{"Length":510}],["end [1]",{"Length":990}],["zone [1]",{"Text":"+00:00"}],["show [2]",{"Toggle":true}],["name [2]",{"Text":"New York"}],["start [2]",{"Length":570}],["end [2]",{"Length":960}],["zone [2]",{"Text":"-05:00"}],["boxes",{"Toggle":true}],["name_labels",{"Toggle":true}],["range_labels",{"Toggle":false}],["average_labels",{"Toggle":false}],["open_lines",{"Toggle":false}],["close_lines",{"Toggle":false}],["average_lines",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TradingSessions.html","plots":[{"color":[6,15,38,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[38,23,0,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[1,23,19,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":0,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,1,2,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let mut restored = saved.create().unwrap();
            let inputs = restored.inputs();
            let follows = !matches!(saved.name.as_str(), "ZigZag" | "Trading Sessions");
            for (id, value) in &saved.inputs {
                if !follows
                    && matches!(
                        id.as_str(),
                        "calculation_symbol" | "calculation_timeframe" | "wait_for_close"
                    )
                {
                    assert!(
                        !inputs.iter().any(|input| input.id == *id),
                        "{} {id}",
                        saved.name
                    );
                    continue;
                }
                let expected = if saved.name == "Trading Sessions" {
                    let clock = |hour, minute| {
                        InputValue::TimeOfDay(
                            chrono::NaiveTime::from_hms_opt(hour, minute, 0).unwrap(),
                        )
                    };
                    match id.as_str() {
                        "start [0]" => clock(9, 0),
                        "end [0]" => clock(15, 0),
                        "start [1]" => clock(8, 30),
                        "end [1]" => clock(16, 30),
                        "start [2]" => clock(9, 30),
                        "end [2]" => clock(16, 0),
                        "zone [0]" | "zone [1]" | "zone [2]" => {
                            let InputValue::Text(zone) = value else {
                                panic!("a legacy session zone is text");
                            };
                            InputValue::TimeZone(zone.clone())
                        }
                        _ => value.clone(),
                    }
                } else {
                    value.clone()
                };
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == *id)
                        .map(|input| &input.value),
                    Some(&expected),
                    "{} {id}",
                    saved.name
                );
            }
            // Inputs added since restore what the save drew: Zig Zag labels in the line colour,
            // and the bands of one auto anchored multiplier at two and three times it, the hidden
            // pairs off.
            let upgraded = match saved.name.as_str() {
                "ZigZag" => vec![("labels_in_line_color", InputValue::Toggle(true))],
                "VWAP Auto Anchored" => vec![
                    ("show_band_1", InputValue::Toggle(true)),
                    ("show_band_2", InputValue::Toggle(false)),
                    ("show_band_3", InputValue::Toggle(false)),
                    ("band_multiplier_2", InputValue::Number(2.0)),
                    ("band_multiplier_3", InputValue::Number(3.0)),
                ],
                _ => Vec::new(),
            };
            for (id, value) in upgraded {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == id)
                        .map(|input| &input.value),
                    Some(&value),
                    "{} {id}",
                    saved.name
                );
            }
            if follows {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == "calculation_symbol")
                        .unwrap()
                        .value,
                    InputValue::Symbol(String::new()),
                    "{}",
                    saved.name
                );
            } else {
                assert!(restored.data_requests().is_empty(), "{}", saved.name);
            }
            if let Some(offset) = inputs.iter().find(|input| input.id == "plot_offset") {
                assert_eq!(offset.value, InputValue::Integer(0), "{}", saved.name);
            }
            let mut expected = saved.settings.clone();
            if saved.name == "PSAR" {
                expected.plots.truncate(1);
                expected.plot_variants.truncate(1);
            }
            assert_eq!(restored.settings(), expected, "{}", saved.name);
            assert_eq!(restored.is_visible(), saved.visible, "{}", saved.name);
            assert_eq!(Some(restored.scale()), saved.scale, "{}", saved.name);
            let mut fresh = ConfiguredStudy::new(factory.create(&saved.name).unwrap());
            if saved.name == "MA Ribbon" {
                fresh
                    .set_input(
                        "average_count",
                        InputValue::Length(saved.settings.plots.len()),
                    )
                    .unwrap();
            }
            for (id, value) in &saved.inputs {
                if fresh
                    .inputs()
                    .iter()
                    .any(|input| input.id == *id && input.value != *value)
                {
                    fresh.set_input(id, value.clone()).unwrap();
                }
            }
            // Zig Zag saves from before its extension and labels retain the former drawing.
            if saved.name == "ZigZag" {
                for (id, value) in [
                    ("extend_to_last_bar", InputValue::Toggle(false)),
                    ("price_labels", InputValue::Toggle(false)),
                    ("change_labels", InputValue::Toggle(false)),
                    ("change_mode", InputValue::Choice(1)),
                    ("volume_labels", InputValue::Toggle(false)),
                    ("labels_in_line_color", InputValue::Toggle(true)),
                ] {
                    fresh.set_input(id, value).unwrap();
                }
            }
            restored.calculate(&bars);
            fresh.calculate(&bars);
            for line in 0..restored.line_count() {
                for bar in 0..bars.len() {
                    assert_eq!(
                        restored.values().value(line, bar),
                        fresh.values().value(line, bar),
                        "{} {line} {bar}",
                        saved.name
                    );
                }
            }
            if saved.name == "MA Cross" {
                let zero = StudyTemplate::from_study(restored.as_ref())
                    .create()
                    .unwrap();
                assert_eq!(zero.plot_offset(0), 0);
                restored
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                let again = StudyTemplate::from_study(restored.as_ref())
                    .create()
                    .unwrap();
                assert_eq!(again.plot_offset(0), 2);
            }
        }
    }

    /// Guards #3898: a study whose outputs cannot follow another symbol or interval, saved with
    /// one, restores on the chart's bars and requests no other series.
    #[test]
    fn templates_with_other_bars_inputs_restore_on_the_chart_bars() {
        let factory = IndicatorFactory::new();
        for name in ["Time Price Opportunity", "Analyst price forecast"] {
            let mut saved =
                StudyTemplate::from_study(&ConfiguredStudy::new(factory.create(name).unwrap()));
            saved.inputs.retain(|(id, _)| {
                !matches!(
                    id.as_str(),
                    "calculation_symbol" | "calculation_timeframe" | "wait_for_close"
                )
            });
            let expected = saved.inputs.clone();
            saved.inputs.extend([
                ("calculation_symbol".into(), InputValue::Symbol("B".into())),
                (
                    "calculation_timeframe".into(),
                    InputValue::Timeframe(Some(crate::model::Timeframe::Week1)),
                ),
                ("wait_for_close".into(), InputValue::Toggle(false)),
            ]);
            let restored = saved.create_with(&factory).unwrap();
            assert!(restored.data_requests().is_empty(), "{name}");
            assert!(
                !restored.inputs().iter().any(|input| matches!(
                    input.id.as_str(),
                    "calculation_symbol" | "calculation_timeframe" | "wait_for_close"
                )),
                "{name}"
            );
            assert_eq!(
                StudyTemplate::from_study(restored.as_ref()).inputs,
                expected,
                "{name}"
            );
        }
    }

    /// A template restores the inputs it holds whatever the study's default has become, with every
    /// line it showed, and an input it lacks takes the value the saved inputs had before the
    /// study offered it. Values outside a narrowed input range load clamped to that range, except
    /// those of the inputs that restore as saved, which a style edit keeps and an undone edit
    /// brings back.
    /// Multi-Range Delta ranges saved with an inclusive largest size restore with the smallest
    /// limit above it that has one more decimal place, and their names write it.
    #[test]
    fn templates_saved_before_split_lengths_restore_their_values() {
        use InputValue::{Choice, Integer, Length, Number, Text, Toggle};
        let rows = [
            (
                "Double MA",
                vec![("period_1", Length(20000))],
                vec![("period_1", Length(20000))],
            ),
            (
                "MA Cross",
                vec![("period_0", Length(5000))],
                vec![("period_0", Length(5000))],
            ),
            (
                "Volume",
                vec![("period", Length(5000))],
                vec![("period", Length(5000))],
            ),
            (
                "Relative Volume at Time",
                vec![("anchor", Choice(0))],
                vec![("anchor", InputValue::Timeframe(Some(Timeframe::Day1)))],
            ),
            (
                "Relative Volume at Time",
                vec![("anchor", Choice(1))],
                vec![("anchor", InputValue::Timeframe(Some(Timeframe::Week1)))],
            ),
            (
                "Relative Volume at Time",
                vec![("anchor", Choice(2))],
                vec![("anchor", InputValue::Timeframe(Some(Timeframe::Month1)))],
            ),
            (
                "CCI",
                vec![("period", Length(20))],
                vec![("period", Length(20)), ("smoothing", Choice(0))],
            ),
            (
                "Klinger",
                vec![
                    ("short_period", Length(34)),
                    ("long_period", Length(55)),
                    ("signal_period", Length(13)),
                ],
                vec![("volume_method", Choice(1))],
            ),
            (
                "Klinger",
                vec![("volume_method", Choice(0))],
                vec![("volume_method", Choice(0))],
            ),
            (
                "%B",
                vec![("multiplier", Number(0.0))],
                vec![("multiplier", Number(0.001))],
            ),
            (
                "%B",
                vec![("multiplier", Number(80.0))],
                vec![("multiplier", Number(50.0))],
            ),
            // Saved before these ranges narrowed: restored as saved.
            (
                "BBW",
                vec![("std_dev", Number(50.5))],
                vec![("std_dev", Number(50.5)), ("original_values", Toggle(true))],
            ),
            (
                "Gaps",
                vec![
                    ("close_partially", Toggle(true)),
                    ("limit_trail", Toggle(true)),
                    ("trail_length", Length(3)),
                ],
                vec![
                    ("trail_length", Length(3)),
                    ("original_calculation", Toggle(true)),
                    ("original_zones", Toggle(true)),
                ],
            ),
            (
                "Gaps",
                vec![("close_partially", Toggle(true))],
                vec![
                    ("original_calculation", Toggle(false)),
                    ("original_zones", Toggle(true)),
                ],
            ),
            (
                "BB",
                vec![("std_dev", Number(0.0))],
                vec![("std_dev", Number(0.0))],
            ),
            (
                "BB",
                vec![("std_dev", Number(80.0))],
                vec![("std_dev", Number(80.0))],
            ),
            (
                "BBTrend",
                vec![("multiplier", Number(0.0))],
                vec![("multiplier", Number(0.0))],
            ),
            (
                "Woodies CCI",
                vec![("turbo_length", Length(1)), ("cci_length", Length(30))],
                vec![("turbo_length", Length(1)), ("cci_length", Length(30))],
            ),
            (
                "MFI",
                vec![("period", Length(5000))],
                vec![("period", Length(5000))],
            ),
            (
                "SuperTrend",
                vec![("multiplier", Number(0.005))],
                vec![("multiplier", Number(0.005))],
            ),
            (
                "LinReg Slope",
                vec![("period", Length(1))],
                vec![("period", Length(1))],
            ),
            (
                "Vortex",
                vec![("period", Length(1))],
                vec![("period", Length(1))],
            ),
            // Saved when the depth counted bars from 1, before projected pivots had a setting.
            (
                "ZigZag",
                vec![("depth", Length(1))],
                vec![("depth", Length(1)), ("projected_pivots", Toggle(true))],
            ),
            (
                "C2C Vol",
                vec![("period", Length(1)), ("trading_days", Number(0.0))],
                vec![("period", Length(1)), ("trading_days", Number(0.0))],
            ),
            (
                "Volatility Stop",
                vec![("length", Length(1)), ("multiplier", Number(0.0))],
                vec![("length", Length(1)), ("multiplier", Number(0.0))],
            ),
            (
                "ASI",
                vec![("limit_move", Number(0.05))],
                vec![("limit_move", Number(0.05))],
            ),
            (
                "Advance/Decline",
                vec![("period", Length(5000))],
                vec![("period", Length(5000))],
            ),
            (
                "VWAP",
                vec![("plot_offset", Integer(-3))],
                vec![("plot_offset", Integer(-3))],
            ),
            (
                "VWMA",
                vec![("plot_offset", Integer(-600))],
                vec![("plot_offset", Integer(-600))],
            ),
            (
                "SMI",
                vec![
                    ("period", Length(20000)),
                    ("smoothing", Length(5000)),
                    ("signal_period", Length(5000)),
                ],
                vec![
                    ("period", Length(20000)),
                    ("smoothing", Length(5000)),
                    ("signal_period", Length(5000)),
                ],
            ),
            // A pair saved apart keeps both lengths.
            (
                "SMI",
                vec![("smooth1", Length(5000)), ("smooth2", Length(6000))],
                vec![("smooth1", Length(5000)), ("smooth2", Length(6000))],
            ),
            // Saved under the earlier name.
            (
                "RankCorr",
                vec![("smoothing_deviation", Number(80.0))],
                vec![("smoothing_deviation", Number(80.0))],
            ),
            (
                "Vol Profile Session",
                vec![
                    (
                        "calculation_timeframe",
                        InputValue::Timeframe(Some(crate::model::Timeframe::Min5)),
                    ),
                    ("wait_for_close", Toggle(false)),
                ],
                vec![
                    (
                        "calculation_timeframe",
                        InputValue::Timeframe(Some(crate::model::Timeframe::Min5)),
                    ),
                    ("wait_for_close", Toggle(false)),
                ],
            ),
            (
                "SMA",
                vec![("period", Length(20))],
                vec![("period", Length(20))],
            ),
            (
                "SMA",
                vec![
                    ("smoothing_deviation", Number(0.0)),
                    ("plot_offset", Integer(-600)),
                ],
                vec![
                    ("smoothing_deviation", Number(0.0)),
                    ("plot_offset", Integer(-600)),
                ],
            ),
            (
                "EMA",
                vec![
                    ("smoothing_deviation", Number(80.0)),
                    ("plot_offset", Integer(600)),
                ],
                vec![
                    ("smoothing_deviation", Number(80.0)),
                    ("plot_offset", Integer(600)),
                ],
            ),
            (
                "RSI",
                vec![
                    ("smoothing", Choice(1)),
                    ("smoothing_deviation", Number(0.0)),
                ],
                vec![("smoothing_deviation", Number(0.0))],
            ),
            (
                "Williams %R",
                vec![("smoothing_deviation", Number(80.0))],
                vec![("smoothing_deviation", Number(80.0))],
            ),
            (
                "ADX",
                vec![("period", Length(20))],
                vec![("period", Length(20)), ("adx_smoothing", Length(20))],
            ),
            (
                "DMI",
                vec![("period", Length(20))],
                vec![("period", Length(20)), ("adx_smoothing", Length(20))],
            ),
            // Saved with both lengths, in either order.
            (
                "ADX",
                vec![("adx_smoothing", Length(20)), ("period", Length(10))],
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
            ),
            (
                "ADX",
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
            ),
            (
                "DMI",
                vec![("adx_smoothing", Length(20)), ("period", Length(10))],
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
            ),
            (
                "DMI",
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
                vec![("period", Length(10)), ("adx_smoothing", Length(20))],
            ),
            (
                "Chandelier",
                vec![("period", Length(10)), ("multiplier", Number(2.0))],
                vec![
                    ("period", Length(10)),
                    ("atr_period", Length(10)),
                    ("multiplier", Number(2.0)),
                ],
            ),
            (
                "Chandelier",
                vec![("atr_period", Length(5)), ("period", Length(10))],
                vec![("period", Length(10)), ("atr_period", Length(5))],
            ),
            (
                "MA Cross",
                vec![("period_0", Length(5))],
                vec![
                    ("period_0", Length(5)),
                    ("cross_first", Choice(1)),
                    ("cross_second", Choice(2)),
                ],
            ),
            (
                "Multi MA",
                vec![("period_0", Length(30))],
                vec![("period_0", Length(30)), ("cross_first", Choice(0))],
            ),
            // Saved before levels were labelled and sessions boxed, both on by default since, and
            // before pivots showed prices from daily bars by default.
            (
                "Pivot Points Standard",
                vec![("pivots_back", Length(2))],
                vec![
                    ("pivots_back", Length(2)),
                    ("show_labels", Toggle(false)),
                    ("show_prices", Toggle(false)),
                    ("daily_bars", Toggle(false)),
                ],
            ),
            (
                "Pivot Points Standard",
                vec![("show_labels", Toggle(true))],
                vec![
                    ("show_labels", Toggle(true)),
                    ("show_prices", Toggle(false)),
                    ("daily_bars", Toggle(false)),
                ],
            ),
            (
                "Pivot Points Standard",
                vec![("show_prices", Toggle(true))],
                vec![("show_prices", Toggle(true)), ("daily_bars", Toggle(false))],
            ),
            (
                "Projected Pivot Points",
                vec![("show_labels", Toggle(true))],
                vec![
                    ("show_labels", Toggle(true)),
                    ("show_prices", Toggle(false)),
                    ("daily_bars", Toggle(false)),
                ],
            ),
            // Session lines were solid before they had styles; saved styles restore as saved.
            // Sessions saved before boxes were tints keep their edges, no band and a separate
            // average line switch.
            (
                "Trading Sessions",
                vec![("show [0]", Toggle(true))],
                vec![
                    ("boxes", Toggle(false)),
                    ("name_labels", Toggle(false)),
                    ("open_line_style", Choice(0)),
                    ("close_line_style", Choice(0)),
                    ("average_line_style", Choice(0)),
                    ("legacy_style", Toggle(true)),
                ],
            ),
            (
                "Trading Sessions",
                vec![("boxes", Toggle(true))],
                vec![
                    ("boxes", Toggle(true)),
                    ("name_labels", Toggle(true)),
                    ("legacy_style", Toggle(true)),
                ],
            ),
            (
                "Trading Sessions",
                vec![
                    ("boxes", Toggle(true)),
                    ("open_line_style", Choice(2)),
                    ("close_line_style", Choice(1)),
                    ("average_line_style", Choice(2)),
                ],
                vec![
                    ("open_line_style", Choice(2)),
                    ("close_line_style", Choice(1)),
                    ("average_line_style", Choice(2)),
                    ("legacy_style", Toggle(true)),
                ],
            ),
            (
                "Trading Sessions",
                vec![
                    ("boxes", Toggle(true)),
                    ("open_line_style", Choice(1)),
                    ("close_line_style", Choice(1)),
                    ("average_line_style", Choice(2)),
                    ("legacy_style", Toggle(false)),
                ],
                vec![("legacy_style", Toggle(false))],
            ),
            // Saved before the midpoint had a setting, when every profile drew it, and before the
            // volume profile had settings, when its rows were shaded by the TPO value area.
            (
                "Time Price Opportunity",
                vec![("display", Choice(1))],
                vec![
                    ("display", Choice(1)),
                    ("midpoint", Toggle(true)),
                    ("volume_tpo_value_area", Toggle(true)),
                ],
            ),
            (
                "Time Price Opportunity",
                vec![("midpoint", Toggle(false))],
                vec![
                    ("midpoint", Toggle(false)),
                    ("volume_tpo_value_area", Toggle(true)),
                ],
            ),
            (
                "Time Price Opportunity",
                vec![
                    ("midpoint", Toggle(false)),
                    ("volume_tpo_value_area", Toggle(false)),
                ],
                vec![
                    ("midpoint", Toggle(false)),
                    ("volume_tpo_value_area", Toggle(false)),
                ],
            ),
            // Saved before levels could follow a period, when they were swings.
            (
                "Missed Pivot Levels",
                vec![("left", Length(5))],
                vec![("left", Length(5)), ("period", Choice(0))],
            ),
            (
                "Missed Pivot Levels",
                vec![("period", Choice(2))],
                vec![("period", Choice(2))],
            ),
            // Saved before the interval could follow the chart's, as new studies do.
            (
                "Higher Interval Candles",
                vec![("interval", Choice(15))],
                vec![("interval", Choice(15)), ("auto_interval", Toggle(false))],
            ),
            (
                "Higher Interval Candles",
                vec![("auto_interval", Toggle(true))],
                vec![("auto_interval", Toggle(true)), ("interval", Choice(14))],
            ),
            // Saved before the bars per year could be set, when every volatility used 252.
            (
                "C2C Vol",
                vec![("period", Length(20))],
                vec![("period", Length(20)), ("trading_days", Number(252.0))],
            ),
            (
                "GK Vol",
                vec![("period", Length(20))],
                vec![
                    ("period", Length(20)),
                    ("trading_days", Number(252.0)),
                    ("closed_fraction", Number(0.0)),
                ],
            ),
            (
                "GK Vol",
                vec![("closed_fraction", Number(0.25))],
                vec![("closed_fraction", Number(0.25))],
            ),
            (
                "Zero-Trend Vol",
                vec![("period", Length(20))],
                vec![("period", Length(20)), ("trading_days", Number(252.0))],
            ),
            (
                "Zero-Trend Vol",
                vec![("trading_days", Number(365.0))],
                vec![("trading_days", Number(365.0))],
            ),
            // Saved before the output could be chosen, when it was the signed direction.
            (
                "MajRule",
                vec![("period", Length(10))],
                vec![("period", Length(10)), ("mode", Choice(1))],
            ),
            // Saved as Unix milliseconds before the endpoints read as UTC dates and times.
            (
                "Vol Profile FR",
                vec![
                    ("start_time", Number(1_772_838_000_500.0)),
                    ("end_time", Number(8e15)),
                ],
                vec![
                    ("start_time", Text("2026-03-06 23:00:00.500".into())),
                    ("end_time", Text(String::new())),
                    ("legacy_fallback", Toggle(true)),
                ],
            ),
            (
                "Vol Profile Anchored",
                vec![("start_time", Number(-8e15))],
                vec![("start_time", Text(String::new()))],
            ),
            // Saved before anchored profiles counted executions by candle direction, and
            // without the lookback, then 100 bars.
            (
                "Vol Profile Auto Anchored",
                vec![("anchor", Choice(1))],
                vec![
                    ("anchor", Choice(1)),
                    ("length", Length(100)),
                    ("candle_sides", Toggle(false)),
                ],
            ),
            // Saved before the levels could extend past their profiles, and before sessions,
            // leaving out the bars outside them and rows in ticks could be chosen.
            (
                "Vol Profile Session",
                vec![("row_count", Length(30))],
                vec![
                    ("row_count", Length(30)),
                    ("extend_poc", Toggle(false)),
                    ("extend_vah", Toggle(false)),
                    ("extend_val", Toggle(false)),
                    ("sessions", Choice(0)),
                    ("hours_only", Toggle(false)),
                    ("row_ticks", Length(0)),
                ],
            ),
            // Saved when the deviation took any number from 0 up: restored at the nearer bound.
            (
                "ZigZag",
                vec![("deviation_percent", Number(0.0))],
                vec![("deviation_percent", Number(0.000_01))],
            ),
            (
                "ZigZag",
                vec![("deviation_percent", Number(150.0))],
                vec![("deviation_percent", Number(100.0))],
            ),
            #[cfg(feature = "drawings")]
            (
                "Auto Pitchfork",
                vec![("deviation_percent", Number(0.0))],
                vec![("deviation_percent", Number(0.000_01))],
            ),
            // Saved before settled pivots and level styles: reversal swings and the former levels.
            #[cfg(feature = "drawings")]
            (
                "Auto Pitchfork",
                vec![("depth", Length(10))],
                vec![
                    ("depth", Length(10)),
                    ("swing_size", Choice(0)),
                    (
                        "fork_median_color",
                        InputValue::Color(Color32::from_rgb(244, 67, 54)),
                    ),
                    (
                        "fork_color_2",
                        InputValue::Color(Color32::from_rgb(76, 175, 80)),
                    ),
                    (
                        "fork_color_6",
                        InputValue::Color(Color32::from_rgb(41, 98, 255)),
                    ),
                    ("fork_visible_6", Toggle(false)),
                    ("fork_width_2", Number(1.0)),
                ],
            ),
            // Saved before labels and the extension to the last bar, both on by default since.
            (
                "ZigZag",
                vec![("deviation_percent", Number(3.0))],
                vec![
                    ("deviation_percent", Number(3.0)),
                    ("price_labels", Toggle(false)),
                    ("change_labels", Toggle(false)),
                    ("change_mode", Choice(1)),
                    ("volume_labels", Toggle(false)),
                    ("extend_to_last_bar", Toggle(false)),
                ],
            ),
            (
                "ZigZag",
                vec![("extend_to_last_bar", Toggle(true))],
                vec![
                    ("extend_to_last_bar", Toggle(true)),
                    ("price_labels", Toggle(true)),
                ],
            ),
            // Saved before the twelve lengths were inputs.
            (
                "GMMA",
                vec![],
                vec![("periods [0]", Length(3)), ("periods [11]", Length(60))],
            ),
            // Saved before swings could be sized by price and the constructions drawn, and before
            // corrections, which keeps impulses in both directions.
            (
                "Elliott Wave",
                vec![
                    ("left", Length(2)),
                    ("right", Length(3)),
                    ("history", Length(7)),
                ],
                vec![
                    ("left", Length(2)),
                    ("right", Length(3)),
                    ("history", Length(7)),
                    ("swing_mode", Choice(0)),
                    ("swing_move", Number(5.0)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(false)),
                    ("as_drawings", Toggle(false)),
                    ("invert", Toggle(false)),
                    ("legacy_impulses", Toggle(true)),
                    ("main_waves", Toggle(false)),
                    ("keep_aged", Toggle(true)),
                    ("price_lengths", Toggle(false)),
                ],
            ),
            // Saved before corrections.
            (
                "Elliott Wave",
                vec![
                    ("swing_mode", Choice(2)),
                    ("swing_move", Number(2.5)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(false)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(true)),
                ],
                vec![
                    ("swing_mode", Choice(2)),
                    ("swing_move", Number(2.5)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(false)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(true)),
                    ("invert", Toggle(false)),
                    ("legacy_impulses", Toggle(true)),
                    ("main_waves", Toggle(false)),
                    ("keep_aged", Toggle(true)),
                    ("price_lengths", Toggle(true)),
                ],
            ),
            // Saved before main waves, which draws its sub-waves alone.
            (
                "Elliott Wave",
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(1)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                ],
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(1)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                    ("main_waves", Toggle(false)),
                    ("keep_aged", Toggle(true)),
                    ("price_lengths", Toggle(false)),
                ],
            ),
            // Saved before the age limit, and with Percent swings before percentage wave lengths.
            (
                "Elliott Wave",
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(1)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                    ("main_waves", Toggle(true)),
                ],
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(1)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                    ("main_waves", Toggle(true)),
                    ("keep_aged", Toggle(true)),
                    ("price_lengths", Toggle(false)),
                ],
            ),
            (
                "Elliott Wave",
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(2)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                    ("main_waves", Toggle(true)),
                ],
                vec![
                    ("legacy_impulses", Toggle(false)),
                    ("invert", Toggle(true)),
                    ("swing_mode", Choice(2)),
                    ("left", Length(4)),
                    ("right", Length(6)),
                    ("swing_move", Number(3.0)),
                    ("history", Length(7)),
                    ("show_developing", Toggle(true)),
                    ("projections", Toggle(true)),
                    ("as_drawings", Toggle(false)),
                    ("main_waves", Toggle(true)),
                    ("keep_aged", Toggle(true)),
                    ("price_lengths", Toggle(true)),
                ],
            ),
            // Saved without a source while the study read the close: restored on the close with
            // its Source input.
            (
                "Woodies CCI",
                vec![("turbo_length", Length(6)), ("cci_length", Length(14))],
                vec![
                    ("original_source", Toggle(true)),
                    ("turbo_length", Length(6)),
                    ("cci_length", Length(14)),
                    (
                        "source",
                        InputValue::Source(crate::studies::StudySource::Price(PriceSource::Close)),
                    ),
                ],
            ),
            // Saved while each range included its largest size: the limit is the smallest number
            // above it with one more decimal place.
            (
                "Multi-Range Delta",
                vec![
                    ("min0", Number(0.0)),
                    ("max0", Number(9.0)),
                    ("min1", Number(10.0)),
                    ("max1", Number(99.0)),
                    ("min2", Number(100.0)),
                    ("max2", Number(f64::MAX)),
                ],
                vec![
                    ("min0", Number(0.0)),
                    ("limit0", Number(9.1)),
                    ("min1", Number(10.0)),
                    ("limit1", Number(99.1)),
                    ("min2", Number(100.0)),
                    ("limit2", Number(f64::MAX)),
                ],
            ),
        ];
        let factory = IndicatorFactory::new();
        // A study saved with the former default largest sizes 9 and 99 writes the limits it
        // restores as briefly (#4064).
        let multi_range = StudyTemplate {
            name: "Multi-Range Delta".to_owned(),
            inputs: vec![
                ("max0".to_owned(), Number(9.0)),
                ("max1".to_owned(), Number(99.0)),
            ],
            settings: factory.create("Multi-Range Delta").unwrap().settings(),
            visible: true,
            scale: None,
            metric: None,
        };
        assert_eq!(
            multi_range.create().unwrap().line_names(),
            [
                "Delta [0, 9.1) lots",
                "Delta [10, 99.1) lots",
                "Delta [100, ∞) lots"
            ]
        );
        let periods = (0..10).map(|period| {
            (
                "Vol Profile Periodic",
                vec![("period", Choice(period))],
                vec![
                    ("period", Choice(period)),
                    ("extend_poc", Toggle(false)),
                    ("extend_vah", Toggle(false)),
                    ("extend_val", Toggle(false)),
                    ("period_count", Length(1)),
                    ("restart_yearly", Toggle(false)),
                    ("legacy_clock_periods", Toggle(true)),
                    ("row_ticks", Length(0)),
                ],
            )
        });
        for (name, saved, restored) in rows.into_iter().chain(periods) {
            let mut settings = factory.create(name).unwrap().settings();
            for plot in &mut settings.plots {
                plot.visible = true;
            }
            let template = StudyTemplate {
                name: name.to_owned(),
                inputs: saved
                    .into_iter()
                    .map(|(id, value)| (id.to_owned(), value))
                    .collect(),
                settings,
                visible: true,
                scale: None,
                metric: None,
            };
            let study = template.create().unwrap();
            let inputs = study.inputs();
            for (id, value) in restored {
                let input = inputs.iter().find(|input| input.id == id);
                assert_eq!(input.map(|input| &input.value), Some(&value), "{name} {id}");
            }
            // Keeping a legacy value does not admit new values outside the declared range.
            let refused = match name {
                "BBW" => Some(("std_dev", Number(51.0))),
                "Double MA" => Some(("period_1", Length(10001))),
                "MA Cross" => Some(("period_0", Length(2001))),
                "Volume" => Some(("period", Length(2001))),
                "C2C Vol" => Some(("trading_days", Number(0.5))),
                "Volatility Stop" => Some(("multiplier", Number(0.125))),
                "ASI" => Some(("limit_move", Number(0.075))),
                "Advance/Decline" => Some(("period", Length(2001))),
                "SMI" => Some(("period", Length(15001))),
                "SMA" => Some(("plot_offset", Integer(-501))),
                "EMA" => Some(("smoothing_deviation", Number(50.5))),
                "RSI" => Some(("smoothing_deviation", Number(0.0005))),
                "Williams %R" => Some(("smoothing_deviation", Number(50.5))),
                _ => None,
            };
            if let Some((id, value)) = refused {
                assert!(
                    study.clone_box().set_input(id, value.clone()).is_err(),
                    "{name}: a held value admitted {value:?}"
                );
            }
            // A style edit applies every input as it stands, which keeps its value.
            let values = |study: &dyn Indicator| {
                let inputs = study.inputs().into_iter();
                inputs
                    .map(|input| (input.id, input.value))
                    .collect::<Vec<_>>()
            };
            let mut edited = study.clone_box();
            edited
                .apply_settings(&values(study.as_ref()), study.settings())
                .unwrap();
            assert_eq!(values(edited.as_ref()), values(study.as_ref()), "{name}");
            // Undoing an edit, or cancelling its preview, brings every input back.
            let defaults: Vec<_> = (study.inputs().into_iter())
                .map(|input| (input.id, input.default))
                .collect();
            edited.apply_settings(&defaults, study.settings()).unwrap();
            edited.restore_settings(&study.snapshot_settings()).unwrap();
            assert_eq!(
                values(edited.as_ref()),
                values(study.as_ref()),
                "{name} undone"
            );
            assert!(
                (0..study.line_count())
                    .all(|line| study.plot_style(line).visible == (name != "Volume" || line < 2)),
                "{name}"
            );
        }
        // Literal defaults saved on origin/main retain their sources, styles and toggles: c629fa9da
        // for the first two, b6346e7a9 for Pivot Points Standard with prices and daily bars off.
        for (text, expected) in [
            // Saved on origin/main 18730ee82 before BandWidth's values and readouts changed.
            (
                r#"{"name":"BBW","inputs":[["period",{"Length":2}],["std_dev",{"Number":50.5}],["expansion",{"Length":2}],["contraction",{"Length":3}]],"settings":{"user_edit_enabled":true,"plot_variants":[[],[],[]],"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[121,27,35,128],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[4,77,65,128],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":3,"hidden_intervals":[]},"visible":true,"scale":"Independent"}"#,
                vec![("std_dev", Number(50.5)), ("original_values", Toggle(true))],
            ),
            (
                r#"{"name":"Cumulative Volume Index","inputs":[["advancing_symbol",{"Symbol":"ADVANCING_VOLUME"}],["declining_symbol",{"Symbol":"DECLINING_VOLUME"}],["timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.CumulativeVolumeIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                vec![("exchange", Choice(0))],
            ),
            // Saved on origin/main b6346e7a9 with every session line shown, before the lines had
            // styles and before boxes were tints: they restore solid, with edged boxes and the
            // average line on its own switch.
            (
                r#"{"name":"Trading Sessions","inputs":[["show [0]",{"Toggle":true}],["name [0]",{"Text":"Tokyo"}],["start [0]",{"TimeOfDay":"09:00"}],["end [0]",{"TimeOfDay":"15:00"}],["zone [0]",{"TimeZone":"Asia/Tokyo"}],["show [1]",{"Toggle":true}],["name [1]",{"Text":"London"}],["start [1]",{"TimeOfDay":"08:30"}],["end [1]",{"TimeOfDay":"16:30"}],["zone [1]",{"TimeZone":"Europe/London"}],["show [2]",{"Toggle":true}],["name [2]",{"Text":"New York"}],["start [2]",{"TimeOfDay":"09:30"}],["end [2]",{"TimeOfDay":"16:00"}],["zone [2]",{"TimeZone":"America/New_York"}],["boxes",{"Toggle":true}],["name_labels",{"Toggle":true}],["range_labels",{"Toggle":false}],["average_labels",{"Toggle":false}],["open_lines",{"Toggle":true}],["close_lines",{"Toggle":true}],["average_lines",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TradingSessions.html","plots":[{"color":[6,15,38,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[38,23,0,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[1,23,19,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":0,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,1,2,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![
                    ("open_line_style", Choice(0)),
                    ("close_line_style", Choice(0)),
                    ("average_line_style", Choice(0)),
                    ("legacy_style", Toggle(true)),
                ],
            ),
            (
                r#"{"name":"52W High/Low","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Week52HighLowLevels.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[233,30,99,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![("high_source", Choice(1)), ("low_source", Choice(1))],
            ),
            (
                r#"{"name":"Pivot Points Standard","inputs":[["method",{"Choice":0}],["timeframe",{"Choice":0}],["pivots_back",{"Length":15}],["show_labels",{"Toggle":true}],["show_prices",{"Toggle":false}],["label_side",{"Choice":0}],["daily_bars",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.PivotPoints.html","plots":[{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,9,0,16],"untagged_plots":[0,1,2,3,4,5,6,7,8,9,10],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![
                    ("show_prices", Toggle(false)),
                    ("daily_bars", Toggle(false)),
                ],
            ),
            // Saved on origin/main b6346e7a9 with lengths longer than an edit takes now.
            (
                r#"{"name":"SMI","inputs":[["period",{"Length":20000}],["smoothing",{"Length":5000}],["signal_period",{"Length":5000}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.StochasticMomentumIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[4,10,26,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[{"colors":[[38,88,40,128],[0,0,0,0]],"visible":true},{"colors":[[0,0,0,0],[121,27,35,128]],"visible":true}]},"visible":true,"scale":"Independent"}"#,
                vec![
                    ("period", Length(20000)),
                    ("smoothing", Length(5000)),
                    ("signal_period", Length(5000)),
                ],
            ),
            // Saved on origin/main 46b1b4b27 before the three periods were drawn together, and the
            // same save without the label inputs, from before levels were labelled: both keep their
            // single period and eleven levels.
            (
                r#"{"name":"Intraday Pivot Points","inputs":[["method",{"Choice":0}],["minutes",{"Length":60}],["show_labels",{"Toggle":true}],["show_prices",{"Toggle":false}],["label_side",{"Choice":0}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.IntradayPivotPoints.html","plots":[{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,9,0,16],"untagged_plots":[0,1,2,3,4,5,6,7,8,9,10],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![
                    ("single_period", Toggle(true)),
                    ("minutes", Length(60)),
                    ("show_labels", Toggle(true)),
                ],
            ),
            (
                r#"{"name":"Intraday Pivot Points","inputs":[["method",{"Choice":0}],["minutes",{"Length":60}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.IntradayPivotPoints.html","plots":[{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[251,140,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,9,0,16],"untagged_plots":[0,1,2,3,4,5,6,7,8,9,10],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![
                    ("single_period", Toggle(true)),
                    ("show_labels", Toggle(false)),
                ],
            ),
            // Saved on origin/main febd7e8b6 before Klinger's Method input existed.
            (
                r#"{"name":"Klinger","inputs":[["short_period",{"Length":34}],["long_period",{"Length":55}],["signal_period",{"Length":13}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.KlingerOscillator.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[67,160,71,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                vec![("volume_method", Choice(1))],
            ),
            // Saved on origin/main 67cca2e98 before chart pattern tolerances measured height, cups
            // broke out on handle lines and closes had to stay inside the boundaries.
            (
                r#"{"name":"Reversal Chart Patterns","inputs":[["pattern_filter",{"Choice":0}],["price_targets",{"Choice":0}],["strength",{"Length":3}],["min_length",{"Length":10}],["max_length",{"Length":200}],["tolerance",{"Number":3.0}],["depth",{"Number":3.0}],["handle",{"Number":50.0}],["tops_tolerance",{"Number":10.0}],["intermediate_tolerance",{"Number":10.0}],["original_calculation",{"Toggle":false}],["patterns[0]",{"Toggle":true}],["patterns[1]",{"Toggle":true}],["patterns[2]",{"Toggle":true}],["patterns[3]",{"Toggle":true}],["patterns[4]",{"Toggle":true}],["patterns[5]",{"Toggle":true}],["patterns[6]",{"Toggle":true}],["patterns[7]",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChartPatterns.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dotted","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                vec![
                    ("price_tolerance", Toggle(true)),
                    ("handle_line", Toggle(false)),
                    ("held_boundaries", Toggle(false)),
                    ("tolerance", Number(3.0)),
                ],
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let restored = saved.create().unwrap();
            assert_eq!(restored.settings(), saved.settings);
            assert_eq!(Some(restored.scale()), saved.scale);
            for (id, value) in expected {
                assert_eq!(
                    restored
                        .inputs()
                        .iter()
                        .find(|i| i.id == id)
                        .map(|i| &i.value),
                    Some(&value),
                    "{} {id}",
                    saved.name
                );
            }
            if saved.name == "Cumulative Volume Index" {
                assert_eq!(
                    restored
                        .data_requests()
                        .into_iter()
                        .map(|r| r.symbol)
                        .collect::<Vec<_>>(),
                    ["ADVANCING_VOLUME", "DECLINING_VOLUME"]
                );
            }
        }

        // A new study reads the close with its Source input hidden, also once saved and restored.
        let captured = StudyTemplate::from_study(&ConfiguredStudy::new(Box::new(
            crate::studies::WoodiesCCI::default(),
        )));
        let restored = captured.create().unwrap();
        let inputs = restored.inputs();
        assert_eq!(
            restored.source(),
            Some(crate::studies::StudySource::Price(PriceSource::Close))
        );
        let input = |id: &str| inputs.iter().find(|input| input.id == id);
        assert_eq!(
            input("original_source").map(|input| &input.value),
            Some(&Toggle(false))
        );
        assert!(!input("source").unwrap().is_shown(&inputs));

        // Literal saves captured on origin/main cf9bdb1e4, without and with an explicit close,
        // and on 6a0c8346b on the typical price. Each keeps its source with its Source input
        // shown, its other inputs, plot styles and scale.
        for (text, price) in [
            (
                r#"{"name":"Woodies CCI","inputs":[["turbo_length",{"Length":6}],["cci_length",{"Length":14}],["down_color",{"Color":[244,67,54,255]}],["transition_color",{"Color":[244,67,54,255]}],["neutral_color",{"Color":[244,67,54,255]}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.WoodiesCCI.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"Histogram","visible":true},{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Solid","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                PriceSource::Close,
            ),
            (
                r#"{"name":"Woodies CCI","inputs":[["turbo_length",{"Length":6}],["cci_length",{"Length":14}],["down_color",{"Color":[244,67,54,255]}],["transition_color",{"Color":[244,67,54,255]}],["neutral_color",{"Color":[244,67,54,255]}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.WoodiesCCI.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"Histogram","visible":true},{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Solid","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                PriceSource::Close,
            ),
            (
                r#"{"name":"Woodies CCI","inputs":[["turbo_length",{"Length":6}],["cci_length",{"Length":14}],["down_color",{"Color":[244,67,54,255]}],["transition_color",{"Color":[244,67,54,255]}],["neutral_color",{"Color":[244,67,54,255]}],["source",{"Source":{"Price":"HLC3"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.WoodiesCCI.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"Histogram","visible":true},{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Solid","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dotted","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                PriceSource::HLC3,
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let restored = saved.create().unwrap();
            let inputs = restored.inputs();
            let input = |id: &str| inputs.iter().find(|input| input.id == id);
            assert_eq!(
                input("source").map(|input| &input.value),
                Some(&InputValue::Source(crate::studies::StudySource::Price(
                    price
                )))
            );
            assert!(input("source").unwrap().is_shown(&inputs));
            assert_eq!(
                input("original_source").map(|input| &input.value),
                Some(&Toggle(true))
            );
            for (id, value) in &saved.inputs {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == *id)
                        .map(|input| &input.value),
                    Some(value),
                    "Woodies CCI {id}"
                );
            }
            assert_eq!(restored.settings(), saved.settings);
            assert_eq!(Some(restored.scale()), saved.scale);
        }

        // Saved on origin/main cb4b12f34 before Gaps' Fill state and trail limit rule changed, with
        // the trail limit on and off, and a new study saved on origin/main 14d943a31, which holds
        // the hidden original_calculation flag off. Each restores with the hidden original_zones
        // flag on and draws the zones it drew, edged at their top and bottom only; only the
        // limited save keeps the earlier trail limit rule.
        let limited = r#"{"name":"Gaps","inputs":[["close_partially",{"Toggle":true}],["max_gaps",{"Length":15}],["deviation",{"Number":30.0}],["limit_trail",{"Toggle":true}],["trail_length",{"Length":3}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Gaps.html","plots":[{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let unlimited = limited.replace(
            r#"["limit_trail",{"Toggle":true}]"#,
            r#"["limit_trail",{"Toggle":false}]"#,
        );
        let current = r#"{"name":"Gaps","inputs":[["close_partially",{"Toggle":false}],["max_gaps",{"Length":15}],["deviation",{"Number":30.0}],["limit_trail",{"Toggle":false}],["trail_length",{"Length":300}],["original_calculation",{"Toggle":false}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Gaps.html","plots":[{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[{"name":"Fill","color":[11,26,12,38],"width":1.0}],[{"name":"Fill","color":[36,8,10,38],"width":1.0}]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        for (case, text, trail_length, original_calculation) in [
            ("limited", limited, 3, true),
            ("unlimited", unlimited.as_str(), 3, false),
            ("current", current, 300, false),
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let restored = saved.create().unwrap();
            let inputs = restored.inputs();
            for (id, value) in [
                ("trail_length", Length(trail_length)),
                ("original_calculation", Toggle(original_calculation)),
                ("original_zones", Toggle(true)),
            ] {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == id)
                        .map(|input| &input.value),
                    Some(&value),
                    "Gaps {case} {id}"
                );
            }
            assert!(!restored.zones_outlined(), "Gaps {case} outlined");
            assert_eq!(Some(restored.scale()), saved.scale);
        }

        // Saved on main 7c5548b22 before VWMA's offset range narrowed. Its saved value,
        // styles and input ids survive restoration unchanged.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"VWMA","inputs":[["period",{"Length":20}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":-600}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VWMA.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(
            StudyTemplate::from_study(restored.as_ref()).inputs,
            saved.inputs
        );
        assert_eq!(restored.settings(), saved.settings);

        // Literal study saved on main before Hours existed: all saved inputs and styles stay,
        // and the trading day remains selected with its extended hours split.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["row_ticks",{"Length":0}],["value_area",{"Number":70.0}],["split_sessions",{"Toggle":true}],["single_prints",{"Toggle":false}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["display",{"Choice":0}],["sessions",{"Choice":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let study = saved.create().unwrap();
        assert_eq!(study.settings(), saved.settings);
        let inputs = study.inputs();
        for (id, value) in saved
            .inputs
            .iter()
            .chain(&[("hours".to_owned(), Choice(0))])
        {
            assert_eq!(
                inputs
                    .iter()
                    .find(|input| input.id == *id)
                    .map(|input| &input.value),
                Some(value),
                "Time Price Opportunity {id}"
            );
        }

        // Literal single-period saves retain their lengths, plot visibility and styles.
        for text in [
            r#"{"name":"ADX","inputs":[["period",{"Length":20}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ADX.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
            r#"{"name":"DMI","inputs":[["period",{"Length":20}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.DirectionalMovement.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[245,0,87,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
            r#"{"name":"Chandelier","inputs":[["period",{"Length":10}],["multiplier",{"Number":3.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChandelierExit.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let study = saved.create().unwrap();
            assert_eq!(study.settings(), saved.settings, "{}", saved.name);
            assert_eq!(Some(study.scale()), saved.scale, "{}", saved.name);
            let inputs = study.inputs();
            let (other, period) = if saved.name == "Chandelier" {
                ("atr_period", 10)
            } else {
                ("adx_smoothing", 20)
            };
            for id in ["period", other] {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == id)
                        .map(|input| &input.value),
                    Some(&Length(period)),
                    "{} {id}",
                    saved.name
                );
            }
        }

        // Literal Seasonality saves keep their year, colours and table position: one from before
        // its display inputs at the lower right, one from before its Positive colour input, whose
        // Expected plot coloured rising months.
        for (text, year, positive, negative, position) in [
            (
                r#"{"name":"Seasonality","inputs":[["start_year",{"Integer":1900}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Seasonality.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[1,10,8,16],"untagged_plots":[0,1,2,3,4],"price_line_plots":[],"plot_variants":[[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[2,31,26,51],"inverted_color":[48,11,14,51],"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#,
                1900,
                Color32::from_rgb(41, 98, 255),
                Color32::from_rgb(242, 55, 69),
                crate::studies::TablePosition::BottomRight,
            ),
            (
                r#"{"name":"Seasonality","inputs":[["start_year",{"Integer":2015}],["ignored_months",{"Text":""}],["negative_color",{"Color":[242,54,69,255]}],["color_cutoff",{"Number":10.0}],["show_averages",{"Toggle":true}],["show_std_dev",{"Toggle":true}],["show_positive",{"Toggle":true}],["table_position",{"Choice":7}],["table_width",{"Number":0.0}],["table_height",{"Number":0.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Seasonality.html","plots":[{"color":[255,0,255,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Dashed","plot_type":"JoinedStepLine","visible":true},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[120,123,134,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[1,10,8,16],"untagged_plots":[0,1,2,3,4],"price_line_plots":[],"plot_variants":[[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[2,31,26,51],"inverted_color":[48,11,14,51],"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#,
                2015,
                Color32::from_rgb(255, 0, 255),
                Color32::from_rgb(242, 54, 69),
                crate::studies::TablePosition::BottomCenter,
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(text).unwrap();
            let mut study = saved.create().unwrap();
            let inputs = study.inputs();
            for (id, value) in [
                ("start_year", InputValue::Integer(year)),
                ("positive_color", InputValue::Color(positive)),
                ("negative_color", InputValue::Color(negative)),
            ] {
                assert_eq!(
                    inputs
                        .iter()
                        .find(|input| input.id == id)
                        .map(|input| &input.value),
                    Some(&value),
                    "Seasonality from {year} {id}"
                );
            }
            assert_eq!(study.settings(), saved.settings);
            // January 2021 rises 12%, past the cutoff: the full positive colour.
            let bars = [(2020, 12, 100.0), (2021, 1, 112.0)].map(|(year, month, close)| {
                Bar::new(
                    Utc.with_ymd_and_hms(year, month, 28, 0, 0, 0).unwrap(),
                    close,
                    close,
                    close,
                    close,
                    1.0,
                )
            });
            study.calculate(&bars);
            let table = study.table().unwrap();
            assert_eq!(
                (table.position, table.width, table.height),
                (position, None, None)
            );
            assert_eq!(table.cell_colors[1][1], positive);
        }

        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Vol Profile Periodic","inputs":[["row_count",{"Length":30}],["value_area",{"Number":70.0}],["row_size",{"Number":0.0}],["row_ticks",{"Length":0}],["display",{"Choice":1}],["source_interval",{"Timeframe":null}],["feed_source",{"Toggle":true}],["period_count",{"Length":1}],["period",{"Choice":1}],["restart_yearly",{"Toggle":false}],["width",{"Number":30.0}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfilePeriodic.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[4,16,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        for legacy in [
            saved.clone(),
            StudyTemplate {
                inputs: saved
                    .inputs
                    .iter()
                    .filter(|(id, _)| id != "restart_yearly")
                    .cloned()
                    .collect(),
                ..saved
            },
        ] {
            let restored = legacy.create().unwrap();
            assert_eq!(
                restored
                    .inputs()
                    .into_iter()
                    .find(|input| input.id == "restart_yearly")
                    .unwrap()
                    .value,
                Toggle(false)
            );
        }

        let hd: StudyTemplate = serde_json::from_str(r#"{"name":"Vol Profile Session HD","inputs":[["sessions",{"Choice":3}],["session_start",{"Length":570}],["session_end",{"Length":960}],["show_values",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfileSessionHd.html","plots":[{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"StepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"StepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"StepLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[4,16,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let study = hd.create().unwrap();
        assert_eq!(study.name(), "Vol Profile Session HD");
        assert!(!study.inputs().iter().any(|input| input.id == "row_count"));
        assert_eq!(
            study
                .inputs()
                .iter()
                .find(|input| input.id == "volume_source")
                .unwrap()
                .value,
            InputValue::Choice(1)
        );
        let template = StudyTemplate::from_study(study.as_ref());
        let restored =
            serde_json::from_str::<StudyTemplate>(&serde_json::to_string(&template).unwrap())
                .unwrap()
                .create()
                .unwrap();
        assert_eq!(
            serde_json::to_value(StudyTemplate::from_study(restored.as_ref())).unwrap(),
            serde_json::to_value(template).unwrap()
        );

        // A chart save of an anchored profile from before tick heights and width were inputs
        // keeps its settings and inputs and takes the defaults of both.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Vol Profile Session","inputs":[["row_count",{"Length":30}],["value_area",{"Number":70.0}],["row_size",{"Number":0.0}],["row_ticks",{"Length":0}],["display",{"Choice":1}],["source_interval",{"Timeframe":null}],["feed_source",{"Toggle":true}],["adaptive_rows",{"Toggle":false}],["sessions",{"Choice":0}],["session_start",{"Length":0}],["session_end",{"Length":0}],["session_zone",{"Text":""}],["hours_only",{"Toggle":false}],["width",{"Number":30.0}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfileSession.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[4,16,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let restored = saved.create().unwrap();
        for (id, expected) in [
            ("previous_levels", InputValue::Toggle(false)),
            ("untested_poc", InputValue::Toggle(false)),
            ("level_labels", InputValue::Toggle(false)),
            ("custom_sessions", InputValue::Choice(0)),
            ("session_overlap", InputValue::Choice(0)),
            ("clip_hours", InputValue::Toggle(false)),
            ("legacy_value_area", InputValue::Toggle(true)),
            ("volume_source", InputValue::Choice(1)),
        ] {
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .unwrap()
                    .value,
                expected
            );
        }

        let mut expected = saved.settings.clone();
        expected.plots = (0..3)
            .map(|line| crate::studies::VolProfileSession::default().plot_style(line))
            .collect();
        expected.plot_variants = vec![vec![]; 3];
        assert_eq!(restored.settings(), expected);
        for (id, value) in &saved.inputs {
            let value = match (id.as_str(), value) {
                ("session_start" | "session_end", InputValue::Length(0)) => {
                    InputValue::TimeOfDay(NaiveTime::MIN)
                }
                ("session_zone", InputValue::Text(zone)) => InputValue::TimeZone(zone.clone()),
                (_, value) => value.clone(),
            };
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| &input.id == id)
                    .map(|input| &input.value),
                Some(&value),
                "{id}"
            );
        }
        assert_eq!(
            restored
                .inputs()
                .iter()
                .find(|input| input.id == "whole_tick_rows")
                .unwrap()
                .value,
            Toggle(false)
        );
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Vol Profile Anchored","inputs":[["row_count",{"Length":30}],["value_area",{"Number":70.0}],["row_size",{"Number":0.0}],["display",{"Choice":1}],["source_interval",{"Timeframe":null}],["feed_source",{"Toggle":true}],["start_time",{"Text":""}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfileAnchored.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[4,16,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        // Literal saves keep their source selection after advertised history arrives.
        for name in [
            "Vol Profile VR",
            "Vol Profile FR",
            "Vol Profile Session",
            "Vol Profile Session HD",
            "Vol Profile Periodic",
            "Vol Profile Anchored",
            "Vol Profile Auto Anchored",
        ] {
            use crate::model::{Bar, BarClock, Instrument, ProfileResolution, Timeframe};
            use crate::studies::{StudyData, StudyDataRequest};
            let mut legacy = saved.clone();
            legacy.name = name.into();
            legacy.inputs.retain(|(id, _)| {
                id != "start_time" || name == "Vol Profile Anchored" || name == "Vol Profile FR"
            });
            if name == "Vol Profile Session HD" {
                legacy
                    .inputs
                    .retain(|(id, _)| !matches!(id.as_str(), "row_count" | "row_size"));
            }
            let at = chrono::DateTime::UNIX_EPOCH;
            let bars = [
                Bar::new(at, 100.0, 110.0, 100.0, 105.0, 100.0),
                Bar::new(
                    at + chrono::TimeDelta::hours(1),
                    100.0,
                    110.0,
                    100.0,
                    105.0,
                    100.0,
                ),
            ];
            let fine = [
                Bar::new(at, 100.0, 100.9, 100.0, 100.5, 70.0),
                Bar::new(
                    at + chrono::TimeDelta::minutes(30),
                    109.5,
                    110.0,
                    109.1,
                    109.5,
                    30.0,
                ),
            ];
            let request = StudyDataRequest {
                symbol: String::new(),
                timeframe: Some(Timeframe::Min30),
                metric: None,
            };
            for mode in [0, 1, 2] {
                let mut record = legacy.clone();
                if mode == 1 {
                    record.inputs.push((
                        "source_interval".into(),
                        InputValue::Timeframe(Some(Timeframe::Min30)),
                    ));
                }
                let mut study = record.create().unwrap();
                study.set_timeframe(Timeframe::Hour1);
                let mut instrument =
                    Instrument::new("X").with_supported_timeframes([Timeframe::Min30]);
                if mode == 2 {
                    instrument = instrument
                        .with_profile_resolutions([ProfileResolution::new(Timeframe::Min30, None)]);
                }
                study.set_instrument(Some(&instrument));
                study.calculate(&bars);
                study.set_visible_range(0..2);
                let before = study.volume_profiles(0..2)[0].profile.volume().to_vec();
                study.update_data(
                    &bars,
                    0,
                    &[StudyData {
                        request: request.clone(),
                        bars: &fine,
                        clock: BarClock::new(Timeframe::Min30),
                        instrument: None,
                        timeframe: Timeframe::Min30,
                        chart: None,
                    }],
                );
                let after = study.volume_profiles(0..2)[0].profile.volume().to_vec();
                if mode == 0 {
                    assert_eq!(after, before, "saved source: {name}");
                    let saved_again = StudyTemplate::from_study(study.as_ref());
                    assert_eq!(
                        StudyTemplate::from_study(saved_again.create().unwrap().as_ref()).inputs,
                        saved_again.inputs
                    );
                } else {
                    assert_ne!(
                        after, before,
                        "explicit or suggested source: {name}, {mode}"
                    );
                }
            }
            let fresh = crate::studies::IndicatorFactory::default()
                .create(name)
                .unwrap();
            let mut restored = StudyTemplate::from_study(fresh.as_ref()).create().unwrap();
            restored.set_timeframe(Timeframe::Hour1);
            restored.set_instrument(Some(
                &Instrument::new("X").with_supported_timeframes([Timeframe::Min30]),
            ));
            restored.calculate(&bars);
            restored.set_visible_range(0..2);
            assert_eq!(restored.data_requests(), [request], "new source: {name}");
        }
        let study = saved.create().unwrap();
        for id in ["candle_sides", "exact_opacity"] {
            assert_eq!(
                study
                    .inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .map(|input| &input.value),
                Some(&InputValue::Toggle(false)),
                "older profile save: {id}"
            );
        }
        let hourly = |from: chrono::DateTime<Utc>, count| -> Vec<_> {
            (0..count)
                .map(|hour| {
                    let time = from + chrono::TimeDelta::hours(hour);
                    Bar::new(time, 100.0, 110.0, 100.0, 105.0, 100.0)
                })
                .collect()
        };
        // Saved before minute and hour periods restarted each year: 30-hour profiles still
        // span the year end.
        let periodic: StudyTemplate = serde_json::from_str(r#"{"name":"Vol Profile Periodic","inputs":[["row_count",{"Length":24}],["value_area",{"Number":70.0}],["row_size",{"Number":0.0}],["row_ticks",{"Length":0}],["whole_tick_rows",{"Toggle":true}],["display",{"Choice":1}],["source_interval",{"Timeframe":null}],["feed_source",{"Toggle":true}],["advertised_source",{"Toggle":true}],["candle_sides",{"Toggle":false}],["exact_opacity",{"Toggle":false}],["period_count",{"Length":30}],["period",{"Choice":9}],["restart_yearly",{"Toggle":true}],["width",{"Number":30.0}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}],["show_rows",{"Toggle":true}],["up_color",{"Color":[0,81,91,110]}],["down_color",{"Color":[101,13,43,110]}],["va_up_color",{"Color":[0,120,136,163]}],["va_down_color",{"Color":[149,19,63,163]}],["show_poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["show_vah",{"Toggle":false}],["vah_color",{"Color":[64,254,0,128]}],["show_val",{"Toggle":false}],["val_color",{"Color":[64,254,0,128]}],["placement",{"Choice":0}],["show_values",{"Toggle":false}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfilePeriodic.html","plots":[{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,10,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let mut periodic = periodic.create().unwrap();
        periodic.set_timeframe(Timeframe::Hour1);
        periodic.calculate(&hourly("2025-12-30T00:00:00Z".parse().unwrap(), 80));
        assert_eq!(
            periodic
                .volume_profiles(0..80)
                .into_iter()
                .map(|profile| profile.bars)
                .collect::<Vec<_>>(),
            [0..12, 12..42, 42..72, 72..80]
        );
        // Saved before fixed range profiles chose their interval by span: two hourly bars
        // still read the advertised interval nearest the chart's 10-minute detail.
        let fixed: StudyTemplate = serde_json::from_str(r#"{"name":"Vol Profile FR","inputs":[["row_count",{"Length":24}],["value_area",{"Number":70.0}],["row_size",{"Number":0.0}],["row_ticks",{"Length":0}],["whole_tick_rows",{"Toggle":true}],["display",{"Choice":1}],["source_interval",{"Timeframe":null}],["feed_source",{"Toggle":true}],["advertised_source",{"Toggle":true}],["candle_sides",{"Toggle":false}],["exact_opacity",{"Toggle":false}],["start_time",{"Text":"2026-03-02 00:00:00"}],["end_time",{"Text":""}],["extend_right",{"Toggle":false}],["width",{"Number":30.0}],["show_rows",{"Toggle":true}],["up_color",{"Color":[0,81,91,110]}],["down_color",{"Color":[101,13,43,110]}],["va_up_color",{"Color":[0,120,136,163]}],["va_down_color",{"Color":[149,19,63,163]}],["show_poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["show_vah",{"Toggle":false}],["vah_color",{"Color":[64,254,0,128]}],["show_val",{"Toggle":false}],["val_color",{"Color":[64,254,0,128]}],["placement",{"Choice":0}],["show_values",{"Toggle":false}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolProfileFixed.html","plots":[{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,10,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let mut fixed = fixed.create().unwrap();
        fixed.set_timeframe(Timeframe::Hour1);
        fixed.set_instrument(Some(
            &crate::model::Instrument::new("X")
                .with_supported_timeframes([Timeframe::Min1, Timeframe::Min5]),
        ));
        fixed.calculate(&hourly("2026-03-02T00:00:00Z".parse().unwrap(), 2));
        assert_eq!(
            fixed
                .data_requests()
                .iter()
                .map(|request| request.timeframe)
                .collect::<Vec<_>>(),
            [Some(Timeframe::Min5)]
        );
        let mut expected_settings = saved.settings.clone();
        expected_settings.plots = (0..3)
            .map(|line| crate::studies::VolProfileSession::default().plot_style(line))
            .collect();
        expected_settings.plot_variants = vec![vec![]; 3];
        assert_eq!(study.settings(), expected_settings);
        assert!(study.settings().plots.iter().all(|plot| !plot.visible));
        let inputs = study.inputs();
        let value = |id: &str| {
            inputs
                .iter()
                .find(|input| input.id == id)
                .map(|input| &input.value)
        };
        for (id, kept) in &saved.inputs {
            assert_eq!(value(id), Some(kept), "{id}");
        }
        assert_eq!(value("whole_tick_rows"), Some(&Toggle(false)));
        assert_eq!(value("row_ticks"), Some(&Length(0)));
        assert_eq!(value("width"), Some(&Number(30.0)));
        for (id, expected) in [
            ("show_rows", Toggle(true)),
            ("show_poc", Toggle(true)),
            ("show_vah", Toggle(false)),
            ("show_val", Toggle(false)),
            ("poc_color", InputValue::Color(Color32::PLACEHOLDER)),
            ("vah_color", InputValue::Color(Color32::PLACEHOLDER)),
            ("val_color", InputValue::Color(Color32::PLACEHOLDER)),
        ] {
            assert_eq!(value(id), Some(&expected), "{id}");
        }
        let mut edited = study.clone_box();
        edited
            .set_input("up_color", InputValue::Color(Color32::BLUE))
            .unwrap();
        let mut settings = edited.settings();
        settings.plots[0].visible = true;
        edited.apply_settings(&[], settings).unwrap();
        let template = StudyTemplate::from_study(edited.as_ref());
        let encoded = serde_json::to_string(&template).unwrap();
        let restored = serde_json::from_str::<StudyTemplate>(&encoded)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(
            serde_json::to_value(StudyTemplate::from_study(restored.as_ref())).unwrap(),
            serde_json::to_value(template).unwrap()
        );

        // A Zig Zag as a chart saved it before the extension and the new label defaults.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"ZigZag","inputs":[["deviation_percent",{"Number":3.0}],["depth",{"Length":10}],["mode",{"Choice":0}],["price_labels",{"Toggle":true}],["change_labels",{"Toggle":true}],["change_mode",{"Choice":1}],["volume_labels",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ZigZag.html","plots":[{"color":[41,98,255,255],"width":2.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let study = saved.create().unwrap();
        assert_eq!(study.settings(), saved.settings);
        let inputs = study.inputs();
        for (id, kept) in [
            ("deviation_percent", Number(3.0)),
            ("depth", Length(10)),
            ("projected_pivots", Toggle(true)),
            ("price_labels", Toggle(true)),
            ("change_labels", Toggle(true)),
            ("change_mode", Choice(1)),
            ("volume_labels", Toggle(false)),
            ("extend_to_last_bar", Toggle(false)),
        ] {
            let input = inputs.iter().find(|input| input.id == id);
            assert_eq!(input.map(|input| &input.value), Some(&kept), "ZigZag {id}");
        }
    }

    /// A Correlation Coefficient as a chart saved it before it opened as an area: a line with its
    /// zero guide alone, here dotted, 3 px wide and orange with its value line.
    const CORRELATION_ZERO_GUIDE: &str = r#"{"name":"Correlation Coefficient","inputs":[["symbol_0",{"Symbol":""}],["source_0",{"Choice":3}],["symbol_1",{"Symbol":""}],["source_1",{"Choice":3}],["length",{"Length":20}],["log_returns",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.Correlation.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[255,152,0,255],"pattern":"Dotted","width":3.0,"visible":true,"price_line":true}],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[0],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;

    /// An RSI, a VWAP, an auto anchored VWAP and a Correlation Coefficient saved before their
    /// defaults gained an average, bands, and an area restore with the plots and guides they had,
    /// and a Rank Correlation saved before it had an average, levels and a filled band, and a
    /// Majority Rule saved before its guide at 50, restore without them. So do an SMI, a
    /// Stochastic RSI and a Connors RSI saved before their guides, a Stochastic saved before its
    /// guides had styles, a Donchian channel saved before its band, a Moving Average Channel saved
    /// before its band had a style and a band saved with its boundary plots hidden before it
    /// could be drawn without them. A Technical Ratings saved with its guides at 0.5 and -0.5, or
    /// without guides, keeps them and adds those at 1 and -1 hidden. Studies whose default colours
    /// changed keep the saved ones. Older per-bar studies keep
    /// the colours and widths they drew before every state had its own style control. Renamed
    /// input labels retain the ids, values and styles of the saved studies. Booker Reversal and
    /// Ziv Ghost Pivots saved before their marks changed keep their colours and crosses, and
    /// Booker levels saved as whole numbers restore as the same decimals. A Parabolic SAR saved
    /// with its two trend plots restores one, as the chart showed it. A Lunar Phases saved before
    /// it tinted the waxing and waning bars restores its circles as saved and the tints hidden,
    /// and saving it again keeps them so.
    #[test]
    fn saved_studies_keep_the_plots_they_had_before_their_defaults_gained_more() {
        // Literal defaults saved on origin/main 834e0d769, before interval anchors and smoothing.
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Volume","inputs":[["period",{"Length":9}],["average",{"Choice":0}],["show_average",{"Toggle":false}],["color_rule",{"Choice":0}],["overlay",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.Volume.html","plots":[{"color":[19,83,77,128],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[120,42,40,128],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[1,5,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#).unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(&restored.settings().plots[..3], saved.settings.plots);
        assert_eq!(restored.settings().plots.len(), 4);
        assert!(!restored.plot_style(3).visible);
        for (id, expected) in [
            ("period", InputValue::Length(9)),
            ("smoothing", InputValue::Choice(0)),
        ] {
            assert_eq!(
                restored
                    .inputs()
                    .iter()
                    .find(|input| input.id == id)
                    .map(|input| &input.value),
                Some(&expected)
            );
        }
        let saved: StudyTemplate = serde_json::from_str(r#"{"name":"Relative Volume at Time","inputs":[["anchor",{"Choice":0}],["length",{"Length":10}],["mode",{"Choice":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.RelativeVolumeAtTime.html","plots":[{"color":[23,53,24,77],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[60,62,67,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[1,3,2,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#).unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(restored.settings(), saved.settings);
        assert_eq!(
            restored
                .inputs()
                .iter()
                .find(|input| input.id == "anchor")
                .map(|input| &input.value),
            Some(&InputValue::Timeframe(Some(Timeframe::Day1)))
        );

        for anchors in [
            [InputValue::Choice(0), InputValue::Choice(0)],
            [InputValue::Choice(0), InputValue::Choice(1)],
            [InputValue::Choice(0), InputValue::Choice(3)],
            [InputValue::Choice(0), InputValue::Choice(usize::MAX)],
            [
                InputValue::Timeframe(Some(Timeframe::Day1)),
                InputValue::Timeframe(Some(Timeframe::Day1)),
            ],
            [
                InputValue::Timeframe(Some(Timeframe::Day1)),
                InputValue::Timeframe(Some(Timeframe::Week1)),
            ],
            [
                InputValue::Timeframe(None),
                InputValue::Timeframe(Some(Timeframe::Day1)),
            ],
            [
                InputValue::Choice(0),
                InputValue::Timeframe(Some(Timeframe::Day1)),
            ],
        ] {
            for pair in [anchors.clone(), [anchors[1].clone(), anchors[0].clone()]] {
                let mut invalid = saved.clone();
                invalid.inputs.retain(|(id, _)| id != "anchor");
                invalid
                    .inputs
                    .extend(pair.clone().map(|value| ("anchor".to_owned(), value)));
                assert!(
                    matches!(invalid.create(), Err(crate::studies::StudyError::InvalidInput { id, .. }) if id == "anchor"),
                    "duplicate anchors {pair:?}"
                );
            }
        }

        // A metric descriptor saved before plot declarations and the Symbol input keeps its look.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Open interest","inputs":[],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedStepLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent","metric":{"id":"oi","name":"Open interest","unit":"","format":"Volume"}}"#,
        ).unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(restored.settings(), saved.settings);
        assert_eq!(Some(restored.scale()), saved.scale);
        assert_eq!(
            restored.metric().unwrap().plot,
            crate::data::MetricPlot::StepLine
        );
        assert_eq!(restored.metric().unwrap().colors, None);
        assert_eq!(restored.data_requests()[0].symbol, "");
        let symbol = restored
            .inputs()
            .into_iter()
            .find(|input| input.id == "symbol")
            .unwrap();
        assert_eq!(symbol.value, InputValue::Symbol(String::new()));
        assert_eq!(symbol.default, symbol.value);
        let again = StudyTemplate::from_study(restored.as_ref())
            .create()
            .unwrap();
        assert_eq!(again.settings(), saved.settings);

        // This Knoxville template was saved before price lines and before the window rule. It
        // keeps its inputs and styles, without pivot sides and on the price scale, with lines
        // off; enabling them and saving again retains that choice.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Knoxville Divergence","inputs":[["momentum_period",{"Length":1}],["rsi_period",{"Length":2}],["left",{"Length":1}],["right",{"Length":1}],["lookback",{"Length":10}],["oversold",{"Length":30}],["overbought",{"Length":70}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.KnoxvilleDivergence.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        ).unwrap();
        let bars =
            crate::studies::builtin::hlc_bars(&[10.0, 8.0, 9.0, 7.5, 8.5].map(|c| (c, c, c)));
        let mut restored = saved.create().unwrap();
        restored.calculate(&bars);
        assert_eq!(restored.settings().plots, saved.settings.plots);
        let inputs = restored.inputs();
        for (id, value) in [
            ("momentum_period", InputValue::Length(1)),
            ("rsi_period", InputValue::Length(2)),
            ("lookback", InputValue::Length(10)),
            ("oversold", InputValue::Length(30)),
            ("overbought", InputValue::Length(70)),
            ("price_lines", InputValue::Toggle(false)),
        ] {
            assert_eq!(
                inputs
                    .iter()
                    .find(|input| input.id == id)
                    .map(|input| &input.value),
                Some(&value),
                "{id}"
            );
        }
        assert!(
            !inputs
                .iter()
                .any(|input| matches!(input.id.as_str(), "left" | "right"))
        );
        assert!(restored.is_overlay());
        assert_eq!(restored.scale(), StudyScale::Main);
        assert!(restored.pane().levels.is_empty());
        assert!(
            !restored.plot_style(0).visible,
            "momentum is only a legend readout"
        );
        assert_eq!(restored.values().value(0, 3), Some(-1.5));
        assert_eq!(restored.values().value(1, 3), Some(7.5));
        assert_eq!(restored.values().value(1, 4), None);
        assert!(restored.price_segments().is_empty());
        restored
            .set_input("price_lines", InputValue::Toggle(true))
            .unwrap();
        restored.calculate(&bars);
        let mut again = StudyTemplate::from_study(restored.as_ref())
            .create()
            .unwrap();
        again.calculate(&bars);
        let mut fresh = crate::studies::KnoxvilleDivergence::default();
        for (id, value) in [("momentum_period", 1), ("rsi_period", 2), ("lookback", 10)] {
            fresh.set_input(id, InputValue::Length(value)).unwrap();
        }
        let mut fresh = ConfiguredStudy::new(Box::new(fresh));
        fresh.calculate(&bars);
        assert_eq!(
            fresh.price_segments(),
            [crate::studies::StudySegment {
                start_bar: 1,
                start_price: 8.0,
                end_bar: 3,
                end_price: 7.5,
                plot: 1,
            }]
        );
        assert_eq!(restored.price_segments(), fresh.price_segments());
        assert_eq!(again.price_segments(), fresh.price_segments());

        // Chart saves made before the input labels changed keep every saved id, value and
        // style while the editor describes the three study-local controls distinctly.
        for (saved, id, label) in [
            // Literal default study captured on origin/main 04d6d16e7, before period pivots.
            (
                r#"{"name":"Missed Pivot Levels","inputs":[["left",{"Length":10}],["right",{"Length":10}],["tolerance",{"Number":0.1}],["max_levels",{"Length":20}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MissedPivots.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                "left",
                "Pivot left bars",
            ),
            // Saved before Elliott Wave gained its swing and display inputs.
            (
                r#"{"name":"Elliott Wave","inputs":[["left",{"Length":2}],["right",{"Length":3}],["history",{"Length":7}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElliottWave.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Circles","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                "left",
                "Pivot bars left",
            ),
            (
                r#"{"name":"LSMA","inputs":[["period",{"Length":25}],["offset",{"Integer":0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.LSMA.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                "offset",
                "Regression offset",
            ),
            (
                r#"{"name":"ALMA","inputs":[["period",{"Length":9}],["offset",{"Number":0.85}],["sigma",{"Number":6.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ALMA.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                "offset",
                "Weight offset",
            ),
            (
                r#"{"name":"Higher Interval Candles","inputs":[["auto_interval",{"Toggle":true}],["interval",{"Choice":14}],["extended_hours",{"Toggle":true}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.HigherIntervalCandles.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[244,67,54,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                "interval",
                "Candle interval",
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
            let restored = saved.create().unwrap();
            let mut expected = saved.settings.clone();
            if saved.name == "Higher Interval Candles" {
                expected.plot_variants = vec![
                    vec![crate::studies::PlotVariant::new(
                        "Fill",
                        Color32::from_rgba_premultiplied(0, 45, 41, 77),
                    )],
                    vec![crate::studies::PlotVariant::new(
                        "Fill",
                        Color32::from_rgba_premultiplied(74, 20, 16, 77),
                    )],
                ];
            }
            assert_eq!(restored.settings(), expected, "{} styles", saved.name);
            let inputs = restored.inputs();
            for (id, value) in &saved.inputs {
                let input = inputs.iter().find(|input| input.id == *id).unwrap();
                assert_eq!(&input.value, value, "{} {id}", saved.name);
            }
            assert_eq!(
                inputs.iter().find(|input| input.id == id).unwrap().label,
                label
            );
        }

        // Actual chart saves from before state colours had their own controls retain the
        // colours and widths they drew, and saving the upgrade again keeps those choices.
        use crate::studies::palette;
        for (saved, plot, colours) in [
            (
                r#"{"name":"Accelerator Oscillator","inputs":[["source",{"Source":{"Price":"HL2"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AcceleratorOscillator.html","plots":[{"color":[0,0,128,255],"width":1.0,"pattern":"Solid","plot_type":"Histogram","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[0,0,8,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                palette::GREEN,
                vec![palette::RED],
            ),
            (
                r#"{"name":"Chop Zone","inputs":[["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ChopZone.html","plots":[{"color":[38,198,218,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true}],"precision":0,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[2,12,14,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                palette::CYAN,
                vec![
                    palette::DARK_GREEN,
                    palette::LIGHT_GREEN,
                    palette::DEEP_TEAL,
                    palette::YELLOW,
                    palette::LIGHT_ORANGE,
                    palette::ORANGE,
                    palette::PINK,
                    palette::DEEP_RED,
                ],
            ),
            (
                r#"{"name":"Impulse","inputs":[["ema_period",{"Length":13}],["macd_fast",{"Length":12}],["macd_slow",{"Length":26}],["macd_signal",{"Length":9}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ElderImpulseSystem.html","plots":[{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
                palette::GREEN,
                vec![palette::GREEN, palette::GREEN],
            ),
            (
                r#"{"name":"Volatility Stop","inputs":[["length",{"Length":20}],["multiplier",{"Number":2.0}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolatilityStop.html","plots":[{"color":[0,150,136,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[0,9,9,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
                palette::DEEP_TEAL,
                vec![palette::BRIGHT_RED],
            ),
        ] {
            let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
            let restored = saved.create().unwrap();
            if saved.name == "Volatility Stop" {
                assert_eq!(
                    restored.source(),
                    Some(crate::studies::StudySource::Price(
                        crate::model::PriceSource::Close
                    )),
                    "a save without Source keeps Close"
                );
            }
            let mut plots = saved.settings.plots.clone();
            plots[0].color = plot;
            assert_eq!(restored.settings().plots, plots, "{}", saved.name);
            let variants = restored.plot_variants(0);
            assert_eq!(
                variants.iter().map(|v| v.color).collect::<Vec<_>>(),
                colours,
                "{}",
                saved.name
            );
            assert!(variants.iter().all(|v| v.width == plots[0].width));
            let again = StudyTemplate::from_study(restored.as_ref())
                .create()
                .unwrap();
            assert_eq!(
                again.settings(),
                restored.settings(),
                "{} saved again",
                saved.name
            );
        }

        let mut rsi = ConfiguredStudy::new(Box::new(RSI::new(9)));
        let mut settings = rsi.settings();
        settings.levels[0].value = Some(80.0);
        rsi.apply_settings(&[], settings).unwrap();
        let mut saved = StudyTemplate::from_study(&rsi);
        saved.inputs.retain(|(id, _)| !id.starts_with("smoothing"));
        saved.settings.levels.truncate(2);
        let restored = saved.create().unwrap();
        assert_eq!(restored.line_count(), 1);
        assert_eq!(
            restored
                .pane()
                .levels
                .iter()
                .map(|l| l.0)
                .collect::<Vec<_>>(),
            [80.0, 30.0, 50.0]
        );
        assert!(!restored.settings().levels[2].visible);

        // Saved with a banded average by the release before the divergence input, an RSI restores
        // its four plots as they were styled and calculates no divergences.
        let banded: StudyTemplate = serde_json::from_str(
            r#"{"name":"RSI","inputs":[["period",{"Length":14}],["smoothing",{"Choice":2}],["smoothing_length",{"Length":14}],["smoothing_deviation",{"Number":2.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.RSI.html","plots":[{"color":[126,87,194,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[253,216,53,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[13,9,20,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[8,18,8,26],"inverted_color":null,"visible":true}],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let restored = banded.create().unwrap();
        assert_eq!(restored.settings().plots, banded.settings.plots);
        let divergence = restored.inputs().into_iter().find(|i| i.id == "divergence");
        assert_eq!(divergence.unwrap().value, InputValue::Toggle(false));
        // Saved since with the input on, it restores the four divergence plots too.
        let marked = ConfiguredStudy::new(Box::new(RSI::default().with_divergence(true)));
        let restored = StudyTemplate::from_study(&marked).create().unwrap();
        assert_eq!(restored.line_count(), 6);

        // Saved with an EMA from the shorter list of types, under the average's earlier ids.
        let mut older = StudyTemplate::from_study(&RSI::default());
        older.inputs.retain(|(id, _)| !id.starts_with("smoothing"));
        older
            .inputs
            .push(("ma_type".to_owned(), InputValue::Choice(2)));
        older
            .inputs
            .push(("ma_length".to_owned(), InputValue::Length(5)));
        let inputs = older.create().unwrap().inputs();
        let value = |id: &str| {
            inputs
                .iter()
                .find(|input| input.id == id)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(value("smoothing"), InputValue::Choice(3));
        assert_eq!(value("smoothing_length"), InputValue::Length(5));

        // Saved without bands, with an older flag instead of the band inputs, and with bands that
        // were not filled yet.
        let plain = StudyTemplate::from_study(&VolumeWeightedAvgPrice::new());
        assert_eq!(plain.create().unwrap().line_count(), 1);
        let mut older = plain.clone();
        older.inputs = vec![("daily".to_owned(), InputValue::Toggle(false))];
        assert_eq!(older.create().unwrap().line_count(), 1);
        let bands = VolumeWeightedAvgPrice::new().with_std_dev_bands([1.0, 2.0]);
        let mut unfilled = StudyTemplate::from_study(&bands);
        unfilled.settings.fills.clear();
        let restored = unfilled.create().unwrap();
        assert_eq!(restored.line_count(), 5);
        assert!(restored.fills().is_empty());
        // Saved since then, a filled band stays filled.
        let filled = StudyTemplate::from_study(&bands).create().unwrap();
        assert_eq!(filled.fills().len(), 2);

        // A Correlation Coefficient opens as an area. Saved as a line, which then broke at every
        // gap, it restores as that line with breaks.
        let fresh =
            ConfiguredStudy::new(Box::new(crate::studies::Correlation::default())).settings();
        assert_eq!(fresh.plots[0].plot_type, crate::studies::PlotType::Area);
        let restored = serde_json::from_str::<StudyTemplate>(CORRELATION_ZERO_GUIDE)
            .unwrap()
            .create()
            .unwrap();
        assert_eq!(
            restored.settings().plots[0].plot_type,
            crate::studies::PlotType::LineWithBreaks
        );

        // An auto anchored VWAP as a chart saved it before the study had bands, its line edited
        // to orange at two pixels and its length to 30: it draws that line alone, and the hidden
        // bands are tagged as on a study added now.
        let saved = r#"{"name":"VWAP Auto Anchored","inputs":[["anchor",{"Choice":0}],["length",{"Length":30}],["source",{"Choice":5}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VwapAutoAnchored.html","plots":[{"color":[230,81,0,255],"width":2.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[2,9,14,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(restored.plot_style(0), saved.settings.plots[0]);
        let lines = 0..restored.line_count();
        let drawn: Vec<_> = lines
            .clone()
            .filter(|&line| restored.plot_style(line).visible)
            .collect();
        let tagged: Vec<_> = lines.filter(|&line| restored.plot_tagged(line)).collect();
        assert_eq!((drawn, tagged), (vec![0], vec![0, 1, 2]));
        assert!(restored.fills().is_empty());
        let length = restored.inputs().into_iter().find(|i| i.id == "length");
        assert_eq!(length.unwrap().value, InputValue::Length(30));

        // The same study saved on origin/main 1b270ce51 with one multiplier of 1.5 and its second
        // pair shown: the pairs restore at 1.5, 3 and 4.5, the second on and the third off, so
        // the second pair still draws three deviations from the VWAP.
        let saved = r#"{"name":"VWAP Auto Anchored","inputs":[["anchor",{"Choice":0}],["length",{"Length":5}],["source",{"Choice":5}],["percentage_bands",{"Toggle":false}],["band_multiplier",{"Number":1.0}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VwapAutoAnchored.html","plots":[{"color":[30,136,229,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[128,128,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[128,128,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[0,137,123,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false},{"color":[0,137,123,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,14,16],"untagged_plots":[3,4,5,6],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[4,9,4,13],"inverted_color":null,"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let saved = saved
            .replace(
                r#"["band_multiplier",{"Number":1.0}]"#,
                r#"["band_multiplier",{"Number":1.5}]"#,
            )
            .replacen(r#""visible":false"#, r#""visible":true"#, 2);
        let saved: StudyTemplate = serde_json::from_str(&saved).unwrap();
        let mut restored = saved.create().unwrap();
        let inputs = restored.inputs();
        for (id, value) in [
            ("band_multiplier", InputValue::Number(1.5)),
            ("band_multiplier_2", InputValue::Number(3.0)),
            ("band_multiplier_3", InputValue::Number(4.5)),
            ("show_band_1", InputValue::Toggle(true)),
            ("show_band_2", InputValue::Toggle(true)),
            ("show_band_3", InputValue::Toggle(false)),
        ] {
            let input = inputs.iter().find(|input| input.id == id);
            assert_eq!(input.map(|input| &input.value), Some(&value), "{id}");
        }
        assert!(restored.plot_style(3).visible && !restored.plot_style(5).visible);
        // Closes 10, 8, 9, 7.5 and 8.5 at equal volume in one month: the VWAP is 8.6 and the
        // variance 3.7 / 5.
        let bars =
            crate::studies::builtin::hlc_bars(&[10.0, 8.0, 9.0, 7.5, 8.5].map(|c| (c, c, c)));
        restored.set_timeframe(crate::model::Timeframe::Day1);
        restored.calculate(&bars);
        let value = |line| restored.values().value(line, 4).unwrap();
        assert!((value(0) - 8.6).abs() < 1e-9);
        assert!((value(3) - value(0) - 3.0 * 0.74_f64.sqrt()).abs() < 1e-9);
        assert_eq!(restored.values().value(5, 4), None);

        // A Rank Correlation as the release before its levels saved it draws none of them and
        // fills no band, one saved before it had an average draws none, and one saved since draws
        // the average, all three levels and the band.
        let older: StudyTemplate = serde_json::from_str(
            r#"{"name":"RankCorr","inputs":[["period",{"Length":14}],["smoothing",{"Choice":0}],["smoothing_length",{"Length":14}],["smoothing_deviation",{"Number":2.0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.RankCorrelationIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let shown = |study: &dyn Indicator| {
            let levels = study.pane().levels.into_iter();
            levels
                .filter(|level| level.1 != Color32::TRANSPARENT)
                .count()
        };
        let drawn = |template: &StudyTemplate| {
            let study = template.create().unwrap();
            let levels = (study.settings().levels.len(), shown(&*study));
            (study.line_count(), levels, study.pane().fill_between_levels)
        };
        assert_eq!(drawn(&older), (1, (3, 0), false));
        let mut oldest = older.clone();
        oldest.inputs.truncate(1);
        assert_eq!(drawn(&oldest), (1, (3, 0), false));
        let current = StudyTemplate::from_study(&RankCorrelationIndex::default());
        assert_eq!(drawn(&current), (2, (3, 3), true));

        // A Majority Rule saved before its guide at 50 draws none, one saved since draws it, and
        // one in direction mode has none to draw.
        let current = StudyTemplate::from_study(&crate::studies::MajorityRule::default());
        let mut older = current.clone();
        older.settings.levels.clear();
        assert_eq!(drawn(&older), (1, (1, 0), false));
        assert_eq!(drawn(&current), (1, (1, 1), false));
        let direction = crate::studies::MajorityRule::default()
            .with_mode(crate::studies::MajorityMode::Direction);
        assert_eq!(
            drawn(&StudyTemplate::from_study(&direction)),
            (1, (0, 0), false)
        );
        // An SMI, a Stochastic RSI and a Connors RSI as releases before their guides saved them
        // draw none and fill no band, and the SMI none of its shading either; a Stochastic saved
        // before its guides had styles draws its 80 and 20 guides without a band. Shown, each
        // guide, band and shaded zone takes the style of a study added now.
        let smi = r#"{"name":"SMI","inputs":[["period",{"Length":10}],["smooth1",{"Length":3}],["smooth2",{"Length":3}],["signal_period",{"Length":10}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.StochasticMomentumIndex.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[255,152,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[]},"visible":true,"scale":"Independent"}"#;
        let stoch_rsi = r#"{"name":"StochRSI","inputs":[["rsi_period",{"Length":14}],["stoch_period",{"Length":14}],["smooth_k",{"Length":3}],["smooth_d",{"Length":3}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.StochasticRSI.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[]},"visible":true,"scale":"Independent"}"#;
        let crsi = r#"{"name":"Connors RSI","inputs":[["rsi_period",{"Length":3}],["streak_period",{"Length":2}],["rank_period",{"Length":100}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ConnorsRSI.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[]},"visible":true,"scale":"Independent"}"#;
        let stochastic = r#"{"name":"Stochastic","inputs":[["k_period",{"Length":14}],["k_smooth",{"Length":3}],["d_period",{"Length":3}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[]},"visible":true,"scale":"Independent"}"#;
        for (saved, declared, guides, lines) in [
            (smi, 3, 0, 2),
            (stoch_rsi, 3, 0, 2),
            (crsi, 2, 0, 1),
            (stochastic, 3, 2, 2),
        ] {
            let older: StudyTemplate = serde_json::from_str(saved).unwrap();
            assert_eq!(
                drawn(&older),
                (lines, (declared, guides), false),
                "{}",
                older.name
            );
            let fresh = ConfiguredStudy::new(IndicatorFactory::new().create(&older.name).unwrap())
                .settings();
            let mut shown = older.create().unwrap().settings();
            for level in &mut shown.levels {
                level.visible = true;
            }
            for fill in &mut shown.gradients {
                fill.visible = true;
            }
            assert_eq!(
                (shown.levels, shown.level_fill_color, shown.gradients),
                (fresh.levels, fresh.level_fill_color, fresh.gradients),
                "{}",
                older.name
            );
        }
        // Its pre-shading save restored, an SMI draws neither shaded zone.
        let older: StudyTemplate = serde_json::from_str(smi).unwrap();
        assert!(
            older
                .create()
                .unwrap()
                .gradients()
                .iter()
                .all(|fill| fill.colors == [Color32::TRANSPARENT; 2])
        );

        // A Donchian channel as the release before its band saved it fills none, and the hidden
        // band keeps its declared colour.
        let saved = r#"{"name":"Donchian","inputs":[["period",{"Length":20}],["offset",{"Integer":0}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.DonchianChannels.html","plots":[{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[16,7,0,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let restored = serde_json::from_str::<StudyTemplate>(saved)
            .unwrap()
            .create()
            .unwrap();
        assert!(restored.fills().is_empty());
        let fresh = ConfiguredStudy::new(IndicatorFactory::new().create("Donchian").unwrap());
        let mut band = restored.settings().fills;
        band[0].visible = true;
        assert_eq!(band, fresh.settings().fills);

        // HMA, Advance/Decline Line and MA Channel as the release before their default colours
        // changed saved them keep the colours they drew, and an MA Channel saved before its band
        // had a style fills it as faintly as that release did.
        let hma = r#"{"name":"HMA","inputs":[["period",{"Length":9}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.HMA.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let breadth = r#"{"name":"Advance/Decline Line","inputs":[["advancing_symbol",{"Symbol":"ADVANCING_ISSUES"}],["declining_symbol",{"Symbol":"DECLINING_ISSUES"}],["timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.AdvanceDeclineLine.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let channel = r#"{"name":"MA Channel","inputs":[["upper_length",{"Length":20}],["upper_offset",{"Integer":0}],["lower_length",{"Length":20}],["lower_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.MAChannel.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[255,109,0,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[{"color":[2,8,12,13],"inverted_color":null,"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#;
        for saved in [hma, breadth, channel] {
            let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
            let restored = saved.create().unwrap();
            assert_eq!(restored.settings(), saved.settings, "{}", saved.name);
        }
        let mut older: StudyTemplate = serde_json::from_str(channel).unwrap();
        let band = std::mem::take(&mut older.settings.fills);
        assert_eq!(older.create().unwrap().settings().fills, band);

        // Bollinger Bands as a release before bands ignored their boundary plots saved them, the
        // upper and lower lines hidden and the band switch on: no band is drawn, and its switch
        // is off. Saved since with the same lines hidden, the band stays drawn.
        let saved = r#"{"name":"BB","inputs":[["period",{"Length":20}],["basis",{"Choice":0}],["std_dev",{"Number":2.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.BollingerBands.html","plots":[{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":false},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true},{"color":[8,153,129,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":false}],"precision":null,"hidden_intervals":[],"interval_range":"All","levels":[],"fill_between_levels":false,"level_fill_color":[15,3,4,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[2,8,12,13],"inverted_color":null,"visible":true}],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let restored = serde_json::from_str::<StudyTemplate>(saved)
            .unwrap()
            .create()
            .unwrap();
        assert!(restored.fills().is_empty());
        assert!(!restored.settings().fills[0].visible);
        let mut since = ConfiguredStudy::new(IndicatorFactory::new().create("BB").unwrap());
        let mut settings = since.settings();
        settings.plots[0].visible = false;
        settings.plots[2].visible = false;
        since.apply_settings(&[], settings).unwrap();
        let again = StudyTemplate::from_study(&since).create().unwrap();
        assert_eq!(again.fills().len(), 1);
        let again = StudyTemplate::from_study(again.as_ref()).create().unwrap();
        assert_eq!(again.fills().len(), 1);

        // A Technical Ratings as the release before its table inputs saved it, its fast length
        // edited to 20 and its summary to orange: it upgrades its components, requests no other
        // interval and draws its table where and as it did.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Technical Ratings","inputs":[["fast",{"Length":20}],["medium",{"Length":50}],["slow",{"Length":200}],["simple",{"Toggle":true}],["exponential",{"Toggle":true}],["rsi",{"Toggle":true}],["rsi_period",{"Length":14}],["stochastic",{"Toggle":true}],["stochastic_period",{"Length":14}],["cci",{"Toggle":true}],["cci_period",{"Length":20}],["macd",{"Toggle":true}],["macd_fast",{"Length":12}],["macd_slow",{"Length":26}],["macd_signal",{"Length":9}],["momentum",{"Toggle":true}],["momentum_period",{"Length":10}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TechnicalRatings.html","plots":[{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[230,81,0,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[46,78,123,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,77,77,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[11,11,12,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let mut restored = saved.create().unwrap();
        let mut plots = saved.settings.plots.clone();
        plots[0].visible = false;
        plots[1].visible = false;
        assert_eq!(restored.settings().plots, plots);
        // Its guides at 0.5 and -0.5 restore as saved, edited or not, or as drawn when saved
        // without levels, and those at 1 and -1 are added hidden, also when saved again.
        let outer = |color| crate::studies::LevelStyle {
            value: None,
            color,
            pattern: crate::model::LineStyle::Solid,
            width: 1.0,
            visible: false,
            price_line: false,
        };
        let outer = [
            outer(Color32::from_rgba_unmultiplied(91, 156, 246, 128)),
            outer(Color32::from_rgba_unmultiplied(239, 154, 154, 128)),
        ];
        let mut edited = saved.clone();
        edited.settings.levels[0].value = Some(0.6);
        edited.settings.levels[1].visible = false;
        let mut bare = saved.clone();
        bare.settings.levels.clear();
        for (template, guides) in [
            (&saved, &saved.settings.levels),
            (&edited, &edited.settings.levels),
            (&bare, &saved.settings.levels),
        ] {
            let first = template.create().unwrap();
            let again = StudyTemplate::from_study(first.as_ref()).create().unwrap();
            for study in [first, again] {
                assert_eq!(study.settings().levels, [&guides[..], &outer[..]].concat());
            }
        }
        assert!(restored.data_requests().is_empty());
        let inputs = restored.inputs();
        let value = |id: &str| inputs.iter().find(|i| i.id == id).unwrap().value.clone();
        assert!(!inputs.iter().any(|input| input.id == "fast"));
        assert_eq!(value("basis"), InputValue::Choice(0));
        let bars: Vec<_> = (0..260)
            .map(|i| {
                Bar::new(
                    chrono::DateTime::UNIX_EPOCH + chrono::TimeDelta::days(i),
                    100.0 + i as f64,
                    100.25 + i as f64,
                    99.75 + i as f64,
                    100.0 + i as f64,
                    1.0,
                )
            })
            .collect();
        let mut fresh = ConfiguredStudy::new(Box::new(crate::studies::TechnicalRatings::default()));
        restored.calculate(&bars);
        fresh.calculate(&bars);
        for at in 0..bars.len() {
            if restored.values().value(2, at).is_some() {
                assert_eq!(
                    restored.plot_color(2, at),
                    Some(Color32::from_rgb(230, 81, 0))
                );
            }
            for line in 0..6 {
                assert_eq!(
                    restored.values().value(line, at),
                    fresh.values().value(line, at)
                );
            }
        }
        restored.calculate(&[]);
        let table = restored.table().unwrap();
        assert_eq!(
            (
                table.position,
                table.text_size,
                table.header_color,
                table.text_color
            ),
            (
                crate::studies::TablePosition::BottomRight,
                crate::studies::TableTextSize::Normal,
                Some(Color32::from_rgb(41, 91, 121)),
                Some(Color32::WHITE)
            )
        );
        assert_eq!(table.rows.len(), 1);
        assert_eq!(
            table.columns,
            [
                "Interval",
                "Moving averages",
                "Oscillators",
                "Summary",
                "Coverage"
            ]
        );
        let older = saved;
        // The same study as saved once it had table inputs, its buy and neutral colours edited,
        // keeps the colours of its columns: those inputs colour its table alone.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Technical Ratings","inputs":[["fast",{"Length":10}],["medium",{"Length":50}],["slow",{"Length":200}],["simple",{"Toggle":true}],["exponential",{"Toggle":true}],["rsi",{"Toggle":true}],["rsi_period",{"Length":14}],["stochastic",{"Toggle":true}],["stochastic_period",{"Length":14}],["cci",{"Toggle":true}],["cci_period",{"Length":20}],["macd",{"Toggle":true}],["macd_fast",{"Length":12}],["macd_slow",{"Length":26}],["macd_signal",{"Length":9}],["momentum",{"Toggle":true}],["momentum_period",{"Length":10}],["basis",{"Choice":0}],["table_intervals",{"Toggle":false}],["table_position",{"Choice":8}],["table_size",{"Choice":2}],["table_strong_buy_color",{"Color":[41,98,255,255]}],["table_buy_color",{"Color":[0,255,0,255]}],["table_neutral_color",{"Color":[255,215,0,255]}],["table_sell_color",{"Color":[239,154,154,255]}],["table_strong_sell_color",{"Color":[244,67,54,255]}],["table_header_color",{"Color":[41,91,121,255]}],["table_text_color",{"Color":[255,255,255,255]}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TechnicalRatings.html","plots":[{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[46,78,123,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,77,77,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[11,11,12,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let mut restored = saved.create().unwrap();
        restored.calculate(&bars);
        for at in 0..bars.len() {
            assert_eq!(
                restored.plot_color(2, at),
                fresh.plot_color(2, at),
                "bar {at}"
            );
        }
        restored.calculate(&[]);
        assert_eq!(
            restored.table().unwrap().cell_colors,
            [vec![
                Color32::from_rgb(41, 91, 121),
                Color32::GOLD,
                Color32::GOLD,
                Color32::GOLD
            ]]
        );
        // So does one saved on origin/main 4a2355d72, once its components had no inputs, with its
        // neutral colour edited to gold and its moving averages shown in orange, and the one from
        // before the table inputs where a host's constructor sets that neutral colour. They keep
        // them when it is edited again. A study saved with its rating colours unedited, saved since
        // or created under host defaults that name a colour alone shades its columns in them. Flat
        // bars score zero, which draws the neutral colour at half opacity.
        let later: StudyTemplate = serde_json::from_str(
            r#"{"name":"Technical Ratings","inputs":[["basis",{"Choice":0}],["table_intervals",{"Toggle":false}],["table_timeframes [0]",{"Timeframe":"Hour1"}],["table_timeframes [1]",{"Timeframe":"Hour4"}],["table_timeframes [2]",{"Timeframe":"Day1"}],["table_timeframes [3]",{"Timeframe":"Week1"}],["table_timeframes [4]",{"Timeframe":"Month1"}],["table_position",{"Choice":8}],["table_size",{"Choice":2}],["table_strong_buy_color",{"Color":[41,98,255,255]}],["table_buy_color",{"Color":[91,156,246,255]}],["table_neutral_color",{"Color":[255,215,0,255]}],["table_sell_color",{"Color":[239,154,154,255]}],["table_strong_sell_color",{"Color":[244,67,54,255]}],["table_header_color",{"Color":[41,91,121,255]}],["table_text_color",{"Color":[255,255,255,255]}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TechnicalRatings.html","plots":[{"color":[230,81,0,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":true},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false},{"color":[168,173,188,255],"width":1.0,"pattern":"Solid","plot_type":"Columns","visible":false}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":null,"color":[46,78,123,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":null,"color":[120,77,77,128],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[11,11,12,16],"untagged_plots":[0,1,2,3,4,5],"price_line_plots":[],"plot_variants":[[],[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let recolored = || {
            let mut study =
                ConfiguredStudy::new(Box::new(crate::studies::TechnicalRatings::default()));
            let gold = InputValue::Color(Color32::GOLD);
            study.set_input("table_neutral_color", gold).unwrap();
            study
        };
        let mut host = IndicatorFactory::new();
        host.register("Technical Ratings", move || Box::new(recolored()));
        let mut defaults = StudyTemplate::from_study(&recolored());
        defaults
            .inputs
            .retain(|(id, _)| id == "table_neutral_color");
        let mut themed = IndicatorFactory::new();
        themed.set_defaults(&[defaults]).unwrap();
        let mut flat = bars.clone();
        for bar in &mut flat {
            (bar.open, bar.high, bar.low, bar.close) = (100.0, 100.25, 99.75, 100.0);
        }
        let drawn = |study: &mut Box<dyn Indicator>| {
            study.calculate(&flat);
            assert_eq!(study.values().value(2, 259), Some(0.0));
            [0, 2].map(|line| study.plot_color(line, 259).unwrap())
        };
        let orange = Color32::from_rgb(230, 81, 0);
        let grey = Color32::from_rgba_premultiplied(84, 87, 94, 128);
        let gold = Color32::from_rgba_premultiplied(128, 108, 0, 128);
        let red = Color32::from_rgba_premultiplied(128, 0, 0, 128);
        for (mut study, columns, kept) in [
            (older.create().unwrap(), [grey, orange], false),
            (saved.create().unwrap(), [grey, grey], true),
            (later.create().unwrap(), [orange, grey], true),
            (older.create_with(&host).unwrap(), [grey, orange], true),
            (
                StudyTemplate::from_study(&recolored()).create().unwrap(),
                [gold, gold],
                false,
            ),
            (
                themed.create("Technical Ratings").unwrap(),
                [gold, gold],
                false,
            ),
        ] {
            // As restored or created, then saved and restored again.
            for _ in 0..2 {
                assert_eq!(drawn(&mut study), columns);
                let json = serde_json::to_string(&StudyTemplate::from_study(study.as_ref()));
                let saved: StudyTemplate = serde_json::from_str(&json.unwrap()).unwrap();
                study = saved.create().unwrap();
            }
            study
                .set_input("table_neutral_color", InputValue::Color(Color32::RED))
                .unwrap();
            let edited = columns.map(|color| if kept || color == orange { color } else { red });
            assert_eq!(drawn(&mut study), edited);
        }
        // A drawing stored in that study's pane on origin/main finds the study restored, and the
        // one a host recolours itself.
        #[cfg(all(feature = "widget", feature = "drawings"))]
        for study in [later.create().unwrap(), Box::new(recolored())] {
            let pane = serde_json::from_str(
                r#"{"studies":[["Technical Ratings",[["basis",{"Choice":0}],["table_intervals",{"Toggle":false}],["table_timeframes [0]",{"Timeframe":"Hour1"}],["table_timeframes [1]",{"Timeframe":"Hour4"}],["table_timeframes [2]",{"Timeframe":"Day1"}],["table_timeframes [3]",{"Timeframe":"Week1"}],["table_timeframes [4]",{"Timeframe":"Month1"}],["table_position",{"Choice":8}],["table_size",{"Choice":2}],["table_strong_buy_color",{"Color":[41,98,255,255]}],["table_buy_color",{"Color":[91,156,246,255]}],["table_neutral_color",{"Color":[255,215,0,255]}],["table_sell_color",{"Color":[239,154,154,255]}],["table_strong_sell_color",{"Color":[244,67,54,255]}],["table_header_color",{"Color":[41,91,121,255]}],["table_text_color",{"Color":[255,255,255,255]}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]]]],"rank":0}"#,
            )
            .unwrap();
            let mut chart = crate::widget::Chart::new(crate::model::BarData::new());
            let id = chart.add_indicator(study);
            assert_eq!(chart.stored_pane_owner(&pane), Some(id.0));
        }
        for basis in [0, 1, 2] {
            let mut study =
                ConfiguredStudy::new(Box::new(crate::studies::TechnicalRatings::default()));
            study.set_input("basis", InputValue::Choice(basis)).unwrap();
            assert_eq!(
                study
                    .settings()
                    .plots
                    .iter()
                    .map(|plot| plot.visible)
                    .collect::<Vec<_>>(),
                [false, false, true, false, false, false]
            );
            for (id, value) in [
                ("table_intervals", InputValue::Toggle(true)),
                ("table_timeframes [0]", InputValue::Timeframe(None)),
                (
                    "table_timeframes [1]",
                    InputValue::Timeframe(Some(crate::model::Timeframe::Min15)),
                ),
                (
                    "calculation_timeframe",
                    InputValue::Timeframe(Some(crate::model::Timeframe::Hour1)),
                ),
            ] {
                study.set_input(id, value).unwrap();
            }
            let saved = StudyTemplate::from_study(&study);
            let json = serde_json::to_string(&saved).unwrap();
            let again = serde_json::from_str::<StudyTemplate>(&json)
                .unwrap()
                .create()
                .unwrap();
            assert_eq!(
                serde_json::to_string(&StudyTemplate::from_study(again.as_ref())).unwrap(),
                json
            );
        }

        // Ziv Ghost Pivots opens with a character for each pivot. One saved while the pivots
        // were crosses keeps them, and its plots still name their characters for the Style tab.
        use crate::studies::PlotType;
        let factory = IndicatorFactory::new();
        let fresh = ConfiguredStudy::new(factory.create("Ziv Ghost Pivots").unwrap());
        let kinds: Vec<_> = fresh
            .settings()
            .plots
            .iter()
            .map(|plot| plot.plot_type)
            .collect();
        assert_eq!(
            kinds,
            [
                PlotType::Character('8'),
                PlotType::Character('d'),
                PlotType::Character('w'),
                PlotType::Character('m'),
                PlotType::Line,
            ]
        );
        // Saved on origin/main ebd125251.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Ziv Ghost Pivots","inputs":[["show_four_hour",{"Toggle":true}],["show_day",{"Toggle":true}],["show_week",{"Toggle":true}],["show_month",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ZivGhostPivots.html","plots":[{"color":[0,188,212,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true},{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true},{"color":[103,58,183,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true},{"color":[233,30,99,255],"width":1.0,"pattern":"Solid","plot_type":"Crosses","visible":true},{"color":[0,188,212,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,12,13,16],"untagged_plots":[0,1,2,3,4],"price_line_plots":[],"plot_variants":[[],[],[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(restored.settings().plots, saved.settings.plots);
        assert_eq!(restored.plot_style(1).plot_type, PlotType::Crosses);
        assert_eq!(restored.plot_character(1), Some('d'));

        // Booker Reversal opens with teal buys and red sells at half opacity and levels that
        // take decimals. One saved with green and red marks and whole levels keeps its colours,
        // restores the same levels as decimals and keeps the price scale tags it was saved with.
        let marks = |study: &dyn Indicator| {
            (0..2)
                .map(|line| study.plot_style(line))
                .map(|plot| (plot.color, plot.plot_type))
                .collect::<Vec<_>>()
        };
        let levels = |study: &dyn Indicator| {
            let inputs = study.inputs();
            ["stoch_upper", "stoch_lower"].map(|id| {
                let input = inputs.iter().find(|input| input.id == id);
                input.map(|input| input.value.clone())
            })
        };
        let fresh = ConfiguredStudy::new(factory.create("Booker Reversal").unwrap());
        assert_eq!(
            marks(&fresh),
            [
                (
                    Color32::from_rgba_unmultiplied(0, 150, 136, 128),
                    PlotType::TriangleUp
                ),
                (
                    Color32::from_rgba_unmultiplied(244, 67, 54, 128),
                    PlotType::TriangleDown
                ),
            ]
        );
        assert_eq!(
            levels(&fresh),
            [70.0, 30.0].map(|level| Some(InputValue::Number(level)))
        );
        // Saved on origin/main ebd125251, with the levels set to 72 and 25.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Booker Reversal","inputs":[["fast_period",{"Length":12}],["slow_period",{"Length":26}],["k_period",{"Length":70}],["slowing",{"Length":10}],["stoch_upper",{"Length":72}],["stoch_lower",{"Length":25}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.BookerReversal.html","plots":[{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleUp","visible":true},{"color":[242,54,69,255],"width":1.0,"pattern":"Solid","plot_type":"TriangleDown","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[5,11,5,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let restored = saved.create().unwrap();
        assert_eq!(restored.settings().plots, saved.settings.plots);
        assert!((0..2).all(|line| restored.plot_tagged(line)));
        assert_eq!(
            marks(restored.as_ref()),
            [
                (Color32::from_rgb(76, 175, 80), PlotType::TriangleUp),
                (Color32::from_rgb(242, 54, 69), PlotType::TriangleDown),
            ]
        );
        assert_eq!(
            levels(restored.as_ref()),
            [72.0, 25.0].map(|level| Some(InputValue::Number(level)))
        );

        // A Parabolic SAR saved with two plots, Up Trend hidden in red at 2 px, and Down Trend
        // shown in teal at 3 px with a latest value line and without a price scale tag, restores
        // its one plot as the chart showed it: teal at 3 px, with that line and without a tag.
        // Saved on origin/main 869cd7c7d.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"PSAR","inputs":[["initial_af",{"Number":0.02}],["af_step",{"Number":0.02}],["max_af",{"Number":0.2}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ParabolicSAR.html","plots":[{"color":[242,54,69,255],"width":2.0,"pattern":"Solid","plot_type":"Crosses","visible":false},{"color":[8,153,129,255],"width":3.0,"pattern":"Solid","plot_type":"Crosses","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[1],"price_line_plots":[1],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let restored = saved.create().unwrap();
        let mut expected = saved.settings.clone();
        expected.plots = vec![saved.settings.plots[1]];
        expected.plot_variants.truncate(1);
        expected.price_line_plots = vec![0];
        expected.untagged_plots = vec![0];
        assert_eq!(restored.settings(), expected);

        // Saved on origin/main b6346e7a9, with the New Moon recoloured and the Full Moon hidden.
        let saved: StudyTemplate = serde_json::from_str(
            r#"{"name":"Lunar Phases","inputs":[["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.LunarPhases.html","plots":[{"color":[255,0,0,255],"width":2.0,"pattern":"Solid","plot_type":"Circles","visible":true},{"color":[128,128,128,128],"width":2.0,"pattern":"Solid","plot_type":"Circles","visible":false}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[1,3,8,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#,
        )
        .unwrap();
        let restored = saved.create().unwrap();
        let mut expected = saved.settings.clone();
        expected
            .plots
            .extend(
                [palette::BLUE, palette::WHITE].map(|color| crate::studies::PlotStyle {
                    color: color.gamma_multiply_u8(13),
                    width: 1.0,
                    pattern: crate::model::LineStyle::Solid,
                    plot_type: PlotType::BackgroundColor,
                    visible: false,
                }),
            );
        expected.plot_variants.resize(4, Vec::new());
        assert_eq!(restored.settings(), expected);
        let again = StudyTemplate::from_study(restored.as_ref())
            .create()
            .unwrap();
        assert_eq!(again.settings(), expected);
    }

    /// A Connors RSI saved with guides at 70, 50 and 30 and a Correlation Coefficient saved with
    /// guides at 1, -1 and 0, as they opened before they dropped the middle guide and the bounds,
    /// restore those guides with their saved styles and band and keep them when saved again. A
    /// Correlation Coefficient saved with its zero guide alone keeps that guide; one added now has
    /// only that guide. An Advance/Decline saved with its equality guide keeps it the same way.
    #[test]
    fn studies_saved_with_guides_they_no_longer_open_with_keep_them() {
        let gray = crate::studies::palette::GRAY;
        let orange = Color32::from_rgb(255, 152, 0);
        assert_eq!(
            ConfiguredStudy::new(Box::new(crate::studies::Correlation::default()))
                .pane()
                .levels,
            [(0.0, gray.gamma_multiply_u8(128), "Zero")]
        );
        let crsi = r#"{"name":"Connors RSI","inputs":[["rsi_period",{"Length":3}],["streak_period",{"Length":2}],["rank_period",{"Length":100}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.ConnorsRSI.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"Line","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":55.0,"color":[255,152,0,255],"pattern":"Dotted","width":3.0,"visible":true,"price_line":true},{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":false,"price_line":false}],"fill_between_levels":true,"level_fill_color":[3,15,24,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let correlation = r#"{"name":"Correlation Coefficient","inputs":[["symbol_0",{"Symbol":""}],["source_0",{"Choice":3}],["symbol_1",{"Symbol":""}],["source_1",{"Choice":3}],["length",{"Length":20}],["log_returns",{"Toggle":false}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/type.Correlation.html","plots":[{"color":[33,150,243,255],"width":1.0,"pattern":"Solid","plot_type":"Area","visible":true}],"precision":2,"hidden_intervals":[],"interval_range":"All","levels":[{"value":null,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":false,"price_line":false},{"value":-0.5,"color":[120,123,134,255],"pattern":"Dashed","width":2.0,"visible":true,"price_line":false},{"value":null,"color":[255,152,0,255],"pattern":"Dotted","width":3.0,"visible":true,"price_line":true}],"fill_between_levels":true,"level_fill_color":[2,9,15,16],"untagged_plots":[],"price_line_plots":[0],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        let advance_decline = r#"{"name":"Advance/Decline","inputs":[["period",{"Length":10}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.AdvanceDecline.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":1.25,"color":[255,152,0,255],"pattern":"Dotted","width":3.0,"visible":true,"price_line":false}],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#;
        for (saved, levels, fill) in [
            (
                crsi,
                vec![
                    (70.0, gray, "Upper guide"),
                    (55.0, orange, "Middle guide"),
                    (30.0, Color32::TRANSPARENT, "Lower guide"),
                ],
                Some([0, 2]),
            ),
            (
                correlation,
                vec![
                    (1.0, Color32::TRANSPARENT, "Upper guide"),
                    (-0.5, gray, "Lower guide"),
                    (0.0, orange, "Zero"),
                ],
                None,
            ),
            (CORRELATION_ZERO_GUIDE, vec![(0.0, orange, "Zero")], None),
            (advance_decline, vec![(1.25, orange, "Equality")], None),
        ] {
            let saved: StudyTemplate = serde_json::from_str(saved).unwrap();
            let restored = saved.create().unwrap();
            assert_eq!(
                restored.settings().levels,
                saved.settings.levels,
                "{}",
                saved.name
            );
            assert_eq!(restored.pane().levels, levels, "{}", saved.name);
            assert_eq!(restored.level_fill_indices(), fill, "{}", saved.name);
            let again = StudyTemplate::from_study(restored.as_ref())
                .create()
                .unwrap();
            assert_eq!(again.pane().levels, levels, "{}", saved.name);
        }
    }

    /// A host study registered under a built-in's name replaces it (`IndicatorFactory::register`),
    /// so its own template restores through that factory as that study, with the inputs and plots
    /// and fill styles it was saved with, also where an upgrade of the built-in's templates adds,
    /// renames or converts an input or adds fill styles.
    #[test]
    fn host_studies_named_like_upgraded_builtins_restore_from_their_templates() {
        use crate::studies::{CustomIndicator, IndicatorValue, InputKind};
        use InputValue::{Length, Number};
        let millis = || InputKind::Number(0.0, 1e13);
        let patterns = || {
            vec![
                ("strength", Length(3), InputKind::Length(1, 50)),
                ("min_length", Length(8), InputKind::Length(1, 500)),
                ("max_length", Length(120), InputKind::Length(1, 5000)),
                ("tolerance", Number(1.0), InputKind::Number(0.0, 100.0)),
                (
                    "original_calculation",
                    InputValue::Toggle(false),
                    InputKind::Toggle,
                ),
            ]
        };
        let rows = [
            ("RSI", vec![], 1),
            ("Bear Flag", vec![], 3),
            ("Host projections", vec![], 3),
            (
                "Woodies CCI",
                vec![(
                    "source",
                    InputValue::Source(crate::studies::StudySource::Price(PriceSource::Open)),
                    InputKind::Source,
                )],
                1,
            ),
            (
                "Echo",
                vec![
                    (
                        "source",
                        InputValue::Source(crate::studies::StudySource::Price(PriceSource::HL2)),
                        InputKind::Source,
                    ),
                    (
                        "basis",
                        InputValue::Source(crate::studies::StudySource::Price(PriceSource::OHLC4)),
                        InputKind::Source,
                    ),
                    (
                        "symbol",
                        InputValue::Symbol("OTHER".into()),
                        InputKind::Symbol,
                    ),
                ],
                1,
            ),
            // Built-in templates with the former component inputs drop them.
            (
                "Technical Ratings",
                vec![("fast", Length(20), InputKind::Length(1, 500))],
                1,
            ),
            // Built-in templates with a band and no fill styles restore with hidden fills.
            (
                "VWAP",
                vec![("band_count", Length(1), InputKind::Length(0, 3))],
                3,
            ),
            ("VWAP Auto Anchored", vec![], 1),
            ("Trading Sessions", vec![], 1),
            // Built-in templates with `offset_percent` restore as Envelopes, which draws three
            // lines too.
            (
                "MA Channel",
                vec![
                    ("period", Length(20), InputKind::Length(1, 500)),
                    ("offset_percent", Number(2.5), InputKind::Number(0.0, 100.0)),
                ],
                3,
            ),
            // Built-in templates with numeric endpoints restore them as dates and times.
            (
                "Vol Profile FR",
                vec![
                    ("start_time", Number(1_772_838_000_500.0), millis()),
                    ("end_time", Number(1_772_841_600_000.0), millis()),
                ],
                1,
            ),
            (
                "Vol Profile Anchored",
                vec![("start_time", Number(1_772_838_000_500.0), millis())],
                1,
            ),
            // A host's own patterns that share the detector's swing inputs and its switch keep
            // their styles, and the switch's default where a save leaves it out.
            ("Bull Flag", patterns(), 3),
            ("Host Patterns", patterns(), 5),
        ];
        let mut factory = IndicatorFactory::new();
        for (name, inputs, lines) in rows.clone() {
            let mut schema: Vec<_> = inputs
                .into_iter()
                .map(|(id, value, kind)| StudyInput::new(id, id, value, kind))
                .collect();
            if matches!(name, "Bull Flag" | "Bear Flag" | "Host projections") {
                let choices = if name == "Bear Flag" {
                    vec![
                        "First".into(),
                        "Second".into(),
                        "Third".into(),
                        "Fourth".into(),
                    ]
                } else {
                    vec!["All".into(), "None".into()]
                };
                schema.push(StudyInput::new(
                    "price_targets",
                    "Projected levels",
                    InputValue::Choice(0),
                    InputKind::Choice(choices),
                ));
            }
            factory.register(name, move || {
                Box::new(
                    CustomIndicator::new(name, |_| Vec::new())
                        .with_overlay(name != "Echo")
                        .with_line_count(lines)
                        .with_inputs(schema.clone(), |bars, _, source, _| {
                            bars.iter()
                                .enumerate()
                                .map(|(at, bar)| {
                                    IndicatorValue::Single(
                                        source.get(at).copied().unwrap_or(bar.close),
                                    )
                                })
                                .collect()
                        })
                        .unwrap(),
                )
            });
        }
        for (name, inputs, lines) in rows {
            let mut original = factory.create(name).unwrap();
            if name == "Technical Ratings" {
                original.set_input("fast", Length(21)).unwrap();
            }
            // Echo is a literal chart study saved on origin/main before source routing changed.
            let mut saved = if name == "Echo" {
                serde_json::from_str(r#"{"name":"Echo","inputs":[["source",{"Source":{"Price":"HL2"}}],["basis",{"Source":{"Price":"OHLC4"}}],["symbol",{"Symbol":"OTHER"}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":null,"plots":[{"color":[240,145,40,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":2,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[15,9,3,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#).unwrap()
            } else if matches!(name, "Bull Flag" | "Bear Flag" | "Host projections") {
                let old = CustomIndicator::new(name, |_| Vec::new()).with_line_count(lines);
                let mut saved = StudyTemplate::from_study(&old);
                saved.settings.plots[0].visible = false;
                saved.settings.plots[1].width = 3.0;
                saved.settings.precision = Some(4);
                saved.visible = false;
                saved.scale = Some(StudyScale::Independent);
                saved
            } else {
                StudyTemplate::from_study(original.as_ref())
            };
            if name == "Woodies CCI" {
                // A host's default source is its own even when an older save leaves it out.
                saved.inputs.retain(|(id, _)| id != "source");
            }
            if name == "Host Patterns" {
                saved.inputs.retain(|(id, _)| id != "original_calculation");
            }
            let mut restored = saved
                .create_with(&factory)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!((restored.name(), restored.line_count()), (name, lines));
            if matches!(name, "Bull Flag" | "Bear Flag" | "Host projections") {
                assert_eq!(restored.settings(), saved.settings);
                assert_eq!(restored.is_visible(), saved.visible);
                assert_eq!(Some(restored.scale()), saved.scale);
                assert_eq!(
                    restored
                        .inputs()
                        .iter()
                        .find(|input| input.id == "price_targets")
                        .unwrap()
                        .value,
                    InputValue::Choice(0)
                );
            }
            #[cfg(feature = "widget")]
            if name == "Woodies CCI" {
                #[derive(Clone, Default)]
                struct SourceOnly(crate::studies::IndicatorValues);
                impl Indicator for SourceOnly {
                    fn name(&self) -> &str {
                        "Woodies CCI"
                    }
                    fn source(&self) -> Option<crate::studies::StudySource> {
                        Some(crate::studies::StudySource::Price(PriceSource::Open))
                    }
                    fn is_overlay(&self) -> bool {
                        false
                    }
                    fn calculate(&mut self, _: &[crate::model::Bar]) {}
                    fn values(&self) -> &crate::studies::IndicatorValues {
                        &self.0
                    }
                    fn colors(&self) -> Vec<Color32> {
                        vec![Color32::WHITE]
                    }
                    fn set_colors(&mut self, _: Vec<Color32>) {}
                    fn set_visible(&mut self, _: bool) {}
                    fn clone_box(&self) -> Box<dyn Indicator> {
                        Box::new(self.clone())
                    }
                }
                let mut host = IndicatorFactory::new();
                host.register(name, || Box::<SourceOnly>::default());
                let source_only = saved.create_with(&host).unwrap();
                assert_eq!(
                    source_only.source(),
                    Some(crate::studies::StudySource::Price(PriceSource::Open))
                );
                let mut builtin = StudyTemplate::from_study(&crate::studies::WoodiesCCI::default());
                builtin.inputs.retain(|(id, _)| id != "source");
                host.register(name, || Box::<crate::studies::WoodiesCCI>::default());
                let host_builtin = builtin.create_with(&host).unwrap();
                assert_eq!(
                    host_builtin.source(),
                    Some(crate::studies::StudySource::Price(PriceSource::Close))
                );
                host.register(name, || {
                    let mut study =
                        ConfiguredStudy::new(Box::<crate::studies::WoodiesCCI>::default());
                    let source =
                        InputValue::Source(crate::studies::StudySource::Price(PriceSource::Open));
                    study.set_input("source", source.clone()).unwrap();
                    study.set_input_defaults(&[("source".into(), source)]);
                    Box::new(study)
                });
                let host_configured = builtin.create_with(&host).unwrap();
                assert_eq!(
                    host_configured.source(),
                    Some(crate::studies::StudySource::Price(PriceSource::Open))
                );
                let restored_builtin = builtin.create().unwrap();
                assert_eq!(
                    restored_builtin.source(),
                    Some(crate::studies::StudySource::Price(PriceSource::Close))
                );
                for (declaration, mut study) in [
                    ("input", restored.clone_box()),
                    ("source method", source_only),
                    ("host built-in type", host_builtin.clone_box()),
                    ("host configured built-in type", host_configured.clone_box()),
                    ("built-in", restored_builtin),
                ] {
                    // Missing sources mean the host's default or the older built-in's Close.
                    let source = study.source();
                    let legacy_inputs = study
                        .inputs()
                        .into_iter()
                        .filter(|input| {
                            input.id != "source"
                                && !crate::studies::settings::CHART_INPUT_IDS
                                    .contains(&input.id.as_str())
                        })
                        .collect();
                    let legacy = CustomIndicator::new(name, |_| Vec::new())
                        .with_overlay(false)
                        .with_inputs(legacy_inputs, |_, _, _, _| Vec::new())
                        .unwrap();
                    let mut older = crate::widget::Chart::new(crate::model::BarData::new());
                    let old_id = older.add_indicator(Box::new(legacy));
                    let old_pane = older.series_pane(old_id).unwrap();
                    let mut current = crate::widget::Chart::new(crate::model::BarData::new());
                    study.set_overlay(false);
                    let current_id = current.add_indicator(study);
                    let current_pane = current.series_pane(current_id).unwrap();
                    assert_eq!(
                        older.linked_pane(old_pane, &current),
                        Some(current_pane),
                        "{declaration}: {source:?}"
                    );
                    #[cfg(feature = "drawings")]
                    assert_eq!(
                        current.stored_pane_owner(&older.stored_pane(old_pane).unwrap()),
                        Some(current_id.0),
                        "{declaration}: {source:?}"
                    );
                    current
                        .indicator_mut(current_id)
                        .unwrap()
                        .set_input(
                            "source",
                            InputValue::Source(crate::studies::StudySource::Price(
                                PriceSource::HL2,
                            )),
                        )
                        .unwrap();
                    assert_eq!(
                        older.linked_pane(old_pane, &current),
                        None,
                        "{declaration}: {source:?}"
                    );
                    #[cfg(feature = "drawings")]
                    assert_eq!(
                        current.stored_pane_owner(&older.stored_pane(old_pane).unwrap()),
                        None,
                        "{declaration}: {source:?}"
                    );
                }
            }
            if name == "Echo" {
                assert_eq!(restored.settings(), saved.settings);
                assert_eq!(
                    restored.source(),
                    Some(crate::studies::StudySource::Price(PriceSource::HL2))
                );
                assert_eq!(restored.scale(), crate::studies::StudyScale::Independent);
                restored.calculate(&[Bar::new(
                    chrono::DateTime::UNIX_EPOCH,
                    3.0,
                    5.0,
                    1.0,
                    4.0,
                    1.0,
                )]);
                assert_eq!(restored.values().value(0, 0), Some(3.0));
            }
            let fills = StudyTemplate::from_study(restored.as_ref()).settings.fills;
            assert_eq!(fills, saved.settings.fills, "{name}");
            let restored = restored.inputs();
            for (id, value, _) in inputs {
                let value = if name == "Technical Ratings" && id == "fast" {
                    Length(21)
                } else {
                    value
                };
                let input = restored.iter().find(|input| input.id == id);
                assert_eq!(input.map(|input| &input.value), Some(&value), "{name} {id}");
            }
        }
    }

    /// An RSI or a Williams %R saved before it had a middle level draws the lines and band it was
    /// saved with, and no middle line. With its levels edited, the RSI's to 40 and 20 and the
    /// Williams %R's to -10 and -30, it draws those two and fills between them; saved before
    /// levels were editable it draws 70 and 30, or -20 and -80, and fills between them. Each fills
    /// in its band colour.
    #[test]
    fn saved_before_the_middle_level_draws_its_saved_levels_and_band() {
        let mut edited = ConfiguredStudy::new(Box::new(RSI::new(14)));
        let mut settings = edited.settings();
        settings.levels[0].value = Some(40.0);
        settings.levels[1].value = Some(20.0);
        edited.apply_settings(&[], settings).unwrap();
        let mut rsi_edited = StudyTemplate::from_study(&edited);
        rsi_edited
            .inputs
            .retain(|(id, _)| !id.starts_with("smoothing"));
        rsi_edited.settings.levels.truncate(2);
        // Settings of that age had no level fields, which read as their serde defaults.
        let older = |study: &dyn Indicator| {
            let mut older = StudyTemplate::from_study(study);
            older.settings.levels.clear();
            older.settings.fill_between_levels = false;
            older.settings.level_fill_color = Color32::default();
            older
        };
        let mut rsi_older = older(&RSI::new(14));
        rsi_older
            .inputs
            .retain(|(id, _)| !id.starts_with("smoothing"));
        // A Williams %R saved with its levels edited to -10 and -30, both above its middle level.
        let williams_edited: StudyTemplate = serde_json::from_str(
            r#"{"name":"Williams %R","inputs":[["period",{"Length":14}],["smoothing",{"Choice":0}],["smoothing_length",{"Length":14}],["smoothing_deviation",{"Number":2.0}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":null}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.WilliamsR.html","plots":[{"color":[126,87,194,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[{"value":-10.0,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false},{"value":-30.0,"color":[120,123,134,255],"pattern":"Dashed","width":1.0,"visible":true,"price_line":false}],"fill_between_levels":true,"level_fill_color":[13,9,20,26],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Independent"}"#,
        )
        .unwrap();
        let williams_older = older(&WilliamsR::new(14));
        // The lines drawn, the band, which a hidden level still bounds unless the study names the
        // two levels that bound it, and its fill.
        let drawn = |template: &StudyTemplate| {
            let study = template.create().unwrap();
            let pane = study.pane();
            let lines: Vec<f64> = pane
                .levels
                .iter()
                .filter(|level| level.1 != Color32::TRANSPARENT)
                .map(|level| level.0)
                .collect();
            let indices = study.level_fill_indices();
            let values = pane
                .levels
                .iter()
                .enumerate()
                .filter(|(index, _)| indices.is_none_or(|indices| indices.contains(index)))
                .map(|(_, level)| level.0);
            let band = (
                values.clone().fold(f64::INFINITY, f64::min),
                values.fold(f64::NEG_INFINITY, f64::max),
            );
            (
                lines,
                band,
                pane.fill_between_levels,
                study.level_fill_color(),
            )
        };
        let fill = Color32::from_rgba_unmultiplied(126, 87, 194, 26);
        assert_eq!(
            [&rsi_edited, &rsi_older, &williams_edited, &williams_older].map(drawn),
            [
                (vec![40.0, 20.0], (20.0, 40.0), true, fill),
                (vec![70.0, 30.0], (30.0, 70.0), true, fill),
                (vec![-10.0, -30.0], (-30.0, -10.0), true, fill),
                (vec![-20.0, -80.0], (-80.0, -20.0), true, fill),
            ]
        );
    }

    /// A VWAP saved with a band before bands were filled restores with its fill hidden; shown
    /// again, the fill takes the band colour at 5% opacity, as on a VWAP added now.
    #[test]
    fn vwap_saved_before_its_fill_shows_the_band_colour_once_the_fill_is_shown() {
        let mut saved = StudyTemplate::from_study(&VolumeWeightedAvgPrice::default());
        saved.settings.fills.clear();
        let mut study = saved.create().unwrap();
        assert!(study.fills().is_empty());
        let mut settings = study.settings();
        settings.fills[0].visible = true;
        study.apply_settings(&[], settings).unwrap();
        let colors: Vec<Color32> = study.fills().iter().map(|fill| fill.color).collect();
        assert_eq!(
            colors,
            [crate::studies::palette::GREEN.gamma_multiply_u8(13)]
        );
    }

    /// Trading Sessions and VWAP templates saved while session hours were minute counts and time
    /// zones were text restore with the same hours and zones, now times of day and time zones.
    #[test]
    fn session_hours_saved_as_minute_counts_restore_as_times_and_zones() {
        // Saved on origin/main: the first session 570 to 960 at -05:00, and a VWAP whose zones
        // are -06:00 and +09:00 and whose trading day starts at 1020.
        let sessions = r#"{"name":"Trading Sessions","inputs":[["show [0]",{"Toggle":true}],["name [0]",{"Text":"Tokyo"}],["start [0]",{"Length":570}],["end [0]",{"Length":960}],["zone [0]",{"Text":"-05:00"}],["show [1]",{"Toggle":true}],["name [1]",{"Text":"London"}],["start [1]",{"Length":510}],["end [1]",{"Length":990}],["zone [1]",{"Text":"Europe/London"}],["show [2]",{"Toggle":true}],["name [2]",{"Text":"New York"}],["start [2]",{"Length":570}],["end [2]",{"Length":960}],["zone [2]",{"Text":"America/New_York"}],["boxes",{"Toggle":true}],["name_labels",{"Toggle":true}],["range_labels",{"Toggle":false}],["average_labels",{"Toggle":false}],["open_lines",{"Toggle":false}],["close_lines",{"Toggle":false}],["average_lines",{"Toggle":false}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TradingSessions.html","plots":[{"color":[6,15,38,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[38,23,0,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true},{"color":[1,23,19,38],"width":1.0,"pattern":"Solid","plot_type":"BackgroundColor","visible":true}],"precision":0,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[0,1,2,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let vwap = r#"{"name":"VWAP","inputs":[["hide_daily",{"Toggle":false}],["anchor",{"Choice":0}],["time_zone",{"Text":"-06:00"}],["day_start",{"Length":1020}],["percentage_bands",{"Toggle":false}],["band_count",{"Length":1}],["band_0",{"Number":1.0}],["event_time_zone",{"Text":"+09:00"}],["event_count",{"Length":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.VolumeWeightedAvgPrice.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true},{"color":[76,175,80,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[],[],[]],"background":null,"background_visible":true,"fills":[{"color":[4,9,4,13],"inverted_color":null,"visible":true,"independent":true}],"gradients":[]},"visible":true,"scale":"Main"}"#;
        let time =
            |hour, minute| InputValue::TimeOfDay(NaiveTime::from_hms_opt(hour, minute, 0).unwrap());
        let zone = |name: &str| InputValue::TimeZone(name.into());
        // 570 = 9 x 60 + 30, 960 = 16 x 60, 510 = 8 x 60 + 30, 990 = 16 x 60 + 30, 1020 = 17 x 60.
        // The other two sessions' zones stand in as fixed offsets without `timezones`.
        let cases = [
            (
                sessions,
                vec![
                    ("start [0]", time(9, 30)),
                    ("end [0]", time(16, 0)),
                    ("zone [0]", zone("-05:00")),
                    ("start [1]", time(8, 30)),
                    ("end [1]", time(16, 30)),
                    ("start [2]", time(9, 30)),
                    ("end [2]", time(16, 0)),
                ],
            ),
            (
                vwap,
                vec![
                    ("time_zone", zone("-06:00")),
                    ("day_start", time(17, 0)),
                    ("event_time_zone", zone("+09:00")),
                ],
            ),
        ];
        for (saved, expected) in cases {
            let study = serde_json::from_str::<StudyTemplate>(saved)
                .unwrap()
                .create()
                .unwrap();
            let inputs = study.inputs();
            for (id, value) in expected {
                let restored = inputs.iter().find(|input| input.id == id);
                assert_eq!(restored.map(|input| &input.value), Some(&value), "{id}");
            }
        }
    }

    /// A VWAP template with a band count no VWAP accepts fails to restore like any invalid input,
    /// instead of sizing its band styles by that count.
    #[test]
    fn vwap_templates_with_a_corrupt_band_count_fail_to_restore() {
        let mut saved = StudyTemplate::from_study(&VolumeWeightedAvgPrice::default());
        saved.settings.fills.clear();
        for (id, value) in &mut saved.inputs {
            if id == "band_count" {
                *value = InputValue::Length(usize::MAX);
            }
        }
        assert!(matches!(
            saved.create(),
            Err(crate::studies::StudyError::InvalidInput { id, .. }) if id == "band_count"
        ));
    }

    /// Templates and layouts saved before the channel studies' inputs changed load and draw the
    /// lines they drew.
    #[test]
    fn templates_saved_before_the_channel_inputs_changed_keep_their_lines() {
        use crate::studies::{IndicatorValue, StudySource};

        let bars: Vec<Bar> = [1.0, 4.0, 2.0, 4.0]
            .into_iter()
            .enumerate()
            .map(|(i, c)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), c, c, c, c, 1.0))
            .collect();
        let configured = [
            (
                "source",
                InputValue::Source(StudySource::Price(PriceSource::Close)),
            ),
            ("plot_offset", InputValue::Integer(0)),
            ("calculation_symbol", InputValue::Symbol(String::new())),
            ("calculation_timeframe", InputValue::Timeframe(None)),
            ("wait_for_close", InputValue::Toggle(true)),
        ];
        let deviation = 2.0 / 3.0_f64.sqrt();
        // Upper, middle and lower line on bars 1 to 3; bar 0 has no value.
        let rows = [
            // A residual deviation of 2/sqrt(3) around the flat fit 10/3 of the last three closes.
            (
                "LinReg Channel",
                vec![
                    ("period", InputValue::Length(3)),
                    ("multiplier", InputValue::Number(1.0)),
                    ("extend", InputValue::Toggle(false)),
                ],
                "LinReg Channel",
                [[10.0 / 3.0 + deviation, 10.0 / 3.0, 10.0 / 3.0 - deviation]; 3],
            ),
            // The two-bar simple average of the closes, 2.5, 3 and 3, times 1.5 and 0.5.
            (
                "MA Channel",
                vec![
                    ("period", InputValue::Length(2)),
                    ("offset_percent", InputValue::Number(50.0)),
                ],
                "Envelopes",
                [[3.75, 2.5, 1.25], [4.5, 3.0, 1.5], [4.5, 3.0, 1.5]],
            ),
        ];
        let mut factory = IndicatorFactory::new();
        for (name, inputs, restored_name, expected) in rows {
            factory.register("Host channel", move || {
                IndicatorFactory::new().create(name).unwrap()
            });
            for saved_as in [name, "Host channel"] {
                let settings =
                    ConfiguredStudy::new(factory.create(restored_name).unwrap()).settings();
                let template = StudyTemplate {
                    name: saved_as.to_owned(),
                    inputs: inputs
                        .iter()
                        .chain(&configured)
                        .map(|(id, value)| ((*id).to_owned(), value.clone()))
                        .collect(),
                    settings,
                    visible: true,
                    scale: None,
                    metric: None,
                };
                let mut study = template
                    .create_with(&factory)
                    .unwrap_or_else(|error| panic!("{saved_as} {name}: {error}"));
                study.calculate(&bars);
                assert_eq!(study.name(), restored_name, "{saved_as}");
                assert!(
                    matches!(study.values().to_rows()[0], IndicatorValue::None),
                    "{saved_as} {name}"
                );
                for (bar, lines) in (1..).zip(expected) {
                    for (line, want) in lines.into_iter().enumerate() {
                        let got = study.values().value(line, bar).unwrap();
                        assert!(
                            (got - want).abs() < 1e-12,
                            "{saved_as} {name} bar {bar} line {line}: {got}"
                        );
                    }
                }
            }
        }
    }

    /// Literal `origin/main` templates, layouts and alerts for studies that now show a longer
    /// Interval only at its closes keep repeating the last closed value, including alerts built
    /// from `Chart::alert_inputs` on a restored study and drawing panes saved without the flag,
    /// while a newly added study evaluates close-only in both the chart and `AlertEvaluator`.
    #[cfg(all(feature = "alert-engine", feature = "ui"))]
    #[test]
    fn saved_longer_interval_templates_layouts_and_alerts_keep_repeating() {
        use crate::config::DrawingToolType;
        use crate::data::{
            Datafeed, HistoryPage, HistoryRequest, Reply, Subscription, SubscriptionId,
        };
        use crate::drawings::{ChartPoint, Drawing};
        use crate::model::{
            Alert, AlertComparison, AlertCondition, AlertFrequency, AlertSource, BarData,
        };
        use crate::services::{AlertEngine, AlertEvaluator, AlertEvent};
        use crate::studies::KAMA;
        use crate::widget::Chart;
        use std::sync::{Arc, Mutex};

        const LEGACY_KAMA_TEMPLATE: &str = r#"{"name":"KAMA","inputs":[["period",{"Length":1}],["fast_period",{"Length":2}],["slow_period",{"Length":30}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":"Min5"}],["wait_for_close",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.KAMA.html","plots":[{"color":[41,98,255,255],"width":1.0,"pattern":"Solid","plot_type":"JoinedLine","visible":true}],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[3,6,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[[]],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#;
        const LEGACY_CROSSING_ALERT: &str = r#"{"symbol":"SYM","timeframe":"Min1","source":{"Study":{"id":"1","output":0}},"condition":{"CrossingUp":22.0},"frequency":"OncePerBarClose","inputs":{"timezone":"UTC","calendar":null,"sources":[],"extended_hours":false,"overnight_hours":false,"dividend_adjusted":false,"conversion":null,"count":1000,"start":null,"visible":null,"logarithmic":false,"studies":[{"id":1,"name":"KAMA","inputs":[["period",{"Length":1}],["fast_period",{"Length":2}],["slow_period",{"Length":30}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":"Min5"}],["wait_for_close",{"Toggle":true}]]}]}}"#;
        const LEGACY_PRICE_CROSS_ALERT: &str = r#"{"symbol":"SYM","timeframe":"Min1","source":"Price","condition":{"Compare":{"other":{"Study":{"id":"1","output":0}},"comparison":"CrossingUp"}},"frequency":"OncePerBarClose","inputs":{"timezone":"UTC","calendar":null,"sources":[],"extended_hours":false,"overnight_hours":false,"dividend_adjusted":false,"conversion":null,"count":1000,"start":null,"visible":null,"logarithmic":false,"studies":[{"id":1,"name":"KAMA","inputs":[["period",{"Length":1}],["fast_period",{"Length":2}],["slow_period",{"Length":30}],["source",{"Source":{"Price":"Close"}}],["plot_offset",{"Integer":0}],["calculation_symbol",{"Symbol":""}],["calculation_timeframe",{"Timeframe":"Min5"}],["wait_for_close",{"Toggle":true}]]}]}}"#;

        let start: chrono::DateTime<Utc> = "2026-02-02T09:00:00Z".parse().unwrap();
        let make_bar = |interval: Timeframe, at: usize, close: f64| {
            let time = start + interval.duration() * i32::try_from(at).unwrap();
            Bar::new(time, close, close, close, close, 1.0)
        };
        let five: Vec<_> = [10.0, 20.0, 30.0, 40.0]
            .into_iter()
            .enumerate()
            .map(|(at, close)| make_bar(Timeframe::Min5, at, close))
            .collect();
        // Close moves from 19 on bar 10 (09:10) to 21 on bar 11 (09:11), crossing repeating KAMA 20.
        let one: Vec<_> = (0..16)
            .map(|at| make_bar(Timeframe::Min1, at, if at <= 10 { 19.0 } else { 21.0 }))
            .collect();

        struct MultiFeed {
            one: Vec<Bar>,
            five: Vec<Bar>,
            subs: Mutex<Vec<Subscription>>,
        }
        impl Datafeed for MultiFeed {
            fn history(&self, request: HistoryRequest, reply: Reply<HistoryPage>) {
                let bars = if request.timeframe == Timeframe::Min5 {
                    self.five.clone()
                } else {
                    self.one.clone()
                };
                reply.send(Ok(HistoryPage::new(bars, true)));
            }
            fn subscribe(&self, subscription: Subscription) {
                self.subs.lock().unwrap().push(subscription);
            }
            fn unsubscribe(&self, _: SubscriptionId) {}
        }

        let ctx = egui::Context::default();
        let run_evaluator = |alerts: Vec<Alert>| -> Vec<(String, chrono::DateTime<Utc>, String)> {
            let feed = Arc::new(MultiFeed {
                one: one[..11].to_vec(),
                five: five[..3].to_vec(),
                subs: Mutex::new(Vec::new()),
            });
            let mut evaluator = AlertEvaluator::new(feed.clone());
            let fired = Arc::new(Mutex::new(Vec::new()));
            let sink = fired.clone();
            let engine = AlertEngine::new()
                .with_alerts(alerts)
                .on_trigger(move |alert, event| {
                    if let AlertEvent::TriggeredForSymbol { time, message, .. } = event {
                        sink.lock()
                            .unwrap()
                            .push((alert.name.clone(), *time, message.clone()));
                    }
                });
            let factory = IndicatorFactory::new();
            let poll = |evaluator: &mut AlertEvaluator, now: chrono::DateTime<Utc>| {
                let errors = evaluator.poll(&engine, &factory, &[], &ctx, now);
                assert!(errors.is_empty(), "{errors:?}");
            };
            // Load history, subscribe and seed baseline on closed bar 9 (09:09).
            for _ in 0..4 {
                poll(&mut evaluator, one[10].time);
            }
            // Stream bars 11..=15 so bars 10..=14 close one by one.
            for at in 11..16 {
                {
                    let subs = feed.subs.lock().unwrap();
                    if at == 15 {
                        for sub in subs.iter().filter(|sub| sub.timeframe == Timeframe::Min5) {
                            sub.sink.push_bar(five[3].clone());
                        }
                    }
                    for sub in subs.iter().filter(|sub| sub.timeframe == Timeframe::Min1) {
                        sub.sink.push_bar(one[at].clone());
                    }
                }
                poll(&mut evaluator, one[at].time);
            }
            fired.lock().unwrap().clone()
        };

        // 1. Literal origin/main Alert JSON strings keep repeating in AlertEvaluator.
        let mut legacy_cross: Alert = serde_json::from_str(LEGACY_CROSSING_ALERT).unwrap();
        legacy_cross.name = "legacy_cross".into();
        legacy_cross.message = "{{time}}".into();
        let mut legacy_price: Alert = serde_json::from_str(LEGACY_PRICE_CROSS_ALERT).unwrap();
        legacy_price.name = "legacy_price".into();
        legacy_price.message = "{{time}}".into();
        let legacy_fired = run_evaluator(vec![legacy_cross, legacy_price]);
        assert_eq!(
            legacy_fired,
            vec![
                (
                    "legacy_price".into(),
                    one[12].time,
                    one[11].time.to_rfc3339()
                ),
                (
                    "legacy_cross".into(),
                    one[15].time,
                    one[14].time.to_rfc3339()
                ),
            ],
            "legacy alerts fire on bar 11 close (09:12) and bar 14 close (09:15)"
        );

        // 2. Literal origin/main StudyTemplate JSON restores repeating on a Chart, agrees with
        // AlertEvaluator when alerts are created via Chart::alert_inputs, and keeps its drawing
        // pane match on layout restore.
        let legacy_template: StudyTemplate = serde_json::from_str(LEGACY_KAMA_TEMPLATE).unwrap();
        let build_chart = |study: Box<dyn Indicator>| {
            let mut chart = Chart::new(BarData::from_bars(one.clone()));
            chart.set_symbol("SYM");
            chart.set_timeframe(Timeframe::Min1);
            let id = chart.add_indicator(study);
            let request = chart.study_data_requests().remove(0);
            chart.set_study_data(request, five.clone(), None);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    chart.show(ui);
                },
            );
            output.textures_delta.clear();
            (chart, id)
        };
        let make_alerts = |chart: &Chart, id: usize, prefix: &str| {
            let inputs = chart.alert_inputs();
            let source = AlertSource::Study {
                id: id.to_string(),
                output: 0,
            };
            let mut cross = Alert::new("SYM", AlertCondition::CrossingUp(22.0));
            cross.name = format!("{prefix}_cross");
            cross.timeframe = Some(Timeframe::Min1);
            cross.source = source.clone();
            cross.frequency = AlertFrequency::OncePerBarClose;
            cross.message = "{{time}}".into();
            cross.inputs = Some(Box::new(inputs.clone()));
            let mut price = Alert::new(
                "SYM",
                AlertCondition::Compare {
                    other: source,
                    comparison: AlertComparison::CrossingUp,
                },
            );
            price.name = format!("{prefix}_price");
            price.timeframe = Some(Timeframe::Min1);
            price.source = AlertSource::Price;
            price.frequency = AlertFrequency::OncePerBarClose;
            price.message = "{{time}}".into();
            price.inputs = Some(Box::new(inputs));
            vec![cross, price]
        };

        let (old_chart, old_id) = build_chart(legacy_template.create().unwrap());
        let old_source = AlertSource::Study {
            id: old_id.0.to_string(),
            output: 0,
        };
        assert_eq!(old_chart.alert_value(&old_source, 11), Some(20.0));
        assert_eq!(old_chart.alert_value(&old_source, 13), Some(20.0));
        assert_eq!(
            old_chart
                .alert_value(&old_source, 14)
                .map(|v| (v * 1e9).round()),
            Some((220.0_f64 / 9.0 * 1e9).round())
        );
        let old_chart_fired = run_evaluator(make_alerts(&old_chart, old_id.0, "restored"));
        assert_eq!(
            old_chart_fired,
            vec![
                (
                    "restored_price".into(),
                    one[12].time,
                    one[11].time.to_rfc3339()
                ),
                (
                    "restored_cross".into(),
                    one[15].time,
                    one[14].time.to_rfc3339()
                ),
            ],
            "alert_inputs on restored repeating study agrees with Chart::alert_value"
        );

        // 3. A newly added KAMA(1) alert evaluates close-only in both Chart and AlertEvaluator.
        let mut fresh_study = ConfiguredStudy::new(Box::new(KAMA::new(1)));
        fresh_study.set_timeframe(Timeframe::Min1);
        fresh_study
            .set_input(
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Min5)),
            )
            .unwrap();
        let (new_chart, new_id) = build_chart(Box::new(fresh_study));
        let new_source = AlertSource::Study {
            id: new_id.0.to_string(),
            output: 0,
        };
        assert_eq!(new_chart.alert_value(&new_source, 11), None);
        assert_eq!(new_chart.alert_value(&new_source, 13), None);
        assert_eq!(
            new_chart
                .alert_value(&new_source, 14)
                .map(|v| (v * 1e9).round()),
            Some((220.0_f64 / 9.0 * 1e9).round())
        );
        assert_eq!(old_chart.study_caption(0), new_chart.study_caption(0));
        assert!(!new_chart.study_caption(0).contains("closes"));
        let new_chart_fired = run_evaluator(make_alerts(&new_chart, new_id.0, "fresh"));
        assert!(
            new_chart_fired.is_empty(),
            "fresh close-only KAMA alert must not fire across gaps: {new_chart_fired:?}"
        );

        // 4. An origin/main layout with a drawing on a non-overlay KAMA pane restores both the
        // repeating study and the drawing's pane ownership when the stored pane omits the flag.
        let mut pane_study = legacy_template.create().unwrap();
        pane_study.set_overlay(false);
        let mut pane_chart = Chart::new(BarData::from_bars(one.clone()));
        let pane_id = pane_chart.add_indicator(pane_study);
        let mut line = Drawing::new(42, DrawingToolType::HorizontalLine);
        line.chart_points.push(ChartPoint::new(1.0, 20.0));
        line.completed = true;
        line.pane = Some(pane_id.0);
        pane_chart.drawings_mut().drawings.push(line);
        let mut snapshot = pane_chart.snapshot().unwrap();
        let mut legacy_pane_template = legacy_template.clone();
        legacy_pane_template.scale = Some(StudyScale::Independent);
        snapshot.studies[0].study = legacy_pane_template;
        let mut json = serde_json::to_value(&snapshot).unwrap();
        fn strip_closes_only(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Array(items) => {
                    items
                        .retain(|item| item.get(0).and_then(|k| k.as_str()) != Some("closes_only"));
                    for item in items {
                        strip_closes_only(item);
                    }
                }
                serde_json::Value::Object(map) => {
                    for item in map.values_mut() {
                        strip_closes_only(item);
                    }
                }
                _ => {}
            }
        }
        strip_closes_only(&mut json);
        let snapshot = serde_json::from_value(json).unwrap();
        let mut restored = Chart::new(BarData::from_bars(one.clone()));
        restored.restore(&snapshot).unwrap();
        let restored_id = restored.restored_series_id(pane_id.0).unwrap();
        assert_eq!(restored.drawings().drawings[0].pane, Some(restored_id.0));
    }
}
