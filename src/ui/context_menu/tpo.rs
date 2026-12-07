//! Merge, split and reset displayed TPO profiles through composite ranges and split instants.

use super::{ContextMenuAction, MenuEntry, MenuItem};
use crate::model::{BarClock, ChartType, ChartTypeParams, TPOConfig};
use crate::studies::TimePriceOpportunity;
use crate::widget::{Chart, SeriesId};
use chrono::{DateTime, Utc};
use egui::Pos2;
use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy, PartialEq)]
enum TpoOwner {
    /// Profile edits of the main TPO series.
    ChartType,
    /// Profile edits stored on a TPO study.
    Study(SeriesId),
}

#[derive(Debug)]
pub(super) struct TpoMenu {
    owner: TpoOwner,
    config: TPOConfig,
    params: ChartTypeParams,
    clock: BarClock,
    symbol: String,
    /// Merged range and whether it needs a composite; joining two plain parts of one session
    /// only removes their split.
    previous: Option<(RangeInclusive<DateTime<Utc>>, bool)>,
    next: Option<(RangeInclusive<DateTime<Utc>>, bool)>,
    /// Merges and splits after dividing at a selected period after the profile's first.
    #[allow(clippy::type_complexity)]
    split: Option<(Vec<RangeInclusive<DateTime<Utc>>>, Vec<DateTime<Utc>>)>,
}

impl TpoMenu {
    pub(super) fn open(chart: &Chart, pos: Pos2) -> Option<Self> {
        let params = chart.chart_type_params().clone();
        let (start, end) = chart.state().visible_range();
        let tick = chart.instrument().and_then(|i| i.tick_size);
        let mapping = chart.get_chart_mapping();
        let hit = |config: &TPOConfig| {
            let source = chart.tpo_bars(config);
            let profile = crate::chart::rendering::candles::tpo::profile_at(
                source.bars,
                source.visible(start..end),
                chart.tpo_revision(),
                &source.config,
                tick,
                &source.clock,
                &mapping,
                |i| source.chart_position(i),
                pos,
            )?;
            Some((source.clock, source.config, profile))
        };
        let (owner, (clock, config, (open, period))) =
            if chart.chart_type() == ChartType::TimePriceOpportunity {
                if !chart.is_main_series_visible() {
                    return None;
                }
                let config = params.tpo_config(tick);
                (TpoOwner::ChartType, hit(&config)?)
            } else {
                if chart.chart_type().is_time_independent()
                    || chart.chart_type() == ChartType::SessionVolumeProfile
                    || chart.indicators_hidden()
                {
                    return None;
                }
                chart
                    .indicators()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .find_map(|(id, study)| {
                        if !chart.is_series_visible(id) || !chart.indicator_user_edit_enabled(id) {
                            return None;
                        }
                        let config = study.tpo()?;
                        Some((TpoOwner::Study(id), hit(config)?))
                    })?
            };
        let source = chart.tpo_bars(&config);
        let bars = source.bars;
        let multi_shared = matches!(&config.session, crate::model::ProfileSession::Custom(custom)
            if custom.overlap == crate::model::SessionOverlap::InBoth && custom.sessions.len() > 1);
        if multi_shared
            && crate::model::tpo::shared_profile_bars(
                config
                    .custom_parts(bars, 0..bars.len(), clock.timeframe())
                    .iter()
                    .map(|part| &part.bars),
            )
        {
            return Some(Self {
                owner,
                config,
                params,
                clock,
                symbol: chart.symbol().to_owned(),
                previous: None,
                next: None,
                split: None,
            });
        }
        let mut planning = config.clone();
        planning.join_disjoint_custom_sessions = true;
        planning.resolve_custom_overlap(bars, clock.timeframe());
        let opened = config;
        let config = &planning;
        let composite = |time| config.composites.iter().position(|r| r.contains(&time));
        let sessions = clock.sessions();
        // Use the renderer's parts, including hours excluded by the study's session choice.
        let starts = |config: &TPOConfig| {
            crate::model::tpo::profile_parts(bars, &sessions, config, clock.timeframe())
                .into_iter()
                .filter_map(|part| {
                    part.bars
                        .clone()
                        .find(|&i| {
                            bars[i].high.is_finite()
                                && bars[i].low.is_finite()
                                && bars[i].high >= bars[i].low
                        })
                        .map(|i| (i, part.opens, part.date, part.bars))
                })
                .collect::<Vec<_>>()
        };
        let parts = starts(config);
        let opens: Vec<_> = parts
            .iter()
            .filter(|(_, opens, _, _)| *opens)
            .map(|&(i, _, _, _)| bars[i].time)
            .collect();
        let mut groups: Vec<RangeInclusive<DateTime<Utc>>> = Vec::new();
        let mut group_period = None;
        let mut part_groups = Vec::new();
        for &(i, _, date, _) in &parts {
            let time = bars[i].time;
            let period = date.map_or_else(
                || config.period_key(&sessions, time),
                |date| config.date_period_key(&sessions, date),
            );
            let previous = bars[..i]
                .iter()
                .rposition(|bar| bar.high.is_finite() && bar.low.is_finite() && bar.high >= bar.low)
                .map(|j| bars[j].time);
            match groups.last_mut() {
                Some(last)
                    if (composite(*last.start()).is_some()
                        && composite(*last.start()) == composite(time))
                        || (opens.binary_search(&time).is_ok()
                            && !crate::model::tpo::split_between(
                                &config.splits,
                                previous,
                                time,
                            )
                            && group_period.is_some()
                            && group_period == period) =>
                {
                    *last = *last.start()..=time;
                }
                _ => {
                    groups.push(time..=time);
                    group_period = period;
                }
            }
            part_groups.push(groups.len() - 1);
        }
        let selected = period.unwrap_or(open);
        let selected_bar = bars.partition_point(|bar| bar.time < selected);
        let at = parts
            .iter()
            .position(|(_, _, _, range)| range.contains(&selected_bar))
            .map(|part| part_groups[part])
            .or_else(|| groups.iter().position(|r| *r.start() == open))?;
        let open = *groups[at].start();
        let range = |i: usize| {
            let group = &groups[i];
            composite(*group.start())
                .map_or_else(|| group.clone(), |i| config.composites[i].clone())
        };
        let merge = |first: usize, second: usize| {
            let composite_kept = composite(*groups[first].start()).is_some()
                || composite(*groups[second].start()).is_some()
                || opens.binary_search(groups[second].start()).is_ok();
            (*range(first).start()..=*range(second).end(), composite_kept)
        };
        let split = period.filter(|time| *time > open).map(|time| {
            let mut splits = config.splits.clone();
            if opens.binary_search(&time).is_err() || config.joins_sessions() {
                splits.push(time);
                splits.sort_unstable();
                splits.dedup();
            }
            let mut composites = config.composites.clone();
            if let Some(i) = composite(open) {
                let range = composites.remove(i);
                let split_config = TPOConfig {
                    splits: splits.clone(),
                    ..planning.clone()
                };
                let previous = starts(&split_config)
                    .into_iter()
                    .map(|(j, _, _, _)| bars[j].time)
                    .rfind(|t| *t < time && range.contains(t))
                    .unwrap();
                let mut parts = Vec::new();
                if *range.start() < previous {
                    parts.push(*range.start()..=previous);
                }
                if time < *range.end() {
                    parts.push(time..=*range.end());
                }
                composites.splice(i..i, parts);
            }
            (composites, splits)
        });
        Some(Self {
            previous: at.checked_sub(1).map(|i| merge(i, at)),
            next: (at + 1 < groups.len()).then(|| merge(at, at + 1)),
            split,
            owner,
            config: opened,
            params,
            clock,
            symbol: chart.symbol().to_owned(),
        })
    }

    pub(super) fn entries(&self) -> Vec<MenuEntry<ContextMenuAction>> {
        [
            (
                "Merge with previous profile",
                ContextMenuAction::MergeTpoPrevious,
                self.previous.is_some(),
            ),
            (
                "Merge with next profile",
                ContextMenuAction::MergeTpoNext,
                self.next.is_some(),
            ),
            (
                "Split profile at selected period",
                ContextMenuAction::SplitTpoProfile,
                self.split.is_some(),
            ),
            (
                "Reset merges and splits",
                ContextMenuAction::ResetProfileEdits,
                !self.config.composites.is_empty() || !self.config.splits.is_empty(),
            ),
        ]
        .into_iter()
        .map(|(label, action, enabled)| {
            let mut item = MenuItem::new(label, action);
            item.enabled = enabled;
            MenuEntry::Item(item)
        })
        .collect()
    }

    pub(super) fn apply(&self, chart: &mut Chart, action: &ContextMenuAction) {
        if chart.symbol() != self.symbol {
            return;
        }
        match self.owner {
            TpoOwner::ChartType
                if chart.chart_type() != ChartType::TimePriceOpportunity
                    || chart.chart_type_params() != &self.params
                    || chart
                        .tpo_bars(
                            &chart
                                .chart_type_params()
                                .tpo_config(chart.instrument().and_then(|i| i.tick_size)),
                        )
                        .clock
                        != self.clock =>
            {
                return;
            }
            TpoOwner::Study(id) => {
                let current = chart
                    .indicators()
                    .find(|(study_id, _)| *study_id == id)
                    .and_then(|(_, study)| study.tpo());
                if !chart.indicator_user_edit_enabled(id)
                    || current.is_none_or(|config| {
                        let source = chart.tpo_bars(config);
                        source.clock != self.clock || source.config != self.config
                    })
                {
                    return;
                }
            }
            _ => {}
        }
        let edit = matches!(
            action,
            ContextMenuAction::MergeTpoPrevious
                | ContextMenuAction::MergeTpoNext
                | ContextMenuAction::SplitTpoProfile
        );
        if edit
            && matches!(&self.config.session, crate::model::ProfileSession::Custom(custom)
            if custom.overlap == crate::model::SessionOverlap::InBoth && custom.sessions.len() > 1)
        {
            let source = chart.tpo_bars(&self.config);
            if crate::model::tpo::shared_profile_bars(
                source
                    .config
                    .custom_parts(source.bars, 0..source.bars.len(), source.clock.timeframe())
                    .iter()
                    .map(|part| &part.bars),
            ) {
                return;
            }
        }
        let adopt_joining = edit
            && matches!(
                &self.config.session,
                crate::model::ProfileSession::Custom(_)
            );
        let mut composites = self.config.composites.clone();
        let mut splits = self.config.splits.clone();
        match action {
            ContextMenuAction::MergeTpoPrevious | ContextMenuAction::MergeTpoNext => {
                let merge = if *action == ContextMenuAction::MergeTpoPrevious {
                    &self.previous
                } else {
                    &self.next
                };
                let Some((range, composite)) = merge else {
                    return;
                };
                splits.retain(|time| !(range.start() < time && time <= range.end()));
                if *composite {
                    // Keep host endpoints beyond the loaded history when replacing composites.
                    composites.retain(|r| r.end() < range.start() || r.start() > range.end());
                    composites.push(range.clone());
                }
            }
            ContextMenuAction::SplitTpoProfile => {
                let Some((new_composites, new_splits)) = &self.split else {
                    return;
                };
                composites = new_composites.clone();
                splits = new_splits.clone();
            }
            ContextMenuAction::ResetProfileEdits => {
                composites.clear();
                splits.clear();
            }
            _ => return,
        }
        match self.owner {
            TpoOwner::ChartType => {
                let mut params = self.params.clone();
                params.tpo_composites = composites;
                params.tpo_splits = splits;
                if adopt_joining {
                    params.tpo_join_disjoint_custom_sessions = true;
                }
                chart.apply_chart_type_params(params);
            }
            TpoOwner::Study(id) => {
                if let Some(study) = chart.indicator_mut(id) {
                    let settings = study.settings();
                    // Record the period length, row size and profile period the edits are made for.
                    let inputs = study.inputs();
                    let length = |id: &str| {
                        inputs.iter().find_map(|input| match input.value {
                            crate::studies::InputValue::Length(n) if input.id == id => Some(n),
                            _ => None,
                        })
                    };
                    let choice = |id: &str| {
                        inputs.iter().find_map(|input| match input.value {
                            crate::studies::InputValue::Choice(n) if input.id == id => Some(n),
                            _ => None,
                        })
                    };
                    let made_for = length("period").zip(length("row_ticks")).map(|(m, t)| {
                        (
                            m,
                            t,
                            choice("profile_period").zip(length("profile_periods")),
                        )
                    });
                    let mut edits =
                        TimePriceOpportunity::profile_edit_inputs(made_for, &composites, &splits)
                            .to_vec();
                    if adopt_joining
                        && inputs
                            .iter()
                            .any(|input| input.id == "join_disjoint_custom_sessions")
                    {
                        edits.push((
                            "join_disjoint_custom_sessions".to_owned(),
                            crate::studies::InputValue::Toggle(true),
                        ));
                    }
                    let _ = study.apply_settings(&edits, settings);
                }
            }
        }
    }
}
