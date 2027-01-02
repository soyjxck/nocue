// SPDX-License-Identifier: GPL-3.0-or-later
use std::{cell::Cell, rc::Rc, sync::Arc};

use nocue_core::sensor::SensorInfo;
use nocue_window::QuestionData;

use super::*;
use crate::{
    demo::{
        render::{NORMAL, Scene},
        service::{Case, Pc},
    },
    headless,
};

fn reading(value: f64) -> ServiceEvent {
    let mut state = SystemState { cooling: CoolingStatus::Normal, ..Default::default() };
    state.sensors.push(SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature));
    state.values.insert(ids::COOLANT.into(), value);
    ServiceEvent::State(Arc::new(state))
}

fn sample(app: &mut App, value: f64) {
    let event = reading(value);
    receive(app, &event, app.core.now());
    app.on_event(event);
}

fn ready() -> Scene {
    headless::install().unwrap();
    let s = Scene::new(Pc::Small, Case::Normal, NORMAL, 1.0).unwrap();
    s.pass(2);
    s.act(|app| {
        app.go_to(Page::Settings);
        sample(app, 35.0);
    });
    assert!(!s.ui.with(|app| app.core.thermal.ready(&app.core)));
    s.act(|app| {
        app.core.thermal.enabled = true;
        sample(app, 35.0);
    });
    assert!(s.ui.with(|app| app.core.thermal.ready(&app.core)));
    s
}

fn armed() -> Scene {
    let s = ready();
    let settings = s.window.global::<SettingsData>();
    let question = s.window.global::<QuestionData>();
    assert!(!settings.get_thermal_armed());
    settings.invoke_arm_thermal(true);
    assert!(question.get_open());
    assert!(!question.get_can_accept());
    question.invoke_entry_edited("ARM".into());
    assert!(question.get_can_accept());
    question.invoke_accepted();
    assert!(settings.get_thermal_armed());
    s
}

#[test]
fn disarm_or_loss_of_service_prevents_the_action() {
    let s = armed();
    let settings = s.window.global::<SettingsData>();
    let question = s.window.global::<QuestionData>();
    settings.invoke_disarm_thermal();
    assert!(!settings.get_thermal_armed());
    settings.invoke_arm_thermal(true);
    question.invoke_entry_edited("ARM".into());
    question.invoke_accepted();
    assert!(settings.get_thermal_armed());
    s.act(|app| {
        receive(app, &ServiceEvent::Disconnected, app.core.now());
    });
    assert!(s.ui.with(|app| app.core.thermal.action.is_none()));
}

#[test]
fn an_update_cancels_an_armed_action() {
    let s = armed();
    s.act(|app| app.core.updates.starting_setup = true);
    let settings = s.window.global::<SettingsData>();
    assert!(!settings.get_thermal_armed());
    assert!(!settings.get_thermal_ready());
}

#[test]
fn a_confirmation_cannot_cross_a_service_reconnect() {
    let s = ready();
    let settings = s.window.global::<SettingsData>();
    let question = s.window.global::<QuestionData>();
    settings.invoke_arm_thermal(true);
    question.invoke_entry_edited("ARM".into());
    s.act(|app| {
        receive(app, &ServiceEvent::Disconnected, app.core.now());
        receive(app, &ServiceEvent::Connected, app.core.now());
        sample(app, 35.0);
    });
    question.invoke_accepted();
    assert!(!settings.get_thermal_armed());
}

#[test]
fn invalid_or_missing_readings_do_not_count() {
    let mut state = SystemState { cooling: CoolingStatus::Normal, ..Default::default() };
    state.sensors.push(SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Speed));
    state.values.insert(ids::COOLANT.into(), 53.0);
    assert!(Source::Coolant.read(&state).is_none());
    state.sensors.clear();
    state.sensors.push(SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature));
    assert_eq!(Source::Coolant.read(&state), Some(53.0));
    state.cooling = CoolingStatus::Disconnected;
    assert!(Source::Coolant.read(&state).is_none());
    state.cooling = CoolingStatus::Normal;
    for value in [f64::NAN, f64::INFINITY, -1.0, 0.0, 400.0] {
        state.values.insert(ids::COOLANT.into(), value);
        assert!(Source::Coolant.read(&state).is_none());
    }
    assert!(Source::Cpu.read(&state).is_none());
}

#[test]
fn temperature_changes_while_confirming_cannot_arm_an_already_hot_system() {
    let s = ready();
    let settings = s.window.global::<SettingsData>();
    let question = s.window.global::<QuestionData>();
    settings.invoke_arm_thermal(true);
    question.invoke_entry_edited("ARM".into());
    s.act(|app| sample(app, 52.0));
    question.invoke_accepted();
    assert!(!settings.get_thermal_armed());
    assert!(!settings.get_thermal_ready());
}

#[test]
fn no_action_on_stale_data_or_missing_telemetry() {
    let s = armed();
    s.act(|app| sample(app, 52.0));
    headless::pass(Duration::from_secs(4));
    s.ui.settle();
    assert!(!s.window.global::<SettingsData>().get_thermal_armed());
}

fn raise(s: &Scene) {
    for _ in 0..=10 {
        headless::pass(Duration::from_secs(1));
        s.ui.act(|app| sample(app, 52.0));
    }
}

fn countdown() -> Scene {
    let s = armed();
    raise(&s);
    s.catch_up();
    let question = s.window.global::<QuestionData>();
    assert!(question.get_open());
    assert_eq!(question.get_accept().as_str(), "Cancel action");
    s
}

#[test]
fn escape_cancels_the_warning_and_action() {
    let s = countdown();
    s.window.global::<QuestionData>().invoke_refused();
    assert!(!s.window.global::<SettingsData>().get_thermal_armed());
    assert!(!s.window.global::<QuestionData>().get_open());
}

#[test]
fn hidden_or_unfocused_warning_must_not_dispatch() {
    let s = countdown();
    let desk = listen(&s);
    let actions = Rc::new(Cell::new(0));
    for _ in 0..=31 {
        headless::pass(Duration::from_secs(1));
        let done = Rc::clone(&actions);
        s.ui.act(move |app| {
            sample(app, 52.0);
            poll_with(app, false, |_, _, _| done.set(done.get() + 1));
        });
    }
    assert_eq!(actions.get(), 0);
    assert!(!s.window.global::<SettingsData>().get_thermal_armed());
    assert!(matches!(notifications(&desk).as_slice(), [text] if text.contains("not in front")));
}

#[test]
fn one_confirmed_action_for_a_continuously_hot_sensor() {
    let s = countdown();
    let actions = Rc::new(Cell::new(0));
    for second in 1..=42 {
        headless::pass(Duration::from_secs(1));
        let done = Rc::clone(&actions);
        s.ui.act(move |app| {
            sample(app, 52.0);
            poll_with(app, true, |_, action, _| {
                assert!(matches!(action, Action::Shutdown));
                done.set(done.get() + 1);
            });
        });
        assert_eq!(actions.get(), i32::from(second >= 30));
    }
    assert!(!s.window.global::<SettingsData>().get_thermal_armed());
}

#[test]
fn fahrenheit_edits_are_bounded_and_locked_once_armed() {
    let mut thermal = Thermal { enabled: true, ..Default::default() };
    thermal.choose(ids::GPU_TEMPERATURE);
    thermal.limit(212, true);
    assert_eq!(thermal.rule.limit, 100.0);
    thermal.limit(i32::MIN, false);
    assert_eq!(thermal.rule.limit, 60.0);
    thermal.action = Some(Action::Shutdown);
    thermal.choose(ids::COOLANT);
    thermal.limit(100, false);
    assert_eq!(thermal.rule.limit, 60.0);
    assert_eq!(thermal.rule.source.id(), ids::GPU_TEMPERATURE);
}

fn listen(s: &Scene) -> Arc<crate::demo::DemoDesk> {
    let desk = Arc::new(crate::demo::DemoDesk::default());
    s.ui.with(|app| app.core.desk = desk.clone());
    desk
}

fn notifications(desk: &crate::demo::DemoDesk) -> Vec<String> {
    use crate::logic::alarms::Order;
    desk.told
        .lock()
        .expect("fake desktop")
        .iter()
        .filter_map(|order| match order {
            Order::Show(m) if m.code == "thermal" => Some(m.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn opening_from_the_tray_starts_the_full_countdown_only_after_visibility() {
    let s = armed();
    let desk = listen(&s);
    s.ui.close_window();
    raise(&s);
    // As in the native build closure, the new window isn't visible yet.
    let main = s.ui.make_window().expect("the tray opens the window");
    main.set_minimized(true);
    headless::pass(Duration::from_secs(1));
    s.ui.act(|app| sample(app, 52.0));
    let question = main.global::<QuestionData>();
    assert!(s.ui.warning() && !question.get_open());
    assert!(notifications(&desk).is_empty());
    main.set_visible(true);
    main.set_minimized(false);
    s.ui.settle();
    assert!(question.get_open() && question.get_title().contains("30 s"));
    s.ui.act(present);
    assert!(s.ui.warning());
    assert!(matches!(notifications(&desk).as_slice(), [text] if text.contains("30 seconds")));
    for second in 1..=30 {
        headless::pass(Duration::from_secs(1));
        s.ui.with(|app| {
            sample(app, 52.0);
            let mut fired = false;
            poll_with(app, true, |_, _, _| fired = true);
            assert_eq!(fired, second == 30);
        });
        s.ui.settle();
    }
    assert!(!question.get_open());
    assert_eq!(notifications(&desk).len(), 1);
}

#[test]
fn restoring_a_minimized_window_replaces_the_old_dialog_and_escape_cancels() {
    let s = armed();
    let desk = listen(&s);
    s.ui.act(|app| {
        app.open.as_mut().unwrap().shell.ask(Question::new("Old question", "", "Continue", |_| panic!("must not be accepted")));
    });
    s.window.set_minimized(true);
    raise(&s);
    s.catch_up();
    let question = s.window.global::<QuestionData>();
    assert_eq!(question.get_title(), "Old question");
    assert!(s.ui.warning());
    s.window.set_minimized(false);
    s.ui.settle();
    assert_eq!(question.get_accept(), "Cancel action");
    question.invoke_refused();
    s.catch_up();
    assert!(!s.ui.warning());
    assert_eq!(notifications(&desk).len(), 1, "user cancellation does not generate another warning");
}

#[test]
fn a_window_that_never_appears_times_out_even_with_fresh_reports() {
    let s = armed();
    let desk = listen(&s);
    s.window.set_visible(false);
    raise(&s);
    for _ in 0..4 {
        headless::pass(Duration::from_secs(1));
        s.ui.act(|app| sample(app, 52.0));
    }
    assert!(!s.ui.warning());
    assert!(matches!(notifications(&desk).as_slice(), [text] if text.contains(NOT_SHOWN)));
    s.window.set_visible(true);
    s.ui.act(present);
    assert!(!s.window.global::<QuestionData>().get_open());
}

#[test]
fn automatic_disarm_in_the_tray_is_reported_once_and_retained() {
    let s = armed();
    let desk = listen(&s);
    s.ui.close_window();
    s.act(|app| {
        receive(app, &ServiceEvent::Disconnected, app.core.now());
        receive(app, &ServiceEvent::Connected, app.core.now());
    });
    assert!(matches!(notifications(&desk).as_slice(), [text] if text.contains(INTERRUPTED)));
    let window = s.ui.make_window().expect("a window after reconnect");
    assert_eq!(window.global::<nocue_window::ShellData>().get_notice(), INTERRUPTED);
}

#[test]
fn losing_visibility_after_the_countdown_starts_is_an_announced_cancellation() {
    let s = countdown();
    let desk = listen(&s);
    s.window.set_minimized(true);
    s.catch_up();
    assert!(!s.ui.warning());
    assert!(matches!(notifications(&desk).as_slice(), [text] if text.contains(NOT_SHOWN)));
}
