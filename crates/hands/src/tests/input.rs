// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use crate::{
    Job, lock,
    output::Session,
    scan::{Code, code},
    scan_code,
};
use nocue_core::{
    ipc::ServiceEvent,
    key::{
        KeyChange::*,
        Press::{self, *},
    },
};
use std::{sync::atomic::Ordering, thread};

#[test]
#[cfg(windows)]
fn windows_records_have_the_correct_scan_virtual_and_unicode_flags() {
    use crate::output::Stroke;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    };
    for (key, vk, scan, flags) in [
        (code(Key(4)).unwrap(), 0, 0x1e, KEYEVENTF_SCANCODE),
        (code(Key(0xe4)).unwrap(), 0, 0x1d, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY),
        (code(Mute).unwrap(), 0xad, 0, KEYBD_EVENT_FLAGS::default()),
        (Code::Unicode(0x1234), 0, 0x1234, KEYEVENTF_UNICODE),
    ] {
        for down in [true, false] {
            let data = crate::native::keyboard(Stroke { key, down });
            assert_eq!(data.wVk.0, vk);
            assert_eq!(data.wScan, scan);
            assert_eq!(data.dwFlags, if down { flags } else { flags | KEYEVENTF_KEYUP });
        }
    }
}

#[test]
fn all_usb_keyboard_usages_including_the_extended_keys() {
    // Independent order, by PC scan position in each keyboard row.
    // Microsoft Keyboard Input Overview, Scan Codes, usage page 07.
    let mut expected = [None; 256];
    let mut row = |first: u32, usages: &[u8]| {
        for (i, &usage) in usages.iter().enumerate() {
            assert!(expected[usize::from(usage)].replace(first + i as u32).is_none());
        }
    };
    row(0x01, &[0x29, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x2e, 0x2a, 0x2b]);
    row(0x10, &[0x14, 0x1a, 0x08, 0x15, 0x17, 0x1c, 0x18, 0x0c, 0x12, 0x13, 0x2f, 0x30, 0x28, 0xe0]);
    row(0x1e, &[0x04, 0x16, 0x07, 0x09, 0x0a, 0x0b, 0x0d, 0x0e, 0x0f, 0x33, 0x34, 0x35, 0xe1, 0x31]);
    row(0x2b, &[0x32]);
    row(0x2c, &[0x1d, 0x1b, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xe5, 0x55, 0xe2, 0x2c, 0x39]);
    row(0x3b, &[0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x53, 0x47]);
    row(0x47, &[0x5f, 0x60, 0x61, 0x56, 0x5c, 0x5d, 0x5e, 0x57, 0x59, 0x5a, 0x5b, 0x62, 0x63]);
    row(0x56, &[0x64, 0x44, 0x45, 0x67]);
    row(0x5c, &[0x8c]);
    row(0x64, &[0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72]);
    row(0x70, &[0x88, 0x91, 0x90, 0x87]);
    row(0x76, &[0x73, 0x93, 0x92, 0x8a]);
    row(0x76, &[0x94]);
    row(0x7b, &[0x8b]);
    row(0x7d, &[0x89, 0x85]);
    row(0xe01c, &[0x58, 0xe4]);
    row(0xe035, &[0x54]);
    row(0xe037, &[0x46, 0xe6]);
    row(0xe047, &[0x4a, 0x52, 0x4b]);
    row(0xe04b, &[0x50]);
    row(0xe04d, &[0x4f]);
    row(0xe04f, &[0x4d, 0x51, 0x4e, 0x49, 0x4c]);
    row(0xe05b, &[0xe3, 0xe7, 0x65, 0x66]);
    row(0xe11d45, &[0x48]);
    for hid in u8::MIN..=u8::MAX {
        let scan = expected[usize::from(hid)];
        assert_eq!(scan_code(hid), scan);
        let typed = scan.map(|n| if n == 0xe11d45 { Code::Virtual(0x13) } else { Code::Scan { code: n as u8, extended: n >= 0xe000 } });
        assert_eq!(code(Key(hid)), typed);
        assert_eq!(Job::Press(Key(hid)).validate().is_ok(), scan.is_some());
    }
    for (vk, p) in (0xad..=0xb3).zip([Mute, VolumeDown, VolumeUp, NextTrack, PreviousTrack, StopMedia, PlayPause]) {
        assert_eq!(code(p), Some(Code::Virtual(vk)));
    }
}

#[test]
fn ordered_usual_keys_and_replacements_share_one_worker() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(Key(4)));
    rig.set("g2", Job::Nothing);
    rig.tap(PlayPause);
    rig.connect();
    rig.news("kb", "g1", Down, Some(NextTrack));
    rig.news("kb", "g1", Down, Some(NextTrack));
    rig.news("kb", "g2", Clicked, Some(PreviousTrack));
    rig.tap(Key(0x1e));
    rig.news("kb", "g1", Up, None);
    rig.news("kb", "g1", Up, None);
    rig.tap(PlayPause);
    rig.tap(Key(0));
    rig.key("unassigned", Clicked);
    assert_eq!(rig.actions(), [down(Key(4)), down(Key(0x1e)), up(Key(0x1e)), up(Key(4)), down(PlayPause), up(PlayPause)]);
    let threads = lock(&rig.desk.threads);
    assert_ne!(threads[0], thread::current().id());
    assert!(threads.iter().all(|id| *id == threads[0]));
}

#[test]
fn modifiers_shared_by_other_keys_stay_down_until_the_last_owner_leaves() {
    let rig = Rig::new();
    rig.set("g1", Job::Combination(vec![Key(0xe0), Key(0xe1), Key(0x1d)]));
    rig.set("g2", Job::Combination(vec![Key(0xe0), Key(4)]));
    rig.connect();
    rig.key("g1", Down);
    rig.key("g2", Down);
    rig.key("g1", Up);
    assert_eq!(rig.actions(), [down(Key(0xe0)), down(Key(0xe1)), down(Key(0x1d)), down(Key(4)), up(Key(0x1d)), up(Key(0xe1))]);
    rig.hands.set_job("kb", "g2", None).unwrap();
    rig.key("g2", Up);
    assert_eq!(&rig.actions()[6..], &[up(Key(4)), up(Key(0xe0))]);
}

#[test]
fn unicode_sends_both_halves_of_a_surrogate_pair_and_recovers_short_writes() {
    let rig = Rig::new();
    rig.set("g1", Job::Text("é🐈".into()));
    rig.connect();
    rig.key("g1", Clicked);
    let mut expected = Vec::new();
    for u in [0xe9, 0xd83d, 0xdc08] {
        expected.push(Action::Input(Code::Unicode(u), true));
        expected.push(Action::Input(Code::Unicode(u), false));
    }
    assert_eq!(rig.actions(), expected);
    rig.desk.limit.store(1, Ordering::Release);
    rig.key("g1", Clicked);
    assert_eq!(&rig.actions()[6..], &expected[..2]);
}

#[test]
fn volume_uses_windows_first_and_the_endpoint_only_when_necessary() {
    let rig = Rig::new();
    rig.connect();
    for key in [VolumeUp, VolumeDown, Mute] {
        rig.tap(key);
    }
    assert_eq!(rig.actions(), [down(VolumeUp), up(VolumeUp), down(VolumeDown), up(VolumeDown), down(Mute), up(Mute)]);
    rig.desk.elevated.store(true, Ordering::Release);
    rig.news("kb", "mute", Down, Some(Mute));
    rig.news("kb", "mute", Up, Some(Mute));
    rig.tap(VolumeDown);
    rig.drain();
    rig.desk.elevated.store(false, Ordering::Release);
    rig.desk.limit.store(0, Ordering::Release);
    rig.tap(VolumeUp);
    rig.tap(StopMedia);
    assert_eq!(&rig.actions()[6..], &[Action::Volume(Mute), Action::Volume(VolumeDown), Action::Volume(VolumeUp)]);
}

#[test]
fn only_held_volume_presses_repeat_and_release_once() {
    for (session, elevated, endpoint) in
        [(Session::Active(2), false, false), (Session::Locked(2), false, true), (Session::Active(2), true, true)]
    {
        let rig = Rig::new();
        *lock(&rig.desk.session) = session;
        rig.desk.elevated.store(elevated, Ordering::Release);
        rig.set("g1", Job::Press(VolumeDown));
        rig.connect();
        rig.news("kb", "mute", Down, Some(Mute));
        rig.key("g1", Down);
        let step = if endpoint { Action::Volume(VolumeDown) } else { down(VolumeDown) };
        until(|| lock(&rig.desk.actions).iter().filter(|a| **a == step).count() >= 3);
        rig.key("g1", Up);
        rig.key("mute", Up);
        let actions = rig.actions();
        let mute = if endpoint { Action::Volume(Mute) } else { down(Mute) };
        assert_eq!(actions.iter().filter(|a| **a == mute).count(), 1);
        assert_eq!(actions.iter().filter(|a| **a == up(VolumeDown)).count(), usize::from(!endpoint));
        thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(rig.actions(), actions);
    }
}

#[test]
fn locked_allows_only_volume_and_a_different_console_gets_nothing() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(VolumeDown));
    rig.set("g2", Job::Open("https://example.com".into()));
    rig.set("g3", Job::Text("hello".into()));
    rig.set("g4", Job::Lights(false));
    rig.connect();
    *lock(&rig.desk.session) = Session::Locked(2);
    for key in ["g1", "g2", "g3", "g4"] {
        rig.key(key, Clicked);
    }
    rig.tap(Key(4));
    rig.tap(PlayPause);
    rig.tap(Mute);
    rig.drain();
    *lock(&rig.desk.session) = Session::Away;
    rig.tap(VolumeUp);
    rig.tap(Key(4));
    assert_eq!(rig.actions(), [Action::Volume(VolumeDown), Action::Volume(Mute)]);
    assert_eq!(rig.calls(1).len(), 1);
}

fn hold(rig: &Rig, key: Press) {
    rig.set("g1", Job::Combination(vec![Key(0xe0), key]));
    rig.connect();
    rig.key("g1", Down);
    assert_eq!(rig.actions(), [down(Key(0xe0)), down(key)]);
}

#[test]
fn every_kind_of_ending_releases_in_reverse_order_without_an_up_event() {
    for end in 0..9 {
        let rig = Rig::new();
        hold(&rig, Key(4));
        let desk = rig.desk.clone();
        match end {
            0 => rig.hands.hear(&ServiceEvent::Disconnected),
            1 => rig.hands.hear(&ServiceEvent::VersionMismatch),
            2 => rig.hands.hear(&ServiceEvent::Connected),
            3 => *lock(&desk.session) = Session::Locked(2),
            4 => *lock(&desk.session) = Session::Away,
            5 => *lock(&desk.session) = Session::Active(3),
            6 => rig.hands.session_changed(),
            7 => rig.hands.close(),
            _ => drop(rig),
        }
        until(|| lock(&desk.actions).len() >= 4);
        assert_eq!(*lock(&desk.actions), [down(Key(0xe0)), down(Key(4)), up(Key(4)), up(Key(0xe0))]);
    }
}

#[test]
fn blocked_releases_are_retried_after_unlock() {
    let rig = Rig::new();
    hold(&rig, Key(4));
    rig.desk.limit.store(0, Ordering::Release);
    *lock(&rig.desk.session) = Session::Locked(2);
    rig.tap(Mute);
    assert_eq!(rig.actions().last(), Some(&Action::Volume(Mute)));
    rig.desk.limit.store(usize::MAX, Ordering::Release);
    *lock(&rig.desk.session) = Session::Active(2);
    until(|| lock(&rig.desk.actions).len() == 5);
    assert_eq!(&rig.actions()[3..], &[up(Key(4)), up(Key(0xe0))]);
}
