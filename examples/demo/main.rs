//! egui-charts demo: a charting application built from the crate's widgets.
//!
//! The chart with the `ui` toolbars, dialogs, side panels, context menus and bar
//! replay, wired in [`controller`]. Controls that need a backend the demo does not
//! have show a notice, and some context menu entries do nothing yet.
//!
//! Build (web):    `trunk build --release` from this directory
//! Serve (web):    `trunk serve`
//! Run (native):   `cargo run` from this directory

mod controller;
mod panel_alerts;
mod sampledata;

use controller::DemoApp;
#[cfg(not(target_arch = "wasm32"))]
use eframe::egui;

fn main() -> eframe::Result {
    #[cfg(target_arch = "wasm32")]
    {
        console_error_panic_hook::set_once();
        // Earlier page errors mean the module could not be downloaded or compiled.
        startup_state("starting", None);
        eframe::WebLogger::init(log::LevelFilter::Info).ok();

        use wasm_bindgen::JsCast;
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document
            .get_element_by_id("landing_canvas")
            .or_else(|| document.get_element_by_id("demo_canvas"))
            .unwrap()
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .unwrap();
        let landing = canvas.id() == "landing_canvas";

        wasm_bindgen_futures::spawn_local(async move {
            let result = eframe::WebRunner::new()
                .start(
                    canvas,
                    eframe::WebOptions::default(),
                    Box::new(move |cc| {
                        signal_first_frame(&cc.egui_ctx);
                        if landing {
                            Ok(Box::new(controller::landing::LandingChart::new(cc)))
                        } else {
                            Ok(DemoApp::new(cc))
                        }
                    }),
                )
                .await;
            if let Err(error) = result {
                let message = error.as_string().unwrap_or_else(|| {
                    "Check your connection and graphics support, then retry.".into()
                });
                startup_state(
                    "error",
                    Some(&format!("Could not start the chart: {message}")),
                );
            }
        });
        return Ok(());
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1440.0, 900.0]),
            ..Default::default()
        };
        eframe::run_native(
            "egui-charts demo",
            options,
            Box::new(|cc| Ok(DemoApp::new(cc))),
        )
    }
}

#[cfg(target_arch = "wasm32")]
fn startup_state(state: &str, error: Option<&str>) {
    if let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        if let Some(error) = error {
            let _ = root.set_attribute("data-demo-error", error);
        }
        let _ = root.set_attribute("data-demo-state", state);
    }
}

#[cfg(target_arch = "wasm32")]
fn signal_first_frame(ctx: &eframe::egui::Context) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let painted = Arc::new(AtomicBool::new(false));
    ctx.on_end_pass(
        "demo_startup",
        Arc::new(move |ui| {
            if painted.load(Ordering::Relaxed) {
                return;
            }
            let painted = painted.clone();
            // A paint callback runs after the chart's shapes, including on the embedded page.
            ui.painter().add(eframe::egui::PaintCallback {
                rect: ui.ctx().content_rect(),
                callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_, _| {
                    if !painted.swap(true, Ordering::Relaxed) {
                        startup_state("ready", None);
                    }
                })),
            });
        }),
    );
}

#[cfg(test)]
mod tests {
    use crate::controller::DemoApp;
    use eframe::egui::{self, Role};
    use egui_charts::model::{Bar, BarData};
    use egui_charts::studies::InputValue;
    use egui_charts::theme::Theme;
    use egui_charts::widget::{Chart, SeriesId};
    use egui_kittest::{Harness, kittest::Queryable};

    type DemoHarness = Harness<'static, Box<DemoApp>>;

    /// Scrolls the control labelled `label` into view, checks that it lies inside the window and
    /// clicks it.
    fn press(h: &mut DemoHarness, label: &str) {
        h.get_by_label(label).scroll_to_me();
        h.run_steps(3);
        let rect = h.get_by_label(label).rect();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, h.ctx.content_rect().size());
        assert!(
            window.contains_rect(rect),
            "{label} outside {window:?}: {rect:?}"
        );
        h.get_by_label(label).click();
        h.run_steps(5);
    }

    /// Opens the settings of the only study from its legend.
    fn open_settings(h: &mut DemoHarness) {
        let legend = h.get_by_label("Study controls").rect();
        h.hover_at(egui::pos2(legend.left() + 8.0, legend.center().y));
        h.run_steps(2);
        press(h, "Study settings");
        assert!(
            h.query_by_label("Apply").is_some(),
            "the settings dialog is open"
        );
    }

    /// Each RSI shading has its own row in the Style tab.
    #[test]
    fn rsi_shading_is_editable_in_the_style_tab() {
        use egui::Color32;

        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        *app.chart = Chart::new(BarData::new());
        app.chart.set_data(
            SeriesId::MAIN,
            (0..30)
                .map(|i| {
                    let close = 100.0 + (i % 7) as f64;
                    Bar::new(
                        chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                        close,
                        close,
                        close,
                        close,
                        1.0,
                    )
                })
                .collect(),
        );
        let mut h = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, app: &mut Box<DemoApp>| {
                    eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                },
                app,
            );
        h.run_steps(5);
        press(&mut h, "Indicators");
        h.get_by_role(Role::TextInput)
            .type_text("Relative Strength Index");
        h.run_steps(5);
        h.get_by_label("Relative Strength Index").click();
        h.run_steps(5);
        for _ in 0..2 {
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        open_settings(&mut h);
        press(&mut h, "Style");
        assert!(h.query_by_label("Oversold gradient fill").is_some());
        press(&mut h, "Overbought gradient fill");
        press(&mut h, "Apply");
        let (_, rsi) = (h.state().chart.indicators())
            .find(|(_, study)| study.name() == "RSI")
            .unwrap();
        let shown: Vec<_> = (rsi.settings().gradients.iter())
            .map(|fill| fill.visible)
            .collect();
        assert_eq!(shown, [false, true]);
        assert_eq!(
            rsi.gradients()[1].colors,
            [Color32::TRANSPARENT, Color32::from_rgb(242, 54, 69)]
        );
    }

    #[test]
    fn bbw_controls_and_readouts_are_reachable() {
        use egui_charts::scales::CustomPriceFormatter;
        use std::sync::Arc;

        fn text(shape: &egui::Shape, painted: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => {
                    painted.extend(text.galley.job.sections.iter().map(|section| {
                        text.galley.job.text[section.byte_range.start.0..section.byte_range.end.0]
                            .to_owned()
                    }))
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        text(shape, painted);
                    }
                }
                _ => {}
            }
        }
        let painted = |h: &DemoHarness| {
            let mut painted = Vec::new();
            for shape in &h.output().shapes {
                text(&shape.shape, &mut painted);
            }
            painted
        };
        for theme in [Theme::light(), Theme::dark()] {
            let ctx = egui::Context::default();
            let mut app = DemoApp::new_at(
                &eframe::CreationContext::_new_kittest(ctx),
                "2026-11-18T15:30:00Z".parse().unwrap(),
                true,
            );
            app.theme = theme.clone();
            *app.chart = Chart::new(BarData::new());
            app.chart.set_data(
                SeriesId::MAIN,
                [2.0, 4.0, 2.0, 4.0]
                    .into_iter()
                    .enumerate()
                    .map(|(i, close)| {
                        Bar::new(
                            chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                            close,
                            close,
                            close,
                            close,
                            1.0,
                        )
                    })
                    .collect(),
            );
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .allow_missing_glyphs()
                .with_context_setup(egui_extras::install_image_loaders)
                .build_ui_state(
                    |ui, app: &mut Box<DemoApp>| {
                        eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                    },
                    app,
                );
            egui_charts::theme::apply_to_egui(&h.ctx, &theme);
            let ctx = h.ctx.clone();
            h.state_mut().chart.set_theme(&ctx, &theme);
            h.run_steps(5);
            press(&mut h, "Indicators");
            h.get_by_role(Role::TextInput)
                .type_text("Bollinger BandWidth");
            h.run_steps(5);
            h.get_by_label("Bollinger Bands Width").click();
            h.run_steps(5);
            let id = h
                .state()
                .chart
                .indicators()
                .find(|(_, s)| s.name() == "BBW")
                .unwrap()
                .0;
            for _ in 0..2 {
                h.key_press(egui::Key::Escape);
                h.run_steps(3);
            }
            let value = |h: &DemoHarness, input: &str| {
                h.state()
                    .chart
                    .indicators()
                    .find(|(at, _)| *at == id)
                    .unwrap()
                    .1
                    .inputs()
                    .into_iter()
                    .find(|i| i.id == input)
                    .unwrap()
                    .value
            };
            open_settings(&mut h);
            for label in [
                "Period",
                "Highest expansion lookback",
                "Lowest contraction lookback",
            ] {
                h.get_by_label(label).set_value_accesskit(2.0);
                h.run_steps(2);
            }
            press(&mut h, "Apply");
            for input in ["period", "expansion", "contraction"] {
                assert_eq!(value(&h, input), InputValue::Length(2));
            }
            assert!(
                painted(&h)
                    .iter()
                    .flat_map(|t| t.split_whitespace())
                    .filter(|t| *t == "133.33")
                    .count()
                    >= 3,
                "{:?}",
                painted(&h)
            );
            assert!(!painted(&h).iter().any(|t| t.contains("133.33%")));
            open_settings(&mut h);
            assert!(h.query_by_label("Original values").is_none());
            for invalid in [0.0, 51.0] {
                h.get_by_label("Std dev").set_value_accesskit(invalid);
                h.run_steps(2);
                press(&mut h, "Apply");
                let InputValue::Number(current) = value(&h, "std_dev") else {
                    panic!("Std dev is numeric")
                };
                assert!((0.001..=50.0).contains(&current));
                open_settings(&mut h);
            }
            h.get_by_label("Std dev").set_value_accesskit(2.0);
            h.run_steps(2);
            press(&mut h, "Style");
            if h.query_by_role_and_label(Role::SpinButton, "Precision")
                .is_none()
            {
                press(&mut h, "Automatic");
            }
            h.get_by_role_and_label(Role::SpinButton, "Precision")
                .set_value_accesskit(3.0);
            h.run_steps(2);
            press(&mut h, "Apply");
            assert!(
                painted(&h)
                    .iter()
                    .flat_map(|t| t.split_whitespace())
                    .any(|t| t == "133.333")
            );
            assert!(h.state_mut().chart.set_indicator_formatter(
                id,
                Some(Arc::new(CustomPriceFormatter::new(|_| "host-width".into())))
            ));
            h.run_steps(3);
            assert!(
                painted(&h)
                    .iter()
                    .flat_map(|t| t.split_whitespace())
                    .any(|t| t == "host-width")
            );
            assert!(h.state_mut().chart.set_indicator_formatter(id, None));
            h.run_steps(3);
            assert!(
                painted(&h)
                    .iter()
                    .flat_map(|t| t.split_whitespace())
                    .any(|t| t == "133.333")
            );
        }
    }

    #[test]
    fn klinger_method_is_reachable() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        app.theme = theme.clone();
        *app.chart = Chart::new(BarData::new());
        app.chart.set_data(
            SeriesId::MAIN,
            [2.0, 4.0, 2.0, 4.0]
                .into_iter()
                .enumerate()
                .map(|(i, close)| {
                    Bar::new(
                        chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap(),
                        close,
                        close,
                        close,
                        close,
                        1.0,
                    )
                })
                .collect(),
        );
        let mut h = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, app: &mut Box<DemoApp>| {
                    eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                },
                app,
            );
        egui_charts::theme::apply_to_egui(&h.ctx, &theme);
        let ctx = h.ctx.clone();
        h.state_mut().chart.set_theme(&ctx, &theme);
        h.run_steps(5);
        press(&mut h, "Indicators");
        h.get_by_role(Role::TextInput).type_text("Klinger");
        h.run_steps(5);
        h.get_by_label("Klinger Volume Oscillator").click();
        h.run_steps(5);
        for _ in 0..2 {
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        let id = h
            .state()
            .chart
            .indicators()
            .find(|(_, s)| s.name() == "Klinger")
            .unwrap()
            .0;
        let method = |h: &DemoHarness| {
            h.state()
                .chart
                .indicators()
                .find(|(at, _)| *at == id)
                .unwrap()
                .1
                .inputs()
                .into_iter()
                .find(|i| i.id == "volume_method")
                .unwrap()
                .value
        };
        assert_eq!(method(&h), InputValue::Choice(0));
        assert_eq!(h.state().chart.indicator_inputs(id), Some("34 55 13"));
        open_settings(&mut h);
        h.get_by_role_and_label(Role::ComboBox, "Method").click();
        h.run_steps(3);
        h.get_by_label("Volume force").click();
        h.run_steps(3);
        press(&mut h, "Apply");
        assert_eq!(method(&h), InputValue::Choice(1));
        assert_eq!(h.state().chart.indicator_inputs(id), Some("34 55 13"));
    }

    /// Moving Average Adaptive is added from Indicators under its own name, in its own colour,
    /// and the search does not add Kaufman's average.
    #[test]
    fn moving_average_adaptive_is_added_from_indicators() {
        let ctx = egui::Context::default();
        let mut app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx),
            "2026-11-18T15:30:00Z".parse().unwrap(),
            true,
        );
        *app.chart = Chart::new(BarData::new());
        app.chart.set_data(
            SeriesId::MAIN,
            (0..30)
                .map(|i| {
                    let close = 100.0 + (i % 7) as f64;
                    Bar::new(
                        chrono::DateTime::from_timestamp(i * 60, 0).unwrap(),
                        close,
                        close,
                        close,
                        close,
                        1.0,
                    )
                })
                .collect(),
        );
        let mut h = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .allow_missing_glyphs()
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, app: &mut Box<DemoApp>| {
                    eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                },
                app,
            );
        h.run_steps(5);
        press(&mut h, "Indicators");
        h.get_by_role(Role::TextInput)
            .type_text("Moving Average Adaptive");
        h.run_steps(5);
        h.get_by_label("Moving Average Adaptive").click();
        h.run_steps(5);
        // The chart's own volume study is not one the search added.
        let added: Vec<_> = (h.state().chart.indicators())
            .filter(|(_, study)| !study.is_volume())
            .map(|(_, study)| (study.name().to_owned(), study.colors()))
            .collect();
        assert_eq!(
            added,
            [(
                "Moving Average Adaptive".to_owned(),
                vec![egui::Color32::from_rgb(171, 71, 188)]
            )]
        );
    }

    /// Indicators adds the flag, triple and double top studies, whose legend opens their settings
    /// with the inputs and path styles of their current rules, in both themes and a narrow window:
    /// Cancel and Reset inputs drop edits, and Apply brings the inputs and the path's visibility
    /// to the chart.
    #[test]
    fn chart_pattern_controls_are_reachable() {
        use eframe::App;
        let bars: Vec<Bar> = (0..60)
            .map(|i| {
                let close = 100.0 + f64::from(i % 10);
                let time = chrono::DateTime::from_timestamp(i64::from(i) * 60, 0).unwrap();
                Bar::new(time, close, close + 1.0, close - 1.0, close, 1.0)
            })
            .collect();
        // A study, the inputs edited with their labels and the values applied, and its toggle.
        let studies = [
            (
                "Bull Flag",
                [
                    ("Permissible deviation %", "deviation", 12.5),
                    ("Max rollback %", "rollback", 38.2),
                ],
                Some(("In Progress", "in_progress")),
            ),
            (
                "Triple Top",
                [
                    ("Tops/Bottoms tolerance %", "tops_tolerance", 20.0),
                    (
                        "Intermediate Minima/Maxima tolerance %",
                        "intermediate_tolerance",
                        30.0,
                    ),
                ],
                None,
            ),
            (
                "Double Top",
                [
                    ("Trend height %", "trend_height", 70.0),
                    ("Depth %", "depth", 4.0),
                ],
                Some(("In Progress", "in_progress")),
            ),
        ];
        for size in [egui::vec2(1440.0, 900.0), egui::vec2(480.0, 640.0)] {
            for theme in [Theme::light(), Theme::dark()] {
                for (name, edits, toggle) in studies {
                    let ctx = egui::Context::default();
                    let mut app = DemoApp::new_at(
                        &eframe::CreationContext::_new_kittest(ctx),
                        "2026-11-18T15:30:00Z".parse().unwrap(),
                        true,
                    );
                    app.theme = theme.clone();
                    *app.chart = Chart::new(BarData::new());
                    app.chart.set_data(SeriesId::MAIN, bars.clone());
                    let mut h = Harness::builder()
                        .with_size(size)
                        .allow_missing_glyphs()
                        .with_context_setup(egui_extras::install_image_loaders)
                        .build_ui_state(
                            |ui, app: &mut Box<DemoApp>| {
                                app.ui(ui, &mut eframe::Frame::_new_kittest());
                            },
                            app,
                        );
                    egui_charts::theme::apply_to_egui(&h.ctx, &theme);
                    let ctx = h.ctx.clone();
                    h.state_mut().chart.set_theme(&ctx, &theme);
                    h.run_steps(5);
                    press(&mut h, "Indicators");
                    h.get_by_role(egui::accesskit::Role::TextInput)
                        .type_text(name);
                    h.run_steps(5);
                    h.get_by_label(name).click();
                    h.run_steps(5);
                    let id = h
                        .state()
                        .chart
                        .indicators()
                        .find(|(_, study)| study.name() == name)
                        .unwrap_or_else(|| panic!("{name} was not added from Indicators"))
                        .0;
                    // Escape first clears the query, then closes the browser.
                    for _ in 0..2 {
                        h.key_press(egui::Key::Escape);
                        h.run_steps(3);
                    }
                    let value = |h: &DemoHarness, input: &str| {
                        h.state()
                            .chart
                            .indicators()
                            .find(|(at, _)| *at == id)
                            .unwrap()
                            .1
                            .inputs()
                            .into_iter()
                            .find(|i| i.id == input)
                            .unwrap()
                            .value
                    };
                    let path_shown = |h: &DemoHarness| {
                        h.state()
                            .chart
                            .indicators()
                            .find(|(at, _)| *at == id)
                            .unwrap()
                            .1
                            .settings()
                            .plots[4]
                            .visible
                    };
                    let defaults: Vec<_> = edits.iter().map(|&(_, id, _)| value(&h, id)).collect();
                    let edit = |h: &mut DemoHarness| {
                        for (label, _, number) in edits {
                            h.get_by_label(label).set_value_accesskit(number);
                            h.run_steps(2);
                        }
                    };
                    let unchanged = |h: &DemoHarness, step: &str| {
                        for ((_, id, _), default) in edits.iter().zip(&defaults) {
                            assert_eq!(&value(h, id), default, "{name} {step} {id}");
                        }
                        assert!(path_shown(h), "{name} {step}");
                    };

                    open_settings(&mut h);
                    edit(&mut h);
                    press(&mut h, "Cancel");
                    unchanged(&h, "Cancel");

                    open_settings(&mut h);
                    edit(&mut h);
                    press(&mut h, "Reset inputs");
                    press(&mut h, "Apply");
                    unchanged(&h, "Reset inputs");

                    open_settings(&mut h);
                    edit(&mut h);
                    if let Some((label, _)) = toggle {
                        press(&mut h, label);
                    }
                    press(&mut h, "Style");
                    assert!(h.query_by_label("Target").is_some(), "{name}");
                    assert!(h.query_by_label("In Progress leg").is_some(), "{name}");
                    press(&mut h, "Price line");
                    press(&mut h, "Apply");
                    for (_, id, number) in edits {
                        assert_eq!(value(&h, id), InputValue::Number(number), "{name} {id}");
                    }
                    if let Some((_, id)) = toggle {
                        assert_eq!(value(&h, id), InputValue::Toggle(false), "{name} {id}");
                    }
                    assert!(!path_shown(&h), "{name} Price line");
                }
            }
        }
    }

    /// Indicators adds Spinning Top Black and Three White Soldiers - Bullish, whose settings check
    /// Keep only the 50 latest labels, Wait for ATR(30) before labelling and, for the formation of
    /// three candles only, Consecutive candles only, in both themes and a narrow window: Cancel
    /// keeps them on, and Apply with all of them unchecked labels every detection.
    #[test]
    fn single_pattern_choices_apply_in_the_demo_dialog() {
        use eframe::App;
        use egui::accesskit::Toggled;
        use egui_kittest::kittest::NodeT as _;
        // Seventy cycles of a Spinning Top Black and three white soldiers; a whitespace bar splits
        // the last soldiers.
        let mut candles = Vec::new();
        for cycle in 0..70 {
            candles.push(Some((100.5, 102.0, 98.0, 100.0)));
            candles.push(Some((100.0, 102.0, 99.5, 102.0)));
            if cycle == 69 {
                candles.push(None);
            }
            candles.push(Some((101.0, 103.0, 100.5, 103.0)));
            candles.push(Some((102.0, 104.0, 101.5, 104.0)));
        }
        let bars: Vec<Bar> = candles
            .into_iter()
            .zip(0..)
            .map(|(candle, i)| {
                let time = chrono::DateTime::from_timestamp(i * 60, 0).unwrap();
                candle.map_or_else(
                    || Bar::whitespace(time),
                    |(open, high, low, close)| Bar::new(time, open, high, low, close, 1.0),
                )
            })
            .collect();
        let window = ("Keep only the 50 latest labels", "recent_labels");
        let ready = ("Wait for ATR(30) before labelling", "atr_ready");
        let consecutive = ("Consecutive candles only", "consecutive_candles");
        // A study, its choices, the bars it labels while they are on (the 50 latest detections
        // after ATR(30), on consecutive candles) and every detection, labelled once they are off.
        let studies: [(&str, Vec<(&str, &str)>, Vec<usize>, Vec<usize>); 2] = [
            (
                "Spinning Top Black",
                vec![window, ready],
                (20..70).map(|i| 4 * i).collect(),
                (0..70).map(|i| 4 * i).collect(),
            ),
            (
                "Three White Soldiers - Bullish",
                vec![window, ready, consecutive],
                (19..69).map(|i| 4 * i + 3).collect(),
                (0..69).map(|i| 4 * i + 3).chain([280]).collect(),
            ),
        ];
        for size in [egui::vec2(1440.0, 900.0), egui::vec2(480.0, 640.0)] {
            for theme in [Theme::light(), Theme::dark()] {
                for (name, choices, limited, all) in &studies {
                    let ctx = egui::Context::default();
                    let mut app = DemoApp::new_at(
                        &eframe::CreationContext::_new_kittest(ctx),
                        "2026-11-18T15:30:00Z".parse().unwrap(),
                        true,
                    );
                    app.theme = theme.clone();
                    *app.chart = Chart::new(BarData::new());
                    app.chart.set_data(SeriesId::MAIN, bars.clone());
                    let mut h = Harness::builder()
                        .with_size(size)
                        .allow_missing_glyphs()
                        .with_context_setup(egui_extras::install_image_loaders)
                        .build_ui_state(
                            |ui, app: &mut Box<DemoApp>| {
                                app.ui(ui, &mut eframe::Frame::_new_kittest());
                            },
                            app,
                        );
                    egui_charts::theme::apply_to_egui(&h.ctx, &theme);
                    let ctx = h.ctx.clone();
                    h.state_mut().chart.set_theme(&ctx, &theme);
                    h.run_steps(5);
                    press(&mut h, "Indicators");
                    h.get_by_role(Role::TextInput).type_text(name);
                    h.run_steps(5);
                    h.get_by_label(name).click();
                    h.run_steps(5);
                    let id = h
                        .state()
                        .chart
                        .indicators()
                        .find(|(_, study)| study.name() == *name)
                        .unwrap_or_else(|| panic!("{name} was not added from Indicators"))
                        .0;
                    // Escape first clears the query, then closes the browser.
                    for _ in 0..2 {
                        h.key_press(egui::Key::Escape);
                        h.run_steps(3);
                    }
                    // The values of the study's choices and the bars its marks label.
                    let state = |h: &DemoHarness| {
                        let (_, study) = h
                            .state()
                            .chart
                            .indicators()
                            .find(|(at, _)| *at == id)
                            .unwrap();
                        let inputs = study.inputs();
                        let values: Vec<_> = choices
                            .iter()
                            .map(|(_, input)| {
                                inputs
                                    .iter()
                                    .find(|i| i.id == *input)
                                    .unwrap()
                                    .value
                                    .clone()
                            })
                            .collect();
                        let labelled: Vec<_> = (0..bars.len())
                            .filter(|&bar| study.plot_text(0, bar).is_some())
                            .collect();
                        (values, labelled)
                    };
                    let on = vec![InputValue::Toggle(true); choices.len()];
                    assert_eq!(state(&h), (on.clone(), limited.clone()), "{name} new");

                    open_settings(&mut h);
                    assert_eq!(
                        h.query_by_label(consecutive.0).is_some(),
                        choices.contains(&consecutive),
                        "{name}"
                    );
                    for (label, _) in choices {
                        assert_eq!(
                            h.get_by_label(label).accesskit_node().toggled(),
                            Some(Toggled::True),
                            "{name} {label}"
                        );
                        press(&mut h, label);
                    }
                    press(&mut h, "Cancel");
                    assert_eq!(state(&h), (on, limited.clone()), "{name} Cancel");

                    open_settings(&mut h);
                    for (label, _) in choices {
                        press(&mut h, label);
                    }
                    press(&mut h, "Apply");
                    let off = vec![InputValue::Toggle(false); choices.len()];
                    assert_eq!(state(&h), (off, all.clone()), "{name} Apply");
                }
            }
        }
    }

    /// The real browser and legend settings route expose both text wells only in Style.
    #[test]
    fn demo_pivot_label_text_colours_are_reachable_in_style() {
        let ctx = egui::Context::default();
        let app = DemoApp::new_at(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            "2026-11-20T12:00:00Z".parse().unwrap(),
            true,
        );
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(1440.0, 900.0))
            .with_context_setup(egui_extras::install_image_loaders)
            .build_ui_state(
                |ui, app: &mut Box<DemoApp>| {
                    eframe::App::ui(&mut **app, ui, &mut eframe::Frame::_new_kittest());
                },
                app,
            );
        h.run_steps(5);
        h.get_by_label("Indicators").click();
        h.run_steps(3);
        h.event(egui::Event::Text("Pivot Points High Low".into()));
        h.run_steps(3);
        h.get_by_label("Pivot Points High Low").click();
        h.run_steps(3);
        for _ in 0..2 {
            h.key_press(egui::Key::Escape);
            h.run_steps(2);
        }
        for reopen in [false, true] {
            let controls = h
                .query_all_by_label("Study controls")
                .last()
                .unwrap()
                .rect();
            h.hover_at(egui::pos2(controls.left() + 8.0, controls.center().y));
            h.run_steps(3);
            h.get_by_label("Study settings").click();
            h.run_steps(3);
            if !reopen {
                h.get_by_label("Inputs").click();
                h.run_steps(2);
                for label in ["Pivot high text colour", "Pivot low text colour"] {
                    assert!(h.query_all_by_label(label).next().is_none());
                }
            }
            h.get_by_label("Style").click();
            h.run_steps(3);
            for label in ["Pivot high text colour", "Pivot low text colour"] {
                assert_eq!(
                    h.query_all_by_role_and_label(Role::ColorWell, label)
                        .count(),
                    1
                );
                if !reopen {
                    h.get_by_role_and_label(Role::ColorWell, label).click();
                    h.run_steps(3);
                    for channel in ["R", "G", "B", "A"] {
                        h.get_by_label(channel);
                    }
                    h.get_by_role_and_label(Role::Label, "Pivot Points High Low settings")
                        .click();
                    h.run_steps(3);
                }
            }
            h.get_by_label("Pivot High");
            h.get_by_label("Pivot Low");
            h.get_by_label("Apply").click();
            h.run_steps(3);
        }
    }
}
