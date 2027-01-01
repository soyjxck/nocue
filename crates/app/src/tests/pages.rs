// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
};

use nocue_core::{
    config::{
        CRITICAL_COOLANT, ChannelRule, CoolingProfile, CurvePoint, EffectKind, EffectSettings, MAX_COLORS, MAX_NAME, MAX_POINTS,
        MAX_PROFILES, NoCueConfig, RuleKind, ScreenFace, channel_key,
    },
    import::{IcueImage, IcueImport, IcueImporter},
    ipc::{MAX_MEDIA_BYTES, Request},
    sensor::ids,
};
use nocue_window::{
    Choices, ColorData, CoolingData, CurveData, CurveKey, HomeData, LightingData, Page, QuestionData, ScreenData, SettingsData, ShellData,
    Spot, StageData,
};

use super::{Folder, scene, scene_with};
use crate::{
    demo::{
        DemoDesk,
        data::{OWN_PROFILE, PICTURES},
        render::Scene,
        service::{COOLER, Case, MEMORY},
    },
    logic::{advice::Notifications, session::Link, units},
};

fn names(choices: &Choices) -> Vec<String> {
    choices.items.iter().map(|c| c.name).collect()
}

fn chosen_group(cooling: &CoolingData) -> Option<String> {
    cooling.get_groups().row_data(usize::try_from(cooling.get_group()).ok()?).map(|g| g.name)
}

fn chosen(choices: &Choices) -> Option<String> {
    choices.items.row_data(usize::try_from(choices.current).ok()?).map(|c| c.name)
}

fn own(config: &NoCueConfig) -> &CoolingProfile {
    config.cooling.profiles.iter().find(|p| p.id == OWN_PROFILE).expect("the demo has it")
}

/// The key of a fan in the settings.
fn fan(number: u8) -> String {
    channel_key(COOLER, &number.to_string())
}

fn percents(points: &[CurvePoint]) -> Vec<u8> {
    points.iter().map(|p| p.percent).collect()
}

/// The cooling page with the profile that can be changed.
fn cooling() -> Scene {
    let s = scene(Case::Normal);
    s.open(Page::Cooling);
    s.data::<CoolingData>().invoke_choose_profile(OWN_PROFILE.into());
    s.catch_up();
    s.service.take_asked();
    s
}

fn on(case: Case, page: Page) -> Scene {
    let s = scene(case);
    s.open(page);
    s
}

// Home

#[test]
fn home_switches_the_profile_with_one_click() {
    let s = scene(Case::Normal);
    let home = s.data::<HomeData>();
    assert_eq!(names(&home.get_profiles()), ["Quiet", "Balanced", "Performance", "Max", "Late night"]);
    home.invoke_choose_profile("quiet".into());
    assert_eq!(s.service.config().cooling.active_profile_id, "quiet");
    assert_eq!(chosen(&home.get_profiles()).as_deref(), Some("Quiet"));
    // Choosing it again is nothing to send, and nothing to undo.
    s.service.take_asked();
    home.invoke_choose_profile("quiet".into());
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn home_keeps_showing_the_old_profile_when_the_service_refuses() {
    let s = scene(Case::Normal);
    s.service.refuse(Some("No."));
    s.data::<HomeData>().invoke_choose_profile("max".into());
    assert_eq!(chosen(&s.data::<HomeData>().get_profiles()).as_deref(), Some("Balanced"));
    assert_eq!(s.notice(), "That change wasn't saved. No.");
    assert!(s.data::<ShellData>().get_notice_is_problem());
}

#[test]
fn home_shows_what_there_is() {
    let s = scene(Case::SmallCooler);
    let parts: Vec<String> = s.data::<StageData>().get_parts().iter().filter(|p| !p.key.is_empty()).map(|p| p.name).collect();
    assert_eq!(parts, ["Pump", "Fan 1", "Fan 2", "Fan 3"]);
}

#[test]
fn home_says_when_a_fan_does_not_turn() {
    let s = scene(Case::Troubles);
    let stuck: Vec<_> = s.data::<StageData>().get_parts().iter().filter(|p| p.is_stuck).collect();
    assert_eq!(stuck.iter().map(|p| (p.name.as_str(), p.value.as_str())).collect::<Vec<_>>(), [("Fan 5", "Not turning")]);
    assert!(s.data::<ShellData>().get_attention());
}

#[test]
fn home_puts_a_stopped_pump_before_everything_else() {
    let s = scene(Case::PumpStopped);
    let status = s.data::<HomeData>().get_status();
    assert!(status.title.contains("pump may have stopped") && status.text.contains("shut the PC down"), "{status:?}");
    assert_eq!(status.word, "Critical");
}

#[test]
fn closing_icue_asks_first() {
    let s = scene(Case::IcueRunning);
    let (home, question) = (s.data::<HomeData>(), s.data::<QuestionData>());
    assert_eq!((home.get_temperatures().row_count(), s.data::<StageData>().get_parts().row_count()), (0, 0));
    home.invoke_fix_status(false);
    assert!(question.get_open());
    question.invoke_refused();
    assert!(!question.get_open() && s.service.take_asked().is_empty());
    home.invoke_fix_status(false);
    question.invoke_accepted();
    assert_eq!(s.service.take_asked(), [Request::CloseIcue]);
    // When that fails, it says what to do instead.
    s.service.refuse(Some("Access denied."));
    home.invoke_fix_status(false);
    question.invoke_accepted();
    assert!(s.notice().contains("choose Quit"), "{}", s.notice());
}

#[test]
fn home_follows_the_temperature_unit() {
    let s = scene(Case::Normal);
    let first = || s.data::<HomeData>().get_temperatures().row_data(0).expect("the coolant");
    assert_eq!(first().unit, "°C");
    s.service.set_config(|c| c.general.fahrenheit = true);
    s.ui.settle();
    assert_eq!(first().unit, "°F");
    let shown: f32 = first().value.parse().expect("a number");
    assert!((80.0..100.0).contains(&shown), "{shown}");
}

// Cooling

#[test]
fn editing_a_built_in_profile_offers_a_copy_and_puts_the_edit_there() {
    let s = on(Case::Normal, Page::Cooling);
    let (cooling, question) = (s.data::<CoolingData>(), s.data::<QuestionData>());
    cooling.invoke_choose_kind("fixed".into());
    assert!(question.get_title().contains("Balanced"));
    assert!(cooling.get_is_curve(), "nothing has changed yet");
    question.invoke_accepted();
    assert_eq!((cooling.get_name().as_str(), cooling.get_is_built_in(), cooling.get_is_curve()), ("My Balanced", false, false));
    let config = s.service.config();
    let copy = config.cooling.profiles.iter().find(|p| p.name == "My Balanced").expect("the copy");
    assert_eq!((&copy.id, copy.fans.kind), (&config.cooling.active_profile_id, RuleKind::Fixed));
    assert!(copy.pump.points.len() > 1, "the rest is like the original");
}

#[test]
fn saying_no_to_the_copy_changes_nothing() {
    let s = on(Case::Normal, Page::Cooling);
    s.service.take_asked();
    let cooling = s.data::<CoolingData>();
    cooling.invoke_set_fixed(40);
    s.data::<QuestionData>().invoke_refused();
    cooling.invoke_choose_sensor(ids::CPU_TEMPERATURE.into());
    s.data::<QuestionData>().invoke_refused();
    // The same goes for a fan of its own, which is another way in.
    cooling.invoke_add_single_fan(fan(2));
    s.data::<QuestionData>().invoke_refused();
    s.wait(300);
    assert!(s.service.take_asked().is_empty());
    assert_eq!(chosen(&cooling.get_sensors()).as_deref(), Some("Coolant"));
    assert_eq!(chosen_group(&cooling).as_deref(), Some("All fans"));
}

#[test]
fn a_single_fan_on_a_built_in_profile_goes_into_the_copy() {
    let s = on(Case::Normal, Page::Cooling);
    s.data::<CoolingData>().invoke_add_single_fan(fan(2));
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!(chosen_group(&s.data::<CoolingData>()).as_deref(), Some("Fan 2"));
    let config = s.service.config();
    assert_eq!(config.cooling.profiles[1].overrides.keys().collect::<Vec<_>>(), [&fan(2)]);
}

#[test]
fn a_new_profile_needs_a_name_of_its_own() {
    let s = on(Case::Normal, Page::Cooling);
    let question = s.data::<QuestionData>();
    s.data::<CoolingData>().invoke_new();
    assert_eq!(question.get_entry(), "My profile");
    assert!(question.get_can_accept());
    let long = "x".repeat(MAX_NAME + 1);
    for wrong in ["", "   ", "quiet", "LATE NIGHT", &long] {
        question.invoke_entry_edited(wrong.into());
        assert!(!question.get_can_accept() && !question.get_entry_problem().is_empty(), "{wrong}");
        question.invoke_accepted();
        assert!(question.get_open(), "Enter does nothing while there is a problem");
    }
    question.invoke_entry_edited("  Summer ".into());
    question.invoke_accepted();
    assert_eq!(s.data::<CoolingData>().get_name(), "Summer");
    assert_eq!(s.service.config().cooling.profiles.last().map(|p| p.name.clone()).as_deref(), Some("Summer"));
}

#[test]
fn copy_rename_delete_and_undo() {
    let s = cooling();
    let (cooling, question) = (s.data::<CoolingData>(), s.data::<QuestionData>());
    cooling.invoke_copy();
    assert_eq!(cooling.get_name(), "Late night copy");
    cooling.invoke_copy();
    assert_eq!(cooling.get_name(), "Late night copy copy");
    cooling.invoke_rename();
    question.invoke_entry_edited("Winter".into());
    question.invoke_accepted();
    assert_eq!(cooling.get_name(), "Winter");
    cooling.invoke_delete();
    assert!(question.get_title().contains("Winter"));
    question.invoke_accepted();
    assert_eq!(cooling.get_name(), "Balanced");
    assert!(s.service.config().cooling.profiles.iter().all(|p| p.name != "Winter"));
    cooling.invoke_undo();
    assert_eq!(cooling.get_name(), "Winter");
}

#[test]
fn a_full_list_of_profiles_says_so() {
    let s = on(Case::Normal, Page::Cooling);
    s.service.set_config(|c| {
        c.cooling.profiles = (0..MAX_PROFILES)
            .map(|i| CoolingProfile { id: format!("user-{i}"), name: format!("Profile {i}"), ..Default::default() })
            .collect();
    });
    s.ui.settle();
    s.service.take_asked();
    let cooling = s.data::<CoolingData>();
    let steps: [fn(&CoolingData); 3] = [|c| c.invoke_new(), |c| c.invoke_copy(), |c| c.invoke_set_fixed(40)];
    for step in steps {
        s.data::<ShellData>().invoke_dismiss_notice();
        step(&cooling);
        assert!(s.notice().contains("up to 50 profiles"), "{}", s.notice());
        assert!(!s.data::<QuestionData>().get_open());
    }
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn one_fan_can_go_its_own_way_and_come_back() {
    let s = cooling();
    let cooling = s.data::<CoolingData>();
    let groups: Vec<_> = cooling.get_groups().iter().map(|g| (g.name.to_string(), g.parts.row_count())).collect();
    assert_eq!(groups, [("Pump".into(), 1), ("All fans".into(), 0), ("Radiator".into(), 2), ("Case fans".into(), 3), ("Fan 3".into(), 1)]);
    let single: Vec<String> = cooling.get_single_fans().iter().map(|f| f.name).collect();
    assert_eq!(single, ["Radiator", "Case fans", "Fan 1", "Fan 2", "Fan 4", "Fan 5", "Fan 6"]);
    cooling.invoke_add_single_fan(fan(5));
    assert_eq!(cooling.get_part_name(), "Fan 5");
    assert_eq!(own(&s.service.config()).overrides[&fan(5)].points, own(&s.service.config()).fans.points);
    cooling.invoke_choose_kind("fixed".into());
    cooling.invoke_set_fixed(30);
    s.wait(300);
    assert_eq!(own(&s.service.config()).overrides[&fan(5)].fixed_percent, 30);
    assert_eq!(own(&s.service.config()).fans.kind, RuleKind::Curve);
    cooling.invoke_follow_others();
    assert_eq!(own(&s.service.config()).overrides.keys().collect::<Vec<_>>(), [&fan(3)]);
    assert_eq!(chosen_group(&cooling).as_deref(), Some("All fans"));
}

#[test]
fn pairing_guide_works_without_a_receiver_and_never_contacts_the_service() {
    let s = on(Case::Normal, Page::Devices);
    s.service.take_asked();
    let ui = s.data::<nocue_window::DevicesData>();
    ui.invoke_pairing_guide();
    assert!(ui.get_pairing());
    assert!(!ui.get_pairing_can_copy());
    ui.invoke_pairing_model(0, "2B02".into());
    assert!(ui.get_pairing_steps().contains("Delete"));
    assert!(ui.get_pairing_can_copy());
    assert_eq!(ui.get_pairing_second().items.row_count(), 0);
    ui.invoke_pairing_model(0, "1B6E".into());
    ui.invoke_pairing_model(1, "1B98".into());
    assert!(names(&ui.get_pairing_third()).iter().any(|s| s.contains("0A69")));
    ui.invoke_pairing_mode("bluetooth".into());
    assert!(ui.get_pairing_steps().contains("F6"));
    assert!(ui.get_bt_visible() && !ui.get_bt_ready());
    ui.invoke_bt_scan();
    assert!(ui.get_bt_status().contains("demo"));
    assert_eq!(ui.get_pairing_second().items.row_count(), 0);
    ui.invoke_back();
    assert!(!ui.get_pairing());
    s.catch_up();
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn measuring_a_fan_requires_confirming_the_specific_port_and_never_saves_a_profile() {
    let s = cooling();
    let ui = s.data::<CoolingData>();
    let before = s.service.config();
    ui.invoke_calibrate_fan(fan(0));
    assert!(s.service.take_asked().is_empty());
    ui.invoke_calibrate_fan(fan(5));
    assert!(s.service.take_asked().is_empty());
    s.data::<QuestionData>().invoke_accepted();
    s.catch_up();
    assert_eq!(s.service.take_asked(), [Request::CalibrateFan { fan: Some(fan(5)) }]);
    assert_eq!(s.service.config(), before);
}

#[test]
fn choose_a_case_fan_rpm_target_and_leave_the_pump_alone() {
    let s = cooling();
    let ui = s.data::<CoolingData>();
    let before = s.service.config();
    ui.invoke_add_single_fan(fan(5));
    assert!(names(&ui.get_sensors()).iter().any(|s| s.contains("Hotter of CPU and GPU")));
    ui.invoke_choose_kind("rpm".into());
    assert_eq!(ui.get_fixed().unit, "RPM");
    ui.invoke_set_fixed(1150);
    s.wait(300);
    let after = s.service.config();
    let rule = &own(&after).overrides[&fan(5)];
    assert_eq!((rule.kind, rule.target_rpm), (RuleKind::Rpm, Some(1150)));
    assert_eq!(own(&after).pump, own(&before).pump);
    assert_eq!(own(&after).fans, own(&before).fans);
    ui.invoke_choose_part("*pumps".into());
    assert!(!names(&ui.get_kinds()).contains(&"Target RPM".to_string()));
}

#[test]
fn the_radiator_and_case_fans_can_run_at_different_speeds() {
    let s = cooling();
    let cooling = s.data::<CoolingData>();
    // Start with all six following the same curve.
    cooling.invoke_choose_part(fan(3));
    cooling.invoke_follow_others();
    let before = s.service.config();
    for (name, speed) in [("Radiator", 72), ("Case fans", 38)] {
        let item = cooling.get_single_fans().iter().find(|item| item.name == name).expect("a group in the menu");
        assert_eq!(item.detail, "3 fans");
        cooling.invoke_add_single_fan(item.id);
        assert_eq!(chosen_group(&cooling).as_deref(), Some(name));
        assert!(cooling.get_is_curve());
        cooling.invoke_choose_kind("fixed".into());
        cooling.invoke_set_fixed(speed);
        s.wait(300);
    }
    let after = s.service.config();
    assert_eq!(after.groups, before.groups);
    assert_eq!(own(&after).pump, own(&before).pump);
    assert_eq!(own(&after).fans, own(&before).fans);
    assert!(own(&after).overrides.is_empty());
    let duties: Vec<_> = s.service.state().channels.iter().filter_map(|channel| channel.duty).collect();
    assert_eq!(duties, [55, 72, 72, 72, 38, 38, 38]);
    cooling.invoke_follow_others();
    assert_eq!(own(&s.service.config()).groups.len(), 1);
    let state = s.service.state();
    assert!(state.channels[1..=3].iter().all(|c| c.duty == Some(72)));
    assert!(state.channels[4..=6].iter().all(|c| c.follows.as_deref() == Some(ids::COOLANT)));
}

#[test]
fn a_fan_with_its_own_rule_can_go_back_to_its_group() {
    let s = cooling();
    let cooling = s.data::<CoolingData>();
    // In the demo, Fan 3 follows the graphics card and is mounted on the radiator.
    let radiator = cooling.get_single_fans().iter().find(|item| item.name == "Radiator").expect("a radiator");
    cooling.invoke_add_single_fan(radiator.id);
    cooling.invoke_choose_kind("fixed".into());
    cooling.invoke_set_fixed(73);
    s.wait(300);
    let state = s.service.state();
    assert!(state.channels[1..=2].iter().all(|c| c.duty == Some(73)));
    assert_eq!(state.channels[3].follows.as_deref(), Some(ids::GPU_TEMPERATURE));
    cooling.invoke_choose_part(fan(3));
    assert!(cooling.get_can_follow());
    assert_eq!(cooling.get_follow_label(), "Same as its group");
    cooling.invoke_follow_others();
    assert!(s.service.state().channels[1..=3].iter().all(|c| c.duty == Some(73)));
    assert!(own(&s.service.config()).overrides.is_empty());
}

#[test]
fn the_pump_stays_at_half_speed_or_more() {
    let s = cooling();
    let cooling = s.data::<CoolingData>();
    cooling.invoke_choose_part("*pumps".into());
    assert_eq!(cooling.get_fixed().least, 50);
    cooling.invoke_set_fixed(10);
    assert_eq!(cooling.get_fixed().value, 50);
    cooling.invoke_choose_kind("curve".into());
    let curve = s.data::<CurveData>();
    curve.invoke_select(0);
    curve.invoke_set_percent(10);
    s.wait(300);
    assert!(own(&s.service.config()).pump.points.iter().all(|p| p.percent >= 50));
    assert!(curve.get_least() > 0.49);
}

#[test]
fn a_rule_without_a_curve_gets_a_sensible_one() {
    let s = cooling();
    s.service.set_config(|c| c.cooling.profiles[0].fans = ChannelRule { fixed_percent: 40, ..Default::default() });
    s.ui.settle();
    s.data::<CoolingData>().invoke_choose_kind("curve".into());
    assert!(own(&s.service.config()).fans.points.len() > 2);
}

#[test]
fn a_point_can_be_typed_moved_and_removed() {
    let s = cooling();
    let curve = s.data::<CurveData>();
    curve.invoke_select(1);
    assert_eq!(curve.get_point_title(), "Point 2 of 5");
    assert_eq!((curve.get_point_degrees().least, curve.get_point_degrees().most), (31, 39));
    curve.invoke_set_degrees(37);
    curve.invoke_set_percent(99);
    s.wait(300);
    let points = own(&s.service.config()).fans.points.clone();
    assert_eq!((points[1], percents(&points)), (CurvePoint::new(37.0, 99), vec![15, 99, 99, 99, 100]));
    curve.invoke_remove();
    assert_eq!(own(&s.service.config()).fans.points.len(), 4);
    assert_eq!(curve.get_points().row_count(), 4);
}

/// A place in the plot, which reaches from 20 to 60 degrees and is ten wide for each of them, and four high for each percent.
fn spot(degrees: f32, percent: f32) -> Spot {
    Spot { x: (degrees - 20.0) * 10.0, y: (100.0 - percent) * 4.0, width: 400.0, height: 400.0 }
}

#[test]
fn a_drag_reaches_the_service_as_one_call_and_undo_takes_it_back() {
    let s = cooling();
    let curve = s.data::<CurveData>();
    let before = own(&s.service.config()).fans.points.clone();
    curve.invoke_press(spot(40.0, 38.0));
    for i in 0..10u8 {
        curve.invoke_move(spot(40.0, 38.0 + f32::from(i)), true);
        s.wait(20);
    }
    assert!(s.service.take_asked().is_empty(), "still dragging");
    curve.invoke_release();
    s.wait(300);
    assert!(matches!(s.service.take_asked().as_slice(), [Request::SetCooling(_)]));
    assert_eq!(own(&s.service.config()).fans.points[2], CurvePoint::new(40.0, 47));
    s.data::<ShellData>().invoke_undo();
    assert_eq!(own(&s.service.config()).fans.points, before);
}

#[test]
fn a_full_curve_takes_no_more_points() {
    let s = cooling();
    s.service.set_config(|c| {
        c.cooling.profiles[0].fans.points = (0..MAX_POINTS).map(|i| CurvePoint::new(22.0 + i as f64 * 2.0, 50)).collect();
    });
    s.ui.settle();
    let curve = s.data::<CurveData>();
    curve.invoke_move(spot(58.0, 60.0), false);
    assert!(!curve.get_has_ghost());
    curve.invoke_press(spot(58.0, 60.0));
    curve.invoke_release();
    curve.invoke_key(CurveKey::Add, false);
    s.wait(300);
    assert_eq!(curve.get_points().row_count(), MAX_POINTS);
    assert!(curve.get_hint().contains("16 points are the most"), "{}", curve.get_hint());
}

#[test]
fn in_fahrenheit_the_numbers_change_but_not_the_curve() {
    let s = cooling();
    let (cooling, curve) = (s.data::<CoolingData>(), s.data::<CurveData>());
    s.data::<SettingsData>().invoke_choose_unit("f".into());
    curve.invoke_select(2);
    let limit = units::from_celsius(s.service.config().cooling.critical_coolant, true).round() as i32;
    assert_eq!((curve.get_point_degrees().value, cooling.get_limit().value), (104, limit));
    curve.invoke_set_degrees(106);
    s.wait(300);
    let stored = own(&s.service.config()).fans.points[2].temperature;
    assert!((stored - 41.11).abs() < 0.1, "{stored}");
    assert_eq!(curve.get_point_degrees().value, 106);
    cooling.invoke_set_limit(122);
    assert_eq!(s.service.config().cooling.critical_coolant, 50.0);
    // Out of range in one unit or the other: held back here already.
    cooling.invoke_set_limit(500);
    assert_eq!(s.service.config().cooling.critical_coolant, *CRITICAL_COOLANT.end());
}

#[test]
fn a_sensor_that_is_gone_stays_visible_as_gone() {
    let s = cooling();
    s.service.set_config(|c| c.cooling.profiles[0].fans.sensor_id = "disk.temperature".into());
    s.ui.settle();
    let sensors = s.data::<CoolingData>().get_sensors();
    let shown = sensors.items.row_data(sensors.current as usize).expect("it is chosen");
    assert_eq!((shown.name.as_str(), shown.detail.as_str()), ("disk.temperature", "no reading"));
    let curve = s.data::<CurveData>();
    assert!(!curve.get_now().shown && curve.get_limit() >= 1.0);
}

#[test]
fn nothing_can_be_changed_while_the_service_is_away() {
    let s = cooling();
    s.service.connect(false);
    s.ui.settle();
    assert!(!s.data::<ShellData>().get_can_change());
    assert!(s.data::<ShellData>().get_banner().title.contains("Reconnecting"));
    s.data::<CoolingData>().invoke_choose_kind("fixed".into());
    assert_eq!(s.data::<CoolingData>().get_name(), "Late night", "the page stays as it was");
    assert!(s.data::<CoolingData>().get_is_curve());
    s.pass(10);
    assert!(s.data::<ShellData>().get_banner().title.contains("isn't answering"));
    s.service.connect(true);
    s.pass(1);
    assert!(s.data::<ShellData>().get_can_change() && !s.data::<ShellData>().get_has_banner());
}

// Lighting

fn effects(s: &Scene) -> Vec<String> {
    s.data::<LightingData>().get_effects().iter().map(|e| e.name).collect()
}

#[test]
fn the_picture_has_every_lit_part() {
    let s = on(Case::Normal, Page::Lighting);
    let stage = s.data::<StageData>();
    let parts: Vec<String> = stage.get_parts().iter().map(|p| p.name).collect();
    assert_eq!(parts, ["Pump", "Fan 1", "Fan 2", "Fan 3", "Fan 4", "Fan 5", "Fan 6", "Memory 1", "Memory 2"]);
    assert_eq!(stage.get_pictures().row_count(), 9);
    let pump = stage.get_pictures().row_data(0).expect("pump").size();
    // Leave room for the hoses and two separate banks of three fans, keeping the display legible.
    assert!(pump.width >= 140 && pump.width == pump.height, "{pump:?}");
    assert_eq!(stage.get_bodies().row_count(), 1);
    assert_eq!(stage.get_hoses().row_count(), 1);
    assert_eq!(effects(&s), EffectKind::ALL.map(EffectKind::name));
}

#[test]
fn a_smaller_cooler_has_a_smaller_picture() {
    let s = on(Case::SmallCooler, Page::Lighting);
    assert_eq!(s.data::<StageData>().get_parts().row_count(), 4);
}

#[test]
fn an_effect_for_one_part_leaves_the_rest_alone() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    let key = format!("{COOLER}/fan2");
    lighting.invoke_choose_part(key.as_str().into());
    assert_eq!(names(&lighting.get_targets()), ["Everything", "Fan 2"]);
    assert_eq!(lighting.get_effect(), -1, "it only follows the others");
    lighting.invoke_choose_effect(EffectKind::RainbowWave.name().into());
    let config = s.service.config();
    assert_eq!((config.lighting.zone_overrides[&key].kind, config.lighting.effect.kind), (EffectKind::RainbowWave, EffectKind::ColorWave));
    let fan = s.data::<StageData>().get_parts().row_data(2).expect("Fan 2");
    assert!(fan.has_own_effect && fan.spoken.contains("own effect"));
    assert_eq!(lighting.get_follow_label(), "Same as everything");
    lighting.invoke_follow_others();
    assert!(s.service.config().lighting.zone_overrides.is_empty());
    // Clicking the part again goes back to everything.
    lighting.invoke_choose_part(key.as_str().into());
    assert_eq!(chosen(&lighting.get_targets()).as_deref(), Some("Everything"));
}

#[test]
fn an_effect_gets_the_colours_it_needs() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    let colors = || lighting.get_colors().row_count();
    lighting.invoke_choose_effect(EffectKind::Static.name().into());
    assert_eq!((colors(), lighting.get_can_add_color()), (1, false));
    lighting.invoke_choose_effect(EffectKind::ColorWave.name().into());
    assert_eq!(colors(), 3);
    lighting.invoke_choose_effect(EffectKind::Temperature.name().into());
    let cold = EffectSettings::usual(EffectKind::Temperature).colors[0].to_string();
    assert!(lighting.get_colors().row_data(0).is_some_and(|c| c.spoken.contains(&cold)), "blue means cold");
    lighting.invoke_choose_effect(EffectKind::RainbowWave.name().into());
    assert!(!lighting.get_has_colors());
}

#[test]
fn colours_can_be_added_changed_and_removed() {
    let s = on(Case::Normal, Page::Lighting);
    let (lighting, color) = (s.data::<LightingData>(), s.data::<ColorData>());
    lighting.invoke_add_color();
    assert_eq!((lighting.get_colors().row_count(), lighting.get_color()), (4, 3));
    color.invoke_set_code("#010203".into());
    s.wait(300);
    assert_eq!(s.service.config().lighting.effect.colors[3].to_string(), "#010203");
    color.invoke_set_code("nonsense".into());
    assert_eq!(color.get_code(), "#010203");
    for _ in 0..5 {
        lighting.invoke_remove_color(0);
    }
    assert_eq!(s.service.config().lighting.effect.colors.len(), 2);
    assert!(!lighting.get_can_remove_color());
    for _ in 0..12 {
        lighting.invoke_add_color();
    }
    assert_eq!(s.service.config().lighting.effect.colors.len(), MAX_COLORS);
    assert!(!lighting.get_can_add_color() && lighting.get_colors_note().contains("8 colours are the most"));
}

#[test]
fn the_colour_square_keeps_its_hue_in_the_corners() {
    let s = on(Case::Normal, Page::Lighting);
    let (lighting, color) = (s.data::<LightingData>(), s.data::<ColorData>());
    lighting.invoke_choose_color(0);
    let hue = color.get_hue();
    color.invoke_set_square(0.0, 1.0);
    assert_eq!(color.get_code(), "#FFFFFF");
    s.wait(300);
    color.invoke_set_square(1.0, 0.0);
    s.wait(300);
    assert_eq!(color.get_code(), "#000000");
    color.invoke_set_square(1.0, 1.0);
    assert!((color.get_hue() - hue).abs() < 0.001);
    assert_eq!(color.get_code(), "#0078FF");
}

#[test]
fn identify_flashes_the_chosen_part_once() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    assert!(!lighting.get_has_light());
    let zone = format!("{MEMORY}/dimm1");
    lighting.invoke_choose_part(zone.as_str().into());
    s.service.take_asked();
    lighting.invoke_identify();
    lighting.invoke_identify();
    assert_eq!(s.service.take_asked(), [Request::Identify { zone }]);
    assert_eq!((lighting.get_identify_label().as_str(), lighting.get_can_identify()), ("Flashing…", false));
    s.wait(3200);
    assert_eq!((lighting.get_identify_label().as_str(), lighting.get_can_identify()), ("Identify", true));
    s.service.refuse(Some("It's gone."));
    lighting.invoke_identify();
    assert!(lighting.get_can_identify() && s.notice().contains("It's gone."));
}

#[test]
fn a_still_picture_is_not_drawn_again() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    let fan = || s.data::<StageData>().get_pictures().row_data(1).expect("a fan");
    let moving = fan();
    s.wait(100);
    assert_ne!(fan(), moving, "a wave moves");
    lighting.invoke_choose_effect(EffectKind::Static.name().into());
    s.pass(2);
    let still = fan();
    s.pass(3);
    assert_eq!(fan(), still);
}

// Screen

#[test]
fn switching_the_screen_off_leaves_a_way_to_switch_it_on() {
    let s = on(Case::Normal, Page::Screen);
    let screen = s.data::<ScreenData>();
    screen.invoke_set_on(false);
    s.pass(1);
    assert!(screen.get_has_screen() && !screen.get_is_on());
    screen.invoke_set_on(true);
    assert!(s.service.config().screen.enabled);
}

#[test]
fn a_cooler_without_a_screen_says_so() {
    let s = on(Case::SmallCooler, Page::Screen);
    let screen = s.data::<ScreenData>();
    assert!(!screen.get_has_screen() && screen.get_no_screen().contains("No pump screen"));
}

#[test]
fn an_added_picture_is_shown_right_away() {
    let folder = Folder::new("added");
    let file = folder.write(PICTURES[1].0, PICTURES[1].1);
    let s = scene_with(Case::Normal, Arc::new(DemoDesk { files: vec![file], ..Default::default() }));
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    screen.invoke_add();
    assert_eq!(s.notice(), "");
    let config = s.service.config();
    assert_eq!(config.screen.face, ScreenFace::Image);
    assert_eq!(screen.get_pictures().row_count(), 1);
    let tile = screen.get_pictures().row_data(0).expect("the picture");
    assert_eq!((Some(tile.id.as_str()), tile.name.as_str()), (config.screen.media_id.as_deref(), "Rings"));
    assert!(tile.is_animated && tile.has_thumbnail && !screen.get_is_loading());
    let first = screen.get_preview();
    s.wait(300);
    assert_ne!(screen.get_preview(), first, "it moves");

    screen.invoke_delete();
    assert!(s.data::<QuestionData>().get_title().contains("Rings"));
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!((screen.get_pictures().row_count(), s.service.config().screen.media_id.clone()), (0, None));
    assert!(screen.get_nothing_chosen().contains("Add one"), "the pump has nothing to show now");
}

/// Somebody clicks "Picture" before there is any. The pump used to go dark then.
#[test]
fn picture_without_any_asks_for_one_and_a_no_changes_nothing() {
    let desk = Arc::new(DemoDesk::default());
    let s = scene_with(Case::Normal, desk.clone());
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    let (before, face) = (s.service.config().screen.clone(), chosen(&screen.get_faces()));
    s.service.take_asked();
    screen.invoke_choose_face("picture".into());
    s.pass(2);
    assert_eq!(desk.dialogs.load(Ordering::Relaxed), 1);
    assert_eq!((&s.service.config().screen, chosen(&screen.get_faces())), (&before, face));
    assert!(!s.service.take_asked().iter().any(|r| matches!(r, Request::SetScreen(_) | Request::AddMedia { .. })), "nothing is saved");
    assert!(!screen.get_can_undo() && s.notice().is_empty());
}

#[test]
fn picture_without_any_shows_the_one_that_is_added_then() {
    let folder = Folder::new("first");
    let files = [folder.write(PICTURES[0].0, PICTURES[0].1), folder.write("notes.txt", b"no picture")];
    let [picture, text] = files.map(|file| Arc::new(DemoDesk { files: vec![file], ..Default::default() }));
    let s = scene_with(Case::Normal, text);
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    let before = s.service.config().screen.clone();
    screen.invoke_choose_face("picture".into());
    s.catch_up();
    assert!(s.notice().contains("notes.txt"), "{}", s.notice());
    assert_eq!(s.service.config().screen, before, "what can't be added changes nothing either");

    s.act(move |app| app.core.desk = picture);
    screen.invoke_choose_face("picture".into());
    s.catch_up();
    let config = s.service.config().screen.clone();
    assert!(config.face == ScreenFace::Image && config.media_id.is_some());
    assert_eq!((screen.get_pictures().row_count(), screen.get_picture(), screen.get_nothing_chosen().as_str()), (1, 0, ""));
    screen.invoke_undo();
    assert_eq!(s.service.config().screen, before, "one step back is the face from before");
}

#[test]
fn picture_shows_the_first_one_as_soon_as_it_is_known_that_there_are_some() {
    let desk = Arc::new(DemoDesk::default());
    let s = scene_with(Case::Normal, desk.clone());
    s.open(Page::Screen);
    // Meanwhile somebody has added some, and nobody here has noticed yet.
    s.service.add_samples();
    let screen = s.data::<ScreenData>();
    s.act(|app| {
        app.screen(|page, cx| {
            page.forget_library();
            page.choose_face(cx, "picture", None);
            // Changed their mind before the answer came.
            page.choose_face(cx, "clock", None);
        });
    });
    assert_eq!(s.service.config().screen.face, ScreenFace::Clock);
    s.act(|app| {
        app.screen(|page, cx| {
            page.forget_library();
            page.choose_face(cx, "picture", None);
        });
    });
    let config = s.service.config().screen.clone();
    let first = screen.get_pictures().row_data(0).expect("a picture").id;
    assert_eq!((config.face, config.media_id.as_deref()), (ScreenFace::Image, Some(first.as_str())));
    assert_eq!(desk.dialogs.load(Ordering::Relaxed), 0);
}

#[test]
fn a_picture_that_was_never_chosen_is_explained() {
    let s = scene(Case::Normal);
    s.service.set_config(|c| {
        c.screen.face = ScreenFace::Image;
        c.screen.media_id = None;
    });
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    let note = screen.get_nothing_chosen();
    assert!(screen.get_is_picture() && note.starts_with("No picture is chosen yet") && note.contains("Add one"), "{note}");
    assert!(screen.get_preview_text().contains("no picture yet"));

    s.service.add_samples();
    s.act(|app| app.screen(|page, _| page.forget_library()));
    let note = screen.get_nothing_chosen();
    assert!(note.starts_with("No picture is chosen yet") && note.contains("Click one above"), "{note}");
    screen.invoke_choose_picture(screen.get_pictures().row_data(1).expect("a picture").id);
    assert_eq!(screen.get_nothing_chosen(), "");
    screen.invoke_choose_face("gauge".into());
    assert_eq!(screen.get_nothing_chosen(), "");
}

#[test]
fn files_that_cannot_work_are_turned_away_here() {
    let folder = Folder::new("refused");
    let huge = folder.write("huge.gif", b"GIF89a");
    std::fs::File::options().write(true).open(&huge).and_then(|f| f.set_len(MAX_MEDIA_BYTES as u64 + 1)).expect("a sparse file");
    let s = on(Case::Normal, Page::Screen);
    s.service.take_asked();
    for (file, reason) in [
        (folder.write("notes.txt", &[1, 2, 3]), "notes.txt: Use a PNG, JPEG, WebP or GIF file."),
        (folder.write("broken.png", &[1, 2, 3]), "broken.png: "),
        (folder.0.join("gone.png"), "gone.png: It couldn't be opened."),
        (huge, "larger than 32 MB"),
    ] {
        s.act(|app| app.drop_files(vec![file]));
        assert!(s.notice().contains(reason), "{} instead of {reason}", s.notice());
        s.data::<ShellData>().invoke_dismiss_notice();
    }
    assert_eq!(s.data::<ScreenData>().get_pictures().row_count(), 0);
    assert!(!s.service.take_asked().iter().any(|r| matches!(r, Request::AddMedia { .. })));
}

#[test]
fn files_can_only_be_dropped_on_the_page_that_takes_them() {
    let s = scene(Case::Normal);
    s.act(|app| app.hold_file(true));
    assert!(!s.data::<ScreenData>().get_is_drop_target());
    s.open(Page::Screen);
    s.act(|app| app.hold_file(true));
    assert!(s.data::<ScreenData>().get_is_drop_target());
    s.act(|app| app.hold_file(false));
    assert!(!s.data::<ScreenData>().get_is_drop_target());
}

#[test]
fn a_picture_that_is_gone_says_so_and_nothing_else_breaks() {
    let s = on(Case::Normal, Page::Screen);
    let screen = s.data::<ScreenData>();
    screen.invoke_choose_picture("ffffffffffffffffffffffffffffffff".into());
    s.catch_up();
    assert!(!screen.get_picture_problem().is_empty() && !screen.get_is_loading());
    screen.invoke_choose_face("clock".into());
    s.catch_up();
    assert_eq!(screen.get_picture_problem(), "");
}

// Settings

/// What a pretend iCUE folder holds.
struct Found(IcueImport);

impl IcueImporter for Found {
    fn read(&self, _: &Path) -> IcueImport {
        self.0.clone()
    }
}

fn import_from(s: &Scene, importer: impl IcueImporter + 'static) {
    s.act(move |app| app.core.parts.importer = Arc::new(importer));
    s.open(Page::Settings);
    s.data::<SettingsData>().invoke_import();
}

#[test]
fn import_brings_over_what_is_ticked() {
    let folder = Folder::new("import");
    let path = folder.write("0f3a", PICTURES[0].1);
    let profile = |name: &str| CoolingProfile { id: "a".into(), name: name.into(), ..Default::default() };
    let image = |name: &str| IcueImage { name: name.into(), path: path.clone(), bytes: 5 };
    let s = scene(Case::Normal);
    let found = IcueImport {
        profiles: vec![profile("Silent gaming"), profile("Late night")],
        images: vec![image("wave.gif"), image("other.png")],
        notes: vec![],
    };
    import_from(&s, Found(found));
    let question = s.data::<QuestionData>();
    let ticks: Vec<_> = question.get_profiles().iter().map(|t| (t.name.to_string(), t.ticked)).collect();
    assert_eq!(ticks, [("Silent gaming".into(), true), ("Late night".into(), false)], "one of them is already here");
    question.invoke_tick_profile(1, true);
    question.invoke_tick_picture(1, false);
    question.invoke_accepted();
    assert!(s.notice().starts_with("2 profiles and 1 picture brought over."), "{}", s.notice());
    let config = s.service.config();
    let names: Vec<_> = config.cooling.profiles.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Late night", "Silent gaming", "Late night 2"]);
    assert_eq!(config.cooling.active_profile_id, "balanced");
    let mut ids: Vec<_> = config.cooling.profiles.iter().map(|p| &p.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    assert!(s.data::<SettingsData>().get_can_import());
}

#[test]
fn import_counts_what_did_not_work() {
    let s = scene(Case::Normal);
    let gone = IcueImage { name: "gone.png".into(), path: "Z:/nowhere/gone.png".into(), bytes: 5 };
    import_from(&s, Found(IcueImport { images: vec![gone], ..Default::default() }));
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!(s.notice(), "Nothing brought over. 1 picture couldn't be added.");
}

#[test]
fn import_with_nothing_to_find_explains_itself() {
    let s = scene(Case::Normal);
    import_from(&s, Found(IcueImport { notes: vec!["Not here.".into()], ..Default::default() }));
    assert_eq!(s.notice(), "Not here.");
    assert!(!s.data::<QuestionData>().get_open() && s.data::<SettingsData>().get_can_import());
}

#[test]
fn import_can_be_refused_and_started_again() {
    let s = scene(Case::Normal);
    s.open(Page::Settings);
    let settings = s.data::<SettingsData>();
    settings.invoke_import();
    assert!(!settings.get_can_import());
    s.data::<QuestionData>().invoke_refused();
    assert!(settings.get_can_import() && s.service.config().cooling.profiles.len() == 1);
}

#[test]
fn an_importer_that_fails_is_not_a_crash() {
    struct Broken;
    impl IcueImporter for Broken {
        fn read(&self, _: &Path) -> IcueImport {
            panic!("as if a file were damaged in a way nobody thought of");
        }
    }
    let s = scene(Case::Normal);
    import_from(&s, Broken);
    assert!(s.notice().contains("couldn't be read"));
    assert!(s.data::<SettingsData>().get_can_import());
}

#[test]
fn diagnostics_hold_no_names() {
    struct Clipboard(Mutex<String>);
    impl crate::parts::Desk for Clipboard {
        fn starts_with_windows(&self) -> bool {
            false
        }
        fn set_starts_with_windows(&self, _: bool) -> bool {
            false
        }
        fn choose_pictures(&self, _: Option<crate::desktop::WindowId>) -> Vec<std::path::PathBuf> {
            Vec::new()
        }
        fn copy(&self, text: &str) -> bool {
            *self.0.lock().expect("nobody panics here") = text.into();
            true
        }
        fn open_licence(&self) -> bool {
            false
        }
        fn notify(&self, _: &crate::logic::alarms::Order) -> bool {
            false
        }
        fn notifications(&self) -> Notifications {
            Notifications::NotInStartMenu
        }
    }
    let s = on(Case::Normal, Page::Settings);
    let clipboard = Arc::new(Clipboard(Mutex::default()));
    let theirs = clipboard.clone();
    s.act(move |app| app.core.desk = theirs);
    s.data::<SettingsData>().invoke_copy_diagnostics();
    assert!(s.notice().starts_with("Copied."));
    let copied = clipboard.0.lock().expect("nobody panics here").to_lowercase();
    assert!(copied.contains("nocue 0.1.0") && copied.contains("windows build"), "{copied}");
    assert!(copied.contains("\nnotifications not available"), "{copied}");
    for name in ["USERNAME", "COMPUTERNAME"].into_iter().filter_map(|n| std::env::var(n).ok()) {
        assert!(!copied.contains(&name.to_lowercase()));
    }
    // What Windows refuses is explained as well.
    s.data::<SettingsData>().invoke_set_starts_with_windows(true);
    assert!(s.notice().contains("Task Manager") && !s.data::<SettingsData>().get_starts_with_windows());
    s.data::<SettingsData>().invoke_read_licence();
    assert!(s.notice().contains("gnu.org"));
}

#[test]
fn settings_companions_require_a_real_session_and_only_launch_the_selected_tool() {
    use crate::parts::Companion;
    let desk = Arc::new(DemoDesk::default());
    let s = scene_with(Case::Normal, desk.clone());
    s.open(Page::Settings);
    let data = s.data::<SettingsData>();
    let open_all = || {
        data.invoke_open_integrations();
        data.invoke_open_presets();
        data.invoke_open_audio();
        data.invoke_open_onboard();
        data.invoke_open_community();
    };
    open_all();
    assert!(desk.companions.lock().unwrap().is_empty());
    s.act(|app| app.core.integrations.available = true);
    open_all();
    assert_eq!(
        *desk.companions.lock().unwrap(),
        [Companion::Guide, Companion::Presets, Companion::Audio, Companion::Onboard, Companion::Community]
    );
    data.invoke_copy_observations();
    assert!(s.notice().contains("readings"));
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn demo_settings_do_not_contact_github_start_servers_or_record() {
    let s = on(Case::Normal, Page::Settings);
    let data = s.data::<SettingsData>();
    assert!(!data.get_can_update() && !data.get_can_connect() && !data.get_can_record());
    data.invoke_choose_update_mode("auto".into());
    data.invoke_check_updates();
    data.invoke_install_update();
    data.invoke_set_recording(true);
    data.invoke_set_web_enabled(true);
    data.invoke_set_rgb_enabled(true);
    assert!(!data.get_has_update() && !data.get_recording());
    assert!(!data.get_web_enabled() && !data.get_rgb_enabled());
    assert!(s.ui.with(|app| app.core.updates.due.is_none()));
}

#[test]
fn quitting_is_only_a_wish_until_the_app_ends() {
    let s = on(Case::Normal, Page::Settings);
    s.data::<SettingsData>().invoke_quit();
    assert!(s.ui.with(|app| app.open.as_ref().is_some_and(|open| open.shell.wants_to_quit)));
    assert!(s.service.take_asked().iter().all(|r| !matches!(r, Request::SetCooling(_))), "the service isn't told anything");
}

// Around the pages

#[test]
fn one_question_at_a_time_and_problems_stay_until_dismissed() {
    let s = cooling();
    let (cooling, question, shell) = (s.data::<CoolingData>(), s.data::<QuestionData>(), s.data::<ShellData>());
    cooling.invoke_rename();
    cooling.invoke_delete();
    assert!(question.get_title().starts_with("Delete") && !question.get_has_entry());
    question.invoke_refused();
    assert!(!question.get_open());

    s.act(|app| {
        let now = app.core.now();
        app.open.as_mut().expect("a window").shell.tell("Done.", now);
    });
    assert_eq!((s.notice().as_str(), shell.get_notice_is_problem()), ("Done.", false));
    s.pass(8);
    assert_eq!(s.notice(), "");
    s.service.refuse(Some("No."));
    cooling.invoke_set_limit(50);
    s.pass(20);
    assert_eq!((s.notice().as_str(), shell.get_notice_is_problem()), ("That change wasn't saved. No.", true));
    shell.invoke_dismiss_notice();
    assert_eq!(s.notice(), "");
}

#[test]
fn another_version_of_the_service_changes_nothing() {
    let s = scene(Case::WrongVersion);
    assert!(s.data::<HomeData>().get_status().title.contains("don't match"));
    assert_eq!(s.data::<HomeData>().get_temperatures().row_count(), 0);
    s.data::<SettingsData>().invoke_choose_unit("f".into());
    assert!(s.service.take_asked().is_empty());
    assert_eq!(s.ui.with(|app| app.core.session.link()), Link::WrongVersion);
}

#[test]
fn typed_numbers_stay_in_their_range() {
    let s = scene(Case::Normal);
    let numbers = s.data::<nocue_window::Numbers>();
    let limit = nocue_window::Number { value: 55, least: 45, most: 60, step: 1, unit: String::from("°C"), is_clock: false };
    for (typed, read) in [("50", 50), (" 50 °C", 50), ("49.6", 50), ("ninety", 55), ("", 55), ("999", 60), ("-3", 45), ("1e99", 60)] {
        assert_eq!(numbers.invoke_read(typed.into(), limit.clone()), read, "{typed}");
    }
}
