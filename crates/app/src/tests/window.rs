// SPDX-License-Identifier: GPL-3.0-or-later
use std::ops::ControlFlow;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use nocue_core::{
    config::{CRITICAL_COOLANT, CurvePoint, EffectKind, ScreenFace},
    sensor::ids,
};
use nocue_window::{ColorData, CoolingData, CurveData, HomeData, LightingData, Page, QuestionData, ScreenData, ShellData};
use slint::{
    ComponentHandle, LogicalPosition, Model, SharedString,
    platform::{Key, PointerEventButton, WindowEvent},
};

use super::scene;
use crate::{
    demo::{
        data::OWN_PROFILE,
        render::{SHOTS, SMALL, Scene},
        service::{Case, Pc},
    },
    headless,
    tray::describe,
};

/// Everything a screen reader finds, pop-ups included.
fn spoken_elements(s: &Scene) -> Vec<ElementHandle> {
    let mut found = Vec::new();
    s.window.root_element().visit_descendants(|element| {
        if element.accessible_role().is_some_and(|role| role != AccessibleRole::None) {
            found.push(element);
        }
        ControlFlow::<()>::Continue(())
    });
    found
}

pub(super) fn find(s: &Scene, role: AccessibleRole, name: &str) -> ElementHandle {
    let found: Vec<_> = spoken_elements(s)
        .into_iter()
        .filter(|e| e.accessible_role() == Some(role) && e.accessible_label().is_some_and(|label| label.starts_with(name)))
        .collect();
    found.into_iter().next().unwrap_or_else(|| panic!("there is no {role:?} called {name:?}"))
}

fn middle(element: &ElementHandle) -> LogicalPosition {
    let (at, size) = (element.absolute_position(), element.size());
    LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0)
}

fn send(s: &Scene, event: WindowEvent) {
    s.window.window().dispatch_event_with_result(event).expect("the window takes it");
}

fn click(s: &Scene, position: LogicalPosition) {
    let button = PointerEventButton::Left;
    send(s, WindowEvent::PointerMoved { position });
    send(s, WindowEvent::PointerPressed { position, button });
    send(s, WindowEvent::PointerReleased { position, button });
    s.catch_up();
}

pub(super) fn press(s: &Scene, key: impl Into<SharedString>) {
    let text = key.into();
    send(s, WindowEvent::KeyPressed { text: text.clone() });
    send(s, WindowEvent::KeyReleased { text });
    s.catch_up();
}

fn press_with(s: &Scene, modifier: Key, key: impl Into<SharedString>) {
    send(s, WindowEvent::KeyPressed { text: modifier.into() });
    press(s, key);
    send(s, WindowEvent::KeyReleased { text: modifier.into() });
}

fn write(s: &Scene, text: &str) {
    for letter in text.chars() {
        press(s, SharedString::from(letter.to_string()));
    }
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
    std::thread::scope(|threads| {
        for shots in SHOTS.chunks(SHOTS.len().div_ceil(4)) {
            threads.spawn(move || {
                headless::install().expect("the first window on this thread");
                for shot in shots {
                    check_names(shot.name, &shot.scene(SMALL, 1.0, 5).expect("a window in memory"));
                }
            });
        }
    });
}

fn check_names(shot: &str, s: &Scene) {
    use AccessibleRole::{Button, Checkbox, Combobox, Image, ListItem, RadioButton, RadioGroup, Slider, Spinbox, Switch, Tab, TextInput};
    let used = [Button, Checkbox, Combobox, Image, ListItem, RadioButton, RadioGroup, Slider, Spinbox, Switch, Tab, TextInput];
    let elements = spoken_elements(s);
    assert_eq!(elements.iter().filter(|e| e.accessible_role() == Some(Tab)).count(), 8, "{shot}");
    for element in elements {
        let role = element.accessible_role().expect("only those with one were kept");
        let name = element.accessible_label().unwrap_or_default();
        if used.contains(&role) {
            // Symbols from the icon font are nothing to read out.
            let is_readable = !name.trim().is_empty() && !name.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c));
            assert!(is_readable, "{shot}: a {role:?} is called {name:?}");
            assert!(element.size().width >= 8.0 && element.size().height >= 8.0, "{shot}: {name:?} is {:?}", element.size());
        }
        if matches!(role, Slider | Spinbox | Combobox | TextInput) {
            assert!(element.accessible_value().is_some(), "{shot}: {name:?} has no value");
        }
    }
}

/// Tab goes through a page and comes back to where it began, and stops only once at each group of choices.
#[test]
fn tab_reaches_everything_once() {
    // Pages, cooler, memory and profiles on the home page, for example.
    let pages = [
        (Page::Home, 5),
        (Page::Scenes, 6),
        (Page::Cooling, 12),
        (Page::Lighting, 13),
        (Page::Screen, 9),
        (Page::Devices, 6), // Includes the offline pairing guide even with no wireless receiver attached.
        (Page::Sensors, 1),
        (Page::Settings, 8),
    ];
    let tests = pages.map(|(page, _)| {
        std::thread::spawn(move || {
            headless::install().expect("the first window on this thread");
            // Tall enough to never scroll, and nothing moves by itself: then the frame around the focus is the only thing that
            // changes from one press to the next.
            // Settings now includes the integration guide and backup rows. Scrolling
            // would make two visits to the same control look like different stops.
            let height = if page == Page::Settings { 2700.0 } else { 1300.0 };
            let s = Scene::new(Pc::Small, Case::Normal, (1000.0, height), 1.0).expect("a window in memory");
            s.service.set_config(|c| {
                c.lighting.effect.kind = EffectKind::Temperature;
                c.screen.face = ScreenFace::Clock;
            });
            s.open(page);
            s.pass(2);
            let mut seen = Vec::new();
            for _ in 0..60 {
                press(&s, Key::Tab);
                let picture = headless::picture(&s.screen);
                if seen.contains(&picture.as_bytes().to_vec()) {
                    break;
                }
                seen.push(picture.as_bytes().to_vec());
            }
            (page, seen.len())
        })
    });
    assert_eq!(tests.map(|test| test.join().expect("the page can be shown")), pages);
}

#[test]
fn the_focus_is_only_drawn_for_the_keyboard() {
    let s = scene(Case::Normal);
    let at_first = headless::picture(&s.screen).as_bytes().to_vec();
    let tab = find(&s, AccessibleRole::Tab, "Home");
    click(&s, middle(&tab));
    send(&s, WindowEvent::PointerExited);
    s.catch_up();
    assert_eq!(headless::picture(&s.screen).as_bytes(), at_first, "a click draws no frame");
    press(&s, Key::Tab);
    assert_ne!(headless::picture(&s.screen).as_bytes(), at_first);
}

#[test]
fn pages_open_by_click_arrow_and_shortcut() {
    let s = scene(Case::Normal);
    let page = || s.data::<ShellData>().get_page();
    click(&s, middle(&find(&s, AccessibleRole::Tab, "Lighting")));
    assert_eq!(page(), Page::Lighting);
    press(&s, Key::DownArrow);
    assert_eq!(page(), Page::Screen);
    press(&s, Key::Home);
    assert_eq!(page(), Page::Home);
    press_with(&s, Key::Control, "2");
    assert_eq!(page(), Page::Cooling);
    press_with(&s, Key::Control, "9");
    assert_eq!(page(), Page::Cooling);
}

#[test]
fn arrow_keys_move_between_choices_without_choosing() {
    let s = scene(Case::Normal);
    // Past the radiator, case fans and memory.
    for _ in 0..4 {
        press(&s, Key::Tab);
    }
    press(&s, Key::RightArrow);
    assert!(s.service.take_asked().is_empty());
    press(&s, " ");
    assert_eq!(s.service.config().cooling.active_profile_id, "performance");
    press(&s, Key::Home);
    press(&s, Key::Return);
    assert_eq!(s.service.config().cooling.active_profile_id, "quiet");
}

#[test]
fn a_choice_looks_chosen_only_when_the_service_says_so() {
    let s = scene(Case::Normal);
    s.service.refuse(Some("No."));
    let max = find(&s, AccessibleRole::RadioButton, "Max");
    click(&s, middle(&max));
    assert_eq!(max.accessible_checked(), Some(false));
    assert_eq!(find(&s, AccessibleRole::RadioButton, "Balanced").accessible_checked(), Some(true));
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
    click(&s, middle(&find(&s, AccessibleRole::Button, "Show fan calibration")));
    find(&s, AccessibleRole::Button, "Clear calibration readings").invoke_accessible_default_action();
    s.catch_up();
    assert!(cooling.get_fan_responses().iter().all(|row| row.measured == "Paused"));
    cooling.invoke_choose_part("*pumps".into());
    s.catch_up();
    assert_eq!(cooling.get_fan_responses().row_count(), 0);
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn the_curve_can_be_edited_with_the_keyboard_alone() {
    let s = own_curve();
    // From the pages to the curve: undo, new, profiles, rename, copy, delete, parts, one fan, calibration, kinds, sensor.
    for _ in 0..12 {
        press(&s, Key::Tab);
    }
    let curve = s.data::<CurveData>();
    assert!(curve.get_chosen().shown, "the focus is on the curve");
    press(&s, Key::PageDown);
    press(&s, Key::PageDown);
    assert_eq!(curve.get_selected(), 2);
    press(&s, Key::UpArrow);
    press(&s, Key::RightArrow);
    assert_eq!(points(&s)[2], CurvePoint::new(41.0, 39));
    press_with(&s, Key::Shift, Key::DownArrow);
    assert_eq!(points(&s)[2].percent, 34);
    press(&s, Key::Insert);
    assert_eq!(points(&s).len(), 6);
    press(&s, Key::Delete);
    assert_eq!(points(&s).len(), 5);
    assert!(find(&s, AccessibleRole::ListItem, "Point 3 of 5:").accessible_item_selected() == Some(true));
    press_with(&s, Key::Control, "z");
    assert_eq!(points(&s).len(), 6);
}

#[test]
fn the_curve_can_be_edited_with_the_mouse_alone() {
    let s = own_curve();
    let left = PointerEventButton::Left;
    let at = middle(&find(&s, AccessibleRole::ListItem, "Point 3 of 5:"));
    send(&s, WindowEvent::PointerMoved { position: at });
    send(&s, WindowEvent::PointerPressed { position: at, button: left });
    for i in 1..=20u8 {
        send(&s, WindowEvent::PointerMoved { position: LogicalPosition::new(at.x, at.y - f32::from(i) * 3.0) });
        s.wait(20);
    }
    send(&s, WindowEvent::PointerReleased { position: LogicalPosition::new(at.x, at.y - 60.0), button: left });
    let moved = points(&s)[2];
    assert!(moved.percent > 50 && (moved.temperature - 40.0).abs() < 0.01, "{moved:?}");
    assert!(s.service.take_asked().len() <= 3, "one drag, a few calls");

    // A click on the empty plot adds a point there.
    let (first, last) =
        (middle(&find(&s, AccessibleRole::ListItem, "Point 4 of 5:")), middle(&find(&s, AccessibleRole::ListItem, "Point 5 of 5:")));
    click(&s, LogicalPosition::new((first.x + last.x) / 2.0, (first.y + last.y) / 2.0));
    assert_eq!(points(&s).len(), 6);

    // A right click on it offers to remove it again.
    let added = middle(&find(&s, AccessibleRole::ListItem, "Point 5 of 6:"));
    send(&s, WindowEvent::PointerMoved { position: added });
    send(&s, WindowEvent::PointerPressed { position: added, button: PointerEventButton::Right });
    send(&s, WindowEvent::PointerReleased { position: added, button: PointerEventButton::Right });
    s.catch_up();
    find(&s, AccessibleRole::Button, "Remove this point").invoke_accessible_default_action();
    s.catch_up();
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
    press(&s, Key::Escape);
    assert!(!question.get_open());
    assert_eq!(s.data::<CoolingData>().get_name(), "Balanced");
}

#[test]
fn a_question_is_answered_from_the_keyboard_and_gives_the_focus_back() {
    let s = own_curve();
    let question = s.data::<QuestionData>();
    let rename = find(&s, AccessibleRole::Button, "Rename");
    click(&s, middle(&rename));
    assert!(question.get_open());
    // The name is selected, so typing replaces it.
    write(&s, "Night");
    assert_eq!(question.get_entry(), "Night");
    press(&s, Key::Return);
    assert!(!question.get_open());
    assert_eq!(s.data::<CoolingData>().get_name(), "Night");
    // Back on the button that asked, which Space presses again.
    press(&s, " ");
    assert!(question.get_open());
    press(&s, Key::Escape);
    assert!(!question.get_open());
}

#[test]
fn nothing_behind_a_question_can_be_reached() {
    let s = own_curve();
    let max = middle(&find(&s, AccessibleRole::RadioButton, "Max"));
    s.data::<CoolingData>().invoke_delete();
    s.catch_up();
    click(&s, max);
    for _ in 0..8 {
        press(&s, Key::Tab);
    }
    press_with(&s, Key::Control, "1");
    assert_eq!(s.data::<ShellData>().get_page(), Page::Cooling);
    assert!(s.data::<QuestionData>().get_open());
    assert_eq!(s.service.config().cooling.active_profile_id, OWN_PROFILE);
}

#[test]
fn numbers_can_be_typed_and_nonsense_is_put_back() {
    let s = own_curve();
    let limit = || s.service.config().cooling.critical_coolant;
    let field = find(&s, AccessibleRole::Spinbox, "Coolant limit");
    click(&s, LogicalPosition::new(field.absolute_position().x + 20.0, middle(&field).y));
    write(&s, "50");
    press(&s, Key::Return);
    assert_eq!((limit(), field.accessible_value().as_deref()), (50.0, Some("50 °C")));
    write(&s, "ninety");
    press(&s, Key::Return);
    assert_eq!((limit(), field.accessible_value().as_deref()), (50.0, Some("50 °C")));
    write(&s, "999");
    press(&s, Key::Return);
    assert_eq!(limit(), *CRITICAL_COOLANT.end());
    press(&s, Key::DownArrow);
    assert_eq!(limit(), *CRITICAL_COOLANT.end() - 1.0);
    // What was typed also counts when something else is clicked instead of pressing Enter.
    write(&s, "47");
    click(&s, middle(&find(&s, AccessibleRole::Tab, "Home")));
    assert_eq!(limit(), 47.0);
}

#[test]
fn sliders_and_switches_work_with_mouse_and_keys() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    let brightness = || s.service.config().lighting.brightness;
    let slider = find(&s, AccessibleRole::Slider, "Brightness of all lights");
    click(&s, middle(&slider));
    s.wait(300);
    assert_eq!(brightness(), 50);
    press(&s, Key::RightArrow);
    press(&s, Key::PageUp);
    s.wait(300);
    assert_eq!(brightness(), 61);
    press(&s, Key::End);
    s.wait(300);
    assert_eq!(brightness(), 100);
    let switch = find(&s, AccessibleRole::Switch, "Lights");
    click(&s, middle(&switch));
    assert!(!s.service.config().lighting.enabled);
    assert_eq!(switch.accessible_checked(), Some(false));
    // While the lights are off, there is no brightness to change.
    click(&s, middle(&slider));
    s.wait(300);
    assert_eq!(brightness(), 100);
}

#[test]
fn a_screen_reader_hears_that_no_picture_is_chosen() {
    let s = scene(Case::Normal);
    s.service.set_config(|c| c.screen.face = ScreenFace::Image);
    s.open(Page::Screen);
    find(&s, AccessibleRole::Text, "No picture is chosen yet");
    assert_eq!(find(&s, AccessibleRole::Button, "Add pictures").accessible_enabled(), Some(true));
}

#[test]
fn a_test_warning_can_be_asked_for_with_a_screen_reader() {
    let s = scene(Case::Normal);
    s.open(Page::Settings);
    find(&s, AccessibleRole::Button, "Show a test").invoke_accessible_default_action();
    s.catch_up();
    find(&s, AccessibleRole::Text, "Sent. Click the notification");
}

#[test]
fn a_dropdown_opens_chooses_and_closes() {
    let s = own_curve();
    let sensor = || s.service.config().cooling.profiles[0].fans.sensor_id.clone();
    let dropdown = find(&s, AccessibleRole::Combobox, "Temperature to follow");
    assert!(dropdown.accessible_value().is_some_and(|v| v.starts_with("Coolant, ")));
    click(&s, middle(&dropdown));
    assert_eq!(dropdown.accessible_expanded(), Some(true));
    press(&s, Key::Escape);
    assert_eq!((dropdown.accessible_expanded(), sensor().as_str()), (Some(false), ids::COOLANT));
    press(&s, " ");
    assert_eq!(dropdown.accessible_expanded(), Some(true));
    press(&s, Key::DownArrow);
    press(&s, Key::Return);
    assert_eq!(dropdown.accessible_expanded(), Some(false));
    assert_ne!(sensor(), ids::COOLANT);
}

#[test]
fn a_part_of_the_picture_can_be_clicked() {
    let s = scene(Case::Normal);
    s.open(Page::Lighting);
    let lighting = s.data::<LightingData>();
    click(&s, middle(&find(&s, AccessibleRole::RadioButton, "Fan 5")));
    assert_eq!(lighting.get_selected_part(), 5);
    click(&s, middle(&find(&s, AccessibleRole::RadioButton, "Spinner")));
    assert_eq!(s.service.config().lighting.zone_overrides.len(), 1);
    click(&s, middle(&find(&s, AccessibleRole::Button, "Colour 1 of")));
    let hue = find(&s, AccessibleRole::Slider, "Hue");
    let before = s.data::<ColorData>().get_code();
    // It is in a pop-up, where a place on the window is hard to tell.
    for _ in 0..40 {
        hue.invoke_accessible_increment_action();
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
    let preview = find(&s, AccessibleRole::Image, "The screen shows Coolant, 3");
    assert!(preview.size().width > 200.0);
    s.data::<ScreenData>().invoke_choose_face("clock".into());
    s.catch_up();
    assert_eq!(preview.accessible_label().as_deref(), Some("The screen shows a clock"));
}
