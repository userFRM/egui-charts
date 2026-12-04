//! Compact, deterministic workloads. Zero measured frames retain the same setup and warm-up
//! so Cachegrind can subtract their instructions from a measured run.

use egui::{pos2, vec2};
use egui_charts::studies::{EMA, Indicator, RSI, SMA};
use egui_charts::widget::SeriesId;
use std::hint::black_box;

pub fn run(name: &str, frames: usize) {
    if name.starts_with("profiles-") {
        profiles(name, frames);
        return;
    }
    if name == "session-resample" {
        use chrono::{Duration, NaiveTime, Weekday::*};
        use egui_charts::data::resample;
        use egui_charts::model::{Bar, BarClock, Session, SessionWindow, Timeframe, TimezoneId};

        let source = BarClock::new(Timeframe::Hour1).with_session(
            TimezoneId::named("America/New_York").unwrap(),
            Session::new([SessionWindow::new(
                [Mon, Tue, Wed, Thu, Fri],
                NaiveTime::from_hms_opt(9, 30, 0).unwrap(),
                NaiveTime::from_hms_opt(16, 0, 0).unwrap(),
            )]),
            false,
        );
        let start = "2024-07-08T13:30:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap();
        let data: Vec<_> = (0..4)
            .flat_map(|week| (0..5).map(move |day| week * 7 + day))
            .flat_map(|day| {
                (0..7).map(move |hour| start + Duration::days(day) + Duration::hours(hour))
            })
            .map(|time| Bar::new(time, 100.0, 101.0, 99.0, 100.0, 1.0))
            .collect();
        // Include each day's shortened 15:30 bar as well as its regular hourly bars.
        for _ in 0..1 + frames {
            let output = resample(black_box(&data), source.clone(), Timeframe::Day1).unwrap();
            assert_eq!(output.len(), 20);
            black_box(output);
        }
        return;
    }
    if name == "trade-replay" {
        let fills: Vec<_> = (0..100_000)
            .map(|id| {
                egui_charts::model::Tick::new(
                    chrono::DateTime::from_timestamp(id, 0).unwrap(),
                    100.0,
                    1.0,
                    None,
                )
                .with_id(id as u64)
            })
            .collect();
        let mut replay = fills.clone();
        replay.extend(fills.iter().cloned().map(|fill| {
            let id = fill.id.unwrap();
            fill.with_aggressor_order_id(id + 1)
        }));
        let aggregate = |fills: &[_]| {
            egui_charts::data::aggregate_trades(
                black_box(fills),
                egui_charts::model::Timeframe::Min1,
            )
            .unwrap()
        };
        let expected = aggregate(&fills);
        for _ in 0..frames {
            assert_eq!(aggregate(&replay), expected);
        }
        return;
    }
    if name == "depth" {
        depth(frames);
        return;
    }
    if matches!(
        name,
        "depth-history" | "depth-history-grouped" | "order-history"
    ) {
        depth_history(
            frames,
            name == "order-history",
            name == "depth-history-grouped",
        );
        return;
    }
    if name == "breadth-update" {
        breadth_update(frames);
        return;
    }
    if name == "bubbles" {
        // One 390 bar session on an exchange clock, whose bar opens are costly to look up.
        let count = 23_400;
        let mut chart = super::bubble_chart(count, true);
        let samples = super::frame::run(vec2(1440.0, 900.0), pos2(700.0, 400.0), frames, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                chart.show(ui);
            });
        });
        black_box(samples);
        assert_eq!(
            chart.trades(SeriesId::MAIN).count(),
            count as usize,
            "every trade reaches the chart"
        );
        return;
    }
    if name == "bar-limit" {
        // Built-in studies only: a host study waits for its next full recompute by measured
        // time, which would change the instruction count from run to run.
        let mut chart = super::limited_chart(false);
        let mut last = super::example::sample_bar(super::BAR_LIMIT - super::frame::WARMUP - 1, 0);
        let samples = super::frame::run(vec2(1440.0, 900.0), pos2(700.0, 350.0), frames, |ui| {
            // A frame whose first pass is discarded runs this twice but takes one bar.
            if ui.ctx().current_pass_index() == 0 {
                last.time += chrono::Duration::minutes(1);
                chart.update(SeriesId::MAIN, last.clone());
            }
            egui::CentralPanel::default().show(ui, |ui| {
                chart.show(ui);
            });
        });
        black_box(samples);
        assert_eq!(
            chart.bars(SeriesId::MAIN).len() < super::BAR_LIMIT,
            frames > 0,
            "only the measured frames evict"
        );
        return;
    }
    let bars = match name {
        "frame-1000" => 1_000,
        "frame-1000000" => 1_000_000,
        "frame-100000" | "heikin" | "tick" | "tick-studies" | "append" | "append-studies"
        | "studies" | "drawings" | "markers" | "events" => 100_000,
        _ => panic!("unknown regression scenario: {name}"),
    };
    if name == "studies" {
        let data: Vec<_> = (0..bars)
            .map(|i| super::example::sample_bar(i, 0))
            .collect();
        let mut studies: [Box<dyn Indicator>; 3] = [
            Box::new(SMA::new(20)),
            Box::new(EMA::new(20)),
            Box::new(RSI::new(14)),
        ];
        // Keep allocation and initial calculation in both runs.
        for _ in 0..1 + frames {
            for study in &mut studies {
                study.calculate(black_box(&data));
                black_box(study.values());
            }
        }
        return;
    }
    let mut chart = super::chart(&super::Scenario {
        name: "regression",
        bars,
        visible: 200,
        charts: 1,
        columns: 1,
        studies: false,
        drawings: if name == "drawings" {
            super::Drawings::InView
        } else {
            super::Drawings::None
        },
        min_bar_spacing: 0.5,
        chart_type: egui_charts::ChartType::Candles,
        annotations: match name {
            "markers" => super::Annotations::Markers,
            "events" => super::Annotations::Events,
            _ => super::Annotations::None,
        },
    });
    let mut config = chart.config().clone();
    config.show_volume = false;
    chart.update_config(config);
    if name.ends_with("-studies") {
        chart.add_indicator(Box::new(SMA::new(20)));
        chart.add_indicator(Box::new(EMA::new(20)));
        chart.add_indicator(Box::new(RSI::new(14)));
    }
    if name == "heikin" {
        chart.set_chart_type(egui_charts::ChartType::Heikin);
    }
    let mut last = super::example::sample_bar(bars - 1, 0);
    let mut tick = 0;
    let samples = super::frame::run(vec2(1440.0, 900.0), pos2(700.0, 350.0), frames, |ui| {
        if name.starts_with("tick") || name.starts_with("append") {
            if name.starts_with("append") {
                last.time += chrono::Duration::minutes(1);
            }
            last.close += if tick % 2 == 0 { 0.01 } else { -0.01 };
            last.high = last.high.max(last.close);
            last.low = last.low.min(last.close);
            chart.update(SeriesId::MAIN, last.clone());
            tick += 1;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            chart.show(ui);
        });
    });
    black_box(samples);
    assert_eq!(
        chart.indicators().count(),
        if name.ends_with("-studies") { 3 } else { 0 },
        "the workload must contain only the requested studies"
    );
}

/// Trending prices force equal-row boundaries and whole-tick heights to change.
fn profiles(name: &str, frames: usize) {
    use egui_charts::model::{Bar, Instrument};
    use egui_charts::studies::{
        VolProfileAnchored, VolProfileAutoAnchored, VolProfileFixed, VolProfilePeriodic,
        VolProfileSession, VolProfileVisible,
    };

    let count = name.rsplit('-').next().unwrap().parse::<usize>().unwrap();
    let calculate = name.starts_with("profiles-calculate-");
    let mut data: Vec<_> = (0..count)
        .map(|i| {
            let p = 100.0 + i as f64 * 0.004 + (i as f64 * 0.37).sin() * 0.3;
            Bar::new(
                chrono::DateTime::UNIX_EPOCH + chrono::Duration::minutes(i as i64),
                p,
                p + 0.05,
                p - 0.05,
                p + 0.01,
                100.0 + (i % 7) as f64,
            )
        })
        .collect();
    let mut configured = Vec::new();
    for tick in [None, Some(0.01)] {
        let mut instrument = Instrument::new("BENCH");
        instrument.tick_size = tick;
        let studies: [Box<dyn Indicator>; 6] = [
            Box::new(VolProfileAnchored::default()),
            Box::new(VolProfileAutoAnchored::default()),
            Box::new(VolProfileFixed::default()),
            Box::new(VolProfilePeriodic::default()),
            Box::new(VolProfileSession::default()),
            Box::new(VolProfileVisible::default()),
        ];
        for mut study in studies {
            study.set_instrument(Some(&instrument));
            study.set_visible_range(0..count);
            study.calculate(&data);
            configured.push(study);
        }
    }
    // Finish setup before any measured update can change later setup's allocator state.
    for _ in 0..frames {
        for study in &mut configured {
            if calculate {
                study.calculate(black_box(&data));
            } else {
                data[count - 1].close += 0.001;
                study.update(black_box(&data), count - 1);
            }
            black_box(study.values());
        }
    }
}

/// Live updates of market breadth studies on 20,000 daily bars of each auxiliary series, which
/// reuse the dates and totals from their full histories: the adjusted line, which also reads
/// unchanged issues, and the ratio with its original calculation.
fn breadth_update(frames: usize) {
    use egui_charts::data::StudyData;
    use egui_charts::model::{Bar, BarClock, Timeframe};
    use egui_charts::studies::{AdvanceDeclineLine, AdvanceDeclineRatio, InputValue};

    let bars: Vec<_> = (0..20_000)
        .map(|i| {
            Bar::new(
                chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(i),
                10.0,
                10.0,
                10.0,
                10.0,
                1.0,
            )
        })
        .collect();
    let clock = BarClock::new(Timeframe::Day1);
    let mut original = AdvanceDeclineRatio::default();
    original
        .set_input("original_calculation", InputValue::Toggle(true))
        .unwrap();
    let mut studies: [Box<dyn Indicator>; 2] =
        [Box::new(AdvanceDeclineLine::default()), Box::new(original)];
    let sources: Vec<Vec<_>> = studies
        .iter()
        .map(|study| {
            study
                .data_requests()
                .into_iter()
                .map(|request| StudyData {
                    request,
                    bars: &bars,
                    clock: clock.clone(),
                    instrument: None,
                    timeframe: Timeframe::Day1,
                    chart: None,
                })
                .collect()
        })
        .collect();
    for (study, sources) in studies.iter_mut().zip(&sources) {
        study.set_bar_clock(&clock);
        study.update_data(&bars, 0, sources);
    }
    // Each update starts at the last bar, as a live update of the chart's last bar does.
    for _ in 0..frames {
        for (study, sources) in studies.iter_mut().zip(&sources) {
            study.update_data(black_box(&bars), bars.len() - 1, sources);
            black_box(study.values());
        }
    }
    let last = bars.len() - 1;
    // Equal counts: net advances of zero keep the line at zero, and the ratio is one.
    assert_eq!(studies[0].values().value(0, last), Some(0.0));
    assert_eq!(studies[1].values().value(0, last), Some(1.0));
}

/// Small updates near the touch and a best-first batch that exceeds the book's bound.
fn depth(frames: usize) {
    use egui_charts::data::{Datafeed, HistoryPage, HistoryRequest, Reply, Sink, Subscription};
    use egui_charts::model::{Instrument, OrderBook, OrderBookLevel, Timeframe};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Feed(Mutex<Option<Sink>>);
    impl Datafeed for Feed {
        fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
            reply.send(Ok(Instrument::new(symbol).with_tick_size(1.0)));
        }
        fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
            let mut page = HistoryPage::default();
            page.bars = (0..200).map(|i| super::example::sample_bar(i, 0)).collect();
            page.end_of_history = true;
            reply.send(Ok(page));
        }
        fn subscribe(&self, subscription: Subscription) {
            *self.0.lock().unwrap() = Some(subscription.sink);
        }
    }
    let feed = Arc::new(Feed::default());
    let mut chart = egui_charts::ChartBuilder::new()
        .with_symbol("DEPTH")
        .with_timeframe(Timeframe::Min1)
        .with_feed(feed.clone())
        .build();
    let level = |price| OrderBookLevel {
        price,
        size: 1.0,
        order_cnt: None,
    };
    let snapshot = OrderBook {
        ts: chrono::DateTime::UNIX_EPOCH,
        symbol: "DEPTH".into(),
        bids: (0..1000).map(|i| level(1000.0 - i as f64)).collect(),
        asks: (0..1000).map(|i| level(1001.0 + i as f64)).collect(),
    };
    let mut small = OrderBook {
        bids: snapshot.bids[..8].to_vec(),
        asks: snapshot.asks[..8].to_vec(),
        ..snapshot.clone()
    };
    let oversized = OrderBook {
        bids: (1..=20_000).map(|i| level(-(i as f64))).collect(),
        asks: Vec::new(),
        ..snapshot.clone()
    };
    let mut sequence = 0;
    let samples = super::frame::run(vec2(1440.0, 900.0), pos2(700.0, 350.0), frames, |ui| {
        if let Some(sink) = feed.0.lock().unwrap().as_ref() {
            sequence += 1;
            sink.push_depth_snapshot(sequence, snapshot.clone());
            for i in 0..100 {
                for level in small.bids.iter_mut().chain(&mut small.asks) {
                    level.size = 1.0 + (i % 2) as f64;
                }
                sequence += 1;
                sink.push_depth_delta(sequence, &small);
            }
            sequence += 1;
            sink.push_depth_delta(sequence, &oversized);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            chart.show(ui);
        });
    });
    if !samples.is_empty() {
        let mean = samples
            .iter()
            .map(|sample| sample.frame.as_secs_f64())
            .sum::<f64>()
            * 1e6
            / samples.len() as f64;
        println!("depth: {mean:.2} us/frame");
    }
    black_box(samples);
}

/// Depth updates into a liquidity heatmap chart: aggregate deltas, or order events with
/// `orders`, so per-update work on the whole book or the whole order queue shows. With
/// `grouped`, one delta per measured frame changes all 10,000 levels of a book that fills one
/// row, so work per changed level on that whole row shows.
fn depth_history(frames: usize, orders: bool, grouped: bool) {
    use egui_charts::data::{
        Datafeed, DepthHistory, DepthHistoryConfig, HistoryPage, HistoryRequest, OrderEvent,
        OrderFilter, Reply, RestingOrder, Sink, Subscription,
    };
    use egui_charts::model::{Instrument, OrderBook, OrderBookLevel, OrderSide, Timeframe};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Feed(Mutex<Option<Sink>>);
    impl Datafeed for Feed {
        fn resolve(&self, symbol: &str, reply: Reply<Instrument>) {
            reply.send(Ok(Instrument::new(symbol).with_tick_size(1.0)));
        }
        fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
            let mut page = HistoryPage::default();
            page.bars = (0..200).map(|i| super::example::sample_bar(i, 0)).collect();
            page.end_of_history = true;
            reply.send(Ok(page));
        }
        fn subscribe(&self, subscription: Subscription) {
            *self.0.lock().unwrap() = Some(subscription.sink);
        }
    }
    let feed = Arc::new(Feed::default());
    let mut chart = egui_charts::ChartBuilder::new()
        .with_symbol("DEPTH")
        .with_timeframe(Timeframe::Min1)
        .with_feed(feed.clone())
        .build();
    let mut config = DepthHistoryConfig::default();
    config.orders = orders.then(OrderFilter::default);
    if grouped {
        config.ticks_per_row = 10_000;
    }
    chart.set_depth_history(Some(DepthHistory::new(config).unwrap()));
    chart.set_liquidity_heatmap(true);
    let level = |price, size| OrderBookLevel {
        price,
        size,
        order_cnt: None,
    };
    let start = chrono::DateTime::UNIX_EPOCH;
    let mut changes = OrderBook {
        ts: start,
        symbol: "DEPTH".into(),
        bids: (0..100).map(|i| level(1000.0 - i as f64, 10.0)).collect(),
        asks: (0..100).map(|i| level(1001.0 + i as f64, 10.0)).collect(),
    };
    if grouped {
        changes.bids = (0..10_000).map(|i| level(i as f64, 10.0)).collect();
        changes.asks.clear();
    }
    let resting = |id: u64| {
        let (side, price) = if id.is_multiple_of(2) {
            (OrderSide::Buy, 1000.0 - (id % 200) as f64 / 2.0)
        } else {
            (OrderSide::Sell, 1001.0 + (id % 200) as f64 / 2.0)
        };
        RestingOrder::new(id, side, price, 1.0)
    };
    let mut sequence = 0;
    let mut frame = 0;
    let mut initialized = false;
    let samples = super::frame::run(vec2(1440.0, 900.0), pos2(700.0, 350.0), frames, |ui| {
        frame += 1;
        if let Some(sink) = feed.0.lock().unwrap().as_ref() {
            if !initialized {
                if orders {
                    sink.push_order_snapshot(0, start, (0..2000).map(resting).collect());
                } else {
                    sink.push_depth_snapshot(0, changes.clone());
                }
                initialized = true;
            }
            // One second of updates per frame, so each frame also closes a column.
            let count = if grouped {
                i64::from(frame > super::frame::WARMUP)
            } else if orders {
                200
            } else {
                1000
            };
            for _ in 0..count {
                sequence += 1;
                let ts = start + chrono::TimeDelta::milliseconds(sequence as i64 * 1000 / count);
                if orders {
                    let event = OrderEvent::Modify {
                        id: sequence as u64 % 2000,
                        price: None,
                        size: Some(1.0 + (sequence % 5) as f64),
                        keep_priority: true,
                    };
                    sink.push_order_event(sequence as u64, ts, event);
                } else if grouped {
                    changes.ts = ts;
                    for level in &mut changes.bids {
                        level.size = 1.0 + (sequence % 7) as f64;
                    }
                    sink.push_depth_delta(sequence as u64, &changes);
                } else {
                    let price = 1000.0 - (sequence % 100) as f64;
                    changes.ts = ts;
                    changes.bids.clear();
                    changes.bids.push(level(price, 1.0 + (sequence % 7) as f64));
                    changes.asks.clear();
                    sink.push_depth_delta(sequence as u64, &changes);
                }
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            chart.show(ui);
        });
    });
    black_box(samples);
}
