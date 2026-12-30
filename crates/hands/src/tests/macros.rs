// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use crate::{Job, MAX_COMBINATION, MAX_PAUSE_MS, MAX_STEPS, MAX_TEXT_UNITS, Play, Step, lock, output::Session, scan::Code};
use nocue_core::{
    ipc::ServiceEvent,
    key::{KeyChange::*, Press::*},
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn job(play: Play, steps: Vec<Step>) -> Job {
    Job::Macro { steps, play }
}

#[test]
fn one_pass_types_each_step_and_releases_any_remaining_keys() {
    let rig = Rig::new();
    rig.set(
        "g1",
        job(
            Play::Once,
            vec![
                Step::Down(Key(0xe0)),
                Step::Press(Key(6)),
                Step::Up(Key(0xe0)),
                Step::Combination(vec![Key(0xe1), Key(4)]),
                Step::Text("x".into()),
                Step::Down(Key(5)),
            ],
        ),
    );
    rig.connect();
    rig.key("g1", Down);
    rig.key("g1", Up);
    until(|| lock(&rig.desk.actions).len() >= 12);
    assert_eq!(
        rig.actions(),
        [
            down(Key(0xe0)),
            down(Key(6)),
            up(Key(6)),
            up(Key(0xe0)),
            down(Key(0xe1)),
            down(Key(4)),
            up(Key(4)),
            up(Key(0xe1)),
            Action::Input(Code::Unicode(120), true),
            Action::Input(Code::Unicode(120), false),
            down(Key(5)),
            up(Key(5)),
        ]
    );
}

#[test]
fn long_text_yields_between_complete_unicode_characters_and_stops_at_disconnect() {
    for disconnect in [true, false] {
        let rig = Rig::new();
        let (go, pause) = std::sync::mpsc::channel();
        *lock(&rig.desk.pause_input) = Some(pause);
        let text = format!("{}{}", "a".repeat(31), "🐈".repeat(70));
        rig.set("g1", job(Play::Once, vec![Step::Text(text.clone())]));
        rig.connect();
        rig.key("g1", Clicked);
        until(|| !lock(&rig.desk.actions).is_empty());
        if disconnect {
            rig.hands.hear(&ServiceEvent::Disconnected);
        } else {
            rig.tap(NextTrack);
        }
        go.send(()).unwrap();
        let mut expected = Vec::new();
        for (i, c) in text.chars().enumerate() {
            if i == 32 {
                if disconnect {
                    break;
                }
                expected.extend([down(NextTrack), up(NextTrack)]);
            }
            for &u in c.encode_utf16(&mut [0; 2]).iter() {
                expected.push(Action::Input(Code::Unicode(u), true));
                expected.push(Action::Input(Code::Unicode(u), false));
            }
        }
        until(|| lock(&rig.desk.actions).len() >= expected.len());
        assert_eq!(rig.actions(), expected);
    }
}

#[test]
fn a_long_pause_cannot_hold_up_another_key_or_a_disconnect() {
    for play in [Play::Once, Play::WhileHeld, Play::UntilPressedAgain] {
        let rig = Rig::new();
        rig.set("g1", job(play, vec![Step::Down(Key(4)), Step::Pause(MAX_PAUSE_MS), Step::Press(Key(6))]));
        rig.connect();
        rig.key("g1", Down);
        until(|| !lock(&rig.desk.actions).is_empty());
        rig.tap(NextTrack);
        assert_eq!(rig.actions(), [down(Key(4)), down(NextTrack), up(NextTrack)]);
        rig.hands.hear(&ServiceEvent::Disconnected);
        rig.connect();
        assert_eq!(rig.actions(), [down(Key(4)), down(NextTrack), up(NextTrack), up(Key(4))]);
    }
}

#[test]
fn while_held_and_toggle_stop_on_their_own_events() {
    for play in [Play::WhileHeld, Play::UntilPressedAgain] {
        let rig = Rig::new();
        rig.set("g1", job(play, vec![Step::Press(Key(4))]));
        rig.connect();
        rig.key("g1", Down);
        if play == Play::UntilPressedAgain {
            rig.key("g1", Up);
        }
        until(|| lock(&rig.desk.actions).len() >= 4);
        rig.key("g1", if play == Play::WhileHeld { Up } else { Down });
        rig.key("g1", Up);
        let stopped = rig.actions();
        assert!(stopped.as_chunks::<2>().0.iter().all(|pair| pair == &[down(Key(4)), up(Key(4))]));
        thread::sleep(Duration::from_millis(75));
        assert_eq!(rig.actions(), stopped);
    }
}

#[test]
fn a_clicked_dial_plays_while_held_once_and_can_toggle_a_repeat() {
    let rig = Rig::new();
    rig.set("g1", job(Play::WhileHeld, vec![Step::Press(Key(4))]));
    rig.set("g2", job(Play::UntilPressedAgain, vec![Step::Down(Key(5)), Step::Pause(MAX_PAUSE_MS)]));
    rig.connect();
    rig.key("g1", Clicked);
    rig.key("g2", Clicked);
    until(|| lock(&rig.desk.actions).len() >= 3);
    rig.key("g2", Clicked);
    thread::sleep(Duration::from_millis(60));
    assert_eq!(rig.actions(), [down(Key(4)), up(Key(4)), down(Key(5)), up(Key(5))]);
}

#[test]
fn a_final_pause_actually_holds_the_key_and_two_macros_progress_independently() {
    let rig = Rig::new();
    rig.set("g1", job(Play::Once, vec![Step::Down(Key(4)), Step::Pause(80)]));
    rig.set("g2", job(Play::Once, vec![Step::Press(Key(5))]));
    rig.connect();
    let start = Instant::now();
    rig.key("g1", Clicked);
    rig.key("g2", Clicked);
    until(|| lock(&rig.desk.actions).len() >= 4);
    assert!(start.elapsed() >= Duration::from_millis(80));
    assert_eq!(rig.actions(), [down(Key(4)), down(Key(5)), up(Key(5)), up(Key(4))]);
}

#[test]
fn a_lock_reassignment_and_session_switch_cancel_running_macros() {
    for cause in 0..3 {
        let rig = Rig::new();
        rig.set("g1", job(Play::UntilPressedAgain, vec![Step::Down(Key(5)), Step::Pause(MAX_PAUSE_MS)]));
        rig.connect();
        rig.key("g1", Clicked);
        until(|| lock(&rig.desk.actions).len() == 1);
        match cause {
            0 => *lock(&rig.desk.session) = Session::Locked(2),
            1 => *lock(&rig.desk.session) = Session::Active(3),
            _ => rig.set("g1", Job::Nothing),
        }
        until(|| lock(&rig.desk.actions).len() == 2);
        assert_eq!(rig.actions(), [down(Key(5)), up(Key(5))]);
    }
}

#[test]
fn limits_are_checked_before_saving_or_sending() {
    let rig = Rig::new();
    rig.connect();
    for invalid in [
        Job::Press(Key(0)),
        Job::Combination(vec![]),
        Job::Combination(vec![Key(0x31), Key(0x32)]),
        Job::Combination((4..).take(MAX_COMBINATION + 1).map(Key).collect()),
        Job::Text(String::new()),
        Job::Text("x".repeat(MAX_TEXT_UNITS + 1)),
        Job::Text("a\0b".into()),
        Job::Open("not a path".into()),
        Job::Open("https://".into()),
        Job::Open("other:command".into()),
        Job::Profile(" ".into()),
        job(Play::Once, vec![]),
        job(Play::WhileHeld, vec![Step::Press(Key(4)); MAX_STEPS + 1]),
        job(Play::Once, vec![Step::Pause(MAX_PAUSE_MS + 1)]),
        job(Play::Once, vec![Step::Pause(MAX_PAUSE_MS); 6]),
        job(Play::Once, vec![Step::Press(Key(2))]),
        job(Play::Once, vec![Step::Up(Key(4))]),
        job(Play::Once, vec![Step::Down(Key(4)); 2]),
        job(Play::Once, vec![Step::Text("👋".repeat(MAX_TEXT_UNITS / 2)), Step::Text("x".into())]),
    ] {
        assert!(rig.hands.set_job("kb", "g1", Some(invalid)).is_err());
    }
    assert!(rig.hands.jobs().usual.is_empty());
    assert!(!rig.folder.file().exists());
    assert_eq!(rig.calls(1).len(), 1);
    assert!(job(Play::Once, vec![Step::Pause(MAX_PAUSE_MS); 5]).validate().is_ok());
    assert!(job(Play::Once, vec![Step::Press(Key(4)); MAX_STEPS]).validate().is_ok());
    assert!(Job::Text("💡".repeat(MAX_TEXT_UNITS / 2)).validate().is_ok());
}
