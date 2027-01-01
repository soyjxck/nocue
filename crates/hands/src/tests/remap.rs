// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use crate::{TypingMap, lock, output::Session, scan::Code};
use nocue_core::{
    ipc::ServiceEvent,
    key::KeyChange,
    state::{DeviceKind, DeviceState, SystemState},
};
use std::sync::{Arc, atomic::Ordering};

fn map() -> TypingMap {
    TypingMap::parse("Game.exe: j=Left, L=Right").unwrap()
}

fn state(rig: &Rig, connected: bool) {
    let keyboard = DeviceState {
        kind: DeviceKind::Keyboard,
        id: "kb".into(),
        name: "Keyboard".into(),
        connected,
        parent: None,
        firmware: None,
        is_tested: true,
        problem: None,
        needs_consent: false,
        cooling: None,
        zones: vec![],
        options: vec![],
        keys: vec![],
    };
    rig.hands.hear(&ServiceEvent::State(Arc::new(SystemState { devices: vec![keyboard], ..Default::default() })));
}

fn start(rig: &Rig) {
    rig.connect();
    state(rig, true);
    rig.hands.set_typing_map("kb", Some(map())).unwrap();
    assert_eq!(rig.hands.typing_map(), Ok(Some(map())));
}

fn focus(rig: &Rig) {
    *lock(&rig.desk.front) = "game.exe".into();
    until(|| *lock(&rig.desk.registered) == [0x4a, 0x4c]);
}

#[test]
fn only_unmodified_ordinary_keys_and_an_explicit_program_can_be_chosen() {
    for invalid in [
        "",
        "A=B",
        "game:A=B",
        "*.exe:A=B",
        "C:\\game.exe:A=B",
        ".exe:A=B",
        "game.exe:",
        "Explorer.exe:A=B",
        "noCUE.exe:J=K",
        "game.exe:A=A",
        "game.exe:A=B, a=C",
        "game.exe:A=B, B=C",
        "game.exe:A=B, B=A",
        "game.exe:A=B,",
        "game.exe:Win=L",
        "game.exe:Ctrl+Alt=Delete",
        "game.exe:Esc=A",
        "game.exe:A=Shift",
        "game.exe:A=F4",
        "game.exe:A=Enter",
        "game.exe:Space=A",
        "game.exe:A=VK123",
        "game.exe:Left=Right, right=left",
    ] {
        assert!(TypingMap::parse(invalid).is_err(), "{invalid}");
    }
    assert_eq!(map().program(), "game.exe");
    let many = ('A'..='Q').map(|letter| format!("{letter}=9")).collect::<Vec<_>>().join(",");
    assert!(TypingMap::parse(&format!("a.exe: {many}")).is_err());
    assert!(TypingMap::parse("a.exe: Down=0, 1=Up, A=Z").is_ok());
}

#[test]
fn no_activation_from_disk_and_no_hotkeys_except_while_the_selected_app_is_in_front() {
    let rig = Rig::new();
    assert!(rig.hands.set_typing_map("kb", Some(map())).is_err());
    rig.connect();
    assert!(rig.hands.set_typing_map("kb", Some(map())).is_err());
    state(&rig, true);
    assert_eq!(rig.hands.typing_map(), Ok(None));
    assert!(rig.hands.set_typing_map("other", Some(map())).is_err());
    rig.hands.set_typing_map("kb", Some(map())).unwrap();
    assert!(lock(&rig.desk.registered).is_empty());
    focus(&rig);
    lock(&rig.desk.pending).extend([0x41, 0x4c, 0x4a]);
    until(|| lock(&rig.desk.actions).len() >= 4);
    assert_eq!(
        rig.actions(),
        [
            Action::Input(Code::Virtual(0x27), true),
            Action::Input(Code::Virtual(0x27), false),
            Action::Input(Code::Virtual(0x25), true),
            Action::Input(Code::Virtual(0x25), false),
        ]
    );
    rig.desk.modified.store(true, Ordering::Release);
    lock(&rig.desk.pending).push_back(0x4c);
    until(|| lock(&rig.desk.pending).is_empty());
    rig.desk.elevated.store(true, Ordering::Release);
    until(|| lock(&rig.desk.registered).is_empty());
    *lock(&rig.desk.front) = "other.exe".into();
    rig.desk.elevated.store(false, Ordering::Release);
    lock(&rig.desk.pending).push_back(0x4a);
    until(|| lock(&rig.desk.pending).is_empty());
    rig.hands.set_typing_map("kb", None).unwrap();
    assert_eq!(rig.actions().len(), 4);
    assert!(!rig.folder.file().exists());
    assert!(rig.hands.jobs().usual.is_empty());
    assert_eq!(rig.calls(1), [super::service::offered(&[])]);
}

#[test]
fn lock_switch_unplug_disconnect_and_manual_stop_all_remove_every_registration() {
    for end in 0..7 {
        let rig = Rig::new();
        start(&rig);
        focus(&rig);
        match end {
            0 => *lock(&rig.desk.session) = Session::Locked(2),
            1 => *lock(&rig.desk.session) = Session::Active(3),
            2 => state(&rig, false),
            3 => rig.hands.hear(&ServiceEvent::Disconnected),
            4 => rig.hands.close(),
            5 => rig.hands.set_typing_map("kb", None).unwrap(),
            _ => rig.hands.session_changed(),
        }
        until(|| lock(&rig.desk.registered).is_empty() && rig.hands.typing_map() == Ok(None));
        assert!(lock(&rig.desk.actions).is_empty());
    }
}

#[test]
fn a_conflicting_registration_or_partial_tap_turns_the_whole_map_off() {
    for conflict in [true, false] {
        let rig = Rig::new();
        start(&rig);
        if conflict {
            *lock(&rig.desk.conflict) = Some(0x4c);
            *lock(&rig.desk.front) = "game.exe".into();
        } else {
            rig.desk.limit.store(1, Ordering::Release);
            focus(&rig);
            lock(&rig.desk.pending).push_back(0x4c);
        }
        until(|| rig.hands.typing_map().is_err());
        assert!(lock(&rig.desk.registered).is_empty());
        if conflict {
            assert!(rig.actions().is_empty());
        } else {
            assert_eq!(rig.actions(), [Action::Input(Code::Virtual(0x27), true), Action::Input(Code::Virtual(0x27), false)]);
        }
    }
}

#[test]
fn pulling_the_trigger_device_cancels_even_a_toggled_macro() {
    let rig = Rig::new();
    rig.connect();
    state(&rig, true);
    rig.set("g1", crate::parse_shortcut("toggle: Down A, 60000ms, Move -10 0").unwrap());
    rig.key("g1", KeyChange::Clicked);
    until(|| !lock(&rig.desk.actions).is_empty());
    state(&rig, false);
    let a = nocue_core::key::Press::Key(4);
    assert_eq!(rig.actions(), [down(a), up(a)]);
}
