// SPDX-License-Identifier: GPL-3.0-or-later
//! The first-run question, from its checkboxes through to the settings the service receives.

use nocue_core::{
    config::channel_key,
    ipc::{Request, ServiceEvent},
};
use nocue_window::RadiatorData;
use slint::Model;

use super::scene;
use crate::demo::{
    data,
    service::{COOLER, Case},
};

fn fan(port: u8) -> String {
    channel_key(COOLER, &port.to_string())
}

fn chosen(picker: &RadiatorData<'_>) -> Vec<String> {
    picker.get_fans().iter().filter(|fan| fan.is_on).map(|fan| fan.key.into()).collect()
}

#[test]
fn the_first_three_are_a_guess_until_confirmed() {
    let s = scene(Case::FirstStart);
    let picker = s.data::<RadiatorData>();
    assert!(picker.get_asks() && picker.get_can_accept());
    assert_eq!(picker.get_fans().row_count(), 6);
    assert_eq!(chosen(&picker), [1, 2, 3].map(fan));
    let before = s.service.config();
    assert!(before.groups.is_empty());
    picker.invoke_accepted();
    assert!(!picker.get_asks());
    let after = s.service.config();
    assert_eq!(after.groups, data::config().groups);
    assert_eq!(after.cooling, before.cooling);
    assert_eq!(s.service.take_asked(), [Request::SetGroups(after.groups.clone())]);
}

#[test]
fn the_lights_preview_one_pass_of_the_selected_ports_without_changing_speeds() {
    let s = scene(Case::FirstStart);
    let picker = s.data::<RadiatorData>();
    s.pass(12);
    assert!(picker.get_can_flash());
    s.service.take_asked();
    picker.invoke_tick(1);
    picker.invoke_tick(4);
    assert_eq!(chosen(&picker), [1, 3, 5].map(fan));
    picker.invoke_flash();
    assert!(!picker.get_can_flash());
    picker.invoke_flash();
    s.pass(18);
    assert_eq!(s.service.take_asked(), [1, 3, 5].map(|port| Request::Identify { zone: format!("{COOLER}/fan{port}") }));
    assert!(picker.get_can_flash() && picker.get_fans().iter().all(|fan| !fan.is_flashing));
    picker.invoke_accepted();
    let config = s.service.config();
    let [radiator, case] = config.groups.as_slice() else { panic!("two groups") };
    assert_eq!(radiator.radiator_of.as_deref(), Some(COOLER));
    assert_eq!(radiator.fans, [1, 3, 5].map(fan));
    assert_eq!(case.radiator_of, None);
    assert_eq!(case.fans, [2, 4, 6].map(fan));
}

#[test]
fn a_refused_flash_stops_the_pass_and_leaves_the_selection_alone() {
    let s = scene(Case::FirstStart);
    let picker = s.data::<RadiatorData>();
    s.pass(12);
    s.service.take_asked();
    s.service.refuse(Some("Unavailable."));
    picker.invoke_flash();
    s.ui.settle();
    assert!(s.notice().contains("Unavailable."));
    assert!(picker.get_can_flash() && picker.get_fans().iter().all(|fan| !fan.is_flashing));
    assert_eq!(chosen(&picker), [1, 2, 3].map(fan));
    s.pass(5);
    assert_eq!(s.service.take_asked(), [Request::Identify { zone: format!("{COOLER}/fan1") }]);
}

#[test]
fn skipping_keeps_the_fans_together_without_assigning_a_radiator() {
    let s = scene(Case::FirstStart);
    let picker = s.data::<RadiatorData>();
    for i in 0..3 {
        picker.invoke_tick(i);
    }
    assert!(!picker.get_can_accept());
    picker.invoke_accepted();
    assert!(s.service.config().groups.is_empty());
    picker.invoke_skipped();
    s.pass(4);
    assert!(!picker.get_asks());
    let config = s.service.config();
    let [all] = config.groups.as_slice() else { panic!("one group") };
    assert_eq!(all.radiator_of, None);
    assert_eq!(all.fans, [1, 2, 3, 4, 5, 6].map(fan));
    assert_eq!(s.service.take_asked(), [Request::SetGroups(config.groups.clone())]);
}

#[test]
fn a_change_of_ports_invalidates_the_old_answer_before_the_next_frame() {
    let s = scene(Case::FirstStart);
    s.service.turn_to(Case::SmallCooler);
    let state = s.service.state();
    s.act(move |app| {
        app.on_event(ServiceEvent::State(state));
        app.home(|page, cx| page.radiator.answer(cx, true));
    });
    let picker = s.data::<RadiatorData>();
    assert!(picker.get_asks());
    assert_eq!(picker.get_fans().row_count(), 3);
    assert_eq!(chosen(&picker), [1, 2].map(fan));
    assert!(s.service.config().groups.is_empty());
}

#[test]
fn a_stale_prompt_cannot_replace_another_windows_choices() {
    let s = scene(Case::FirstStart);
    s.act(|app| {
        app.on_event(ServiceEvent::Config(data::config().into()));
        app.home(|page, cx| page.radiator.answer(cx, false));
    });
    assert!(!s.data::<RadiatorData>().get_asks());
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn an_alarm_or_disconnection_stops_identification_and_cancels_the_question() {
    let s = scene(Case::FirstStart);
    let picker = s.data::<RadiatorData>();
    s.service.turn_to(Case::PumpStopped);
    s.pass(5);
    assert!(!picker.get_asks());
    picker.invoke_accepted();
    assert!(s.service.take_asked().is_empty());
    s.service.turn_to(Case::Normal);
    s.pass(1);
    assert!(picker.get_asks());
    assert!(s.service.take_asked().is_empty(), "the preview should not restart after an alert");
    s.service.connect(false);
    s.ui.settle();
    picker.invoke_skipped();
    s.pass(5);
    assert!(!picker.get_asks());
    assert!(s.service.take_asked().is_empty());
    assert!(s.service.config().groups.is_empty());
}
