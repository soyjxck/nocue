// SPDX-License-Identifier: GPL-3.0-or-later
use std::{cell::Cell, rc::Rc, sync::Arc};

use nocue_core::sensor::SensorInfo;
use nocue_window::QuestionData;
use slint::ComponentHandle;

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

fn countdown() -> Scene {
    let s = armed();
    for _ in 0..=10 {
        headless::pass(Duration::from_secs(1));
        s.ui.act(|app| sample(app, 52.0));
    }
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
