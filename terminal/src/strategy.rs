//! The strategy tester of the dock: its runs on the active chart and the series they draw.

use super::{Action, Terminal};
use chrono::Utc;
use egui::{Color32, DragValue, Stroke, pos2, vec2};
use egui_charts::Chart;
use egui_charts::model::{Bar, Timeframe};
use egui_charts::strategies::StrategyPlot;
use egui_charts::ui::strategy_report::{
    StrategyHistoryRequest, StrategyTester, StrategyTesterAction,
};
use egui_charts::widget::SeriesId;

/// How a series is drawn: a cross at each point.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlotLook {
    color: Color32,
    /// Arm length beyond one pixel, as the chart's Crosses plot type uses it.
    width: f32,
    visible: bool,
}

/// The series of the tester's last run, drawn over the price pane of the charts showing the run's
/// symbol and interval.
#[derive(Default)]
pub(super) struct StrategyPlots {
    scope: Option<(String, Timeframe)>,
    plots: Vec<StrategyPlot>,
    /// Look per plot id, kept across runs for the session.
    looks: Vec<(String, PlotLook)>,
}

impl StrategyPlots {
    pub(super) fn clear(&mut self) {
        self.scope = None;
        self.plots.clear();
    }

    /// Replaces the series. An empty list removes them.
    fn set(
        &mut self,
        symbol: String,
        timeframe: Timeframe,
        plots: Vec<StrategyPlot>,
        accent: Color32,
    ) {
        for (index, plot) in plots.iter().enumerate() {
            if !self.looks.iter().any(|(id, _)| *id == plot.id) {
                let color = match index {
                    0 => Color32::from_rgb(0xFF, 0x98, 0x00),
                    1 => Color32::from_rgb(0x00, 0xBC, 0xD4),
                    _ => accent,
                };
                let look = PlotLook {
                    color,
                    width: 3.0,
                    visible: true,
                };
                self.looks.push((plot.id.clone(), look));
            }
        }
        self.scope = (!plots.is_empty()).then_some((symbol, timeframe));
        self.plots = plots;
    }

    /// The visibility, colour and width of each series.
    pub(super) fn show_controls(&mut self, ui: &mut egui::Ui) {
        for plot in &self.plots {
            let Some((_, look)) = self.looks.iter_mut().find(|(id, _)| *id == plot.id) else {
                continue;
            };
            ui.separator();
            ui.push_id(&plot.id, |ui| {
                ui.checkbox(&mut look.visible, &plot.name);
                let color = format!("{} colour", plot.name);
                ui.color_edit_button_srgba(&mut look.color)
                    .on_hover_text(&color)
                    .accessible_name(&color);
                let width = format!("{} width", plot.name);
                ui.add(DragValue::new(&mut look.width).range(0.5..=10.0).speed(0.5))
                    .on_hover_text(&width)
                    .accessible_name(&width);
            });
        }
    }

    pub(super) fn paint(&self, ui: &egui::Ui, chart: &Chart) {
        if !self.scope.as_ref().is_some_and(|(symbol, timeframe)| {
            chart.symbol() == symbol && chart.timeframe() == Some(*timeframe)
        }) {
            return;
        }
        let mapping = chart.get_chart_mapping();
        if !mapping.rect.is_positive() {
            return;
        }
        // Only the points of the bars in view, with one more bar at each side.
        let index = |x| chart.x_to_index(x);
        let (Some(left), Some(right)) = (index(mapping.rect.left()), index(mapping.rect.right()))
        else {
            return;
        };
        let Some(first) = chart.time_at_index((left.floor() - 1.0).max(0.0) as usize) else {
            return;
        };
        let last = chart.time_at_index((right.ceil() + 1.0).max(0.0) as usize);
        let painter = ui.painter_at(mapping.rect);
        for plot in &self.plots {
            let Some((_, look)) = self.looks.iter().find(|(id, _)| *id == plot.id) else {
                continue;
            };
            if !look.visible {
                continue;
            }
            let from = plot.points.partition_point(|(time, _)| *time < first);
            let arm = look.width + 1.0;
            for &(time, value) in plot.points[from..]
                .iter()
                .take_while(|(time, _)| last.is_none_or(|last| *time <= last))
            {
                let Some(x) = chart
                    .time_to_index(time)
                    .and_then(|index| chart.index_to_x(index.floor()))
                else {
                    continue;
                };
                let point = pos2(x, mapping.price_to_y(value));
                if !mapping.rect.x_range().contains(x) || !point.y.is_finite() {
                    continue;
                }
                for delta in [vec2(arm, 0.0), vec2(0.0, arm)] {
                    painter
                        .line_segment([point - delta, point + delta], Stroke::new(1.0, look.color));
                }
            }
        }
    }
}

/// The chart's loaded bars without the forming one.
pub(super) fn completed_bars(chart: &Chart, replaying: bool) -> &[Bar] {
    let bars = chart.bars(SeriesId::MAIN);
    let timed = chart
        .timeframe()
        .is_some_and(|timeframe| !timeframe.is_trade_based());
    if timed && !replaying {
        let open = chart.bar_clock().bar_open(Utc::now());
        &bars[..bars.partition_point(|bar| bar.time < open)]
    } else {
        &bars[..bars.len().saturating_sub(1)]
    }
}

impl Terminal {
    /// Opens the strategy tester in the dock. Its runs use the completed bars loaded on the active
    /// chart, mark their fills and draw the strategy's series on the charts of the run's symbol
    /// and interval.
    pub fn open_strategy_tester(&mut self) {
        self.trading.open_tester();
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    /// The strategy tester, to offer the host's strategies with
    /// [`set_factory`](StrategyTester::set_factory) and to answer the history requests
    /// [`Action::StrategyTester`] hands to the host.
    pub fn strategy_tester_mut(&mut self) -> &mut StrategyTester {
        &mut self.trading.report
    }

    /// Hands the tester what it needs to know of the active chart's instrument.
    pub(super) fn prepare_tester(&mut self) {
        let chart = &self.charts[self.active];
        let trading = &mut self.trading;
        let instrument = chart.instrument();
        trading
            .report
            .set_instrument_currency(instrument.and_then(|i| i.currency.clone()));
        trading.report.set_bar_clock(chart.bar_clock());
        let tick = instrument
            .and_then(|i| i.tick_size)
            .filter(|tick| tick.is_finite() && *tick > 0.0);
        let followed = (chart.symbol().to_owned(), tick);
        if trading.tester_tick.as_ref() == Some(&followed) {
            return;
        }
        if let Some(tick) = tick {
            let mut settings = trading.report.settings().clone();
            settings.price_increment = tick;
            // An invalid form refuses every change; try again once it is valid.
            if trading.report.set_settings(settings).is_err() {
                return;
            }
        }
        trading.tester_tick = Some(followed);
    }

    pub(super) fn perform_tester(&mut self, action: StrategyTesterAction) -> Option<Action> {
        match action {
            StrategyTesterAction::Report(action) => return self.perform_report(action),
            StrategyTesterAction::Signals { .. } => self.trading.mark_run(),
            StrategyTesterAction::Plots {
                symbol,
                timeframe,
                plots,
            } => self
                .trading
                .plots
                .set(symbol, timeframe, plots, self.theme.ui.accent),
            StrategyTesterAction::RequestHistory(request) => {
                let Some(bars) = self.loaded_history(&request) else {
                    let action = StrategyTesterAction::RequestHistory(request);
                    return Some(Action::StrategyTester(action));
                };
                let tester = &mut self.trading.report;
                if let Err(error) = tester.set_history(&request, bars, Vec::new()) {
                    tester.history_failed(&request, error);
                }
            }
            action => return Some(Action::StrategyTester(action)),
        }
        None
    }

    /// The active chart's completed bars, if they are all `request` needs.
    fn loaded_history(&self, request: &StrategyHistoryRequest) -> Option<Vec<Bar>> {
        let chart = self.chart();
        let bars = completed_bars(chart, self.replay_active);
        (request.symbol == chart.symbol()
            && Some(request.timeframe) == chart.timeframe()
            && request.lower_timeframe.is_none()
            && request.calculation_timeframe.is_none()
            && request.exchange_rate.is_none()
            && bars.first().is_some_and(|bar| bar.time <= request.start))
        .then(|| bars.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{SIZE, TestFeed, click, frame};
    use super::*;
    use egui::{RawInput, Rect, Shape};
    use egui_charts::ChartBuilder;
    use egui_charts::ui::strategy_report::BarDetail;
    use egui_charts::widget::ChartLayoutMode;
    use std::sync::Arc;

    const SAR: Color32 = Color32::from_rgb(0xFF, 0x98, 0x00);

    /// The horizontal arms painted in `color`, as their centre and length.
    fn arms(terminal: &mut Terminal, color: Color32) -> Vec<(egui::Pos2, f32)> {
        let ctx = terminal.ctx();
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
            time: Some(ctx.input(|i| i.time) + 0.1),
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            terminal.show(ui);
        });
        let arms = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::LineSegment {
                    points: [a, b],
                    stroke,
                } if stroke.color == color && a.y == b.y => Some((a.lerp(*b, 0.5), b.x - a.x)),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        arms
    }

    /// Presses Run and shows frames until the run completes.
    fn run(terminal: &mut Terminal) {
        let button = frame(terminal, SIZE, vec![]).text_at("Run");
        click(terminal, SIZE, button.expect("Run button"));
        for _ in 0..200 {
            frame(terminal, SIZE, vec![]);
            if terminal.trading.report.report().is_some() && !terminal.trading.report.is_stale() {
                frame(terminal, SIZE, vec![]);
                return;
            }
        }
        panic!("the run did not complete");
    }

    fn tester() -> Terminal {
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("BTCUSD");
        frame(&mut terminal, SIZE, vec![]);
        terminal.panel = None;
        terminal.run_quick_command("strategy-tester");
        terminal
            .strategy_tester_mut()
            .select_strategy("Parabolic SAR")
            .unwrap();
        terminal
    }

    #[test]
    fn a_run_draws_its_series_on_the_charts_of_its_symbol_and_interval() {
        let mut terminal = tester();
        run(&mut terminal);
        assert_eq!(terminal.trading.plots.plots.len(), 2);
        let points = terminal.trading.plots.plots[0].points.clone();
        let painted = arms(&mut terminal, SAR);
        assert!(!painted.is_empty());
        let on_points = |chart: &Chart, painted: &[(egui::Pos2, f32)]| {
            let mapping = chart.get_chart_mapping();
            let expected: Vec<_> = points
                .iter()
                .filter_map(|&(time, value)| {
                    let x = chart.index_to_x(chart.time_to_index(time)?.floor())?;
                    let point = pos2(x, mapping.price_to_y(value));
                    mapping.rect.x_range().contains(x).then_some(point)
                })
                .collect();
            assert!(!expected.is_empty());
            for point in &expected {
                assert!(painted.iter().any(|(at, _)| at.distance(*point) < 0.1));
            }
            expected.len()
        };
        assert_eq!(on_points(terminal.chart(), &painted), painted.len());

        // Every shown chart of the run's symbol and interval draws them, no other chart does.
        let interval = terminal.chart().timeframe().unwrap();
        for symbol in ["BTCUSD", "AAPL"] {
            terminal.charts.truncate(1);
            let slot = ChartBuilder::new()
                .with_feed(Arc::new(TestFeed))
                .with_timeframe(interval)
                .build();
            terminal.charts.push(slot);
            terminal.wire_slot(1);
            terminal.charts[1].set_symbol(symbol);
            terminal.layout.mode = ChartLayoutMode::TwoHorizontal;
            for _ in 0..4 {
                frame(&mut terminal, SIZE, vec![]);
            }
            let painted = arms(&mut terminal, SAR);
            let mut count = on_points(&terminal.charts[0], &painted);
            if symbol == "BTCUSD" {
                count += on_points(&terminal.charts[1], &painted);
            }
            assert_eq!(count, painted.len(), "{symbol}");
        }
    }

    #[test]
    fn the_controls_and_clear_report_change_the_series() {
        let mut terminal = tester();
        run(&mut terminal);
        let shown = arms(&mut terminal, SAR);
        assert!(shown.iter().all(|(_, length)| (length - 8.0).abs() < 0.01));

        terminal.trading.plots.looks[0].1.width = 5.0;
        let wide = arms(&mut terminal, SAR);
        assert_eq!(wide.len(), shown.len());
        assert!(wide.iter().all(|(_, length)| (length - 12.0).abs() < 0.01));

        terminal.trading.plots.looks[0].1.color = Color32::LIGHT_BLUE;
        assert!(arms(&mut terminal, SAR).is_empty());
        assert_eq!(arms(&mut terminal, Color32::LIGHT_BLUE).len(), shown.len());

        let checkbox = frame(&mut terminal, SIZE, vec![]).text_at("Current SAR");
        click(&mut terminal, SIZE, checkbox.expect("visibility checkbox"));
        assert!(arms(&mut terminal, Color32::LIGHT_BLUE).is_empty());

        // A new run keeps the looks.
        run(&mut terminal);
        assert!(arms(&mut terminal, Color32::LIGHT_BLUE).is_empty());

        let clear = frame(&mut terminal, SIZE, vec![]).text_at("Clear report");
        click(&mut terminal, SIZE, clear.expect("clear button"));
        let empty = frame(&mut terminal, SIZE, vec![]);
        assert!(empty.text_at("Clear report").is_none());
        assert!(terminal.trading.plots.plots.is_empty());
        assert!(terminal.trading.report.report().is_none());
    }

    #[test]
    fn a_strategy_without_series_and_a_host_report_remove_them() {
        for host in [false, true] {
            let mut terminal = tester();
            run(&mut terminal);
            assert!(!arms(&mut terminal, SAR).is_empty());
            if host {
                let report = terminal.trading.report.report().cloned();
                terminal.set_strategy_report(report);
            } else {
                let tester = terminal.strategy_tester_mut();
                tester.select_strategy("RSI").unwrap();
            }
            frame(&mut terminal, SIZE, vec![]);
            assert!(arms(&mut terminal, SAR).is_empty(), "host report: {host}");
        }
    }

    #[test]
    fn loaded_bars_answer_a_start_date_and_the_host_the_other_requests() {
        let mut terminal = tester();
        for _ in 0..3 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let start = terminal.chart().bars(SeriesId::MAIN)[100].time;
        let mut settings = terminal.trading.report.settings().clone();
        settings.start_time = Some(start);
        terminal
            .strategy_tester_mut()
            .set_settings(settings)
            .unwrap();
        run(&mut terminal);
        let report = terminal.trading.report.report().unwrap();
        assert!(report.equity.iter().all(|(time, _)| *time >= start));

        terminal
            .strategy_tester_mut()
            .set_bar_detail(BarDetail::High);
        let button = frame(&mut terminal, SIZE, vec![]).text_at("Run");
        let actions = click(&mut terminal, SIZE, button.expect("Run button"));
        assert!(actions.iter().any(|action| matches!(
            action,
            Action::StrategyTester(StrategyTesterAction::RequestHistory(request))
                if request.lower_timeframe.is_some()
        )));
    }
}
