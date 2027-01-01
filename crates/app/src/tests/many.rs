// SPDX-License-Identifier: GPL-3.0-or-later
//! A PC full of devices: several controllers and screens, over forty lights, and everything that can be set on a device. And coolers that
//! noCUE has to ask about first.

use std::sync::Arc;

use gpui::Role;
use nocue_core::{
    config::{DeviceConfig, EffectKind, RuleKind, ScreenFace, channel_key},
    ipc::{Request, ServiceEvent},
    option::OptionValue,
    sensor::ids,
    state::DeviceKind,
};
use nocue_window::{
    Choices, ColorData, CoolingData, DeviceRow, DevicesData, HomeData, LightingData, Mood, OptionLook, OptionRow, Page, QuestionData,
    ScreenData, SensorsData, ShellData, SpeedRow, StageData, StageGroup,
};

use super::{
    scene, scene_on,
    window::{activate, find, press, tab_to},
};
use crate::demo::{
    data::OWN_PROFILE,
    full::{BLOCK_SCREEN, CASE, HUB, HUB_SCREEN, KEYBOARD, MOUSE, NEW, POWER},
    render::Scene,
    service::{COOLER, Case, MEMORY, Pc},
};

fn on(case: Case, page: Page) -> Scene {
    let s = scene_on(Pc::Full, case, Arc::default());
    s.open(page);
    s.service.take_asked();
    s
}

fn names(choices: &Choices) -> Vec<String> {
    choices.items.iter().map(|c| c.name).collect()
}

/// What stands on the stage of the page on show, by device.
fn on_stage(s: &Scene) -> Vec<StageGroup> {
    s.data::<StageData>().get_groups().iter().collect()
}

/// How many pumps and fans can be seen. Memory has no key there.
fn turning(s: &Scene) -> usize {
    s.data::<StageData>().get_parts().iter().filter(|p| !p.key.is_empty()).count()
}

fn chosen(choices: &Choices) -> Option<String> {
    choices.items.row_data(usize::try_from(choices.current).ok()?).map(|c| c.name)
}

// Home

#[test]
fn home_shows_the_warmest_coolant_and_every_controller() {
    let s = on(Case::Normal, Page::Home);
    let home = s.data::<HomeData>();
    let coolant = home.get_temperatures().row_data(0).expect("the coolant");
    // Two devices measure one: 34.6 degrees in the hub and 33.1 at the block.
    assert_eq!((coolant.name.as_str(), coolant.detail.as_str()), ("Coolant, iCUE LINK System Hub", "Limit 52 °C"));
    assert!(coolant.value.starts_with("34") || coolant.value.starts_with("35"), "{}", coolant.value);
    // How far it is from its limit, and how it went, are there at one glance.
    assert!(coolant.has_line && coolant.limit > 0.0 && coolant.spare.ends_with("° below its limit"), "{coolant:?}");
    assert_eq!(home.get_temperatures().row_count(), 3);
    let groups = on_stage(&s);
    assert_eq!(groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["iCUE LINK System Hub", "Case fans"]);
    assert!(groups[0].spoken.contains("Pump ") && groups[0].detail.starts_with("9 fans at "), "{:?}", groups[0]);
    assert!(groups[1].detail.starts_with("6 fans at "), "{:?}", groups[1]);
    // What isn't a cooler is there with the one thing worth knowing.
    let chips: Vec<_> = home.get_chips().iter().map(|c| c.name.to_string()).collect();
    assert_eq!(chips, ["HX1000i", "Dark Core RGB PRO", "Virtuoso RGB Wireless XT"]);
    let watts = s.service.state().values[&format!("{POWER}/power.out")];
    assert_eq!(home.get_chips().row_data(0).unwrap().value, format!("{watts} W"));

    // A click leads to everything about that controller.
    home.invoke_open_group(CASE.into());
    s.catch_up();
    assert_eq!(s.data::<ShellData>().get_page(), Page::Cooling);
    assert_eq!(s.data::<CoolingData>().get_title(), "Case fans, 6 fans");
}

#[test]
fn a_fan_that_does_not_turn_is_named_with_its_controller() {
    let s = on(Case::Troubles, Page::Home);
    assert_eq!(on_stage(&s)[1].detail, "Fan 5 isn't turning");
    let stuck: Vec<_> = s.data::<StageData>().get_parts().iter().filter(|p| p.is_stuck).map(|p| p.name.to_string()).collect();
    assert_eq!(stuck, ["Fan 5"], "and marked in the picture");
}

#[test]
fn an_alert_says_whose_it_is_when_there_are_several() {
    let s = on(Case::PumpStopped, Page::Home);
    assert_eq!(s.data::<HomeData>().get_status().title, "iCUE LINK System Hub: The pump may have stopped");
    let alone =
        std::thread::spawn(|| scene(Case::PumpStopped).data::<HomeData>().get_status().title.to_string()).join().expect("it starts");
    assert_eq!(alone, "The pump may have stopped", "with one cooler there is no doubt");
}

/// Everything is at full speed then as well, but neither the coolant nor a stopped pump is the reason.
#[test]
fn a_pump_that_says_nothing_is_called_that_everywhere() {
    let s = on(Case::PumpSilent, Page::Home);
    let home = s.data::<HomeData>();
    let status = home.get_status();
    assert_eq!((status.title.as_str(), status.mood), ("iCUE LINK System Hub: The pump's speed is unknown", Mood::Critical));
    assert!(status.text.contains("Check that it runs"), "{}", status.text);
    let (hub, pump) = (&on_stage(&s)[0], s.data::<StageData>().get_parts().row_data(0).expect("the pump"));
    assert!(hub.spoken.contains("Pump speed unknown") && pump.is_pump && !pump.is_stuck, "{} {pump:?}", hub.spoken);
    // It stands above every other page, like a pump that has stopped.
    s.open(Page::Lighting);
    assert_eq!(s.data::<ShellData>().get_banner().title, status.title);
}

// Cooling

fn rows(s: &Scene) -> Vec<SpeedRow> {
    s.data::<CoolingData>().get_rows().iter().collect()
}

#[test]
fn cooling_lists_every_channel_below_its_controller() {
    let s = on(Case::Normal, Page::Cooling);
    assert!(s.data::<CoolingData>().get_is_many());
    let rows = rows(&s);
    // For all fans, two controllers, sixteen channels.
    assert_eq!(rows.len(), 1 + 2 + 16);
    let heads: Vec<_> = rows.iter().filter(|r| r.is_head).map(|r| (r.name.as_str(), r.has_own)).collect();
    assert_eq!(heads, [("iCUE LINK System Hub", false), ("Case fans", true)]);
    let own: Vec<_> = rows.iter().filter(|r| r.has_own && !r.is_head).map(|r| r.name.as_str()).collect();
    assert_eq!(own, ["QX RGB 9"], "a number tells fans of the same model apart");
    assert!(rows.iter().any(|r| r.name == "Front top"), "the names that the user gave them");
}

#[test]
fn one_fan_of_one_controller_goes_its_own_way_and_comes_back() {
    let s = on(Case::Normal, Page::Cooling);
    let cooling = s.data::<CoolingData>();
    let fan = channel_key(CASE, "4");
    let rules = || s.service.config().cooling.profiles[0].overrides.clone();
    let before = rules();
    cooling.invoke_choose_part(fan.as_str().into());
    assert_eq!((cooling.get_title().as_str(), cooling.get_can_follow()), ("Back, Case fans", false));
    assert!(cooling.get_source().contains("same as the other fans of Case fans"), "{}", cooling.get_source());
    assert!(cooling.get_decides().contains("GPU"), "{}", cooling.get_decides());
    cooling.invoke_choose_kind("fixed".into());
    cooling.invoke_set_fixed(33);
    s.wait(300);
    assert_eq!((rules()[&fan].kind, rules()[&fan].fixed_percent, rules().len()), (RuleKind::Fixed, 33, before.len() + 1));
    assert_eq!((cooling.get_source().as_str(), cooling.get_can_follow()), ("It has a speed of its own.", true));
    cooling.invoke_follow_others();
    assert_eq!(rules(), before);

    // The same number on the other controller was never touched.
    let other = rows(&s).into_iter().find(|r| r.name == "QX RGB 4").expect("on the hub");
    assert!(other.id.starts_with(HUB) && !other.has_own);
}

#[test]
fn a_rule_for_a_whole_controller_can_be_taken_away() {
    let s = on(Case::Normal, Page::Cooling);
    let cooling = s.data::<CoolingData>();
    cooling.invoke_choose_part(CASE.into());
    assert!(cooling.get_can_follow() && cooling.get_source().starts_with("6 fans here go by this"), "{}", cooling.get_source());
    cooling.invoke_follow_others();
    assert!(!s.service.config().cooling.profiles[0].overrides.contains_key(CASE));
    assert!(cooling.get_source().contains("do the same as all fans"), "{}", cooling.get_source());
    cooling.invoke_undo();
    assert!(s.service.config().cooling.profiles[0].overrides.contains_key(CASE));
}

#[test]
fn rules_for_fans_that_are_gone_are_shown_and_can_be_forgotten() {
    let s = on(Case::Normal, Page::Cooling);
    s.service.set_config(|c| {
        let rule = c.cooling.profiles[0].fans.clone();
        c.cooling.profiles[0].overrides.insert("commander-pro:OLD/2".into(), rule);
    });
    s.pass(1);
    let cooling = s.data::<CoolingData>();
    assert!(cooling.get_absent().contains("Fan 2"), "{}", cooling.get_absent());
    cooling.invoke_forget_absent();
    assert_eq!(s.service.config().cooling.profiles[0].overrides.len(), 2);
    assert_eq!(cooling.get_absent(), "");
}

// Lighting

#[test]
fn all_lights_are_never_more_than_two_clicks_away() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    let devices: Vec<_> = on_stage(&s).into_iter().map(|d| (d.name.to_string(), d.detail.to_string(), d.has_own_effect)).collect();
    let same = "Same as everything".to_string();
    assert_eq!(devices.len(), 8, "every one with lights: {devices:?}");
    assert!(devices.contains(&("K70 RGB PRO".into(), "Rainbow".into(), true)));
    assert!(devices.contains(&("Virtuoso RGB Wireless XT".into(), "1 effect of its own".into(), true)));
    assert!(devices.contains(&("iCUE LINK System Hub".into(), same, false)));
    assert!(lighting.get_shows_devices());
    assert_eq!(names(&lighting.get_devices()).len(), 8, "and in a list, for whom it is quicker");
    assert_eq!(lighting.get_note(), "With effects of their own: K70 RGB PRO and Microphone of Virtuoso RGB Wireless XT.");

    lighting.invoke_choose_part(HUB.into());
    s.catch_up();
    let stage = s.data::<StageData>();
    assert_eq!(chosen(&lighting.get_devices()).as_deref(), Some("iCUE LINK System Hub"));
    assert_eq!((lighting.get_shows_devices(), stage.get_parts().row_count(), stage.get_pictures().row_count()), (false, 11, 11));
    // The device is in the list, so only everything and a single part stand beside it.
    assert_eq!((names(&lighting.get_targets()), chosen(&lighting.get_targets())), (vec!["Everything".into()], None));
    lighting.invoke_choose_part(format!("{HUB}/chain-07"));
    s.catch_up();
    assert_eq!(names(&lighting.get_targets()), ["Everything", "QX RGB 7"]);
    assert_eq!((lighting.get_selected_part(), lighting.get_has_light()), (7, true));
    // Clicking it again goes back to its device.
    lighting.invoke_choose_part(format!("{HUB}/chain-07"));
    assert_eq!(chosen(&lighting.get_devices()).as_deref(), Some("iCUE LINK System Hub"));
    assert_eq!((lighting.get_selected_part(), chosen(&lighting.get_targets())), (-1, None));
}

#[test]
fn a_device_and_its_parts_can_have_effects_of_their_own() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    let own = || s.service.config().lighting.zone_overrides.clone();
    let before = own();
    lighting.invoke_choose_part(HUB.into());
    assert_eq!((lighting.get_effect(), lighting.get_can_follow()), (-1, false));
    lighting.invoke_choose_effect(EffectKind::Breathing.name().into());
    lighting.invoke_choose_part(format!("{HUB}/chain-00"));
    assert!(lighting.get_note().starts_with("H150i does the same as the rest of iCUE LINK System Hub."), "{}", lighting.get_note());
    lighting.invoke_choose_effect(EffectKind::Spinner.name().into());
    assert_eq!((own()[HUB].kind, own()[&format!("{HUB}/chain-00")].kind), (EffectKind::Breathing, EffectKind::Spinner));
    assert_eq!(lighting.get_follow_label(), "Same as iCUE LINK System Hub");
    // The device takes everything on it along.
    lighting.invoke_choose_part(HUB.into());
    lighting.invoke_follow_others();
    assert_eq!(own(), before);
    lighting.invoke_choose_part("*everything".into());
    assert_eq!(lighting.get_follow_label(), "Make everything the same");
    lighting.invoke_follow_others();
    assert!(own().is_empty());
}

#[test]
fn a_keyboard_is_drawn_key_by_key() {
    let s = on(Case::Normal, Page::Lighting);
    let lighting = s.data::<LightingData>();
    lighting.invoke_choose_part(KEYBOARD.into());
    s.catch_up();
    let picture = s.data::<StageData>().get_pictures().row_data(0).expect("the keyboard");
    assert!(picture.size().width > 3 * picture.size().height, "{:?}", picture.size());
    let colors: std::collections::BTreeSet<_> =
        picture.to_rgba8_premultiplied().expect("made from pixels").as_slice().iter().map(|p| (p.r / 32, p.g / 32, p.b / 32)).collect();
    assert!(colors.len() > 20, "a rainbow: {colors:?}");
    // Its only light is the device itself, and can be flashed.
    assert!(lighting.get_has_light());
    lighting.invoke_identify();
    assert!(s.service.take_asked().contains(&Request::Identify { zone: format!("{KEYBOARD}/keys") }));
}

// Screens

#[test]
fn each_screen_can_show_something_else() {
    let s = on(Case::Normal, Page::Screen);
    let screen = s.data::<ScreenData>();
    assert!(screen.get_is_many());
    assert_eq!(names(&screen.get_targets()), ["All others", "iCUE LINK LCD", "XC7 RGB Elite LCD"]);
    assert_eq!(screen.get_note(), "With settings of their own: XC7 RGB Elite LCD.");
    screen.invoke_choose_target(BLOCK_SCREEN.into());
    assert_eq!((chosen(&screen.get_faces()).as_deref(), screen.get_can_follow()), (Some("Clock"), true));
    // Changing the other one gives it settings of its own, and all others stay as they are.
    screen.invoke_choose_target(HUB_SCREEN.into());
    assert_eq!((chosen(&screen.get_faces()).as_deref(), screen.get_can_follow()), (Some("One reading"), false));
    screen.invoke_choose_face("dual".into());
    let config = s.service.config();
    assert_eq!((config.screens[HUB_SCREEN].face, config.screen.face), (ScreenFace::Dual, ScreenFace::Gauge));
    assert!(
        s.service.take_asked().iter().any(|r| matches!(r, Request::SetScreenOf { device_id, config: Some(_) } if device_id == HUB_SCREEN))
    );
    assert_eq!(names(&screen.get_targets())[0], "All others");
    let coolants: Vec<_> = names(&screen.get_first()).into_iter().filter(|name| name.contains("oolant")).collect();
    assert_eq!(coolants, ["Coolant", "iCUE LINK System Hub: Coolant", "XC7 RGB Elite LCD: Coolant"], "a screen has none of its own");
    screen.invoke_follow_others();
    assert!(!s.service.config().screens.contains_key(HUB_SCREEN));
    screen.invoke_undo();
    assert!(s.service.config().screens.contains_key(HUB_SCREEN));
}

#[test]
fn with_one_screen_there_is_nothing_to_choose_and_its_own_settings_count() {
    let s = scene(Case::Normal);
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    assert!(!screen.get_is_many());
    // From a time when there were two.
    let id = s.service.state().devices.iter().find(|d| d.kind == DeviceKind::Screen).expect("the demo has one").id.clone();
    s.service.set_config(|c| {
        let own = nocue_core::config::ScreenConfig { face: ScreenFace::Clock, ..c.screen.clone() };
        c.screens.insert(id.clone(), own);
    });
    s.pass(1);
    assert_eq!(chosen(&screen.get_faces()).as_deref(), Some("Clock"));
    screen.invoke_choose_face("dual".into());
    assert_eq!(s.service.config().screens[&id].face, ScreenFace::Dual);
}

/// Nobody can make them here yet, but the settings may hold one, and nothing on this page may damage it.
#[test]
fn a_design_and_a_slide_show_survive_this_page() {
    use nocue_core::{
        config::{ScreenConfig, Slide},
        screen::{Design, Element},
    };
    let s = scene(Case::Normal);
    s.open(Page::Screen);
    let screen = s.data::<ScreenData>();
    assert_eq!(names(&screen.get_faces()), ["One reading", "Two readings", "Clock", "Picture"]);
    let slide = Slide { seconds: 7, screen: ScreenConfig { face: ScreenFace::Clock, ..Default::default() } };
    let design = Design { name: "Mine".into(), elements: vec![Element::default()], ..Default::default() };
    s.service.set_config(|c| {
        c.screen.face = ScreenFace::Design;
        c.screen.design = design.clone();
        c.screen.slides = vec![slide.clone()];
    });
    s.pass(1);
    assert_eq!(chosen(&screen.get_faces()).as_deref(), Some("Own design"));
    assert!(screen.get_preview_text().contains("Mine"), "{}", screen.get_preview_text());
    screen.invoke_set_brightness(40);
    s.wait(300);
    screen.invoke_choose_face("gauge".into());
    let config = s.service.config().screen.clone();
    assert_eq!((config.face, config.brightness, &config.design, &config.slides), (ScreenFace::Gauge, 40, &design, &vec![slide]));
    // Both can still be chosen again.
    for (id, face) in [("slides", ScreenFace::Slides), ("design", ScreenFace::Design)] {
        screen.invoke_choose_face(id.into());
        assert_eq!(s.service.config().screen.face, face);
    }
}

// Devices

fn devices(s: &Scene) -> Vec<DeviceRow> {
    s.data::<DevicesData>().get_devices().iter().collect()
}

fn option(s: &Scene, id: &str) -> OptionRow {
    s.data::<DevicesData>().get_options().iter().find(|o| o.id == id).unwrap_or_else(|| panic!("there is no option {id}"))
}

fn open(s: &Scene, id: &str) {
    s.data::<DevicesData>().invoke_open(id.into());
    s.catch_up();
}

fn stored(s: &Scene, device: &str) -> DeviceConfig {
    s.service.config().devices.get(device).cloned().unwrap_or_default()
}

#[test]
fn every_device_is_there_with_the_one_thing_worth_knowing() {
    let s = on(Case::Troubles, Page::Devices);
    let all = devices(&s);
    let names: Vec<_> = all.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names[..3], ["iCUE LINK System Hub", "iCUE LINK LCD", "Case fans"]);
    assert_eq!((all.len(), on_stage(&s).len()), (10, 10), "each has a place on the shelf");
    let by_name = |name: &str| all.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("no {name}"));
    assert!(by_name("iCUE LINK System Hub").detail.starts_with("Coolant: 3"), "{}", by_name("iCUE LINK System Hub").detail);
    assert_eq!(by_name("iCUE LINK LCD").detail, "On iCUE LINK System Hub");
    assert!(by_name("HX1000i").detail.ends_with(" W output"));
    let fans = by_name("Case fans");
    assert!(fans.detail == "Fan 5 isn't turning" && fans.needs_attention && fans.spoken.contains("firmware 0.9.212"), "{fans:?}");
    let drawn: Vec<_> = all.iter().filter(|d| !d.has_picture).map(|d| d.name.as_str()).collect();
    assert_eq!(drawn, ["HX1000i", "Dark Core RGB PRO", "Virtuoso RGB Wireless XT"], "these have a symbol instead");
    let headset = by_name("Virtuoso RGB Wireless XT");
    assert!(headset.needs_attention && headset.detail.starts_with("Not found. It's switched off"), "{}", headset.detail);
    let mouse = by_name("Dark Core RGB PRO");
    assert_eq!((mouse.battery.as_str(), mouse.battery_level, mouse.is_nearly_empty), ("9%", 1, true));
    assert!(mouse.spoken.contains("battery 9%"));
}

#[test]
fn what_nocue_cannot_control_yet_is_named_at_the_end() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    assert_eq!(data.get_strangers(), "noCUE has also found this, but can't control it yet: MM700 RGB.");
    assert_eq!(data.get_nothing(), "");
    s.scroll_to_end();
    find(&s, Role::Label, "noCUE has also found this");
    let small = std::thread::spawn(|| {
        let s = scene(Case::Normal);
        s.open(Page::Devices);
        s.data::<DevicesData>().get_strangers().to_string()
    });
    assert_eq!(small.join().expect("it starts"), "");
}

#[test]
fn the_page_of_a_device_says_everything_about_it() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, POWER);
    assert!(data.get_is_open() && data.get_is_untested());
    assert_eq!((data.get_name().as_str(), data.get_facts().as_str()), ("HX1000i", "Power supply  ·  Connected"));
    let readings: Vec<_> = data.get_readings().iter().map(|r| r.spoken.to_string()).collect();
    assert!(readings.contains(&"Fan speed: 0 RPM".into()) && readings.contains(&"VRM temperature: 46 °C".into()), "{readings:?}");
    assert_eq!((readings.len(), data.get_rails().row_count(), data.get_options().row_count()), (5, 3, 1));
    let supply = data.get_supply();
    let output = s.service.state().values[&format!("{POWER}/power.out")];
    assert_eq!(supply.rating, "1,000 W");
    assert_eq!(supply.load, format!("{:.0}%", output / 10.0));
    assert!(supply.estimates.contains("at the wall") && supply.estimates.contains("92% efficiency"));
    let five = data.get_rails().row_data(1).unwrap();
    assert_eq!(
        (five.name.as_str(), five.voltage.as_str(), five.current.as_str(), five.power.as_str()),
        ("+5 V", "5.02 V", "4.0 A", "20 W")
    );
    open(&s, HUB_SCREEN);
    assert!(data.get_supply().output.is_empty() && data.get_rails().row_count() == 0);
    assert_eq!(data.get_facts(), "Screen  ·  Firmware 1.3.0  ·  Connected through iCUE LINK System Hub");
    assert!(data.get_has_screen() && !data.get_is_untested() && !data.get_has_cooling() && !data.get_has_control());
    data.invoke_open_screen();
    assert_eq!(
        (s.data::<ShellData>().get_page(), chosen(&s.data::<ScreenData>().get_targets())),
        (Page::Screen, Some("iCUE LINK LCD".into()))
    );
    s.open(Page::Devices);
    open(&s, HUB);
    assert!(data.get_has_cooling() && data.get_has_lights() && data.get_has_control());
    let parts: Vec<_> = data.get_parts().iter().map(|p| (p.name.to_string(), p.can_flash)).collect();
    let (pump, pool) = (("H150i".to_string(), true), ("XD5 RGB ELITE".to_string(), true));
    assert_eq!((parts.len(), &parts[0], &parts[10]), (11, &pump, &pool), "a fan and its lights are one");
    let fan = data.get_parts().row_data(3).expect("the third fan");
    assert!(
        fan.name == "QX RGB 3" && fan.detail.contains("RPM") && fan.detail.contains("°C") && fan.detail.ends_with("34 lights"),
        "{fan:?}"
    );
    let readings: Vec<_> = data.get_readings().iter().map(|r| r.name.to_string()).collect();
    assert_eq!(readings, ["Coolant"], "the rest stands next to the fans");
    data.invoke_open_lighting();
    assert_eq!(chosen(&s.data::<LightingData>().get_devices()).as_deref(), Some("iCUE LINK System Hub"));
    s.open(Page::Devices);
    data.invoke_back();
    s.catch_up();
    assert!(!data.get_is_open() && data.get_last() == HUB);
}

#[test]
fn a_device_can_be_opened_and_left_with_the_keyboard() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    tab_to(&s, Role::Button, "iCUE LINK LCD");
    press(&s, "enter");
    assert_eq!((data.get_is_open(), data.get_name().as_str()), (true, "iCUE LINK LCD"));
    // The focus is on the way back, and after that where it was before.
    press(&s, "space");
    assert!(!data.get_is_open());
    press(&s, "enter");
    assert_eq!((data.get_is_open(), data.get_name().as_str()), (true, "iCUE LINK LCD"));
    press(&s, "escape");
    assert!(!data.get_is_open());
    assert_eq!(s.data::<ShellData>().get_page(), Page::Devices);
}

#[test]
fn the_pairing_guide_is_reachable_with_the_keyboard() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    tab_to(&s, Role::Button, "Pairing guide");
    press(&s, "enter");
    assert!(data.get_pairing());
    press(&s, "escape");
    assert!(!data.get_pairing());
    assert_eq!(s.data::<ShellData>().get_page(), Page::Devices);
}

#[test]
fn shortcuts_stay_on_the_selected_button_and_can_be_removed() {
    let s = on(Case::Normal, Page::Devices);
    let (data, question) = (s.data::<DevicesData>(), s.data::<QuestionData>());
    open(&s, KEYBOARD);
    assert!(data.get_can_assign());
    data.invoke_assign("custom".into());
    question.invoke_entry_edited("Ctrl+Ctrl".into());
    assert!(!question.get_can_accept());
    question.invoke_entry_edited("Ctrl+C, 200ms, Ctrl+V".into());
    assert!(question.get_can_accept());
    question.invoke_accepted();
    s.catch_up();
    assert_eq!(data.get_key_detail(), "Ctrl+C, 200ms, Ctrl+V");
    data.invoke_select_key("play".into());
    s.catch_up();
    assert_eq!(chosen(&data.get_assignments()).as_deref(), Some("Original action"));
    data.invoke_assign("next".into());
    s.catch_up();
    assert_eq!(chosen(&data.get_assignments()).as_deref(), Some("Next track"));
    data.invoke_select_key("mute".into());
    s.catch_up();
    assert_eq!(data.get_key_detail(), "Ctrl+C, 200ms, Ctrl+V");
    data.invoke_assign("usual".into());
    s.catch_up();
    assert_eq!(chosen(&data.get_assignments()).as_deref(), Some("Original action"));
    open(&s, HUB);
    assert_eq!(data.get_keys().items.row_count(), 0);
    assert!(!data.get_can_assign());
}

#[test]
fn a_power_supply_boost_requires_confirmation_of_the_same_live_offer() {
    use nocue_core::{
        ipc::ServiceEvent,
        option::{Choice, DeviceOption, OptionKind},
    };
    let s = on(Case::Normal, Page::Devices);
    open(&s, POWER);
    let (data, q) = (s.data::<DevicesData>(), s.data::<QuestionData>());
    let id = "psu.fanAction";
    let offer = |token: &str| {
        let mut state = (*s.service.state()).clone();
        let psu = state.devices.iter_mut().find(|d| d.id == POWER).unwrap();
        let choices = ["keep", token].map(|id| Choice { id: id.into(), name: id.into() });
        psu.options.push(DeviceOption {
            id: id.into(),
            group: "Power supply fan".into(),
            name: "Existing manual setting".into(),
            kind: OptionKind::Choice(choices.into()),
            usual: OptionValue::Choice("keep".into()),
            value: OptionValue::Choice("keep".into()),
            is_kept: false,
            reopens: false,
        });
        s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
    };
    offer("boost.first");
    data.invoke_choose(id.into(), "boost.first".into());
    assert!(q.get_open() && q.get_text().contains("higher speed"));
    q.invoke_refused();
    assert!(!stored(&s, POWER).options.contains_key(id));
    data.invoke_choose(id.into(), "boost.first".into());
    assert!(q.get_open());
    offer("boost.second");
    q.invoke_accepted();
    assert!(!stored(&s, POWER).options.contains_key(id));
    assert!(s.notice().contains("fan setting changed"));
    data.invoke_choose(id.into(), "boost.second".into());
    assert!(q.get_open());
    q.invoke_accepted();
    s.catch_up();
    assert_eq!(stored(&s, POWER).options.get(id), Some(&OptionValue::Choice("boost.second".into())));
}

#[test]
fn power_supply_curve_checks_points_previews_the_requested_duty_and_clears() {
    let s = on(Case::Normal, Page::Devices);
    open(&s, POWER);
    let (data, q) = (s.data::<DevicesData>(), s.data::<QuestionData>());
    let id = "psu.fanCurve";
    let key = format!("{POWER}/fan.curveDuty");
    let text = "30:40,45:65,60:100";
    data.invoke_edit_label(id.into(), option(&s, id).caption);
    assert!(q.get_open() && q.get_text().contains(text));
    for invalid in ["45:75,35:100", "45:75,55:90", "10:0,20:100"] {
        q.invoke_entry_edited(invalid.into());
        assert!(!q.get_can_accept());
    }
    q.invoke_entry_edited(text.into());
    assert!(q.get_can_accept());
    q.invoke_accepted();
    s.catch_up();
    s.pass(1);
    let settings = stored(&s, POWER);
    assert_eq!(settings.options[id], OptionValue::Choice(text.into()));
    assert!(!settings.options.contains_key("psu.fanAction"));
    assert_eq!(s.service.state().values[&key], 68.0);
    assert_eq!(s.service.state().values[&format!("{POWER}/fan.manual")], 0.0);
    data.invoke_edit_label(id.into(), option(&s, id).caption);
    q.invoke_entry_edited("".into());
    q.invoke_accepted();
    s.catch_up();
    s.pass(1);
    assert!(!stored(&s, POWER).options.contains_key(id));
    assert!(!s.service.state().values.contains_key(&key));
}

#[test]
fn a_device_and_its_fans_can_be_renamed() {
    let s = on(Case::Normal, Page::Devices);
    let (data, question) = (s.data::<DevicesData>(), s.data::<QuestionData>());
    open(&s, HUB);
    let rename = |to: &str| {
        question.invoke_entry_edited(to.into());
        question.invoke_accepted();
        s.catch_up();
    };
    data.invoke_rename();
    assert!(question.get_text().contains("iCUE LINK System Hub"), "{}", question.get_text());
    question.invoke_entry_edited("x".repeat(61));
    assert!(!question.get_can_accept());
    rename("  Radiators ");
    assert_eq!((data.get_name().as_str(), stored(&s, HUB).name.as_deref()), ("Radiators", Some("Radiators")));
    // A fan and the lights in it get the same name.
    data.invoke_rename_part(3);
    assert!(question.get_title().contains("QX RGB 3"));
    rename("Top left");
    assert_eq!(stored(&s, HUB).parts, [("chain-03".to_string(), "Top left".to_string())].into());
    s.open(Page::Cooling);
    assert!(rows(&s).iter().any(|r| r.name == "Top left") && rows(&s).iter().any(|r| r.name == "Radiators" && r.is_head));
    // Nothing is left behind of names that are taken back.
    s.open(Page::Devices);
    data.invoke_rename_part(3);
    rename("");
    data.invoke_rename();
    rename("");
    assert_eq!(stored(&s, HUB), DeviceConfig { control: Some(true), ..Default::default() });
    data.invoke_undo();
    assert_eq!(stored(&s, HUB).name.as_deref(), Some("Radiators"));
}

#[test]
fn case_lighting_follows_the_chosen_port_without_changing_the_fans() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, CASE);
    assert!(data.get_case_help().contains("1000D"));
    assert_eq!(data.get_case_options().row_count(), 1);
    assert_eq!(data.get_case_options().row_data(0).unwrap().id, "case.port");
    let front = || data.get_parts().iter().any(|p| p.name == "1000D front panel" && p.can_flash);
    assert!(front());
    let fans = s.service.config().cooling.clone();
    data.invoke_choose("case.port".into(), "none".into());
    s.pass(1);
    assert!(!front());
    data.invoke_choose("case.port".into(), "port1".into());
    s.pass(1);
    assert!(front());
    assert_eq!(stored(&s, CASE).options["case.port"], OptionValue::Choice("port1".into()));
    assert_eq!(s.service.config().cooling, fans);
    open(&s, KEYBOARD);
    assert!(data.get_case_help().is_empty() && data.get_case_options().row_count() == 0);
}

#[test]
fn options_are_drawn_from_what_the_driver_says() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, MOUSE);
    let groups: Vec<_> = data.get_options().iter().map(|o| o.group.to_string()).filter(|g| !g.is_empty()).collect();
    assert_eq!(groups, ["Sensitivity", "Movement", "Battery"]);
    let looks: Vec<_> = ["dpi1", "dpi1.color", "snap", "lift"].map(|id| option(&s, id).look).into();
    assert_eq!(looks, [OptionLook::Number, OptionLook::Shade, OptionLook::Toggle, OptionLook::List]);
    let dpi = option(&s, "dpi2");
    assert_eq!((dpi.number.value, dpi.number.step, dpi.number.unit.as_str()), (2400, 50, "DPI"));
    assert_eq!(
        (dpi.is_changed, dpi.usual.as_str(), dpi.note.as_str()),
        (true, "Back to 1,600 DPI", "Stays in the device, also without noCUE.")
    );
    assert!(!option(&s, "dpi1").is_changed);

    data.invoke_turn("snap".into(), true);
    data.invoke_choose("sleep".into(), "never".into());
    assert_eq!(stored(&s, MOUSE).options["snap"], OptionValue::Switch(true));
    assert_eq!(chosen(&option(&s, "sleep").choices).as_deref(), Some("Never"));
    // What a device can't do is never sent.
    data.invoke_choose("sleep".into(), "a century".into());
    assert_eq!(stored(&s, MOUSE).options["sleep"], OptionValue::Choice("never".into()));
    data.invoke_choose_color("dpi1.color".into());
    assert!(option(&s, "dpi1.color").is_picking);
    s.data::<ColorData>().invoke_set_code("#010203".into());
    s.wait(300);
    assert_eq!(stored(&s, MOUSE).options["dpi1.color"], OptionValue::Color(nocue_core::color::Rgb::new(1, 2, 3)));
}

#[test]
fn one_click_goes_back_to_normal_and_shows_it_at_once() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, MOUSE);
    data.invoke_back_to_usual("dpi2".into());
    // The device still reports the old value until its next report.
    let dpi = option(&s, "dpi2");
    assert_eq!((dpi.number.value, dpi.is_changed), (1600, false));
    assert!(!s.service.config().devices.contains_key(MOUSE), "nothing is left behind");
    s.pass(2);
    assert_eq!(option(&s, "dpi2").number.value, 1600);
    data.invoke_undo();
    assert_eq!(option(&s, "dpi2").number.value, 2400);
}

/// The memory of a device wears out, so nothing is written to it while a slider is on its way.
#[test]
fn a_value_that_the_device_keeps_is_sent_once() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, MOUSE);
    s.service.take_asked();
    for step in 0..40 {
        data.invoke_set_number("dpi1".into(), 800 + step * 50, true);
        s.wait(40);
    }
    s.wait(3000);
    assert_eq!(option(&s, "dpi1").number.value, 2750, "it shows where the slider is");
    assert!(s.service.take_asked().is_empty(), "the mouse still holds it");
    data.invoke_let_go();
    let sent: Vec<_> = s.service.take_asked().into_iter().filter(|r| matches!(r, Request::SetDevice { .. })).collect();
    assert_eq!((sent.len(), &stored(&s, MOUSE).options["dpi1"]), (1, &OptionValue::Number(2750)));

    // From the keyboard there is no letting go: a moment of quiet does it.
    for step in 1..=5 {
        data.invoke_set_number("dpi1".into(), 2750 + step * 50, false);
        s.wait(200);
    }
    assert!(s.service.take_asked().is_empty());
    s.wait(700);
    assert_eq!((s.service.take_asked().len(), &stored(&s, MOUSE).options["dpi1"]), (1, &OptionValue::Number(3000)));
    // Nor is it lost when somebody goes elsewhere before that.
    data.invoke_set_number("dpi1".into(), 900, false);
    s.open(Page::Home);
    assert_eq!(stored(&s, MOUSE).options["dpi1"], OptionValue::Number(900));
}

#[test]
fn releasing_a_slider_after_reconnecting_cannot_write_to_device_memory() {
    let s = on(Case::Normal, Page::Devices);
    open(&s, MOUSE);
    let before = s.service.config();
    let data = s.data::<DevicesData>();
    data.invoke_set_number("dpi1".into(), 900, true);
    assert_eq!(option(&s, "dpi1").number.value, 900);
    s.service.connect(false);
    s.service.connect(true);
    s.ui.settle();
    data.invoke_let_go();
    s.wait(700);
    assert_eq!(s.service.config(), before);
    assert_eq!(option(&s, "dpi1").number.value, 800);
}

#[test]
fn an_option_that_restarts_the_device_waits_for_the_last_word_too() {
    let s = on(Case::Normal, Page::Devices);
    let data = s.data::<DevicesData>();
    open(&s, CASE);
    s.service.take_asked();
    let count = option(&s, "port1.count");
    assert!(count.note.contains("starts anew"), "{}", count.note);
    for value in [4, 5, 6] {
        data.invoke_set_number("port1.count".into(), value, true);
        s.wait(100);
    }
    assert!(s.service.take_asked().is_empty());
    // Closing the window loses nothing.
    s.ui.close_window();
    assert_eq!(stored(&s, CASE).options["port1.count"], OptionValue::Number(6));
}

#[test]
fn settings_of_a_device_that_is_gone_can_be_seen_and_forgotten() {
    let s = on(Case::Normal, Page::Devices);
    s.service.set_config(|c| {
        c.devices.insert("k95:OLD".into(), DeviceConfig { name: Some("Old keyboard".into()), ..Default::default() });
    });
    s.pass(1);
    let row = devices(&s).into_iter().find(|d| d.is_absent).expect("it is in the list");
    assert_eq!(row.name, "Old keyboard");
    open(&s, "k95:OLD");
    let data = s.data::<DevicesData>();
    assert!(data.get_is_absent() && data.get_options().row_count() == 0);
    data.invoke_forget();
    s.catch_up();
    assert!(!data.get_is_open() && devices(&s).iter().all(|d| !d.is_absent));
    assert!(!s.service.config().devices.contains_key("k95:OLD"));
}

/// The service sends nothing by the id of a cooler as long as there is only one.
#[test]
fn the_only_cooler_shows_what_it_measures_too() {
    let s = scene(Case::Normal);
    s.open(Page::Devices);
    open(&s, COOLER);
    let data = s.data::<DevicesData>();
    let readings: Vec<_> = data.get_readings().iter().map(|r| r.name.to_string()).collect();
    assert_eq!(readings, ["Coolant", "External probe"]);
    let fan = data.get_parts().row_data(1).expect("the first fan");
    assert!(fan.name == "Fan 1" && fan.detail.contains(" RPM · 8 lights"), "{fan:?}");
}

#[test]
fn with_the_devices_of_a_small_pc_the_list_is_short() {
    let s = scene(Case::SmallCooler);
    s.open(Page::Devices);
    let rows: Vec<_> = devices(&s).iter().map(|d| (d.name.to_string(), d.needs_attention)).collect();
    assert_eq!(rows[0], ("H100i ELITE CAPELLIX".into(), false));
    assert_eq!(rows.iter().filter(|(_, needs_attention)| *needs_attention).count(), 2, "{rows:?}");
}

// Consent

#[test]
fn a_cooler_that_nobody_has_tried_is_asked_about_first() {
    let s = scene(Case::NewCooler);
    let home = s.data::<HomeData>();
    // There is nothing else to see, so the page leads with it.
    let card = home.get_status();
    assert_eq!((card.title.as_str(), card.mood), ("May noCUE control H150i ELITE LCD XT?", Mood::Notice));
    assert_eq!((home.get_others().row_count(), s.data::<ShellData>().get_attention_mood()), (0, Mood::Notice));
    assert_eq!((card.fix.as_str(), card.or.as_str()), ("Let noCUE control it", "Not now"));
    assert!(card.text.contains("Nobody has confirmed") && card.text.contains("hands it back"), "{}", card.text);
    assert!(s.data::<ShellData>().get_attention());

    // "Not now" is an answer as well, and says where it can be changed.
    find(&s, Role::Button, "Let noCUE control it");
    activate(&s, Role::Button, "Not now");
    assert_eq!(stored(&s, COOLER).control, Some(false));
    assert!(s.notice().contains("under Devices"), "{}", s.notice());
    s.pass(1);
    assert_eq!((home.get_status().title.as_str(), home.get_others().row_count()), ("noCUE leaves your cooler alone", 0));
    assert!(!s.data::<ShellData>().get_attention());
    home.invoke_fix_status(false);
    s.catch_up();
    let data = s.data::<DevicesData>();
    assert!(s.data::<ShellData>().get_page() == Page::Devices && data.get_is_open());
    assert_eq!((data.get_has_control(), data.get_is_controlled()), (true, false));
    data.invoke_permit(true);
    s.pass(1);
    s.open(Page::Home);
    assert_eq!((stored(&s, COOLER).control, home.get_status().title.as_str()), (Some(true), "Everything's fine"));
    assert_eq!(turning(&s), 7);
}

#[test]
fn a_second_cooler_can_be_allowed_on_its_own_page() {
    let s = on(Case::NewCooler, Page::Home);
    let home = s.data::<HomeData>();
    assert_eq!(home.get_status().title, "Everything's fine", "the other one is");
    assert!(home.get_others().row_data(0).is_some_and(|card| card.title.contains("H100i RGB PRO XT")));
    s.open(Page::Devices);
    let row = devices(&s).into_iter().find(|d| d.id == NEW).expect("it is in the list");
    assert!(row.needs_attention && row.detail.contains("Waits for you"), "{}", row.detail);
    open(&s, NEW);
    let data = s.data::<DevicesData>();
    assert_eq!((data.get_messages().row_count(), data.get_is_untested(), data.get_has_control()), (1, false, false));
    data.invoke_fix(0, false);
    s.pass(1);
    assert_eq!(stored(&s, NEW).control, Some(true));
    assert_eq!(
        (data.get_messages().row_count(), data.get_is_untested(), data.get_has_control(), data.get_is_controlled()),
        (0, true, true, true)
    );
}

#[test]
fn any_cooler_can_be_kept_from_nocue() {
    let s = scene(Case::Normal);
    s.open(Page::Devices);
    open(&s, COOLER);
    let data = s.data::<DevicesData>();
    assert!(data.get_has_control() && data.get_is_controlled() && !data.get_is_untested());
    data.invoke_permit(false);
    s.pass(1);
    assert_eq!((stored(&s, COOLER).control, data.get_is_controlled()), (Some(false), false));
    s.open(Page::Home);
    assert_eq!(turning(&s), 0);
    s.open(Page::Devices);
    data.invoke_permit(true);
    s.pass(1);
    s.open(Page::Home);
    assert_eq!(turning(&s), 7);
    s.open(Page::Devices);
    open(&s, MEMORY);
    assert!(!data.get_has_control(), "only coolers need to be asked about");
}

#[test]
fn nothing_about_devices_changes_while_the_service_is_away() {
    let s = on(Case::Normal, Page::Devices);
    open(&s, MOUSE);
    let before = s.service.config();
    s.service.connect(false);
    s.ui.settle();
    let data = s.data::<DevicesData>();
    data.invoke_turn("snap".into(), true);
    data.invoke_set_number("dpi1".into(), 5000, false);
    data.invoke_back_to_usual("dpi2".into());
    data.invoke_flash(0);
    s.pass(10);
    assert_eq!((data.get_name().as_str(), option(&s, "dpi2").number.value), ("Dark Core RGB PRO", 2400), "the page stays");
    s.service.connect(true);
    s.pass(3);
    assert_eq!(s.service.config(), before);
    assert_eq!(option(&s, "dpi1").number.value, 800);
}

/// Everything about a part of a device that has a profile of the user: only `OWN_PROFILE` is there.
#[test]
fn the_demo_uses_a_profile_that_can_be_changed() {
    let s = on(Case::Normal, Page::Cooling);
    assert_eq!(s.service.config().cooling.active_profile_id, OWN_PROFILE);
    assert!(!s.data::<CoolingData>().get_is_built_in());
    s.data::<CoolingData>().invoke_choose_part("*fans".into());
    assert!(names(&s.data::<CoolingData>().get_sensors()).contains(&"Own coolant".into()));
    assert_eq!(s.service.config().cooling.profiles[0].fans.sensor_id, ids::COOLANT);
}

// Sensors

/// On a PC with Linux and nothing from Corsair it used to say for ever that readings would come.
#[test]
fn nobody_waits_for_sensors_that_do_not_exist() {
    let s = on(Case::NoCooler, Page::Sensors);
    let data = s.data::<SensorsData>();
    s.act(|app| app.on_event(ServiceEvent::State(Arc::default())));
    let nothing = data.get_nothing();
    assert_eq!((data.get_left().row_count(), data.get_waiting()), (0, cfg!(windows)));
    assert!(nothing.starts_with(if cfg!(windows) { "Waiting for" } else { "No sensors found." }), "{nothing}");
}

/// Lights and screens are not read at all there, so a cable is not the reason.
#[test]
fn nobody_looks_for_a_loose_cable_when_nocue_only_reads() {
    let s = on(Case::NoCooler, Page::Lighting);
    s.act(|app| app.on_event(ServiceEvent::State(Arc::default())));
    let lights = s.data::<LightingData>().get_no_lights();
    s.open(Page::Screen);
    for text in [lights.to_string(), s.data::<ScreenData>().get_no_screen().to_string()] {
        assert!(text.starts_with("No ") && text.contains("found."), "{text}");
        assert_eq!((text.contains("USB cable"), text.contains("on Linux yet")), (cfg!(windows), cfg!(target_os = "linux")), "{text}");
    }
}

#[test]
fn every_sensor_is_listed_with_what_it_belongs_to() {
    let s = on(Case::Normal, Page::Sensors);
    let data = s.data::<SensorsData>();
    let groups: Vec<_> = data.get_left().iter().map(|g| (g.name.to_string(), g.rows.iter().collect::<Vec<_>>())).collect();
    assert_eq!(groups[..3].iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["This PC", "iCUE LINK System Hub", "Case fans"]);
    let of = |group: usize, name: &str| groups[group].1.iter().find(|row| row.name == name).unwrap_or_else(|| panic!("no {name}"));
    let cpu = of(0, "CPU temperature");
    assert!(cpu.value.ends_with(" °C") && !cpu.line.is_empty() && cpu.spoken.contains("Lowest"), "{cpu:?}");
    assert!(of(1, "Coolant").value.starts_with("34."), "{:?}", of(1, "Coolant"));
    // The same thing isn't there twice, by the name of the cooler and by a plain one.
    let coolants = groups.iter().flat_map(|(_, rows)| rows).filter(|row| row.name == "Coolant").count();
    assert_eq!(coolants, 2, "one of the hub and one of the block");
    assert_eq!((data.get_right().row_count(), data.get_nothing().as_str()), (0, ""));
    s.service.connect(false);
    s.pass(10);
    let cpu = data.get_left().row_data(0).and_then(|g| g.rows.row_data(0)).expect("it stays there");
    assert_eq!((cpu.name.as_str(), cpu.value.as_str()), ("CPU temperature", "–"));
}
