use super::*;
use crate::data::{
    Datafeed, HistoryPage, HistoryRequest, OptionChain, OptionChainQuery, OptionChainSink,
    OptionKind, OptionQuote, Reply,
};
use crate::studies::{IndicatorFactory, OptionsVolumeProfile};
use crate::widget::Chart;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

fn editable(factory: &IndicatorFactory, name: &str) -> Box<dyn Indicator> {
    if name == "Options Volume Profile" {
        struct Feed(chrono::NaiveDate);
        impl Datafeed for Feed {
            fn history(&self, _: HistoryRequest, reply: Reply<HistoryPage>) {
                reply.send(Ok(HistoryPage::default()));
            }
            fn option_chain(&self, _: OptionChainQuery, sink: OptionChainSink) {
                let mut row = OptionQuote::new(
                    "CALL",
                    self.0,
                    100.,
                    OptionKind::Call,
                    chrono::DateTime::UNIX_EPOCH,
                );
                row.volume = Some(10.);
                sink.push(vec![row]).unwrap();
            }
        }
        let expiry = chrono::NaiveDate::from_ymd_opt(2099, 1, 16).unwrap();
        let chain = OptionChain::new(
            &Feed(expiry),
            OptionChainQuery::new("SAMPLE", expiry..=expiry),
            || {},
        )
        .unwrap();
        let mut profile = OptionsVolumeProfile::from_chain(chain, "SAMPLE", vec![expiry]).unwrap();
        profile.set_input("layout", InputValue::Choice(0)).unwrap();
        profile.set_input("expiry", InputValue::Choice(2)).unwrap();
        return Box::new(profile);
    }
    let mut study = factory.create(name).unwrap();
    if name == "VWAP" {
        study
            .set_input("event_count", InputValue::Length(1))
            .unwrap();
    }
    study
}

fn replace_text<S>(h: &mut Harness<'_, S>, label: &str, text: &str) {
    h.get_by_role_and_label(egui::Role::TextInput, label)
        .scroll_to_me();
    h.run();
    h.get_by_role_and_label(egui::Role::TextInput, label)
        .focus();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    if text.is_empty() {
        h.key_press(egui::Key::Backspace);
    } else {
        h.get_by_role_and_label(egui::Role::TextInput, label)
            .type_text(text);
    }
    h.run();
    let field = h.get_by_role_and_label(egui::Role::TextInput, label);
    assert_eq!(
        field.value().as_deref(),
        Some(text),
        "{label}: keyboard edit"
    );
    assert!(
        field.is_focused(),
        "{label}: keep focus while showing a reason"
    );
}

#[test]
fn standalone_schema_and_chart_setter_both_keep_refused_text_open() {
    for preview in [false, true] {
        let mut chart = crate::widget::test_frames::chart(&[100.], &[110.]);
        let id = chart.add_indicator(editable(&IndicatorFactory::new(), "Seasonality"));
        let mut dialog = IndicatorSettingsDialog::default();
        dialog.open(id, chart.indicators().next().unwrap().1, None);
        if preview {
            // A host can declare plain text while its setter still refuses some values.
            let row = dialog
                .inputs
                .iter_mut()
                .find(|row| row.id == "ignored_months")
                .unwrap();
            *row = StudyInput::new(&row.id, &row.label, row.value.clone(), InputKind::Text);
        }
        let mut h = Harness::builder()
            .with_context_setup(egui_extras::install_image_loaders)
            .with_size(egui::vec2(1440., 900.))
            .build_ui(|ui| {
                if preview {
                    dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), &mut chart);
                } else {
                    dialog.show(ui.ctx(), &Theme::dark());
                }
            });
        h.run();
        replace_text(&mut h, "Ignored months", "tomorrow");
        assert!(
            h.get_by_label("Apply").accesskit_node().is_disabled(),
            "preview={preview}"
        );
        replace_text(&mut h, "Ignored months", "2024-01");
        assert!(
            !h.get_by_label("Apply").accesskit_node().is_disabled(),
            "preview={preview}"
        );
    }
}

#[test]
fn refused_text_keeps_its_preview_and_sibling_edits_until_apply_or_cancel() {
    let factory = IndicatorFactory::new();
    type Editor = (Chart, IndicatorSettingsDialog, Option<StudyEdit>);
    for (name, field, bad, good) in [
        (
            "Options Volume Profile",
            "through_date",
            &["2099-13-40", "16 Jan 2099", ""][..],
            "2099-01-15",
        ),
        ("VWAP", "event_0", &["tomorrow"], "2024-01-02 12:30"),
        (
            "Seasonality",
            "ignored_months",
            &["tomorrow"],
            "2024-01, 2024-03",
        ),
        (
            "Time Price Opportunity",
            "composites",
            &["tomorrow"],
            "2024-01-01T00:00:00Z/2024-01-02T00:00:00Z",
        ),
        (
            "Time Price Opportunity",
            "splits",
            &["tomorrow"],
            "2024-01-02T00:00:00Z",
        ),
        (
            "Vol Profile Anchored",
            "start_time",
            &["tomorrow"],
            "2024-01-02 12:30",
        ),
        (
            "Vol Profile FR",
            "start_time",
            &["tomorrow"],
            "2024-01-01 09:00",
        ),
        (
            "Vol Profile FR",
            "end_time",
            &["tomorrow"],
            "2024-01-02 16:00",
        ),
    ] {
        for action in ["Cancel", "Apply"] {
            let mut chart = crate::widget::test_frames::chart(&[100.], &[110.]);
            let id = chart.add_indicator(editable(&factory, name));
            let opened = chart.indicator_mut(id).unwrap().snapshot_settings();
            let sibling = chart
                .indicator_mut(id)
                .unwrap()
                .settings()
                .show_legend_values;
            let mut dialog = IndicatorSettingsDialog::default();
            assert!(dialog.open_for_chart(&chart, id));
            let row = dialog.inputs.iter().find(|row| row.id == field).unwrap();
            let label = row.label.clone();
            assert_eq!(
                row.is_shown(&dialog.inputs),
                name != "Time Price Opportunity",
                "{name}: {field}"
            );
            if name == "Time Price Opportunity" {
                // The profile menu owns these saved fields. Exercise their original editors only in this test.
                dialog
                    .inputs
                    .iter_mut()
                    .find(|row| row.id == field)
                    .unwrap()
                    .shown_when = None;
            }
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440., 900.))
                .with_context_setup(|ctx| {
                    egui_extras::install_image_loaders(ctx);
                    ctx.all_styles_mut(|style| {
                        style.scroll_animation = egui::style::ScrollAnimation::none()
                    });
                })
                .build_ui_state(
                    |ui, (chart, dialog, submitted): &mut Editor| {
                        if let Some(edit) =
                            dialog.show_preview_for_chart(ui.ctx(), &Theme::dark(), chart)
                        {
                            *submitted = Some(edit);
                        }
                    },
                    (chart, dialog, None),
                );
            h.run();
            replace_text(&mut h, &label, good);
            let value = |chart: &Chart| {
                chart
                    .indicators()
                    .find(|(i, _)| *i == id)
                    .unwrap()
                    .1
                    .inputs()
                    .into_iter()
                    .find(|i| i.id == field)
                    .unwrap()
                    .value
            };
            let preview = value(&h.state().0);
            for &text in bad {
                let mut probe = editable(&factory, name);
                let Err(StudyError::InvalidInput { reason, .. }) =
                    probe.set_input(field, InputValue::Text(text.into()))
                else {
                    panic!("{name}: {field} accepted {text:?}")
                };
                replace_text(&mut h, &label, text);
                let editor = h.get_by_role_and_label(egui::Role::TextInput, &label);
                assert_eq!(
                    editor.accesskit_node().data().invalid(),
                    Some(egui::accesskit::Invalid::True)
                );
                assert_eq!(
                    editor.accesskit_node().description().as_deref(),
                    Some(reason.as_str())
                );
                let message = h.get_by_label(&reason).rect();
                assert!(
                    message.top() >= editor.rect().bottom()
                        && message.left() >= editor.rect().left() - 1.,
                    "{name}: reason belongs below its field"
                );
                assert!(h.get_by_label("Apply").accesskit_node().is_disabled());
                h.get_by_label("Apply").click();
                h.run();
                assert!(h.state().1.is_open() && h.state().2.is_none());
                assert_eq!(
                    value(&h.state().0),
                    preview,
                    "{name}: last accepted preview"
                );
            }
            if field == "through_date" {
                for choice in ["Nearest", "Through date"] {
                    if h.query_by_label(choice).is_none() {
                        h.get_by_role_and_label(egui::Role::ComboBox, "Expiry")
                            .scroll_to_me();
                        h.run();
                        h.get_by_role_and_label(egui::Role::ComboBox, "Expiry")
                            .click();
                        h.run();
                    }
                    h.get_by_label(choice).click();
                    h.run();
                    assert_eq!(
                        h.get_by_role_and_label(egui::Role::ComboBox, "Expiry")
                            .value()
                            .as_deref(),
                        Some(choice)
                    );
                    assert!(
                        h.get_by_role_and_label(egui::Role::TextInput, &label)
                            .accesskit_node()
                            .data()
                            .invalid()
                            .is_some()
                    );
                    assert!(h.get_by_label("Apply").accesskit_node().is_disabled());
                }
            }
            h.get_by_label("Style").click_accesskit();
            h.run();
            h.get_by_label("Show values in status line").scroll_to_me();
            h.run();
            h.get_by_label("Show values in status line")
                .click_accesskit();
            h.run();
            assert_ne!(
                h.state()
                    .0
                    .indicators()
                    .next()
                    .unwrap()
                    .1
                    .settings()
                    .show_legend_values,
                sibling,
                "{name}/{field}: {action} must keep the sibling edit in preview"
            );
            assert!(h.get_by_label("Apply").accesskit_node().is_disabled());
            h.get_by_label("Inputs").click_accesskit();
            h.run();
            if action == "Apply" {
                replace_text(&mut h, &label, good);
                assert!(
                    !h.get_by_label("Apply").accesskit_node().is_disabled(),
                    "{name}/{field}: corrected to {good:?} but still refused: {:?}",
                    h.state().1.text_errors
                );
                assert!(
                    h.get_by_role_and_label(egui::Role::TextInput, &label)
                        .accesskit_node()
                        .data()
                        .invalid()
                        .is_none()
                );
            }
            h.get_by_label(action).click_accesskit();
            h.run();
            let (chart, dialog, edit) = h.state_mut();
            assert!(!dialog.is_open());
            let study = chart.indicator_mut(id).unwrap();
            assert_eq!(
                study.snapshot_settings(),
                opened,
                "{name}: restore before commit"
            );
            if action == "Apply" {
                let edit = edit.take().unwrap();
                assert!(
                    edit.inputs
                        .contains(&(field.into(), InputValue::Text(good.into())))
                );
                study.apply_settings(&edit.inputs, edit.settings).unwrap();
                assert_ne!(study.settings().show_legend_values, sibling);
                assert_eq!(
                    value(chart),
                    preview,
                    "{name}: committing the corrected edit"
                );
            } else {
                assert!(edit.is_none());
            }
        }
    }
}

#[test]
fn catalogue_text_checks_agree_with_the_study_setters() {
    let factory = IndicatorFactory::new();
    let catalogue = factory.list();
    for name in catalogue
        .iter()
        .map(String::as_str)
        .chain(["Options Volume Profile"])
    {
        let study = editable(&factory, name);
        let mut inputs = study.inputs();
        for at in 0..inputs.len() {
            if !matches!(inputs[at].kind, InputKind::Text) {
                continue;
            }
            let original = inputs[at].value.clone();
            for text in [
                "",
                "tomorrow",
                "one\ntwo",
                " padded ",
                "2024-02-29",
                "2099-13-40",
                "2024-01-02 12:30",
                "2024-01, 2024-03",
                "Volume",
                "Open interest",
                "Gamma exposure",
                "30,1|2024-01-01T00:00:00Z",
                "30,1,0,1|2024-01-01T00:00:00Z",
                "bad|",
                "1,2,3|",
            ] {
                let value = InputValue::Text(text.into());
                inputs[at].value = value.clone();
                let id = &inputs[at].id;
                let accepted = inputs[at].text_error(&inputs).is_none();
                assert_eq!(
                    accepted,
                    study.clone_box().set_input(id, value).is_ok(),
                    "{name}: {id}: {text:?}"
                );
            }
            inputs[at].value = original;
        }
    }
}

#[cfg(feature = "timezones")]
#[test]
fn event_text_reads_the_staged_zone_not_the_opening_zone() {
    let mut study = editable(&IndicatorFactory::new(), "VWAP");
    let mut inputs = study.inputs();
    let text = InputValue::Text("2024-03-10 02:30".into());
    let event = inputs.iter().position(|i| i.id == "event_0").unwrap();
    inputs[event].value = text.clone();
    for (zone, valid) in [("UTC", true), ("America/New_York", false), ("+02:00", true)] {
        let zone = InputValue::TimeZone(zone.into());
        inputs
            .iter_mut()
            .find(|i| i.id == "event_time_zone")
            .unwrap()
            .value = zone.clone();
        study.set_input("event_time_zone", zone).unwrap();
        assert_eq!(inputs[event].text_error(&inputs).is_none(), valid);
        assert_eq!(study.set_input("event_0", text.clone()).is_ok(), valid);
    }
}
