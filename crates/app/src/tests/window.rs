// SPDX-License-Identifier: GPL-3.0-or-later
//! Drive the GPUI view with platform input. Read controls and their states from
//! the same AccessKit tree that is delivered to the operating system.
mod controls;

use gpui::{
    AccessibleAction, MouseButton, Pixels, Point, Role, Toggled,
    accesskit::{Node, TreeUpdate},
    point, px,
};
use nocue_core::{
    config::{CRITICAL_COOLANT, CoolingProfile, CurvePoint, EffectKind, MAX_PROFILES, ScreenFace},
    sensor::ids,
};
use nocue_window::{ColorData, CoolingData, CurveData, HomeData, LightingData, Page, QuestionData, ScreenData, SettingsData, ShellData};

use super::scene;
use crate::{
    demo::{
        data::OWN_PROFILE,
        render::{NORMAL, SHOTS, SMALL, Scene},
        service::{Case, Pc},
    },
    headless,
    tray::describe,
};

fn tree(s: &Scene) -> TreeUpdate {
    s.screen.tree().expect("a screen reader is connected")
}

pub(super) fn find(s: &Scene, role: Role, name: &str) -> Node {
    s.screen.control(role, name).unwrap_or_else(|| panic!("there is no {role:?} called {name:?}"))
}

fn middle(s: &Scene, node: &Node) -> Point<Pixels> {
    s.screen.middle(node).expect("a visible control")
}

fn reveal(s: &Scene, role: Role, name: &str) -> Point<Pixels> {
    s.reveal(role, name).expect("a control in view")
}

fn click(s: &Scene, position: Point<Pixels>) {
    s.screen.click(position, MouseButton::Left);
    s.catch_up();
}

/// GPUI exposes the tree, but its platform action dispatcher is private. Check
/// the advertised action separately, then use pointer input on that same node.
pub(super) fn activate(s: &Scene, role: Role, name: &str) {
    let node = find(s, role, name);
    assert!(!node.is_disabled() && node.supports_action(AccessibleAction::Click), "{name} can't be activated");
    click(s, reveal(s, role, name));
}

pub(super) fn press(s: &Scene, key: &str) {
    s.screen.with(|cx| cx.simulate_keystrokes(key));
    s.catch_up();
}

pub(super) fn write(s: &Scene, text: &str) {
    s.screen.with(|cx| cx.simulate_input(text));
    s.catch_up();
}

/// Navigate by the control's actual label, so an extra tab stop above it does
/// not invalidate the test. A full cycle without the target is a failure.
pub(super) fn tab_to(s: &Scene, role: Role, name: &str) {
    let mut seen = Vec::new();
    for _ in 0..=tree(s).nodes.len() {
        press(s, "tab");
        let tree = tree(s);
        if tree.nodes.iter().any(|(id, n)| {
            (*id == tree.focus || n.children().contains(&tree.focus)) && n.role() == role && n.label().is_some_and(|v| v.starts_with(name))
        }) {
            return;
        }
        if seen.contains(&tree.focus) {
            break;
        }
        seen.push(tree.focus);
    }
    panic!("Tab did not reach {role:?} {name:?}");
}

fn own_curve() -> Scene {
    let s = scene(Case::Normal);
    s.open(Page::Cooling);
    s.data::<CoolingData>().invoke_choose_profile(OWN_PROFILE.into());
    s.catch_up();
    s.service.take_asked();
    s
}

fn points(s: &Scene) -> Vec<CurvePoint> {
    s.wait(300);
    s.service.config().cooling.profiles[0].fans.points.clone()
}

/// Everything that can be used has a name, a state and a size, on every page and in every state, in the smallest window.
#[test]
fn every_page_works_with_a_screen_reader_and_in_the_smallest_window() {
    // The suite's thread limit should also bound simultaneous GPUI contexts.
    for shot in SHOTS {
        headless::install().expect("a fresh simulated clock");
        let scene = shot.scene(SMALL, 1.0, 5, false).unwrap_or_else(|error| panic!("{}: {error}", shot.name));
        check_names(shot.name, &scene);
    }
}

fn check_names(shot: &str, s: &Scene) {
    use Role::{Button, CheckBox, ComboBox, Image, ListBoxOption, RadioButton, RadioGroup, Slider, SpinButton, Switch, Tab, TextInput};
    let tree = tree(s);
    let dialog = s.data::<QuestionData>().get_open();
    let mut tabs = Vec::new();
    for (_, node) in &tree.nodes {
        let role = node.role();
        let name = node.label().unwrap_or_default();
        if role == Tab {
            tabs.push(name);
        }
        if matches!(
            role,
            Button
                | CheckBox
                | ComboBox
                | Image
                | ListBoxOption
                | RadioButton
                | RadioGroup
                | Slider
                | SpinButton
                | Switch
                | Tab
                | TextInput
        ) {
            let is_readable = !name.trim().is_empty() && !name.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c));
            assert!(is_readable, "{shot}: a {role:?} is called {name:?}");
            assert!(node.bounds().is_some_and(|r| r.x1 - r.x0 >= 8.0 && r.y1 - r.y0 >= 8.0), "{shot}: {name:?} is {:?}", node.bounds());
        }
        if matches!(role, Slider | SpinButton | ComboBox | TextInput) {
            assert!(node.value().is_some() || node.numeric_value().is_some(), "{shot}: {name:?} has no value");
        }
    }
    if dialog {
        assert!(tree.nodes.iter().any(|(_, n)| n.role() == Role::Dialog), "{shot}: missing modal dialog");
        assert!(tabs.is_empty(), "{shot}: background tabs are still exposed");
    } else {
        for page in ["Home", "Scenes", "Cooling", "Lighting", "Screen", "Devices", "Sensors", "Settings"] {
            assert!(tabs.iter().any(|name| name.split(',').next() == Some(page)), "{shot}: missing {page} tab in {tabs:?}");
        }
    }
}

/// Follow real GPUI focus handles around the window. A second visit must
/// return to the first stop, and each enabled standalone control is reachable.
#[test]
fn tab_reaches_everything_once() {
    headless::install().expect("the first window on this thread");
    for page in [Page::Home, Page::Scenes, Page::Cooling, Page::Lighting, Page::Screen, Page::Devices, Page::Sensors, Page::Settings] {
        let s = Scene::new(Pc::Small, Case::Normal, (1000.0, 2700.0), 1.0).expect("a window in memory");
        s.service.set_config(|c| {
            c.lighting.effect.kind = EffectKind::Temperature;
            c.screen.face = ScreenFace::Clock;
        });
        s.open(page);
        s.pass(2);
        let initial = tree(&s);
        let mut seen = Vec::new();
        let mut returned = false;
        for _ in 0..=initial.nodes.len() {
            press(&s, "tab");
            let update = tree(&s);
            if seen.contains(&update.focus) {
                assert_eq!(Some(&update.focus), seen.first(), "{page:?}: focus cycled in the middle of the page");
                returned = true;
                break;
            }
            seen.push(update.focus);
        }
        assert!(returned && !seen.is_empty(), "{page:?}: focus did not cycle");
        for (id, n) in &initial.nodes {
            if matches!(n.role(), Role::Button | Role::Switch | Role::ComboBox | Role::Slider | Role::SpinButton | Role::TextInput)
                && !n.is_disabled()
                && n.supports_action(AccessibleAction::Focus)
            {
                assert!(seen.contains(id), "{page:?}: Tab skips {:?}", n.label());
            }
        }
    }
}

#[test]
fn the_focus_is_only_drawn_for_the_keyboard() {
    let s = scene(Case::Normal);
    // Inspect the borders the renderer would draw, avoiding a GPU readback and
    // retaining only the relevant primitives while comparing frames.
    let borders = || {
        s.screen.with(|cx| {
            cx.update(|window, _| {
                window.painted_quads().into_iter().map(|q| (q.bounds, q.border_color, q.border_widths)).collect::<Vec<_>>()
            })
        })
    };
    let at_first = borders();
    activate(&s, Role::Tab, "Home");
    s.screen.leave();
    s.catch_up();
    assert_eq!(borders(), at_first, "a click draws no frame");
    press(&s, "tab");
    assert_ne!(borders(), at_first);
}

#[test]
fn pages_open_by_click_arrow_and_shortcut() {
    let s = scene(Case::Normal);
    let page = || s.data::<ShellData>().get_page();
    activate(&s, Role::Tab, "Lighting");
    assert_eq!(page(), Page::Lighting);
    press(&s, "down");
    assert_eq!(page(), Page::Screen);
    press(&s, "home");
    assert_eq!(page(), Page::Home);
    press(&s, "ctrl-2");
    assert_eq!(page(), Page::Cooling);
    press(&s, "ctrl-9");
    assert_eq!(page(), Page::Cooling);
}

#[test]
fn the_main_controls_fit_without_scrolling_at_both_window_sizes() {
    for size in [SMALL, NORMAL] {
        for (shot, role, label) in [
            ("home", Role::RadioButton, "Late night"),
            ("cooling-own", Role::Button, "Remove point"),
            ("lighting", Role::RadioButton, "Dark"),
            ("full-lighting", Role::RadioButton, "Dark"),
            ("screen", Role::RadioButton, "Picture"),
            ("home-pump-stopped", Role::RadioButton, "Late night"),
        ] {
            if size == SMALL && shot == "home-pump-stopped" {
                // Keep the complete warning and the hardware visible on short displays.
                continue;
            }
            headless::install().unwrap();
            let scene = SHOTS.iter().find(|s| s.name == shot).unwrap().scene(size, 1.25, 5, false).unwrap();
            for glass in [true, false] {
                if !glass {
                    scene.act(|app| app.choose_appearance(Some("classic"), None));
                }
                let sidebar = find(&scene, Role::Tab, "Home").bounds().unwrap();
                let bounds = find(&scene, role, label).bounds().unwrap();
                let width = f64::from(size.0) * 1.25;
                let height = f64::from(size.1) * 1.25;
                if glass && size == NORMAL {
                    assert!(sidebar.x1 > 125. && sidebar.x1 <= width * 0.18, "{shot} has the wrong glass sidebar {sidebar:?}");
                } else {
                    assert!(sidebar.x1 <= 125., "{shot} has an unexpectedly wide sidebar {sidebar:?}");
                }
                assert!(
                    bounds.x0 > sidebar.x1 && bounds.x1 <= width && bounds.y0 >= 0. && bounds.y1 <= height,
                    "{shot} {label} falls outside {width} by {height} at {bounds:?} (glass = {glass})"
                );
            }
        }
    }
}

#[test]
fn glass_keeps_the_limit_clear_of_the_readout_and_five_profiles_on_one_row() {
    for size in [SMALL, (860., 580.), NORMAL, (1344., 861.)] {
        headless::install().unwrap();
        let scene = SHOTS.iter().find(|s| s.name == "home").unwrap().scene(size, 1.25, 5, false).unwrap();
        for (mode, unit) in [("light", "c"), ("dark", "f")] {
            scene.data::<SettingsData>().invoke_choose_unit(unit.into());
            scene.act(move |app| app.choose_appearance(None, Some(mode)));
            assert!(scene.data::<ShellData>().get_coolant_with_unit().ends_with(if unit == "c" { "°C" } else { "°F" }));
            let first = find(&scene, Role::RadioButton, "Quiet").bounds().unwrap();
            for name in ["Balanced", "Performance", "Max", "Late night"] {
                let other = find(&scene, Role::RadioButton, name).bounds().unwrap();
                assert_eq!(first.y0, other.y0, "{size:?} {mode} wrapped {name}");
                assert!(other.x1 <= f64::from(size.0) * 1.25 && other.x0 >= first.x1);
            }
            #[cfg(debug_assertions)]
            scene.screen.with(|cx| {
                let readout = cx.debug_bounds("coolant-readout").unwrap();
                let limit = cx.debug_bounds("coolant-limit").unwrap();
                assert!(readout.right() < limit.left(), "{size:?} {mode} {readout:?} overlaps {limit:?}");
                assert!(limit.size.width > px(50.));
            });
        }
    }
}

#[test]
fn the_glass_profile_bar_scrolls_to_the_last_custom_profile_by_keyboard() {
    let s = scene(Case::Normal);
    s.service.set_config(|config| {
        config.cooling.profiles = (0..MAX_PROFILES)
            .map(|i| CoolingProfile { id: format!("user-{i}"), name: format!("Custom {i:02}"), ..Default::default() })
            .collect();
    });
    s.ui.settle();
    tab_to(&s, Role::RadioButton, "Balanced");
    press(&s, "end");
    let group = find(&s, Role::RadioGroup, "Cooling profile").bounds().unwrap();
    let last = find(&s, Role::RadioButton, &format!("Custom {:02}", MAX_PROFILES - 1)).bounds().unwrap();
    assert!(last.y0 >= group.y0 && last.y1 <= group.y1, "{last:?} outside {group:?}");
    press(&s, "home");
    let first = find(&s, Role::RadioButton, "Quiet").bounds().unwrap();
    assert!(first.y0 >= group.y0 && first.y1 <= group.y1, "{first:?} outside {group:?}");
}

#[test]
fn the_scrollbar_and_page_keys_share_the_page_offset() {
    let s = scene(Case::Normal);
    s.open(Page::Settings);
    let y = || middle(&s, &find(&s, Role::Tab, "°C")).y;
    let start = y();
    press(&s, "pagedown");
    assert!(y() < start);
    press(&s, "pageup");
    assert_eq!(y(), start);
    click(&s, s.screen.position(0.996, 0.86));
    assert!(y() < start);
    s.open(Page::Home);
    s.open(Page::Settings);
    assert_eq!(y(), start);
}

#[test]
fn scaled_accessibility_bounds_land_on_the_same_page_tab() {
    headless::install().expect("a simulated clock");
    let s = Scene::new(Pc::Small, Case::Normal, SMALL, 1.5).expect("a high-DPI window in memory");
    s.pass(2);
    let window = tree(&s).nodes.into_iter().find(|(_, node)| node.role() == Role::Window).expect("the root window").1;
    let bounds = window.bounds().expect("physical window bounds");
    assert_eq!(bounds.x1 - bounds.x0, f64::from(SMALL.0) * 1.5);
    assert_eq!(s.window.scale_factor(), 1.5);
    activate(&s, Role::Tab, "Sensors");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Sensors);
}

#[test]
fn arrow_keys_move_between_choices_without_choosing() {
    let s = scene(Case::Normal);
    tab_to(&s, Role::RadioButton, "Balanced");
    press(&s, "right");
    assert!(s.service.take_asked().is_empty());
    press(&s, "space");
    assert_eq!(s.service.config().cooling.active_profile_id, "performance");
    press(&s, "home");
    press(&s, "enter");
    assert_eq!(s.service.config().cooling.active_profile_id, "quiet");
}

#[test]
fn a_choice_looks_chosen_only_when_the_service_says_so() {
    let s = scene(Case::Normal);
    s.service.refuse(Some("No."));
    activate(&s, Role::RadioButton, "Max");
    assert_eq!(find(&s, Role::RadioButton, "Max").toggled(), Some(Toggled::False));
    assert_eq!(find(&s, Role::RadioButton, "Balanced").toggled(), Some(Toggled::True));
}

#[test]
fn calibration_details_follow_the_chosen_fans_without_sending_commands() {
    let s = scene(Case::Normal);
    s.open(Page::Cooling);
    let cooling = s.data::<CoolingData>();
    assert_eq!(cooling.get_fan_responses().row_count(), 6);
    s.service.take_asked();
    cooling.invoke_choose_part("#group-2".into());
    s.catch_up();
    let case = cooling.get_fan_responses();
    assert_eq!(case.row_count(), 3);
    assert!(case.iter().all(|row| row.name.contains("Case fans")));
    activate(&s, Role::Button, "Fan calibration details");
    assert_eq!(find(&s, Role::Button, "Fan calibration details").is_expanded(), Some(true));
    activate(&s, Role::Button, "Clear readings");
    assert!(cooling.get_fan_responses().iter().all(|row| row.measured == "Paused"));
    cooling.invoke_choose_part("*pumps".into());
    s.catch_up();
    assert_eq!(cooling.get_fan_responses().row_count(), 0);
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn the_curve_can_be_edited_with_the_keyboard_alone() {
    let s = own_curve();
    tab_to(&s, Role::ListBox, "Speed curve");
    let curve = s.data::<CurveData>();
    assert!(curve.get_chosen().shown, "the focus is on the curve");
    press(&s, "pagedown");
    press(&s, "pagedown");
    assert_eq!(curve.get_selected(), 2);
    press(&s, "up");
    press(&s, "right");
    assert_eq!(points(&s)[2], CurvePoint::new(41.0, 39));
    press(&s, "shift-down");
    assert_eq!(points(&s)[2].percent, 34);
    press(&s, "insert");
    assert_eq!(points(&s).len(), 6);
    press(&s, "delete");
    assert_eq!(points(&s).len(), 5);
    assert_eq!(find(&s, Role::ListBoxOption, "Point 3 of 5:").is_selected(), Some(true));
    press(&s, "ctrl-z");
    assert_eq!(points(&s).len(), 6);
}

fn curve_point(s: &Scene, index: usize) -> Point<Pixels> {
    let p = s.data::<CurveData>().get_points().row_data(index).expect("a point on the graph");
    reveal(s, Role::ListBoxOption, &p.spoken)
}

#[test]
fn the_curve_can_be_edited_with_the_mouse_alone() {
    let s = own_curve();
    let left = MouseButton::Left;
    let at = curve_point(&s, 2);
    s.screen.with(|cx| {
        cx.simulate_mouse_move(at, None, Default::default());
        cx.simulate_mouse_down(at, left, Default::default());
    });
    for i in 1..=20u8 {
        s.screen.with(|cx| cx.simulate_mouse_move(point(at.x, at.y - px(f32::from(i) * 3.0)), left, Default::default()));
        s.wait(20);
    }
    s.screen.with(|cx| cx.simulate_mouse_up(point(at.x, at.y - px(60.0)), left, Default::default()));
    let moved = points(&s)[2];
    assert!(moved.percent > 50 && (moved.temperature - 40.0).abs() < 0.01, "{moved:?}");
    assert!(s.service.take_asked().len() <= 3, "one drag, a few calls");

    let (first, last) = (curve_point(&s, 3), curve_point(&s, 4));
    click(&s, point((first.x + last.x) / 2.0, (first.y + last.y) / 2.0));
    assert_eq!(points(&s).len(), 6);

    s.screen.click(curve_point(&s, 4), MouseButton::Right);
    s.catch_up();
    activate(&s, Role::Button, "Remove this point");
    assert_eq!(points(&s).len(), 5);
}

#[test]
fn keys_on_a_built_in_curve_offer_a_copy() {
    let s = scene(Case::Normal);
    s.open(Page::Cooling);
    s.act(|app| app.cooling(|page, cx| page.focus(cx, true)));
    s.data::<CurveData>().invoke_key(nocue_window::CurveKey::Up, false);
    s.catch_up();
    let question = s.data::<QuestionData>();
    assert_eq!((question.get_open(), question.get_accept().as_str()), (true, "Make a copy"));
    press(&s, "escape");
    assert!(!question.get_open());
    assert_eq!(s.data::<CoolingData>().get_name(), "Balanced");
}

#[test]
fn a_question_is_answered_from_the_keyboard_and_gives_the_focus_back() {
    let s = own_curve();
    let question = s.data::<QuestionData>();
    activate(&s, Role::Button, "Rename");
    assert!(question.get_open());
    // The name is selected, so typing replaces it.
    write(&s, "Night");
    assert_eq!(question.get_entry(), "Night");
    press(&s, "enter");
    assert!(!question.get_open());
    assert_eq!(s.data::<CoolingData>().get_name(), "Night");
    // Back on the button that asked, which Space presses again.
    press(&s, "space");
    assert!(question.get_open());
    press(&s, "escape");
    assert!(!question.get_open());
}

#[test]
fn nothing_behind_a_question_can_be_reached() {
    let s = own_curve();
    let profile = middle(&s, &find(&s, Role::ComboBox, "Cooling profile"));
    s.data::<CoolingData>().invoke_delete();
    s.catch_up();
    click(&s, profile);
    for _ in 0..8 {
        press(&s, "tab");
    }
    press(&s, "ctrl-1");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Cooling);
    assert!(s.data::<QuestionData>().get_open());
    assert_eq!(s.service.config().cooling.active_profile_id, OWN_PROFILE);
}

#[test]
fn numbers_can_be_typed_and_nonsense_is_put_back() {
    let s = own_curve();
    let limit = || s.service.config().cooling.critical_coolant;
    let name = "Coolant limit for full speed";
    let value = || find(&s, Role::SpinButton, name).numeric_value();
    click(&s, reveal(&s, Role::SpinButton, name));
    press(&s, "shift-f10");
    find(&s, Role::Menu, "Edit");
    for command in ["Cut", "Copy", "Paste", "Select all"] {
        find(&s, Role::MenuItem, command);
    }
    press(&s, "escape");
    assert!(s.screen.control(Role::Menu, "Edit").is_none());
    write(&s, "50");
    press(&s, "enter");
    assert_eq!((limit(), value()), (50.0, Some(50.0)));
    write(&s, "ninety");
    press(&s, "enter");
    assert_eq!((limit(), value()), (50.0, Some(50.0)));
    write(&s, "999");
    press(&s, "enter");
    assert_eq!(limit(), *CRITICAL_COOLANT.end());
    press(&s, "down");
    assert_eq!(limit(), *CRITICAL_COOLANT.end() - 1.0);
    write(&s, "47");
    activate(&s, Role::Tab, "Home");
    assert_eq!(limit(), 47.0);
}

#[test]
fn sliders_and_switches_work_with_mouse_and_keys() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    let brightness = || s.service.config().lighting.brightness;
    let name = "Brightness of all lights";
    let slider = find(&s, Role::Slider, name);
    assert!(slider.supports_action(AccessibleAction::Increment) && slider.supports_action(AccessibleAction::Decrement));
    click(&s, middle(&s, &slider));
    s.wait(300);
    assert_eq!(brightness(), 50);
    press(&s, "right");
    press(&s, "pageup");
    s.wait(300);
    assert_eq!(brightness(), 61);
    press(&s, "end");
    s.wait(300);
    assert_eq!(brightness(), 100);
    activate(&s, Role::Switch, "Lights");
    assert!(!s.service.config().lighting.enabled);
    assert_eq!(find(&s, Role::Switch, "Lights").toggled(), Some(Toggled::False));
    assert!(find(&s, Role::Slider, name).is_disabled());
    click(&s, middle(&s, &slider));
    s.wait(300);
    assert_eq!(brightness(), 100);
}

#[test]
fn a_screen_reader_hears_that_no_picture_is_chosen() {
    let s = scene(Case::Normal);
    s.service.set_config(|c| c.screen.face = ScreenFace::Image);
    s.open(Page::Screen);
    find(&s, Role::Label, "No picture is chosen yet");
    assert!(!find(&s, Role::Button, "Add pictures").is_disabled());
}

/// A button that can never do anything is worse than none.
#[test]
fn only_what_works_on_this_system_is_offered() {
    let s = scene(Case::Normal);
    let offered = |name| s.screen.control(Role::Button, name).is_some();
    s.open(Page::Settings);
    assert!(offered("Copy diagnostics") && offered("Save backup"));
    assert_eq!(offered("Open reviewer"), cfg!(windows), "its page is only in the installed folder on Windows");
    s.open(Page::Scenes);
    let about = find(&s, Role::Label, "A scene can change the lights").label().unwrap_or_default().to_owned();
    assert_eq!(about.contains("game"), cfg!(windows), "{about}");
    assert!(offered("Add “Night”") && offered("Add “Lights off”"));
    assert_eq!(offered("Add “For a program”"), cfg!(windows));
    activate(&s, Role::Button, "Add “Night”");
    assert!(offered("A time of day") && offered("Sensor reading") && offered("Alert"));
    for name in ["A program", "PC locked", "Monitors off"] {
        assert_eq!(offered(name), cfg!(windows), "{name}");
    }
}

/// The warnings are notifications of Windows. Linux has none yet and no button to try them.
#[cfg(windows)]
#[test]
fn a_test_warning_has_an_accessible_action_and_confirmation() {
    let s = scene(Case::Normal);
    s.open(Page::Settings);
    activate(&s, Role::Button, "Show a test");
    find(&s, Role::Label, "Sent. Click the notification");
}

#[test]
fn a_dropdown_opens_chooses_and_closes() {
    let s = own_curve();
    let sensor = || s.service.config().cooling.profiles[0].fans.sensor_id.clone();
    let name = "Temperature to follow";
    let dropdown = || find(&s, Role::ComboBox, name);
    assert!(dropdown().value().is_some_and(|v| v.starts_with("Coolant")));
    activate(&s, Role::ComboBox, name);
    assert_eq!(dropdown().is_expanded(), Some(true));
    press(&s, "escape");
    assert_eq!((dropdown().is_expanded(), sensor().as_str()), (Some(false), ids::COOLANT));
    press(&s, "space");
    assert_eq!(dropdown().is_expanded(), Some(true));
    press(&s, "down");
    press(&s, "enter");
    assert_eq!(dropdown().is_expanded(), Some(false));
    assert_ne!(sensor(), ids::COOLANT);
}

#[test]
fn a_part_of_the_picture_can_be_clicked() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    let lighting = s.data::<LightingData>();
    activate(&s, Role::RadioButton, "Fan 5");
    assert_eq!(lighting.get_selected_part(), 5);
    activate(&s, Role::RadioButton, "Spinner");
    assert_eq!(s.service.config().lighting.zone_overrides.len(), 1);
    activate(&s, Role::Button, "Colour 1 of");
    let hue = reveal(&s, Role::Slider, "Hue");
    click(&s, hue);
    let before = s.data::<ColorData>().get_code();
    for _ in 0..4 {
        press(&s, "pageup");
    }
    s.wait(300);
    assert_ne!(s.data::<ColorData>().get_code(), before);
}

#[test]
fn the_window_can_be_closed_and_opened_again() {
    let s = scene(Case::Normal);
    for page in [Page::Scenes, Page::Cooling, Page::Lighting, Page::Screen, Page::Devices, Page::Sensors, Page::Settings] {
        s.open(page);
    }
    let (first, screen) = (s.window.as_weak(), std::rc::Rc::downgrade(&s.screen));
    let Scene { service, ui, window, screen: strong, .. } = s;
    drop((window, strong));
    ui.close_window();
    headless::pass(std::time::Duration::from_secs(1));
    assert!(first.upgrade().is_none(), "the window is still in memory");
    assert!(screen.upgrade().is_none(), "what it was drawn on is still in memory");

    // The tray icon still knows how things are.
    service.advance();
    ui.settle();
    assert!(ui.with(|app| describe(&app.core).tip).contains("Coolant"));
    let again = ui.make_window().expect("a second window");
    assert_eq!(again.global::<ShellData>().get_page(), Page::Home);
    assert!(again.global::<HomeData>().get_temperatures().row_data(0).is_some_and(|t| t.has_line), "the last minutes are still there");
}

#[test]
fn the_tray_says_how_things_are_and_switches_profiles() {
    let s = scene(Case::Normal);
    let view = || s.ui.with(|app| describe(&app.core));
    let lines: Vec<String> = view().tip.lines().map(Into::into).collect();
    assert_eq!((lines[0].as_str(), lines[2].as_str()), ("noCUE", "Profile Balanced"));
    assert!(lines[1].starts_with("Coolant 3") && lines[1].ends_with(" °C"), "{}", lines[1]);
    assert_eq!((view().is_alert, view().active.as_str(), view().profiles.len()), (false, "balanced", 5));
    s.act(|app| app.choose_profile("quiet"));
    assert_eq!((view().active.as_str(), s.service.config().cooling.active_profile_id.as_str()), ("quiet", "quiet"));
}

#[test]
fn the_tray_warns_and_offers_no_profiles_without_a_service() {
    let hot = scene(Case::TooHot);
    let view = hot.ui.with(|app| describe(&app.core));
    assert!(view.is_alert && view.tip.contains("too hot"));
    hot.service.connect(false);
    hot.pass(10);
    let view = hot.ui.with(|app| describe(&app.core));
    assert!(view.is_alert && view.tip.contains("isn't answering") && view.profiles.is_empty(), "{view:?}");
}

#[test]
fn the_screen_preview_is_named_for_people_who_cannot_see_it() {
    let s = scene(Case::Normal);
    s.open(Page::Screen);
    let preview = find(&s, Role::Image, "The screen shows Coolant, 3");
    assert!(preview.bounds().is_some_and(|b| b.x1 - b.x0 > 200.0));
    s.data::<ScreenData>().invoke_choose_face("clock".into());
    s.catch_up();
    assert_eq!(find(&s, Role::Image, "The screen shows a clock").label(), Some("The screen shows a clock"));
}
