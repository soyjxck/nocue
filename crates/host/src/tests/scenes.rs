// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes that come and go. The rig's clock starts at noon.
use super::{
    api::{ID, Store},
    workers::Hand,
    *,
};
use crate::api::Api;
use nocue_core::{
    ipc::*,
    option::{DeviceOption, OptionKind, OptionValue},
    scene::{Chosen, Cue, Scene},
    state::DeviceState,
};

fn api(r: &Rig) -> (Api, Arc<Store>) {
    let store = Arc::<Store>::default();
    (Api { host: r.host.clone(), settings: store.clone(), media: store.clone(), memory: || true, firmware: None }, store)
}

/// Its lights are this bright, so that it can be told from the others.
fn scene(id: &str, brightness: u8, cues: Vec<Cue>) -> Scene {
    let lighting = LightingConfig { brightness, ..Default::default() };
    Scene { id: id.into(), lighting: Some(lighting), cues, ..Default::default() }
}

fn brightness(r: &Rig) -> u8 {
    lock(&r.hub.settings).config.lighting.brightness
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| id.to_string()).collect()
}

#[track_caller]
fn ok(api: &Api, request: Request) {
    let reply = api.handle(request, None).0;
    assert!(!matches!(reply, Response::Error(_)), "{reply:?}");
}

#[test]
fn a_program_in_front_brings_its_scene_up_and_nobody_elses_does() {
    let r = Rig::new();
    let (api, store) = api(&r);
    let quick = Scene { profile_id: Some("quick".into()), ..scene("game", 7, vec![Cue::Front("game.exe".into())]) };
    ok(&api, Request::SetScenes(vec![quick, scene("chat", 8, vec![])]));
    let (mine, other) = (Hand::of(7), Hand::of(8));
    api.cued(other.clone(), ids(&["chat"]));
    assert_eq!((brightness(&r), r.state().scenes.len()), (100, 0), "somebody else is signed in, but not in front of the PC");
    api.cued(mine.clone(), ids(&["game", "gone"]));
    assert_eq!((brightness(&r), &r.state().scenes), (7, &ids(&["game"])));
    assert_eq!(lock(&r.hub.settings).config.cooling.active_profile_id, "quick");
    // What the user has saved stays as it is, and that is what the app gets to see.
    assert_eq!((api.config().lighting.brightness, api.config().cooling.active_profile_id.as_str()), (100, "balanced"));
    api.cued(mine.clone(), ids(&["game", "chat"]));
    assert_eq!((brightness(&r), &r.state().scenes), (8, &ids(&["game", "chat"])));
    api.cued(mine.clone(), vec![]);
    assert_eq!((brightness(&r), r.state().scenes.len()), (100, 0));
    // The app ends, and nobody says so.
    api.cued(mine.clone(), ids(&["game"]));
    mine.1.store(false, SeqCst);
    r.host.refresh(&*store);
    assert_eq!((brightness(&r), r.state().scenes.len()), (100, 0));
}

#[test]
fn the_user_has_the_last_word_and_the_night_needs_nobody() {
    let r = Rig::new();
    let (api, store) = api(&r);
    let night = scene("night", 1, vec![Cue::Daily { from: 23 * 60, until: 7 * 60 }]);
    ok(&api, Request::SetScenes(vec![scene("game", 7, vec![]), night]));
    let hours = |n: u64| {
        r.clock.advance(n * 3_600_000);
        r.host.refresh(&*store);
        brightness(&r)
    };
    assert_eq!((hours(0), hours(10), hours(1), hours(8)), (100, 100, 1, 100), "at noon, ten, eleven and seven");
    ok(&api, Request::ChooseScene(Some("game".into())));
    assert_eq!((brightness(&r), hours(12), hours(5)), (7, 7, 1), "the night lies on top of what the user has chosen in the morning");
    let app = Hand::of(7);
    api.cued(app.clone(), ids(&["game"]));
    ok(&api, Request::ChooseScene(None));
    // Everything that was on is over, however often the app says the same.
    api.cued(app.clone(), ids(&["game"]));
    assert_eq!((brightness(&r), hours(1)), (100, 100));
    // A new app is no reason to begin again, and to have been away is one.
    app.1.store(false, SeqCst);
    let app = Hand::of(7);
    api.cued(app.clone(), ids(&["game"]));
    assert_eq!(brightness(&r), 100);
    api.cued(app.clone(), vec![]);
    r.clock.advance(1);
    api.cued(app, ids(&["game"]));
    assert_eq!(brightness(&r), 7);
    let gone = api.handle(Request::ChooseScene(Some("gone".into())), None).0;
    assert!(matches!(gone, Response::Error(_)) && api.config().scene.id.is_none(), "{gone:?}");
}

#[test]
fn a_scene_never_touches_what_a_device_keeps() {
    let r = Rig::new();
    let (api, _) = api(&r);
    let option = |id: &str, is_kept, reopens| DeviceOption {
        id: id.into(),
        name: id.into(),
        group: String::new(),
        kind: OptionKind::Number { min: 0, max: 9, step: 1, unit: String::new() },
        value: OptionValue::Number(1),
        usual: OptionValue::Number(1),
        is_kept,
        reopens,
    };
    let number = |id: &str, n| (id.to_owned(), OptionValue::Number(n));
    let all: Options = [number("dpi", 5), number("sleep", 5), number("fans", 5), number("unknown", 5)].into();
    ok(&api, Request::SetScenes(vec![Scene { id: "game".into(), options: [("mouse".into(), all)].into(), ..Default::default() }]));
    let usual = DeviceConfig { options: [number("dpi", 2), number("sleep", 2)].into(), ..Default::default() };
    ok(&api, Request::SetDevice { device_id: "mouse".into(), config: Some(usual.clone()) });
    let options = || lock(&r.hub.settings).config.devices.get("mouse").map(|d| d.options.clone()).unwrap_or_default();
    let app = Hand::of(7);
    api.cued(app.clone(), ids(&["game"]));
    assert_eq!(options(), usual.options, "it is not there yet, so nobody knows what it keeps");
    let device = r.hub.missing(DeviceKind::Mouse, "mouse", "Mouse");
    let device =
        DeviceState { options: vec![option("dpi", false, false), option("sleep", true, false), option("fans", false, true)], ..device };
    lock(&r.hub.lamps).insert("mouse".into(), device);
    api.cued(app.clone(), ids(&["game"]));
    assert_eq!(options(), [number("dpi", 5), number("sleep", 2)].into());
    api.cued(app, vec![]);
    assert_eq!(options(), usual.options);
}

#[test]
fn pictures_of_scenes_are_pictures_like_all_others() {
    let r = Rig::new();
    let (api, _) = api(&r);
    let screen = |id: &str| ScreenConfig { face: ScreenFace::Image, media_id: Some(id.into()), ..Default::default() };
    for bad in [
        Scene { screen: Some(screen("../x")), ..Default::default() },
        Scene { screens: [("lcd".into(), screen("../x"))].into(), ..Default::default() },
    ] {
        assert!(matches!(api.handle(Request::SetScenes(vec![Scene::default(), bad.clone()]), None).0, Response::Error(_)));
        let backup = NoCueConfig { scenes: vec![bad], ..Default::default() };
        assert!(matches!(api.handle(Request::Restore(backup), None).0, Response::Error(_)));
    }
    let both = Scene { screen: Some(screen(ID)), screens: [("lcd".into(), screen(ID))].into(), ..Default::default() };
    ok(&api, Request::SetScenes(vec![both]));
    ok(&api, Request::DeleteMedia { id: ID.into() });
    let config = api.config();
    let [scene] = &config.scenes[..] else { panic!("{config:?}") };
    assert!(scene.screen.iter().chain(scene.screens.values()).all(|screen| screen.media_id.is_none()), "{scene:?}");
}

/// A file can come from another PC, or from somebody else.
#[test]
fn a_backup_never_lets_nocue_control_a_cooler() {
    let r = Rig::new();
    let (api, _) = api(&r);
    let device = |control| DeviceConfig { control, name: Some("Named".into()), ..Default::default() };
    let devices = |list: &[(&str, Option<bool>)]| list.iter().map(|&(id, control)| (id.to_owned(), device(control))).collect();
    let answers = |config: &NoCueConfig| {
        config.devices.iter().filter_map(|(id, device)| Some((id.clone(), device.control?))).collect::<BTreeMap<_, _>>()
    };
    let now: BTreeMap<String, DeviceConfig> =
        devices(&[("yes", Some(true)), ("no", Some(false)), ("left out", Some(true)), ("open", None)]);
    for (id, config) in now {
        ok(&api, Request::SetDevice { device_id: id, config: Some(config) });
    }
    let backup = NoCueConfig {
        devices: devices(&[("yes", Some(false)), ("no", Some(true)), ("open", Some(true)), ("new", Some(true)), ("refused", Some(false))]),
        lighting: LightingConfig { brightness: 3, ..Default::default() },
        cooling: CoolingConfig { active_profile_id: "max".into(), ..Default::default() },
        scenes: vec![scene("game", 7, vec![])],
        scene: Chosen { id: Some("game".into()), at: 5 },
        ..Default::default()
    };
    ok(&api, Request::Restore(backup.clone()));
    let config = api.config();
    let expected = [("yes", true), ("no", false), ("left out", true), ("refused", false)].map(|(id, may)| (id.to_owned(), may));
    assert_eq!(answers(&config), expected.into());
    assert_eq!(config.devices["new"].name.as_deref(), Some("Named"));
    assert_eq!(
        (&config.lighting, &config.cooling, &config.scenes, &config.scene),
        (&backup.lighting, &backup.cooling, &backup.scenes, &backup.scene)
    );
    assert_eq!(brightness(&r), 7);
}
