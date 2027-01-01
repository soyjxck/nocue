// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes: switching them, making them, and above all that nobody changes one of them for what is usual, or the other way round.

use i_slint_backend_testing::AccessibleRole;
use nocue_core::{config::EffectKind, scene::Cue};
use nocue_window::{CoolingData, HomeData, LightingData, Page, QuestionData, SceneData, SceneRow, ScreenData, ShellData, WhoseData};
use slint::Model;

use super::{
    scene,
    window::{find, press},
};
use crate::{
    demo::{data, render::Scene, service::Case},
    tray::describe,
};

/// With "Night" (its own lights, screen and profile), "Game" (its own profile) and "Film" (no lights).
fn on(page: Page) -> Scene {
    let s = scene(Case::Normal);
    s.service.set_config(|c| c.scenes = data::scenes());
    s.open(page);
    s.service.take_asked();
    s
}

fn rows(s: &Scene) -> Vec<SceneRow> {
    s.data::<SceneData>().get_scenes().iter().collect()
}

fn choose(s: &Scene, id: &str) {
    s.data::<SceneData>().invoke_choose(id.into());
    s.pass(1);
}

#[test]
fn one_click_switches_and_says_why() {
    let s = on(Page::Scenes);
    let data = s.data::<SceneData>();
    assert_eq!(rows(&s).iter().map(|r| r.name.to_string()).collect::<Vec<_>>(), ["As usual", "Night", "Game", "Film"]);
    assert!(rows(&s)[0].is_on && data.get_why().is_empty());
    assert_eq!(rows(&s)[1].what, "Cooling Quiet, its own lights and its own pump screen");
    assert_eq!(rows(&s)[1].when, "Every day from 22:00 to 07:00");
    let night = find(&s, AccessibleRole::RadioButton, "Night");
    night.invoke_accessible_default_action();
    s.pass(1);
    assert_eq!(s.service.config().scene.id.as_deref(), Some("night"));
    assert_eq!(rows(&s).iter().map(|r| r.is_on).collect::<Vec<_>>(), [false, true, false, false]);
    assert_eq!((data.get_why().as_str(), night.accessible_checked()), ("Night: on, because you chose it", Some(true)));

    // The home page shows and changes what decides now, and says so.
    s.open(Page::Home);
    let home = s.data::<HomeData>();
    let chosen = || home.get_profiles().items.row_data(home.get_profiles().current as usize).map(|p| p.name.to_string());
    assert_eq!((home.get_profile_of().as_str(), chosen().as_deref()), ("Night", Some("Quiet")));
    home.invoke_choose_profile("max".into());
    s.pass(1);
    let config = s.service.config();
    assert_eq!((config.cooling.active_profile_id.as_str(), config.scenes[0].profile_id.as_deref()), ("balanced", Some("max")));
    let tray = s.ui.with(|app| describe(&app.core));
    assert!(tray.tip.contains("Scene Night") && tray.active == "max" && tray.scene == "night" && tray.scenes.len() == 3, "{tray:?}");

    // And back again.
    choose(&s, "");
    assert_eq!((s.service.config().scene.id.clone(), home.get_profile_of().as_str(), chosen().as_deref()), (None, "", Some("Balanced")));
}

#[test]
fn a_page_says_whose_settings_it_changes() {
    let s = on(Page::Lighting);
    let (whose, lighting) = (s.data::<WhoseData>(), s.data::<LightingData>());
    assert!(whose.get_is_needed() && !whose.get_is_scene());
    assert_eq!(whose.get_text(), "These are the usual lights, for whenever no scene says otherwise.");
    choose(&s, "night");
    assert_eq!((whose.get_is_scene(), whose.get_name().as_str(), whose.get_can_follow()), (true, "Night", true));
    let usual = s.service.config().lighting.clone();
    lighting.invoke_choose_effect(EffectKind::Spinner.name().into());
    let config = s.service.config();
    assert_eq!(config.scenes[0].lighting.as_ref().map(|l| l.effect.kind), Some(EffectKind::Spinner));
    assert_eq!(config.lighting, usual, "what is usual stays as it is");

    // What is usual instead, which can't be seen now.
    find(&s, AccessibleRole::Button, "Change what is usual").invoke_accessible_default_action();
    s.catch_up();
    assert!(!whose.get_is_scene() && whose.get_text().contains("Night is on and has its own"), "{}", whose.get_text());
    lighting.invoke_choose_effect(EffectKind::Strobe.name().into());
    let config = s.service.config();
    assert_eq!(config.lighting.effect.kind, EffectKind::Strobe);
    assert_eq!(config.scenes[0].lighting.as_ref().map(|l| l.effect.kind), Some(EffectKind::Spinner));

    // The scene goes back to what is usual.
    whose.invoke_choose("night".into());
    whose.invoke_follow();
    s.catch_up();
    assert_eq!(s.service.config().scenes[0].lighting, None);
    assert!(whose.get_is_scene() && !whose.get_can_follow() && whose.get_text().contains("it gets its own"), "{}", whose.get_text());
    // Somebody who comes back later finds what decides then.
    s.open(Page::Settings);
    assert!(!whose.get_is_needed());
    s.open(Page::Lighting);
    assert!(!whose.get_is_scene(), "nothing of the scene is left for the lights");
}

#[test]
fn nobody_without_scenes_hears_of_them() {
    let s = scene(Case::Normal);
    assert!(!s.data::<SceneData>().get_has_any());
    for page in [Page::Lighting, Page::Screen, Page::Cooling] {
        s.open(page);
        assert!(!s.data::<WhoseData>().get_is_needed(), "{page:?}");
    }
}

#[test]
fn a_scene_is_made_filled_and_deleted() {
    let s = scene(Case::Normal);
    s.open(Page::Scenes);
    let (data, question) = (s.data::<SceneData>(), s.data::<QuestionData>());
    data.invoke_new();
    assert_eq!(question.get_entry(), "My scene");
    question.invoke_entry_edited("Evening".into());
    question.invoke_accepted();
    s.catch_up();
    let stored = || s.service.config().scenes.clone();
    assert_eq!((stored().len(), data.get_is_open(), data.get_name().as_str()), (1, true, "Evening"));
    assert_eq!((data.get_when().as_str(), data.get_order().as_str()), ("Only when you choose it", ""));

    data.invoke_choose_profile("quiet".into());
    data.invoke_add_time();
    data.invoke_set_from(0, 21 * 60 + 5);
    s.wait(300);
    data.invoke_add_program();
    question.invoke_entry_edited("game".into());
    question.invoke_accepted();
    data.invoke_set_front(1, false);
    s.wait(300);
    assert_eq!(stored()[0].cues, [Cue::Daily { from: 21 * 60 + 5, until: 7 * 60 }, Cue::Running("game.exe".into())]);
    assert_eq!(stored()[0].profile_id.as_deref(), Some("quiet"));
    data.invoke_remove_cue(1);
    assert_eq!(stored()[0].cues.len(), 1);

    // Its lights are set where all lights are set, and it stays the one in question on the way to the screen.
    data.invoke_edit(Page::Lighting);
    s.catch_up();
    let whose = s.data::<WhoseData>();
    assert_eq!((s.data::<ShellData>().get_page(), whose.get_name().as_str()), (Page::Lighting, "Evening"));
    s.data::<LightingData>().invoke_set_on(false);
    s.open(Page::Screen);
    assert_eq!(whose.get_name(), "Evening");
    s.data::<ScreenData>().invoke_choose_face("clock".into());
    s.wait(300);
    let evening = &stored()[0];
    assert!(evening.lighting.as_ref().is_some_and(|l| !l.enabled) && evening.screen.is_some(), "{evening:?}");
    assert!(s.service.config().lighting.enabled);

    s.open(Page::Scenes);
    assert_eq!((data.get_lights().as_str(), data.get_screen().as_str()), ("Off", "Its own"));
    data.invoke_copy();
    s.catch_up();
    assert_eq!((stored().len(), data.get_name().as_str(), stored()[1].cues.len()), (2, "Evening copy", 0));
    assert_eq!(data.get_order(), "When several are on, this one wins over Evening.");
    data.invoke_move_by(-1);
    s.catch_up();
    assert_eq!(stored()[0].name, "Evening copy");
    data.invoke_delete();
    question.invoke_accepted();
    s.catch_up();
    assert_eq!((stored().len(), data.get_is_open()), (1, false));
    data.invoke_undo();
    s.catch_up();
    assert_eq!(stored().len(), 2);
}

#[test]
fn a_new_profile_goes_to_the_scene_that_is_on() {
    let s = on(Page::Cooling);
    choose(&s, "game");
    let (cooling, question) = (s.data::<CoolingData>(), s.data::<QuestionData>());
    assert_eq!(cooling.get_name(), "Performance");
    cooling.invoke_new();
    question.invoke_entry_edited("Loud".into());
    question.invoke_accepted();
    s.pass(1);
    let config = s.service.config();
    let id = config.cooling.profiles.iter().find(|p| p.name == "Loud").map(|p| p.id.clone());
    assert_eq!((config.scenes[1].profile_id.clone(), config.cooling.active_profile_id.as_str()), (id, "balanced"));
    assert_eq!(cooling.get_name(), "Loud");
    cooling.invoke_delete();
    question.invoke_accepted();
    s.pass(1);
    assert_eq!((s.service.config().scenes[1].profile_id.clone(), cooling.get_name().as_str()), (None, "Balanced"));
}

#[test]
fn scenes_offer_only_reversible_live_settings_and_leave_the_usual_values_alone() {
    use crate::demo::{
        full::{HEADSET, MOUSE},
        service::Pc,
    };
    use nocue_core::option::OptionValue::{Choice, Number, Switch};

    let s = super::scene_on(Pc::Full, Case::Normal, std::sync::Arc::default());
    s.service.set_config(|c| c.scenes = data::scenes());
    s.open(Page::Scenes);
    let usual = s.service.config().devices.clone();
    let data = s.data::<SceneData>();
    data.invoke_open("game".into());
    s.catch_up();
    let offer = |id: &str| data.get_available_options().items.iter().any(|entry| entry.id == id);
    let snap = format!("{MOUSE}/snap");
    let lift = format!("{MOUSE}/lift");
    let sidetone = format!("{HEADSET}/sidetone");
    let kept = format!("{MOUSE}/dpi1");
    assert!(offer(&snap) && offer(&lift) && offer(&sidetone));
    assert!(!offer(&kept));
    data.invoke_add_option(kept.into());
    data.invoke_add_option(snap.as_str().into());
    data.invoke_option_switch(snap.as_str().into(), true);
    data.invoke_add_option(lift.as_str().into());
    data.invoke_option_choice(lift.as_str().into(), "high".into());
    data.invoke_option_choice(lift.as_str().into(), "unknown".into());
    data.invoke_add_option(sidetone.as_str().into());
    data.invoke_option_number(sidetone.as_str().into(), 40);
    data.invoke_option_number(sidetone.as_str().into(), 101);
    s.wait(300);
    assert!(!offer(&snap));
    assert_eq!(data.get_settings().row_count(), 3);
    let config = s.service.config();
    assert_eq!(config.devices, usual);
    assert_eq!(config.scenes[1].options[MOUSE], [("snap".into(), Switch(true)), ("lift".into(), Choice("high".into()))].into());
    assert_eq!(config.scenes[1].options[HEADSET]["sidetone"], Number(40));
    let live_snap = || {
        let state = s.service.state();
        let mouse = state.devices.iter().find(|device| device.id == MOUSE).unwrap();
        mouse.options.iter().find(|option| option.id == "snap").unwrap().value.clone()
    };
    assert_eq!(live_snap(), Switch(false));
    choose(&s, "game");
    assert_eq!(live_snap(), Switch(true));
    choose(&s, "");
    assert_eq!(live_snap(), Switch(false));
    data.invoke_remove_option(sidetone.into());
    s.wait(300);
    assert!(!s.service.config().scenes[1].options.contains_key(HEADSET));
    data.invoke_forget_options();
    s.wait(300);
    assert!(s.service.config().scenes[1].options.is_empty());
    assert!(offer(&snap));
}

#[test]
fn the_editor_combines_weekdays_alerts_and_live_sensor_thresholds() {
    let s = on(Page::Scenes);
    let data = s.data::<SceneData>();
    data.invoke_open("night".into());
    s.catch_up();
    data.invoke_toggle_day(0, 1);
    data.invoke_toggle_day(0, 64);
    data.invoke_set_from(0, 21 * 60);
    data.invoke_add_sensor();
    data.invoke_choose_sensor(1, "cpu.load".into());
    data.invoke_set_above(1, false);
    data.invoke_set_threshold(1, 30, false);
    data.invoke_set_threshold(1, 4, true);
    data.invoke_add_alert();
    data.invoke_set_critical(2, true);
    data.invoke_require_matches(true);
    s.wait(300);
    assert!(data.get_require_all());
    let config = s.service.config();
    let night = &config.scenes[0];
    assert!(night.require_all);
    assert_eq!(
        night.cues,
        [
            Cue::Weekly { from: 21 * 60, until: 7 * 60, days: 62 },
            Cue::Sensor { id: "cpu.load".into(), above: false, threshold: 30, margin: 4 },
            Cue::Alert { critical: true },
        ]
    );
    data.invoke_toggle_day(0, 1);
    data.invoke_toggle_day(0, 64);
    data.invoke_require_matches(false);
    s.wait(300);
    assert!(matches!(s.service.config().scenes[0].cues[0], Cue::Daily { from: 1260, .. }));
    assert!(!s.service.config().scenes[0].require_all);
}

#[test]
fn a_time_of_day_can_be_typed() {
    let s = on(Page::Scenes);
    s.data::<SceneData>().invoke_open("night".into());
    s.catch_up();
    let from = find(&s, AccessibleRole::Spinbox, "Begins at");
    assert_eq!(from.accessible_value().as_deref(), Some("22:00"));
    from.set_accessible_value("9.30 pm");
    s.wait(300);
    assert!(matches!(s.service.config().scenes[0].cues[0], Cue::Daily { from: 1290, .. }));
    assert_eq!(from.accessible_value().as_deref(), Some("21:30"));
    from.invoke_accessible_increment_action();
    s.wait(300);
    assert_eq!(from.accessible_value().as_deref(), Some("21:45"));
    press(&s, slint::platform::Key::Escape);
    assert!(!s.data::<SceneData>().get_is_open());
}
