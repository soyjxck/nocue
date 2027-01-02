// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::{Arc, atomic::Ordering};

use nocue_core::{
    config::NoCueConfig,
    ipc::ServiceEvent,
    key::{KeyChange, KeyNews},
    scene::{Cue, Scene},
    state::SystemState,
};
use nocue_hands::SceneAction;

use super::fake::{Rig, until};
use crate::lock;

fn front(name: &str) -> Cue {
    Cue::Front(name.into())
}

impl Rig {
    fn connect(&self, scenes: &[(&str, &[Cue])]) {
        self.shared.hear(&ServiceEvent::Connected);
        self.scenes(scenes);
    }

    fn scenes(&self, scenes: &[(&str, &[Cue])]) {
        let scene = |&(id, cues): &(&str, &[Cue])| Scene { id: id.into(), cues: cues.to_vec(), ..Default::default() };
        self.service.set(NoCueConfig { scenes: scenes.iter().map(scene).collect(), ..Default::default() });
        self.shared.hear(&ServiceEvent::Config(Arc::new(self.service.config())));
    }

    /// Waits until the service has heard this and nothing else.
    fn asked(&self, calls: &[&str]) {
        until(&format!("{calls:?}"), || lock(&self.service.calls).len() >= calls.len());
        assert_eq!(self.service.news(), calls);
    }

    fn state(&self) {
        self.shared.hear(&ServiceEvent::State(Arc::new(SystemState::default())));
    }
}

#[test]
fn a_program_in_front_brings_up_its_scene_and_its_keys() {
    let rig = Rig::new();
    rig.connect(&[("night", &[]), ("game", &[front("game.exe"), Cue::Locked])]);
    let watch = rig.desktop.watch();
    assert_eq!(watch.cues, [front("game.exe"), Cue::Locked]);
    watch.sees(&[]);
    rig.asked(&["CuedSince []"]);
    watch.sees(&[front("game.exe")]);
    assert_eq!(rig.keys.news(), ["connected", "[game]"], "the keys don't wait for anybody");
    rig.asked(&["CuedSince [game]"]);
    watch.sees(&[]);
    rig.asked(&["CuedSince []"]);
    assert_eq!(rig.keys.news(), ["[]"]);
    let news = KeyNews { device_id: "kb".into(), key: "g1".into(), change: KeyChange::Clicked, usual: None };
    rig.shared.hear(&ServiceEvent::Key(news));
    assert_eq!(rig.keys.news(), ["key g1"], "each key goes there once and at once");
}

#[test]
fn without_cues_nobody_watches_and_nobody_asks() {
    let rig = Rig::new();
    rig.connect(&[]);
    for _ in 0..5 {
        rig.state();
    }
    rig.scenes(&[("night", &[Cue::Daily { from: 1, until: 2 }])]);
    rig.asked(&["CuedSince []"]);
    assert!(lock(&rig.desktop.watches).is_empty());
    rig.scenes(&[("night", &[Cue::Dark])]);
    let watch = rig.desktop.watch();
    rig.scenes(&[("night", &[Cue::Dark]), ("other", &[Cue::Locked])]);
    assert!(watch.is_over.load(Ordering::Acquire), "there is one at a time");
    rig.desktop.watch().sees(&[Cue::Locked]);
    rig.asked(&["CuedSince [other]"]);
    // The one before has a last word, and nobody listens any more.
    watch.sees(&[Cue::Dark]);
    rig.scenes(&[]);
    assert!(rig.desktop.watch().is_over.load(Ordering::Acquire));
    rig.asked(&["CuedSince []"]);
    assert_eq!(rig.keys.news(), ["connected", "[other]", "[]"]);
}

#[test]
fn keys_choose_and_hold_scenes_also_while_the_service_is_busy() {
    let rig = Rig::new();
    rig.connect(&[("a", &[]), ("b", &[])]);
    rig.asked(&["CuedSince []"]);
    rig.keys.news();
    let busy = lock(&rig.service.busy);
    for action in [
        SceneAction::Hold { id: "b".into(), active: true },
        SceneAction::Hold { id: "b".into(), active: false },
        SceneAction::Choose("a".into()),
        SceneAction::Choose("gone".into()),
    ] {
        rig.actions.send(action).unwrap();
    }
    until("the keys to follow", || lock(&rig.keys.heard).len() >= 3);
    assert_eq!(rig.keys.news(), ["[b]", "[]", "[a]"]);
    drop(busy);
    rig.asked(&["CuedSince [b]", "CuedSince []", "ChooseScene a"]);
    assert_eq!(rig.service.config().scene.id.as_deref(), Some("a"));
}

#[test]
fn what_was_meant_for_a_lost_connection_is_never_sent() {
    let rig = Rig::new();
    rig.connect(&[("a", &[Cue::Locked]), ("b", &[])]);
    let watch = rig.desktop.watch();
    let busy = lock(&rig.service.busy);
    watch.sees(&[Cue::Locked]);
    until("the first request", || !lock(&rig.service.calls).is_empty());
    watch.sees(&[]);
    rig.actions.send(SceneAction::Choose("b".into())).unwrap();
    until("the choice", || lock(&rig.keys.heard).last().is_some_and(|on| on == "[b]"));
    rig.shared.hear(&ServiceEvent::Disconnected);
    watch.sees(&[Cue::Locked]);
    rig.shared.hear(&ServiceEvent::Connected);
    drop(busy);
    rig.asked(&["CuedSince [a]", "CuedSince [a]"]);
    assert_eq!(rig.service.config().scene.id, None);
    assert_eq!(rig.keys.news(), ["connected", "[a]", "[]", "[b]", "disconnected", "[a]", "connected"]);
}

#[test]
fn nothing_happens_after_the_end() {
    let rig = Rig::new();
    rig.connect(&[("a", &[Cue::Locked])]);
    let watch = rig.desktop.watch();
    watch.sees(&[]);
    rig.asked(&["CuedSince []"]);
    rig.keys.news();
    rig.shared.close();
    assert!(watch.is_over.load(Ordering::Acquire));
    watch.sees(&[Cue::Locked]);
    let _ = rig.actions.send(SceneAction::Hold { id: "a".into(), active: true });
    rig.scenes(&[("a", &[Cue::Dark])]);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!((rig.keys.news(), rig.service.news(), lock(&rig.desktop.watches).len()), (vec!["closed".to_owned()], vec![], 1));
}

#[test]
fn if_nobody_can_watch_the_other_ways_to_a_scene_still_work() {
    let rig = Rig::new();
    rig.desktop.is_blind.store(true, Ordering::Release);
    rig.connect(&[("a", &[Cue::Locked])]);
    rig.asked(&["CuedSince []"]);
    rig.actions.send(SceneAction::Hold { id: "a".into(), active: true }).unwrap();
    rig.asked(&["CuedSince [a]"]);
}

#[test]
fn everything_ends_with_its_owner() {
    let rig = Rig::new();
    rig.connect(&[("a", &[Cue::Locked])]);
    let (watch, weak) = (rig.desktop.watch(), Arc::downgrade(&rig.shared));
    drop(rig);
    until("everybody to let go", || weak.strong_count() == 0);
    assert!(watch.is_over.load(Ordering::Acquire));
    watch.sees(&[Cue::Locked]);
}
