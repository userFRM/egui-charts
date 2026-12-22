use super::*;
use crate::data::{FootprintBars, FootprintLevel};

fn at(minute: i64) -> DateTime<Utc> {
    bars(1)[0].time + TimeDelta::minutes(minute)
}

fn recorded(range: std::ops::Range<i64>) -> Vec<Tick> {
    range
        .map(|minute| Tick::new(at(minute), 100.0, (minute * 2 + 3) as f64, None))
        .collect()
}

fn partial_page(shared: bool, range: std::ops::Range<i64>, slots: &[i64]) -> FootprintPage {
    let end = at(range.end);
    let FootprintBars::Owned(mut bars) = prepared_page(&recorded(range), end, true).bars else {
        unreachable!()
    };
    let bars = if shared {
        FootprintBars::Shared(Arc::new(bars))
    } else {
        bars.reverse(); // The public owned payload still permits arbitrary order.
        FootprintBars::Owned(bars)
    };
    FootprintPage::partial(bars, end, true, slots.iter().copied().map(at).collect())
}

fn deliver(feed: &Script, chart: &mut Chart, frames: &mut Frames, page: FootprintPage) {
    feed.footprints.lock().unwrap().remove(0).send(Ok(page));
    frames.run(chart);
    frames.run(chart);
}

fn five_bar_tape() -> Vec<Tick> {
    [3.0, 5.0, 7.0, 11.0, 13.0]
        .into_iter()
        .enumerate()
        .map(|(i, lots)| {
            Tick::new(
                at(i as i64),
                100.0,
                lots,
                Some(crate::model::OrderSide::Buy),
            )
        })
        .collect()
}

fn assert_five_bar_profile(chart: &mut Chart, frames: &mut Frames) {
    frames.run(chart);
    let view = prepared_view(chart);
    let rows: Vec<_> = view
        .complete_bars(at(0)..at(5))
        .map(|b| (b.time, b.levels.get(&100).unwrap().ask))
        .collect();
    assert_eq!(
        rows,
        [
            (at(0), 3.0),
            (at(1), 5.0),
            (at(2), 7.0),
            (at(3), 11.0),
            (at(4), 13.0)
        ]
    );
    assert_eq!(view.profile(at(0), at(4)).levels[&100].ask, 39.0);
    assert!(view.span_is_complete(at(0), at(4)));
    #[cfg(feature = "studies")]
    if chart.chart_type == ChartType::SessionVolumeProfile {
        chart.set_trade_profile_settings(crate::model::TradeProfileSettings {
            rows: crate::model::ProfileRows::Feed,
            values: true,
            ..Default::default()
        });
        chart.apply_synced_time_scale(80.0, 1.0);
        let painted = shapes(&frames.ctx, chart, frames.time + 1.0 / 60.0, vec![]);
        let values: Vec<_> = painted
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Text(t) if t.galley.text().contains(" × ") => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(values, ["0 × 39"]);
    }
}

#[test]
fn unavailable_first_span_requests_trades_on_demand() {
    for kind in [
        ChartType::VolumeFootprint,
        #[cfg(feature = "studies")]
        ChartType::SessionVolumeProfile,
    ] {
        for (from, before) in [(0, at(5)), (2, at(4) + TimeDelta::seconds(30))] {
            let (feed, mut chart, mut frames) = prepared_chart_with_trade_policy(kind, true);
            assert!(feed.trades.lock().unwrap().is_empty());
            deliver(
                &feed,
                &mut chart,
                &mut frames,
                FootprintPage::unavailable(at(from), before),
            );
            assert_eq!(feed.trades.lock().unwrap().len(), 1);
            let tape = five_bar_tape();
            if from == 2 {
                deliver(
                    &feed,
                    &mut chart,
                    &mut frames,
                    prepared_page(&tape[..2], at(2), true),
                );
            }
            assert!(feed.footprints.lock().unwrap().is_empty());
            feed.trades
                .lock()
                .unwrap()
                .remove(0)
                .send(Ok(TradePage::new(tape, true)));
            assert_five_bar_profile(&mut chart, &mut frames);
        }
    }
}

#[test]
fn unavailable_older_span_counts_complete_trades_once() {
    for kind in [
        ChartType::VolumeFootprint,
        #[cfg(feature = "studies")]
        ChartType::SessionVolumeProfile,
    ] {
        for raw_first in [true, false] {
            let (feed, mut chart, mut frames) = prepared_chart_with_trade_policy(kind, !raw_first);
            let tape = five_bar_tape();
            if raw_first {
                feed.trades
                    .lock()
                    .unwrap()
                    .remove(0)
                    .send(Ok(TradePage::new(tape.clone(), true)));
                frames.run(&mut chart);
            }
            deliver(
                &feed,
                &mut chart,
                &mut frames,
                prepared_page(&tape[2..], at(5), false),
            );
            #[cfg(feature = "studies")]
            let input = {
                chart.add_indicator(
                    crate::studies::IndicatorFactory::new()
                        .create("Vol Profile FR")
                        .unwrap(),
                );
                frames.run(&mut chart);
                missing_history_input(&chart)
            };
            deliver(
                &feed,
                &mut chart,
                &mut frames,
                FootprintPage::unavailable(at(0), at(2)),
            );
            if !raw_first {
                assert_eq!(prepared_view(&chart).profile(at(0), at(4)).ask, 31.0);
                feed.trades
                    .lock()
                    .unwrap()
                    .remove(0)
                    .send(Ok(TradePage::new(tape, false)));
                frames.run(&mut chart);
                assert_eq!(
                    prepared_view(&chart).profile(at(0), at(4)).ask,
                    36.0,
                    "the oldest raw bar is still unproven"
                );
                feed.trades
                    .lock()
                    .unwrap()
                    .remove(0)
                    .send(Ok(TradePage::new(vec![], true)));
                frames.run(&mut chart);
            }
            assert_five_bar_profile(&mut chart, &mut frames);
            #[cfg(feature = "studies")]
            assert_eq!(
                input
                    .footprint_snapshot(at(0))
                    .bars(..)
                    .map(|b| b.ask)
                    .sum::<f64>(),
                39.0
            );
        }
    }
}

#[test]
fn older_trades_page_through_a_refused_session_but_not_an_offscreen_footprint() {
    for kind in [
        ChartType::VolumeFootprint,
        #[cfg(feature = "studies")]
        ChartType::SessionVolumeProfile,
    ] {
        let (feed, mut chart, mut frames) = prepared_chart_with_trade_policy(kind, true);
        let mut tape = five_bar_tape();
        let latest = tape.split_off(2);
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            prepared_page(&latest, at(5), false),
        );
        assert!(chart.set_visible_logical_range(crate::model::LogicalRange {
            left: 4.0,
            right: 4.0
        }));
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            FootprintPage::unavailable(at(0), at(2)),
        );
        assert_eq!(chart.state.visible_range(), (4, 5));
        feed.calls();
        feed.trades
            .lock()
            .unwrap()
            .remove(0)
            .send(Ok(TradePage::new(latest, false)));
        frames.run(&mut chart);
        assert_eq!(prepared_view(&chart).profile(at(0), at(4)).ask, 31.0);
        if kind == ChartType::VolumeFootprint {
            assert!(feed.trades.lock().unwrap().is_empty());
            continue;
        }
        assert!(matches!(&feed.calls()[..], [Call::Trades(r)] if r.before == Some(at(2))));
        feed.trades
            .lock()
            .unwrap()
            .remove(0)
            .send(Ok(TradePage::new(tape, false)));
        frames.run(&mut chart);
        assert_eq!(prepared_view(&chart).profile(at(0), at(4)).ask, 36.0);
        assert!(matches!(&feed.calls()[..], [Call::Trades(r)] if r.before == Some(at(0))));
        // An earlier trade proves bar 0 without claiming the feed has no more pages.
        feed.trades
            .lock()
            .unwrap()
            .remove(0)
            .send(Ok(TradePage::new(recorded(-1..0), false)));
        assert_five_bar_profile(&mut chart, &mut frames);
        assert!(feed.trades.lock().unwrap().is_empty());
    }
}

#[test]
fn unpriced_history_withholds_a_retained_footprint_before_the_first_draw() {
    use crate::model::{ChartTypeParams, FootprintStatistic, OrderSide};

    let tape = [
        (7, 41.5, 137.0),
        (22, 42.625, 259.0),
        (37, 43.5, 381.0),
        (52, 44.0, 29.0),
    ]
    .map(|(minute, price, size)| Tick::new(at(minute), price, size, Some(OrderSide::Buy)));
    let candles = |tf| {
        let clock = BarClock::new(tf);
        tape.iter()
            .map(|t| {
                Bar::new(
                    clock.bar_open(t.ts),
                    t.price,
                    t.price,
                    t.price,
                    t.price,
                    t.size,
                )
            })
            .collect::<Vec<_>>()
    };

    for declared in [false, true] {
        let feed = Arc::new(Script::default());
        feed.prepared_footprints.store(true, Ordering::Relaxed);
        let mut chart = fed(&feed, Some("A"));
        // Keep the SVG fixture vector-only when icons cannot be embedded as PNG.
        if cfg!(all(feature = "icons", not(feature = "png-export"))) {
            chart.config_mut().show_right_axis = false;
        }
        chart.set_timeframe(Timeframe::Min5);
        let mut frames = Frames::new();
        let instrument = || Instrument::new("A").with_tick_size(0.5);
        let send_tape = || {
            feed.trades
                .lock()
                .unwrap()
                .remove(0)
                .send(Ok(TradePage::new(tape.to_vec(), true)))
        };
        frames.run(&mut chart);
        feed.resolve().send(Ok(instrument()));
        frames.run(&mut chart);
        feed.page().send(page(candles(Timeframe::Min5), true));
        send_tape();
        frames.run(&mut chart);

        chart.set_timeframe(Timeframe::Min15);
        chart.set_chart_type(ChartType::VolumeFootprint);
        chart.set_chart_type_params(ChartTypeParams {
            footprint_row_ticks: 1,
            footprint_statistics: true,
            footprint_statistics_rows: vec![
                FootprintStatistic::Volume,
                FootprintStatistic::PointOfControl,
            ],
            ..Default::default()
        });
        frames.run(&mut chart);
        feed.resolve().send(Ok(instrument()));
        frames.run(&mut chart);
        let bars = candles(Timeframe::Min15);
        let mut history = HistoryPage::new(bars.clone(), true);
        if declared {
            history = history.with_unpriced_footprints(vec![at(15), at(15), at(37), at(60)]);
        }
        feed.page().send(Ok(history));
        chart.apply_synced_time_scale(100.0, 1.0);
        frames.time += 1.0 / 60.0;
        let painted = shapes(&frames.ctx, &mut chart, frames.time, vec![]);
        let bottom = chart.get_rendered_price_rect().bottom();
        let svg = chart.export_svg(&frames.ctx, &Default::default()).unwrap();
        for (text, visible) in [("137", true), ("259", !declared), ("381", true)] {
            assert_eq!(
                painted
                    .iter()
                    .any(|s| matches!(s, egui::Shape::Text(t) if t.galley.text() == text)),
                visible,
                "first draw: {text}"
            );
            assert_eq!(
                svg.contains(&format!(">{text}</text>")),
                visible,
                "first export: {text}"
            );
        }
        let rounded_poc = painted.iter().any(|s| {
            matches!(s, egui::Shape::Text(t)
                if t.pos.y >= bottom && t.galley.text().parse() == Ok(42.5_f64))
        });
        assert_eq!(rounded_poc, !declared);
        let check = |chart: &Chart| {
            assert_eq!(chart.bars(SeriesId::MAIN), bars);
            assert!(chart.trades(SeriesId::MAIN).eq(tape.iter()));
            let view = prepared_view(chart);
            assert_eq!(view.span_is_complete(at(0), at(30)), !declared);
            if declared {
                assert!(view.bar_at(at(15)).is_none());
            } else {
                let bar = view.complete_bar_at(at(15)).unwrap();
                assert_eq!(bar.levels.get(&85).unwrap().ask, 259.0);
            }
        };
        check(&chart);
        let frozen = chart.export_snapshot(&frames.ctx, &Default::default());
        feed.footprints
            .lock()
            .unwrap()
            .remove(0)
            .send(Err(FeedError::NotSupported));
        send_tape();
        frames.run(&mut chart);
        check(&chart);
        assert_eq!(
            prepared_view(&frozen).span_is_complete(at(0), at(30)),
            !declared
        );
    }
}

#[test]
fn unpriced_history_only_applies_to_accepted_candles_on_the_current_tape() {
    for reset in [false, true] {
        let feed = Arc::new(Script::default());
        let mut chart = fed(&feed, Some("A"));
        chart.set_chart_type(ChartType::VolumeFootprint);
        let mut frames = Frames::new();
        frames.run(&mut chart);
        feed.resolve()
            .send(Ok(Instrument::new("A").with_tick_size(1.0)));
        frames.run(&mut chart);
        let reply = feed.page();
        if reset {
            feed.sink().reset_replay(at(4));
            frames.run(&mut chart);
        }
        // A conflicting candle on the page loses to this streamed bar.
        feed.sink()
            .push_bar(Bar::new(at(0), 110.0, 110.0, 110.0, 110.0, 5.0));
        frames.run(&mut chart);
        let mut candles = bars(3);
        candles[2].volume = -1.0;
        candles[1].time += TimeDelta::seconds(5);
        reply.send(Ok(HistoryPage::new(candles, true)
            .with_unpriced_footprints(vec![at(0), at(1), at(2), at(3)])));
        frames.run(&mut chart);
        for minute in 0..4 {
            feed.sink().push_tick(Tick::new(
                at(minute) + TimeDelta::seconds(10),
                100.0,
                3.0,
                None,
            ));
        }
        frames.run(&mut chart);
        assert_eq!(chart.trades(SeriesId::MAIN).count(), 4);
        let view = prepared_view(&chart);
        for minute in 0..4 {
            assert_eq!(
                view.bar_at(at(minute)).is_some(),
                reset || minute != 1,
                "minute {minute}"
            );
        }
    }
}

#[test]
fn unpriced_history_leaves_prepared_rows_authoritative() {
    let feed = Arc::new(Script::default());
    feed.prepared_footprints.store(true, Ordering::Relaxed);
    let mut chart = fed(&feed, Some("A"));
    chart.set_chart_type(ChartType::VolumeFootprint);
    let mut frames = Frames::new();
    frames.run(&mut chart);
    feed.resolve()
        .send(Ok(Instrument::new("A").with_tick_size(1.0)));
    frames.run(&mut chart);
    feed.page().send(Ok(
        HistoryPage::new(bars(5), true).with_unpriced_footprints(vec![at(1)])
    ));
    frames.run(&mut chart);
    frames.run(&mut chart);
    deliver(
        &feed,
        &mut chart,
        &mut frames,
        prepared_page(&five_bar_tape(), at(5), true),
    );
    assert_five_bar_profile(&mut chart, &mut frames);
}

#[test]
fn off_grid_trade_in_unavailable_first_page_leaves_whole_minute_unpriced() {
    check_off_grid_refusal(false);
}

#[test]
fn off_grid_trade_in_unavailable_gap_preserves_prepared_neighbors() {
    check_off_grid_refusal(true);
}

fn check_off_grid_refusal(internal_gap: bool) {
    use crate::model::OrderSide::{Buy, Sell};

    let tape = [
        (0, 5, 99.75, 7.0, Sell),
        (1, 4, 100.75, 3.0, Buy),
        (1, 5, 100.125, 37.0, Sell),
        (2, 5, 100.50, 11.0, Buy),
    ]
    .map(|(m, s, price, size, side)| {
        Tick::new(at(m) + TimeDelta::seconds(s), price, size, Some(side))
    });
    let candles = [
        Bar::new(at(0), 99.75, 99.75, 99.75, 99.75, 7.0),
        Bar::new(at(1), 100.75, 100.75, 100.125, 100.125, 40.0),
        Bar::new(at(2), 100.50, 100.50, 100.50, 100.50, 11.0),
    ];
    let prepared = |trade: &Tick, before, end| {
        let mut flow = Footprint::new(BarClock::new(Timeframe::Min1), 0.25, 1).unwrap();
        flow.push(trade).unwrap();
        FootprintPage::new(flow.bars().values().cloned().collect(), before, end)
    };
    for kind in [
        ChartType::VolumeFootprint,
        #[cfg(feature = "studies")]
        ChartType::SessionVolumeProfile,
    ] {
        for raw_first in [false, true] {
            let feed = Arc::new(Script::default());
            feed.prepared_footprints.store(true, Ordering::Relaxed);
            let mut chart = fed(&feed, Some("A"));
            chart.set_trade_history_on_demand(!raw_first);
            chart.set_chart_type(kind);
            #[cfg(feature = "studies")]
            if kind == ChartType::VolumeFootprint {
                chart.add_indicator(
                    crate::studies::IndicatorFactory::new()
                        .create("Vol Profile FR")
                        .unwrap(),
                );
            }
            let mut frames = Frames::new();
            frames.run(&mut chart);
            feed.resolve()
                .send(Ok(Instrument::new("A").with_tick_size(0.25)));
            frames.run(&mut chart);
            feed.page().send(page(candles.to_vec(), true));
            frames.run(&mut chart);
            frames.run(&mut chart);
            let send_tape = || {
                feed.trades
                    .lock()
                    .unwrap()
                    .remove(0)
                    .send(Ok(TradePage::new(tape.to_vec(), true)));
            };
            if raw_first {
                send_tape();
                frames.run(&mut chart);
            }
            let refused = if internal_gap {
                deliver(
                    &feed,
                    &mut chart,
                    &mut frames,
                    prepared(&tape[3], at(3), false),
                );
                at(1)..at(2)
            } else {
                at(0)..at(3)
            };
            deliver(
                &feed,
                &mut chart,
                &mut frames,
                FootprintPage::unavailable(refused.start, refused.end),
            );
            if internal_gap {
                deliver(
                    &feed,
                    &mut chart,
                    &mut frames,
                    prepared(&tape[0], at(1), true),
                );
            }
            if !raw_first {
                let view = prepared_view(&chart);
                assert!(view.bar_at(at(1)).is_none_or(|b| b.levels.is_empty()));
                assert!(!view.span_is_complete(at(0), at(2)));
                assert_eq!(
                    view.profile(at(0), at(2)).volume(),
                    if internal_gap { 18.0 } else { 0.0 }
                );
                send_tape();
                frames.run(&mut chart);
            }
            assert!(chart.trades(SeriesId::MAIN).eq(tape.iter()));
            assert_eq!(chart.bars(SeriesId::MAIN), candles);
            let view = prepared_view(&chart);
            assert!(
                view.bar_at(at(1)).is_none_or(|b| b.levels.is_empty()),
                "neither the on-grid buy nor the off-grid sell can supply a row"
            );
            assert!(!view.span_is_complete(at(1), at(1)));
            assert!(!view.span_is_complete(at(0), at(2)));
            for (minute, level, bid, ask) in [(0, 399, 7.0, 0.0), (2, 402, 0.0, 11.0)] {
                let bar = view.complete_bar_at(at(minute)).unwrap();
                assert_eq!(bar.levels.len(), 1);
                let row = bar.levels.get(&level).unwrap();
                assert_eq!((row.bid, row.ask, row.trades()), (bid, ask, 1));
            }
            assert_eq!(view.profile(at(0), at(2)).volume(), 18.0);
            #[cfg(feature = "studies")]
            if kind == ChartType::VolumeFootprint {
                let read = missing_history_input(&chart).footprint_snapshot(at(0));
                assert!(!read.span_is_complete(at(0), at(2)));
                assert_eq!(
                    read.bars(..)
                        .map(|b| (b.time, b.volume()))
                        .collect::<Vec<_>>(),
                    [(at(0), 7.0), (at(2), 11.0)]
                );
            } else {
                chart.set_trade_profile_settings(crate::model::TradeProfileSettings {
                    rows: crate::model::ProfileRows::Feed,
                    values: true,
                    ..Default::default()
                });
                chart.apply_synced_time_scale(80.0, 1.0);
                let painted = shapes(&frames.ctx, &mut chart, frames.time + 1.0 / 60.0, vec![]);
                let mut values: Vec<_> = painted
                    .iter()
                    .filter_map(|s| match s {
                        egui::Shape::Text(t) if t.galley.text().contains(" × ") => {
                            Some(t.galley.text())
                        }
                        _ => None,
                    })
                    .collect();
                values.sort_unstable();
                assert_eq!(values, ["0 × 11", "7 × 0"]);
                assert!(painted.iter().any(|s| matches!(
                    s, egui::Shape::Text(t) if t.galley.text() == "Partial executions"
                )));
            }
        }
    }
}

#[test]
fn explicit_partial_slots_preserve_rows_but_exclude_only_marked_executions() {
    for shared in [false, true] {
        for slots in [&[1][..], &[0, 2][..]] {
            let (feed, mut chart, mut frames) = prepared_chart();
            #[cfg(feature = "studies")]
            chart.add_indicator(
                crate::studies::IndicatorFactory::new()
                    .create("Vol Profile FR")
                    .unwrap(),
            );
            frames.run(&mut chart);
            // Confirm the raw-history join before admission: an open-ended missing span
            // would otherwise hide a copying reader that leaks marked prepared slots.
            #[cfg(feature = "studies")]
            feed.trades
                .lock()
                .unwrap()
                .remove(0)
                .send(Ok(TradePage::new(recorded(0..3), true)));
            let page = partial_page(shared, 0..3, slots);
            assert!(!page.is_available());
            assert_eq!(
                page.partial_slots(),
                Some(slots.iter().copied().map(at).collect::<Vec<_>>().as_slice())
            );
            let rows: Vec<_> = page
                .bars
                .iter()
                .map(|bar| {
                    (
                        bar.time,
                        bar.levels.get(&100).unwrap() as *const FootprintLevel,
                    )
                })
                .collect();
            deliver(&feed, &mut chart, &mut frames, page);
            let view = prepared_view(&chart);
            for (time, row) in rows {
                let bar = view.bar_at(time).unwrap();
                assert_eq!(bar.levels.get(&100).unwrap() as *const FootprintLevel, row);
                assert_eq!((bar.bid, bar.ask), (0.0, 0.0));
                assert_eq!(bar.levels.get(&100).unwrap().unknown_trades, 1);
                assert_eq!(
                    view.complete_at(time),
                    !slots.iter().any(|minute| at(*minute) == time)
                );
            }
            let expected: Vec<_> = (0..3)
                .filter(|minute| !slots.contains(minute))
                .map(|minute| (at(minute), (minute * 2 + 3) as f64))
                .collect();
            assert_eq!(
                view.complete_bars(..)
                    .map(|bar| (bar.time, bar.unknown))
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                view.profile(at(0), at(2)).unknown,
                expected.iter().map(|(_, volume)| volume).sum::<f64>()
            );
            assert!(!view.span_is_complete(at(0), at(2)));
            for minute in 0..3 {
                assert_eq!(
                    view.span_is_complete(at(minute), at(minute)),
                    !slots.contains(&minute)
                );
            }
            assert!(
                footprint_requests(&feed).len() == 1,
                "sealed partial slots must not request repairs"
            );
            #[cfg(feature = "studies")]
            {
                let input = missing_history_input(&chart);
                let read = input.footprint_snapshot(at(0));
                assert_eq!(
                    read.bars(..)
                        .map(|bar| (bar.time, bar.unknown))
                        .collect::<Vec<_>>(),
                    expected
                );
                assert!(!read.span_is_complete(at(0), at(2)));
                let copied = input.footprints_from(at(0));
                let suffix: Vec<_> = expected
                    .iter()
                    .copied()
                    .filter(|(time, _)| *time > at(*slots.last().unwrap()))
                    .collect();
                assert_eq!(
                    copied
                        .bars
                        .values()
                        .map(|bar| (bar.time, bar.unknown))
                        .collect::<Vec<_>>(),
                    suffix,
                    "the copying reader exposes only the complete suffix"
                );
                assert_eq!(copied.complete_from, suffix.first().map(|(time, _)| *time));
            }
        }
    }
}

#[test]
fn invalid_partial_declarations_leave_admitted_rows_and_coverage_unchanged() {
    for shared in [false, true] {
        for case in 0..12 {
            let (feed, mut chart, mut frames, owners) = missing_history_chart(shared);
            resume_missing_history(&feed, &mut chart, &mut frames);
            let mut answer = partial_page(shared, 1..3, &[1]);
            match case {
                0 => answer.partial_slots = Some(vec![]),
                1 => answer.partial_slots = Some(vec![at(2), at(1)]),
                2 => answer.partial_slots = Some(vec![at(1), at(1)]),
                3 => answer.partial_slots = Some(vec![at(1) + TimeDelta::seconds(1)]),
                4 => answer.partial_slots = Some(vec![at(0)]),
                5 => answer.bars = FootprintBars::Owned(vec![]),
                6 => answer.complete_before += TimeDelta::seconds(1),
                7 => answer.bars = partial_page(shared, 0..3, &[1]).bars,
                8 => answer.bars = partial_page(shared, 2..3, &[2]).bars,
                9 => {
                    let FootprintBars::Owned(mut bars) = partial_page(false, 1..3, &[1]).bars
                    else {
                        unreachable!()
                    };
                    bars[0].unknown = f64::NAN;
                    answer.bars = if shared {
                        bars.reverse();
                        FootprintBars::Shared(Arc::new(bars))
                    } else {
                        FootprintBars::Owned(bars)
                    };
                }
                10 => answer.partial_slots = Some(vec![at(0), at(1), at(2)]),
                _ => answer.complete_before = at(2),
            }
            deliver(&feed, &mut chart, &mut frames, answer);
            assert!(
                matches!(chart.feed.last_error, Some(FeedError::InvalidData(_))),
                "shared={shared}, case={case}"
            );
            assert_missing_history_rows(&chart, owners, false);
        }
    }
}

#[test]
fn initial_partial_cutoff_must_be_aligned() {
    let (feed, mut chart, mut frames) = prepared_chart();
    // Slot 1 is sealed and slot 2 is unmarked: only cutoff alignment can reject the page.
    let mut page = partial_page(true, 0..3, &[1]);
    page.complete_before = at(2) + TimeDelta::seconds(30);
    deliver(&feed, &mut chart, &mut frames, page);
    assert!(matches!(
        chart.feed.last_error,
        Some(FeedError::InvalidData(_))
    ));
    assert!(prepared_view(&chart).bar_at(at(0)).is_none());
}

#[test]
fn internal_partial_fill_keeps_other_gaps_requestable_and_cannot_be_promoted() {
    for shared in [false, true] {
        let (feed, mut chart, mut frames, owners) = missing_history_chart(shared);
        resume_missing_history(&feed, &mut chart, &mut frames);
        let mut answer = partial_page(shared, 2..3, &[2]);
        answer.end_of_history = false;
        deliver(&feed, &mut chart, &mut frames, answer);
        let requests = footprint_requests(&feed);
        assert_eq!(requests.len(), 1);
        assert_eq!(
            (requests[0].since, requests[0].before),
            (Some(at(1)), Some(at(2)))
        );
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            missing_history_page(shared, at(1), at(2), 11.0, false).0,
        );
        let view = prepared_view(&chart);
        assert_eq!(
            view.complete_bars(..)
                .map(|bar| bar.unknown)
                .collect::<Vec<_>>(),
            [3.0, 11.0, 7.0]
        );
        assert_eq!(view.bar_at(at(2)).unwrap().unknown, 7.0);
        assert!(!view.span_is_complete(at(0), at(3)));
        for (time, owner) in [at(0), at(3)].into_iter().zip(owners) {
            assert_eq!(
                view.bar_at(time).unwrap().levels.get(&100).unwrap() as *const FootprintLevel,
                owner
            );
        }
        assert_eq!(
            chart
                .feed_link
                .as_ref()
                .unwrap()
                .footprint
                .as_ref()
                .unwrap()
                .live
                .prepared_before(),
            Some(at(4))
        );
        assert!(footprint_requests(&feed).is_empty());
        // Even a confirmed-empty overlapping response cannot certify the terminal slot.
        let mut link = chart.feed_link.take().unwrap();
        let mut request = requests[0].clone();
        request.since = Some(at(2));
        request.before = Some(at(3));
        chart.apply_footprints(
            &mut link,
            &request,
            FootprintPage::new(vec![], at(3), false).with_continue_before(at(2)),
        );
        chart.feed_link = Some(link);
        assert!(matches!(
            chart.feed.last_error,
            Some(FeedError::InvalidData(_))
        ));
        assert!(prepared_view(&chart).partial_at(at(2)));
        assert!(!prepared_view(&chart).complete_at(at(2)));
        #[cfg(feature = "studies")]
        assert!(
            !missing_history_input(&chart)
                .footprint_snapshot(at(0))
                .span_is_complete(at(0), at(3))
        );
    }
}

#[test]
fn partial_initial_history_allows_older_loading_and_survives_resume() {
    for shared in [false, true] {
        let (feed, mut chart, mut frames) = prepared_chart();
        footprint_requests(&feed);
        let mut answer = partial_page(shared, 2..4, &[2, 3]);
        answer.end_of_history = false;
        deliver(&feed, &mut chart, &mut frames, answer);
        let requests = footprint_requests(&feed);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].before, Some(at(2)));
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            prepared_page(&recorded(0..2), at(2), true),
        );
        chart.set_feed_paused(true);
        frames.run(&mut chart);
        chart.set_feed_paused(false);
        frames.run(&mut chart);
        feed.resolve()
            .send(Ok(Instrument::new("A").with_tick_size(1.0)));
        frames.run(&mut chart);
        feed.page().send(page(bars(5), true));
        frames.run(&mut chart);
        frames.run(&mut chart);
        assert!(footprint_requests(&feed).is_empty());
        assert!(prepared_view(&chart).partial_at(at(2)));
        assert!(prepared_view(&chart).partial_at(at(3)));
        assert!(prepared_view(&chart).span_is_complete(at(0), at(1)));
    }
}

#[test]
fn partial_rows_survive_live_dedup_raw_history_replay_and_return_to_live() {
    for shared in [false, true] {
        for page_first in [false, true] {
            let (feed, mut chart, mut frames) = prepared_chart();
            #[cfg(feature = "studies")]
            chart.add_indicator(
                crate::studies::IndicatorFactory::new()
                    .create("Vol Profile FR")
                    .unwrap(),
            );
            frames.run(&mut chart);
            let sink = feed.sink();
            let live = [
                Tick::new(at(3), 100.0, 11.0, None).with_id(19),
                Tick::new(at(3), 100.0, 13.0, None).with_id(2),
            ];
            if page_first {
                deliver(
                    &feed,
                    &mut chart,
                    &mut frames,
                    partial_page(shared, 0..3, &[1]),
                );
            }
            for trade in &live {
                sink.push_tick(trade.clone());
            }
            frames.run(&mut chart);
            if !page_first {
                deliver(
                    &feed,
                    &mut chart,
                    &mut frames,
                    partial_page(shared, 0..3, &[1]),
                );
            }
            let mut raw = recorded(0..3);
            raw[1].size = 999.0;
            raw.extend(live.iter().cloned());
            feed.trades
                .lock()
                .unwrap()
                .remove(0)
                .send(Ok(TradePage::new(raw, true)));
            sink.push_tick(live[0].clone());
            frames.run(&mut chart);
            let view = prepared_view(&chart);
            assert_eq!(view.bar_at(at(1)).unwrap().unknown, 5.0);
            assert_eq!(view.complete_bar_at(at(3)).unwrap().unknown, 24.0);
            for cutoff in [
                at(0) + TimeDelta::seconds(30),
                at(1) + TimeDelta::seconds(30),
                at(3),
            ] {
                chart.set_replay_time(Some(cutoff));
                frames.run(&mut chart);
                let link = chart.feed_link.as_ref().unwrap();
                let replay = link
                    .footprint(Some(cutoff), chart.bars(SeriesId::MAIN))
                    .unwrap();
                let replay = FootprintView::from(&replay);
                assert!(replay.bar_at(at(1)).is_none());
                assert!(!replay.span_is_complete(at(0), at(2)));
                #[cfg(feature = "studies")]
                {
                    let read = missing_history_input(&chart).footprint_snapshot(at(0));
                    assert!(read.bars(..).all(|bar| bar.time != at(1)));
                    assert!(!read.span_is_complete(at(0), at(2)));
                }
            }
            chart.set_replay_time(None);
            frames.run(&mut chart);
            assert!(prepared_view(&chart).partial_at(at(1)));
            assert_eq!(prepared_view(&chart).bar_at(at(1)).unwrap().unknown, 5.0);
        }
    }
}

#[test]
fn frozen_partial_coverage_is_independent_of_rebinding_the_same_row_owner() {
    let (feed, mut chart, mut frames) = prepared_chart();
    let FootprintBars::Shared(owner) = partial_page(true, 0..3, &[1]).bars else {
        unreachable!()
    };
    let weak = Arc::downgrade(&owner);
    deliver(
        &feed,
        &mut chart,
        &mut frames,
        FootprintPage::partial(
            FootprintBars::Shared(owner.clone()),
            at(3),
            true,
            vec![at(1)],
        ),
    );
    let row = prepared_view(&chart)
        .bar_at(at(1))
        .unwrap()
        .levels
        .get(&100)
        .unwrap() as *const FootprintLevel;
    let mut frozen = chart.export_snapshot(&frames.ctx, &Default::default());
    let old_sink = feed.sink();
    let next = Arc::new(Script::default());
    next.prepared_footprints.store(true, Ordering::Relaxed);
    chart.set_feed(next.clone());
    frames.run(&mut chart);
    next.resolve()
        .send(Ok(Instrument::new("A").with_tick_size(1.0)));
    frames.run(&mut chart);
    next.page().send(page(bars(5), true));
    frames.run(&mut chart);
    frames.run(&mut chart);
    old_sink.push_tick(Tick::new(at(3), 100.0, 999.0, None));
    deliver(
        &next,
        &mut chart,
        &mut frames,
        FootprintPage::partial(FootprintBars::Shared(owner), at(3), true, vec![at(0)]),
    );
    frames.run(&mut frozen);
    assert_eq!(prepared_view(&chart).profile(at(0), at(2)).unknown, 12.0);
    assert_eq!(prepared_view(&frozen).profile(at(0), at(2)).unknown, 10.0);
    assert!(prepared_view(&frozen).partial_at(at(1)));
    assert!(prepared_view(&chart).partial_at(at(0)));
    assert!(!old_sink.is_active());
    assert_eq!(
        prepared_view(&frozen)
            .bar_at(at(1))
            .unwrap()
            .levels
            .get(&100)
            .unwrap() as *const FootprintLevel,
        row
    );
    drop(chart);
    assert!(weak.upgrade().is_some());
    drop(frozen);
    assert!(weak.upgrade().is_none());
}

#[test]
fn stale_partial_replies_cannot_cross_reload_rebind_or_interval_changes() {
    for change in 0..3 {
        let (feed, mut chart, mut frames) = prepared_chart();
        let stale = feed.footprints.lock().unwrap().remove(0);
        let sink = feed.sink();
        match change {
            0 => chart.reload_feed(),
            1 => chart.set_feed(Arc::new(Script::default())),
            _ => chart.set_timeframe(Timeframe::Min5),
        }
        frames.run(&mut chart);
        stale.send(Ok(partial_page(true, 0..3, &[1])));
        sink.push_tick(Tick::new(at(0), 100.0, 999.0, None));
        frames.run(&mut chart);
        assert!(!sink.is_active());
        assert!(
            chart
                .feed_link
                .as_ref()
                .unwrap()
                .footprint
                .as_ref()
                .is_none_or(|flow| flow.view().bar_at(at(1)).is_none())
        );
        assert!(chart.feed.last_error.is_none());
    }
}

#[test]
fn painter_displays_only_explicit_partial_rows_not_ordinary_loss_fragments() {
    use crate::chart::overlays::{FootprintConfig, FootprintMode, render_footprint_read};
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::widget::ChartMapping;
    for partial in [false, true] {
        let (feed, mut chart, mut frames) = prepared_chart();
        let page = prepared_page(&recorded(0..3), at(3), true);
        let page = if partial {
            FootprintPage::partial(page.bars, at(3), true, vec![at(1)])
        } else {
            page
        };
        deliver(&feed, &mut chart, &mut frames, page);
        chart
            .feed_link
            .as_mut()
            .unwrap()
            .footprint
            .as_mut()
            .unwrap()
            .live
            .received_from(at(0) + TimeDelta::seconds(30));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 240.0));
        let mapping = ChartMapping::new(
            rect,
            120.0,
            0,
            2,
            0.0,
            PriceMap::new(
                PriceTransform::default(),
                PriceRange::new(98.0, 104.0),
                0.0,
                240.0,
                false,
            ),
        );
        let config = FootprintConfig {
            modes: vec![FootprintMode::Volume],
            auto_row_height: None,
            value_area: None,
            show_poc: false,
            ..Default::default()
        };
        for seconds in [0, 30] {
            let ohlc: Vec<_> = (0..3)
                .map(|minute| {
                    Bar::new(
                        at(minute) + TimeDelta::seconds(seconds),
                        100.0,
                        100.0,
                        100.0,
                        100.0,
                        0.0,
                    )
                })
                .collect();
            let mut output = frames.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ui| {
                    render_footprint_read(
                        ui.painter(),
                        &mapping,
                        &ohlc,
                        prepared_view(&chart),
                        &config,
                    );
                },
            );
            output.textures_delta.clear();
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            assert!(texts.contains(&"5"), "admitted rows stay visible");
            assert!(texts.contains(&"7"), "complete neighbors stay visible");
            assert!(
                !texts.contains(&"3"),
                "ordinary join fragments stay hidden, partial={partial}, stamp=:{seconds}"
            );
            assert_eq!(texts.contains(&"Partial data"), partial, "stamp=:{seconds}");
        }
        assert_eq!(
            prepared_view(&chart).profile(at(0), at(2)).unknown,
            if partial { 7.0 } else { 12.0 }
        );
    }
}

#[test]
fn partial_footprint_tooltip_respects_the_hovered_layer() {
    use crate::chart::overlays::{FootprintConfig, FootprintMode, render_footprint_read};
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::widget::ChartMapping;
    let (feed, mut chart, mut frames) = prepared_chart();
    deliver(
        &feed,
        &mut chart,
        &mut frames,
        partial_page(true, 0..3, &[1]),
    );
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 240.0));
    let map = ChartMapping::new(
        rect,
        120.0,
        0,
        2,
        0.0,
        PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(98.0, 104.0),
            0.0,
            240.0,
            false,
        ),
    );
    let bars = [0, 1, 2].map(|i| Bar::new(at(i), 100.0, 100.0, 100.0, 100.0, 1.0));
    let config = FootprintConfig {
        modes: vec![FootprintMode::Volume],
        auto_row_height: None,
        ..Default::default()
    };
    let row = egui::pos2(map.idx_to_x(1), map.price_to_y(100.0));
    let badge = rect.right_top() + egui::vec2(-20.0, 12.0);
    let away = rect.left_top() + egui::vec2(8.0, 8.0);
    for (pointer, covered, expected) in [
        (away, false, false),
        (row, false, true),
        (row, true, false),
        (away, true, false),
        (badge, true, false),
        (badge, false, true),
        (away, false, false),
    ] {
        let mut details = false;
        // A newly opened tooltip or modal measures itself before painting.
        for _ in 0..3 {
            let mut output = frames.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    render_footprint_read(
                        ui.painter(),
                        &map,
                        &bars,
                        prepared_view(&chart),
                        &config,
                    );
                    if covered {
                        egui::Modal::new(egui::Id::unique("cover")).show(ui.ctx(), |ui| {
                            ui.set_min_size(egui::vec2(440.0, 220.0));
                        });
                    }
                },
            );
            details = output.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Text(t)
                if t.galley.text().starts_with("Partial bars show known executions"))
            });
            output.textures_delta.clear();
        }
        assert_eq!(details, expected, "pointer={pointer:?}, covered={covered}");
    }
}

#[test]
fn partial_marker_replaces_poc_value_area_and_imbalance_highlights() {
    use crate::chart::overlays::{
        FootprintColor, FootprintConfig, FootprintMode, render_footprint_read,
    };
    use crate::model::OrderSide;
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::widget::ChartMapping;
    use egui::{Color32, Shape};
    let mut trades = Vec::new();
    for minute in 0..2 {
        // POC 102; the two-row value area spans 102–104 (edges 101.5/104.5).
        // Both diagonal imbalances are at 102.
        for (price, sell, buy) in [
            (104.0, 10.0, 50.0),
            (103.0, 10.0, 10.0),
            (102.0, 50.0, 50.0),
            (101.0, 10.0, 10.0),
            (100.0, 30.0, 10.0),
        ] {
            for (size, side) in [(sell, OrderSide::Sell), (buy, OrderSide::Buy)] {
                trades.push(Tick::new(at(minute), price, size, Some(side)));
            }
        }
    }
    for shared in [false, true] {
        let (feed, mut chart, mut frames) = prepared_chart();
        let FootprintBars::Owned(rows) = prepared_page(&trades, at(2), true).bars else {
            unreachable!()
        };
        let rows = if shared {
            FootprintBars::Shared(Arc::new(rows))
        } else {
            FootprintBars::Owned(rows)
        };
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            FootprintPage::partial(rows, at(2), true, vec![at(0)]),
        );
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 320.0));
        let mapping = ChartMapping::new(
            rect,
            240.0,
            0,
            0,
            0.0,
            PriceMap::new(
                PriceTransform::default(),
                PriceRange::new(98.0, 106.0),
                0.0,
                320.0,
                false,
            ),
        );
        for color_by in [FootprintColor::VolumeSteps, FootprintColor::Imbalance] {
            let config = FootprintConfig {
                modes: vec![FootprintMode::BidAsk],
                auto_row_height: None,
                profile: false,
                show_poc: true,
                value_area: Some(0.7),
                show_imbalance: true,
                color_by,
                text_color: Color32::from_rgb(1, 2, 3),
                neutral_color: Color32::from_rgb(61, 73, 89),
                imbalance_ask_color: Some(Color32::from_rgb(151, 37, 211)),
                imbalance_bid_color: Some(Color32::from_rgb(19, 209, 229)),
                ..Default::default()
            };
            assert_eq!(
                prepared_view(&chart).bar_at(at(0)).unwrap().imbalance(
                    102,
                    config.imbalance_ratio,
                    config.diagonal,
                    config.imbalance_min_volume,
                ),
                (true, true),
                "exercise the two-sided imbalance fill, not only one-sided highlights"
            );
            for seconds in [0, 30] {
                for minute in 0..2 {
                    let partial = minute == 0;
                    let ohlc = [Bar::new(
                        at(minute) + TimeDelta::seconds(seconds),
                        101.0,
                        104.0,
                        100.0,
                        103.0,
                        240.0,
                    )];
                    let mut output = frames.ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(rect),
                            ..Default::default()
                        },
                        |ui| {
                            render_footprint_read(
                                ui.painter(),
                                &mapping,
                                &ohlc,
                                prepared_view(&chart),
                                &config,
                            )
                        },
                    );
                    output.textures_delta.clear();
                    let mesh_has = |color| {
                        output.shapes.iter().any(|s| matches!(
                        &s.shape, Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color == color)
                    ))
                    };
                    assert_eq!(
                        output.shapes.iter().any(|s| matches!(
                            &s.shape, Shape::Text(text) if text.galley.text() == "Partial data"
                        )),
                        partial
                    );
                    let steps = color_by == FootprintColor::VolumeSteps;
                    let poc = if steps {
                        mesh_has(config.text_color)
                    } else {
                        output.shapes.iter().any(|s| {
                            matches!(
                                &s.shape, Shape::Rect(r) if r.stroke.color == config.text_color
                            )
                        })
                    };
                    assert_eq!(poc, !partial, "POC: {color_by:?}, stamp=:{seconds}");
                    let area =
                        if steps {
                            output.shapes.iter().any(|s| matches!(
                            &s.shape, Shape::LineSegment { points, stroke }
                                if stroke.color == config.text_color
                                    && (points[0].y - mapping.price_to_y(101.5)).abs() <= 1.0
                        ))
                        } else {
                            mesh_has(config.neutral_color.gamma_multiply(0.12))
                        };
                    assert_eq!(area, !partial, "value area: {color_by:?}, stamp=:{seconds}");
                    for color in [
                        config.imbalance_ask_color.unwrap(),
                        config.imbalance_bid_color.unwrap(),
                    ] {
                        let color = if steps {
                            color
                        } else {
                            color.gamma_multiply(0.5)
                        };
                        assert_eq!(
                            mesh_has(color),
                            !partial,
                            "imbalance: {color_by:?}, stamp=:{seconds}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn chart_paints_an_entirely_partial_page_without_fallback_candles() {
    for seconds in [0, 30] {
        let feed = Arc::new(Script::default());
        feed.prepared_footprints.store(true, Ordering::Relaxed);
        let mut chart = fed(&feed, Some("A"));
        chart.set_chart_type(ChartType::VolumeFootprint);
        let mut frames = Frames::new();
        frames.run(&mut chart);
        feed.resolve()
            .send(Ok(Instrument::new("A").with_tick_size(1.0)));
        frames.run(&mut chart);
        let mut ohlc = bars(5);
        // Unique extremes identify a fallback candle at the marked bar independently
        // of the timestamp alignment, volume bars and the last-price line.
        ohlc[4].high = 110.0;
        ohlc[4].low = 90.0;
        for bar in &mut ohlc {
            bar.time += TimeDelta::seconds(seconds);
        }
        feed.page().send(page(ohlc, true));
        frames.run(&mut chart);
        frames.run(&mut chart);
        let page = prepared_page(&[Tick::new(at(4), 104.0, 777.0, None)], at(5), true);
        deliver(
            &feed,
            &mut chart,
            &mut frames,
            FootprintPage::partial(page.bars, at(5), true, vec![at(4)]),
        );
        chart.set_chart_type_params(crate::model::ChartTypeParams {
            footprint_modes: vec![crate::model::FootprintMode::Volume],
            footprint_row_ticks: 1,
            footprint_poc: false,
            ..Default::default()
        });
        chart.apply_synced_time_scale(160.0, 1.0);
        let painted = shapes(&frames.ctx, &mut chart, 1.0, Vec::new());
        for label in ["777", "Partial data"] {
            assert!(painted.iter().any(|shape| matches!(shape,
                egui::Shape::Text(text) if text.galley.text() == label)));
        }
        assert_eq!(prepared_view(&chart).profile(at(0), at(4)).unknown, 0.0);
        let colors = [chart.config().bullish_color, chart.config().bearish_color];
        let ys = colors.map(|color| candle_ys(&painted, color)).concat();
        let mapping = chart.get_chart_mapping();
        for price in [90.0, 110.0] {
            let y = mapping.price_to_y(price);
            assert!(
                ys.iter().all(|at| (at - y).abs() >= 1.0),
                "no fallback candle at the marked bar: price={price}, stamp=:{seconds}"
            );
        }
        // Positive control: the same bar really paints those extremes as a candle.
        chart.set_chart_type(ChartType::Candles);
        let candles = shapes(&frames.ctx, &mut chart, 2.0, Vec::new());
        let ys = colors.map(|color| candle_ys(&candles, color)).concat();
        let mapping = chart.get_chart_mapping();
        for price in [90.0, 110.0] {
            let y = mapping.price_to_y(price);
            assert!(
                ys.iter().any(|at| (at - y).abs() < 1.0),
                "candle control: price={price}, stamp=:{seconds}"
            );
        }
    }
}

#[cfg(feature = "timezones")]
#[test]
fn partial_trading_dates_are_sealed_and_raw_replay_excludes_their_evening_executions() {
    use crate::model::{Session, SessionWindow, TimezoneId};
    use chrono::{NaiveTime, Weekday::*};
    for (closed, seed_boundary) in [(false, false), (true, false), (true, true)] {
        let chicago = TimezoneId::named("America/Chicago").unwrap();
        let hour = |hour| NaiveTime::from_hms_opt(hour, 0, 0).unwrap();
        let futures = Instrument::new("ES")
            .with_tick_size(1.0)
            .with_time_zone(chicago.clone())
            .with_session(Session::new([SessionWindow::new(
                [Mon, Tue, Wed, Thu, Fri],
                hour(17),
                hour(16),
            )]));
        let feed = Arc::new(Script::default());
        feed.prepared_footprints.store(true, Ordering::Relaxed);
        let mut chart = fed(&feed, Some("ES"));
        chart.chart_options.time_scale.timezone = crate::scales::TimezoneMode::Exchange(chicago);
        chart.set_timeframe(Timeframe::Day1);
        chart.set_chart_type(ChartType::VolumeFootprint);
        let mut frames = Frames::new();
        frames.run(&mut chart);
        for _ in 0..2 {
            feed.resolve().send(Ok(futures.clone()));
            frames.run(&mut chart);
            feed.page().send(page(Vec::new(), true));
            frames.run(&mut chart);
            frames.run(&mut chart);
        }
        // Tuesday's midnight label is still inside its trading session, not its close.
        let cutoff = "2024-01-09T06:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let clock = chart.feed_link.as_ref().unwrap().clock.clone();
        let evening = Tick::new(
            cutoff - TimeDelta::hours(if closed { 30 } else { 6 }),
            100.0,
            3.0,
            None,
        );
        let marked = clock.instant_open(evening.ts);
        let next = Tick::new(cutoff - TimeDelta::hours(6), 100.0, 9.0, None);
        let complete = clock.instant_open(next.ts);
        let mut flow = Footprint::new(clock.clone(), 1.0, 1).unwrap();
        flow.push(&evening).unwrap();
        if seed_boundary {
            flow.push(&next).unwrap();
            feed.trades
                .lock()
                .unwrap()
                .pop()
                .unwrap()
                .send(Ok(TradePage::new(
                    vec![
                        evening.clone(),
                        next.clone(),
                        Tick::new(cutoff, 100.0, 7.0, None),
                    ],
                    true,
                )));
            frames.run(&mut chart);
        }
        let answer = FootprintPage::partial(
            FootprintBars::Shared(Arc::new(flow.bars().values().cloned().collect::<Vec<_>>())),
            cutoff,
            true,
            vec![marked],
        );
        feed.footprints
            .lock()
            .unwrap()
            .pop()
            .unwrap()
            .send(Ok(answer));
        frames.run(&mut chart);
        if !closed {
            assert!(matches!(
                chart.feed.last_error,
                Some(FeedError::InvalidData(_))
            ));
            continue;
        }
        assert!(
            chart.feed.last_error.is_none(),
            "{:?}",
            chart.feed.last_error
        );
        assert!(prepared_view(&chart).partial_at(marked));
        if seed_boundary {
            assert_eq!(
                prepared_view(&chart)
                    .complete_bar_at(complete)
                    .unwrap()
                    .unknown,
                16.0,
                "the unmarked pre-cutoff prefix joins the held boundary execution"
            );
            feed.sink()
                .push_tick(Tick::new(cutoff + TimeDelta::seconds(1), 100.0, 11.0, None));
            frames.run(&mut chart);
            assert_eq!(
                prepared_view(&chart)
                    .complete_bar_at(complete)
                    .unwrap()
                    .unknown,
                27.0,
                "later live trades retain the unmarked prepared prefix"
            );
            assert_eq!(prepared_view(&chart).bar_at(marked).unwrap().unknown, 3.0);
        }
        if !seed_boundary {
            feed.trades
                .lock()
                .unwrap()
                .pop()
                .unwrap()
                .send(Ok(TradePage::new(vec![evening, next], true)));
            frames.run(&mut chart);
        }
        let link = chart.feed_link.as_ref().unwrap();
        let replay = link
            .footprint(Some(cutoff), chart.bars(SeriesId::MAIN))
            .unwrap();
        let view = FootprintView::from(&replay);
        assert!(
            view.bar_at(marked).is_none(),
            "raw history must not repair the marked date"
        );
        assert!(!view.span_is_complete(marked, marked));
        assert_eq!(view.complete_bar_at(complete).unwrap().unknown, 9.0);
        assert!(view.span_is_complete(complete, complete));
    }
}
