//! Market Profile letters of each session drawn beside the session's bars.

use crate::model::{
    Bar, CustomProfileSession, CustomProfileSessions, Instrument, LineStyle, ProfileSession,
    SessionOverlap, TPOColorMode, TPOConfig, TPODisplayMode, TPOProfilePeriod, TimezoneId,
};
use crate::studies::{Indicator, IndicatorValues, InputKind, InputValue, StudyInput};
use chrono::{DateTime, NaiveTime, SecondsFormat, Utc};
use egui::Color32;
use std::ops::RangeInclusive;

/// Display choices of the study, in input order. Saved choices are indices, so new ones go last.
const DISPLAYS: [TPODisplayMode; 4] = [
    TPODisplayMode::Letters,
    TPODisplayMode::Blocks,
    TPODisplayMode::Both,
    TPODisplayMode::Hidden,
];

/// Index of `mode` among [`DISPLAYS`].
fn display_choice(mode: TPODisplayMode) -> InputValue {
    InputValue::Choice(DISPLAYS.iter().position(|d| *d == mode).unwrap())
}

/// Profile period choices of the study, in input order.
const PERIODS: [TPOProfilePeriod; 3] = [
    TPOProfilePeriod::Session,
    TPOProfilePeriod::Week,
    TPOProfilePeriod::Month,
];

/// Styles of the volume profile's level lines, in input order.
const LINE_STYLES: [LineStyle; 3] = [LineStyle::Solid, LineStyle::Dashed, LineStyle::Dotted];

/// Index of `style` among [`LINE_STYLES`].
fn line_style_choice(style: LineStyle) -> InputValue {
    InputValue::Choice(LINE_STYLES.iter().position(|s| *s == style).unwrap_or(0))
}

/// A colour input that reads [`Color32::PLACEHOLDER`] while the colour follows the theme or
/// the profile.
fn color_input(color: Option<Color32>) -> InputValue {
    InputValue::Color(color.unwrap_or(Color32::PLACEHOLDER))
}

/// The colour a colour input picked, or `None` for [`Color32::PLACEHOLDER`].
fn picked(color: Color32) -> Option<Color32> {
    (color != Color32::PLACEHOLDER).then_some(color)
}

/// What a merge or split list was made for: the period length, the row size, and the profile
/// period (its index in [`PERIODS`]) with its count. Lists saved before the profile period was
/// recorded have `None` there and apply under any profile period.
type MadeFor = (usize, usize, Option<(usize, usize)>);

/// A merge or split list as its input holds it, after what it was made for. The profiles take
/// it only while the period length, and the profile period and count where recorded, still
/// match: a merge joins whole sessions and a split falls at a period's start, whatever the
/// rows. `None` is a list saved before any of them was recorded, which applies whatever they
/// are.
type ProfileEdits<T> = (Option<MadeFor>, Vec<T>);

fn profile_edits<T>(
    text: &str,
    parse: fn(&str) -> Option<Vec<T>>,
    format: &str,
) -> Result<ProfileEdits<T>, String> {
    let (made_for, list) = if let Some((header, list)) = text.split_once('|') {
        let mut fields = header.split(',').map(str::parse::<usize>);
        let header = match (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            (Some(Ok(minutes)), Some(Ok(ticks)), None, None, None) => (minutes, ticks, None),
            (Some(Ok(minutes)), Some(Ok(ticks)), Some(Ok(period)), Some(Ok(count)), None) => {
                (minutes, ticks, Some((period, count)))
            }
            _ => return Err("use two or four whole numbers before |".into()),
        };
        (Some(header), list)
    } else {
        (None, text)
    };
    Ok((made_for, parse(list).ok_or(format)?))
}

/// Each session's TPO profile on the price pane, starting at the session's first bar, with its
/// point of control, value area and initial balance.
///
/// The chart builds the profiles of the whole sessions it shows from its bars and calendar with
/// [`to_tpo_profiles`](crate::model::to_tpo_profiles), through the same code and cache as the
/// TPO chart type, so on the unsplit trading day the study's profile of a session equals the chart
/// type's under the same settings. [`Indicator::tpo`] exposes those settings; the study has no
/// plotted values.
///
/// Its Hours input keeps each profile to the trading day, the regular hours, custom hours, or the
/// pre-market or post-market alone, counting only the bars of those hours, and custom hours keep
/// whole periods on the period grid. Split extended hours divides the trading day into its
/// pre-market, regular and post-market profiles. Profiles longer than one day keep the trading
/// day, whatever Hours says, so the study then hides Hours and the inputs that depend on it,
/// which keep their values for one-day profiles.
///
/// Ticks per row 0 sizes rows automatically: from the price range of the latest 300 bars up to
/// the last visible bar, aiming at about 80 rows, with the ticks per row rounded up to a multiple
/// of 5 below 100 ticks, of 50 below 1,000, of 500 below 10,000 and so on. Without an instrument
/// tick size the row is a 1, 2, 2.5 or 5 step. Zooming or scrolling the price scale keeps the
/// rows. Round automatic rows to nearest selects the nearest step while Ticks per row is 0.
#[derive(Clone, Debug)]
pub struct TimePriceOpportunity {
    row_ticks: usize,
    instrument_tick: Option<f64>,
    hours: usize,
    custom: [CustomProfileSession; CustomProfileSessions::MAX],
    custom_count: usize,
    overlap: SessionOverlap,
    clip_hours: bool,
    composites: ProfileEdits<RangeInclusive<DateTime<Utc>>>,
    splits: ProfileEdits<DateTime<Utc>>,
    config: TPOConfig,
    values: IndicatorValues,
    visible: bool,
}

impl TimePriceOpportunity {
    fn custom_sessions(&self) -> CustomProfileSessions {
        CustomProfileSessions {
            sessions: self.custom[..self.custom_count].to_vec(),
            overlap: self.overlap,
            trading_hours_only: self.clip_hours,
        }
    }

    /// Profiles of `period_minutes` periods, at least one minute. On bars longer than a period
    /// the chart requests history that divides the periods, showing profiles once it arrives.
    pub fn new(period_minutes: u32) -> Self {
        Self {
            row_ticks: 0,
            instrument_tick: None,
            hours: 0,
            custom: std::array::from_fn(|_| {
                CustomProfileSession::new(NaiveTime::MIN, NaiveTime::MIN)
            }),
            custom_count: 1,
            overlap: SessionOverlap::OwnProfile,
            clip_hours: false,
            composites: (None, Vec::new()),
            splits: (None, Vec::new()),
            config: TPOConfig {
                // A zero row lets the chart size the rows from its bars.
                tick_size: 0.0,
                period_minutes: period_minutes.max(1),
                ..Default::default()
            },
            values: IndicatorValues::new(),
            visible: true,
        }
    }

    /// Input values that store the profile menu's merges and splits. With `made_for`, each
    /// nonempty list follows its period length, row size and, where recorded, profile period
    /// and count as `<minutes>,<ticks>,<period>,<count>|<list>`, or `<minutes>,<ticks>|<list>`.
    pub(crate) fn profile_edit_inputs(
        made_for: Option<MadeFor>,
        composites: &[RangeInclusive<DateTime<Utc>>],
        splits: &[DateTime<Utc>],
    ) -> [(String, InputValue); 2] {
        let instant = |time: &DateTime<Utc>| time.to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let text = |list: Vec<String>| {
            let list = list.join(";");
            match made_for {
                Some((minutes, ticks, Some((period, count)))) if !list.is_empty() => {
                    InputValue::Text(format!("{minutes},{ticks},{period},{count}|{list}"))
                }
                Some((minutes, ticks, None)) if !list.is_empty() => {
                    InputValue::Text(format!("{minutes},{ticks}|{list}"))
                }
                _ => InputValue::Text(list),
            }
        };
        [
            (
                "composites".into(),
                text(
                    composites
                        .iter()
                        .map(|r| format!("{}/{}", instant(r.start()), instant(r.end())))
                        .collect(),
                ),
            ),
            ("splits".into(), text(splits.iter().map(instant).collect())),
        ]
    }

    fn composites(text: &str) -> Result<ProfileEdits<RangeInclusive<DateTime<Utc>>>, String> {
        profile_edits(
            text,
            Self::parse_composites,
            "use ordered RFC 3339 start/end pairs separated by semicolons",
        )
    }

    fn splits(text: &str) -> Result<ProfileEdits<DateTime<Utc>>, String> {
        profile_edits(
            text,
            Self::parse_splits,
            "use RFC 3339 timestamps separated by semicolons",
        )
    }

    /// Ranges of a `composites` list, or `None` when one is not `<start>/<end>` in order.
    fn parse_composites(text: &str) -> Option<Vec<RangeInclusive<DateTime<Utc>>>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        text.split(';')
            .map(|range| {
                let (start, end) = range.split_once('/')?;
                let start = DateTime::parse_from_rfc3339(start)
                    .ok()?
                    .with_timezone(&Utc);
                let end = DateTime::parse_from_rfc3339(end).ok()?.with_timezone(&Utc);
                (start <= end).then_some(start..=end)
            })
            .collect()
    }

    /// Instants of a `splits` list, or `None` when one does not parse.
    fn parse_splits(text: &str) -> Option<Vec<DateTime<Utc>>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        text.split(';')
            .map(|time| {
                DateTime::parse_from_rfc3339(time)
                    .ok()
                    .map(|time| time.with_timezone(&Utc))
            })
            .collect()
    }

    /// Hands the profiles the edits made for the current period length and profile period.
    fn update_edits(&mut self) {
        let now = self.config.period_minutes as usize;
        let profile = (
            PERIODS
                .iter()
                .position(|period| *period == self.config.profile_period)
                .unwrap_or(0),
            self.config.profile_periods as usize,
        );
        let live = |made_for: Option<MadeFor>| {
            made_for.is_none_or(|(minutes, _, made)| {
                minutes == now && made.is_none_or(|p| p == profile)
            })
        };
        self.config.composites = if live(self.composites.0) {
            self.composites.1.clone()
        } else {
            Vec::new()
        };
        self.config.splits = if live(self.splits.0) {
            self.splits.1.clone()
        } else {
            Vec::new()
        };
    }

    fn update_tick_size(&mut self) {
        self.config.tick_size = self
            .instrument_tick
            .map_or(0.0, |tick| tick * self.row_ticks as f64);
        self.config.instrument_tick = self.instrument_tick;
    }

    /// The bars the profiles keep: those of the Hours choice, or each segment of the trading day
    /// when Split extended hours divides it.
    fn update_session(&mut self) {
        self.config.session = match self.hours {
            _ if self.config.joins_sessions() => ProfileSession::Chart,
            0 if self.config.split_sessions => ProfileSession::Segments,
            1 => ProfileSession::Regular,
            2 => ProfileSession::Custom(self.custom_sessions()),
            3 => ProfileSession::PreMarket,
            4 => ProfileSession::PostMarket,
            _ => ProfileSession::Chart,
        };
    }
}

impl TimePriceOpportunity {
    /// The volume profile's inputs, shown while it is drawn. Saved choices are indices, so new
    /// ones go last.
    fn volume_inputs(&self) -> Vec<StudyInput> {
        let volume = &self.config.volume_profile;
        let toggle = |id: &str, label: &str, on: bool, parent: &str| {
            StudyInput::new(id, label, InputValue::Toggle(on), InputKind::Toggle)
                .with_default(InputValue::Toggle(false))
                .shown_when(parent, [1])
        };
        let color = |id: &str, label: &str, color: Option<Color32>, parent: &str| {
            StudyInput::new(id, label, color_input(color), InputKind::Color)
                .with_default(InputValue::Color(Color32::PLACEHOLDER))
                .shown_when(parent, [1])
                .in_style_tab()
        };
        let style = |id: &str, label: &str, style: LineStyle, parent: &str| {
            StudyInput::new(
                id,
                label,
                line_style_choice(style),
                InputKind::Choice(vec!["Solid".into(), "Dashed".into(), "Dotted".into()]),
            )
            .with_default(InputValue::Choice(0))
            .shown_when(parent, [1])
            .in_style_tab()
        };
        let mut inputs = Vec::new();
        for (id, label, on, line_color, line_style) in [
            (
                "volume_poc",
                "Volume point of control",
                volume.poc,
                volume.poc_color,
                volume.poc_style,
            ),
            (
                "volume_value_area_high",
                "Volume value area high",
                volume.value_area_high,
                volume.value_area_high_color,
                volume.value_area_high_style,
            ),
            (
                "volume_value_area_low",
                "Volume value area low",
                volume.value_area_low,
                volume.value_area_low_color,
                volume.value_area_low_style,
            ),
        ] {
            inputs.extend([
                toggle(id, label, on, "volume_profile"),
                color(
                    &format!("{id}_color"),
                    &format!("{label} colour"),
                    line_color,
                    id,
                ),
                style(
                    &format!("{id}_style"),
                    &format!("{label} style"),
                    line_style,
                    id,
                ),
            ]);
        }
        inputs.extend([
            toggle(
                "volume_values",
                "Volume values",
                volume.values,
                "volume_profile",
            ),
            color(
                "volume_values_color",
                "Volume values colour",
                volume.values_color,
                "volume_values",
            ),
            color(
                "volume_profile_color",
                "Volume colour",
                volume.color,
                "volume_profile",
            ),
            color(
                "volume_value_area_color",
                "Volume value area colour",
                volume.value_area_color,
                "volume_profile",
            ),
            StudyInput::new(
                "volume_placement",
                "Volume placement",
                InputValue::Choice(usize::from(!volume.left)),
                InputKind::Choice(vec!["Left".into(), "Right".into()]),
            )
            .with_default(InputValue::Choice(1))
            .shown_when("volume_profile", [1]),
            // Saved studies from before these inputs shade rows by the TPO value area.
            StudyInput::new(
                "volume_tpo_value_area",
                "Volume rows by TPO value area",
                InputValue::Toggle(volume.tpo_value_area_rows),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("display", Vec::new()),
        ]);
        inputs
    }

    /// Sets one of [`Self::volume_inputs`], or returns `false` for another id or value.
    fn set_volume_input(&mut self, id: &str, value: InputValue) -> bool {
        let volume = &mut self.config.volume_profile;
        match (id, value) {
            ("volume_poc", InputValue::Toggle(on)) => volume.poc = on,
            ("volume_poc_color", InputValue::Color(color)) => volume.poc_color = picked(color),
            ("volume_poc_style", InputValue::Choice(choice @ 0..=2)) => {
                volume.poc_style = LINE_STYLES[choice]
            }
            ("volume_value_area_high", InputValue::Toggle(on)) => volume.value_area_high = on,
            ("volume_value_area_high_color", InputValue::Color(color)) => {
                volume.value_area_high_color = picked(color)
            }
            ("volume_value_area_high_style", InputValue::Choice(choice @ 0..=2)) => {
                volume.value_area_high_style = LINE_STYLES[choice]
            }
            ("volume_value_area_low", InputValue::Toggle(on)) => volume.value_area_low = on,
            ("volume_value_area_low_color", InputValue::Color(color)) => {
                volume.value_area_low_color = picked(color)
            }
            ("volume_value_area_low_style", InputValue::Choice(choice @ 0..=2)) => {
                volume.value_area_low_style = LINE_STYLES[choice]
            }
            ("volume_values", InputValue::Toggle(on)) => volume.values = on,
            ("volume_values_color", InputValue::Color(color)) => {
                volume.values_color = picked(color)
            }
            ("volume_profile_color", InputValue::Color(color)) => volume.color = picked(color),
            ("volume_value_area_color", InputValue::Color(color)) => {
                volume.value_area_color = picked(color)
            }
            ("volume_placement", InputValue::Choice(choice @ 0..=1)) => volume.left = choice == 0,
            ("volume_tpo_value_area", InputValue::Toggle(on)) => volume.tpo_value_area_rows = on,
            _ => return false,
        }
        true
    }
}

impl Default for TimePriceOpportunity {
    fn default() -> Self {
        Self::new(30)
    }
}

impl Indicator for TimePriceOpportunity {
    fn name(&self) -> &str {
        "Time Price Opportunity"
    }
    fn desc(&self) -> &str {
        "Market Profile of each session beside its bars"
    }
    fn inputs(&self) -> Vec<StudyInput> {
        let defaults = TPOConfig::default();
        let zone = self.custom[0].zone.as_ref().map_or("", TimezoneId::name);
        let mut inputs = vec![
            StudyInput::new(
                "period",
                "Period (minutes)",
                InputValue::Length(self.config.period_minutes as usize),
                InputKind::Length(1, 1440),
            )
            .with_default(InputValue::Length(30)),
            StudyInput::new(
                "profile_period",
                "Profile period",
                InputValue::Choice(
                    PERIODS
                        .iter()
                        .position(|period| *period == self.config.profile_period)
                        .unwrap_or(0),
                ),
                InputKind::Choice(vec!["Days".into(), "Weeks".into(), "Months".into()]),
            )
            .with_default(InputValue::Choice(0)),
            StudyInput::new(
                "profile_periods",
                "Profile length",
                InputValue::Length(self.config.profile_periods as usize),
                InputKind::Length(1, 100),
            )
            .with_default(InputValue::Length(1)),
            StudyInput::new(
                "row_ticks",
                "Ticks per row (0 for auto)",
                InputValue::Length(self.row_ticks),
                InputKind::Length(0, 100_000),
            )
            .with_default(InputValue::Length(0)),
            StudyInput::new(
                "auto_rows_nearest",
                "Round automatic rows to nearest",
                InputValue::Toggle(self.config.auto_rows_nearest),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false)),
            StudyInput::new(
                "value_area",
                "Value area (%)",
                InputValue::Number(self.config.value_area_pct * 100.0),
                InputKind::Number(1.0, 100.0),
            )
            .with_default(InputValue::Number(defaults.value_area_pct * 100.0)),
            StudyInput::new(
                "hours",
                "Hours",
                InputValue::Choice(self.hours),
                InputKind::Choice(vec![
                    "Trading day".into(),
                    "Regular hours".into(),
                    "Custom hours".into(),
                    "Pre-market only".into(),
                    "Post-market only".into(),
                ]),
            )
            .with_default(InputValue::Choice(0))
            .shown_when("one_day_profiles", [1]),
            StudyInput::new(
                "session_start",
                "Session start",
                InputValue::TimeOfDay(self.custom[0].start),
                InputKind::TimeOfDay,
            )
            .with_default(InputValue::TimeOfDay(NaiveTime::MIN))
            .shown_when("hours", [2]),
            StudyInput::new(
                "session_end",
                "Session end",
                InputValue::TimeOfDay(self.custom[0].end),
                InputKind::TimeOfDay,
            )
            .with_default(InputValue::TimeOfDay(NaiveTime::MIN))
            .shown_when("hours", [2]),
            StudyInput::new(
                "session_zone",
                "Session time zone",
                InputValue::TimeZone(zone.into()),
                InputKind::TimeZone { exchange: true },
            )
            .with_default(InputValue::TimeZone(String::new()))
            .shown_when("hours", [2]),
            StudyInput::new(
                "split_sessions",
                "Split extended hours",
                InputValue::Toggle(self.config.split_sessions),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.split_sessions))
            .shown_when("hours", [0]),
            StudyInput::new(
                "single_prints",
                "Single prints",
                InputValue::Toggle(self.config.show_single_prints),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_single_prints)),
            StudyInput::new(
                "midpoint",
                "TPO Midpoint",
                InputValue::Toggle(self.config.show_midpoint),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_midpoint)),
            StudyInput::new(
                "statistics",
                "Statistics",
                InputValue::Toggle(self.config.show_statistics),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_statistics)),
            StudyInput::new(
                "display",
                "Display",
                display_choice(self.config.display_mode),
                InputKind::Choice(vec![
                    "Letters".into(),
                    "Blocks".into(),
                    "Letters and blocks".into(),
                    "Hidden".into(),
                ]),
            )
            .with_default(display_choice(defaults.display_mode)),
            StudyInput::new(
                "letters_color",
                "Letter colour",
                color_input(self.config.letter_color),
                InputKind::Color,
            )
            .with_default(InputValue::Color(Color32::PLACEHOLDER))
            .shown_when("display", [0, 2])
            .in_style_tab(),
            StudyInput::new(
                "sessions",
                "Sessions",
                InputValue::Choice(usize::from(self.config.latest_session_only)),
                InputKind::Choice(vec!["Visible".into(), "Latest".into()]),
            )
            .with_default(InputValue::Choice(usize::from(
                defaults.latest_session_only,
            ))),
            StudyInput::new(
                "split_periods",
                "Split display",
                InputValue::Toggle(self.config.split_periods),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.split_periods)),
            StudyInput::new(
                "coloring",
                "Block colours",
                InputValue::Choice(usize::from(self.config.color_mode == TPOColorMode::Solid)),
                InputKind::Choice(vec!["Period colours".into(), "Single colour".into()]),
            )
            .with_default(InputValue::Choice(0)),
            StudyInput::new(
                "period_color_1",
                "Period colour 1",
                InputValue::Color(self.config.period_colors[0]),
                InputKind::Color,
            )
            .with_default(InputValue::Color(defaults.period_colors[0]))
            .shown_when("coloring", vec![0]),
            StudyInput::new(
                "period_color_2",
                "Period colour 2",
                InputValue::Color(self.config.period_colors[1]),
                InputKind::Color,
            )
            .with_default(InputValue::Color(defaults.period_colors[1]))
            .shown_when("coloring", vec![0]),
            StudyInput::new(
                "period_color_3",
                "Period colour 3",
                InputValue::Color(self.config.period_colors[2]),
                InputKind::Color,
            )
            .with_default(InputValue::Color(defaults.period_colors[2]))
            .shown_when("coloring", vec![0]),
            StudyInput::new(
                "period_color_4",
                "Period colour 4",
                InputValue::Color(self.config.period_colors[3]),
                InputKind::Color,
            )
            .with_default(InputValue::Color(defaults.period_colors[3]))
            .shown_when("coloring", vec![0]),
            StudyInput::new(
                "block_color",
                "Block colour",
                InputValue::Color(self.config.solid_color),
                InputKind::Color,
            )
            .with_default(InputValue::Color(defaults.solid_color))
            .shown_when("coloring", vec![1]),
            StudyInput::new(
                "outside_value_area_opacity",
                "Opacity outside value area (%)",
                InputValue::Length(
                    (self.config.outside_value_area_opacity * 100.0).round() as usize
                ),
                InputKind::Length(0, 100),
            )
            .with_default(InputValue::Length(45)),
            StudyInput::new(
                "poc",
                "Point of control",
                InputValue::Toggle(self.config.show_poc),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_poc)),
            StudyInput::new(
                "poc_color",
                "Point of control colour",
                color_input(self.config.poc_color),
                InputKind::Color,
            )
            .with_default(InputValue::Color(Color32::PLACEHOLDER))
            .shown_when("poc", [1])
            .in_style_tab(),
            StudyInput::new(
                "value_area_levels",
                "Value area",
                InputValue::Toggle(self.config.show_value_area),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_value_area)),
            StudyInput::new(
                "value_area_high",
                "Value area high",
                InputValue::Toggle(self.config.show_value_area_high),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_value_area_high))
            .shown_when("value_area_levels", [1]),
            StudyInput::new(
                "value_area_low",
                "Value area low",
                InputValue::Toggle(self.config.show_value_area_low),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_value_area_low))
            .shown_when("value_area_levels", [1]),
            StudyInput::new(
                "initial_balance",
                "Initial balance",
                InputValue::Toggle(self.config.show_initial_balance),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_initial_balance)),
            StudyInput::new(
                "initial_balance_minutes",
                "Initial balance (minutes)",
                InputValue::Length(self.config.initial_balance_minutes as usize),
                InputKind::Length(1, 1440),
            )
            .with_default(InputValue::Length(60)),
            StudyInput::new(
                "initial_balance_periods",
                "Initial balance periods (0 = minutes)",
                InputValue::Length(self.config.initial_balance_periods as usize),
                InputKind::Length(0, 100),
            )
            .with_default(InputValue::Length(0)),
            StudyInput::new(
                "initial_balance_extensions",
                "Initial balance extensions",
                InputValue::Toggle(self.config.show_initial_balance_extensions),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_initial_balance_extensions)),
            StudyInput::new(
                "open_price",
                "Open price",
                InputValue::Toggle(self.config.show_opening_range),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_opening_range)),
            StudyInput::new(
                "close_price",
                "Closing price",
                InputValue::Toggle(self.config.show_closing_price),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_closing_price)),
            StudyInput::new(
                "label_open",
                "Open label",
                InputValue::Toggle(self.config.labels.opening_price),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("open_price", [1]),
            StudyInput::new(
                "label_close",
                "Close label",
                InputValue::Toggle(self.config.labels.closing_price),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("close_price", [1]),
            StudyInput::new(
                "label_poor_high",
                "PH label",
                InputValue::Toggle(self.config.labels.poor_high),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("poor_high", [1]),
            StudyInput::new(
                "label_poor_low",
                "PL label",
                InputValue::Toggle(self.config.labels.poor_low),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("poor_low", [1]),
            StudyInput::new(
                "label_single_prints",
                "SP label",
                InputValue::Toggle(self.config.labels.single_prints),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("single_prints", [1]),
            StudyInput::new(
                "label_ibh",
                "IBH label",
                InputValue::Toggle(self.config.labels.initial_balance_high),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("initial_balance", [1]),
            StudyInput::new(
                "label_ibl",
                "IBL label",
                InputValue::Toggle(self.config.labels.initial_balance_low),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("initial_balance", [1]),
            StudyInput::new(
                "poor_high",
                "Poor high",
                InputValue::Toggle(self.config.show_poor_high),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_poor_high)),
            StudyInput::new(
                "poor_low",
                "Poor low",
                InputValue::Toggle(self.config.show_poor_low),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_poor_low)),
            StudyInput::new(
                "extend_poor",
                "Extend poor highs and lows until repaired",
                InputValue::Toggle(self.config.extend_poor_extremes),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.extend_poor_extremes)),
            StudyInput::new(
                "extend_poc",
                "Extend point of control until touched",
                InputValue::Toggle(self.config.extend_poc),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.extend_poc)),
            StudyInput::new(
                "extend_vah",
                "Extend value area high until touched",
                InputValue::Toggle(self.config.extend_value_area_high),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.extend_value_area_high)),
            StudyInput::new(
                "extend_val",
                "Extend value area low until touched",
                InputValue::Toggle(self.config.extend_value_area_low),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.extend_value_area_low)),
            StudyInput::new(
                "extend_single_prints",
                "Extend single prints until touched",
                InputValue::Toggle(self.config.extend_single_prints),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.extend_single_prints)),
            StudyInput::new(
                "volume_profile",
                "Volume profile",
                InputValue::Toggle(self.config.show_volume_profile),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(defaults.show_volume_profile)),
        ];
        inputs.extend(self.volume_inputs());
        let mut custom_inputs = vec![
            StudyInput::new(
                "custom_sessions",
                "Custom sessions",
                InputValue::Choice(self.custom_count - 1),
                InputKind::Choice(
                    (1..=CustomProfileSessions::MAX)
                        .map(|n| n.to_string())
                        .collect(),
                ),
            )
            .with_default(InputValue::Choice(0))
            .shown_when("hours", [2]),
        ];
        for i in 1..CustomProfileSessions::MAX {
            let session = &self.custom[i];
            for (suffix, label, value, kind) in [
                (
                    "start",
                    "start",
                    InputValue::TimeOfDay(session.start),
                    InputKind::TimeOfDay,
                ),
                (
                    "end",
                    "end",
                    InputValue::TimeOfDay(session.end),
                    InputKind::TimeOfDay,
                ),
                (
                    "zone",
                    "time zone",
                    InputValue::TimeZone(session.zone.as_ref().map_or("", TimezoneId::name).into()),
                    InputKind::TimeZone { exchange: true },
                ),
            ] {
                let default = if suffix == "zone" {
                    InputValue::TimeZone(String::new())
                } else {
                    InputValue::TimeOfDay(NaiveTime::MIN)
                };
                custom_inputs.push(
                    StudyInput::new(
                        format!("session_{}_{suffix}", i + 1),
                        format!("Session {} {label}", i + 1),
                        value,
                        kind,
                    )
                    .with_default(default)
                    .shown_when(
                        "custom_sessions",
                        (i..CustomProfileSessions::MAX).collect::<Vec<_>>(),
                    ),
                );
            }
        }
        custom_inputs.extend([
            StudyInput::new(
                "session_overlap",
                "Overlapping hours",
                InputValue::Choice(usize::from(self.overlap == SessionOverlap::InBoth)),
                InputKind::Choice(vec!["Own profile".into(), "In both sessions".into()]),
            )
            .with_default(InputValue::Choice(0))
            .shown_when("hours", [2]),
            StudyInput::new(
                "clip_hours",
                "Clip to trading hours",
                InputValue::Toggle(self.clip_hours),
                InputKind::Toggle,
            )
            .with_default(InputValue::Toggle(false))
            .shown_when("hours", [2]),
        ]);
        let position = inputs
            .iter()
            .position(|input| input.id == "session_zone")
            .unwrap()
            + 1;
        inputs.splice(position..position, custom_inputs);
        // Listed only while each profile covers one trading day, the only profiles Hours and the
        // inputs that depend on it apply to. An editor hides those inputs while this switch is
        // missing and keeps their values.
        if !self.config.joins_sessions() {
            let position = inputs.iter().position(|input| input.id == "hours").unwrap();
            inputs.insert(
                position,
                StudyInput::new(
                    "one_day_profiles",
                    "One-day profiles",
                    InputValue::Toggle(true),
                    InputKind::Toggle,
                )
                .shown_when("display", Vec::new()),
            );
        }
        let (mut rows, mut default_rows) = (self.config.statistics_rows, defaults.statistics_rows);
        let statistics_rows = rows
            .switches()
            .into_iter()
            .zip(default_rows.switches())
            .map(|((name, label, shown), (_, _, default))| {
                StudyInput::new(
                    format!("statistics_{name}"),
                    label,
                    InputValue::Toggle(*shown),
                    InputKind::Toggle,
                )
                .with_default(InputValue::Toggle(*default))
                .shown_when("statistics", [1])
            });
        let position = inputs
            .iter()
            .position(|input| input.id == "statistics")
            .unwrap()
            + 1;
        inputs.splice(position..position, statistics_rows);
        let made_for = (
            self.config.period_minutes as usize,
            self.row_ticks,
            Some((
                PERIODS
                    .iter()
                    .position(|period| *period == self.config.profile_period)
                    .unwrap_or(0),
                self.config.profile_periods as usize,
            )),
        );
        for (id, value) in
            Self::profile_edit_inputs(Some(made_for), &self.config.composites, &self.config.splits)
        {
            let merged = id == "composites";
            let label = if merged {
                "Merged profiles"
            } else {
                "Profile splits"
            };
            inputs.push(
                StudyInput::new(id, label, value, InputKind::Text)
                    .with_text_validator(if merged {
                        |text, _| Self::composites(text).map(drop)
                    } else {
                        |text, _| Self::splits(text).map(drop)
                    })
                    .with_default(InputValue::Text(String::new()))
                    .shown_when("display", Vec::new()),
            );
        }
        for (id, label, value, default) in [
            (
                "include_extreme_single_prints",
                "Retain extreme single prints",
                self.config.include_extreme_single_prints,
                false,
            ),
            (
                "join_disjoint_custom_sessions",
                "Join disjoint custom sessions",
                self.config.join_disjoint_custom_sessions,
                true,
            ),
        ] {
            inputs.push(
                StudyInput::new(id, label, InputValue::Toggle(value), InputKind::Toggle)
                    .with_default(InputValue::Toggle(default))
                    .shown_when("display", Vec::new()),
            );
        }
        inputs
    }
    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), crate::studies::StudyError> {
        // Follows the profile period and length, so it is accepted whatever they are: an input
        // list read before they changed still holds it.
        if id == "one_day_profiles" && matches!(value, InputValue::Toggle(_)) {
            return Ok(());
        }
        let schema = self
            .inputs()
            .into_iter()
            .find(|input| input.id == id)
            .ok_or_else(|| crate::studies::StudyError::rejected(&self.inputs(), id))?;
        let value = crate::studies::inputs::upgrade_saved_value(&schema.kind, value);
        if !schema.accepts(&value) {
            return Err(crate::studies::StudyError::rejected(&self.inputs(), id));
        }
        let window = (0..CustomProfileSessions::MAX).find_map(|i| {
            let prefix = if i == 0 {
                "session_".to_owned()
            } else {
                format!("session_{}_", i + 1)
            };
            id.strip_prefix(&prefix)
                .filter(|field| matches!(*field, "start" | "end" | "zone"))
                .map(|field| (i, field))
        });
        let (i, field) = window.unwrap_or((0, id));
        match (field, value) {
            ("start", InputValue::TimeOfDay(time)) if window.is_some() => {
                self.custom[i].start = time
            }
            ("end", InputValue::TimeOfDay(time)) if window.is_some() => self.custom[i].end = time,
            ("zone", InputValue::TimeZone(text)) if window.is_some() => {
                self.custom[i].zone = if text.is_empty() {
                    None
                } else {
                    Some(TimezoneId::named(&text).ok_or_else(|| {
                        crate::studies::StudyError::InvalidInput {
                            id: id.into(),
                            reason: "names no known time zone".into(),
                        }
                    })?)
                }
            }

            ("period", InputValue::Length(minutes @ 1..=1440)) => {
                self.config.period_minutes = minutes as u32
            }
            ("row_ticks", InputValue::Length(ticks @ 0..=100_000)) => {
                self.row_ticks = ticks;
                self.update_tick_size();
            }
            ("label_open", InputValue::Toggle(v)) => self.config.labels.opening_price = v,
            ("label_close", InputValue::Toggle(v)) => self.config.labels.closing_price = v,
            ("label_poor_high", InputValue::Toggle(v)) => self.config.labels.poor_high = v,
            ("label_poor_low", InputValue::Toggle(v)) => self.config.labels.poor_low = v,
            ("label_single_prints", InputValue::Toggle(v)) => self.config.labels.single_prints = v,
            ("label_ibh", InputValue::Toggle(v)) => self.config.labels.initial_balance_high = v,
            ("label_ibl", InputValue::Toggle(v)) => self.config.labels.initial_balance_low = v,
            ("auto_rows_nearest", InputValue::Toggle(v)) => self.config.auto_rows_nearest = v,
            ("value_area", InputValue::Number(percent)) if (1.0..=100.0).contains(&percent) => {
                self.config.value_area_pct = percent / 100.0
            }
            ("hours", InputValue::Choice(choice @ 0..=4)) => self.hours = choice,
            ("custom_sessions", InputValue::Choice(n @ 0..=4)) => self.custom_count = n + 1,
            ("session_overlap", InputValue::Choice(n @ 0..=1)) => {
                self.overlap = if n == 0 {
                    SessionOverlap::OwnProfile
                } else {
                    SessionOverlap::InBoth
                }
            }
            ("clip_hours", InputValue::Toggle(clip)) => self.clip_hours = clip,
            ("split_sessions", InputValue::Toggle(split)) => self.config.split_sessions = split,
            ("single_prints", InputValue::Toggle(show)) => self.config.show_single_prints = show,
            ("include_extreme_single_prints", InputValue::Toggle(value)) => {
                self.config.include_extreme_single_prints = value
            }
            ("join_disjoint_custom_sessions", InputValue::Toggle(value)) => {
                self.config.join_disjoint_custom_sessions = value
            }
            ("midpoint", InputValue::Toggle(show)) => self.config.show_midpoint = show,
            ("statistics", InputValue::Toggle(show)) => self.config.show_statistics = show,
            (row, InputValue::Toggle(show)) if row.starts_with("statistics_") => {
                let name = &row["statistics_".len()..];
                for (id, _, shown) in self.config.statistics_rows.switches() {
                    if id == name {
                        *shown = show;
                    }
                }
            }
            ("display", InputValue::Choice(choice @ 0..=3)) => {
                self.config.display_mode = DISPLAYS[choice]
            }
            ("sessions", InputValue::Choice(choice @ 0..=1)) => {
                self.config.latest_session_only = choice == 1
            }
            ("split_periods", InputValue::Toggle(split)) => self.config.split_periods = split,
            ("coloring", InputValue::Choice(choice @ 0..=1)) => {
                self.config.color_mode = if choice == 0 {
                    TPOColorMode::ByPeriod
                } else {
                    TPOColorMode::Solid
                }
            }
            ("block_color", InputValue::Color(color)) => self.config.solid_color = color,
            ("outside_value_area_opacity", InputValue::Length(percent @ 0..=100)) => {
                self.config.outside_value_area_opacity = percent as f32 / 100.0
            }
            ("initial_balance_periods", InputValue::Length(n @ 0..=100)) => {
                self.config.initial_balance_periods = n as u32
            }
            ("initial_balance_minutes", InputValue::Length(minutes @ 1..=1440)) => {
                self.config.initial_balance_minutes = minutes as u32
            }
            ("period_color_1", InputValue::Color(color)) => self.config.period_colors[0] = color,
            ("period_color_2", InputValue::Color(color)) => self.config.period_colors[1] = color,
            ("period_color_3", InputValue::Color(color)) => self.config.period_colors[2] = color,
            ("period_color_4", InputValue::Color(color)) => self.config.period_colors[3] = color,
            ("poc", InputValue::Toggle(show)) => self.config.show_poc = show,
            ("poc_color", InputValue::Color(color)) => self.config.poc_color = picked(color),
            ("value_area_levels", InputValue::Toggle(show)) => self.config.show_value_area = show,
            ("value_area_high", InputValue::Toggle(show)) => {
                self.config.show_value_area_high = show
            }
            ("value_area_low", InputValue::Toggle(show)) => self.config.show_value_area_low = show,
            ("profile_period", InputValue::Choice(choice @ 0..=2)) => {
                self.config.profile_period = PERIODS[choice]
            }
            ("profile_periods", InputValue::Length(count @ 1..=100)) => {
                self.config.profile_periods = count as u32
            }
            ("letters_color", InputValue::Color(color)) => self.config.letter_color = picked(color),
            ("initial_balance", InputValue::Toggle(show)) => {
                self.config.show_initial_balance = show
            }
            ("initial_balance_extensions", InputValue::Toggle(show)) => {
                self.config.show_initial_balance_extensions = show
            }
            ("open_price", InputValue::Toggle(show)) => self.config.show_opening_range = show,
            ("close_price", InputValue::Toggle(show)) => self.config.show_closing_price = show,
            ("poor_high", InputValue::Toggle(show)) => self.config.show_poor_high = show,
            ("poor_low", InputValue::Toggle(show)) => self.config.show_poor_low = show,
            ("extend_poor", InputValue::Toggle(show)) => self.config.extend_poor_extremes = show,
            ("extend_poc", InputValue::Toggle(show)) => self.config.extend_poc = show,
            ("extend_vah", InputValue::Toggle(show)) => self.config.extend_value_area_high = show,
            ("extend_val", InputValue::Toggle(show)) => self.config.extend_value_area_low = show,
            ("extend_single_prints", InputValue::Toggle(show)) => {
                self.config.extend_single_prints = show
            }
            ("volume_profile", InputValue::Toggle(show)) => self.config.show_volume_profile = show,
            (volume, value) if volume.starts_with("volume_") => {
                if !self.set_volume_input(volume, value) {
                    return Err(crate::studies::StudyError::rejected(&self.inputs(), id));
                }
            }
            ("composites" | "splits", InputValue::Text(text)) => {
                let rejected = |reason| crate::studies::StudyError::InvalidInput {
                    id: id.into(),
                    reason,
                };
                if id == "composites" {
                    self.composites = Self::composites(&text).map_err(rejected)?;
                } else {
                    self.splits = Self::splits(&text).map_err(rejected)?;
                    self.splits.1.sort_unstable();
                    self.splits.1.dedup();
                }
            }
            _ => return Err(crate::studies::StudyError::rejected(&self.inputs(), id)),
        }
        self.update_session();
        self.update_edits();
        Ok(())
    }
    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        self.instrument_tick = instrument.and_then(|instrument| instrument.tick_size);
        self.update_tick_size();
        false
    }
    fn tpo(&self) -> Option<&TPOConfig> {
        Some(&self.config)
    }
    fn calculate(&mut self, data: &[Bar]) {
        self.values = IndicatorValues::missing(data.len());
    }

    fn update(&mut self, data: &[Bar], _from: usize) {
        self.calculate(data);
    }
    fn is_incremental(&self) -> bool {
        true
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }
    fn line_names(&self) -> Vec<String> {
        Vec::new()
    }
    fn colors(&self) -> Vec<Color32> {
        Vec::new()
    }
    fn set_colors(&mut self, _colors: Vec<Color32>) {}
    fn is_visible(&self) -> bool {
        self.visible
    }
    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
    // The chart draws its profiles from its own bars.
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
    use crate::studies::StudyTemplate;

    /// Caption switches survive templates; omitted fields retain the older caption choices, and
    /// a weekly save from before Hours followed the profile period keeps its values.
    #[test]
    fn caption_switches_reach_the_profile_and_restore() {
        let mut study = TimePriceOpportunity::default();
        for id in [
            "label_open",
            "label_close",
            "label_poor_high",
            "label_poor_low",
            "label_single_prints",
            "label_ibh",
            "label_ibl",
        ] {
            study.set_input(id, InputValue::Toggle(true)).unwrap();
            assert!(
                study
                    .inputs()
                    .iter()
                    .any(|i| i.id == id && i.value == InputValue::Toggle(true))
            );
        }
        let restored = StudyTemplate::from_study(&study).create().unwrap();
        let labels = restored.tpo().unwrap().labels;
        assert!(
            [
                labels.opening_price,
                labels.closing_price,
                labels.poor_high,
                labels.poor_low,
                labels.single_prints,
                labels.initial_balance_high,
                labels.initial_balance_low
            ]
            .into_iter()
            .all(|v| v)
        );
        let legacy: StudyTemplate = serde_json::from_str(r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["row_ticks",{"Length":0}],["value_area",{"Number":70.0}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":false}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["display",{"Choice":0}],["sessions",{"Choice":0}]],"settings":{"show_legend_values":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let old_prints: StudyTemplate = serde_json::from_str(r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["profile_period",{"Choice":0}],["profile_periods",{"Length":1}],["row_ticks",{"Length":1}],["auto_rows_nearest",{"Toggle":false}],["value_area",{"Number":70.0}],["hours",{"Choice":0}],["session_start",{"TimeOfDay":"00:00"}],["session_end",{"TimeOfDay":"00:00"}],["session_zone",{"TimeZone":""}],["custom_sessions",{"Choice":0}],["session_2_start",{"TimeOfDay":"00:00"}],["session_2_end",{"TimeOfDay":"00:00"}],["session_2_zone",{"TimeZone":""}],["session_3_start",{"TimeOfDay":"00:00"}],["session_3_end",{"TimeOfDay":"00:00"}],["session_3_zone",{"TimeZone":""}],["session_4_start",{"TimeOfDay":"00:00"}],["session_4_end",{"TimeOfDay":"00:00"}],["session_4_zone",{"TimeZone":""}],["session_5_start",{"TimeOfDay":"00:00"}],["session_5_end",{"TimeOfDay":"00:00"}],["session_5_zone",{"TimeZone":""}],["session_overlap",{"Choice":0}],["clip_hours",{"Toggle":false}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":true}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["statistics_high_low_range",{"Toggle":false}],["statistics_poc",{"Toggle":true}],["statistics_value_area_high",{"Toggle":true}],["statistics_value_area_low",{"Toggle":true}],["statistics_value_area_range",{"Toggle":false}],["statistics_initial_balance_high",{"Toggle":false}],["statistics_initial_balance_low",{"Toggle":false}],["statistics_initial_balance_range",{"Toggle":true}],["statistics_tpos_above",{"Toggle":true}],["statistics_tpos_below",{"Toggle":true}],["statistics_total_tpos",{"Toggle":false}],["statistics_total_volume",{"Toggle":false}],["statistics_rotation_factor",{"Toggle":true}],["statistics_range_extension",{"Toggle":true}],["display",{"Choice":0}],["letters_color",{"Color":[64,254,0,128]}],["sessions",{"Choice":0}],["split_periods",{"Toggle":false}],["coloring",{"Choice":0}],["period_color_1",{"Color":[214,56,100,255]}],["period_color_2",{"Color":[90,197,97,255]}],["period_color_3",{"Color":[84,185,209,255]}],["period_color_4",{"Color":[93,36,245,255]}],["block_color",{"Color":[189,189,189,255]}],["outside_value_area_opacity",{"Length":45}],["poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["value_area_levels",{"Toggle":true}],["value_area_high",{"Toggle":true}],["value_area_low",{"Toggle":true}],["initial_balance",{"Toggle":true}],["initial_balance_minutes",{"Length":60}],["initial_balance_periods",{"Length":0}],["initial_balance_extensions",{"Toggle":false}],["open_price",{"Toggle":true}],["close_price",{"Toggle":false}],["label_open",{"Toggle":false}],["label_close",{"Toggle":false}],["label_poor_high",{"Toggle":false}],["label_poor_low",{"Toggle":false}],["label_single_prints",{"Toggle":true}],["label_ibh",{"Toggle":false}],["label_ibl",{"Toggle":false}],["poor_high",{"Toggle":false}],["poor_low",{"Toggle":false}],["extend_poor",{"Toggle":false}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}],["extend_single_prints",{"Toggle":true}],["volume_profile",{"Toggle":false}],["volume_poc",{"Toggle":false}],["volume_poc_color",{"Color":[64,254,0,128]}],["volume_poc_style",{"Choice":0}],["volume_value_area_high",{"Toggle":false}],["volume_value_area_high_color",{"Color":[64,254,0,128]}],["volume_value_area_high_style",{"Choice":0}],["volume_value_area_low",{"Toggle":false}],["volume_value_area_low_color",{"Color":[64,254,0,128]}],["volume_value_area_low_style",{"Choice":0}],["volume_values",{"Toggle":false}],["volume_values_color",{"Color":[64,254,0,128]}],["volume_profile_color",{"Color":[64,254,0,128]}],["volume_value_area_color",{"Color":[64,254,0,128]}],["volume_placement",{"Choice":1}],["volume_tpo_value_area",{"Toggle":false}],["composites",{"Text":""}],["splits",{"Text":""}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let start = DateTime::UNIX_EPOCH;
        let mut instrument = Instrument::new("");
        instrument.tick_size = Some(1.0);
        let bars: Vec<_> = [(98.0, 102.0), (99.0, 101.0)]
            .into_iter()
            .enumerate()
            .map(|(i, (low, high))| {
                crate::model::Bar::new(
                    start + chrono::Duration::minutes(i as i64 * 30),
                    low,
                    high,
                    low,
                    high,
                    1.0,
                )
            })
            .collect();
        let name = "Time Price Opportunity";
        let old = old_prints;
        let mut fresh = crate::studies::IndicatorFactory::new()
            .create(name)
            .unwrap();
        fresh.set_input("row_ticks", InputValue::Length(1)).unwrap();
        fresh
            .set_input("single_prints", InputValue::Toggle(true))
            .unwrap();
        let mut explicit = old.clone();
        explicit.inputs.extend([
            (
                "include_extreme_single_prints".to_owned(),
                InputValue::Toggle(false),
            ),
            (
                "join_disjoint_custom_sessions".to_owned(),
                InputValue::Toggle(true),
            ),
        ]);
        let mut partial_prints = old.clone();
        partial_prints.inputs.push((
            "include_extreme_single_prints".to_owned(),
            InputValue::Toggle(false),
        ));
        let mut partial_joining = old.clone();
        partial_joining.inputs.push((
            "join_disjoint_custom_sessions".to_owned(),
            InputValue::Toggle(true),
        ));
        for (mut study, expected, joining) in [
            (fresh, vec![], true),
            (old.create().unwrap(), vec![98.0, 102.0], false),
            (explicit.create().unwrap(), vec![], true),
            (partial_prints.create().unwrap(), vec![], false),
            (partial_joining.create().unwrap(), vec![98.0, 102.0], true),
        ] {
            for _ in 0..2 {
                study.set_instrument(Some(&instrument));
                let config = study.tpo().unwrap();
                assert_eq!(config.join_disjoint_custom_sessions, joining);
                let profiles = crate::model::to_tpo_profiles(
                    &bars,
                    config,
                    &crate::model::Timeframe::Min30.into(),
                );
                assert_eq!(profiles[0].single_prints, expected, "{name}");
                let saved = StudyTemplate::from_study(study.as_ref());
                let serialized = serde_json::to_string(&saved).unwrap();
                study = serde_json::from_str::<StudyTemplate>(&serialized)
                    .unwrap()
                    .create()
                    .unwrap();
                assert_eq!(
                    serde_json::to_string(&StudyTemplate::from_study(study.as_ref())).unwrap(),
                    serialized
                );
            }
        }
        // A weekly study saved with custom hours before Hours followed the profile period restores
        // every value and hides Hours (#4869).
        let weekly: StudyTemplate = serde_json::from_str(r#"{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["profile_period",{"Choice":1}],["profile_periods",{"Length":1}],["row_ticks",{"Length":0}],["auto_rows_nearest",{"Toggle":false}],["value_area",{"Number":70.0}],["hours",{"Choice":2}],["session_start",{"TimeOfDay":"09:30"}],["session_end",{"TimeOfDay":"00:00"}],["session_zone",{"TimeZone":""}],["custom_sessions",{"Choice":0}],["session_2_start",{"TimeOfDay":"00:00"}],["session_2_end",{"TimeOfDay":"00:00"}],["session_2_zone",{"TimeZone":""}],["session_3_start",{"TimeOfDay":"00:00"}],["session_3_end",{"TimeOfDay":"00:00"}],["session_3_zone",{"TimeZone":""}],["session_4_start",{"TimeOfDay":"00:00"}],["session_4_end",{"TimeOfDay":"00:00"}],["session_4_zone",{"TimeZone":""}],["session_5_start",{"TimeOfDay":"00:00"}],["session_5_end",{"TimeOfDay":"00:00"}],["session_5_zone",{"TimeZone":""}],["session_overlap",{"Choice":0}],["clip_hours",{"Toggle":false}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":false}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["statistics_high_low_range",{"Toggle":false}],["statistics_poc",{"Toggle":true}],["statistics_value_area_high",{"Toggle":true}],["statistics_value_area_low",{"Toggle":true}],["statistics_value_area_range",{"Toggle":false}],["statistics_initial_balance_high",{"Toggle":false}],["statistics_initial_balance_low",{"Toggle":false}],["statistics_initial_balance_range",{"Toggle":true}],["statistics_tpos_above",{"Toggle":true}],["statistics_tpos_below",{"Toggle":true}],["statistics_total_tpos",{"Toggle":false}],["statistics_total_volume",{"Toggle":false}],["statistics_rotation_factor",{"Toggle":true}],["statistics_range_extension",{"Toggle":true}],["display",{"Choice":0}],["letters_color",{"Color":[64,254,0,128]}],["sessions",{"Choice":0}],["split_periods",{"Toggle":false}],["coloring",{"Choice":0}],["period_color_1",{"Color":[214,56,100,255]}],["period_color_2",{"Color":[90,197,97,255]}],["period_color_3",{"Color":[84,185,209,255]}],["period_color_4",{"Color":[93,36,245,255]}],["block_color",{"Color":[189,189,189,255]}],["outside_value_area_opacity",{"Length":45}],["poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["value_area_levels",{"Toggle":true}],["value_area_high",{"Toggle":true}],["value_area_low",{"Toggle":true}],["initial_balance",{"Toggle":true}],["initial_balance_minutes",{"Length":60}],["initial_balance_periods",{"Length":0}],["initial_balance_extensions",{"Toggle":false}],["open_price",{"Toggle":true}],["close_price",{"Toggle":false}],["label_open",{"Toggle":false}],["label_close",{"Toggle":false}],["label_poor_high",{"Toggle":false}],["label_poor_low",{"Toggle":false}],["label_single_prints",{"Toggle":false}],["label_ibh",{"Toggle":false}],["label_ibl",{"Toggle":false}],["poor_high",{"Toggle":false}],["poor_low",{"Toggle":false}],["extend_poor",{"Toggle":false}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}],["extend_single_prints",{"Toggle":false}],["volume_profile",{"Toggle":false}],["volume_poc",{"Toggle":false}],["volume_poc_color",{"Color":[64,254,0,128]}],["volume_poc_style",{"Choice":0}],["volume_value_area_high",{"Toggle":false}],["volume_value_area_high_color",{"Color":[64,254,0,128]}],["volume_value_area_high_style",{"Choice":0}],["volume_value_area_low",{"Toggle":false}],["volume_value_area_low_color",{"Color":[64,254,0,128]}],["volume_value_area_low_style",{"Choice":0}],["volume_values",{"Toggle":false}],["volume_values_color",{"Color":[64,254,0,128]}],["volume_profile_color",{"Color":[64,254,0,128]}],["volume_value_area_color",{"Color":[64,254,0,128]}],["volume_placement",{"Choice":1}],["volume_tpo_value_area",{"Toggle":false}],["composites",{"Text":""}],["splits",{"Text":""}],["include_extreme_single_prints",{"Toggle":false}],["join_disjoint_custom_sessions",{"Toggle":true}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"}"#).unwrap();
        let inputs = weekly.create().unwrap().inputs();
        for (id, value) in &weekly.inputs {
            let input = inputs.iter().find(|input| input.id == *id).unwrap();
            assert_eq!(&input.value, value, "{id}");
        }
        let hours = inputs.iter().find(|input| input.id == "hours").unwrap();
        assert!(!hours.is_shown(&inputs));
        #[cfg(all(feature = "ui", feature = "drawings"))]
        {
            let layout = crate::widget::SavedLayout::from_json(r#"{"version":3,"mode":"Single","charts":[{"main_scale":"Right","symbol":"","interval":"Min30","extended_hours":false,"overnight_hours":false,"chart_type":"TimePriceOpportunity","chart_type_params":{"footprint_modes":["Ladder"],"footprint_profile":false,"footprint_color_by":"VolumeSteps","footprint_intensity":"Bar","footprint_colors":[null,null,null,null],"footprint_imbalance_colors":[null,null],"footprint_step_colors":[[null,null,null,null],[null,null,null,null]],"footprint_row_ticks":0,"footprint_row_atr":false,"footprint_row_atr_length":14,"footprint_auto_row_height":16.0,"footprint_min_text_height":12.0,"footprint_imbalance":true,"footprint_poc":true,"footprint_value_area":0.7,"footprint_imbalance_ratio":3.0,"footprint_imbalance_min_volume":0.0,"footprint_diagonal":true,"footprint_stacked_imbalances":false,"footprint_stack":3,"footprint_zones_until_broken":false,"footprint_naked_poc":false,"footprint_delta_poc":false,"footprint_unfinished_auctions":false,"footprint_cluster_share":null,"footprint_single_print_max":null,"footprint_delta_percent":null,"footprint_ratio":null,"footprint_extend_bars":null,"footprint_extreme_ratio":false,"footprint_pullback":false,"footprint_abbreviate":true,"footprint_show_zero":true,"footprint_font_size":[10.0,10.0],"footprint_info_box":true,"footprint_statistics":false,"footprint_statistics_rows":["Volume","Delta","DeltaPercent"],"footprint_session_cumulative_delta":false,"profile":{"session":"Chart","rows":{"Count":24},"mode":"BidAsk","developing_poc":false,"developing_value_area":false,"extend_poc":false,"extend_vah":false,"extend_val":false,"nodes":null,"value_area":0.7,"value_area_guides":false,"poc":true,"poc_color":null,"value_area_high":true,"value_area_high_color":null,"value_area_low":true,"value_area_low_color":null,"up_volume_color":null,"down_volume_color":null,"value_area_up_color":null,"value_area_down_color":null,"right_aligned":false,"width":1.0,"values":false,"values_color":null,"session_box":true,"session_box_color":null},"styles":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_gradient":false,"line_gradient_start":[41,98,255,255],"line_gradient_end":[156,39,176,255],"step_line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_with_markers":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":3.0,"area":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"top_fill":[18,44,115,115],"bottom_fill":[0,0,0,0],"relative_gradient":true,"invert_filled_area":false},"baseline":{"above":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"below":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"above_fill":[2,43,36,71],"below_fill":[67,15,19,71],"above_fill_at_base":[0,8,7,13],"below_fill_at_base":[12,3,4,13]},"line_price_source":null,"step_line_price_source":null,"line_with_markers_price_source":null,"area_price_source":null,"baseline_price_source":null,"hlc_area":{"high_line_visible":true,"high_line":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"low_line_visible":true,"low_line":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"close_line":{"color":[134,137,147,255],"width":2.0,"style":"Solid","line_type":"Simple"},"high_to_close_fill_visible":true,"high_to_close_fill":[2,31,26,51],"close_to_low_fill_visible":true,"close_to_low_fill":[48,11,14,51]},"candles":{"body_visible":true,"wick_visible":true,"color_by_previous_close":false},"hollow":{"body_visible":true,"border_visible":true,"wick_visible":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"volume_candles":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"heikin":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255],"real_price_only":false},"bars":{"open_visible":true,"thin_bars":true,"color_by_previous_close":false},"columns":{"price_source":"Close","color_by_previous_close":true,"up_color":[4,77,65,128],"down_color":[121,27,35,128]},"high_low":{"bar_color":[41,98,255,255],"labels_visible":true,"label_color":[64,254,0,128],"label_font_size":7.0},"renko":{"border_visible":true,"border_up":null,"border_down":null,"wick_up":null,"wick_down":null},"line_break":{"border_visible":true,"border_up":null,"border_down":null},"kagi":{"thick_width":2.5,"thin_width":1.5,"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"point_figure":{"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"range":{"thin_bars":true,"blocks":false,"phantom_bars":false,"legacy_gap_bars":false,"up_color":[8,153,129,255],"down_color":[242,54,69,255],"forming_up":[169,220,195,255],"forming_down":[245,166,174,255]},"tpo_line":{"color":[64,254,0,128],"width":1.0,"style":"Solid","line_type":"Simple"},"tpo_price_source":"Close","crosshair_marker_radius":0.0,"crosshair_marker_fill":null,"crosshair_marker_border_color":null,"crosshair_marker_border_width":2.0,"last_price_animation":"Disabled"},"renko_size_method":"Fixed","kagi_size_method":"Fixed","range_size_method":"Fixed","pnf_size_method":"Fixed","renko_source":"Close","kagi_source":"Close","line_break_source":"Close","pnf_source":"HighLow","renko_wicks":false,"renko_brick_size":1.0,"kagi_reversal":1.0,"range_size":1.0,"pnf_box_size":1.0,"pnf_reversal":3,"line_break_count":3,"pnf_one_step_back":false,"renko_real_price":true,"kagi_real_price":true,"line_break_real_price":true,"pnf_real_price":true,"baseline":{"PercentOfPane":50.0},"columns_base":null,"tpo_period_minutes":30,"tpo_initial_balance_minutes":60,"tpo_initial_balance_periods":0,"tpo_poor_highs_lows":false,"tpo_poor_high":false,"tpo_poor_low":false,"tpo_extend_poor":false,"tpo_extend_poc":false,"tpo_extend_vah":false,"tpo_extend_val":false,"tpo_extend_single_prints":true,"tpo_initial_balance_extensions":false,"tpo_row_ticks":1,"tpo_auto_rows_nearest":false,"tpo_value_area":70.0,"tpo_split_sessions":false,"tpo_session":"Chart","tpo_single_prints":true,"tpo_midpoint":false,"tpo_letters":true,"tpo_blocks":true,"tpo_statistics":false,"tpo_statistics_rows":{"high_low_range":false,"poc":true,"value_area_high":true,"value_area_low":true,"value_area_range":false,"initial_balance_high":false,"initial_balance_low":false,"initial_balance_range":true,"tpos_above":true,"tpos_below":true,"total_tpos":false,"total_volume":false,"rotation_factor":true,"range_extension":true},"tpo_colored_blocks":true,"tpo_block_colors":[[214,56,100,255],[90,197,97,255],[84,185,209,255],[93,36,245,255]],"tpo_block_color":[189,189,189,255],"tpo_outside_value_area_opacity":45,"tpo_profile_period":"Session","tpo_profile_periods":1,"tpo_split_periods":false,"tpo_initial_balance":true,"tpo_labels":{"poc":true,"value_area_high":true,"value_area_low":true,"midpoint":true,"initial_balance_high":false,"initial_balance_low":false,"opening_price":false,"closing_price":false,"poor_high":false,"poor_low":false,"single_prints":true,"prices":true},"tpo_level_tags":false,"tpo_poc":true,"tpo_value_area_levels":true,"tpo_open_price":true,"tpo_close_price":false,"tpo_volume_profile":false,"tpo_volume":{"poc":false,"poc_color":null,"poc_style":"Solid","value_area_high":false,"value_area_high_color":null,"value_area_high_style":"Solid","value_area_low":false,"value_area_low_color":null,"value_area_low_style":"Solid","values":false,"values_color":null,"color":null,"value_area_color":null,"left":false,"tpo_value_area_rows":false},"tpo_composites":[],"tpo_splits":[]},"main_series_visible":true,"main_series_alerts":{"visible":true,"labels":true},"settings":{"chart_type":"TimePriceOpportunity","chart_type_params":{"footprint_modes":["Ladder"],"footprint_profile":false,"footprint_color_by":"VolumeSteps","footprint_intensity":"Bar","footprint_colors":[null,null,null,null],"footprint_imbalance_colors":[null,null],"footprint_step_colors":[[null,null,null,null],[null,null,null,null]],"footprint_row_ticks":0,"footprint_row_atr":false,"footprint_row_atr_length":14,"footprint_auto_row_height":16.0,"footprint_min_text_height":12.0,"footprint_imbalance":true,"footprint_poc":true,"footprint_value_area":0.7,"footprint_imbalance_ratio":3.0,"footprint_imbalance_min_volume":0.0,"footprint_diagonal":true,"footprint_stacked_imbalances":false,"footprint_stack":3,"footprint_zones_until_broken":false,"footprint_naked_poc":false,"footprint_delta_poc":false,"footprint_unfinished_auctions":false,"footprint_cluster_share":null,"footprint_single_print_max":null,"footprint_delta_percent":null,"footprint_ratio":null,"footprint_extend_bars":null,"footprint_extreme_ratio":false,"footprint_pullback":false,"footprint_abbreviate":true,"footprint_show_zero":true,"footprint_font_size":[10.0,10.0],"footprint_info_box":true,"footprint_statistics":false,"footprint_statistics_rows":["Volume","Delta","DeltaPercent"],"footprint_session_cumulative_delta":false,"profile":{"session":"Chart","rows":{"Count":24},"mode":"BidAsk","developing_poc":false,"developing_value_area":false,"extend_poc":false,"extend_vah":false,"extend_val":false,"nodes":null,"value_area":0.7,"value_area_guides":false,"poc":true,"poc_color":null,"value_area_high":true,"value_area_high_color":null,"value_area_low":true,"value_area_low_color":null,"up_volume_color":null,"down_volume_color":null,"value_area_up_color":null,"value_area_down_color":null,"right_aligned":false,"width":1.0,"values":false,"values_color":null,"session_box":true,"session_box_color":null},"styles":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_gradient":false,"line_gradient_start":[41,98,255,255],"line_gradient_end":[156,39,176,255],"step_line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"line_with_markers":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":3.0,"area":{"line":{"color":[41,98,255,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"top_fill":[18,44,115,115],"bottom_fill":[0,0,0,0],"relative_gradient":true,"invert_filled_area":false},"baseline":{"above":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"below":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"marker_radius":0.0,"above_fill":[2,43,36,71],"below_fill":[67,15,19,71],"above_fill_at_base":[0,8,7,13],"below_fill_at_base":[12,3,4,13]},"line_price_source":null,"step_line_price_source":null,"line_with_markers_price_source":null,"area_price_source":null,"baseline_price_source":null,"hlc_area":{"high_line_visible":true,"high_line":{"color":[8,153,129,255],"width":2.0,"style":"Solid","line_type":"Simple"},"low_line_visible":true,"low_line":{"color":[242,54,69,255],"width":2.0,"style":"Solid","line_type":"Simple"},"close_line":{"color":[134,137,147,255],"width":2.0,"style":"Solid","line_type":"Simple"},"high_to_close_fill_visible":true,"high_to_close_fill":[2,31,26,51],"close_to_low_fill_visible":true,"close_to_low_fill":[48,11,14,51]},"candles":{"body_visible":true,"wick_visible":true,"color_by_previous_close":false},"hollow":{"body_visible":true,"border_visible":true,"wick_visible":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"volume_candles":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"heikin":{"body_visible":true,"border_visible":true,"wick_visible":true,"color_by_previous_close":false,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255],"real_price_only":false},"bars":{"open_visible":true,"thin_bars":true,"color_by_previous_close":false},"columns":{"price_source":"Close","color_by_previous_close":true,"up_color":[4,77,65,128],"down_color":[121,27,35,128]},"high_low":{"bar_color":[41,98,255,255],"labels_visible":true,"label_color":[64,254,0,128],"label_font_size":7.0},"renko":{"border_visible":true,"border_up":null,"border_down":null,"wick_up":null,"wick_down":null},"line_break":{"border_visible":true,"border_up":null,"border_down":null},"kagi":{"thick_width":2.5,"thin_width":1.5,"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"point_figure":{"up_color":[8,153,129,255],"down_color":[242,54,69,255]},"range":{"thin_bars":true,"blocks":false,"phantom_bars":false,"legacy_gap_bars":false,"up_color":[8,153,129,255],"down_color":[242,54,69,255],"forming_up":[169,220,195,255],"forming_down":[245,166,174,255]},"tpo_line":{"color":[64,254,0,128],"width":1.0,"style":"Solid","line_type":"Simple"},"tpo_price_source":"Close","crosshair_marker_radius":0.0,"crosshair_marker_fill":null,"crosshair_marker_border_color":null,"crosshair_marker_border_width":2.0,"last_price_animation":"Disabled"},"renko_size_method":"Fixed","kagi_size_method":"Fixed","range_size_method":"Fixed","pnf_size_method":"Fixed","renko_source":"Close","kagi_source":"Close","line_break_source":"Close","pnf_source":"HighLow","renko_wicks":false,"renko_brick_size":1.0,"kagi_reversal":1.0,"range_size":1.0,"pnf_box_size":1.0,"pnf_reversal":3,"line_break_count":3,"pnf_one_step_back":false,"renko_real_price":true,"kagi_real_price":true,"line_break_real_price":true,"pnf_real_price":true,"baseline":{"PercentOfPane":50.0},"columns_base":null,"tpo_period_minutes":30,"tpo_initial_balance_minutes":60,"tpo_initial_balance_periods":0,"tpo_poor_highs_lows":false,"tpo_poor_high":false,"tpo_poor_low":false,"tpo_extend_poor":false,"tpo_extend_poc":false,"tpo_extend_vah":false,"tpo_extend_val":false,"tpo_extend_single_prints":true,"tpo_initial_balance_extensions":false,"tpo_row_ticks":1,"tpo_auto_rows_nearest":false,"tpo_value_area":70.0,"tpo_split_sessions":false,"tpo_session":"Chart","tpo_single_prints":true,"tpo_midpoint":false,"tpo_letters":true,"tpo_blocks":true,"tpo_statistics":false,"tpo_statistics_rows":{"high_low_range":false,"poc":true,"value_area_high":true,"value_area_low":true,"value_area_range":false,"initial_balance_high":false,"initial_balance_low":false,"initial_balance_range":true,"tpos_above":true,"tpos_below":true,"total_tpos":false,"total_volume":false,"rotation_factor":true,"range_extension":true},"tpo_colored_blocks":true,"tpo_block_colors":[[214,56,100,255],[90,197,97,255],[84,185,209,255],[93,36,245,255]],"tpo_block_color":[189,189,189,255],"tpo_outside_value_area_opacity":45,"tpo_profile_period":"Session","tpo_profile_periods":1,"tpo_split_periods":false,"tpo_initial_balance":true,"tpo_labels":{"poc":true,"value_area_high":true,"value_area_low":true,"midpoint":true,"initial_balance_high":false,"initial_balance_low":false,"opening_price":false,"closing_price":false,"poor_high":false,"poor_low":false,"single_prints":true,"prices":true},"tpo_level_tags":false,"tpo_poc":true,"tpo_value_area_levels":true,"tpo_open_price":true,"tpo_close_price":false,"tpo_volume_profile":false,"tpo_volume":{"poc":false,"poc_color":null,"poc_style":"Solid","value_area_high":false,"value_area_high_color":null,"value_area_high_style":"Solid","value_area_low":false,"value_area_low_color":null,"value_area_low_style":"Solid","values":false,"values_color":null,"color":null,"value_area_color":null,"left":false,"tpo_value_area_rows":false},"tpo_composites":[],"tpo_splits":[]},"price_source":"Close","candle_colors":{"color_by_previous_close":false,"show_body":true,"show_border":false,"show_wick":true,"body_up":[8,153,129,255],"body_down":[242,54,69,255],"border_up":[8,153,129,255],"border_down":[242,54,69,255],"wick_up":[8,153,129,255],"wick_down":[242,54,69,255]},"precision":"Default","timezone":"UTC","show_price_targets":false,"price_target_positive_color":[64,254,0,128],"price_target_negative_color":[64,254,0,128],"adjust_for_dividends":false,"session_background":{"show_extended_hours":true,"extended_hours_color":[64,254,0,128],"premarket_color":[20,12,0,20],"postmarket_color":[3,8,20,20],"shade_premarket":true,"shade_postmarket":true,"shade_overnight":true,"overnight_hours_color":[17,0,20,20]},"back_adjust_futures":false,"settlement_as_close":true,"order_flow":{"show_heatmap":false,"heatmap":{"brightness":1.0,"lower_cutoff":0.0,"full_intensity_size":null},"heatmap_retention":null,"show_order_book":false,"order_book":{"filter":{"min_size":0.0,"min_age":null,"max_age":null,"exclude_participants":[]},"profile":"Total","quantity_unit":null,"tiers":null,"tier_colors":null},"show_volume_bubbles":false,"volume_bubbles":{"min_diameter":4.0,"max_diameter":40.0,"opacity":128,"buy_color":[8,153,129,255],"sell_color":[242,54,69,255],"neutral_color":[150,150,150,255],"color_by":"Side","scaling_mode":"Area","clamp_std_devs":null,"show_border":false,"border_color":[100,100,100,100],"min_size_filter":null,"grouping":"Ungrouped","shaded":true}},"status_line":{"show_logo":true,"show_symbol":true,"title_as_description":true,"show_market_status":true,"show_quote_boxes":true,"quote_panel":false,"show_indicator_titles":true,"show_indicator_inputs":true,"show_indicator_values":true,"show_ohlc":true,"show_change":true,"show_change_percent":true,"show_volume":false,"show_last_day_change":false,"compact_legend":true,"compact_legend_day_change":true,"show_indicator_background":true,"indicator_background_opacity":60},"scales_and_lines":{"axis_layout":{"side":null,"hide_unused":true},"show_currency":true,"show_unit":true,"currency_unit_on_hover":true,"show_scale_mode_buttons":true,"show_plus_button":true,"allow_label_overlap":false,"lock_price_to_bar_ratio":false,"price_to_bar_ratio":1.0,"symbol_price_color":null,"price_line_width":1.0,"price_line_style":"Dashed","show_last_price_change":false,"show_study_values":true,"study_value_color":null,"show_symbol_name":false,"show_study_names":false,"show_extended_session_price":true,"extended_session_price_color":[251,142,1,255],"auto_scale":true,"log_scale":false,"percentage_scale":false,"indexed_to_100":false,"invert_scale":false,"price_scale_left":false,"show_last_price_label":true,"show_prev_close_label":false,"show_price_line":true,"price_line_source":"LastBar","thousands_sep":"Comma","date_format":"Default","use_24_hour":true,"weekday_names":"Default","keep_left_edge_on_interval_change":false,"show_countdown":true,"show_bid_ask":false,"show_bid_ask_lines":null,"show_high_low":false,"show_high_low_lines":null,"show_prev_close":false,"prev_close_line":{"color":null,"width":1.0,"style":"Dotted"}},"chart_basic_styles":{"background_type":"Solid","background_color":[0,0,0,255],"background_gradient_top":[0,0,0,255],"background_gradient_bottom":[0,0,0,255]},"grid_lines":{"mode":"Both","horizontal_color":[34,34,34,255],"vertical_color":[34,34,34,255]},"crosshair":{"color":[64,254,0,128],"line_width":1.0,"line_style":"Dashed"},"crosshair_lines":{"vertical_line":true,"horizontal_line":true,"time_label":true,"price_label":true},"conflation":{"Threshold":1.0},"watermark":{"mode":"ReplayMode","color":[34,34,34,255]},"scales_appearance":{"text_color":[255,255,255,255],"font_size":12,"font_family":"Proportional","lines_color":[0,0,0,0]},"btns":{"navigation":"VisibleOnMouseOver","pane":"VisibleOnMouseOver"},"margins":{"top_percent":10.0,"bottom_percent":8.0,"right_bars":2.5},"trading":{"instant_orders":false,"compact_ticket":false,"undocked_ticket":false,"bid_ask_labels":false,"play_execution_sound":false,"execution_sound":"","execution_sound_volume":1.0,"notifications":"All","show_positions":true,"position_pnl":true,"position_pnl_unit":"Money","reverse_button":true,"extend_lines":true,"label_alignment":"Right","separate_labels":false,"include_in_image":false,"show_orders":true,"bracket_pnl":true,"bracket_pnl_unit":"Money","show_executions":true,"show_execution_labels":true,"show_execution_prices":false},"alerts":{"sound":"","sound_volume":1.0,"show_alerts":true,"show_alert_labels":true,"alert_color":[255,152,0,255],"show_active_only":true,"notification_seconds":20,"close_toasts":true,"desktop_notifications":false},"events":{"show_dividends":true,"show_splits":true,"show_earnings":false,"show_earnings_breaks":false,"show_economic_events":false,"show_news":true,"show_news_notifications":false,"show_ideas":true},"show_session_breaks":false},"config":{"bullish_color":[8,153,129,255],"bearish_color":[242,54,69,255],"bullish_border_color":null,"bearish_border_color":null,"bullish_wick_color":null,"bearish_wick_color":null,"price_source":"Close","conflation_threshold":1.0,"background_color":[0,0,0,255],"background_style":"Solid","grid_color":[34,34,34,255],"vertical_grid_color":null,"grid_line_style":"Dotted","vertical_grid_line_style":null,"text_color":[255,255,255,255],"axis_font_size":null,"axis_font_family":"Proportional","thousands_sep":",","candle_width":0.6,"wick_width":1.0,"candle_border_width":0.0,"show_grid":true,"show_horizontal_grid":true,"show_vertical_grid":true,"show_volume":true,"volume_height_fraction":0.12,"volume_baseline_inset":12.0,"padding":0.0,"show_time_labels":true,"show_ohlc_info":true,"title_as_description":true,"show_quote_boxes":true,"quote_panel":false,"show_ohlc_change":true,"show_ohlc_change_percent":true,"show_legend_volume":false,"show_indicator_inputs":true,"show_legend_badge":true,"show_market_status":true,"show_last_day_change":false,"compact_legend":true,"compact_legend_day_change":true,"show_indicator_backdrop":true,"indicator_backdrop_opacity":0.6,"show_currency":true,"show_unit":true,"currency_unit_on_hover":true,"show_scale_mode_buttons":true,"show_plus_button":true,"show_extended_session_price":true,"extended_session_price_color":[251,142,1,255],"show_right_axis":true,"show_left_axis":false,"right_axis_width":70.0,"left_axis_width":70.0,"price_axis":{"allow_label_overlap":false,"show_study_values":true,"study_value_color":null,"show_symbol_name":false,"show_study_names":false,"border_visible":false,"border_color":null,"ticks_visible":false,"edge_ticks_visible":false,"hide_clipped_labels":true},"right_axis_scale_mode":"Normal","left_axis_scale_mode":"Normal","show_symbol_labels":true,"show_symbol_last_val":true,"show_symbol_last_change":false,"show_price_line":true,"show_prev_close_line":false,"prev_close_line":{"color":null,"width":1.0,"style":"Dotted"},"show_symbol_prev_close":false,"show_indicator_labels":true,"show_indicator_last_val":true,"lock_price_to_bar_ratio":false,"scale_price_chart_only":false,"show_bid_ask":false,"show_bid_ask_lines":null,"bid_line":{"color":null,"width":1.0,"style":"Dotted"},"ask_line":{"color":null,"width":1.0,"style":"Dotted"},"show_high_low":false,"show_high_low_lines":null,"high_line":{"color":null,"width":1.0,"style":"Dotted"},"low_line":{"color":null,"width":1.0,"style":"Dotted"},"show_average_close_line":false,"show_average_close_label":false,"average_close_line":{"color":null,"width":1.0,"style":"Dotted"},"show_countdown":true,"show_realtime_btn":true,"realtime_button_pos":"BottomRight","realtime_button_text":null,"realtime_button_size":[28.0,28.0],"realtime_button_color":[64,254,0,128],"realtime_button_hover_color":[64,254,0,128],"realtime_button_text_color":[64,254,0,128],"navigation_buttons":"OnHover","pane_buttons":"OnHover","show_session_breaks":false,"session_break_color":[73,133,231,255],"session_break_style":"Dashed","session_break_width":1.0,"session_config":null,"show_extended_hours":true,"extended_hours_color":[64,254,0,128],"price_target_positive_color":[64,254,0,128],"price_target_negative_color":[64,254,0,128],"premarket_color":[20,12,0,20],"postmarket_color":[3,8,20,20],"shade_premarket":true,"shade_postmarket":true,"overnight_hours_color":[17,0,20,20],"shade_overnight":true,"show_watermark":false,"watermark_text":null,"watermark_description":false,"watermark_color":[34,34,34,255],"watermark_font_size":48.0,"watermark_pos":"Center","skip_background":false},"palette":{"bullish_color":[8,153,129,255],"bearish_color":[242,54,69,255],"bullish_border_color":null,"bearish_border_color":null,"bullish_wick_color":null,"bearish_wick_color":null,"price_source":"Close","conflation_threshold":1.0,"background_color":[0,0,0,255],"background_style":"Solid","grid_color":[34,34,34,255],"vertical_grid_color":null,"grid_line_style":"Dotted","vertical_grid_line_style":null,"text_color":[255,255,255,255],"axis_font_size":null,"axis_font_family":"Proportional","thousands_sep":",","candle_width":0.6,"wick_width":1.0,"candle_border_width":0.0,"show_grid":true,"show_horizontal_grid":true,"show_vertical_grid":true,"show_volume":true,"volume_height_fraction":0.12,"volume_baseline_inset":12.0,"padding":0.0,"show_time_labels":true,"show_ohlc_info":true,"title_as_description":true,"show_quote_boxes":true,"quote_panel":false,"show_ohlc_change":true,"show_ohlc_change_percent":true,"show_legend_volume":false,"show_indicator_inputs":true,"show_legend_badge":true,"show_market_status":true,"show_last_day_change":false,"compact_legend":true,"compact_legend_day_change":true,"show_indicator_backdrop":true,"indicator_backdrop_opacity":0.6,"show_currency":true,"show_unit":true,"currency_unit_on_hover":true,"show_scale_mode_buttons":true,"show_plus_button":true,"show_extended_session_price":true,"extended_session_price_color":[251,142,1,255],"show_right_axis":true,"show_left_axis":false,"right_axis_width":70.0,"left_axis_width":70.0,"price_axis":{"allow_label_overlap":false,"show_study_values":true,"study_value_color":null,"show_symbol_name":false,"show_study_names":false,"border_visible":false,"border_color":null,"ticks_visible":false,"edge_ticks_visible":false,"hide_clipped_labels":true},"right_axis_scale_mode":"Normal","left_axis_scale_mode":"Normal","show_symbol_labels":true,"show_symbol_last_val":true,"show_symbol_last_change":false,"show_price_line":true,"show_prev_close_line":false,"prev_close_line":{"color":null,"width":1.0,"style":"Dotted"},"show_symbol_prev_close":false,"show_indicator_labels":true,"show_indicator_last_val":true,"lock_price_to_bar_ratio":false,"scale_price_chart_only":false,"show_bid_ask":false,"show_bid_ask_lines":null,"bid_line":{"color":null,"width":1.0,"style":"Dotted"},"ask_line":{"color":null,"width":1.0,"style":"Dotted"},"show_high_low":false,"show_high_low_lines":null,"high_line":{"color":null,"width":1.0,"style":"Dotted"},"low_line":{"color":null,"width":1.0,"style":"Dotted"},"show_average_close_line":false,"show_average_close_label":false,"average_close_line":{"color":null,"width":1.0,"style":"Dotted"},"show_countdown":true,"show_realtime_btn":true,"realtime_button_pos":"BottomRight","realtime_button_text":null,"realtime_button_size":[28.0,28.0],"realtime_button_color":[64,254,0,128],"realtime_button_hover_color":[64,254,0,128],"realtime_button_text_color":[64,254,0,128],"navigation_buttons":"OnHover","pane_buttons":"OnHover","show_session_breaks":false,"session_break_color":[73,133,231,255],"session_break_style":"Dashed","session_break_width":1.0,"session_config":null,"show_extended_hours":true,"extended_hours_color":[64,254,0,128],"price_target_positive_color":[64,254,0,128],"price_target_negative_color":[64,254,0,128],"premarket_color":[20,12,0,20],"postmarket_color":[3,8,20,20],"shade_premarket":true,"shade_postmarket":true,"overnight_hours_color":[17,0,20,20],"shade_overnight":true,"show_watermark":false,"watermark_text":null,"watermark_description":false,"watermark_color":[34,34,34,255],"watermark_font_size":48.0,"watermark_pos":"Center","skip_background":false},"options":{"time_scale":{"right_offset":2.5,"right_offset_pixels":null,"bar_spacing":6.0,"min_bar_spacing":0.5,"max_bar_spacing":0.0,"fix_left_edge":false,"fix_right_edge":false,"lock_visible_time_range_on_resize":false,"keep_left_edge_on_interval_change":false,"right_bar_stays_on_scroll":false,"shift_visible_range_on_new_bar":true,"allow_shift_visible_range_on_whitespace_replacement":false,"ignore_whitespace_indices":false,"ignore_hidden_indices":false,"time_visible":true,"seconds_visible":true,"use_24_hour":true,"weekday_names":"Default","ticks_visible":false,"uniform_distribution":false,"allow_bold_labels":true,"tick_mark_max_character_length":8,"minimum_height":0.0,"border_visible":false,"border_color":null,"timezone":"Utc"},"handle_scroll":{"enabled":true,"mouse_wheel":true,"pressed_mouse_move":true,"horz_touch_drag":true,"vert_touch_drag":true},"handle_scale":{"enabled":true,"mouse_wheel":true,"pinch":true,"axis_pressed_mouse_move":{"time":true,"price":true},"axis_double_click_reset":{"time":true,"price":true}},"kinetic_scroll":{"enabled":true,"mouse":false,"min_scroll_speed":0.2,"max_scroll_speed":50.0,"damping_coeff":0.95,"scroll_min_move":15.0},"keyboard":{"enabled":true,"pan_amount":1.0,"zoom_step":0.2},"crosshair":{"mode":"Normal","style":"Full","vert_line_style":"Dashed","horz_line_style":"Dashed","vert_line_visible":true,"horz_line_visible":true,"vert_line_color":[64,254,0,128],"horz_line_color":[64,254,0,128],"vert_line_width":1.0,"horz_line_width":1.0,"label_visible":true,"vert_label_visible":true,"horz_label_visible":true,"vert_label_background_color":[64,254,0,128],"horz_label_background_color":[64,254,0,128],"label_text_color":[64,254,0,128]},"tracking_mode":{"exit_mode":"OnNextTap"},"tooltip":{"enabled":true,"on_long_press":false,"touch_long_press":true,"long_press_delay":{"secs":0,"nanos":500000000},"touch_exit_mode":"OnNextTap","long_press_order":false,"mode":"Floating","show_ohlc":true,"show_volume":true,"show_volume_details":false,"show_change":true,"show_time":true,"show_indicators":true,"magnifier_zoom":2.0,"magnifier_size":120.0,"background_color":[64,254,0,128],"text_color":[64,254,0,128],"border_color_bullish":[64,254,0,128],"border_color_bearish":[64,254,0,128],"font_size":11.0,"price_precision":8,"tracking_bar_height":24.0,"tracking_bar_background":[64,254,0,128]},"hovered_series_on_top":false},"price_scale":{"options":{"mode":"Normal","invert_scale":false,"scale_margins":{"top":0.1,"bottom":0.08},"tick_marks":{"min_spacing":20.0,"max_marks":100,"target_density":2.5,"min_price_step":null}},"range":{"min":0.0,"max":100.0},"transform":{"mode":"Normal","base":0.0},"manual":false,"level":0.0,"price_precision":null,"tick_size":null,"bar_ratio":null},"maximized":null,"studies":[{"id":2,"study":{"name":"Time Price Opportunity","inputs":[["period",{"Length":30}],["profile_period",{"Choice":0}],["profile_periods",{"Length":1}],["row_ticks",{"Length":1}],["auto_rows_nearest",{"Toggle":false}],["value_area",{"Number":70.0}],["hours",{"Choice":0}],["session_start",{"TimeOfDay":"00:00"}],["session_end",{"TimeOfDay":"00:00"}],["session_zone",{"TimeZone":""}],["custom_sessions",{"Choice":0}],["session_2_start",{"TimeOfDay":"00:00"}],["session_2_end",{"TimeOfDay":"00:00"}],["session_2_zone",{"TimeZone":""}],["session_3_start",{"TimeOfDay":"00:00"}],["session_3_end",{"TimeOfDay":"00:00"}],["session_3_zone",{"TimeZone":""}],["session_4_start",{"TimeOfDay":"00:00"}],["session_4_end",{"TimeOfDay":"00:00"}],["session_4_zone",{"TimeZone":""}],["session_5_start",{"TimeOfDay":"00:00"}],["session_5_end",{"TimeOfDay":"00:00"}],["session_5_zone",{"TimeZone":""}],["session_overlap",{"Choice":0}],["clip_hours",{"Toggle":false}],["split_sessions",{"Toggle":false}],["single_prints",{"Toggle":true}],["midpoint",{"Toggle":false}],["statistics",{"Toggle":false}],["statistics_high_low_range",{"Toggle":false}],["statistics_poc",{"Toggle":true}],["statistics_value_area_high",{"Toggle":true}],["statistics_value_area_low",{"Toggle":true}],["statistics_value_area_range",{"Toggle":false}],["statistics_initial_balance_high",{"Toggle":false}],["statistics_initial_balance_low",{"Toggle":false}],["statistics_initial_balance_range",{"Toggle":true}],["statistics_tpos_above",{"Toggle":true}],["statistics_tpos_below",{"Toggle":true}],["statistics_total_tpos",{"Toggle":false}],["statistics_total_volume",{"Toggle":false}],["statistics_rotation_factor",{"Toggle":true}],["statistics_range_extension",{"Toggle":true}],["display",{"Choice":0}],["letters_color",{"Color":[64,254,0,128]}],["sessions",{"Choice":0}],["split_periods",{"Toggle":false}],["coloring",{"Choice":0}],["period_color_1",{"Color":[214,56,100,255]}],["period_color_2",{"Color":[90,197,97,255]}],["period_color_3",{"Color":[84,185,209,255]}],["period_color_4",{"Color":[93,36,245,255]}],["block_color",{"Color":[189,189,189,255]}],["outside_value_area_opacity",{"Length":45}],["poc",{"Toggle":true}],["poc_color",{"Color":[64,254,0,128]}],["value_area_levels",{"Toggle":true}],["value_area_high",{"Toggle":true}],["value_area_low",{"Toggle":true}],["initial_balance",{"Toggle":true}],["initial_balance_minutes",{"Length":60}],["initial_balance_periods",{"Length":0}],["initial_balance_extensions",{"Toggle":false}],["open_price",{"Toggle":true}],["close_price",{"Toggle":false}],["label_open",{"Toggle":false}],["label_close",{"Toggle":false}],["label_poor_high",{"Toggle":false}],["label_poor_low",{"Toggle":false}],["label_single_prints",{"Toggle":true}],["label_ibh",{"Toggle":false}],["label_ibl",{"Toggle":false}],["poor_high",{"Toggle":false}],["poor_low",{"Toggle":false}],["extend_poor",{"Toggle":false}],["extend_poc",{"Toggle":false}],["extend_vah",{"Toggle":false}],["extend_val",{"Toggle":false}],["extend_single_prints",{"Toggle":true}],["volume_profile",{"Toggle":false}],["volume_poc",{"Toggle":false}],["volume_poc_color",{"Color":[64,254,0,128]}],["volume_poc_style",{"Choice":0}],["volume_value_area_high",{"Toggle":false}],["volume_value_area_high_color",{"Color":[64,254,0,128]}],["volume_value_area_high_style",{"Choice":0}],["volume_value_area_low",{"Toggle":false}],["volume_value_area_low_color",{"Color":[64,254,0,128]}],["volume_value_area_low_style",{"Choice":0}],["volume_values",{"Toggle":false}],["volume_values_color",{"Color":[64,254,0,128]}],["volume_profile_color",{"Color":[64,254,0,128]}],["volume_value_area_color",{"Color":[64,254,0,128]}],["volume_placement",{"Choice":1}],["volume_tpo_value_area",{"Toggle":false}],["composites",{"Text":""}],["splits",{"Text":""}]],"settings":{"show_legend_values":true,"show_legend_inputs":true,"user_edit_enabled":true,"help_url":"https://userfrm.github.io/egui-charts/docs/api/egui_charts/studies/struct.TimePriceOpportunity.html","plots":[],"precision":null,"hidden_intervals":[],"timeframe_visibility":{"show_on_all":true,"visible_timeframes":[]},"levels":[],"fill_between_levels":false,"level_fill_color":[16,16,16,16],"untagged_plots":[],"price_line_plots":[],"plot_variants":[],"background":null,"background_visible":true,"fills":[],"gradients":[]},"visible":true,"scale":"Main"},"caption":"","autoscale":true,"pane":0}],"series":[],"main_annotations":{"markers":[],"options":{"auto_scale":true,"z_order":"Normal"},"price_lines":[]},"panes":[{"main":true,"stretch":3.0,"collapsed":null,"preserve":false,"members":[0,2],"scale":null,"scales":[],"axes":{"side":null,"hide_unused":true}}],"bar_spacing":6.0,"right_offset":2.5,"drawings":{"drawings":[],"metadata":{"app_version":null,"created_at":1796285617261,"modified_at":1796285617261},"saved_by":1897056169992352963,"symbol":"","timeframe":"30min","version":11},"saved_by":1897056169992352963}]}"#).unwrap();
            let mut chart = crate::widget::Chart::new(crate::model::BarData::from_bars(bars));
            chart.set_instrument(Some(instrument));
            chart.restore(&layout.charts[0]).unwrap();
            for _ in 0..2 {
                let main = chart.chart_type_params().tpo_config(Some(1.0));
                let study = chart
                    .indicators()
                    .find(|(_, s)| s.tpo().is_some())
                    .unwrap()
                    .1
                    .tpo()
                    .unwrap();
                for config in [&main, study] {
                    assert!(
                        config.include_extreme_single_prints
                            && !config.join_disjoint_custom_sessions
                    );
                    assert!(
                        config.show_single_prints
                            && config.extend_single_prints
                            && config.labels.single_prints
                    );
                    assert_eq!(
                        crate::model::to_tpo_profiles(
                            chart.bars(crate::widget::SeriesId::MAIN),
                            config,
                            &chart.bar_clock()
                        )[0]
                        .single_prints,
                        [98.0, 102.0]
                    );
                }
                let snapshot = chart.snapshot().unwrap();
                chart.restore(&snapshot).unwrap();
            }
        }
        let restored = legacy.create().unwrap();
        let config = restored.tpo().unwrap();
        assert!(!config.auto_rows_nearest);
        assert_eq!(config.initial_balance_periods, 0);
        let labels = config.labels;
        assert!(
            [
                labels.opening_price,
                labels.closing_price,
                labels.poor_high,
                labels.poor_low,
                labels.single_prints,
                labels.initial_balance_high,
                labels.initial_balance_low
            ]
            .into_iter()
            .all(|v| !v)
        );
        #[cfg(feature = "widget")]
        {
            let bars = [Bar::new(
                DateTime::UNIX_EPOCH,
                100.0,
                102.0,
                99.0,
                101.0,
                1.0,
            )];
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
            let price = crate::scales::PriceMap::new(
                crate::scales::PriceTransform::default(),
                crate::scales::PriceRange::new(95.0, 110.0),
                0.0,
                400.0,
                false,
            );
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::chart::rendering::candles::tpo::render_live_tpo(
                    ui.painter(),
                    rect,
                    &bars,
                    0..1,
                    0,
                    &price,
                    study.tpo().unwrap(),
                    Some(1.0),
                    &crate::model::Timeframe::Min30.into(),
                    |_, _| 30.0,
                    0.0,
                    Color32::GREEN,
                    Color32::RED,
                );
            });
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "IBH"))
            );
            output.textures_delta.clear();
        }
    }

    /// Hours, Split extended hours and the custom session inputs apply only while each profile
    /// covers one trading day, as in the TPO chart type: weeks, months and profiles of two days
    /// hide them, and one-day profiles show them again with the values they held (#4869).
    #[test]
    fn hours_inputs_show_only_for_one_day_profiles() {
        use InputValue::{Choice, Length, TimeOfDay, Toggle};
        let ids = [
            "hours",
            "session_start",
            "session_end",
            "session_zone",
            "custom_sessions",
            "session_2_start",
            "session_2_end",
            "session_2_zone",
            "session_overlap",
            "clip_hours",
            "split_sessions",
        ];
        let nine = TimeOfDay(NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        for hours in [0, 2] {
            let mut study = TimePriceOpportunity::default();
            for (id, value) in [
                ("hours", Choice(hours)),
                ("split_sessions", Toggle(true)),
                ("session_start", nine.clone()),
                ("custom_sessions", Choice(1)),
                ("session_2_end", nine.clone()),
                ("clip_hours", Toggle(true)),
            ] {
                study.set_input(id, value).unwrap();
            }
            let saved = study.tpo().unwrap().clone();
            let values = |study: &TimePriceOpportunity| {
                let inputs = study.inputs();
                ids.map(|id| {
                    let input = inputs.iter().find(|input| input.id == id).unwrap();
                    (input.value.clone(), input.is_shown(&inputs))
                })
            };
            let one_day = values(&study);
            let shown = one_day.clone().map(|(_, shown)| shown);
            let expected = ids.map(|id| match hours {
                0 => matches!(id, "hours" | "split_sessions"),
                _ => id != "split_sessions",
            });
            assert_eq!(shown, expected, "hours {hours}");
            // (profile period, length, one-day profiles)
            for (period, length, kept) in
                [(1, 1, false), (2, 1, false), (0, 2, false), (0, 1, true)]
            {
                study.set_input("profile_period", Choice(period)).unwrap();
                study.set_input("profile_periods", Length(length)).unwrap();
                let expected = one_day.clone().map(|(value, shown)| (value, shown && kept));
                assert_eq!(
                    values(&study),
                    expected,
                    "hours {hours}, period {period} x {length}"
                );
            }
            assert_eq!(study.tpo(), Some(&saved), "hours {hours}");
        }
    }
}
