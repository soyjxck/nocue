// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use crate::{Job, MAX_FILE_BYTES, MAX_JOBS, Play, Step, lock};
use nocue_core::{
    ipc::{Adjustment, Request, ServiceEvent},
    key::{KeyChange::Clicked, KeyJobs, Press::*},
    scene::Scene,
};
use std::{fs, sync::mpsc, thread, time::Duration};

pub(super) fn offered(ids: &[(&str, &[&str])]) -> Request {
    let keys: KeyJobs = ids.iter().map(|(device, keys)| (device.to_string(), keys.iter().map(|k| k.to_string()).collect())).collect();
    Request::Hands(keys)
}

#[test]
fn every_connection_and_edit_offers_ids_only_even_for_no_assignments() {
    let rig = Rig::new();
    rig.connect();
    assert_eq!(rig.calls(1), [offered(&[])]);
    rig.set("g1", Job::Text("private text".into()));
    rig.set("g1", Job::Nothing);
    rig.set("g1", Job::Nothing);
    rig.hands.set_job("other", "side3", Some(Job::Open("https://example.com".into()))).unwrap();
    rig.hands.set_job("kb", "g1", None).unwrap();
    rig.hands.set_job("other", "side3", None).unwrap();
    assert_eq!(
        rig.calls(6),
        [
            offered(&[]),
            offered(&[("kb", &["g1"])]),
            offered(&[("kb", &["g1"])]),
            offered(&[("kb", &["g1"]), ("other", &["side3"])]),
            offered(&[("other", &["side3"])]),
            offered(&[]),
        ]
    );
    rig.hands.hear(&ServiceEvent::Disconnected);
    rig.set("g1", Job::Press(Key(4)));
    rig.key("g1", Clicked);
    rig.hands.hear(&ServiceEvent::Config(Default::default()));
    rig.hands.hear(&ServiceEvent::State(Default::default()));
    assert!(rig.actions().is_empty());
    assert_eq!(lock(&rig.client.calls).len(), 6);
    rig.connect();
    assert_eq!(rig.calls(7)[6], offered(&[("kb", &["g1"])]));
    rig.key("g1", Clicked);
    assert_eq!(rig.actions(), [down(Key(4)), up(Key(4))]);
}

#[test]
fn profiles_and_lights_change_only_the_requested_setting() {
    let rig = Rig::new();
    rig.set("g1", Job::Profile("quiet".into()));
    rig.set("g2", Job::Lights(false));
    rig.set("g3", Job::Profile("deleted".into()));
    rig.set("g4", Job::Lights(true));
    {
        let mut config = lock(&rig.client.config);
        config.lighting.brightness = 29;
        config.cooling.critical_coolant = 49.0;
    }
    let mut target = lock(&rig.client.config).clone();
    rig.connect();
    rig.key("g1", Clicked);
    rig.key("g2", Clicked);
    rig.key("g3", Clicked);
    target.cooling.active_profile_id = "quiet".into();
    target.lighting.enabled = false;
    assert_eq!(
        &rig.calls(4)[1..],
        &[
            Request::Adjust(Adjustment::Profile("quiet".into())),
            Request::Adjust(Adjustment::Lights(false)),
            Request::Adjust(Adjustment::Profile("deleted".into())),
        ]
    );
    until(|| !lock(&rig.client.config).lighting.enabled);
    assert_eq!(*lock(&rig.client.config), target);
    rig.key("g4", Clicked);
    until(|| lock(&rig.client.config).lighting.enabled);
    assert!(rig.actions().is_empty());
}

#[test]
fn each_setting_uses_its_highest_active_override_and_preserves_the_base() {
    let rig = Rig::new();
    rig.set("g1", Job::Lights(false));
    rig.set("g2", Job::Profile("max".into()));
    let mut target = lock(&rig.client.config).clone();
    target.scenes = vec![
        Scene { id: "a".into(), lighting: Some(Default::default()), profile_id: Some("quiet".into()), ..Default::default() },
        Scene { id: "b".into(), lighting: Some(Default::default()), ..Default::default() },
    ];
    *lock(&rig.client.config) = target.clone();
    rig.hands.set_scenes(&["a".into(), "b".into()]);
    rig.connect();
    rig.key("g1", Clicked);
    rig.key("g2", Clicked);
    target.scenes[1].lighting.as_mut().unwrap().enabled = false;
    target.scenes[0].profile_id = Some("max".into());
    until(|| *lock(&rig.client.config) == target);
}

#[test]
fn a_concurrent_scene_edit_cannot_be_undone_by_a_key() {
    let rig = Rig::new();
    rig.set("g1", Job::Lights(false));
    lock(&rig.client.config).scenes.push(Scene { id: "a".into(), lighting: Some(Default::default()), ..Default::default() });
    rig.hands.set_scenes(&["a".into()]);
    let (go, pause) = mpsc::channel();
    *lock(&rig.client.pause_config) = Some(pause);
    rig.connect();
    rig.key("g1", Clicked);
    assert_eq!(rig.calls(2)[1], Request::Config);
    lock(&rig.client.config).scenes[0].name = "Edited".into();
    let target = lock(&rig.client.config).clone();
    go.send(()).unwrap();
    rig.hands.set_scenes(&[]);
    assert!(matches!(rig.calls(4)[2], Request::RestoreIfUnchanged(_)));
    assert_eq!(*lock(&rig.client.config), target);
}

#[test]
fn a_blocked_service_does_not_delay_keys_or_releases_and_old_changes_die_with_the_connection() {
    let rig = Rig::new();
    rig.set("g1", Job::Lights(false));
    let (go, pause) = mpsc::channel();
    *lock(&rig.client.pause_config) = Some(pause);
    rig.hands.set_scenes(&["other".into()]);
    rig.connect();
    rig.key("g1", Clicked);
    assert_eq!(rig.calls(2)[1], Request::Config);
    rig.tap(NextTrack);
    assert_eq!(rig.actions(), [down(NextTrack), up(NextTrack)]);
    rig.hands.hear(&ServiceEvent::Disconnected);
    rig.connect();
    go.send(()).unwrap();
    assert_eq!(rig.calls(3)[2], offered(&[("kb", &["g1"])]));
    assert!(lock(&rig.client.config).lighting.enabled);
}

#[test]
fn a_program_never_takes_the_document_association_route() {
    use crate::job::{Target, target_kind};
    #[cfg(windows)]
    assert_eq!(target_kind(r"C:\apps\Example.EXE"), Some(Target::Program));
    #[cfg(windows)]
    assert_eq!(target_kind(r"C:\apps\Example.com"), Some(Target::Program));
    #[cfg(windows)]
    assert_eq!(target_kind(r"C:\book.v1\A file.txt"), Some(Target::File(".txt")));
    #[cfg(windows)]
    assert_eq!(target_kind(r"C:\book.v1\README"), Some(Target::File("")));
    assert_eq!(target_kind("https://example.org/download.exe"), Some(Target::Web));
    #[cfg(windows)]
    assert_eq!(target_kind(r"C:\apps\Example.exe. "), None);
    #[cfg(target_os = "linux")]
    {
        assert_eq!(target_kind("/apps/Example.EXE"), Some(Target::Program));
        assert_eq!(target_kind("/book.v1/A file.txt"), Some(Target::File(".txt")));
        assert_eq!(target_kind("/book.v1/README"), Some(Target::File("")));
        assert_eq!(target_kind("/apps/Example.exe. "), None);
    }
    assert_eq!(target_kind("relative.exe"), None);
    assert_eq!(target_kind("file:///C:/apps/Example.exe"), None);
}

#[test]
fn opening_passes_one_target_to_the_users_session_and_never_to_the_service() {
    let rig = Rig::new();
    #[cfg(target_os = "linux")]
    let targets = ["/apps/Example.exe", "/home/test/A file.txt", "https://example.org/?a=b#part"];
    #[cfg(windows)]
    let targets = [r"C:\Program Files\Example\Example.exe", r"C:\Users\Me\A file.txt", "https://example.org/?a=b#part"];
    for (i, target) in targets.iter().enumerate() {
        rig.set(&format!("g{i}"), Job::Open(target.to_string()));
    }
    rig.connect();
    for i in 0..targets.len() {
        rig.key(&format!("g{i}"), Clicked);
    }
    until(|| lock(&rig.desk.actions).len() >= 3);
    assert_eq!(rig.actions(), targets.map(|s| Action::Open(s.to_owned())));
    assert_eq!(rig.calls(1), [offered(&[("kb", &["g0", "g1", "g2"])])]);
}

#[test]
fn a_key_that_sticks_does_not_start_a_hundred_programs() {
    let rig = Rig::new();
    #[cfg(target_os = "linux")]
    let target = |i: usize| format!("/apps/{i}.exe");
    #[cfg(windows)]
    let target = |i: usize| format!(r"C:\apps\{i}.exe");
    for i in 0..6 {
        rig.set(&format!("g{i}"), Job::Open(target(i)));
    }
    rig.connect();
    let (go, pause) = mpsc::channel();
    *lock(&rig.desk.pause_open) = Some(pause);
    for _ in 0..50 {
        rig.key("g0", Clicked);
    }
    // It is slow to start, and only a few others wait for that.
    until(|| lock(&rig.desk.actions).len() == 1);
    for i in 1..6 {
        rig.key(&format!("g{i}"), Clicked);
    }
    rig.drain();
    go.send(()).unwrap();
    until(|| lock(&rig.desk.actions).len() == 4);
    // Those that were dropped can be tried again at once, the others a moment later.
    rig.key("g4", Clicked);
    rig.key("g5", Clicked);
    until(|| lock(&rig.desk.actions).len() == 6);
    let opened = |all: &[usize]| all.iter().map(|&i| Action::Open(target(i))).collect::<Vec<_>>();
    assert_eq!(rig.actions(), opened(&[0, 1, 2, 3, 4, 5]));
    thread::sleep(Duration::from_millis(1050));
    rig.key("g0", Clicked);
    rig.key("g0", Clicked);
    until(|| lock(&rig.desk.actions).len() == 7);
    assert_eq!(rig.actions()[6..], opened(&[0]));
}

#[test]
fn stable_camel_case_and_independent_records_round_trip() {
    let rig = Rig::new();
    let job = Job::Macro {
        steps: vec![Step::Press(NextTrack), Step::Down(Key(4)), Step::Pause(30), Step::Up(Key(4))],
        play: Play::UntilPressedAgain,
    };
    rig.set("g1", job.clone());
    let data = fs::read_to_string(rig.folder.file()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&data).unwrap(),
        serde_json::json!({"usual":{"kb":{"g1":{"macro":{"steps":[{"press":"nextTrack"},{"down":{"key":4}},{"pause":30},{"up":{"key":4}}],"play":"untilPressedAgain"}}}},"scenes":{}})
    );
    for (id, other) in [
        ("a", Job::Nothing),
        ("b", Job::Combination(vec![Key(4), Key(5)])),
        ("c", Job::Text("two\nlines".into())),
        ("d", Job::Open("https://example.org".into())),
        ("e", Job::Profile("quiet".into())),
        ("f", Job::Lights(false)),
    ] {
        rig.set(id, other);
    }
    let loaded = crate::storage::read(&rig.folder.0).unwrap();
    assert!(loaded == *rig.hands.jobs());
    assert!(loaded.usual["kb"]["g1"] == job);
    assert_eq!(fs::read_dir(&rig.folder.0).unwrap().count(), 1);
}

/// The home folder of a Linux user is often open to everybody, and a key may type a password.
#[cfg(target_os = "linux")]
#[test]
fn only_the_user_can_read_what_the_keys_do() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new();
    for text in ["secret", "another one"] {
        rig.set("g1", Job::Text(text.into()));
        assert_eq!(fs::metadata(rig.folder.file()).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn one_bad_record_including_a_syntax_or_utf8_error_never_loses_the_good_ones() {
    for broken in [
        br#"{"future":true}"#.as_slice(),
        br#"{"press":{"key":255}}"#,
        br#"{"macro":{"steps":[{"pause":60001}],"play":"once"}}"#,
        br#"{"press":"#,
        b"\xff\xfd",
    ] {
        let folder = Folder::new();
        let mut data = b"{\"usual\":{\"kb\":{\n      \"g1\": \"nothing\",\n      \"g2\": ".to_vec();
        data.extend_from_slice(broken);
        data.extend_from_slice(b",\n      \"g3\": {\"press\":\"mute\"}\n}}}\n");
        fs::write(folder.file(), data).unwrap();
        let rig = Rig::with(folder);
        rig.connect();
        assert_eq!(rig.calls(1), [offered(&[("kb", &["g1", "g3"])])]);
        rig.key("g3", Clicked);
        assert_eq!(rig.actions(), [down(Mute), up(Mute)]);
    }
}

#[test]
fn invalid_edits_and_failed_writes_do_not_publish_or_partially_replace_a_job() {
    let rig = Rig::new();
    rig.set("g1", Job::Press(NextTrack));
    rig.connect();
    let before = fs::read(rig.folder.file()).unwrap();
    assert!(rig.hands.set_job("kb", "g1", Some(Job::Text(String::new()))).is_err());
    assert_eq!(fs::read(rig.folder.file()).unwrap(), before);
    fs::remove_file(rig.folder.file()).unwrap();
    fs::create_dir(rig.folder.file()).unwrap();
    assert!(rig.hands.set_job("kb", "g1", Some(Job::Nothing)).is_err());
    fs::remove_dir(rig.folder.file()).unwrap();
    assert_eq!(fs::read_dir(&rig.folder.0).unwrap().count(), 0);
    rig.key("g1", Clicked);
    assert_eq!(rig.actions(), [down(NextTrack), up(NextTrack)]);
    assert_eq!(rig.calls(1).len(), 1);
}

#[test]
fn broken_key_files_are_refused_before_any_edit_and_a_utf8_mark_is_accepted() {
    let folder = Folder::new();
    let good = r#"{"usual":{"kb":{"g1":"nothing","g2":"nothing"}},"scenes":{}}"#;
    for bytes in [
        b"".as_slice(),
        b"[]",
        b"null",
        br#"{"usual":"lost"}"#,
        br#"{"usual":{"kb":{"g1":"nothing",}}}"#,
        br#"{"usual":{"kb":{"g1":"nothing" "g2":"nothing"}}}"#,
        b"{\"usual\":{\"\xff\":{}}}",
        good.trim_end_matches('}').as_bytes(),
    ] {
        fs::write(folder.file(), bytes).unwrap();
        assert!(matches!(crate::storage::read(&folder.0), Err(e) if e.kind() == std::io::ErrorKind::InvalidData));
        assert_eq!(fs::read(folder.file()).unwrap(), bytes);
    }
    fs::write(folder.file(), format!("\u{feff}{good}")).unwrap();
    let rig = Rig::with(folder);
    rig.set("g3", Job::Nothing);
    assert_eq!(crate::storage::read(&rig.folder.0).unwrap().usual["kb"].len(), 3);
}

#[test]
#[cfg(windows)]
fn sign_in_lock_does_not_disable_the_existing_keys() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new();
    fs::write(folder.file(), br#"{"usual":{"kb":{"g1":"nothing"}}}"#).unwrap();
    let guard = fs::OpenOptions::new().read(true).share_mode(0).open(folder.file()).unwrap();
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(guard);
    });
    let rig = Rig::with(folder);
    release.join().unwrap();
    assert!(rig.hands.jobs().usual["kb"]["g1"] == Job::Nothing);
}

#[test]
fn a_busy_settings_file_is_retried() {
    let mut attempts = 0;
    let result = crate::read_settings(|| {
        attempts += 1;
        if attempts < 3 { Err(std::io::ErrorKind::WouldBlock.into()) } else { Ok(7) }
    });
    assert_eq!(result.unwrap(), 7);
    assert_eq!(attempts, 3);
}

#[test]
fn a_file_from_the_other_platform_is_saved_without_claiming_the_key() {
    #[cfg(windows)]
    let target = "/home/me/file with spaces.txt";
    #[cfg(target_os = "linux")]
    let target = r"C:\Program Files\Test\example.exe";
    let rig = Rig::new();
    let job = Job::Open(target.into());
    rig.set("g1", job.clone());
    let jobs = crate::storage::read(&rig.folder.0).unwrap();
    assert!(jobs.usual["kb"]["g1"] == job);
    assert!(jobs.effective(&[]).1.is_empty());
    assert!(crate::job::target_kind(target).is_none());
}

#[test]
fn sizes_are_bounded_on_read_and_write() {
    let folder = Folder::new();
    fs::write(folder.file(), vec![b' '; MAX_FILE_BYTES + 1]).unwrap();
    assert!(crate::storage::read(&folder.0).is_err());
    let first = fs::read(folder.file()).unwrap();
    for (n, job) in [(MAX_JOBS + 1, Job::Nothing), (MAX_JOBS, Job::Text("x".repeat(4096)))] {
        let jobs = [("kb".to_string(), (0..n).map(|i| (format!("k{i}"), job.clone())).collect())].into();
        assert!(crate::storage::write(&folder.0, &crate::Bindings { usual: jobs, ..Default::default() }).is_err());
        assert_eq!(fs::read(folder.file()).unwrap(), first);
    }
}
