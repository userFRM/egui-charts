use super::*;
use crate::studies::{IndicatorFactory, StudyTemplate};
use InputValue::{Choice, Length, Toggle};

fn fixture() -> (
    OptionsVolumeProfile,
    IndicatorFactory,
    ChainFeed,
    Vec<OptionQuote>,
) {
    let feed = ChainFeed::default();
    let expiry = Utc::now().date_naive().succ_opt().unwrap();
    let time = expiry.and_hms_opt(0, 0, 0).unwrap().and_utc();
    let chain = OptionChain::new(
        &feed,
        OptionChainQuery::new("SAMPLE", expiry..=expiry),
        || {},
    )
    .unwrap();
    let spot = 102.5;
    let rows: Vec<_> = [
        (105., [5., 1.], [2., 2.]),
        (95., [8., 2.], [1., 3.]),
        (100., [1., 10.], [6., 1.]),
    ]
    .into_iter()
    .flat_map(|(strike, oi, volume)| {
        [OptionKind::Call, OptionKind::Put]
            .into_iter()
            .enumerate()
            .map(move |(i, kind)| {
                let mut q =
                    OptionQuote::new(format!("{strike}-{kind:?}"), expiry, strike, kind, time);
                q.underlying_price = Some(spot);
                q.multiplier = Some(1.0);
                q.gamma = Some(100. / (spot * spot));
                q.open_interest = Some(oi[i]);
                q.volume = Some(volume[i]);
                q
            })
    })
    .collect();
    feed.0
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .push(rows.clone())
        .unwrap();
    let factory = profile_factory(chain.clone(), vec![expiry]);
    let mut study = edge_profile(chain, "SAMPLE", vec![expiry]).unwrap();
    study
        .set_input("measure_label", InputValue::Text("Gamma exposure".into()))
        .unwrap();
    study.calculate(&[Bar::whitespace(time)]);
    (study, factory, feed, rows)
}

fn whole(value: f64) -> i32 {
    assert!((value - value.round()).abs() < 1e-8);
    value.round() as i32
}

fn visible(study: &dyn Indicator) -> Option<Vec<Option<i32>>> {
    let plot = study.volume_profiles(0..1).remove(0);
    let exposure = plot.profile.exposure.as_ref().unwrap();
    let curve = exposure.cumulative.as_ref()?;
    Some(
        (0..exposure.rows.len())
            .map(|i| curve.values.get(curve.first + i).copied().map(whole))
            .collect(),
    )
}

#[test]
fn cumulative_net_uses_the_full_ladder_before_clipping_and_restores() {
    let (mut study, factory, _, _) = fixture();
    assert_eq!(visible(&study), None);
    let levels = |s: &dyn Indicator| [3, 4, 5].map(|n| s.plot_value(n, 0));
    let before = levels(&study);
    study.set_input("gamma_cumulative", Toggle(true)).unwrap();
    for (weight, sums) in [(0, [6, -3, 1]), (1, [-2, 3, 3])] {
        study.set_input("gamma_weight", Choice(weight)).unwrap();
        study.set_input("strikes_around_price", Length(0)).unwrap();
        assert_eq!(visible(&study).unwrap(), sums.map(Some));
        assert_eq!(study.plot_value(2, 0).map(whole), Some(sums[2]));
        study.set_input("strikes_around_price", Length(1)).unwrap();
        for sides in [0, 1] {
            study.set_input("gamma_sides", Choice(sides)).unwrap();
            assert_eq!(
                visible(&study).unwrap(),
                sums[1..].iter().copied().map(Some).collect::<Vec<_>>()
            );
            assert_eq!(levels(&study), before);
        }
    }
    let mut saved = StudyTemplate::from_study(&study);
    assert_eq!(
        visible(&*saved.create_with(&factory).unwrap()).unwrap(),
        [Some(3), Some(3)]
    );
    saved.inputs.retain(|(id, _)| id != "gamma_cumulative");
    assert_eq!(visible(&*saved.create_with(&factory).unwrap()), None);
}

#[test]
fn cumulative_net_stops_at_missing_inputs_even_when_no_bar_survives() {
    let (mut study, _, feed, mut rows) = fixture();
    let sink = feed.0.lock().unwrap().clone().unwrap();
    study.set_input("gamma_cumulative", Toggle(true)).unwrap();
    rows.last_mut().unwrap().volume = None;
    sink.push(rows.clone()).unwrap();
    assert_eq!(visible(&study).unwrap(), [Some(6), Some(-3), Some(1)]);
    study.set_input("gamma_weight", Choice(1)).unwrap();
    assert_eq!(visible(&study).unwrap(), [Some(-2), None, None]);
    study.set_input("gamma_weight", Choice(0)).unwrap();
    rows.last_mut().unwrap().gamma = None;
    sink.push(rows.clone()).unwrap();
    assert_eq!(visible(&study).unwrap(), [Some(6), None, None]);
    rows[4].gamma = None;
    sink.push(rows).unwrap();
    assert_eq!(visible(&study).unwrap(), [Some(6), None]);
}

#[test]
fn cumulative_net_uses_provider_net_and_never_guesses_an_unlocated_omission() {
    let (study, _, feed, rows) = fixture();
    let expiry = rows[0].expiry;
    let query = OptionExposureQuery::new("SAMPLE", expiry..=expiry, OptionExposureKind::Gamma);
    let handle = OptionExposureHandle::new(&feed, query, || {}).unwrap();
    let mut row = OptionExposureRow::new(expiry, 100.);
    row.net = Some(-7.);
    let mut snapshot =
        OptionExposure::new(OptionExposureKind::Gamma, rows[0].time, "units", vec![row]);
    snapshot.zero_gamma = Some(103.);
    let sink = feed.1.lock().unwrap().clone().unwrap();
    sink.push(snapshot.clone()).unwrap();
    let mut study = study.with_exposure(handle).unwrap();
    study.set_input("gamma_cumulative", Toggle(true)).unwrap();
    study.set_input("zero_gamma", Toggle(true)).unwrap();
    assert_eq!(visible(&study).unwrap(), [Some(-7)]);
    snapshot.missing_contracts = 1;
    sink.push(snapshot).unwrap();
    assert_eq!(visible(&study).unwrap(), [None]);
    assert_eq!(study.plot_value(5, 0), Some(103.));
}

#[cfg(feature = "widget")]
#[test]
fn cumulative_curve_paints_the_clipped_values_and_labels_both_amounts_on_hover() {
    use crate::painting::volume_profile::{ProfileStyle, paint_profile};
    use egui::{Pos2, Shape, pos2};
    let (mut study, _, _, _) = fixture();
    study.set_input("strikes_around_price", Length(1)).unwrap();
    let ctx = egui::Context::default();
    let mut time = 0.;
    let mut frame = |plot: &StudyProfile, point: Option<Pos2>| {
        time += 0.1;
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_max(pos2(0., 0.), pos2(480., 400.))),
            events: point.map(egui::Event::PointerMoved).into_iter().collect(),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            paint_profile(
                ui.painter(),
                &plot.profile,
                plot.config,
                plot.color,
                100.0..300.0,
                ProfileStyle::Study {
                    right_aligned: true,
                    strip: true,
                    width: 0.9,
                    walls_visible: [false; 2],
                    volume_decimals: None,
                },
                &|k| 320. - (k as f32 - 95.) * 10.,
            )
        });
        let shapes = std::mem::take(&mut out.shapes);
        out.drop_without_applying_deltas();
        shapes
    };
    let curve = |s: &egui::epaint::ClippedShape| matches!(&s.shape, Shape::Path(p) if p.points.len()==2 && p.points[0].distance(pos2(155.,270.))<0.01 && p.points[1].distance(pos2(215.,220.))<0.01);
    assert!(
        !frame(&study.volume_profiles(0..1)[0], None)
            .iter()
            .any(curve)
    );
    study.set_input("gamma_cumulative", Toggle(true)).unwrap();
    let plot = study.volume_profiles(0..1).remove(0);
    assert!(frame(&plot, None).iter().any(curve));
    // Between strikes, on the line but outside either bar.
    let point = pos2(179., 250.);
    assert!((0..8).any(|_| {
        let shapes = frame(&plot, Some(point));
        let has = |s| {
            shapes
                .iter()
                .any(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text()==s))
        };
        has("Net: -9.00") && has("Cumulative net: -3.00")
    }));
}
