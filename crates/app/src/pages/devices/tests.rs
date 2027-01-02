// SPDX-License-Identifier: GPL-3.0-or-later
//! Device page callbacks, with a window in memory and a simulated PC.

use std::{sync::Arc, time::Duration};

use nocue_core::{
    config::{DeviceConfig, FanGroup, LightingConfig},
    ipc::{Reply, Request, Response, ServiceClient, ServiceEvent},
    option::{OptionKind, OptionValue},
    scene::Scene,
    state::{Alert, AlertLevel, SystemState},
};
use nocue_window::{DevicesData, OptionRow, Page, QuestionData, ShellData};

use crate::{
    demo::{
        full::{CASE, HUB, MOUSE},
        render::{NORMAL, Scene as Demo},
        service::{Case, Pc},
    },
    headless,
};

fn devices() -> (Demo, DevicesData) {
    headless::install().expect("a simulated desktop");
    let demo = Demo::new(Pc::Full, Case::Normal, NORMAL, 1.0).expect("a window in memory");
    demo.pass(2);
    demo.window.global::<ShellData>().invoke_open(Page::Devices);
    demo.catch_up();
    demo.service.take_asked();
    let data = demo.window.global::<DevicesData>();
    (demo, data)
}

fn row(data: &DevicesData, option: &str) -> OptionRow {
    data.get_options().iter().find(|row| row.id == option).expect("a visible option")
}

#[test]
fn undo_on_the_mouse_cannot_restore_control_of_the_hub() {
    let (demo, data) = devices();
    data.invoke_open(HUB.into());
    data.invoke_permit(false);
    demo.pass(1);
    data.invoke_open(MOUSE.into());
    assert!(!data.get_can_undo());
    data.invoke_turn("snap".into(), true);
    assert!(data.get_can_undo());
    data.invoke_undo();
    assert!(!data.get_can_undo());
    data.invoke_undo();
    demo.pass(1);
    let config = demo.service.config();
    assert_eq!(config.devices[HUB].control, Some(false));
    assert!(!config.devices[MOUSE].options.contains_key("snap"));
    data.invoke_back();
    assert!(data.get_can_undo(), "the hub edit remains available on the shelf");
}

#[test]
fn reset_saves_a_different_held_option_but_discards_its_own_unfinished_edit() {
    let (demo, data) = devices();
    data.invoke_open(MOUSE.into());
    data.invoke_set_number("dpi1".into(), 900, false);
    data.invoke_back_to_usual("dpi2".into());
    demo.pass(1);
    let config = demo.service.config();
    assert_eq!(config.devices[MOUSE].options["dpi1"], OptionValue::Number(900));
    assert!(!config.devices[MOUSE].options.contains_key("dpi2"));

    demo.service.take_asked();
    data.invoke_set_number("dpi1".into(), 950, false);
    data.invoke_back_to_usual("dpi1".into());
    demo.pass(1);
    assert!(!demo.service.config().devices.contains_key(MOUSE));
    assert!(matches!(demo.service.take_asked().as_slice(), [Request::SetDevice { config: None, .. }]));
}

#[test]
fn clearing_a_kept_port_override_sends_zero_on_reopen() {
    let (demo, data) = devices();
    let mut state = demo.service.state();
    let controller = Arc::make_mut(&mut state).devices.iter_mut().find(|d| d.id == CASE).unwrap();
    let count = controller.options.iter_mut().find(|o| o.id == "port1.count").unwrap();
    count.is_kept = true;
    count.kind = OptionKind::Number { min: 0, max: 100, step: 1, unit: "LEDs".into() };
    assert!(count.reopens);
    demo.act(move |app| app.on_event(ServiceEvent::State(state)));
    data.invoke_open(CASE.into());
    data.invoke_set_number("port1.count".into(), 30, false);
    headless::pass(Duration::from_millis(700));
    demo.ui.settle();
    let stored = || demo.service.config().devices[CASE].options.get("port1.count").cloned();
    assert_eq!(stored(), Some(OptionValue::Number(30)));
    data.invoke_back_to_usual("port1.count".into());
    assert_eq!(stored(), Some(OptionValue::Number(0)));
    assert!(!row(&data, "port1.count").is_changed);
    for n in [30, 0] {
        data.invoke_set_number("port1.count".into(), n, true);
        data.invoke_let_go();
        assert_eq!(stored(), Some(OptionValue::Number(n)));
    }
}

#[test]
fn only_the_top_valid_scene_is_named_and_the_control_edits_the_usual_value() {
    let (demo, data) = devices();
    let scene = |name: &str, value| Scene {
        id: name.into(),
        name: name.into(),
        options: [(MOUSE.into(), [("snap".into(), value), ("dpi2".into(), OptionValue::Number(800))].into())].into(),
        ..Default::default()
    };
    demo.service.set_config(|config| {
        config.scenes = vec![
            scene("Work", OptionValue::Switch(false)),
            scene("Game", OptionValue::Switch(true)),
            scene("Invalid", OptionValue::Number(1)),
        ];
    });
    let mut state = demo.service.state();
    let report = Arc::make_mut(&mut state);
    report.scenes = vec!["Work".into(), "Game".into(), "Invalid".into()];
    let mouse = report.devices.iter_mut().find(|d| d.id == MOUSE).unwrap();
    mouse.options.iter_mut().find(|o| o.id == "snap").unwrap().value = OptionValue::Switch(true);
    demo.act(move |app| app.on_event(ServiceEvent::State(state)));
    data.invoke_open(MOUSE.into());
    let snap = row(&data, "snap");
    assert!(!snap.on && !snap.is_changed, "the scene value isn't the default");
    assert!(snap.note.contains("Game") && snap.note.contains("on") && !snap.note.contains("Work"), "{}", snap.note);
    assert!(!row(&data, "dpi2").note.contains("Game"), "a scene cannot set a kept option");
    data.invoke_turn("snap".into(), true);
    assert!(row(&data, "snap").on);
    data.invoke_back_to_usual("snap".into());
    assert!(!row(&data, "snap").on);
    assert!(row(&data, "snap").note.contains("Game"));
    demo.pass(1);
    assert!(row(&data, "snap").note.is_empty());
}

#[test]
fn persistent_disagreement_shows_the_reported_value_until_the_device_catches_up() {
    let (demo, data) = devices();
    data.invoke_open(MOUSE.into());
    let mut state = demo.service.state();
    let mouse = Arc::make_mut(&mut state).devices.iter_mut().find(|d| d.id == MOUSE).unwrap();
    mouse.options.iter_mut().find(|o| o.id == "dpi2").unwrap().value = OptionValue::Number(1600);
    let report = || {
        let state = state.clone();
        demo.act(move |app| app.on_event(ServiceEvent::State(state)));
    };
    report();
    assert!(!row(&data, "dpi2").note.contains("1,600"));
    headless::pass(Duration::from_secs(3));
    report();
    let dpi = row(&data, "dpi2");
    assert_eq!(dpi.number.value, 2400);
    assert!(dpi.note.contains("1,600 DPI"), "{}", dpi.note);
    assert!(demo.service.take_asked().is_empty(), "drawing the warning must not write device memory");
    demo.pass(1);
    assert!(!row(&data, "dpi2").note.contains("1,600"));
}

#[test]
fn forget_finds_settings_outside_the_device_map_and_leaves_similar_ids_alone() {
    const ID: &str = "old:1";
    const OTHER: &str = "old:10";
    let (demo, data) = devices();
    demo.service.set_config(|config| {
        let mut scene = Scene { id: "game".into(), name: "Game".into(), ..Default::default() };
        for id in [ID, OTHER] {
            config.screens.insert(id.into(), Default::default());
            config.lighting.zone_overrides.insert(format!("{id}/logo"), Default::default());
            let rules = &mut config.cooling.profiles[0].overrides;
            rules.insert(id.into(), Default::default());
            rules.insert(format!("{id}/1"), Default::default());
            scene.screens.insert(id.into(), Default::default());
            scene.options.insert(id.into(), [("snap".into(), OptionValue::Switch(true))].into());
            scene.lighting.get_or_insert_with(LightingConfig::default).zone_overrides.insert(id.into(), Default::default());
        }
        config.cooling.profiles[0].overrides.insert("3".into(), Default::default());
        config.groups.push(FanGroup {
            id: "top".into(),
            name: "Top".into(),
            radiator_of: Some(ID.into()),
            fans: vec![format!("{ID}/1"), format!("{OTHER}/1")],
        });
        config.scene.id = Some(scene.id.clone());
        config.scenes = vec![scene];
    });
    demo.pass(1);
    let listed = |id: &str| data.get_devices().iter().filter(|d| d.id == id && d.is_absent).count();
    assert_eq!((listed(ID), listed(OTHER), listed("3")), (1, 1, 0));
    data.invoke_open(ID.into());
    data.invoke_forget();
    let question = demo.window.global::<QuestionData>();
    assert!(question.get_open() && question.get_text().contains(ID));
    question.invoke_accepted();
    demo.pass(1);
    assert_eq!((listed(ID), listed(OTHER)), (0, 1));
    let config = demo.service.config();
    let scene = &config.scenes[0];
    let profile = &config.cooling.profiles[0];
    assert!(profile.overrides.contains_key("3"));
    assert_eq!(config.groups[0].radiator_of, None);
    assert_eq!(config.groups[0].fans, [format!("{OTHER}/1")]);
    for (id, present) in [(ID, false), (OTHER, true)] {
        assert_eq!(config.screens.contains_key(id), present);
        assert_eq!(config.lighting.zone_overrides.contains_key(&format!("{id}/logo")), present);
        assert_eq!(profile.overrides.contains_key(id), present);
        assert_eq!(profile.overrides.contains_key(&format!("{id}/1")), present);
        assert_eq!(scene.screens.contains_key(id), present);
        assert_eq!(scene.options.contains_key(id), present);
        assert_eq!(scene.lighting.as_ref().unwrap().zone_overrides.contains_key(id), present);
    }
}

#[test]
fn forgetting_an_absent_coolers_settings_never_grants_control() {
    const ID: &str = "commander-core:OLD";
    let (demo, data) = devices();
    demo.service.set_config(|config| {
        config.devices.insert(ID.into(), DeviceConfig { name: Some("Old cooler".into()), control: Some(false), ..Default::default() });
    });
    demo.pass(1);
    data.invoke_open(ID.into());
    data.invoke_forget();
    let question = demo.window.global::<QuestionData>();
    assert!(question.get_title().contains("Old cooler"));
    question.invoke_refused();
    assert!(demo.service.take_asked().is_empty());
    data.invoke_forget();
    question.invoke_accepted();
    demo.pass(1);
    assert_eq!(demo.service.config().devices[ID], DeviceConfig { control: Some(false), ..Default::default() });
    assert!(!data.get_devices().iter().any(|d| d.id == ID));
}

fn pending(id: &str) -> Arc<SystemState> {
    let mut alert = Alert::new("handback-pending", AlertLevel::Critical, "Check this cooler.");
    alert.device_id = Some(id.into());
    Arc::new(SystemState { alerts: vec![alert], ..Default::default() })
}

#[test]
fn a_pending_cooler_with_no_settings_is_visible_even_if_it_was_the_last_device() {
    const ID: &str = "commander-core:REMOVED";
    let (demo, data) = devices();
    demo.act(|app| app.on_event(ServiceEvent::State(pending(ID))));
    assert!(data.get_devices().iter().any(|d| d.id == ID && d.is_absent && d.needs_attention));
    assert!(data.get_nothing().is_empty());
    data.invoke_open(ID.into());
    let question = demo.window.global::<QuestionData>();
    data.invoke_forget();
    assert!(question.get_open() && question.get_text().contains(ID));
    assert!(question.get_text().contains("physically removed"));
    question.invoke_refused();
    assert!(demo.service.take_asked().is_empty());
    let before = demo.service.config();
    data.invoke_forget();
    question.invoke_accepted();
    assert!(matches!(demo.service.take_asked().as_slice(), [Request::ForgetAbsent(id)] if id == ID));
    assert_eq!(demo.service.config(), before);
    assert!(data.get_is_open(), "the demo refused the request, so the cooler stays visible");
    assert!(demo.window.global::<ShellData>().get_notice_is_problem());
}

#[test]
fn pending_handback_is_rechecked_even_if_a_disconnected_placeholder_was_listed() {
    let (demo, data) = devices();
    let before = demo.service.config();
    let mut state = demo.service.state();
    let report = Arc::make_mut(&mut state);
    report.devices.iter_mut().find(|device| device.id == HUB).unwrap().connected = false;
    report.channels.retain(|c| c.device_id != HUB);
    report.alerts.clone_from(&pending(HUB).alerts);
    demo.act(move |app| app.on_event(ServiceEvent::State(state)));
    assert_eq!(data.get_devices().iter().filter(|d| d.id == HUB).count(), 1);
    data.invoke_open(HUB.into());
    assert!(data.get_is_absent() && !data.get_has_control());
    data.invoke_forget();
    let question = demo.window.global::<QuestionData>();
    assert!(question.get_open() && question.get_text().contains(HUB));
    demo.pass(1);
    assert!(!data.get_is_absent(), "the hub is connected again");
    question.invoke_accepted();
    assert!(demo.service.take_asked().is_empty());
    assert_eq!(demo.service.config(), before);
}

#[test]
fn confirming_physical_removal_preserves_the_saved_refusal_and_all_settings() {
    const ID: &str = "commander-core:REMOVED";
    struct Acknowledge;
    impl ServiceClient for Acknowledge {
        fn listen(&self, _: Box<dyn Fn(ServiceEvent) + Send + Sync>) {}
        fn close(&self) {}
        fn call(&self, request: Request, _: Option<Vec<u8>>) -> Result<Reply, String> {
            match request {
                Request::ForgetAbsent(id) if id == ID => Ok((Response::Done, None)),
                _ => Err("Unexpected request".into()),
            }
        }
    }
    let (demo, data) = devices();
    demo.service.set_config(|config| {
        config.devices.insert(ID.into(), DeviceConfig { name: Some("Old cooler".into()), control: Some(false), ..Default::default() });
        config.lighting.zone_overrides.insert(format!("{ID}/fan"), Default::default());
    });
    let before = demo.service.config();
    demo.act(|app| {
        app.core.parts.service = Arc::new(Acknowledge);
        app.on_event(ServiceEvent::State(pending(ID)));
    });
    data.invoke_open(ID.into());
    data.invoke_forget();
    let question = demo.window.global::<QuestionData>();
    assert!(question.get_title().contains("Old cooler") && question.get_text().contains(ID));
    question.invoke_accepted();
    assert!(!data.get_is_open());
    assert!(demo.window.global::<ShellData>().get_notice().contains("unchanged"));
    assert_eq!(demo.ui.with(|app| app.core.session.snapshot()), Some(before));
}
