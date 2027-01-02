// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use nocue_core::{
    config::{ChannelRule, ConfigRules, CoolingProfile, DeviceConfig, FanGroup, NoCueConfig, ScreenConfig, ScreenFace, Slide},
    ipc::Request,
    key::Press,
    limit::Stop,
    scene::{Chosen, Cue, Scene},
    screen::{Background, Design},
};
use nocue_engine::Rules;
use nocue_hands::{Bindings, Job};

use super::*;
use crate::{
    lock,
    tests::fake::{Rig, picture},
};

#[cfg(windows)]
const GAME: &str = r"C:\Games\game.exe";
#[cfg(target_os = "linux")]
const GAME: &str = "/games/game.exe";

const NONE: Parts =
    Parts { cooling: false, lighting: false, screens: false, devices: false, scenes: false, general: false, pictures: false, keys: false };

fn no_progress() -> impl FnMut(usize, usize) {
    |_, _| {}
}

/// One that shows this picture in all the ways there are.
fn screen(id: &str) -> ScreenConfig {
    let shown = |face, media_id: Option<&str>| ScreenConfig { face, media_id: media_id.map(Into::into), ..Default::default() };
    let design = Design { background: Background { media_id: Some(id.into()), ..Default::default() }, ..Default::default() };
    let slides = vec![Slide { screen: shown(ScreenFace::Image, Some(id)), ..Default::default() }, Slide::default()];
    ScreenConfig { design, slides, ..shown(ScreenFace::Image, Some(id)) }
}

fn profile(id: &str, percent: u8) -> CoolingProfile {
    let fans = ChannelRule { fixed_percent: percent, ..Default::default() };
    CoolingProfile { id: id.into(), name: format!("The {id}"), fans, ..Default::default() }
}

fn keys(all: &[(&str, &str, Job)]) -> Bindings {
    let mut keys = Bindings::default();
    for (scene, key, job) in all {
        let layer = if scene.is_empty() { &mut keys.usual } else { keys.scenes.entry((*scene).into()).or_default() };
        layer.entry("kb".into()).or_default().insert((*key).into(), job.clone());
    }
    keys
}

/// A PC on which much has been set.
fn full() -> (Rig, Vec<String>) {
    let rig = Rig::new();
    let ids: Vec<_> = [("Cat.gif", 70_000), ("Dog.png", 10), ("Cat.gif", 70_000), ("Unused.webp", 3)]
        .iter()
        .enumerate()
        .map(|(number, &(name, length))| rig.service.add(name, picture(number as u8, length)).id)
        .collect();
    let mut config = NoCueConfig::default();
    config.cooling.profiles = vec![profile("mine", 40), profile("game", 90)];
    let fans = ["h150/1", "h150/2", "hub/1"].map(Into::into).into();
    config.groups = vec![FanGroup { id: "front".into(), name: "Front".into(), fans, ..Default::default() }];
    let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    config.cooling.profiles[1].groups = [("front".into(), rule(77))].into();
    config.cooling.profiles[1].overrides = [("hub/1".into(), rule(66))].into();
    config.cooling.active_profile_id = "mine".into();
    config.lighting.brightness = 33;
    config.screen = screen(&ids[0]);
    config.screens = [("h150".into(), screen(&ids[1]))].into();
    config.devices = [("h150".into(), DeviceConfig { name: Some("My pump".into()), control: Some(true), ..Default::default() })].into();
    config.general.fahrenheit = true;
    config.scenes = vec![Scene {
        id: "racing".into(),
        name: "Racing".into(),
        profile_id: Some("game".into()),
        screen: Some(screen(&ids[2])),
        cues: vec![Cue::Front("game.exe".into())],
        ..Default::default()
    }];
    config.scene = Chosen { id: Some("racing".into()), at: 5 };
    rig.service.set(config);
    let open = |target: &str| Job::Open(target.into());
    *lock(&rig.keys.jobs) = Arc::new(keys(&[
        ("", "g1", Job::Press(Press::Mute)),
        ("", "g2", open(GAME)),
        ("racing", "g1", open("https://example.org")),
        ("racing", "g3", open(GAME)),
    ]));
    (rig, ids)
}

/// Another one, where something else has been set.
fn other() -> Rig {
    let rig = Rig::new();
    let item = rig.service.add("Own.png", picture(9, 20));
    let mut config = NoCueConfig::default();
    config.cooling.profiles = vec![profile("own", 55), profile("night", 20)];
    config.cooling.active_profile_id = "own".into();
    config.screen = screen(&item.id);
    config.scenes = vec![Scene { id: "sleep".into(), name: "Sleep".into(), profile_id: Some("night".into()), ..Default::default() }];
    rig.service.set(config);
    *lock(&rig.keys.jobs) = Arc::new(keys(&[("sleep", "g9", Job::Nothing)]));
    rig
}

fn saved(rig: &Rig) -> PathBuf {
    let path = rig.folder.0.join("All.nocue");
    let saved = save(&rig.shared, &path, &Stop::new(), &mut no_progress()).unwrap();
    assert_eq!((saved.pictures, saved.problems), (rig.service.names().len(), vec![]));
    path
}

fn open(path: &std::path::Path) -> Backup {
    Backup::open(path, &Stop::new()).unwrap()
}

fn bring_back(rig: &Rig, backup: &Backup, parts: Parts) -> Result<Restored, String> {
    restore(&rig.shared, backup, parts, &Stop::new(), &mut no_progress())
}

/// All that a user could miss: settings, pictures with their ids, and keys.
type Everything = (NoCueConfig, Vec<(String, Vec<u8>)>, Arc<Bindings>);

fn everything(rig: &Rig) -> Everything {
    let library = lock(&rig.service.library).iter().map(|(item, content)| (item.id.clone(), content.clone())).collect();
    (rig.service.config(), library, crate::user::Keys::jobs(&*rig.keys))
}

/// With names in place of ids, so that two PCs can be compared.
fn named(rig: &Rig) -> String {
    let mut json = Rules.to_json(&rig.service.config());
    for (item, content) in lock(&rig.service.library).iter() {
        json = json.replace(&item.id, &format!("{} {}", item.name, content[0]));
    }
    json
}

#[test]
fn migration_will_not_import_a_curve_or_unrelated_pictures() {
    let (source, _) = full();
    let mut backup = open(&saved(&source));
    backup.contents.program = "noCUE iCUE migration".into();
    let target = other();
    let apply = |reviewed: &NoCueConfig| {
        restore::checked(&target.shared, &backup, backup.review_parts(false), Some((reviewed, None)), &Stop::new(), &mut no_progress())
    };
    let (mut before, library, keys) = everything(&target);
    assert!(apply(&before).unwrap_err().contains("fresh backup"));
    assert!(everything(&target) == (before.clone(), library.clone(), keys.clone()));

    // There is a profile with that name now, but its settings belong to the destination.
    before.cooling.profiles.push(profile("game", 58));
    target.service.set(before);
    let before = target.service.config();
    assert_eq!(apply(&before).unwrap().pictures, 1);
    let (mut after, media, jobs) = everything(&target);
    let id = after.scenes[0].screen.as_ref().unwrap().media_id.as_ref().unwrap();
    assert!(media.len() == library.len() + 1 && media.iter().any(|(item, data)| item == id && *data == picture(2, 70_000)));
    assert!(jobs == keys);
    after.scenes.clone_from(&before.scenes);
    assert_eq!(after, before);
}

#[test]
fn a_matched_cooling_link_checks_rules_before_changing_scenes_keys_or_pictures() {
    let rig = other();
    let mut config = rig.service.config();
    config.groups.push(FanGroup { id: "case".into(), name: "Case".into(), fans: vec!["hub/1".into()], ..Default::default() });
    rig.service.set(config);
    let mut backup = open(&saved(&rig));
    backup.contents.program = "noCUE iCUE migration".into();
    backup.matched_cooling = vec!["sleep".into()];
    let initial = rig.service.config();
    let apply = || {
        let (review, _, assignments) = everything(&rig);
        restore::checked(
            &rig.shared,
            &backup,
            backup.review_parts(true),
            Some((&review, Some(&assignments))),
            &Stop::new(),
            &mut no_progress(),
        )
    };
    for change in 0..4 {
        let mut altered = initial.clone();
        let linked = altered.cooling.profiles.iter_mut().find(|p| p.id == "night").unwrap();
        match change {
            0 => linked.fans.fixed_percent = 81,
            1 => linked.pump.fixed_percent = 76,
            2 => linked.overrides = [("hub/1".into(), ChannelRule::default())].into(),
            _ => linked.groups = [("case".into(), ChannelRule::default())].into(),
        }
        rig.service.set(altered);
        let before = everything(&rig);
        assert_ne!(before.0.cooling, initial.cooling, "the changed rule must survive normalization in case {change}");
        assert!(apply().unwrap_err().contains("fresh backup"));
        assert!(everything(&rig) == before);
    }
    let mut renamed = initial;
    renamed.cooling.profiles.iter_mut().find(|p| p.id == "night").unwrap().name = "Still the same rules".into();
    rig.service.set(renamed);
    assert!(apply().is_ok());
}

#[test]
#[ignore = "requires Python 3.10+"]
fn python_migration_restores_an_inactive_scene_and_its_assignments() {
    check_python_migration(None);
    check_python_migration(Some(("C4", "Old fans")));
    check_python_migration(Some(("C5", "Games")));
}

fn check_python_migration(link: Option<(&str, &str)>) {
    use nocue_core::{color::Rgb, config::EffectKind, import::IcueImporter};
    use nocue_hands::{Play, Step};
    use std::process::Command;

    let rig = other();
    // Feed the converter profiles saved by the actual importer, including the
    // adjusted pump curve and the separate fixed-RPM fan rule in this fixture.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../engine/fixtures/icue");
    let selected = link.map(|(number, name)| {
        let mut config = rig.service.config();
        let imported = nocue_engine::Importer.read(&fixtures);
        let id = imported.profiles.iter().find(|p| p.name == name).unwrap().id.clone();
        config.cooling.profiles.extend(imported.profiles);
        rig.service.set(config);
        (number, id)
    });
    let base = saved(&rig);
    let original = fs::read(&base).unwrap();
    let destination = rig.folder.0.join("new.nocue");
    let tool = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../integrations/migration");
    let run = |approval: Option<&str>| {
        let mut command = Command::new("python");
        command.current_dir(&tool).args(["-B", "migrate.py", "fixtures/desk.cueprofile", "--base"]).arg(&base).args([
            "--light",
            "L1=board/keys",
            "--key",
            "K1=board/g1",
        ]);
        if let Some((number, id)) = &selected {
            command.arg("--curves").arg(fixtures.join("cooling/configurations")).arg("--cooling").arg(format!("{number}={id}"));
        }
        if let Some(code) = approval {
            command.args(["--approve", code, "--output"]).arg(&destination);
        }
        let result = command.output().expect("Python 3.10+ must be on PATH");
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let review = run(None);
    assert!(!destination.exists());
    assert_eq!(review["new_scene"]["selected"], false);
    assert_eq!(review["new_scene"]["name"], "Blue desk");
    let id = review["new_scene"]["id"].as_str().unwrap();
    let report = run(Some(review["review_code"].as_str().unwrap()));
    assert_eq!(report["new_scene"], review["new_scene"]);
    assert!(fs::read(&base).unwrap() == original);

    let migrated = open(&destination);
    assert!(migrated.is_migration() && migrated.has_keys());
    assert_eq!(migrated.matched_cooling, selected.iter().map(|_| id.to_owned()).collect::<Vec<_>>());
    assert!(migrated.contents().problems.is_empty());
    assert_eq!(migrated.review_parts(false), Parts { scenes: true, ..NONE });
    let parts = migrated.review_parts(true);
    assert_eq!(parts, Parts { scenes: true, keys: true, ..NONE });
    // The live machine has changed since export, even the scene selected by hand.
    let target = other();
    let mut config = target.service.config();
    config.cooling = rig.service.config().cooling;
    config.general.fahrenheit = true;
    config.lighting.brightness = 28;
    config.scene = Chosen { id: Some("sleep".into()), at: 17 };
    target.service.set(config);
    let (before, pictures, assignments) = everything(&target);
    let result = restore::checked(&target.shared, &migrated, parts, Some((&before, Some(&assignments))), &Stop::new(), &mut no_progress());
    assert_eq!(result.unwrap(), Restored::default());
    let (mut after, library, keys) = everything(&target);
    assert_eq!(library, pictures);
    let added = after.scenes.pop().unwrap();
    assert_eq!(after, before);
    assert_eq!(added.id, id);
    assert_eq!(added.name, "Blue desk");
    assert!(added.cues.is_empty());
    assert_eq!(added.profile_id, selected.map(|(_, id)| id));
    let lighting = added.lighting.unwrap();
    let effect = &lighting.zone_overrides["board/keys"];
    assert_eq!(effect.kind, EffectKind::Static);
    assert_eq!(effect.colors, [Rgb::new(0, 128, 255)]);
    assert!(keys.usual == assignments.usual && keys.scenes["sleep"] == assignments.scenes["sleep"]);
    assert!(!keys.effective(&["sleep".into()]).0.contains_key("board"));
    let expected = Job::Macro { play: Play::Once, steps: vec![Step::Down(Press::Key(104)), Step::Pause(45), Step::Up(Press::Key(104))] };
    assert!(keys.effective(&[id.into()]).0["board"]["g1"] == expected);
}

#[test]
fn a_conflict_during_restore_keeps_the_newer_settings_and_restores_only_our_edits() {
    let (source, _) = full();
    let backup = open(&saved(&source));
    let target = other();
    let (reviewed, library, assignments) = everything(&target);
    let mut newer = reviewed.clone();
    newer.general.fahrenheit = !newer.general.fahrenheit;
    let mut changed = false;
    let result =
        restore::checked(&target.shared, &backup, Parts::ALL, Some((&reviewed, Some(&assignments))), &Stop::new(), &mut |done, _| {
            if done == 1 {
                target.service.set(newer.clone());
                changed = true;
            }
        });
    assert!(changed);
    assert_eq!(result.unwrap_err(), nocue_core::ipc::RESTORE_CONFLICT);
    assert!(everything(&target) == (newer, library, assignments));
}

#[test]
fn a_refused_device_only_change_cannot_look_like_a_lost_reply() {
    let target = Rig::new();
    let source = Rig::new();
    let mut config = source.service.config();
    config.devices.entry("hub".into()).or_default().name = Some("Case fans".into());
    source.service.set(config);
    *lock(&source.keys.jobs) = Arc::new(keys(&[("", "g4", Job::Nothing)]));
    let backup = open(&saved(&source));
    let before = everything(&target);
    target.service.refuse(|request| matches!(request, Request::RestoreIfUnchanged(_)).then_some("No space left."));
    let result =
        restore::checked(&target.shared, &backup, Parts::ALL, Some((&before.0, Some(&before.2))), &Stop::new(), &mut no_progress());
    assert_eq!(result.unwrap_err(), "No space left.");
    assert!(everything(&target) == before);
}

#[test]
fn a_newer_key_assignment_survives_a_refused_restore_and_rollback() {
    let (source, _) = full();
    let backup = open(&saved(&source));
    let target = other();
    let (reviewed, library, assignments) = everything(&target);
    let new_keys = Arc::new(keys(&[("", "g1", Job::Nothing)]));
    let keys = target.keys.clone();
    let newer = new_keys.clone();
    target.service.refuse(move |request| {
        if matches!(request, Request::RestoreIfUnchanged(_)) {
            *lock(&keys.jobs) = newer.clone();
            return Some(nocue_core::ipc::RESTORE_CONFLICT);
        }
        None
    });
    for _ in 0..2 {
        let result =
            restore::checked(&target.shared, &backup, Parts::ALL, Some((&reviewed, Some(&assignments))), &Stop::new(), &mut no_progress());
        assert!(result.is_err());
        assert!(everything(&target) == (reviewed.clone(), library.clone(), new_keys.clone()));
    }
}

#[test]
fn a_psu_curve_can_be_restored_but_a_pending_boost_cannot() {
    use nocue_core::option::OptionValue::Choice;
    let (source, _) = full();
    let mut config = source.service.config();
    let options = &mut config.devices.entry("psu".into()).or_default().options;
    let curve = Choice("30:40,50:100".into());
    options.insert("psu.fanCurve".into(), curve.clone());
    options.insert("psu.fanAction".into(), Choice("boost.once".into()));
    config.scenes[0].options.insert("psu".into(), options.clone());
    source.service.set(config);
    let path = saved(&source);
    assert!(!fs::read(&path).unwrap().windows(b"boost.once".len()).any(|w| w == b"boost.once"));
    let backup = open(&path);
    let target = Rig::new();
    bring_back(&target, &backup, Parts::ALL).unwrap();
    let restored = target.service.config();
    assert_eq!(restored.devices["psu"].options["psu.fanCurve"], curve);
    assert!(!restored.devices["psu"].options.contains_key("psu.fanAction"));
    assert!(restored.scenes.iter().all(|s| s.options.values().all(|opts| !opts.contains_key("psu.fanAction"))));
}

/// It holds the same texts as the keys file, and the serial numbers of the devices.
#[cfg(target_os = "linux")]
#[test]
fn only_the_user_can_read_a_backup() {
    use std::os::unix::fs::PermissionsExt;
    let (rig, _) = full();
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let path = saved(&rig);
    assert_eq!(mode(&path), 0o600);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(mode(&saved(&rig)), 0o600, "an older one is replaced and not filled");
}

#[test]
fn everything_comes_back_on_another_pc() {
    let (old, _) = full();
    let path = saved(&old);
    assert_eq!(old.folder.names(), ["All.nocue"], "and nothing is left lying around");
    let backup = open(&path);
    let contents = backup.contents();
    assert_eq!((contents.made.as_str(), contents.program.as_str()), ("2026-12-30 09:05", env!("CARGO_PKG_VERSION")));
    let Contents { profiles, groups, scenes, pictures, devices, keys, .. } = *contents;
    assert_eq!((profiles, groups, scenes, pictures, devices, keys), (2, 1, 1, 4, 1, 4));
    assert_eq!(contents.opens, [GAME, "https://example.org"]);
    assert!(contents.problems.is_empty());

    let new = other();
    let done = bring_back(&new, &backup, Parts::ALL).unwrap();
    assert_eq!(done, Restored { pictures: 4, problems: vec![] });
    assert_eq!(new.service.names(), ["Own.png", "Cat.gif", "Dog.png", "Cat.gif", "Unused.webp"], "pictures are never taken away");
    assert_eq!(named(&new), named(&old));
    assert!(*lock(&new.keys.jobs) == *lock(&old.keys.jobs));
    // Once more: everything is there already.
    let before = everything(&new);
    assert_eq!(bring_back(&new, &backup, Parts::ALL).unwrap(), Restored::default());
    assert!(everything(&new) == before);
}

#[test]
fn on_the_same_pc_pictures_keep_their_ids_as_long_as_they_are_there() {
    let (rig, ids) = full();
    let backup = open(&saved(&rig));
    let before = everything(&rig);
    rig.service.set(NoCueConfig::default());
    assert_eq!(bring_back(&rig, &backup, Parts::ALL).unwrap().pictures, 0);
    assert!(everything(&rig) == before);
    // The user has deleted two of them, and added one of these again.
    lock(&rig.service.library).retain(|(item, _)| ![&ids[0], &ids[1]].contains(&&item.id));
    let again = rig.service.add("Dog.png", picture(1, 10)).id;
    rig.service.add("Cat.gif", picture(77, 70_000));
    assert_eq!(bring_back(&rig, &backup, Parts::ALL).unwrap().pictures, 1);
    let config = rig.service.config();
    assert_eq!(config.screens["h150"], screen(&again));
    let shown = config.screen.media_id.unwrap();
    assert!(shown != ids[0] && lock(&rig.service.library).iter().any(|(item, content)| item.id == shown && *content == picture(0, 70_000)));
}

#[test]
fn only_what_the_user_has_chosen_comes_back() {
    let (old, _) = full();
    let backup = open(&saved(&old));
    let theirs = old.service.config();
    let check = |parts: Parts| {
        let rig = other();
        let (before, _, keys) = everything(&rig);
        let done = bring_back(&rig, &backup, parts).unwrap();
        assert!(done.problems.is_empty());
        let now = rig.service.config();
        let same = |is_given: bool, now: String, theirs: String, before: String| assert_eq!(now, if is_given { theirs } else { before });
        let text = |value: &dyn std::fmt::Debug| format!("{value:?}");
        same(parts.lighting, text(&now.lighting), text(&theirs.lighting), text(&before.lighting));
        same(parts.general, text(&now.general), text(&theirs.general), text(&before.general));
        same(parts.devices, text(&now.devices), text(&theirs.devices), text(&before.devices));
        same(parts.cooling, now.cooling.active_profile_id.clone(), "mine".into(), "own".into());
        same(parts.cooling, text(&now.groups), text(&theirs.groups), text(&before.groups));
        same(parts.scenes, text(&now.scene), text(&theirs.scene), text(&before.scene));
        assert!(*lock(&rig.keys.jobs) == if parts.keys { lock(&old.keys.jobs).clone() } else { keys });
        let profiles: Vec<_> = now.cooling.profiles.iter().map(|profile| profile.id.as_str()).collect();
        (rig, profiles.join(" "), done.pictures)
    };
    let only = |change: fn(&mut Parts)| {
        let mut parts = NONE;
        change(&mut parts);
        check(parts)
    };
    let (rig, profiles, pictures) = only(|parts| parts.lighting = true);
    assert_eq!((profiles.as_str(), pictures, rig.service.news().iter().any(|call| call == "ListMedia")), ("own night", 0, false));
    assert_eq!(only(|parts| parts.devices = true).1, "own night");
    assert_eq!(only(|parts| parts.general = true).2, 0);
    let (rig, _, pictures) = only(|parts| parts.keys = true);
    assert_eq!((pictures, rig.service.news()), (0, vec![]), "the service has nothing to do with it");
    let (rig, _, pictures) = only(|parts| parts.pictures = true);
    assert_eq!((pictures, rig.service.news().iter().any(|call| call == "Restore")), (4, false));
    // What is shown comes along, and the profiles of scenes too, whichever side they are from.
    let (rig, _, pictures) = only(|parts| parts.screens = true);
    assert_eq!((pictures, rig.service.names()), (2, vec!["Own.png".into(), "Cat.gif".into(), "Dog.png".into()]));
    let (rig, profiles, pictures) = only(|parts| parts.scenes = true);
    assert_eq!((profiles.as_str(), pictures), ("own night game", 1));
    let brought = &rig.service.config().cooling.profiles[2];
    let rules: Vec<_> = brought.overrides.iter().map(|(fan, rule)| (fan.as_str(), rule.fixed_percent)).collect();
    assert_eq!((rules, brought.groups.len()), (vec![("h150/1", 77), ("h150/2", 77), ("hub/1", 66)], 0), "nobody knows its group here");
    let scene = &rig.service.config().scenes[0];
    assert!(
        scene.profile_id.as_deref() == Some("game")
            && rig.service.config().screen.media_id == Some(lock(&rig.service.library)[0].0.id.clone())
    );
    let (rig, profiles, _) = only(|parts| parts.cooling = true);
    assert_eq!(profiles, "mine game night");
    assert!(rig.service.config().cooling.profiles[1] == theirs.cooling.profiles[1], "with the groups, everything is as it was");
    assert_eq!(rig.service.config().scenes[0].profile_id.as_deref(), Some("night"), "the user's own scenes keep theirs");
}

#[test]
fn whatever_goes_wrong_the_user_keeps_what_they_had() {
    let (old, _) = full();
    let backup = open(&saved(&old));
    let new = other();
    bring_back(&new, &backup, Parts::ALL).unwrap();
    let requests = new.service.news().len();
    assert_eq!(requests, 7, "one for the library, one for each picture, and two for the settings");
    let mut endings = (0, 0);
    for is_for_good in [false, true] {
        for number in 0..=requests {
            let rig = other();
            let before = everything(&rig);
            let mut count = 0;
            rig.service.refuse(move |_| {
                count += 1;
                (count == number + 1 || is_for_good && count > number).then_some("It has gone wrong.")
            });
            match bring_back(&rig, &backup, Parts::ALL) {
                Ok(done) => {
                    endings.0 += 1;
                    assert!(!is_for_good || number == requests, "it cannot be done without the service");
                    // One picture may be missing, and then the user hears of it.
                    let missing = 4 - done.pictures;
                    assert_eq!(done.problems.len(), missing);
                    assert!(missing <= 1 && done.problems.iter().all(|text| text.contains("It has gone wrong.")));
                    assert_eq!(rig.service.names().len(), 5 - missing);
                    let shown = rig.service.config().screen.media_id;
                    assert!(shown.is_none_or(|id| lock(&rig.service.library).iter().any(|(item, _)| item.id == id)));
                    assert!(*lock(&rig.keys.jobs) == *lock(&old.keys.jobs));
                }
                Err(reason) => {
                    endings.1 += 1;
                    assert_eq!(reason, "It has gone wrong.");
                    let (config, library, keys) = everything(&rig);
                    assert!(config == before.0 && keys == before.2);
                    // If the service is gone, nobody can take the pictures out again.
                    assert!(library == before.1 || is_for_good);
                }
            }
        }
    }
    // Refused once, a picture is missing but the rest is there.
    assert_eq!(endings, (4 + 1 + 1, 3 + 7));
}

#[test]
fn a_lost_answer_is_no_failure() {
    let (old, _) = full();
    let backup = open(&saved(&old));
    let new = other();
    new.service.is_deaf.store(true, Ordering::Release);
    assert_eq!(bring_back(&new, &backup, Parts::ALL).unwrap().pictures, 4);
    assert_eq!(named(&new), named(&old));
}

#[test]
fn keys_that_cannot_be_saved_stop_everything() {
    let (old, _) = full();
    let backup = open(&saved(&old));
    let new = other();
    new.keys.is_full.store(true, Ordering::Release);
    let before = everything(&new);
    assert!(bring_back(&new, &backup, Parts::ALL).unwrap_err().contains("key"));
    assert!(everything(&new) == before);
}

#[test]
fn the_user_can_stop_at_any_time() {
    let (old, _) = full();
    let path = saved(&old);
    let backup = open(&path);
    let whole = fs::read(&path).unwrap();
    for at in 0..=4 {
        let stop = Stop::new();
        let mut seen = Vec::new();
        let mut progress = |done, all| {
            seen.push((done, all));
            if done == at {
                stop.request();
            }
        };
        let new = other();
        let before = everything(&new);
        let done = restore(&new.shared, &backup, Parts::ALL, &stop, &mut progress);
        assert!(done.unwrap_err().starts_with("Stopped"));
        assert!(everything(&new) == before);
        assert_eq!(seen, (0..=at).map(|done| (done, 4)).collect::<Vec<_>>());

        let stop = Stop::new();
        let done = save(&old.shared, &path, &stop, &mut |done, _| {
            if done == at {
                stop.request()
            }
        });
        assert_eq!(done.is_ok(), at == 4, "after the last picture there is nothing left to stop");
        assert!(old.folder.names() == ["All.nocue"] && fs::read(&path).unwrap() == whole, "the old one is still whole");
    }
    let stop = Stop::new();
    stop.request();
    assert!(Backup::open(&path, &stop).is_err());
}

#[test]
fn a_full_library_is_asked_only_a_few_times() {
    let old = Rig::new();
    for number in 0..10 {
        old.service.add(&format!("{number}.png"), picture(number, 9));
    }
    let ids: Vec<_> = lock(&old.service.library).iter().map(|(item, _)| item.id.clone()).collect();
    let screens = [("old", 8), ("copied", 9), ("gone", 7)].map(|(device, number)| (device.to_owned(), screen(&ids[number])));
    old.service.set(NoCueConfig { screens: screens.into(), ..Default::default() });
    let backup = open(&saved(&old));
    let new = other();
    new.service.refuse(|request| matches!(request, Request::AddMedia { name } if name != "0.png").then_some("The library is full."));
    let done = bring_back(&new, &backup, Parts::ALL).unwrap();
    assert_eq!((done.pictures, done.problems.len()), (1, 4));
    assert_eq!(done.problems[0], "The picture \"1.png\" is missing now. The library is full.");
    assert_eq!(done.problems[3], "6 more pictures are missing now, for the same reason.");
    assert_eq!(new.service.news().iter().filter(|call| call.starts_with("AddMedia")).count(), 4);

    // The last ones are still there, one of them only as a copy, and stay on their screens.
    let new = other();
    let last: Vec<_> = lock(&old.service.library).iter().skip(8).cloned().collect();
    lock(&new.service.library).push(last[0].clone());
    let copy = new.service.add("9.png", last[1].1.clone()).id;
    new.service.refuse(|request| matches!(request, Request::AddMedia { .. }).then_some("The library is full."));
    let done = bring_back(&new, &backup, Parts::ALL).unwrap();
    assert_eq!(done.problems.last().unwrap(), "5 more pictures are missing now, for the same reason.");
    let config = new.service.config();
    let shown = |device: &str| config.screens[device].media_id.clone();
    assert_eq!((shown("old"), shown("copied"), shown("gone")), (Some(last[0].0.id.clone()), Some(copy), None));
}

#[test]
fn a_picture_that_cannot_be_read_is_left_out_and_named() {
    let (rig, ids) = full();
    let bad = ids[1].clone();
    rig.service.refuse(move |request| matches!(request, Request::GetMedia { id } if *id == bad).then_some("The disk is damaged."));
    let path = rig.folder.0.join("Some.nocue");
    let done = save(&rig.shared, &path, &Stop::new(), &mut no_progress()).unwrap();
    assert_eq!(
        done,
        Saved { pictures: 3, problems: vec!["The picture \"Dog.png\" could not be read, so it is not in the backup.".into()] }
    );
    let backup = open(&path);
    // On this PC it is still there, on another one it is not.
    assert_eq!(bring_back(&rig, &backup, Parts::ALL).unwrap(), Restored::default());
    assert_eq!(rig.service.config().screens["h150"].media_id.as_ref(), Some(&ids[1]));
    let new = other();
    bring_back(&new, &backup, Parts::ALL).unwrap();
    assert_eq!(new.service.config().screens["h150"].media_id, None);

    // Without a service there is no backup at all, and the old one stays.
    let whole = fs::read(&path).unwrap();
    for number in 0..6 {
        let mut count = 0;
        rig.service.refuse(move |_| {
            count += 1;
            (count > number).then_some("There is no service.")
        });
        assert_eq!(save(&rig.shared, &path, &Stop::new(), &mut no_progress()).unwrap_err(), "There is no service.");
        assert!(rig.folder.names() == ["Some.nocue"] && fs::read(&path).unwrap() == whole);
    }
    let nowhere = rig.folder.0.join("no such folder").join("a.nocue");
    *lock(&rig.service.refuses) = None;
    assert!(save(&rig.shared, &nowhere, &Stop::new(), &mut no_progress()).is_err());
}

#[test]
fn a_damaged_file_is_never_brought_back() {
    let rig = Rig::new();
    rig.service.add("a.png", picture(1, 40));
    let path = saved(&rig);
    let whole = fs::read(&path).unwrap();
    let refused = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        Backup::open(&path, &Stop::new()).err().expect("nobody should take this")
    };
    // Every single bit of a section has its turn in the tests of the format.
    for at in (0..whole.len()).step_by(7).chain([whole.len() - 1]) {
        let reason = refused(&whole[..at]);
        assert!(reason.contains(if at < MAGIC.len() { "not a noCUE backup" } else { "damaged" }), "{at}: {reason}");
        let mut bytes = whole.clone();
        bytes[at] ^= 1 << (at % 8);
        refused(&bytes);
    }
    assert!(refused(b"noCUE design\n\0\0\0\0").contains("design"));
    assert!(!is_backup(&path));
    fs::write(&path, &whole).unwrap();
    assert!(is_backup(&path) && !is_backup(&rig.folder.0) && !is_backup(&rig.folder.0.join("gone")));
    assert!(Backup::open(&rig.folder.0.join("gone"), &Stop::new()).is_err());

    // Somebody writes to it while the user still thinks about it.
    let backup = open(&path);
    let mut bytes = whole.clone();
    let end = bytes.len() - 30;
    bytes[end] ^= 1;
    fs::write(&path, bytes).unwrap();
    let new = other();
    let before = everything(&new);
    assert!(bring_back(&new, &backup, Parts::ALL).unwrap_err().contains("damaged"));
    assert!(everything(&new) == before);
}

/// A backup that nobody has made with noCUE.
fn made_by_hand(rig: &Rig, sections: &[(Kind, &[u8])]) -> Result<Backup, String> {
    let mut bytes = MAGIC.to_vec();
    for (kind, content) in sections {
        file::write(&mut bytes, *kind, &[content]).unwrap();
    }
    let path = rig.folder.0.join("odd.nocue");
    fs::write(&path, bytes).unwrap();
    Backup::open(&path, &Stop::new())
}

fn picture_section(id: &str, name: &str, content: &[u8]) -> Vec<u8> {
    let about = serde_json::to_vec(&serde_json::json!({"id": id, "name": name})).unwrap();
    [&(about.len() as u32).to_le_bytes()[..], &about, content].concat()
}

#[test]
fn nothing_in_a_file_from_somebody_else_is_trusted() {
    let rig = Rig::new();
    let head: (Kind, &[u8]) = (Kind::Head, br#"{"version":1,"made":"2026\n-01-01","program":"9"}"#);
    let settings: (Kind, &[u8]) = (Kind::Settings, b"{}");
    let end: (Kind, &[u8]) = (Kind::End, b"");
    let id = "0123456789abcdef0123456789abcdef";
    let good = picture_section(id, "a.png", b"123");
    let refused = |sections: &[(Kind, &[u8])]| made_by_hand(&rig, sections).err().unwrap_or_default();
    assert_eq!(refused(&[head, settings, (Kind::Picture, &good), end]), "");
    assert!(refused(&[(Kind::Head, br#"{"version":2,"what":[]}"#), (Kind::Settings, b"?"), end]).contains("newer version"));
    assert!(refused(&[head, (Kind::Settings, br#"{"version":999}"#), end]).contains("newer"));
    for bad in [
        &[settings, end][..],
        &[head, end],
        &[head, settings],
        &[head, head, settings, end],
        &[head, settings, settings, end],
        &[head, settings, (Kind::Keys, b"{}"), (Kind::Keys, b"{}"), end],
        &[head, settings, (Kind::Keys, br#"{"usual":{"kb":{}}"#), end],
        &[head, settings, (Kind::Keys, br#"{"notKeys":true}"#), end],
        &[head, (Kind::Settings, b"\xff"), end],
        &[(Kind::Head, b"{}"), settings, end],
        &[head, settings, (Kind::Picture, b""), end],
        &[head, settings, (Kind::Picture, b"\xff\xff\xff\xff{}"), end],
        &[head, settings, (Kind::Picture, &picture_section(id, "a.png", b"")), end],
        &[head, settings, (Kind::Picture, &picture_section(r"..\..\evil", "a.png", b"1")), end],
        &[head, settings, (Kind::Picture, &picture_section(&id.to_uppercase(), "a.png", b"1")), end],
    ] {
        assert!(refused(bad).contains("damaged"), "{bad:?}");
    }
    let many: Vec<_> = [head, settings].into_iter().chain((0..257).map(|_| (Kind::Picture, &good[..]))).chain([end]).collect();
    assert!(refused(&many).contains("damaged"));

    // Names become harmless, whatever cannot be used is left out, and the user sees what the keys would open.
    let odd = [r"..\..\a:b?.png", "...", " \n ", &"ü".repeat(500)].map(|name| picture_section(&"b".repeat(32), name, b"1"));
    let odd: Vec<_> = odd.iter().map(|section| (Kind::Picture, &section[..])).collect();
    let jobs = br#"{"usual":{"kb":{"g1":{"open":"C:\\Windows\\x.exe"},"g2":{"open":"calc"},"g3":{"future":1},"":"nothing"}},"scenes":{"s":{"kb":{"g1":"nothing","g2":5}}}}"#;
    #[cfg(target_os = "linux")]
    let jobs = std::str::from_utf8(jobs).unwrap().replace(r"C:\\Windows\\x.exe", "/apps/x.exe").into_bytes();
    let sections: Vec<_> = [head, (Kind::Keys, &jobs[..]), settings].into_iter().chain(odd).chain([end]).collect();
    let backup = made_by_hand(&rig, &sections).unwrap();
    let contents = backup.contents();
    assert_eq!((contents.made.as_str(), contents.keys, contents.pictures), ("2026-01-01", 2, 4));
    #[cfg(windows)]
    assert_eq!(contents.opens, [r"C:\Windows\x.exe"]);
    #[cfg(target_os = "linux")]
    assert_eq!(contents.opens, ["/apps/x.exe"]);
    assert_eq!(contents.problems, ["4 of its keys have a job that this version of noCUE does not know."]);
    let new = Rig::new();
    bring_back(&new, &backup, Parts::ALL).unwrap();
    let names = new.service.names();
    assert_eq!(names[..3], [".._.._a_b_.png", "Picture", "Picture"]);
    assert_eq!(names[3].chars().count(), 150);
}

#[test]
fn windows_launch_keys_survive_a_backup_on_both_platforms() {
    let source = Rig::new();
    let target = r"C:\Apps\Game.exe";
    *lock(&source.keys.jobs) = Arc::new(keys(&[("", "g4", Job::Open(target.into()))]));
    let backup = open(&saved(&source));
    assert_eq!(backup.contents().opens, [target]);
    assert!(backup.contents().problems.is_empty());
    let other = Rig::new();
    bring_back(&other, &backup, Parts::ALL).unwrap();
    assert!(*lock(&other.keys.jobs) == *lock(&source.keys.jobs));
}

#[test]
fn a_backup_without_keys_leaves_those_of_the_user_alone() {
    let rig = Rig::new();
    let shared = crate::user::Shared::start(rig.service.clone(), rig.desktop.clone(), None, None, None);
    let path = rig.folder.0.join("a.nocue");
    let done = save(&shared, &path, &Stop::new(), &mut no_progress()).unwrap();
    assert_eq!(done.problems.len(), 1);
    let backup = open(&path);
    assert_eq!((backup.contents().keys, backup.contents().problems.len()), (0, 1));
    let new = other();
    let keys = lock(&new.keys.jobs).clone();
    bring_back(&new, &backup, Parts::ALL).unwrap();
    assert!(*lock(&new.keys.jobs) == keys);
    // The other way round, nobody can bring keys back.
    let (old, _) = full();
    let backup = open(&saved(&old));
    assert!(restore(&shared, &backup, Parts::ALL, &Stop::new(), &mut no_progress()).is_err());
    assert_eq!((rig.service.names().len(), rig.service.config()), (0, NoCueConfig::default()));
    let without = Parts { keys: false, ..Parts::ALL };
    restore(&shared, &backup, without, &Stop::new(), &mut no_progress()).unwrap();
}
