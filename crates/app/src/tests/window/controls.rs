// SPDX-License-Identifier: GPL-3.0-or-later
//! Focus, edit and pointer behaviour across GPUI frame boundaries.

use super::*;
use crate::{
    demo::data,
    shell::{Body, Question},
    tests::scene_on,
};
use nocue_core::ipc::ServiceEvent;
use nocue_window::SceneData;

const LIMIT: &str = "Coolant limit for full speed";

fn type_number(s: &Scene, name: &str, text: &str) {
    click(s, reveal(s, Role::SpinButton, name));
    press(s, "ctrl-a");
    write(s, text);
}

#[test]
fn a_client_title_bar_uses_the_window_manager_and_the_usual_quit_action() {
    let s = scene(Case::Normal);
    let platform = s.screen.with(|cx| cx.platform_window());
    assert!(s.screen.control(Role::Button, "Minimise").is_none());
    platform.simulate_decorations_change(gpui::Decorations::Client { tiling: Default::default() });
    s.catch_up();
    let button = |name| middle(&s, &find(&s, Role::Button, name));
    let height = button("Minimise").y;
    assert!(height > px(0.) && height < middle(&s, &find(&s, Role::Tab, "Home")).y);
    click(&s, point(px(120.), height));
    assert_eq!(platform.window_move_count(), 1);
    // A press on the top resize edge must not leak through to the title.
    click(&s, point(px(200.), px(1.)));
    assert_eq!(platform.window_move_count(), 1);
    click(&s, button("Minimise"));
    assert_eq!(platform.minimize_count(), 1);
    platform.simulate_decorations_change(gpui::Decorations::Server);
    s.catch_up();
    assert!(s.screen.control(Role::Button, "Minimise").is_none());
    platform.simulate_decorations_change(gpui::Decorations::Client { tiling: Default::default() });
    s.catch_up();
    click(&s, button("Close"));
    assert!(s.ui.with(|app| app.quitting()));
}

#[test]
fn keyboard_navigation_survives_a_removed_button_and_a_service_reconnect() {
    let s = scene(Case::Normal);
    s.service.set_config(|c| c.scenes = data::scenes());
    s.open(Page::Scenes);
    tab_to(&s, Role::Button, "Change Night");
    press(&s, "enter");
    assert!(s.data::<SceneData>().get_is_open());
    press(&s, "escape");
    assert!(!s.data::<SceneData>().get_is_open());

    s.open(Page::Lighting);
    tab_to(&s, Role::Slider, "Brightness of all lights");
    s.service.connect(false);
    s.pass(1);
    assert!(find(&s, Role::Slider, "Brightness of all lights").is_disabled());
    s.service.connect(true);
    s.pass(1);
    press(&s, "ctrl-1");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Home);
}

#[test]
fn deleting_the_profile_also_removes_the_focus_on_its_delete_button() {
    let s = own_curve();
    activate(&s, Role::Button, "Delete");
    s.data::<QuestionData>().invoke_accepted();
    s.catch_up();
    assert!(s.screen.control(Role::Button, "Delete").is_none());
    press(&s, "ctrl-1");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Home);
}

#[test]
fn escape_reaches_a_countdown_that_replaced_a_text_dialog() {
    let s = own_curve();
    activate(&s, Role::Button, "Rename");
    let dialog = s.data::<QuestionData>();
    assert!(dialog.get_has_entry());
    s.act(|app| {
        app.refuse_question();
        let mut next = Question::new("Countdown", "High temperature", "Cancel", |_| {});
        next.body = Body::Countdown;
        app.open.as_mut().unwrap().shell.ask(next);
    });
    assert!(dialog.get_open() && !dialog.get_has_entry());
    press(&s, "escape");
    assert!(!dialog.get_open());
    // A replacement dialog must not replace the original focus destination.
    press(&s, "space");
    assert!(dialog.get_open() && dialog.get_has_entry());
}

fn edit_then_select(equal: bool) {
    let s = own_curve();
    if equal {
        s.service.set_config(|config| {
            let points = &mut config.cooling.profiles[0].fans.points;
            points[1].percent = 50;
            points[2].percent = 50;
        });
        s.catch_up();
    }
    let mut expected = points(&s);
    expected[1].percent = 30;
    let curve = s.data::<CurveData>();
    curve.invoke_select(1);
    s.catch_up();
    type_number(&s, &s.data::<CoolingData>().get_runs_at(), "30");
    click(&s, curve_point(&s, 2));
    assert_eq!(curve.get_selected(), 2);
    assert_eq!(points(&s), expected);
}

#[test]
fn a_curve_edit_is_stored_before_selecting_a_different_speed() {
    edit_then_select(false);
}

#[test]
fn a_curve_edit_is_never_sent_to_an_equal_neighbour() {
    edit_then_select(true);
}

#[test]
fn a_typed_temperature_is_stored_before_adding_a_point() {
    let s = own_curve();
    s.data::<CurveData>().invoke_select(1);
    s.catch_up();
    type_number(&s, "At this temperature", "36");
    let (a, b) = (curve_point(&s, 3), curve_point(&s, 4));
    click(&s, point((a.x + b.x) / 2., (a.y + b.y) / 2.));
    let stored = points(&s);
    assert_eq!(stored.len(), 6);
    assert_eq!(stored[1], CurvePoint::new(36., 24));
}

#[test]
fn interrupting_a_curve_drag_cannot_turn_later_hover_into_an_edit() {
    let s = own_curve();
    let before = points(&s);
    for question in [false, true] {
        let at = curve_point(&s, 2);
        s.screen.with(|cx| {
            cx.simulate_mouse_move(at, None, Default::default());
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
        });
        s.catch_up();
        if question {
            s.data::<CoolingData>().invoke_new();
            s.catch_up();
            assert!(s.data::<QuestionData>().get_open());
        } else {
            press(&s, "ctrl-1");
            assert_eq!(s.data::<ShellData>().get_page(), Page::Home);
        }
        s.screen.with(|cx| cx.simulate_mouse_up(at, MouseButton::Left, Default::default()));
        press(&s, if question { "escape" } else { "ctrl-2" });
        let at = curve_point(&s, 2);
        for offset in [10., 30., 60.] {
            s.screen.with(|cx| cx.simulate_mouse_move(point(at.x, at.y - px(offset)), None, Default::default()));
        }
        assert_eq!(points(&s), before);
    }
}

#[test]
fn undo_discards_unconfirmed_typing_before_undoing_a_saved_setting() {
    let s = own_curve();
    let curve = s.data::<CurveData>();
    let before = points(&s);
    curve.invoke_select(2);
    curve.invoke_set_percent(66);
    assert_eq!(points(&s)[2].percent, 66);
    let stored = find(&s, Role::SpinButton, LIMIT);
    type_number(&s, LIMIT, "4");
    press(&s, "ctrl-z");
    assert_eq!(find(&s, Role::SpinButton, LIMIT).value(), stored.value());
    assert_eq!(points(&s)[2].percent, 66);
    press(&s, "ctrl-z");
    assert_eq!(points(&s), before);
}

#[test]
fn page_shortcuts_and_window_close_store_the_last_number() {
    let s = own_curve();
    type_number(&s, LIMIT, "47");
    press(&s, "ctrl-1");
    assert_eq!(s.service.config().cooling.critical_coolant, 47.);
    press(&s, "ctrl-2");
    click(&s, reveal(&s, Role::SpinButton, LIMIT));
    // Close before another layout can observe the new text.
    s.screen.with(|cx| cx.simulate_input("49"));
    s.ui.close_window();
    assert_eq!(s.service.config().cooling.critical_coolant, 49.);
}

#[test]
fn rejected_time_is_restored_on_commit_but_stepping_can_cross_the_other_end() {
    let s = scene(Case::Normal);
    s.service.set_config(|c| c.scenes = data::scenes());
    s.open(Page::Scenes);
    s.data::<SceneData>().invoke_open("night".into());
    s.catch_up();
    let from = || find(&s, Role::SpinButton, "Begins at");
    type_number(&s, "Begins at", "07:00");
    press(&s, "enter");
    assert_eq!(from().value(), Some("22:00"));
    press(&s, "ctrl-a");
    write(&s, "07:00");
    press(&s, "tab");
    assert_eq!(from().value(), Some("22:00"));
    type_number(&s, "Begins at", "06:45");
    press(&s, "enter");
    press(&s, "up");
    press(&s, "up");
    assert_eq!(from().value(), Some("07:15"));
    assert_eq!(from().numeric_value(), Some(435.));
}

#[test]
fn the_exact_rpm_input_has_room_for_four_digits_and_the_unit() {
    let s = own_curve();
    s.data::<CoolingData>().invoke_choose_kind("rpm".into());
    s.catch_up();
    type_number(&s, "Exact target", "1350");
    let field = find(&s, Role::SpinButton, "Exact target");
    assert_eq!(field.value(), Some("1350 RPM"));
    // 12 px left inset, 3 px gap, 30 px for RPM, 42 px digits and a 2 px caret.
    let bounds = field.bounds().unwrap();
    assert!(bounds.x1 - bounds.x0 >= 89., "{bounds:?}");
}

#[test]
fn slider_can_return_to_the_drawn_value_between_frames() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    let mid = reveal(&s, Role::Slider, "Brightness of all lights");
    s.screen.with(|cx| {
        cx.simulate_mouse_move(mid, None, Default::default());
        cx.simulate_mouse_down(mid, MouseButton::Left, Default::default());
    });
    s.catch_up();
    assert_eq!(s.data::<LightingData>().get_brightness(), 50);
    s.screen.with(|cx| {
        cx.simulate_mouse_move(point(mid.x + px(20.), mid.y), MouseButton::Left, Default::default());
        assert!(s.data::<LightingData>().get_brightness() > 50);
        cx.simulate_mouse_move(mid, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(mid, MouseButton::Left, Default::default());
    });
    s.wait(300);
    assert_eq!(s.service.config().lighting.brightness, 50);
}

#[test]
fn arrow_keys_open_the_fan_add_menu_without_adding_a_rule() {
    let s = own_curve();
    let name = "Set a speed for a fan or group";
    let before = s.service.config();
    tab_to(&s, Role::ComboBox, name);
    press(&s, "down");
    assert_eq!(find(&s, Role::ComboBox, name).is_expanded(), Some(true));
    press(&s, "down");
    press(&s, "escape");
    assert_eq!(s.service.config().cooling, before.cooling);
    press(&s, "down");
    press(&s, "enter");
    assert_ne!(s.service.config().cooling, before.cooling);
}

#[test]
fn adding_a_scene_setting_requires_confirmation() {
    let s = scene_on(Pc::Full, Case::Normal, Default::default());
    s.service.set_config(|c| c.scenes = data::scenes());
    s.open(Page::Scenes);
    let scenes = s.data::<SceneData>();
    scenes.invoke_open("night".into());
    s.catch_up();
    let name = "Add a device setting";
    tab_to(&s, Role::ComboBox, name);
    press(&s, "down");
    assert_eq!(find(&s, Role::ComboBox, name).is_expanded(), Some(true));
    assert_eq!(scenes.get_settings().row_count(), 0);
    press(&s, "enter");
    assert_eq!(scenes.get_settings().row_count(), 1);
}

#[test]
fn the_text_menu_can_extend_past_the_colour_picker() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    activate(&s, Role::Button, "Colour 1 of");
    let field = "Colour code";
    let code = middle(&s, &find(&s, Role::TextInput, field));
    s.screen.click(code, MouseButton::Right);
    s.catch_up();
    click(&s, middle(&s, &find(&s, Role::MenuItem, "Select all")));
    find(&s, Role::Dialog, "Choose a colour");
    write(&s, "#112233");
    assert_eq!(find(&s, Role::TextInput, field).value(), Some("#112233"));
    activate(&s, Role::Tab, "Home");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Home);
}

#[test]
fn a_probe_without_a_coolant_sensor_does_not_promise_automatic_full_speed() {
    let s = own_curve();
    let data = s.data::<CoolingData>();
    let mut state = (*s.service.state()).clone();
    assert!(state.values.contains_key(ids::COOLER_PROBE));
    state.values.remove(ids::COOLANT);
    let missing = state.clone();
    s.act(move |app| app.on_event(ServiceEvent::State(missing.into())));
    // A temporary dropout still has a configured limit.
    find(&s, Role::SpinButton, LIMIT);
    state.sensors.retain(|sensor| sensor.id != ids::COOLANT);
    s.act(move |app| app.on_event(ServiceEvent::State(state.into())));
    assert!(!data.get_has_coolant());
    assert_eq!(s.data::<CurveData>().get_limit(), 1.);
    data.invoke_choose_sensor(ids::COOLER_PROBE.into());
    s.catch_up();
    let warning = find(&s, Role::Label, "No coolant sensor");
    assert!(warning.label().unwrap().contains("100%"));
    assert!(s.screen.control(Role::SpinButton, LIMIT).is_none());
    for kind in ["fixed", "rpm"] {
        data.invoke_choose_kind(kind.into());
        if kind == "fixed" {
            data.invoke_set_fixed(0);
            assert!(data.get_fixed_note().contains("stop"));
        }
        s.catch_up();
        assert!(s.screen.control(Role::SpinButton, LIMIT).is_none());
        find(&s, Role::Label, "No coolant sensor");
        assert!(!data.get_fixed_note().contains("hot") && !data.get_fixed_note().contains("overheating"));
    }
}
