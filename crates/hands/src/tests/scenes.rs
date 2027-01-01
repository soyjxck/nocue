// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs;

use nocue_core::{
    ipc::ServiceEvent,
    key::{KeyChange::*, Press::*},
};

use super::{fake::*, service::offered};
use crate::{
    Bindings, Job, Play,
    SceneAction::{Choose, Hold},
    Step, lock,
    output::Session,
};

fn scene(rig: &Rig, id: &str, key: &str, job: Job) {
    rig.hands.set_scene_job(id, "kb", key, Some(job)).unwrap();
}

#[test]
fn pure_merge_respects_order_devices_and_explicit_usual() {
    let jobs: Bindings = serde_json::from_value(serde_json::json!({
        "usual":{"kb":{"g1":{"press":"mute"},"g2":"nothing"},"mouse":{"g1":{"lights":false}}},
        "scenes":{
            "one":{"kb":{"g1":{"press":"volumeDown"},"g3":{"text":"one"}}},
            "two":{"kb":{"g1":"usual","g2":{"profile":"max"}}}
        }
    }))
    .unwrap();
    let (both, ids) = jobs.effective(&["one".into(), "gone".into(), "two".into()]);
    assert_eq!(ids, [("kb".into(), ["g2".into(), "g3".into()].into()), ("mouse".into(), ["g1".into()].into())].into());
    assert!(!both["kb"].contains_key("g1"));
    assert!(both["kb"]["g2"] == Job::Profile("max".into()));
    assert!(both["kb"]["g3"] == Job::Text("one".into()));
    assert!(both["mouse"]["g1"] == Job::Lights(false));
    let (reversed, ids) = jobs.effective(&["two".into(), "one".into()]);
    assert!(reversed["kb"]["g1"] == Job::Press(VolumeDown));
    assert!(ids["kb"].contains("g1"));
    assert!(jobs.effective(&[]).0 == jobs.usual);
}

#[test]
fn a_held_key_releases_the_original_press_and_next_down_uses_the_new_layer() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(Key(4)));
    scene(&rig, "game", "g1", Job::Press(Key(5)));
    rig.connect();
    rig.key("g1", Down);
    rig.hands.set_scenes(&["game".into()]);
    assert_eq!(rig.actions(), [down(Key(4))]);
    rig.key("g1", Up);
    rig.key("g1", Clicked);
    assert_eq!(rig.actions(), [down(Key(4)), up(Key(4)), down(Key(5)), up(Key(5))]);
    rig.hands.set_scene_job("game", "kb", "g1", None).unwrap();
    rig.key("g1", Clicked);
    assert_eq!(&rig.actions()[4..], &[down(Key(4)), up(Key(4))]);
    assert!(rig.hands.jobs().scenes.is_empty());
}

#[test]
fn a_scene_that_restores_the_original_key_waits_for_the_last_up_before_unsubscribing() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(Key(4)));
    scene(&rig, "normal", "g1", Job::Usual);
    rig.connect();
    rig.news("kb", "g1", Down, Some(PlayPause));
    rig.hands.set_scenes(&["normal".into()]);
    let on = offered(&[("kb", &["g1"])]);
    assert_eq!(rig.calls(2), [on.clone(), on]);
    rig.news("kb", "g1", Up, Some(PlayPause));
    assert_eq!(rig.calls(3)[2], offered(&[]));
    rig.news("kb", "g1", Clicked, Some(PlayPause));
    assert_eq!(rig.actions(), [down(Key(4)), up(Key(4)), down(PlayPause), up(PlayPause)]);
}

#[test]
fn a_macro_that_loses_its_binding_releases_its_modifier_while_an_unchanged_one_continues() {
    let rig = Rig::new();
    for (id, usage) in [("g1", 0xe0), ("g2", 0xe1)] {
        rig.set(id, Job::Macro { play: Play::UntilPressedAgain, steps: vec![Step::Down(Key(usage)), Step::Pause(60_000)] });
    }
    scene(&rig, "game", "g1", Job::Nothing);
    rig.connect();
    rig.key("g1", Clicked);
    rig.key("g2", Clicked);
    until(|| lock(&rig.desk.actions).len() == 2);
    rig.hands.set_scenes(&["game".into()]);
    assert_eq!(rig.actions(), [down(Key(0xe0)), down(Key(0xe1)), up(Key(0xe0))]);
    rig.key("g2", Clicked);
    assert_eq!(rig.actions().last(), Some(&up(Key(0xe1))));
}

#[test]
fn choice_and_cycle_follow_the_topmost_list_member_and_only_notify_the_app() {
    let rig = Rig::new();
    let events = rig.hands.take_scene_actions().unwrap();
    assert!(rig.hands.take_scene_actions().is_none());
    rig.set("g1", Job::Scene("one".into()));
    rig.set("g2", Job::CycleScenes(vec!["one".into(), "two".into(), "three".into()]));
    rig.connect();
    rig.key("g1", Clicked);
    assert_eq!(events.recv_timeout(LONG).unwrap(), Choose("one".into()));
    for (on, expected) in [(vec![], "one"), (vec!["other"], "one"), (vec!["one", "two", "other"], "three"), (vec!["three"], "one")] {
        rig.hands.set_scenes(&on.into_iter().map(str::to_owned).collect::<Vec<_>>());
        rig.key("g2", Clicked);
        assert_eq!(events.recv_timeout(LONG).unwrap(), Choose(expected.into()));
    }
    assert!(rig.actions().is_empty());
    assert!(rig.calls(4).iter().all(|r| r == &offered(&[("kb", &["g1", "g2"])])));
    assert!(Job::CycleScenes(vec![]).validate().is_err());
    assert!(Job::CycleScenes(vec!["one".into(), "one".into()]).validate().is_err());
    assert!(Job::Scene("".into()).validate().is_err());
    assert!(Job::HoldScene(" ".into()).validate().is_err());
}

#[test]
fn held_scenes_end_on_the_last_up_including_a_key_overridden_by_its_own_scene() {
    let rig = Rig::new();
    let events = rig.hands.take_scene_actions().unwrap();
    rig.set("g1", Job::HoldScene("game".into()));
    rig.set("g2", Job::HoldScene("game".into()));
    scene(&rig, "game", "g1", Job::Usual);
    rig.connect();
    rig.key("g1", Down);
    assert_eq!(events.recv_timeout(LONG).unwrap(), Hold { id: "game".into(), active: true });
    rig.hands.set_scenes(&["game".into()]);
    rig.key("g2", Down);
    rig.key("g1", Up);
    rig.drain();
    assert!(events.try_recv().is_err());
    rig.key("g2", Up);
    assert_eq!(events.recv_timeout(LONG).unwrap(), Hold { id: "game".into(), active: false });
    assert_eq!(rig.calls(3)[2], offered(&[("kb", &["g2"])]));
}

#[test]
fn held_scenes_stop_when_the_desktop_or_connection_goes_away() {
    for cause in 0..4 {
        let rig = Rig::new();
        let events = rig.hands.take_scene_actions().unwrap();
        rig.set("g1", Job::HoldScene("one".into()));
        rig.connect();
        rig.key("g1", Down);
        assert_eq!(events.recv_timeout(LONG).unwrap(), Hold { id: "one".into(), active: true });
        match cause {
            0 => rig.hands.hear(&ServiceEvent::Disconnected),
            1 => *lock(&rig.desk.session) = Session::Locked(2),
            2 => rig.hands.session_changed(),
            _ => rig.hands.close(),
        }
        assert_eq!(events.recv_timeout(LONG).unwrap(), Hold { id: "one".into(), active: false });
    }
}

#[test]
fn unknown_scenes_survive_file_damage_and_edits_until_explicit_cleanup() {
    let folder = Folder::new();
    fs::write(
        folder.file(),
        r#"{
  "usual":{"kb":{"g1":"nothing"}},
  "scenes":{
    "gone":{"kb":{
        "g1": {"press":"nextTrack"},
        "g2": {"macro":-},
        "g3": "usual"
    }},
    "kept":{"kb":{"g4":{"scene":"gone"},"g5":{"cycleScenes":[]},"g6":{"holdScene":"game"}}},
    "broken":false
  }
}"#,
    )
    .unwrap();
    let rig = Rig::with(folder);
    rig.hands.set_scenes(&["kept".into()]);
    rig.connect();
    assert_eq!(rig.calls(1), [offered(&[("kb", &["g1", "g4", "g6"])])]);
    rig.set("g8", Job::Nothing);
    let before = crate::storage::read(&rig.folder.0).unwrap();
    assert_eq!(before.scenes["gone"]["kb"].len(), 2);
    assert_eq!(before.scenes["kept"]["kb"].len(), 2);
    assert!(before == *rig.hands.jobs());
    rig.hands.retain_scenes(&["kept".into()]).unwrap();
    let after = crate::storage::read(&rig.folder.0).unwrap();
    assert!(!after.scenes.contains_key("gone"));
    assert!(after.scenes["kept"] == before.scenes["kept"]);
    assert!(after.usual == before.usual);
}

#[test]
fn all_jobs_are_replaced_at_once_or_not_at_all() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(Key(4)));
    rig.set("g2", Job::Press(Key(5)));
    rig.set("g3", Job::Macro { play: Play::UntilPressedAgain, steps: vec![Step::Down(Key(0xe0)), Step::Pause(60_000)] });
    rig.connect();
    for (id, change) in [("g1", Down), ("g2", Down), ("g3", Clicked)] {
        rig.key(id, change);
    }
    until(|| lock(&rig.desk.actions).len() == 3);
    let before = (fs::read(rig.folder.file()).unwrap(), rig.hands.jobs());
    let wanted = |more: serde_json::Value| -> Bindings {
        let mut all = serde_json::json!({
            "usual": {"kb": {"g1": {"press": {"key": 4}}, "g2": {"press": {"key": 6}}}, "empty": {}},
            "scenes": {"game": {"kb": {"g1": "nothing"}}, "empty": {}, "hollow": {"kb": {}}}
        });
        for (scene, layer) in more.as_object().unwrap() {
            all["scenes"][scene] = layer.clone();
        }
        serde_json::from_value(all).unwrap()
    };
    let many: serde_json::Map<_, _> = (0..crate::MAX_JOBS).map(|i| (format!("k{i}"), "nothing".into())).collect();
    for bad in [
        serde_json::json!({"one": {"kb": {"g1": {"text": ""}}}}),
        serde_json::json!({"one": {"kb": {"g1": {"open": "calc.exe"}}}}),
        serde_json::json!({"one": {"kb": {" ": "nothing"}}}),
        serde_json::json!({"one": {"k\nb": {"g1": "nothing"}}}),
        serde_json::json!({"": {"kb": {"g1": "nothing"}}}),
        serde_json::json!({"one": {"kb": many}}),
    ] {
        assert!(rig.hands.replace(wanted(bad)).is_err());
    }
    assert!(fs::read(rig.folder.file()).unwrap() == before.0 && rig.hands.jobs() == before.1);
    assert_eq!((rig.actions().len(), rig.calls(1).len()), (3, 1));

    rig.hands.replace(wanted(serde_json::json!({}))).unwrap();
    // What had its job before still has it, also in the middle of a press. Everything else lets go.
    assert_eq!(rig.actions()[3..], [up(Key(0xe0)), up(Key(5))]);
    let now = rig.hands.jobs();
    assert!(now.usual["kb"].len() == 2 && now.usual.len() == 1 && now.scenes.len() == 1, "nothing empty is kept");
    assert!(crate::storage::read(&rig.folder.0).unwrap() == *now);
    assert_eq!(rig.calls(2)[1], offered(&[("kb", &["g1", "g2"])]));
    rig.hands.replace(wanted(serde_json::json!({}))).unwrap();
    rig.key("g1", Up);
    rig.key("g2", Clicked);
    assert_eq!(rig.actions()[5..], [up(Key(4)), down(Key(6)), up(Key(6))]);
    assert_eq!(lock(&rig.client.calls).len(), 2, "the same once more changes nothing");
    assert!(rig.hands.replace_if_unchanged(Some(&before.1), Bindings::default()).is_err());
    assert!(crate::storage::read(&rig.folder.0).unwrap() == *now);
    rig.hands.replace_if_unchanged(Some(&now), Bindings::default()).unwrap();
    assert!(crate::storage::read(&rig.folder.0).unwrap() == Bindings::default());
}
