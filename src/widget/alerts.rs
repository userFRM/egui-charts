//! The values and sources an alert can test on a chart.

use super::PaneId;
use crate::Chart;
use crate::chart::rendering::{LevelPane, paint_alert_levels};
use crate::chart::series::SeriesId;
use crate::model::{Alert, AlertSource};
#[cfg(feature = "drawings")]
use crate::model::{AlertSourceName, ChartType, TPOLevelSource};
#[cfg(feature = "drawings")]
use crate::scales::PriceScaleMode;
use egui::{Color32, Ui};

#[cfg(feature = "drawings")]
#[cfg_attr(docsrs, doc(cfg(feature = "drawings")))]
impl Chart {
    /// Lend loaded live bars to the alert evaluator. A paused chart, or one in candle or market
    /// replay, cannot take over an alert's live subscription, and loading history keeps its
    /// background reader.
    #[cfg(feature = "alert-engine")]
    pub fn alert_data(&self) -> Option<crate::services::AlertData<'_>> {
        let link = self.feed_link.as_ref()?;
        if link.paused
            || self.replay_time().is_some()
            || self.feed.loading_history
            || self.feed.last_error.is_some()
            || self.bars(SeriesId::MAIN).is_empty()
        {
            return None;
        }
        let mut request =
            crate::services::AlertFeed::history_request(self.symbol(), self.timeframe()?);
        request.clock = self.bar_clock();
        request.extended_hours = self.extended_hours();
        request.overnight_hours = self.overnight_hours();
        request.adjusted = self.dividend_adjusted();
        request.conversion = self.conversion().map(str::to_owned);
        Some(crate::services::AlertData {
            request,
            bars: self.bars(SeriesId::MAIN),
            history_complete: self.feed.history_complete,
            #[cfg(feature = "ui")]
            drawings: &self.drawings().drawings,
            signals: self.signals().collect(),
            exchange: self
                .instrument()
                .and_then(|instrument| instrument.exchange.as_deref()),
        })
    }

    /// Capture calculation inputs for alert creation, independently of later chart changes.
    /// Copies and edits retain the inputs already carried by the alert, refreshing drawing names
    /// and scales from the chart holding the alert's symbol while leaving another symbol's or
    /// watchlist's saved drawings untouched. Each drawing's levels resolve on the scale of the
    /// pane that paints the drawing, captured with the alert's inputs and refreshed when it is
    /// edited on the chart holding its symbol.
    pub fn prepare_alert(&self, alert: &mut crate::model::Alert) {
        alert.timeframe = alert.timeframe.or(self.timeframe());
        let same_symbol = alert.watchlist.is_none()
            && (self.symbol().is_empty() || alert.symbol == self.symbol());
        if let Some(inputs) = &mut alert.inputs {
            inputs.add_sources_from_view(&self.alert_inputs(), same_symbol);
        } else if alert.id.is_none() {
            let mut inputs = self.alert_inputs();
            if !same_symbol {
                inputs
                    .sources
                    .retain(|(source, _)| !source.is_symbol_local());
                // Another symbol's drawings reuse the numbers of this chart's.
                inputs.drawing_logarithmic.clear();
            }
            if alert.symbol != self.symbol()
                || alert.timeframe != self.timeframe()
                || alert.watchlist.is_some()
            {
                inputs.start = None;
                inputs.visible = None;
                inputs.count = inputs.count.max(1000);
            }
            alert.inputs = Some(Box::new(inputs));
        }
        // `logarithmic` keeps the scale of the first condition's drawing, which drawings missing
        // from `drawing_logarithmic` read, as alerts saved before it read every drawing. Another
        // symbol's drawings reuse the numbers of this chart's, so only its own symbol is looked up.
        if alert.id.is_none()
            && alert.symbol == self.symbol()
            && alert.watchlist.is_none()
            && let Some(inputs) = &mut alert.inputs
            && let Some(drawing) = std::iter::once(&alert.source)
                .chain(alert.condition.partners().into_iter().flatten())
                .find_map(|source| {
                    self.drawings()
                        .drawings
                        .iter()
                        .find(|d| d.alert_level(source).is_some())
                })
        {
            inputs.logarithmic = self.drawing_subject(drawing.id).0 == PriceScaleMode::Logarithmic;
        }
    }

    /// A snapshot for an inline alert form. Capture again when the form is shown; submitting it
    /// copies this view into the alert, so storage never needs the chart to recover its inputs.
    /// It holds the scale the pane painting each drawing uses, on which the alert reads that
    /// drawing's levels.
    pub fn alert_inputs(&self) -> crate::model::AlertInputs {
        let bars = self.bars(SeriesId::MAIN);
        let (left, right) = self.state.visible_range();
        crate::model::AlertInputs {
            timezone: match &self.chart_options().time_scale.timezone {
                crate::config::TimezoneMode::Local => None,
                zone => Some(zone.to_tz().unwrap_or_else(crate::model::TimezoneId::utc)),
            },
            calendar: self
                .instrument()
                .map(|instrument| crate::model::AlertCalendar {
                    symbol: self.symbol().to_owned(),
                    timezone: instrument.time_zone.clone(),
                    session: instrument.session.clone(),
                }),
            sources: self.alert_sources(),
            extended_hours: self.extended_hours(),
            overnight_hours: self.overnight_hours(),
            dividend_adjusted: self.dividend_adjusted(),
            conversion: self.conversion().map(str::to_owned),
            count: if bars.is_empty() { 1000 } else { bars.len() },
            start: bars.first().map(|bar| bar.time),
            visible: bars
                .get(left)
                .zip(bars.get(right.min(bars.len()).saturating_sub(1)))
                .map(|(first, last)| (first.time, last.time)),
            logarithmic: self.config().right_axis_scale_mode == PriceScaleMode::Logarithmic,
            drawing_logarithmic: self
                .drawings()
                .drawings
                .iter()
                .filter_map(|drawing| match drawing.alert_source(0) {
                    AlertSource::Drawing(id) => Some((
                        id,
                        self.drawing_subject(drawing.id).0 == PriceScaleMode::Logarithmic,
                    )),
                    _ => None,
                })
                .collect(),
            studies: self
                .indicators()
                .map(|(id, study)| crate::model::AlertStudy {
                    id: id.0,
                    name: study.registered_name().to_owned(),
                    inputs: study
                        .inputs()
                        .into_iter()
                        .map(|input| (input.id, input.value))
                        .collect(),
                    definition: study.definition().map(str::to_owned),
                })
                .collect(),
            footprint: Some(crate::model::FootprintAlertRule::from_chart(
                &self.chart_type_params,
                self.footprint_row_ticks(),
            )),
        }
    }

    /// The value `source` has at bar `bar` of the main series, which `AlertEngine::update` takes as
    /// its `value` function and any other evaluator can use: the close for
    /// [`Price`](AlertSource::Price), the volume for [`Volume`](AlertSource::Volume), the value of
    /// the study output at that bar for a [`Study`](AlertSource::Study) named by its [`SeriesId`]
    /// in decimal, `1` or `0` for a [`StudyCondition`](AlertSource::StudyCondition) that holds or
    /// does not at that bar, and the value of the drawing's level at that bar, on the scale of
    /// the pane that paints the drawing, an anchored VWAP counting the executions the chart holds, for a
    /// [`Drawing`](AlertSource::Drawing) named as
    /// [`Drawing::alert_source`] does, and the price a [`TPOLevel`](AlertSource::TPOLevel)
    /// keeps, and the bar's buy volume, sell volume or delta of the executions the chart holds
    /// for a [`Footprint`](AlertSource::Footprint).
    ///
    /// `None` for an unknown study, output or drawing, a bar the series does not have, and a value
    /// that is not finite.
    ///
    /// [`Drawing::alert_source`]: crate::drawings::Drawing::alert_source
    pub fn alert_value(&self, source: &AlertSource, bar: usize) -> Option<f64> {
        let at = self.bars(SeriesId::MAIN).get(bar)?;
        let value = match source {
            AlertSource::Price => at.close,
            AlertSource::Volume => at.volume,
            AlertSource::Footprint(metric) => {
                let executions = self.drawing_executions()?;
                let bar = executions.bar_at(at.time)?;
                match metric {
                    crate::model::FootprintMetric::BuyVolume => bar.ask,
                    crate::model::FootprintMetric::SellVolume => bar.bid,
                    crate::model::FootprintMetric::Delta => bar.delta(),
                }
            }
            AlertSource::Study { id, output } => self
                .indicators()
                .find(|(study, _)| study.0.to_string() == *id)?
                .1
                .plot_value(*output, bar)?,
            AlertSource::StudyCondition { id, condition } => {
                if self
                    .indicators()
                    .find(|(study, _)| study.0.to_string() == *id)?
                    .1
                    .alert_condition(*condition, bar)?
                {
                    1.0
                } else {
                    0.0
                }
            }
            AlertSource::Drawing(_) => self.drawings().drawings.iter().find_map(|d| {
                let level = d.alert_level(source)?;
                let (scale, ..) = self.drawing_subject(d.id);
                d.alert_levels_with_executions(
                    bar as f64,
                    scale,
                    self.bars(SeriesId::MAIN),
                    self.drawing_executions(),
                )
                .into_iter()
                .find(|(index, ..)| *index == level)
                .map(|(.., price)| price)
            })?,
            AlertSource::TPOLevel(level) => level.price,
        };
        value.is_finite().then_some(value)
    }

    /// Each study's alert outputs and declared conditions and every level of every completed
    /// drawing whose pane marks the price or a study, as [`Self::alert_value`] resolves it, with
    /// the name the alert dialog
    /// shows, for `AlertDialog::sources`. Drawing levels are those at the newest bar. A name keeps
    /// the study's name, the drawing's number and a fork or fan level's value as given and
    /// translates the study output, the drawing tool and the level when shown. A level in a study
    /// pane is named after the study first in its pane, as in `RSI: Horizontal Line 7`. A
    /// Fibonacci retracement or extension level's name keeps the text the level carries, which
    /// `{{level_text}}` gives.
    /// A study offers the outputs [`Indicator::alert_outputs`] lists. A declared condition's name
    /// carries the message [`Indicator::alert_condition_message`] gives. Then, for the TPO chart
    /// type and each visible TPO study, come the extended levels it draws of completed profiles
    /// that no later bar has reached, at their current prices, named
    /// `TPO {session}: {level} {price}` or after the study, the session written as
    /// [`Self::format_time`] writes it; see [`TPOLevelSource`]. On a volume footprint chart come
    /// last the bar's total buy volume, total sell volume and volume delta.
    ///
    /// [`Indicator::alert_outputs`]: crate::studies::Indicator::alert_outputs
    /// [`Indicator::alert_condition_message`]: crate::studies::Indicator::alert_condition_message
    pub fn alert_sources(&self) -> Vec<(AlertSource, AlertSourceName)> {
        let bar = self.bars(SeriesId::MAIN).len().saturating_sub(1) as f64;
        let studies = self.indicators().flat_map(|(id, study)| {
            study
                .alert_outputs()
                .into_iter()
                .map(move |(output, name)| {
                    (
                        AlertSource::Study {
                            id: id.0.to_string(),
                            output,
                        },
                        AlertSourceName::new(
                            "{study}: {output}",
                            &[("study", study.name())],
                            &[("output", name.as_str())],
                        ),
                    )
                })
                .chain(study.alert_conditions().into_iter().enumerate().map(
                    move |(condition, name)| {
                        (
                            AlertSource::StudyCondition {
                                id: id.0.to_string(),
                                condition,
                            },
                            AlertSourceName::new(
                                "{study}: {condition}",
                                &[("study", study.name())],
                                &[("condition", name.as_str())],
                            )
                            .with_default_message(study.alert_condition_message(condition)),
                        )
                    },
                ))
        });
        let drawings = self
            .drawings()
            .drawings
            .iter()
            .filter(|d| d.completed)
            .flat_map(|d| {
                let (scale, subject, study) = self.drawing_subject(d.id);
                let levels = if subject.is_some() {
                    d.alert_levels_with_bars(bar, scale, self.bars(SeriesId::MAIN))
                } else {
                    Vec::new()
                };
                let single = levels.len() == 1;
                let tool_name = self.drawings().registry.tool_name(d);
                levels.into_iter().map(move |(level, name, _)| {
                    let id = d.id.to_string();
                    let tool = ("tool", tool_name);
                    let named =
                        |template: &str, values: &[(&str, &str)], labels: &[(&str, &str)]| {
                            match study {
                                Some(study) => AlertSourceName::new(
                                    &format!("{{pane}}: {template}"),
                                    &[values, &[("pane", study)]].concat(),
                                    labels,
                                ),
                                None => AlertSourceName::new(template, values, labels),
                            }
                        };
                    let name = if single {
                        named("{tool} {id}", &[("id", id.as_str())], &[tool])
                    } else if let Some((line, value)) = d.level_line(level) {
                        named(
                            line,
                            &[("id", id.as_str()), ("value", value.as_str())],
                            &[tool],
                        )
                    } else {
                        named(
                            "{tool} {id}: {level}",
                            &[("id", id.as_str())],
                            &[tool, ("level", name.as_str())],
                        )
                    };
                    // The text a Fibonacci retracement or extension draws beside this level's
                    // ratio.
                    let text = d
                        .fib_levels()
                        .and_then(|(config, _)| config.levels.get(level).map(|l| l.text.clone()));
                    (d.alert_source(level), name.with_level_text(text))
                })
            });
        let (start, end) = self.state.visible_range();
        let chart_type = (self.chart_type == ChartType::TimePriceOpportunity
            && self.main_series_visible)
            .then(|| {
                (
                    self.tpo_bars(
                        &self
                            .chart_type_params
                            .tpo_config(self.instrument().and_then(|i| i.tick_size)),
                    ),
                    None,
                )
            });
        let tpo_studies = self
            .indicators()
            .filter(|(_, study)| self.shows_study(*study) && !self.chart_type.is_time_independent())
            .filter_map(|(_, study)| Some((self.tpo_bars(study.tpo()?), Some(study.name()))));
        let mut tpo: Vec<(AlertSource, AlertSourceName)> = Vec::new();
        for (source, study) in chart_type.into_iter().chain(tpo_studies) {
            let levels = crate::chart::rendering::candles::tpo::open_levels(
                source.bars,
                source.visible(start..end),
                self.tpo_revision(),
                (&source.config, self.instrument().and_then(|i| i.tick_size)),
                &source.clock,
            );
            for (profile, level, price, text) in levels {
                let source = AlertSource::TPOLevel(TPOLevelSource::new(profile, level, price));
                if tpo.iter().any(|(offered, _)| *offered == source) {
                    continue;
                }
                let session = self.format_time(profile);
                let values = [("session", session.as_str()), ("price", text.as_str())];
                let labels = [("level", level.label())];
                let name = match study {
                    Some(study) => AlertSourceName::new(
                        "{study} {session}: {level} {price}",
                        &[&values[..], &[("study", study)]].concat(),
                        &labels,
                    ),
                    None => {
                        AlertSourceName::new("TPO {session}: {level} {price}", &values, &labels)
                    }
                };
                tpo.push((source, name));
            }
        }
        let footprint = (self.chart_type == ChartType::VolumeFootprint)
            .then_some(crate::model::FootprintMetric::ALL)
            .into_iter()
            .flatten()
            .map(|metric| {
                (
                    AlertSource::Footprint(metric),
                    AlertSourceName::new(
                        "Footprint: {metric}",
                        &[],
                        &[("metric", &metric.to_string())],
                    ),
                )
            });
        studies
            .chain(drawings)
            .chain(tpo)
            .chain(footprint)
            .collect()
    }

    /// The scale mode the levels of drawing `id` resolve with, what they mark and the study that
    /// names them, as the pane painting the drawing shows them. In the pane holding the main
    /// series they mark the price on that series' scale. In another pane they mark the first
    /// alert output of the pane's first member, or the volume for a volume study, on the scale
    /// that pane paints the drawing with, and are named after that study. They mark nothing an alert
    /// can name when that member is a bar series, the pane is empty or the study offers none.
    pub(crate) fn drawing_subject(
        &self,
        id: usize,
    ) -> (PriceScaleMode, Option<AlertSource>, Option<&str>) {
        let main = self.main_series_pane();
        let pane = self.drawing_pane(id).unwrap_or(main);
        if pane == main {
            return (
                self.config().right_axis_scale_mode,
                Some(AlertSource::Price),
                None,
            );
        }
        let first = self.pane_series_iter(pane).next();
        let study = first.and_then(|first| self.indicators().find(|(id, _)| *id == first));
        // The scale the pane paints its drawings on, as `show_with_panes` picks it.
        let key = first
            .and_then(|first| self.series_scale(first))
            .or_else(|| match study?.1.scale() {
                crate::studies::StudyScale::Shared(key) => Some(key),
                _ => None,
            })
            .unwrap_or(crate::model::SeriesScale::Right);
        // A study that offers no alert output marks nothing an alert can test.
        let study = study.and_then(|(id, study)| {
            let (output, _) = study.alert_outputs().into_iter().next()?;
            Some((id, study, output))
        });
        let source = study.map(|(id, study, output)| {
            if study.is_volume() {
                AlertSource::Volume
            } else {
                AlertSource::Study {
                    id: id.0.to_string(),
                    output,
                }
            }
        });
        (
            self.pane_price_scale(pane, key).options().mode,
            source,
            study.map(|(_, study, _)| study.name()),
        )
    }
}

impl Chart {
    /// Draws `alerts` as [`render_alert_levels`](crate::chart::render_alert_levels) does, each
    /// threshold in the pane that shows its source and on that pane's scale as drawn this frame:
    /// the price in the main series' pane, the volume in the pane of the volume study, the overlay
    /// band included, and a study output in the study's pane. Volume and study labels use the
    /// study's value format, `format` the price ones. A threshold whose source is hidden, in a
    /// collapsed pane or on a chart type that hides volume is not drawn; drawing levels and other
    /// sources are not drawn either. Call it after [`Self::show`] in the same `Ui`, once for each
    /// chart; in a layout, call it from the renderer given to
    /// [`ChartLayout::show_with`](crate::widget::ChartLayout::show_with), so every chart, detached
    /// ones included, draws its levels. Submit a returned alert through the host's alerts service,
    /// once per frame. A dragged price level moves in steps of the instrument's tick, following
    /// its tick tiers, and volume and study levels, or price levels without a tick, in steps of
    /// their label.
    pub fn show_alert_levels<'a>(
        &self,
        ui: &mut Ui,
        alerts: impl IntoIterator<Item = &'a Alert>,
        color: Color32,
        labels: bool,
        active_only: bool,
        format: impl Fn(f64) -> String,
    ) -> Option<Alert> {
        let tick = self.instrument().and_then(|instrument| {
            let tick = instrument
                .tick_size
                .filter(|tick| tick.is_finite() && *tick > 0.0)?;
            Some(crate::scales::TickGrid::new(tick, &instrument.tick_tiers))
        });
        paint_alert_levels(
            ui,
            |alert, source| self.alert_level_pane(alert, source),
            Some(tick),
            alerts,
            color,
            labels,
            active_only,
            format,
        )
    }

    /// The pane that paints `source` and its scale, as last drawn; `None` when no visible pane
    /// paints it, for a source without a threshold on a scale, or before the first frame.
    pub(crate) fn alert_level_pane(
        &self,
        alert: &Alert,
        source: &AlertSource,
    ) -> Option<LevelPane<'_>> {
        match source {
            AlertSource::Price => {
                let mapping = self.get_chart_mapping();
                mapping.rect.is_positive().then(|| {
                    let pane = mapping.rect;
                    LevelPane {
                        mapping,
                        pane,
                        study: None,
                    }
                })
            }
            AlertSource::Volume => self.study_ids.iter().enumerate().find_map(|(idx, &sid)| {
                let study = self.rendered_studies().indicators().get(idx)?.as_ref();
                if !study.is_volume() {
                    return None;
                }
                self.study_alert_level_pane(sid, study)
            }),
            AlertSource::Study { id, output } => {
                let (sid, study) = self.alert_level_study(alert, id)?;
                if !study_output_drawn(study, *output) {
                    return None;
                }
                self.study_alert_level_pane(sid, study)
            }
            AlertSource::StudyCondition { .. }
            | AlertSource::Drawing(_)
            | AlertSource::Footprint(_)
            | AlertSource::TPOLevel(_) => None,
        }
    }

    /// Resolves a study alert source to its study on this chart. When `alert.inputs` carries an
    /// `AlertStudy` for `id`, any `SeriesId` match (direct or through `restored_studies`) must
    /// also match that study's name and inputs, and if none matches by id a unique matching study
    /// on the chart is used. Alerts without that `AlertStudy` fall back to bare `SeriesId` lookup.
    fn alert_level_study(
        &self,
        alert: &Alert,
        id: &str,
    ) -> Option<(SeriesId, &dyn crate::studies::Indicator)> {
        let target = id.parse::<usize>().ok().filter(|n| n.to_string() == id)?;
        self.alert_level_study_by_id(alert, target, &mut Vec::new())
    }

    fn alert_level_study_by_id(
        &self,
        alert: &Alert,
        target: usize,
        visiting: &mut Vec<usize>,
    ) -> Option<(SeriesId, &dyn crate::studies::Indicator)> {
        if visiting.contains(&target) {
            return None;
        }
        let by_id = |id: usize| {
            let idx = self.study_ids.iter().position(|sid| sid.0 == id)?;
            let study = self.rendered_studies().indicators().get(idx)?.as_ref();
            Some((self.study_ids[idx], study))
        };
        let Some(saved) = alert
            .inputs
            .as_deref()
            .and_then(|inputs| inputs.studies.iter().find(|s| s.id == target))
        else {
            return by_id(target);
        };
        visiting.push(target);
        let direct = by_id(saved.id)
            .filter(|&(_, study)| self.matches_alert_study(alert, saved, study, visiting));
        #[cfg(feature = "drawings")]
        let matched = {
            let restored = self
                .restored_studies
                .get(&saved.id)
                .copied()
                .and_then(by_id)
                .filter(|&(_, study)| self.matches_alert_study(alert, saved, study, visiting));
            match (direct, restored) {
                (Some((direct_id, direct_study)), Some((restored_id, restored_study)))
                    if direct_id != restored_id =>
                {
                    let studies = alert
                        .inputs
                        .as_deref()
                        .map_or(&[][..], |inputs| inputs.studies.as_slice());
                    let (mut direct_matches, mut restored_matches) = (0usize, 0usize);
                    for other in studies {
                        if other.id == saved.id || visiting.contains(&other.id) {
                            continue;
                        }
                        visiting.push(other.id);
                        if by_id(other.id).is_some_and(|(_, study)| {
                            self.matches_alert_study(alert, other, study, visiting)
                        }) {
                            direct_matches += 1;
                        }
                        if self
                            .restored_studies
                            .get(&other.id)
                            .copied()
                            .and_then(by_id)
                            .is_some_and(|(_, study)| {
                                self.matches_alert_study(alert, other, study, visiting)
                            })
                        {
                            restored_matches += 1;
                        }
                        visiting.pop();
                    }
                    if restored_matches > direct_matches {
                        Some((restored_id, restored_study))
                    } else {
                        Some((direct_id, direct_study))
                    }
                }
                _ => direct.or(restored),
            }
        };
        #[cfg(not(feature = "drawings"))]
        let matched = direct;
        let result = matched.or_else(|| {
            let mut found = self
                .study_ids
                .iter()
                .zip(self.rendered_studies().indicators())
                .filter(|&(_, study)| {
                    self.matches_alert_study(alert, saved, study.as_ref(), visiting)
                })
                .map(|(&sid, study)| (sid, study.as_ref()));
            let first = found.next()?;
            found.next().is_none().then_some(first)
        });
        visiting.pop();
        result
    }

    fn matches_alert_study(
        &self,
        alert: &Alert,
        saved: &crate::model::AlertStudy,
        study: &(dyn crate::studies::Indicator + 'static),
        visiting: &mut Vec<usize>,
    ) -> bool {
        // A study whose outputs cannot follow another symbol or interval was stored with
        // the inputs it no longer lists.
        let kept: Vec<(String, crate::model::InputValue)>;
        let stored_inputs: &[(String, crate::model::InputValue)] = if study.draws_on_other_bars() {
            &saved.inputs
        } else {
            kept = saved
                .inputs
                .iter()
                .filter(|(id, _)| {
                    !crate::studies::settings::CHART_INPUT_IDS[1..].contains(&id.as_str())
                })
                .cloned()
                .collect();
            &kept
        };
        let inputs = study.inputs();
        #[cfg(feature = "studies")]
        let upgraded = upgraded_alert_study(&saved.name, stored_inputs, study, &inputs);
        #[cfg(feature = "studies")]
        let (name, stored_inputs) = match &upgraded {
            Some((name, inputs)) => (name.as_str(), inputs.as_slice()),
            None => (saved.name.as_str(), stored_inputs),
        };
        #[cfg(not(feature = "studies"))]
        let name = saved.name.as_str();
        // Match a renamed built-in while preserving a host study's earlier name.
        #[cfg(feature = "studies")]
        let name = match crate::studies::IndicatorFactory::renamed(name) {
            Some(now) if study.registered_name() == now => now,
            _ => name,
        };
        study.registered_name() == name
            && stored_inputs.iter().all(|(id, value)| {
                inputs.iter().any(|input| {
                    input.id == *id
                        && self.alert_input_matches(alert, &input.value, value, visiting)
                })
            })
            && inputs.iter().all(|input| {
                stored_inputs.iter().any(|(id, _)| *id == input.id) || input.value == input.default
            })
    }

    fn alert_input_matches(
        &self,
        alert: &Alert,
        live: &crate::model::InputValue,
        saved: &crate::model::InputValue,
        visiting: &mut Vec<usize>,
    ) -> bool {
        if let (
            crate::model::InputValue::Source(crate::model::StudySource::Study {
                id: live_id,
                plot: live_plot,
            }),
            crate::model::InputValue::Source(crate::model::StudySource::Study {
                id: saved_id,
                plot: saved_plot,
            }),
        ) = (live, saved)
        {
            if visiting.contains(saved_id) {
                return false;
            }
            let Some((resolved_id, parent_study)) =
                self.alert_level_study_by_id(alert, *saved_id, visiting)
            else {
                return false;
            };
            if resolved_id.0 != *live_id {
                return false;
            }
            #[cfg(feature = "studies")]
            return *live_plot == *saved_plot
                || *live_plot
                    == crate::studies::StudyTemplate::upgraded_output(parent_study, *saved_plot);
            #[cfg(not(feature = "studies"))]
            {
                let _ = parent_study;
                return *live_plot == *saved_plot;
            }
        }
        live == saved
    }

    fn study_alert_level_pane<'a>(
        &self,
        sid: SeriesId,
        study: &'a dyn crate::studies::Indicator,
    ) -> Option<LevelPane<'a>> {
        if !self.is_series_visible(sid)
            || (study.is_volume()
                && (!self.chart_type.supports_volume()
                    || !(0..study.line_count()).any(|line| study.plot_style(line).visible)))
        {
            return None;
        }
        let pane_id = self.series_pane(sid)?;
        if study.plots_on_price() {
            let coords = self.get_chart_mapping();
            if !coords.rect.is_positive() {
                return None;
            }
            let pane = coords.rect;
            let mapping = if study.is_overlay() {
                self.pane_study_mapping(PaneId::MAIN, study, &coords)
            } else {
                coords
            };
            return Some(LevelPane {
                mapping,
                pane,
                study: Some(study),
            });
        }
        if let Some(entry) = self.last_rendered_indicator_panes.iter().find(|entry| {
            self.study_ids.get(entry.indicator_idx) == Some(&sid)
                && self.pane_layout.panes.iter().any(|pane| {
                    pane.id == pane_id
                        && pane.rect.is_positive()
                        && (pane.rect.min - entry.panel_rect.min).abs().max_elem() <= 0.5
                        && (pane.rect.max - entry.panel_rect.max).abs().max_elem() <= 0.5
                })
        }) {
            return (entry.chart_rect.is_positive() && entry.chart_rect.height() > 24.0).then(
                || LevelPane {
                    mapping: entry.mapping.clone(),
                    pane: entry.chart_rect,
                    study: Some(study),
                },
            );
        }
        if pane_id == PaneId::MAIN && self.main_series_pane() == PaneId::MAIN {
            if study.is_volume()
                && !matches!(study.scale(), crate::studies::StudyScale::Shared(_))
                && !self.shows_volume()
            {
                return None;
            }
            let coords = self.get_chart_mapping();
            if !coords.rect.is_positive() {
                return None;
            }
            return Some(LevelPane {
                mapping: self.pane_study_mapping(PaneId::MAIN, study, &coords),
                pane: coords.rect,
                study: Some(study),
            });
        }
        None
    }
}

fn study_output_drawn(study: &dyn crate::studies::Indicator, output: usize) -> bool {
    let Some((_, name)) = study
        .alert_outputs()
        .into_iter()
        .find(|(offered, _)| *offered == output)
    else {
        return false;
    };
    if output < study.line_count() {
        return !study.readout_only(output) && study.plot_style(output).visible;
    }
    // Outputs past `line_count()` (such as Auto Key Levels) carry their owning style plot on
    // their matching study label.
    if let Some(label) = study.labels().iter().find(|label| label.text == name)
        && label.plot < study.line_count()
    {
        return study.plot_style(label.plot).visible;
    }
    true
}

#[cfg(feature = "studies")]
fn upgraded_alert_study(
    name: &str,
    stored: &[(String, crate::model::InputValue)],
    study: &(dyn crate::studies::Indicator + 'static),
    declared: &[crate::studies::StudyInput],
) -> Option<(String, Vec<(String, crate::model::InputValue)>)> {
    // A host may supply its Source through source() alone, just as the built-in does.
    let configured = study.concrete::<crate::studies::ConfiguredStudy>();
    let own = configured.map_or(study, crate::studies::ConfiguredStudy::declared_study);
    let builtin_source = configured
        .and_then(|study| study.builtin_source)
        .unwrap_or_else(|| {
            own.concrete::<crate::studies::WoodiesCCI>().is_some()
                || own.concrete::<crate::studies::MassIndex>().is_some()
        });
    let upgrade_name = match crate::studies::IndicatorFactory::renamed(name) {
        Some(now) if study.registered_name() == now => now,
        _ => name,
    };
    let template = crate::studies::StudyTemplate {
        name: name.to_owned(),
        inputs: stored.to_vec(),
        // Read only by the upgrade's presentation changes, which are not kept here.
        settings: study.settings(),
        visible: true,
        scale: None,
        metric: None,
    }
    .upgraded(upgrade_name, &own.inputs(), builtin_source)?;
    // A listed input the study lacks fails the match as stored too, so only `declared` counts.
    let takes = template
        .inputs
        .iter()
        .all(|(id, _)| declared.iter().any(|input| input.id == *id));
    takes.then_some((template.name, template.inputs))
}

#[cfg(all(test, feature = "studies", feature = "drawings"))]
mod tests {
    use super::*;
    use crate::drawings::{ChartPoint, Drawing, DrawingToolType};
    use crate::model::{Bar, BarData, Timeframe};
    use crate::studies::{
        AutoKeyLevels, ChartPatterns, Gaps, Indicator, InputValue, KeyLevels, MissedPivots,
    };
    use chrono::{DateTime, TimeZone, Utc};

    /// Hand-calculated flips, crosses and changes of histogram direction, read through the
    /// chart's configured studies. Plot offsets never displace a calculated condition.
    #[test]
    fn study_conditions_read_one_where_they_hold() {
        use crate::studies::{AwesomeOscillator, Indicator, InputValue, MACD, SuperTrend};
        type Case = (
            Box<dyn Indicator>,
            Vec<f64>,
            Vec<(&'static str, Vec<Option<f64>>)>,
        );
        let rows: Vec<Case> = vec![
            (
                Box::new(SuperTrend::new(1, 1.0)),
                vec![100., 101., 105., 106., 100., 99., 103.],
                vec![
                    (
                        "SuperTrend: Trend turns up",
                        vec![
                            None,
                            Some(0.),
                            Some(1.),
                            Some(0.),
                            Some(0.),
                            Some(0.),
                            Some(1.),
                        ],
                    ),
                    (
                        "SuperTrend: Trend turns down",
                        vec![
                            None,
                            Some(0.),
                            Some(0.),
                            Some(0.),
                            Some(1.),
                            Some(0.),
                            Some(0.),
                        ],
                    ),
                    (
                        "SuperTrend: Trend change",
                        vec![
                            None,
                            Some(0.),
                            Some(1.),
                            Some(0.),
                            Some(1.),
                            Some(0.),
                            Some(1.),
                        ],
                    ),
                ],
            ),
            (
                Box::new(MACD::new(1, 2, 2)),
                vec![30., 60., 50., 80., 40.],
                vec![
                    (
                        "MACD: Falling to rising",
                        vec![None, None, None, Some(1.), Some(0.)],
                    ),
                    (
                        "MACD: Rising to falling",
                        vec![None, None, None, Some(0.), Some(1.)],
                    ),
                ],
            ),
            (
                Box::new(AwesomeOscillator::new(1, 2)),
                vec![10., 20., 40., 50., 40., 60.],
                vec![
                    (
                        "AO: Changes to increasing bars",
                        vec![None, None, None, Some(0.), Some(0.), Some(1.)],
                    ),
                    (
                        "AO: Changes to decreasing bars",
                        vec![None, None, None, Some(1.), Some(0.), Some(0.)],
                    ),
                ],
            ),
        ];
        for (study, closes, conditions) in rows {
            let bars: Vec<_> = closes
                .into_iter()
                .enumerate()
                .map(|(i, c)| {
                    Bar::new(
                        DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                        c,
                        c + 1.,
                        c - 1.,
                        c,
                        1.,
                    )
                })
                .collect();
            let mut chart = Chart::new(BarData::from_bars(bars.clone()));
            let id = chart.add_indicator(study);
            let sources = chart.alert_sources();
            for (condition, (name, expected)) in conditions.iter().enumerate() {
                let source = AlertSource::StudyCondition {
                    id: id.0.to_string(),
                    condition,
                };
                assert!(
                    sources
                        .iter()
                        .any(|(s, n)| *s == source && n.to_string() == *name),
                    "{name}"
                );
                for (bar, expected) in expected.iter().enumerate() {
                    assert_eq!(
                        chart.alert_value(&source, bar),
                        *expected,
                        "{name} at {bar}"
                    );
                }
                assert_eq!(chart.alert_value(&source, expected.len()), None);
            }
            assert_eq!(
                chart.alert_value(
                    &AlertSource::StudyCondition {
                        id: id.0.to_string(),
                        condition: conditions.len()
                    },
                    2
                ),
                None
            );
            let study = chart.indicator_mut(id).unwrap();
            if study.inputs().iter().any(|input| input.id == "plot_offset") {
                study
                    .set_input("plot_offset", InputValue::Integer(2))
                    .unwrap();
                study.calculate(&bars);
                for (condition, (_, expected)) in conditions.iter().enumerate() {
                    for (bar, expected) in expected.iter().enumerate() {
                        assert_eq!(
                            chart.alert_value(
                                &AlertSource::StudyCondition {
                                    id: id.0.to_string(),
                                    condition
                                },
                                bar
                            ),
                            *expected
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn study_conditions_follow_calculation_bars_and_eviction() {
        use crate::studies::{
            ConfiguredStudy, Indicator, InputValue, StudyDataRequest, SuperTrend,
        };
        let bar = |minute, close| {
            Bar::new(
                DateTime::from_timestamp(minute * 60, 0).unwrap(),
                close,
                close + 1.0,
                close - 1.0,
                close,
                1.0,
            )
        };
        let mut chart = Chart::new(BarData::from_bars(
            (0..16).map(|minute| bar(minute, 100.0)).collect(),
        ));
        chart.set_timeframe(Timeframe::Min1);
        let mut study = ConfiguredStudy::new(Box::new(SuperTrend::new(1, 1.0)));
        study
            .set_input(
                "calculation_timeframe",
                InputValue::Timeframe(Some(Timeframe::Min5)),
            )
            .unwrap();
        chart.set_study_data(
            StudyDataRequest {
                symbol: String::new(),
                timeframe: Some(Timeframe::Min5),
                metric: None,
            },
            [100.0, 101.0, 105.0, 106.0]
                .into_iter()
                .enumerate()
                .map(|(i, close)| bar(i as i64 * 5, close))
                .collect(),
            None,
        );
        let id = chart.add_indicator(Box::new(study));
        let source = AlertSource::StudyCondition {
            id: id.0.to_string(),
            condition: 2,
        };
        // Five-minute trends are down (the first not drawn), down, up, up. Closed results reach
        // minute bars 4, 9 and 14; the change therefore holds at 14 and the forming minute 15.
        let expected = [None, Some(0.0), Some(1.0)];
        for removed in [0, 2] {
            assert_eq!(
                chart.remove_oldest_bars(SeriesId::MAIN, removed).len(),
                removed
            );
            for at in 0..16 - removed {
                let minute = at + removed;
                let value = expected[if minute < 9 {
                    0
                } else if minute < 14 {
                    1
                } else {
                    2
                }];
                assert_eq!(
                    chart.alert_value(&source, at),
                    value,
                    "minute {minute}, removed {removed}"
                );
            }
            assert_eq!(chart.alert_value(&source, 16 - removed), None);
        }
    }

    /// A moving average and a trend line resolve at a bar to the values drawn there.
    #[test]
    fn study_and_drawing_sources_resolve_to_the_values_painted_at_a_bar() {
        let bars = [10.0, 20.0, 30.0, 40.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let time = DateTime::from_timestamp(60 * i as i64, 0).unwrap();
                Bar::new(time, close, close, close, close, 5.0 * (i + 1) as f64)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        let study = chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
        let mut line = Drawing::new(7, DrawingToolType::TrendLine);
        line.chart_points = vec![ChartPoint::new(0.0, 100.0), ChartPoint::new(2.0, 120.0)];
        line.completed = true;
        chart.drawings_mut().drawings.push(line);
        let mut fork = Drawing::new(9, DrawingToolType::Pitchfork);
        fork.chart_points = vec![
            ChartPoint::new(0.0, 100.0),
            ChartPoint::new(1.0, 200.0),
            ChartPoint::new(2.0, 50.0),
        ];
        // Saved without a config: levels 0, 0.5, 1 and 1.5, all shown.
        fork.pitchfork = None;
        fork.completed = true;
        chart.drawings_mut().drawings.push(fork);
        let mut fan = Drawing::new(11, DrawingToolType::FibonacciSpeedFan);
        fan.chart_points = vec![ChartPoint::new(0.0, 100.0), ChartPoint::new(2.0, 120.0)];
        fan.completed = true;
        let level = crate::drawings::FibonacciLevel::new(0.5, "", [0; 4]);
        fan.fib_config = Some(crate::drawings::FibonacciConfig {
            levels: vec![level.clone()],
            time_levels: Some(vec![level]),
            levels_as_percent: true,
            ..crate::drawings::FibonacciConfig::legacy()
        });
        chart.drawings_mut().drawings.push(fan);
        let average = AlertSource::Study {
            id: study.0.to_string(),
            output: 0,
        };
        let trend = AlertSource::Drawing("7".into());

        // Rows are (source, bar, value): the mean of the last two closes, and the line through
        // (0, 100) and (2, 120), which rises 10 a bar.
        for (source, bar, expected) in [
            (AlertSource::Price, 3, Some(40.0)),
            (AlertSource::Volume, 1, Some(10.0)),
            (average.clone(), 3, Some(35.0)),
            (average.clone(), 0, None),
            (
                AlertSource::Study {
                    id: study.0.to_string(),
                    output: 5,
                },
                3,
                None,
            ),
            (
                AlertSource::Study {
                    id: "99".into(),
                    output: 0,
                },
                3,
                None,
            ),
            (trend.clone(), 3, Some(130.0)),
            (trend.clone(), 4, None),
            (AlertSource::Drawing("8".into()), 3, None),
            (AlertSource::Price, 4, None),
        ] {
            assert_eq!(
                chart.alert_value(&source, bar),
                expected,
                "{source:?} at {bar}"
            );
        }
        // Names keep the English text of the names that alerts and presets saved before.
        let fork = |level: &str| AlertSource::Drawing(format!("9{level}"));
        assert_eq!(
            chart.alert_sources(),
            [
                (average, AlertSourceName::from("SMA: SMA(2)")),
                (trend, "Trend Line 7".into()),
                (fork(""), "Pitchfork 9: Median".into()),
                (fork("#2"), "Pitchfork 9: 0.5: first line".into()),
                (fork("#3"), "Pitchfork 9: 0.5: second line".into()),
                (fork("#4"), "Pitchfork 9: 1: first line".into()),
                (fork("#5"), "Pitchfork 9: 1: second line".into()),
                (fork("#6"), "Pitchfork 9: 1.5: first line".into()),
                (fork("#7"), "Pitchfork 9: 1.5: second line".into()),
                (
                    AlertSource::Drawing("11".into()),
                    "Fib Speed Resistance Fan 11: 50%: price level".into()
                ),
                (
                    AlertSource::Drawing("11#1".into()),
                    "Fib Speed Resistance Fan 11: 50%: time level".into()
                ),
            ]
        );
        let (_, name) = chart.alert_sources().pop().unwrap();
        assert_eq!(
            serde_json::to_value(name).unwrap()["template"],
            "{tool} {id}: {value}: time level"
        );
    }

    /// A drawing in a study pane marks the leading study's first alert output, on
    /// that pane's scale, and nothing when it offers none; price-pane drawings mark the price.
    #[test]
    fn study_pane_drawings_alert_on_their_study() {
        let bars = [10.0, 20.0, 30.0, 40.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let time = DateTime::from_timestamp(60 * i as i64, 0).unwrap();
                Bar::new(time, close, close, close, close, 1.0)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_symbol("SAMPLE");
        chart.config_mut().right_axis_scale_mode = PriceScaleMode::Logarithmic;
        let rsi = chart.add_indicator(Box::new(
            crate::studies::CustomIndicator::new("RSI", |bars: &[Bar]| {
                vec![crate::studies::IndicatorValue::Single(50.0); bars.len()]
            })
            .with_overlay(false),
        ));
        let gaps = chart.add_indicator(Box::new(Gaps::default()));
        let levels = chart.add_indicator(Box::new(AutoKeyLevels::new()));
        assert!(chart.move_indicator_to_pane(gaps, gaps));
        assert!(chart.move_indicator_to_pane(levels, levels));
        let drawing = |id, tool, points: &[(f32, f64)], pane| {
            let mut drawing = Drawing::new(id, tool);
            drawing.chart_points = points
                .iter()
                .map(|&(bar, price)| ChartPoint::new(bar, price))
                .collect();
            drawing.completed = true;
            drawing.pane = pane;
            drawing
        };
        chart.drawings_mut().drawings = vec![
            drawing(
                7,
                DrawingToolType::HorizontalLine,
                &[(0.0, 70.0)],
                Some(rsi.0),
            ),
            drawing(
                8,
                DrawingToolType::TrendLine,
                &[(0.0, 40.0), (2.0, 60.0)],
                Some(rsi.0),
            ),
            drawing(9, DrawingToolType::HorizontalLine, &[(0.0, 25.0)], None),
            drawing(
                10,
                DrawingToolType::HorizontalLine,
                &[(0.0, 25.0)],
                Some(gaps.0),
            ),
            drawing(
                11,
                DrawingToolType::HorizontalLine,
                &[(0.0, 25.0)],
                Some(levels.0),
            ),
        ];
        // The study pane's own scale is linear: the line through (0, 40) and (2, 60) is 50 at
        // bar 1, where the main pane's logarithmic scale would give sqrt(40 * 60).
        for (id, bar, expected) in [("7", 3, 70.0), ("8", 1, 50.0), ("9", 3, 25.0)] {
            let source = AlertSource::Drawing(id.into());
            assert_eq!(chart.alert_value(&source, bar), Some(expected), "{id}");
        }
        let names = chart.alert_sources();
        for (id, name) in [("7", "RSI: Horizontal Line 7"), ("9", "Horizontal Line 9")] {
            assert!(
                names.contains(&(AlertSource::Drawing(id.into()), name.into())),
                "{names:?}"
            );
        }
        assert!(
            !names
                .iter()
                .any(|(source, _)| *source == AlertSource::Drawing("10".into()))
        );
        assert!(names.contains(&(
            AlertSource::Drawing("11".into()),
            "Auto Key Levels: Horizontal Line 11".into()
        )));
        // Drawing 7 of another symbol is not this chart's: that alert keeps the price scale.
        let mut other = crate::model::Alert::new(
            "OTHER",
            crate::model::AlertCondition::Compare {
                other: AlertSource::Drawing("7".into()),
                comparison: crate::model::AlertComparison::Crossing,
            },
        );
        chart.prepare_alert(&mut other);
        let inputs = other.inputs.unwrap();
        assert!(inputs.logarithmic && inputs.drawing_logarithmic.is_empty());
        #[cfg(feature = "ui")]
        {
            let study = AlertSource::Study {
                id: rsi.0.to_string(),
                output: 0,
            };
            // Rows are (drawing, the source its alert tests, that source at bar 3, whether the
            // saved alert interpolates drawing levels logarithmically).
            for (id, source, value, logarithmic) in
                [(7, study, 50.0, false), (9, AlertSource::Price, 40.0, true)]
            {
                let mut menu = crate::ui::context_menu::drawing::DrawingContextMenu::new();
                menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, id);
                let mut alert = menu.alert.unwrap();
                assert_eq!(
                    (&alert.source, &alert.condition),
                    (
                        &source,
                        &crate::model::AlertCondition::Compare {
                            other: AlertSource::Drawing(id.to_string()),
                            comparison: crate::model::AlertComparison::Crossing,
                        }
                    ),
                    "{id}"
                );
                assert_eq!(chart.alert_value(&alert.source, 3), Some(value), "{id}");
                chart.prepare_alert(&mut alert);
                assert_eq!(alert.inputs.unwrap().logarithmic, logarithmic, "{id}");
            }
            let mut menu = crate::ui::context_menu::drawing::DrawingContextMenu::new();
            menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, 10);
            assert!(menu.alert.is_none());
            menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, 11);
            assert_eq!(
                menu.alert.unwrap().source,
                AlertSource::Study {
                    id: levels.0.to_string(),
                    output: 7,
                }
            );
        }
    }
    fn level_bars() -> Vec<Bar> {
        [
            ((1, 30, 12), 10.0, 3.0),
            ((1, 30, 18), 34.0, 1.0),
            ((2, 2, 0), 54.0, 3.0),
            ((2, 2, 6), 30.0, 1.0),
            ((2, 3, 0), 30.0, 3.0),
            ((2, 3, 6), 54.0, 1.0),
        ]
        .into_iter()
        .map(|((month, day, hour), price, volume)| {
            let time = Utc.with_ymd_and_hms(2026, month, day, hour, 0, 0).unwrap();
            Bar::new(time, price, price, price, price, volume)
        })
        .collect()
    }

    /// Guards #3658: studies offer alerts only on outputs that can hold values, each read at
    /// the bars it covers, and zone and mark studies list no empty values in the legend.
    #[test]
    fn studies_offer_only_outputs_that_hold_values() {
        // Feb 3: 3/4 volume at 30 in [30, 31), so POC=30.5, VAL=30, VAH=31.
        // The week ties endpoint rows at 4 each: lower POC=30.5, area [30, 53], since
        // adding the top row would exceed 70% of 8. Both periods have 24 rows of width 1.
        // An output's value at each of the six bars.
        type Output = (usize, String, Vec<Option<f64>>);
        type Row = (Box<dyn Indicator>, Vec<Output>, usize);
        let from = |price: f64, first: usize| -> Vec<Option<f64>> {
            (0..6).map(|bar| (bar >= first).then_some(price)).collect()
        };
        let levels: Vec<Output> = [
            (7, "dPOC", 30.5, 4),
            (8, "dVAL", 30.0, 4),
            (9, "dVAH", 31.0, 4),
            (14, "wPOC", 30.5, 2),
            (15, "wVAL", 30.0, 2),
            (16, "wVAH", 53.0, 2),
        ]
        .into_iter()
        .map(|(output, name, price, first)| (output, name.to_owned(), from(price, first)))
        .collect();
        let mut hidden = AutoKeyLevels::new();
        hidden
            .set_input("current_levels [0]", InputValue::Toggle(false))
            .unwrap();
        let mut all = AutoKeyLevels::new();
        for input in all.inputs() {
            if matches!(input.value, InputValue::Toggle(_)) {
                all.set_input(&input.id, InputValue::Toggle(true)).unwrap();
            }
        }
        all.set_input("length", InputValue::Length(2)).unwrap();
        // Previous week/month are Jan 30; previous day is Feb 2. Custom spans Feb 2 and 3.
        let all_outputs = [
            (7, "d", 4, [30.5, 30.0, 31.0, 30.0, 54.0, 30.0, 54.0]),
            (14, "w", 2, [30.5, 30.0, 53.0, 54.0, 54.0, 30.0, 54.0]),
            (21, "m", 2, [30.5, 30.0, 53.0, 54.0, 54.0, 30.0, 54.0]),
            (28, "pd", 2, [53.5, 53.0, 54.0, 54.0, 54.0, 30.0, 30.0]),
            (35, "pw", 0, [10.5, 10.0, 11.0, 10.0, 34.0, 10.0, 34.0]),
            (42, "pm", 0, [10.5, 10.0, 11.0, 10.0, 34.0, 10.0, 34.0]),
            (49, "Custom ", 2, [30.5, 30.0, 53.0, 54.0, 54.0, 30.0, 54.0]),
        ]
        .into_iter()
        .flat_map(|(output, prefix, first, prices)| {
            ["POC", "VAL", "VAH", "O", "H", "L", "C"]
                .into_iter()
                .zip(prices)
                .enumerate()
                .map(move |(k, (tag, price))| {
                    (output + k, format!("{prefix}{tag}"), from(price, first))
                })
        })
        .collect();
        let factory = crate::studies::IndicatorFactory::new();
        let create = |name: &str| factory.create(name).unwrap();
        // An offered output that holds no value on these bars.
        let offered = |output: usize, name: &str| -> Output { (output, name.to_owned(), vec![]) };
        // Each bar closes at its open, which counts as down in Bollinger Bars and up in Volume.
        let closes: Vec<_> = level_bars().iter().map(|bar| Some(bar.close)).collect();
        let volumes: Vec<_> = level_bars().iter().map(|bar| Some(bar.volume)).collect();
        let rows: Vec<Row> = vec![
            (Box::new(AutoKeyLevels::new()), levels.clone(), 0),
            (Box::new(all), all_outputs, 0),
            (
                Box::new(hidden),
                levels
                    .into_iter()
                    .filter(|(output, ..)| *output != 7)
                    .collect(),
                0,
            ),
            (Box::new(Gaps::default()), vec![], 0),
            (Box::new(KeyLevels::default()), vec![], 0),
            (Box::new(MissedPivots::default()), vec![], 0),
            (
                Box::new(ChartPatterns::all()),
                vec![offered(0, "Bullish"), offered(1, "Bearish")],
                0,
            ),
            // A one-sided formation fails on a break the other way.
            (create("Double Top"), vec![offered(1, "Bearish")], 0),
            (create("Double Bottom"), vec![offered(0, "Bullish")], 0),
            (
                create("Rectangle"),
                vec![offered(0, "Bullish"), offered(1, "Bearish")],
                0,
            ),
            // A single candlestick pattern marks its own side on output 0.
            (
                create("Engulfing - Bullish"),
                vec![offered(0, "Bullish")],
                0,
            ),
            (
                create("Engulfing - Bearish"),
                vec![offered(0, "Bearish")],
                0,
            ),
            (create("Doji"), vec![offered(0, "Neutral")], 0),
            (
                create("All Candlestick Patterns"),
                vec![
                    offered(0, "Bullish"),
                    offered(1, "Bearish"),
                    offered(2, "Neutral"),
                ],
                0,
            ),
            // Wicks only colours the candle blocks.
            (
                create("Bollinger Bars"),
                vec![offered(1, "Up"), (2, "Down".into(), closes)],
                2,
            ),
            // The moving average is off by default.
            (
                create("Volume"),
                vec![(0, "Up volume".into(), volumes), offered(1, "Down volume")],
                0,
            ),
        ];
        for (study, outputs, empty_values) in rows {
            let name = study.name().to_owned();
            let mut chart = Chart::new(BarData::from_bars(level_bars()));
            let id = chart.add_indicator(study);
            let expected: Vec<_> = outputs
                .iter()
                .map(|(output, tag, _)| {
                    (
                        AlertSource::Study {
                            id: id.0.to_string(),
                            output: *output,
                        },
                        AlertSourceName::from(format!("{name}: {tag}")),
                    )
                })
                .collect();
            let offered: Vec<_> = chart
                .alert_sources()
                .into_iter()
                .filter(|(source, _)| matches!(source, AlertSource::Study { .. }))
                .collect();
            assert_eq!(offered, expected, "{name}");
            for output in 0..57 {
                let source = AlertSource::Study {
                    id: id.0.to_string(),
                    output,
                };
                for bar in 0..=6 {
                    let expected = outputs
                        .iter()
                        .find(|(at, ..)| *at == output)
                        .and_then(|(_, _, values)| values.get(bar).copied().flatten());
                    assert_eq!(
                        chart.alert_value(&source, bar),
                        expected,
                        "{name} output {output} bar {bar}"
                    );
                }
            }
            let shapes = crate::widget::test_frames::shapes(
                &egui::Context::default(),
                &mut chart,
                0.0,
                vec![],
            );
            let empty = shapes
                .iter()
                .filter(
                    |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == "∅"),
                )
                .count();
            assert_eq!(empty, empty_values, "{name} legend");
        }
    }

    /// A live downward crossing of the day POC fires; an undrawn previous-day POC cannot fire
    /// even though its price (53.5) is crossed by the same 54-to-30 move.
    #[cfg(feature = "alert-engine")]
    #[test]
    fn level_crossing_alerts_fire_and_hidden_levels_never_do() {
        use crate::model::{Alert, AlertComparison, AlertCondition, Timeframe};
        use crate::services::AlertEngine;
        use std::sync::{Arc, Mutex};
        let mut chart = Chart::new(BarData::from_bars(level_bars()));
        chart.set_symbol("SAMPLE");
        let id = chart.add_indicator(Box::new(AutoKeyLevels::new()));
        let alerts = [(7, "dPOC"), (28, "pdPOC")]
            .into_iter()
            .map(|(output, name)| {
                let mut alert = Alert::new(
                    "SAMPLE",
                    AlertCondition::Compare {
                        other: AlertSource::Study {
                            id: id.0.to_string(),
                            output,
                        },
                        comparison: AlertComparison::CrossingDown,
                    },
                );
                alert.timeframe = Some(Timeframe::Min1);
                alert.name = name.to_owned();
                alert
            })
            .collect();
        let fired = Arc::new(Mutex::new(Vec::new()));
        let log = fired.clone();
        let engine = AlertEngine::new()
            .with_alerts(alerts)
            .on_trigger(move |alert, _| {
                log.lock().unwrap().push(alert.name.clone());
            });
        let at = |hour| Utc.with_ymd_and_hms(2026, 2, 3, hour, 0, 0).unwrap();
        engine.update(
            "SAMPLE",
            None,
            Timeframe::Min1,
            chart.bars(SeriesId::MAIN),
            at(6),
            |source, bar| chart.alert_value(source, bar),
        );
        assert!(fired.lock().unwrap().is_empty());
        chart.update(
            SeriesId::MAIN,
            Bar::new(at(12), 30.0, 30.0, 30.0, 30.0, 1.0),
        );
        chart.refresh_studies(0.0);
        engine.update(
            "SAMPLE",
            None,
            Timeframe::Min1,
            chart.bars(SeriesId::MAIN),
            at(12),
            |source, bar| chart.alert_value(source, bar),
        );
        assert_eq!(*fired.lock().unwrap(), ["dPOC"]);
    }

    /// A chart of `bars`, taken from `tpo_level_bars`, of 30-minute bars of an instrument
    /// ticking by 1.0, drawn as TPO profiles of one-tick rows that show poor lows and single
    /// prints, with `edit` applied to those settings.
    fn tpo_chart(bars: &[Bar], edit: impl FnOnce(&mut crate::model::ChartTypeParams)) -> Chart {
        let mut chart = Chart::new(BarData::from_bars(bars.to_vec()));
        chart.set_symbol("SYM");
        chart.set_timeframe(Timeframe::Min30);
        chart.set_instrument(Some(
            crate::model::Instrument::new("SYM").with_tick_size(1.0),
        ));
        chart.set_chart_type(ChartType::TimePriceOpportunity);
        let mut params = chart.chart_type_params().clone();
        params.tpo_row_ticks = 1;
        params.tpo_poor_low = true;
        params.tpo_single_prints = true;
        edit(&mut params);
        chart.set_chart_type_params(params);
        chart
    }

    /// The TPO levels `chart` offers alerts, as (profile open, level, price).
    fn tpo_sources(chart: &Chart) -> Vec<(DateTime<Utc>, crate::model::TPOLevel, f64)> {
        chart
            .alert_sources()
            .into_iter()
            .filter_map(|(source, _)| match source {
                AlertSource::TPOLevel(level) => Some((level.profile, level.level, level.price)),
                _ => None,
            })
            .collect()
    }

    /// Guards #4265: the TPO chart type and a TPO study offer the extended levels of completed
    /// profiles that no later bar has reached, each once its switch is on, also for profiles
    /// before or after the view, and none of the forming profile. The levels are hand-calculated
    /// on `tpo_level_bars`; the last bar here, bar 8, forms the third profile.
    #[test]
    fn tpo_extensions_offer_completed_levels_no_later_bar_reached() {
        use crate::model::{ChartTypeParams, LogicalRange, TPOLevel::*};
        let bars = crate::chart::rendering::candles::tpo::tpo_level_bars();
        let bars = &bars[..9];
        let [d0, d1] = [bars[0].time, bars[4].time];
        type Row = (
            fn(&mut ChartTypeParams),
            Vec<(DateTime<Utc>, crate::model::TPOLevel, f64)>,
        );
        let rows: [Row; 7] = [
            (|_| {}, vec![]),
            (
                |p| p.tpo_extend_poc = true,
                vec![(d0, PointOfControl, 102.0), (d1, PointOfControl, 112.0)],
            ),
            (
                |p| p.tpo_extend_vah = true,
                vec![(d0, ValueAreaHigh, 104.0), (d1, ValueAreaHigh, 114.0)],
            ),
            (
                |p| p.tpo_extend_val = true,
                vec![(d0, ValueAreaLow, 101.0), (d1, ValueAreaLow, 111.0)],
            ),
            // Bar 8 trades down to 107, through the second profile's poor low of 110.
            (|p| p.tpo_extend_poor = true, vec![(d0, PoorLow, 100.0)]),
            (
                |p| p.tpo_extend_single_prints = true,
                vec![(d0, SinglePrints, 105.0), (d1, SinglePrints, 115.0)],
            ),
            (
                |p| {
                    p.tpo_extend_poc = true;
                    p.tpo_poc = false;
                },
                vec![],
            ),
        ];
        for (row, (edit, expected)) in rows.into_iter().enumerate() {
            assert_eq!(tpo_sources(&tpo_chart(bars, edit)), expected, "row {row}");
        }

        let mut chart = tpo_chart(bars, |p| p.tpo_extend_poc = true);
        let name = chart
            .alert_sources()
            .into_iter()
            .find(|(source, _)| {
                *source == AlertSource::TPOLevel(TPOLevelSource::new(d1, PointOfControl, 112.0))
            })
            .map(|(_, name)| name.to_string());
        assert_eq!(
            name,
            Some(format!(
                "TPO {}: Point of control 112",
                chart.format_time(d1)
            ))
        );
        // The first profile ends before the view.
        assert!(chart.set_visible_logical_range(LogicalRange::new(4.5, 12.5)));
        assert_eq!(chart.state.visible_range().0, 4);
        assert_eq!(
            tpo_sources(&chart),
            [(d0, PointOfControl, 102.0), (d1, PointOfControl, 112.0)]
        );
        // The second profile starts after the view.
        assert!(chart.set_visible_logical_range(LogicalRange::new(-0.5, 2.5)));
        assert!(chart.state.visible_range().1 <= 4);
        assert_eq!(
            tpo_sources(&chart),
            [(d0, PointOfControl, 102.0), (d1, PointOfControl, 112.0)]
        );

        let mut chart = Chart::new(BarData::from_bars(bars.to_vec()));
        chart.set_timeframe(Timeframe::Min30);
        chart.set_instrument(Some(
            crate::model::Instrument::new("SYM").with_tick_size(1.0),
        ));
        let mut study = crate::studies::TimePriceOpportunity::new(30);
        study.set_input("row_ticks", InputValue::Length(1)).unwrap();
        study
            .set_input("extend_poc", InputValue::Toggle(true))
            .unwrap();
        chart.add_indicator(Box::new(study));
        let names: Vec<_> = chart
            .alert_sources()
            .into_iter()
            .filter(|(source, _)| matches!(source, AlertSource::TPOLevel(_)))
            .map(|(_, name)| name.to_string())
            .collect();
        assert_eq!(
            tpo_sources(&chart),
            [(d0, PointOfControl, 102.0), (d1, PointOfControl, 112.0)]
        );
        assert_eq!(
            names[0],
            format!(
                "Time Price Opportunity {}: Point of control 102",
                chart.format_time(d0)
            )
        );
    }

    /// Guards #4265: an alert crossing the extended point of control of a completed profile
    /// keeps the price the level had when chosen. It fires after the profiles are merged, when
    /// the chart draws no such level, after a restart with no chart to resolve it, and on a bar
    /// whose range reaches the level but closes back below it.
    #[cfg(feature = "alert-engine")]
    #[test]
    fn a_tpo_level_alert_fires_at_its_kept_price() {
        use crate::model::{Alert, AlertComparison, AlertCondition, TPOLevel};
        use crate::services::{AlertEngine, AlertEvent};
        use std::sync::{Arc, Mutex};
        let bars = crate::chart::rendering::candles::tpo::tpo_level_bars();
        let [d0, d1] = [bars[0].time, bars[4].time];
        let source =
            AlertSource::TPOLevel(TPOLevelSource::new(d1, TPOLevel::PointOfControl, 112.0));
        // Bar 8 closes at 108, below the point of control of 112, and bar 9 trades up to 113.
        for (merge, restart, close) in [
            (false, false, 113.0),
            (true, false, 113.0),
            (false, true, 113.0),
            (false, false, 108.0),
        ] {
            let mut chart = tpo_chart(&bars[..9], |p| p.tpo_extend_poc = true);
            assert!(chart.alert_sources().iter().any(|(s, _)| *s == source));
            if merge {
                let mut params = chart.chart_type_params().clone();
                params.tpo_composites = vec![d0..=d1];
                chart.set_chart_type_params(params);
                assert!(!chart.alert_sources().iter().any(|(s, _)| *s == source));
                assert_eq!(chart.alert_value(&source, 8), Some(112.0));
            }
            let mut alert = Alert::new(
                "SYM",
                AlertCondition::Compare {
                    other: source.clone(),
                    comparison: AlertComparison::Crossing,
                },
            );
            alert.timeframe = Some(Timeframe::Min30);
            if restart {
                alert = serde_json::from_str(&serde_json::to_string(&alert).unwrap()).unwrap();
            }
            let fired = Arc::new(Mutex::new(Vec::new()));
            let log = fired.clone();
            let engine = AlertEngine::new()
                .with_alerts(vec![alert])
                .on_trigger(move |_, event| {
                    if let AlertEvent::TriggeredForSymbol { price, .. } = event {
                        log.lock().unwrap().push(*price);
                    }
                });
            let feed = |chart: &Chart| {
                let shown = chart.bars(SeriesId::MAIN);
                engine.update(
                    "SYM",
                    None,
                    Timeframe::Min30,
                    shown,
                    shown[shown.len() - 1].time,
                    |source, bar| {
                        if restart {
                            None
                        } else {
                            chart.alert_value(source, bar)
                        }
                    },
                );
            };
            feed(&chart);
            chart.update(
                SeriesId::MAIN,
                Bar::new(bars[9].time, 108.0, 113.0, 108.0, close, 1.0),
            );
            feed(&chart);
            assert_eq!(
                *fired.lock().unwrap(),
                [Some(close)],
                "merge {merge}, restart {restart}, close {close}"
            );
        }
    }

    /// Fork medians and tines use anchor construction, and regression fits the source prices of
    /// the supplied bars.
    #[test]
    fn fork_and_regression_sources_follow_edits_and_saved_geometry() {
        // Opens 100, 102, 104 and 106; each bar's high and low are its open and close.
        let bars = [100.0, 104.0, 102.0, 108.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let open = 100.0 + 2.0 * i as f64;
                Bar::new(
                    DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                    open,
                    open.max(close),
                    open.min(close),
                    close,
                    1.0,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_symbol("SAMPLE");
        // A=(0,100), B=(1,200), C=(2,50), midpoint BC=(1.5,125).
        // Standard slope=50/3, Schiff=-50/3, modified Schiff=-25, inside=-200/3.
        for (tool, expected) in [
            (
                DrawingToolType::Pitchfork,
                [150.0, 700.0 / 3.0, 200.0 / 3.0],
            ),
            (
                DrawingToolType::SchiffPitchfork,
                [100.0, 500.0 / 3.0, 100.0 / 3.0],
            ),
            (
                DrawingToolType::ModifiedSchiffPitchfork,
                [87.5, 150.0, 25.0],
            ),
            (
                DrawingToolType::InsidePitchfork,
                [25.0, 200.0 / 3.0, -50.0 / 3.0],
            ),
            (DrawingToolType::Pitchfan, [150.0, 400.0, 25.0]),
        ] {
            for scale in [
                crate::scales::PriceScaleMode::Normal,
                crate::scales::PriceScaleMode::Logarithmic,
            ] {
                chart.config_mut().right_axis_scale_mode = scale;
                let log = scale == crate::scales::PriceScaleMode::Logarithmic;
                let expected = expected.map(|v| if log { (v / 100.0_f64).exp() } else { v });
                let mut drawing = Drawing::new(7, tool);
                drawing.stored_id = Some("fork#saved".into());
                drawing.chart_points = vec![
                    ChartPoint::new(0.0, 100.0),
                    ChartPoint::new(1.0, 200.0),
                    ChartPoint::new(2.0, 50.0),
                ];
                if log {
                    for point in &mut drawing.chart_points {
                        point.price = (point.price / 100.0).exp();
                    }
                }
                drawing.pitchfork = None;
                drawing.completed = true;
                chart.drawings_mut().drawings = vec![drawing];
                let drawing = &chart.drawings().drawings[0];
                // Legacy levels are 0, 0.5, 1, 1.5. Each setting owns two stable slots.
                let sources = [
                    drawing.alert_source(0),
                    drawing.alert_source(4),
                    drawing.alert_source(5),
                ];
                for (source, expected) in sources.iter().zip(expected) {
                    let got = chart.alert_value(source, 3).unwrap();
                    assert!(
                        (got - expected).abs() < 1e-9,
                        "{tool:?}: {source:?}: {got} != {expected}"
                    );
                    assert!(chart.alert_sources().iter().any(|(s, _)| s == source));
                }
                #[cfg(feature = "ui")]
                {
                    let mut menu = crate::ui::context_menu::drawing::DrawingContextMenu::new();
                    menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, 7);
                    assert_eq!(
                        menu.alert.unwrap().condition,
                        crate::model::AlertCondition::Compare {
                            other: sources[0].clone(),
                            comparison: crate::model::AlertComparison::Crossing
                        }
                    );
                    let mut config = crate::drawings::PitchforkConfig::legacy();
                    config.levels[0].visible = false;
                    chart.drawings_mut().drawings[0].pitchfork = Some(config);
                    assert_eq!(chart.alert_value(&sources[0], 3), None);
                    assert!(
                        (chart.alert_value(&sources[1], 3).unwrap() - expected[1]).abs() < 1e-9
                    );
                    let config = chart.drawings_mut().drawings[0].pitchfork.as_mut().unwrap();
                    config.levels[0].visible = true;
                    config.extend_lines = false;
                    for (i, source) in sources.iter().enumerate() {
                        let visible = tool == DrawingToolType::Pitchfan
                            || i == 2
                            || (i == 0 && tool == DrawingToolType::InsidePitchfork);
                        let got = chart.alert_value(source, 3);
                        if visible {
                            assert!(
                                (got.unwrap() - expected[i]).abs() < 1e-9,
                                "{tool:?}: finite endpoint"
                            );
                        } else {
                            assert_eq!(got, None, "{tool:?}: past finite endpoint");
                        }
                    }
                    chart.drawings_mut().drawings[0].pitchfork = None;
                    let stored = crate::drawings::persistence::drawing_to_stored(
                        &chart.drawings().drawings[0],
                        |i| (i * 60_000.0) as i64,
                    );
                    let saved = serde_json::to_string(&stored).unwrap();
                    let restored = serde_json::from_str(&saved).unwrap();
                    chart.drawings_mut().drawings[0] =
                        crate::drawings::persistence::stored_to_drawing(
                            &restored,
                            |t| t as f32 / 60_000.0,
                            99,
                        );
                    assert!(chart.alert_value(&sources[0], 3).is_some());
                    chart.drawings_mut().drawings[0].chart_points[0].price += 10.0;
                    assert_ne!(chart.alert_value(&sources[0], 3).unwrap(), expected[0]);
                    for point in &mut chart.drawings_mut().drawings[0].chart_points {
                        point.bar_idx = 0.0;
                    }
                    assert_eq!(chart.alert_value(&sources[0], 3), None);
                    chart.drawings_mut().drawings.clear();
                    assert_eq!(chart.alert_value(&sources[0], 3), None);
                }
            }
        }
        chart.config_mut().right_axis_scale_mode = crate::scales::PriceScaleMode::Normal;
        // y=[100,104,102,108], x=[0,1,2,3]: mean=103.5, Sxx=5, Sxy=11.
        // slope=2.2, intercept=100.2, residual SS=10.8, sigma=sqrt(10.8/3).
        let mut regression = Drawing::new(8, DrawingToolType::RegressionTrend);
        regression.chart_points = vec![ChartPoint::new(0.0, 999.0), ChartPoint::new(3.0, 1.0)];
        regression.completed = true;
        chart.drawings_mut().drawings = vec![regression];
        let drawing = &chart.drawings().drawings[0];
        for (level, expected) in [
            (0, 106.8),
            (1, 106.8 + 2.0 * 3.6_f64.sqrt()),
            (2, 106.8 - 2.0 * 3.6_f64.sqrt()),
        ] {
            let got = chart.alert_value(&drawing.alert_source(level), 3).unwrap();
            assert!(
                (got - expected).abs() < 1e-9,
                "regression {level}: {got} != {expected}"
            );
        }
        // Without their deviations the bands pass through the high and the low furthest from the
        // line: 1.6 above and 2.6 below the closes' line, 2 either side of the opens' y=100+2x.
        let mut config = crate::drawings::RegressionTrendConfig::default();
        config.use_upper = false;
        config.use_lower = false;
        for (source, levels) in [
            (crate::model::PriceSource::Close, [106.8, 108.4, 104.2]),
            (crate::model::PriceSource::Open, [106.0, 108.0, 104.0]),
        ] {
            config.source = source;
            chart.drawings_mut().drawings[0].regression_trend = Some(config);
            for (level, expected) in levels.into_iter().enumerate() {
                let alert = chart.drawings().drawings[0].alert_source(level);
                let got = chart.alert_value(&alert, 3).unwrap();
                assert!(
                    (got - expected).abs() < 1e-9,
                    "{source:?} {level}: {got} != {expected}"
                );
            }
        }
        chart.drawings_mut().drawings[0].regression_trend = None;
        #[cfg(feature = "ui")]
        {
            let mut menu = crate::ui::context_menu::drawing::DrawingContextMenu::new();
            menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, 8);
            assert_eq!(
                menu.alert.unwrap().condition,
                crate::model::AlertCondition::Compare {
                    other: AlertSource::Drawing("8".into()),
                    comparison: crate::model::AlertComparison::Crossing
                }
            );
        }
        chart.drawings_mut().drawings[0].chart_points[1].bar_idx = 2.0;
        assert!(
            (chart
                .alert_value(&AlertSource::Drawing("8".into()), 3)
                .unwrap()
                - 104.0)
                .abs()
                < 1e-9
        );
        chart.drawings_mut().drawings[0].chart_points[1].bar_idx = 3.0;
        chart.config_mut().right_axis_scale_mode = crate::scales::PriceScaleMode::Logarithmic;
        let got = chart
            .alert_value(&AlertSource::Drawing("8".into()), 1)
            .unwrap();
        let expected = (100.2_f64.powi(2) * 106.8).cbrt();
        assert!(
            (got - expected).abs() < 1e-9,
            "log regression interpolates its painted endpoints"
        );
        let drawing = &mut chart.drawings_mut().drawings[0];
        drawing.chart_points[1].bar_idx = 0.0;
        assert_eq!(
            chart.alert_value(&AlertSource::Drawing("8".into()), 1),
            None
        );
    }

    /// A Fibonacci level's text reaches `{{level_text}}`, distinct from `{{level}}`, survives
    /// saving and restoring, never borrows another level's text, and is filled on edit for an
    /// alert saved before names kept it.
    #[test]
    fn level_text_gives_the_text_of_the_fibonacci_level_an_alert_tests() {
        use crate::drawings::{FibonacciConfig, FibonacciLevel};
        use crate::model::{
            Alert, AlertChannelComparison, AlertComparison, AlertCondition, AlertId, AlertInputs,
        };
        let bars: Vec<_> = [100.0, 120.0, 150.0, 180.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let time = DateTime::from_timestamp(60 * i as i64, 0).unwrap();
                Bar::new(time, close, close, close, close, 10.0)
            })
            .collect();
        let bar = bars[3].clone();
        let time = bar.time;
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.set_symbol("SAMPLE");
        let level = |value, text: &str| {
            let mut level = FibonacciLevel::new(value, "", [0; 4]);
            level.text = text.to_owned();
            level
        };
        let mut drawing = Drawing::new(7, DrawingToolType::FibonacciRetracement);
        drawing.chart_points = vec![ChartPoint::new(0.0, 100.0), ChartPoint::new(3.0, 200.0)];
        drawing.completed = true;
        drawing.fib_config = Some(FibonacciConfig {
            levels: vec![level(0.0, ""), level(0.5, "Midpoint"), level(1.0, "Top")],
            ..FibonacciConfig::legacy()
        });
        let sources = [0, 1, 2].map(|n| drawing.alert_source(n));
        let l = |n: usize| sources[n].clone();
        chart.drawings_mut().drawings.push(drawing);
        let expand = |alert: &Alert| {
            alert.expand_message("SAMPLE", None, Timeframe::Min1, &bar, time, |_| None)
        };
        for (visible, condition, expected) in [
            (
                [true, true, true],
                AlertCondition::Compare {
                    other: l(1),
                    comparison: AlertComparison::Crossing,
                },
                "Fib Retracement 7: 0.5 / Midpoint",
            ),
            (
                [true, true, true],
                AlertCondition::Compare {
                    other: l(2),
                    comparison: AlertComparison::Crossing,
                },
                "Fib Retracement 7: 1 / Top",
            ),
            (
                [true, true, true],
                AlertCondition::Compare {
                    other: l(0),
                    comparison: AlertComparison::Crossing,
                },
                "Fib Retracement 7: 0 / ",
            ),
            (
                [true, true, true],
                AlertCondition::Channel {
                    boundaries: Box::new([l(0), l(1)]),
                    comparison: AlertChannelComparison::Entering,
                },
                "Fib Retracement 7: 0, Fib Retracement 7: 0.5 / Midpoint",
            ),
            (
                [true, true, true],
                AlertCondition::Channel {
                    boundaries: Box::new([l(1), l(2)]),
                    comparison: AlertChannelComparison::Entering,
                },
                "Fib Retracement 7: 0.5, Fib Retracement 7: 1 / Midpoint, Top",
            ),
            (
                [false, true, false],
                AlertCondition::Compare {
                    other: l(1),
                    comparison: AlertComparison::Crossing,
                },
                "Fib Retracement 7 / Midpoint",
            ),
        ] {
            let levels = &mut chart.drawings_mut().drawings[0]
                .fib_config
                .as_mut()
                .unwrap()
                .levels;
            for (level, shown) in levels.iter_mut().zip(visible) {
                level.visible = shown;
            }
            let mut alert = Alert::new("SAMPLE", condition);
            alert.message = "{{level}} / {{level_text}}".into();
            chart.prepare_alert(&mut alert);
            let saved = serde_json::to_string(&alert).unwrap();
            let restored: Alert = serde_json::from_str(&saved).unwrap();
            assert_eq!(expand(&restored), expected);
        }
        let levels = &mut chart.drawings_mut().drawings[0]
            .fib_config
            .as_mut()
            .unwrap()
            .levels;
        for level in &mut *levels {
            level.visible = true;
        }
        // Whitespace-only text counts as none.
        levels[0].text = "   ".into();
        let mut blank = Alert::new(
            "SAMPLE",
            AlertCondition::Compare {
                other: l(0),
                comparison: AlertComparison::Crossing,
            },
        );
        blank.message = "{{level}} / {{level_text}}".into();
        chart.prepare_alert(&mut blank);
        assert_eq!(expand(&blank), "Fib Retracement 7: 0 / ");
        // Alerts saved before names kept level texts (finished text or parts without `level_text`)
        // expand empty until edited on a chart holding the drawing.
        let older_parts: AlertSourceName = serde_json::from_str(
            r#"{"text":"Fib Retracement 7: 0.5","template":"{tool} {id}: {level}","values":{"id":"7"},"labels":{"level":"0.5","tool":"Fib Retracement"}}"#,
        )
        .unwrap();
        let older_text: Vec<_> = chart
            .alert_sources()
            .into_iter()
            .map(|(source, name)| (source, AlertSourceName::from(name.to_string())))
            .collect();
        for sources in [older_text, vec![(l(1), older_parts)]] {
            let mut saved = Alert::new(
                "SAMPLE",
                AlertCondition::Compare {
                    other: l(1),
                    comparison: AlertComparison::Crossing,
                },
            );
            saved.id = Some(AlertId("1".into()));
            saved.message = "{{level}} / {{level_text}}".into();
            saved.inputs = Some(Box::new(AlertInputs {
                sources,
                ..AlertInputs::default()
            }));
            assert_eq!(expand(&saved), "Fib Retracement 7: 0.5 / ");
            chart.prepare_alert(&mut saved);
            assert_eq!(expand(&saved), "Fib Retracement 7: 0.5 / Midpoint");
        }

        // A three-point Fibonacci extension level carries its own text through save and restore.
        let mut extension = Drawing::new(9, DrawingToolType::FibonacciExtension);
        extension.chart_points = vec![
            ChartPoint::new(0.0, 100.0),
            ChartPoint::new(1.0, 150.0),
            ChartPoint::new(2.0, 120.0),
        ];
        extension.completed = true;
        extension.fib_config = Some(FibonacciConfig {
            levels: vec![level(0.618, "Target 1"), level(1.618, "Target 2")],
            ..FibonacciConfig::legacy()
        });
        let ext_level = extension.alert_source(1);
        chart.drawings_mut().drawings.push(extension);
        let mut ext_alert = Alert::new(
            "SAMPLE",
            AlertCondition::Compare {
                other: ext_level,
                comparison: AlertComparison::Crossing,
            },
        );
        ext_alert.message = "{{level}} / {{level_text}}".into();
        chart.prepare_alert(&mut ext_alert);
        let restored_ext: Alert =
            serde_json::from_str(&serde_json::to_string(&ext_alert).unwrap()).unwrap();
        assert_eq!(
            expand(&restored_ext),
            "Trend-Based Fib Extension 9: 1.618 / Target 2"
        );
        chart.drawings_mut().drawings.pop();

        // Editing a saved SAMPLE alert while another symbol is open (or on a watchlist) keeps
        // SAMPLE's level text and does not pull in the other symbol's drawings or TPO levels,
        // while still offering newly added studies.
        let mut sample_alert = Alert::new(
            "SAMPLE",
            AlertCondition::Compare {
                other: l(1),
                comparison: AlertComparison::Crossing,
            },
        );
        sample_alert.message = "{{level}} / {{level_text}}".into();
        chart.prepare_alert(&mut sample_alert);
        sample_alert.id = Some(AlertId("sample-1".into()));
        assert_eq!(expand(&sample_alert), "Fib Retracement 7: 0.5 / Midpoint");

        let other_bars: Vec<_> = [200.0, 210.0, 220.0, 230.0]
            .into_iter()
            .enumerate()
            .map(|(i, close)| {
                let time = DateTime::from_timestamp(60 * i as i64, 0).unwrap();
                Bar::new(time, close, close, close, close, 10.0)
            })
            .collect();
        let mut other_chart = Chart::new(BarData::from_bars(other_bars));
        other_chart.set_symbol("OTHER");
        let other_study = other_chart.add_indicator(Box::new(crate::studies::SMA::new(2)));
        let other_study_source = AlertSource::Study {
            id: other_study.0.to_string(),
            output: 0,
        };
        let mut other_fib = Drawing::new(7, DrawingToolType::FibonacciRetracement);
        other_fib.chart_points = vec![ChartPoint::new(0.0, 200.0), ChartPoint::new(3.0, 300.0)];
        other_fib.completed = true;
        other_fib.fib_config = Some(FibonacciConfig {
            levels: vec![level(0.0, ""), level(0.5, ""), level(1.0, "")],
            ..FibonacciConfig::legacy()
        });
        let mut other_extra = Drawing::new(12, DrawingToolType::HorizontalLine);
        other_extra.chart_points = vec![ChartPoint::new(0.0, 215.0)];
        other_extra.completed = true;
        let other_extra_source = other_extra.alert_source(0);
        other_chart.drawings_mut().drawings.push(other_fib);
        other_chart.drawings_mut().drawings.push(other_extra);

        #[cfg(feature = "ui")]
        let save_via_panel = |symbol: &str, inputs: AlertInputs, alert: Alert| -> Alert {
            use crate::data::Reply;
            use crate::services::{AlertEvent, Alerts, Events};
            use crate::ui::widget_bar::{AlertsPanel, AlertsPanelConfig};
            use std::sync::{Arc, Mutex};

            #[derive(Default)]
            struct Capture(Mutex<Vec<Alert>>);
            impl Alerts for Capture {
                fn watch(&self, _: Events<AlertEvent>) {}
                fn save(&self, alert: Alert, reply: Reply<()>) {
                    self.0.lock().unwrap().push(alert);
                    reply.send(Ok(()));
                }
                fn remove(&self, _: AlertId, reply: Reply<()>) {
                    reply.send(Ok(()));
                }
            }

            let capture = Arc::new(Capture::default());
            let mut panel = AlertsPanel::new(AlertsPanelConfig::default());
            panel.set_service(capture.clone());
            panel.set_symbol(symbol);
            panel.set_inputs(inputs, Some(Timeframe::Min1));
            panel.save(alert);
            let mut saved = capture.0.lock().unwrap();
            saved.pop().unwrap()
        };

        for other_text in ["", "Wrong Symbol"] {
            other_chart.drawings_mut().drawings[0]
                .fib_config
                .as_mut()
                .unwrap()
                .levels[1]
                .text = other_text.to_owned();
            let mut edited = sample_alert.clone();
            edited.name = format!("Renamed ({other_text})");
            other_chart.prepare_alert(&mut edited);
            assert_eq!(
                expand(&edited),
                "Fib Retracement 7: 0.5 / Midpoint",
                "prepare_alert on OTHER with text {other_text:?}"
            );
            let inputs = edited.inputs.as_ref().unwrap();
            assert!(
                !inputs.sources.iter().any(|(s, _)| *s == other_extra_source),
                "OTHER drawing must not enter SAMPLE alert sources"
            );
            assert!(
                inputs.studies.iter().any(|s| s.id == other_study.0)
                    && inputs.sources.iter().any(|(s, _)| *s == other_study_source),
                "cross-symbol study additions stay intact"
            );

            // A watchlist alert is also not tied to OTHER's local drawings.
            let mut watchlist_alert = sample_alert.clone();
            watchlist_alert.symbol = "OTHER".into();
            watchlist_alert.watchlist = Some("tech".into());
            other_chart.prepare_alert(&mut watchlist_alert);
            assert_eq!(
                expand(&watchlist_alert),
                "Fib Retracement 7: 0.5 / Midpoint",
                "prepare_alert on watchlist with text {other_text:?}"
            );
            let wl_inputs = watchlist_alert.inputs.as_ref().unwrap();
            assert!(
                !wl_inputs
                    .sources
                    .iter()
                    .any(|(s, _)| *s == other_extra_source),
                "watchlist alert must not pull in chart drawings"
            );
            assert!(
                wl_inputs.studies.iter().any(|s| s.id == other_study.0)
                    && wl_inputs
                        .sources
                        .iter()
                        .any(|(s, _)| *s == other_study_source)
            );

            #[cfg(feature = "ui")]
            {
                let mut panel_edited = sample_alert.clone();
                panel_edited.name = format!("Panel renamed ({other_text})");
                let saved = save_via_panel("OTHER", other_chart.alert_inputs(), panel_edited);
                assert_eq!(
                    expand(&saved),
                    "Fib Retracement 7: 0.5 / Midpoint",
                    "AlertsPanel::save on OTHER with text {other_text:?}"
                );
                let saved_inputs = saved.inputs.as_ref().unwrap();
                assert!(
                    !saved_inputs
                        .sources
                        .iter()
                        .any(|(s, _)| *s == other_extra_source)
                );
                assert!(
                    saved_inputs.studies.iter().any(|s| s.id == other_study.0)
                        && saved_inputs
                            .sources
                            .iter()
                            .any(|(s, _)| *s == other_study_source)
                );
            }
        }

        // Direct `add_sources_from` across differing `AlertCalendar` symbols protects drawing and
        // TPO sources while still merging studies.
        let tpo_shared = AlertSource::TPOLevel(TPOLevelSource::new(
            time,
            crate::model::TPOLevel::PointOfControl,
            100.0,
        ));
        let tpo_other = AlertSource::TPOLevel(TPOLevelSource::new(
            time,
            crate::model::TPOLevel::ValueAreaHigh,
            220.0,
        ));
        let mut cal_sample = sample_alert.inputs.as_deref().unwrap().clone();
        cal_sample.calendar = Some(crate::model::AlertCalendar::new("SAMPLE", None, None));
        cal_sample
            .sources
            .push((tpo_shared.clone(), "TPO sample: POC 100".into()));
        let mut cal_other = other_chart.alert_inputs();
        cal_other.calendar = Some(crate::model::AlertCalendar::new("OTHER", None, None));
        cal_other.sources.push((
            tpo_shared.clone(),
            AlertSourceName::new(
                "TPO {session}: {level} {price}",
                &[("session", "sample"), ("price", "100")],
                &[("level", "POC")],
            ),
        ));
        cal_other
            .sources
            .push((tpo_other.clone(), "TPO other: VAH 220".into()));
        cal_sample.add_sources_from(&cal_other);
        let mut cal_alert = sample_alert.clone();
        cal_alert.inputs = Some(Box::new(cal_sample.clone()));
        assert_eq!(expand(&cal_alert), "Fib Retracement 7: 0.5 / Midpoint");
        assert!(
            !cal_sample
                .sources
                .iter()
                .any(|(s, _)| *s == other_extra_source || *s == tpo_other)
        );
        let saved_tpo = cal_sample
            .sources
            .iter()
            .find(|(s, _)| *s == tpo_shared)
            .map(|(_, name)| serde_json::to_string(name).unwrap())
            .unwrap();
        assert_eq!(
            saved_tpo, r#""TPO sample: POC 100""#,
            "cross-symbol TPO name must not be overwritten"
        );
        assert!(
            cal_sample.studies.iter().any(|s| s.id == other_study.0)
                && cal_sample
                    .sources
                    .iter()
                    .any(|(s, _)| *s == other_study_source)
        );

        // Editing SAMPLE's Fibonacci drawing refreshes both `{{level}}` and `{{level_text}}` on
        // the chart holding SAMPLE even when the displayed label changes, while a deleted drawing
        // retains its saved label and level text.
        let mut edited = sample_alert.clone();
        for (visible, as_percent, value, text, expected) in [
            (
                [false, true, false],
                false,
                0.5_f32,
                "Single",
                "Fib Retracement 7 / Single",
            ),
            (
                [true, true, false],
                false,
                0.5_f32,
                "Multi",
                "Fib Retracement 7: 0.5 / Multi",
            ),
            (
                [true, true, false],
                true,
                0.5_f32,
                "Percent",
                "Fib Retracement 7: 50% / Percent",
            ),
            (
                [true, true, false],
                false,
                0.618_f32,
                "Golden",
                "Fib Retracement 7: 0.618 / Golden",
            ),
            (
                [true, true, false],
                false,
                0.618_f32,
                "",
                "Fib Retracement 7: 0.618 / ",
            ),
            (
                [true, true, false],
                false,
                0.618_f32,
                "Kept",
                "Fib Retracement 7: 0.618 / Kept",
            ),
        ] {
            let config = chart.drawings_mut().drawings[0]
                .fib_config
                .as_mut()
                .unwrap();
            config.levels_as_percent = as_percent;
            for (lvl, shown) in config.levels.iter_mut().zip(visible) {
                lvl.visible = shown;
            }
            config.levels[1].value = value;
            config.levels[1].text = text.to_owned();
            chart.prepare_alert(&mut edited);
            assert_eq!(expand(&edited), expected);
        }
        chart.drawings_mut().drawings.clear();
        chart.prepare_alert(&mut edited);
        assert_eq!(expand(&edited), "Fib Retracement 7: 0.618 / Kept");

        // Saving through AlertsPanel on the same symbol refreshes changed labels and texts too.
        #[cfg(feature = "ui")]
        {
            let mut fib = Drawing::new(7, DrawingToolType::FibonacciRetracement);
            fib.chart_points = vec![ChartPoint::new(0.0, 100.0), ChartPoint::new(3.0, 200.0)];
            fib.completed = true;
            fib.fib_config = Some(FibonacciConfig {
                levels: vec![level(0.0, ""), level(0.786, "Panel"), level(1.0, "Top")],
                levels_as_percent: true,
                ..FibonacciConfig::legacy()
            });
            chart.drawings_mut().drawings.push(fib);
            let mut same_edited = sample_alert.clone();
            same_edited.name = "Same symbol panel edit".into();
            let saved = save_via_panel("SAMPLE", chart.alert_inputs(), same_edited);
            assert_eq!(expand(&saved), "Fib Retracement 7: 78.6% / Panel");
        }
    }

    /// An anchored VWAP offers its line and the lines of its enabled bands as the values painted
    /// at a bar, from the bar its saved anchor time names.
    #[test]
    fn anchored_vwap_sources_follow_the_painted_lines_from_the_saved_anchor() {
        let time = |minute: i64| DateTime::from_timestamp(minute * 60, 0).unwrap();
        let flat =
            |minute, close, volume| Bar::new(time(minute), close, close, close, close, volume);
        let bars: Vec<_> = [(100.0, 1.0), (104.0, 2.0), (102.0, 3.0), (108.0, 4.0)]
            .into_iter()
            .zip(0..)
            .map(|((close, volume), minute)| flat(minute, close, volume))
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars.clone()));
        chart.set_symbol("SAMPLE");
        let mut vwap = Drawing::new(8, DrawingToolType::AnchoredVWAP);
        vwap.chart_points = vec![ChartPoint::new(1.0, 0.0)];
        vwap.completed = true;
        chart.drawings_mut().drawings.push(vwap);
        let source = |level| {
            AlertSource::Drawing(if level == 0 {
                "8".into()
            } else {
                format!("8#{level}")
            })
        };
        // The typical price of a flat bar is its close. From the anchor, bar 3 weighs closes
        // 104, 102 and 108 by volumes 2, 3 and 4: 946 / 9, with a weighted variance of
        // 99500 / 9 - (946 / 9)^2 = 584 / 81. The default first band lies one deviation away.
        let (mean, sigma) = (946.0 / 9.0, 584.0_f64.sqrt() / 9.0);
        for (level, bar, expected) in [
            (0, 3, Some(mean)),
            (1, 3, Some(mean + sigma)),
            (2, 3, Some(mean - sigma)),
            (0, 2, Some(514.0 / 5.0)),
            (0, 0, None),
            (3, 3, None),
        ] {
            let got = chart.alert_value(&source(level), bar);
            assert!(
                got.zip(expected)
                    .map_or(got == expected, |(got, want)| (got - want).abs() < 1e-9),
                "level {level} at bar {bar}: {got:?} != {expected:?}"
            );
        }
        let offered: Vec<_> = chart.alert_sources().into_iter().map(|(s, _)| s).collect();
        assert_eq!(offered, [source(0), source(1), source(2)]);
        #[cfg(feature = "ui")]
        {
            let mut menu = crate::ui::context_menu::drawing::DrawingContextMenu::new();
            menu.open_on(&egui::Context::default(), &chart, egui::Pos2::ZERO, 8);
            assert_eq!(
                menu.alert.unwrap().condition,
                crate::model::AlertCondition::Compare {
                    other: source(0),
                    comparison: crate::model::AlertComparison::Crossing
                }
            );
        }
        // Saved by time and restored on a series that gained an older bar, it still starts at
        // the bar of 104.
        let stored =
            crate::drawings::persistence::drawing_to_stored(&chart.drawings().drawings[0], |i| {
                (i * 60_000.0) as i64
            });
        let restored = crate::drawings::persistence::stored_to_drawing(
            &stored,
            |t| t as f32 / 60_000.0 + 1.0,
            9,
        );
        let mut longer = vec![flat(-1, 50.0, 10.0)];
        longer.extend(bars);
        let levels =
            restored.alert_levels_with_bars(4.0, crate::scales::PriceScaleMode::Normal, &longer);
        assert!((levels[0].2 - mean).abs() < 1e-9, "{levels:?}");
    }

    /// A chart in market replay lends no recorded bars to alerts, as in candle replay, and lends
    /// its live bars again after the exit.
    #[cfg(feature = "alert-engine")]
    #[test]
    fn market_replay_lends_no_alert_data() {
        use crate::data::{MarketEvent, ReplayDriver, ReplayEvent};
        use crate::model::{Instrument, Tick, Timeframe};
        use std::sync::Arc;
        let minute = |m: i64| DateTime::from_timestamp(60 * m, 0).unwrap();
        let driver = || {
            let events = (0..3)
                .map(|m| {
                    ReplayEvent::new(
                        "A",
                        minute(m),
                        m as u64,
                        MarketEvent::Trade(Tick::new(minute(m), 10.0, 1.0, None)),
                    )
                })
                .collect();
            Arc::new(
                ReplayDriver::new(events, vec![Instrument::new("A").with_tick_size(1.0)]).unwrap(),
            )
        };
        let live = driver();
        live.seek(minute(2));
        let mut chart = crate::widget::ChartBuilder::new()
            .with_feed(live)
            .with_symbol("A")
            .with_timeframe(Timeframe::Min1)
            .build();
        let ctx = egui::Context::default();
        let lent = |chart: &mut Chart| {
            for _ in 0..4 {
                chart.pump(&ctx);
            }
            chart.alert_data().map(|data| data.bars.len())
        };
        assert_eq!(lent(&mut chart), Some(3), "live");
        let replay = driver();
        replay.set_speed(0.0).unwrap();
        replay.seek(minute(1));
        chart.set_market_replay(Some(replay));
        assert_eq!(lent(&mut chart), None, "market replay");
        assert_eq!(chart.bars(SeriesId::MAIN).len(), 2);
        chart.set_market_replay(None);
        assert_eq!(lent(&mut chart), Some(3), "after the exit");
    }

    fn alert_level_fixture() -> (Chart, SeriesId) {
        use crate::studies::{CustomIndicator, IndicatorValue};
        let bars = (0..100)
            .map(|i| {
                let t = Utc
                    .timestamp_opt(1_700_000_000 + i as i64 * 86_400, 0)
                    .unwrap();
                let volume = if i % 2 == 0 { 1_000_000.0 } else { 2_000_000.0 };
                Bar::new(t, 95.0, 110.0, 90.0, 105.0, volume)
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        chart.config_mut().show_volume = true;
        let study = CustomIndicator::new("Index", |bars| {
            (0..bars.len())
                .map(|i| IndicatorValue::Single(i as f64))
                .collect()
        })
        .with_overlay(false);
        let sid = chart.add_indicator(Box::new(study));
        chart.sync_panes();
        (chart, sid)
    }

    fn run_alert_frame(
        ctx: &egui::Context,
        chart: &mut Chart,
        alert: &Alert,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (Vec<egui::Shape>, Option<Alert>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(800.0, 600.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut changed = None;
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                chart.show(ui);
                changed = chart.show_alert_levels(ui, [alert], Color32::GOLD, true, false, |p| {
                    format!("{p:.1} P")
                });
            });
        });
        fn flatten(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
                shape => out.push(shape),
            }
        }
        let mut shapes = Vec::new();
        for clipped in std::mem::take(&mut output.shapes) {
            flatten(clipped.shape, &mut shapes);
        }
        output.drop_without_applying_deltas();
        (shapes, changed)
    }

    fn gold_markers(shapes: &[egui::Shape]) -> Vec<egui::Pos2> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Circle(circle)
                    if circle.radius == 6.0 && circle.fill == Color32::GOLD =>
                {
                    Some(circle.center)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn alert_levels_draw_in_the_pane_of_their_source() {
        use crate::model::{AlertCondition, AlertId};
        use crate::studies::{
            AutoKeyLevels, BollingerBars, KnoxvilleDivergence, Performance, Seasonality,
        };
        enum Case {
            Price,
            VolumeBand,
            StudyPane,
            VolumePane,
            HiddenStudy,
            CollapsedStudy,
            UnknownStudy,
            HiddenVolume,
            SeasonalityExpected,
            SeasonalityCollapsed,
            HiddenSeasonalityOutput,
            HiddenPerformancePlot,
            UntickedStudyPlot,
            HiddenVolumePanePlots,
            ReadoutOnlyOutput,
            UnofferedOutput,
            AutoKeyLevelsHiddenPlot,
            AutoKeyLevelsVisiblePlot,
        }
        for (name, case) in [
            ("price", Case::Price),
            ("volume band", Case::VolumeBand),
            ("study pane", Case::StudyPane),
            ("volume pane", Case::VolumePane),
            ("hidden", Case::HiddenStudy),
            ("collapsed", Case::CollapsedStudy),
            ("unknown", Case::UnknownStudy),
            ("no volume", Case::HiddenVolume),
            ("seasonality expected", Case::SeasonalityExpected),
            ("seasonality collapsed", Case::SeasonalityCollapsed),
            ("hidden seasonality output", Case::HiddenSeasonalityOutput),
            ("hidden performance plot", Case::HiddenPerformancePlot),
            ("unticked study plot", Case::UntickedStudyPlot),
            ("hidden volume pane plots", Case::HiddenVolumePanePlots),
            ("readout only output", Case::ReadoutOnlyOutput),
            ("unoffered output", Case::UnofferedOutput),
            ("auto key levels hidden plot", Case::AutoKeyLevelsHiddenPlot),
            (
                "auto key levels visible plot",
                Case::AutoKeyLevelsVisiblePlot,
            ),
        ] {
            let ctx = egui::Context::default();
            let (mut chart, sid) = if matches!(
                case,
                Case::SeasonalityExpected
                    | Case::SeasonalityCollapsed
                    | Case::HiddenSeasonalityOutput
            ) {
                let bars = (0..100)
                    .map(|i| {
                        let t = Utc
                            .timestamp_opt(1_700_000_000 + i as i64 * 7 * 86_400, 0)
                            .unwrap();
                        Bar::new(t, 95.0, 110.0, 90.0, 105.0, 1_000_000.0)
                    })
                    .collect();
                let mut chart = Chart::new(BarData::from_bars(bars));
                chart.config_mut().show_volume = true;
                let seas = chart.add_indicator(Box::new(Seasonality::new()));
                chart.sync_panes();
                (chart, seas)
            } else {
                alert_level_fixture()
            };
            let extra_id = match case {
                Case::HiddenPerformancePlot => {
                    let id = chart.add_indicator(Box::new(Performance::new()));
                    chart.sync_panes();
                    Some(id)
                }
                Case::ReadoutOnlyOutput => {
                    let id = chart.add_indicator(Box::new(KnoxvilleDivergence::default()));
                    chart.sync_panes();
                    Some(id)
                }
                Case::UnofferedOutput => {
                    let id = chart.add_indicator(Box::new(BollingerBars::new()));
                    chart.sync_panes();
                    Some(id)
                }
                Case::AutoKeyLevelsHiddenPlot | Case::AutoKeyLevelsVisiblePlot => {
                    let id = chart.add_indicator(Box::new(AutoKeyLevels::new()));
                    chart.sync_panes();
                    Some(id)
                }
                _ => None,
            };
            let dummy = Alert::new("SYM", AlertCondition::Above(100.0));
            for i in 0..3 {
                run_alert_frame(&ctx, &mut chart, &dummy, i as f64 * 0.05, vec![]);
            }
            let vol_id = chart
                .indicators()
                .find(|(_, study)| study.is_volume())
                .expect("volume study")
                .0;
            let study_entry = chart
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| chart.study_ids.get(entry.indicator_idx) == Some(&sid))
                .expect("study pane")
                .clone();
            let study_mid = (study_entry.y_min + study_entry.y_max) / 2.0;

            let mut alert = match case {
                Case::Price => Alert::new("SYM", AlertCondition::Above(100.0)),
                Case::VolumeBand
                | Case::VolumePane
                | Case::HiddenVolume
                | Case::HiddenVolumePanePlots => {
                    let mut a = Alert::new("SYM", AlertCondition::Above(1_500_000.0));
                    a.source = AlertSource::Volume;
                    a
                }
                Case::StudyPane
                | Case::HiddenStudy
                | Case::CollapsedStudy
                | Case::UntickedStudyPlot => {
                    let mut a = Alert::new("SYM", AlertCondition::Above(study_mid));
                    a.source = AlertSource::Study {
                        id: sid.0.to_string(),
                        output: 0,
                    };
                    a
                }
                Case::UnknownStudy => {
                    let mut a = Alert::new("SYM", AlertCondition::Above(1.0));
                    a.source = AlertSource::Study {
                        id: "999".into(),
                        output: 0,
                    };
                    a
                }
                Case::SeasonalityExpected | Case::SeasonalityCollapsed => {
                    let mut a = Alert::new("SYM", AlertCondition::Above(105.0));
                    a.source = AlertSource::Study {
                        id: sid.0.to_string(),
                        output: 0,
                    };
                    a
                }
                Case::HiddenSeasonalityOutput => {
                    let mut a = Alert::new("SYM", AlertCondition::Above(105.0));
                    a.source = AlertSource::Study {
                        id: sid.0.to_string(),
                        output: 2,
                    };
                    a
                }
                Case::HiddenPerformancePlot => {
                    let id = extra_id.expect("performance");
                    let mut a = Alert::new("SYM", AlertCondition::Above(0.5));
                    a.source = AlertSource::Study {
                        id: id.0.to_string(),
                        output: 0,
                    };
                    a
                }
                Case::ReadoutOnlyOutput | Case::UnofferedOutput => {
                    let id = extra_id.expect("study");
                    let mut a = Alert::new("SYM", AlertCondition::Above(100.0));
                    a.source = AlertSource::Study {
                        id: id.0.to_string(),
                        output: 0,
                    };
                    a
                }
                Case::AutoKeyLevelsHiddenPlot | Case::AutoKeyLevelsVisiblePlot => {
                    let id = extra_id.expect("auto key levels");
                    let want = if matches!(case, Case::AutoKeyLevelsHiddenPlot) {
                        "dPOC"
                    } else {
                        "wPOC"
                    };
                    let output = chart
                        .indicators()
                        .find(|(cand, _)| *cand == id)
                        .expect("auto key levels indicator")
                        .1
                        .alert_outputs()
                        .into_iter()
                        .find(|(_, label)| label == want)
                        .expect("expected AutoKeyLevels output")
                        .0;
                    let mut a = Alert::new("SYM", AlertCondition::Above(100.0));
                    a.source = AlertSource::Study {
                        id: id.0.to_string(),
                        output,
                    };
                    a
                }
            };
            alert.id = Some(AlertId("saved".into()));

            match case {
                Case::VolumePane => {
                    let pane = chart.add_pane();
                    assert!(chart.move_series_to_pane(vol_id, pane));
                }
                Case::HiddenStudy => {
                    assert!(chart.set_series_visible(sid, false));
                }
                Case::CollapsedStudy | Case::SeasonalityCollapsed => {
                    let pane_id = chart.series_pane(sid).expect("study pane id");
                    chart
                        .pane_layout
                        .panes
                        .iter_mut()
                        .find(|pane| pane.id == pane_id)
                        .expect("study pane entry")
                        .collapsed = Some(true);
                }
                Case::HiddenVolume => {
                    assert!(chart.set_series_visible(vol_id, false));
                }
                Case::UntickedStudyPlot => {
                    let study = chart.indicator_mut(sid).expect("study");
                    let mut settings = study.settings();
                    settings.plots[0].visible = false;
                    study.apply_settings(&[], settings).unwrap();
                }
                Case::HiddenVolumePanePlots => {
                    let pane = chart.add_pane();
                    assert!(chart.move_series_to_pane(vol_id, pane));
                    let study = chart.indicator_mut(vol_id).expect("volume");
                    let mut settings = study.settings();
                    for plot in &mut settings.plots {
                        plot.visible = false;
                    }
                    study.apply_settings(&[], settings).unwrap();
                }
                Case::AutoKeyLevelsHiddenPlot | Case::AutoKeyLevelsVisiblePlot => {
                    let id = extra_id.expect("auto key levels");
                    let study = chart.indicator_mut(id).expect("auto key levels");
                    let mut settings = study.settings();
                    settings.plots[0].visible = false;
                    study.apply_settings(&[], settings).unwrap();
                }
                _ => {}
            }

            let mut shapes = Vec::new();
            for i in 3..6 {
                shapes = run_alert_frame(&ctx, &mut chart, &alert, i as f64 * 0.05, vec![]).0;
            }
            let markers = gold_markers(&shapes);
            let labels: Vec<_> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            let price_mapping = chart.get_chart_mapping();
            let price_rect = price_mapping.rect;

            match case {
                Case::Price => {
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    let want =
                        egui::pos2(price_rect.right() - 12.0, price_mapping.price_to_y(100.0));
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(
                        labels.iter().any(|text| text == "Alert  100.0 P"),
                        "{name}: {labels:?}"
                    );
                }
                Case::VolumeBand => {
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    // Range [0, 2_000_000]: 1_500_000 sits at 75% up the volume band.
                    let baseline = price_rect.bottom() - 12.0;
                    let band = 0.12 * (baseline - price_rect.top());
                    let want = egui::pos2(price_rect.right() - 12.0, baseline - 0.75 * band);
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(
                        labels.iter().any(|text| text == "Alert  1.50M"),
                        "{name}: {labels:?}"
                    );
                }
                Case::StudyPane => {
                    let entry = chart
                        .get_rendered_indicator_panes()
                        .iter()
                        .find(|entry| chart.study_ids.get(entry.indicator_idx) == Some(&sid))
                        .expect("study pane");
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    let want = egui::pos2(
                        entry.chart_rect.right() - 12.0,
                        entry.mapping.price_to_y(study_mid),
                    );
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(entry.chart_rect.contains(markers[0]), "{name}");
                    assert!(!price_rect.contains(markers[0]), "{name}");
                    let expected_label = format!("Alert  {study_mid:.2}");
                    assert!(
                        labels.contains(&expected_label),
                        "{name}: missing {expected_label} in {labels:?}"
                    );
                }
                Case::VolumePane => {
                    let entry = chart
                        .get_rendered_indicator_panes()
                        .iter()
                        .find(|entry| chart.study_ids.get(entry.indicator_idx) == Some(&vol_id))
                        .expect("volume pane");
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    let want = egui::pos2(
                        entry.chart_rect.right() - 12.0,
                        entry.mapping.price_to_y(1_500_000.0),
                    );
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(entry.chart_rect.contains(markers[0]), "{name}");
                    assert!(!price_rect.contains(markers[0]), "{name}");
                    assert!(
                        labels.iter().any(|text| text == "Alert  1.50M"),
                        "{name}: {labels:?}"
                    );
                }
                Case::SeasonalityExpected | Case::SeasonalityCollapsed => {
                    let entry = chart
                        .get_rendered_indicator_panes()
                        .iter()
                        .find(|entry| chart.study_ids.get(entry.indicator_idx) == Some(&sid))
                        .expect("seasonality table pane");
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    let want =
                        egui::pos2(price_rect.right() - 12.0, price_mapping.price_to_y(105.0));
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(price_rect.contains(markers[0]), "{name}");
                    assert!(!entry.chart_rect.contains(markers[0]), "{name}");
                }
                Case::AutoKeyLevelsVisiblePlot => {
                    assert_eq!(markers.len(), 1, "{name}: {markers:?}");
                    let want =
                        egui::pos2(price_rect.right() - 12.0, price_mapping.price_to_y(100.0));
                    assert!(
                        (markers[0] - want).length() < 1e-3,
                        "{name}: got {:?}, want {want:?}",
                        markers[0]
                    );
                    assert!(price_rect.contains(markers[0]), "{name}");
                }
                Case::HiddenStudy
                | Case::CollapsedStudy
                | Case::UnknownStudy
                | Case::HiddenVolume
                | Case::HiddenSeasonalityOutput
                | Case::HiddenPerformancePlot
                | Case::UntickedStudyPlot
                | Case::HiddenVolumePanePlots
                | Case::ReadoutOnlyOutput
                | Case::UnofferedOutput
                | Case::AutoKeyLevelsHiddenPlot => {
                    assert!(markers.is_empty(), "{name}: {markers:?}");
                }
            }
        }
    }

    #[test]
    fn a_level_drag_saves_once_on_the_tick_or_the_label() {
        use crate::model::{AlertCondition, AlertId, Instrument};
        for price in [false, true] {
            let ctx = egui::Context::default();
            let (mut chart, sid) = alert_level_fixture();
            // Prices move in 0.01 below 100 and in 0.25 from there.
            chart.set_instrument(price.then(|| {
                Instrument::new("SYM")
                    .with_tick_size(0.01)
                    .with_tick_tier(100.0, 0.25)
            }));
            let dummy = Alert::new("SYM", AlertCondition::Above(100.0));
            for i in 0..3 {
                run_alert_frame(&ctx, &mut chart, &dummy, i as f64 * 0.05, vec![]);
            }
            let entry = chart
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| chart.study_ids.get(entry.indicator_idx) == Some(&sid))
                .expect("study pane")
                .clone();
            let (source, mapping, start_val) = if price {
                (AlertSource::Price, chart.get_chart_mapping(), 100.0)
            } else {
                let source = AlertSource::Study {
                    id: sid.0.to_string(),
                    output: 0,
                };
                (source, entry.mapping, (entry.y_min + entry.y_max) / 2.0)
            };
            let mut alert = Alert::new("SYM", AlertCondition::Above(start_val));
            alert.id = Some(AlertId("drag".into()));
            alert.source = source;
            alert.extend_line = false;

            let (shapes, _) = run_alert_frame(&ctx, &mut chart, &alert, 0.2, vec![]);
            let markers = gold_markers(&shapes);
            assert_eq!(markers.len(), 1, "{markers:?}");
            let start = markers[0];
            // The price ends between two steps of 0.25, the study 20 points down.
            let end = if price {
                egui::pos2(start.x, mapping.price_to_y(101.4))
            } else {
                start + egui::vec2(0.0, 20.0)
            };
            let raw = mapping.y_to_price(end.y);
            // The study's labels show two decimals.
            let expected = if price {
                101.5
            } else {
                (raw * 100.0).round() / 100.0
            };
            assert_ne!(
                raw, expected,
                "price {price}: the drag must end off the step"
            );
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let steps = [
                vec![egui::Event::PointerMoved(start)],
                vec![button(start, true)],
                vec![egui::Event::PointerMoved(end)],
                vec![button(end, false)],
                vec![],
            ];
            let mut saved = Vec::new();
            for (step, events) in steps.into_iter().enumerate() {
                if let (_, Some(updated)) =
                    run_alert_frame(&ctx, &mut chart, &alert, 0.25 + step as f64 * 0.05, events)
                {
                    saved.push(updated);
                }
            }
            assert_eq!(
                saved.len(),
                1,
                "price {price}: drag must save once: {saved:?}"
            );
            assert_eq!(
                saved[0].condition,
                AlertCondition::Above(expected),
                "price {price}, from {start_val} to {raw}"
            );
        }
    }

    #[test]
    fn study_alert_levels_match_study_identity_across_charts_and_restores() {
        use crate::model::{AlertCondition, AlertId, AlertInputs, AlertStudy, StudySource};
        use crate::studies::{Envelopes, RSI, RankCorrelationIndex, SMA, Stochastic};

        let make_chart = || {
            let bars = (0..100)
                .map(|i| {
                    let t = Utc
                        .timestamp_opt(1_700_000_000 + i as i64 * 86_400, 0)
                        .unwrap();
                    let wave = [97.0, 99.0, 101.0, 103.0, 101.0, 99.0][i % 6];
                    Bar::new(t, wave - 0.5, wave + 2.0, wave - 2.0, wave, 1_000_000.0)
                })
                .collect();
            let mut chart = Chart::new(BarData::from_bars(bars));
            chart.set_symbol("SYM");
            chart.config_mut().show_volume = false;
            chart
        };
        let render = |chart: &mut Chart, alert: &Alert| {
            let ctx = egui::Context::default();
            let mut shapes = Vec::new();
            for i in 0..3 {
                shapes = run_alert_frame(&ctx, chart, alert, i as f64 * 0.05, vec![]).0;
            }
            gold_markers(&shapes)
        };

        // (a) Chart 0 has RSI at SeriesId(1); Chart 1 has Stochastic at the same SeriesId(1).
        let mut chart0 = make_chart();
        let rsi_id = chart0.add_indicator(Box::new(RSI::new(14)));
        chart0.sync_panes();
        let mut alert = Alert::new("SYM", AlertCondition::Above(50.0));
        alert.source = AlertSource::Study {
            id: rsi_id.0.to_string(),
            output: 0,
        };
        chart0.prepare_alert(&mut alert);
        alert.id = Some(AlertId("rsi".into()));

        let markers0 = render(&mut chart0, &alert);
        assert_eq!(markers0.len(), 1, "source chart RSI pane: {markers0:?}");

        let mut chart1 = make_chart();
        let stoch_id = chart1.add_indicator(Box::new(Stochastic::default()));
        assert_eq!(
            stoch_id, rsi_id,
            "both charts must assign the same SeriesId"
        );
        chart1.sync_panes();
        let markers1 = render(&mut chart1, &alert);
        assert!(
            markers1.is_empty(),
            "RSI alert must not draw on Stochastic pane at same SeriesId: {markers1:?}"
        );

        // Same study name with different inputs at the same SeriesId must not match either.
        let mut diff_inputs = make_chart();
        let rsi7_id = diff_inputs.add_indicator(Box::new(RSI::new(7)));
        assert_eq!(rsi7_id, rsi_id);
        diff_inputs.sync_panes();
        assert!(
            render(&mut diff_inputs, &alert).is_empty(),
            "RSI(14) alert must not match RSI(7) at same SeriesId"
        );

        // Bare SeriesId lookup stays working when alert.inputs is absent.
        let mut bare = Alert::new("SYM", AlertCondition::Above(50.0));
        bare.id = Some(AlertId("bare".into()));
        bare.source = AlertSource::Study {
            id: stoch_id.0.to_string(),
            output: 0,
        };
        assert_eq!(
            render(&mut chart1, &bare).len(),
            1,
            "bare SeriesId without AlertStudy must still draw"
        );

        // (b) Gap in SeriesId numbering: add and remove a study before adding RSI.
        let mut gapped = make_chart();
        let temp = gapped.add_indicator(Box::new(SMA::new(5)));
        assert!(gapped.remove_series(temp));
        let gapped_rsi = gapped.add_indicator(Box::new(RSI::new(14)));
        assert_ne!(gapped_rsi, rsi_id);
        gapped.sync_panes();
        let mut gapped_alert = Alert::new("SYM", AlertCondition::Above(50.0));
        gapped_alert.source = AlertSource::Study {
            id: gapped_rsi.0.to_string(),
            output: 0,
        };
        gapped.prepare_alert(&mut gapped_alert);
        gapped_alert.id = Some(AlertId("gapped-rsi".into()));

        // Second layout chart where RSI has a different SeriesId (no restored_studies).
        let mut layout_other = make_chart();
        let other_rsi = layout_other.add_indicator(Box::new(RSI::new(14)));
        assert_ne!(other_rsi, gapped_rsi);
        layout_other.sync_panes();
        let other_markers = render(&mut layout_other, &gapped_alert);
        assert_eq!(
            other_markers.len(),
            1,
            "copied/second chart with different SeriesId must draw RSI alert: {other_markers:?}"
        );
        let other_entry = layout_other
            .get_rendered_indicator_panes()
            .iter()
            .find(|entry| layout_other.study_ids.get(entry.indicator_idx) == Some(&other_rsi))
            .expect("other chart RSI pane");
        assert!(other_entry.chart_rect.contains(other_markers[0]));

        // Ambiguous fallback: two identical RSI(14) studies at different SeriesIds must draw none.
        let mut ambiguous = make_chart();
        let first_rsi = ambiguous.add_indicator(Box::new(RSI::new(14)));
        let second_rsi = ambiguous.add_indicator(Box::new(RSI::new(14)));
        assert_ne!(first_rsi, gapped_rsi);
        assert_ne!(second_rsi, gapped_rsi);
        ambiguous.sync_panes();
        let mut high_id_alert = gapped_alert.clone();
        high_id_alert.source = AlertSource::Study {
            id: "99".into(),
            output: 0,
        };
        if let Some(inputs) = high_id_alert.inputs.as_deref_mut() {
            for s in &mut inputs.studies {
                if s.id == gapped_rsi.0 {
                    s.id = 99;
                }
            }
        }
        assert!(
            render(&mut ambiguous, &high_id_alert).is_empty(),
            "ambiguous fallback with multiple matching studies must draw nothing"
        );

        // Restoring a snapshot assigns RSI a new SeriesId via restored_studies.
        #[cfg(feature = "ui")]
        {
            let snapshot = gapped.snapshot().expect("snapshot");
            let mut restored = make_chart();
            restored.add_indicator(Box::new(SMA::new(5)));
            restored.restore(&snapshot).expect("restore");
            let restored_rsi = restored
                .restored_series_id(gapped_rsi.0)
                .expect("restored id");
            assert_ne!(restored_rsi, gapped_rsi);
            let restored_markers = render(&mut restored, &gapped_alert);
            assert_eq!(
                restored_markers.len(),
                1,
                "restored chart must draw RSI alert after SeriesId renumbering: {restored_markers:?}"
            );
            let restored_entry = restored
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| restored.study_ids.get(entry.indicator_idx) == Some(&restored_rsi))
                .expect("restored RSI pane");
            assert!(restored_entry.chart_rect.contains(restored_markers[0]));

            // Two identical RSI(14) panes shifted by restore still route through restored_studies
            // to the original pane rather than the colliding numeric id.
            let mut two_rsi = make_chart();
            let rsi_a = two_rsi.add_indicator(Box::new(RSI::new(14)));
            let rsi_b = two_rsi.add_indicator(Box::new(RSI::new(14)));
            two_rsi.sync_panes();
            let mut alert_b = Alert::new("SYM", AlertCondition::Above(50.0));
            alert_b.source = AlertSource::Study {
                id: rsi_b.0.to_string(),
                output: 0,
            };
            two_rsi.prepare_alert(&mut alert_b);
            alert_b.id = Some(AlertId("rsi-b".into()));
            let two_snap = two_rsi.snapshot().expect("snapshot two rsi");
            let mut shifted = make_chart();
            shifted.restore(&two_snap).expect("restore two rsi");
            let shifted_a = shifted.restored_series_id(rsi_a.0).expect("shifted a");
            let shifted_b = shifted.restored_series_id(rsi_b.0).expect("shifted b");
            assert_eq!(
                shifted_a, rsi_b,
                "restored first RSI must collide with second's old id"
            );
            assert_ne!(shifted_b, rsi_b);
            let shifted_markers = render(&mut shifted, &alert_b);
            assert_eq!(
                shifted_markers.len(),
                1,
                "shifted RSI b: {shifted_markers:?}"
            );
            let entry_a = shifted
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| shifted.study_ids.get(entry.indicator_idx) == Some(&shifted_a))
                .expect("shifted RSI a pane")
                .clone();
            let entry_b = shifted
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| shifted.study_ids.get(entry.indicator_idx) == Some(&shifted_b))
                .expect("shifted RSI b pane")
                .clone();
            assert!(
                entry_b.chart_rect.contains(shifted_markers[0]),
                "alert for second RSI must draw in second restored pane, not colliding first pane"
            );
            assert!(
                !entry_a.chart_rect.contains(shifted_markers[0]),
                "alert for second RSI must not draw in first restored pane"
            );

            // A new alert prepared after the restore for the first restored RSI must resolve to
            // its own pane rather than being remapped onto the second restored RSI.
            let mut post_restore_a = Alert::new("SYM", AlertCondition::Above(50.0));
            post_restore_a.source = AlertSource::Study {
                id: shifted_a.0.to_string(),
                output: 0,
            };
            shifted.prepare_alert(&mut post_restore_a);
            post_restore_a.id = Some(AlertId("post-restore-rsi-a".into()));
            let post_markers = render(&mut shifted, &post_restore_a);
            assert_eq!(
                post_markers.len(),
                1,
                "post-restore alert for first RSI: {post_markers:?}"
            );
            let entry_a = shifted
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| shifted.study_ids.get(entry.indicator_idx) == Some(&shifted_a))
                .expect("shifted RSI a pane")
                .clone();
            let entry_b = shifted
                .get_rendered_indicator_panes()
                .iter()
                .find(|entry| shifted.study_ids.get(entry.indicator_idx) == Some(&shifted_b))
                .expect("shifted RSI b pane")
                .clone();
            assert!(
                entry_a.chart_rect.contains(post_markers[0]),
                "post-restore alert for first RSI must draw in first restored pane"
            );
            assert!(
                !entry_b.chart_rect.contains(post_markers[0]),
                "post-restore alert for first RSI must not draw in second restored pane"
            );
        }

        // Renamed and upgraded saved studies (RankCorr -> RCI, MA Channel -> Envelopes).
        let mut upgraded_chart = make_chart();
        let rci_id = upgraded_chart.add_indicator(Box::new(RankCorrelationIndex::new(14)));
        let env_id = upgraded_chart.add_indicator(Box::new(Envelopes::default()));
        upgraded_chart.sync_panes();

        let mut rci_alert = Alert::new("SYM", AlertCondition::Above(0.0));
        rci_alert.id = Some(AlertId("rci".into()));
        rci_alert.source = AlertSource::Study {
            id: "77".into(),
            output: 0,
        };
        let mut rci_inputs = AlertInputs::default();
        rci_inputs.studies.push(AlertStudy::new(
            77,
            "RankCorr",
            vec![("period".into(), InputValue::Length(14))],
        ));
        rci_alert.inputs = Some(Box::new(rci_inputs));
        let rci_markers = render(&mut upgraded_chart, &rci_alert);
        assert_eq!(
            rci_markers.len(),
            1,
            "renamed RankCorr alert must match RCI: {rci_markers:?}"
        );
        let rci_entry = upgraded_chart
            .get_rendered_indicator_panes()
            .iter()
            .find(|entry| upgraded_chart.study_ids.get(entry.indicator_idx) == Some(&rci_id))
            .expect("RCI pane");
        assert!(rci_entry.chart_rect.contains(rci_markers[0]));

        let mut env_alert = Alert::new("SYM", AlertCondition::Above(100.0));
        env_alert.id = Some(AlertId("env".into()));
        env_alert.source = AlertSource::Study {
            id: "88".into(),
            output: 0,
        };
        let mut env_inputs = AlertInputs::default();
        env_inputs.studies.push(AlertStudy::new(
            88,
            "MA Channel",
            vec![
                ("period".into(), InputValue::Length(20)),
                ("offset_percent".into(), InputValue::Number(10.0)),
            ],
        ));
        env_alert.inputs = Some(Box::new(env_inputs));
        let env_markers = render(&mut upgraded_chart, &env_alert);
        assert_eq!(
            env_markers.len(),
            1,
            "upgraded MA Channel alert must match Envelopes ({env_id:?}): {env_markers:?}"
        );

        // Chained study-on-study alerts must resolve the parent study by identity rather than raw
        // SeriesId: reject a same-id SMA on Stochastic, and match an SMA on RSI whose parent and
        // child ids differ without restored_studies.
        let mut chained_src = make_chart();
        let src_rsi = chained_src.add_indicator(Box::new(RSI::new(14)));
        let src_sma = chained_src.add_indicator(Box::new(SMA::new(9)));
        chained_src
            .set_indicator_source(
                src_sma,
                StudySource::Study {
                    id: src_rsi.0,
                    plot: 0,
                },
            )
            .unwrap();
        assert!(chained_src.move_indicator_to_pane(src_sma, src_rsi));
        chained_src.sync_panes();

        let mut chained_alert = Alert::new("SYM", AlertCondition::Above(50.0));
        chained_alert.source = AlertSource::Study {
            id: src_sma.0.to_string(),
            output: 0,
        };
        chained_src.prepare_alert(&mut chained_alert);
        chained_alert.id = Some(AlertId("sma-on-rsi".into()));
        let src_markers = render(&mut chained_src, &chained_alert);
        assert_eq!(
            src_markers.len(),
            1,
            "source chart SMA(RSI) must draw: {src_markers:?}"
        );

        let mut chained_stoch = make_chart();
        let stoch_parent = chained_stoch.add_indicator(Box::new(Stochastic::default()));
        let stoch_sma = chained_stoch.add_indicator(Box::new(SMA::new(9)));
        assert_eq!(stoch_parent, src_rsi);
        assert_eq!(stoch_sma, src_sma);
        chained_stoch
            .set_indicator_source(
                stoch_sma,
                StudySource::Study {
                    id: stoch_parent.0,
                    plot: 0,
                },
            )
            .unwrap();
        assert!(chained_stoch.move_indicator_to_pane(stoch_sma, stoch_parent));
        chained_stoch.sync_panes();
        let stoch_markers = render(&mut chained_stoch, &chained_alert);
        assert!(
            stoch_markers.is_empty(),
            "SMA(RSI) alert must not draw on SMA(Stochastic) at same SeriesIds: {stoch_markers:?}"
        );

        let mut chained_gapped = make_chart();
        let temp = chained_gapped.add_indicator(Box::new(SMA::new(5)));
        assert!(chained_gapped.remove_series(temp));
        let gapped_rsi = chained_gapped.add_indicator(Box::new(RSI::new(14)));
        let gapped_sma = chained_gapped.add_indicator(Box::new(SMA::new(9)));
        assert_ne!(gapped_rsi, src_rsi);
        assert_ne!(gapped_sma, src_sma);
        chained_gapped
            .set_indicator_source(
                gapped_sma,
                StudySource::Study {
                    id: gapped_rsi.0,
                    plot: 0,
                },
            )
            .unwrap();
        assert!(chained_gapped.move_indicator_to_pane(gapped_sma, gapped_rsi));
        chained_gapped.sync_panes();

        let mut gapped_chained_alert = Alert::new("SYM", AlertCondition::Above(50.0));
        gapped_chained_alert.source = AlertSource::Study {
            id: gapped_sma.0.to_string(),
            output: 0,
        };
        chained_gapped.prepare_alert(&mut gapped_chained_alert);
        gapped_chained_alert.id = Some(AlertId("gapped-sma-on-rsi".into()));

        assert!(chained_src.restored_studies.is_empty());
        let shifted_chained_markers = render(&mut chained_src, &gapped_chained_alert);
        assert_eq!(
            shifted_chained_markers.len(),
            1,
            "SMA(RSI) alert must draw when parent and child SeriesIds differ without restored_studies: {shifted_chained_markers:?}"
        );
        let src_sma_entry = chained_src
            .get_rendered_indicator_panes()
            .iter()
            .find(|entry| chained_src.study_ids.get(entry.indicator_idx) == Some(&src_sma))
            .expect("source chart SMA(RSI) pane");
        assert!(
            src_sma_entry
                .chart_rect
                .contains(shifted_chained_markers[0])
        );

        // Malformed cyclic study sources in alert inputs must terminate cleanly and draw nothing.
        let mut cyclic_alert = Alert::new("SYM", AlertCondition::Above(50.0));
        cyclic_alert.id = Some(AlertId("cyclic".into()));
        cyclic_alert.source = AlertSource::Study {
            id: src_sma.0.to_string(),
            output: 0,
        };
        let mut cyclic_inputs = AlertInputs::default();
        cyclic_inputs.studies.push(AlertStudy::new(
            src_sma.0,
            "SMA",
            vec![
                ("period".into(), InputValue::Length(9)),
                (
                    "source".into(),
                    InputValue::Source(StudySource::Study {
                        id: src_rsi.0,
                        plot: 0,
                    }),
                ),
            ],
        ));
        cyclic_inputs.studies.push(AlertStudy::new(
            src_rsi.0,
            "SMA",
            vec![
                ("period".into(), InputValue::Length(9)),
                (
                    "source".into(),
                    InputValue::Source(StudySource::Study {
                        id: src_sma.0,
                        plot: 0,
                    }),
                ),
            ],
        ));
        cyclic_alert.inputs = Some(Box::new(cyclic_inputs));
        assert!(
            render(&mut chained_src, &cyclic_alert).is_empty(),
            "malformed cyclic study alert inputs must draw nothing"
        );
    }
}
