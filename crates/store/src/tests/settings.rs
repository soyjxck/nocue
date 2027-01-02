// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{ConfigRules, CoolingProfile, NoCueConfig},
    state::AlertLevel,
    store::{Settings, SettingsStore},
};

use super::{Gate, Place, ms, no_log, until};
use crate::{DataFolder, FileSettings};

/// As much of the engine's rules as the store needs.
#[derive(Default)]
struct Rules {
    gate: Option<Arc<Gate>>,
}

impl ConfigRules for Rules {
    fn normalize(&self, mut config: NoCueConfig) -> NoCueConfig {
        assert_ne!(config.lighting.brightness, 255, "a mistake in the rules");
        config.lighting.brightness = config.lighting.brightness.min(100);
        config
    }

    fn to_json(&self, config: &NoCueConfig) -> String {
        serde_json::to_string(config).unwrap()
    }

    fn parse(&self, json: &str) -> Result<NoCueConfig, String> {
        if let Some(gate) = &self.gate {
            gate.pass();
        }
        match serde_json::from_str::<NoCueConfig>(json) {
            Ok(config) if config.version > 1 => Err("These settings are from a newer noCUE.".into()),
            Ok(config) => Ok(self.normalize(config)),
            Err(_) => Err("These settings are damaged.".into()),
        }
    }
}

fn open(folder: Option<Arc<DataFolder>>) -> FileSettings {
    let settings = FileSettings::open(folder, Arc::new(Rules::default()), no_log());
    assert!(settings.wait_ready(super::LONG));
    settings
}

fn load(place: &Place) -> FileSettings {
    open(Some(place.folder()))
}

fn brightness(settings: &Settings) -> u8 {
    settings.config.lighting.brightness
}

fn set(settings: &FileSettings, brightness: u8) -> Result<Settings, String> {
    settings.update(&|config| config.lighting.brightness = brightness)
}

fn code(settings: &FileSettings) -> Option<String> {
    settings.current().problem.map(|problem| problem.code)
}

#[test]
fn checked_restore_does_not_write_a_stale_preview_or_touch_the_previous_copy() {
    let place = Place::new();
    let settings = load(&place);
    let reviewed = Rules::default().to_json(&settings.current().config);
    set(&settings, 50).unwrap();
    let current = place.read("config.json");
    let before = place.names();
    let change = |config: &mut NoCueConfig| config.lighting.brightness = 90;
    assert_eq!(settings.update_if_unchanged(reviewed.as_bytes(), &|_| {}, &change).unwrap_err(), nocue_core::ipc::RESTORE_CONFLICT);
    assert_eq!(place.read("config.json"), current);
    assert_eq!(place.names(), before);
    assert_eq!(brightness(&settings.current()), 50);
    assert_eq!(brightness(&settings.update_if_unchanged(current.as_bytes(), &|_| {}, &change).unwrap()), 90);
    assert_eq!(place.read("config.bak"), current);
}

#[test]
fn a_change_is_saved_and_what_it_replaced_is_kept() {
    let place = Place::new();
    let settings = load(&place);
    let first = settings.current();
    assert!(first.usable && first.problem.is_none() && *first.config == NoCueConfig::default());
    assert!(place.names().is_empty());
    for value in [5, 20, 255 - 1] {
        assert_eq!(brightness(&set(&settings, value).unwrap()), value.min(100));
    }
    assert_eq!(place.names(), ["config.bak", "config.json"]);
    assert_eq!(brightness(&load(&place).current()), 100);
    assert!(place.read("config.bak").contains(r#""brightness":20"#));

    // Nothing changes, so nothing is written, nobody is told, and the backup stays what it is.
    let before = settings.current();
    assert!(Arc::ptr_eq(&set(&settings, 100).unwrap().config, &before.config));
    assert!(place.read("config.bak").contains(r#""brightness":20"#));
}

#[test]
fn damaged_settings_give_way_to_the_backup_and_never_replace_it() {
    let place = Place::new();
    let settings = load(&place);
    for value in [20, 99] {
        set(&settings, value).unwrap();
    }
    // In the last one, a broken letter makes a setting look like one that nobody knows.
    let damages = [&b"{"[..], b"", b"\xFF\xFE\0", br#"{"version":999}"#, br#"{"lighting":{"brightness":255}}"#, b"{\"\xFFighting\":{}}"];
    for damage in damages {
        place.write("config.json", damage);
        let recovered = load(&place);
        let now = recovered.current();
        assert_eq!((now.usable, brightness(&now), code(&recovered).as_deref()), (true, 20, Some("config-backup")));
        assert_eq!(now.problem.unwrap().level, AlertLevel::Warning);
        assert!(set(&recovered, 40).unwrap().problem.is_none());
        assert_eq!(brightness(&load(&place).current()), 40);
        assert!(place.read("config.bak").contains(r#""brightness":20"#), "the good backup is gone");
        // It may be from a newer noCUE, or have something in it that can be saved.
        assert_eq!(fs::read(place.path("config.damaged")).unwrap(), damage);
    }
    fs::remove_file(place.path("config.json")).unwrap();
    assert_eq!(code(&load(&place)).as_deref(), Some("config-backup"));
}

#[test]
fn with_nothing_to_read_cooling_is_not_trusted_until_the_user_saves_it() {
    let place = Place::new();
    place.write("config.json", "bad");
    place.write("config.bak", "worse");
    let settings = load(&place);
    let now = settings.current();
    assert_eq!((now.usable, code(&settings).as_deref()), (false, Some("config-invalid")));
    assert_eq!((now.problem.unwrap().level, &*now.config), (AlertLevel::Critical, &NoCueConfig::default()));

    // A colour, a picture or nothing at all says nothing about the pump. If it were saved, the next start would find nothing wrong.
    for change in [&(|config: &mut NoCueConfig| config.lighting.brightness = 7) as &dyn Fn(&mut NoCueConfig), &|_| {}] {
        assert!(settings.update(change).unwrap_err().contains("cooling profile first"));
        assert_eq!(code(&settings).as_deref(), Some("config-invalid"));
        assert!(!load(&place).current().usable);
    }
    // Cooling does, even if it is the same as before.
    let same = settings.current().config.cooling.clone();
    let after = settings.update(&|config| config.cooling = same.clone()).unwrap();
    assert!(after.usable && after.problem.is_none());
    assert_eq!(brightness(&set(&settings, 7).unwrap()), 7);
    assert!(load(&place).current().usable);
}

#[test]
#[cfg(windows)]
fn a_file_in_use_at_the_start_does_not_bring_old_settings_back() {
    let place = Place::new();
    let settings = load(&place);
    for value in [20, 99] {
        set(&settings, value).unwrap();
    }
    let hold = || fs::OpenOptions::new().read(true).share_mode(0).open(place.path("config.json")).unwrap();
    let held = hold();
    let settings = FileSettings::open(Some(place.folder()), Arc::new(Rules::default()), no_log());
    assert!(!settings.wait_ready(ms(300)) && !settings.current().usable);
    drop(held);
    assert!(settings.wait_ready(super::LONG));
    assert_eq!((code(&settings), brightness(&settings.current())), (None, 99));

    // Somebody who never lets go. The backup is better than nothing, and what is in the file is not lost.
    let held = hold();
    let settings = FileSettings::with(Some(place.folder()), Arc::new(Rules::default()), no_log(), ms(400));
    assert!(settings.wait_ready(super::LONG));
    assert_eq!((code(&settings).as_deref(), brightness(&settings.current())), (Some("config-busy"), 20));
    drop(held);
    until("latest settings after the lock is released", || code(&settings).is_none());
    assert_eq!(brightness(&settings.current()), 99);

    // A user save from the temporary backup wins over a scheduled retry.
    let held = hold();
    let settings = FileSettings::with(Some(place.folder()), Arc::new(Rules::default()), no_log(), ms(400));
    assert!(settings.wait_ready(super::LONG));
    assert_eq!(code(&settings).as_deref(), Some("config-busy"));
    drop(held);
    set(&settings, 30).unwrap();
    assert!(place.read("config.damaged").contains(r#""brightness":99"#));
    assert_eq!(brightness(&load(&place).current()), 30);
}

#[test]
fn a_save_that_fails_changes_nothing() {
    let place = Place::new();
    let settings = load(&place);
    set(&settings, 30).unwrap();
    set(&settings, 60).unwrap();
    let before = settings.current();
    let same = |settings: &FileSettings| Arc::ptr_eq(&settings.current().config, &before.config);
    #[cfg(windows)]
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(place.path("config.json")).unwrap();
    #[cfg(target_os = "linux")]
    let held = place.block("config.json");
    let error = set(&settings, 90).unwrap_err();
    assert!(error.contains("free space") && same(&settings), "{error}");
    drop(held);
    assert_eq!(place.names(), ["config.bak", "config.json"]);
    assert!(place.read("config.bak").contains(r#""brightness":30"#), "the backup is not a backup any more");
    assert!(settings.update(&|config| config.screen.media_id = Some("../config".into())).is_err() && same(&settings));
    let long = "x".repeat(1024 * 1024);
    let error = settings.update(&|config| config.cooling.active_profile_id = long.clone()).unwrap_err();
    assert!(error.contains("too large") && same(&settings), "{error}");
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| set(&settings, 255)));
    assert!(crash.is_err() && same(&settings));

    assert_eq!(brightness(&load(&place).current()), 60);
    assert!(!place.names().contains(&"config.new".into()));
    assert_eq!(brightness(&set(&settings, 90).unwrap()), 90);
}

#[test]
fn without_a_folder_there_are_defaults_and_a_warning() {
    let settings = open(None);
    assert!(!settings.current().usable);
    assert_eq!(code(&settings).as_deref(), Some("config-unavailable"));
    assert!(set(&settings, 5).unwrap_err().contains("not available"));
    assert_eq!(brightness(&settings.current()), 100);
}

#[test]
fn a_file_that_is_too_long_is_not_read() {
    let place = Place::new();
    fs::File::create(place.path("config.json")).unwrap().set_len(1024 * 1024 + 1).unwrap();
    assert_eq!(code(&load(&place)).as_deref(), Some("config-invalid"));
}

#[test]
fn wherever_a_save_is_cut_short_the_next_start_finds_good_settings() {
    let place = Place::new();
    let settings = load(&place);
    set(&settings, 10).unwrap();
    set(&settings, 20).unwrap();
    let (current, last) = (place.path("config.json"), place.path("config.last"));
    let whole = place.read("config.json").replace(":20", ":30");
    let steps: [(&dyn Fn(), u8); 4] = [
        (&|| place.write("config.new", r#"{"lighting":{"brigh"#), 20),
        (&|| place.write("config.new", &whole), 20),
        (&|| fs::hard_link(&current, &last).unwrap(), 20),
        (&|| fs::rename(place.path("config.new"), &current).unwrap(), 30),
    ];
    for (step, expected) in steps {
        step();
        let found = load(&place);
        assert!(found.current().problem.is_none() && brightness(&found.current()) == expected);
        assert!(place.read("config.bak").contains(r#""brightness":10"#));
    }
    // From here a save works as ever, and cleans up.
    set(&load(&place), 40).unwrap();
    assert_eq!(brightness(&load(&place).current()), 40);
    assert!(place.read("config.bak").contains(r#""brightness":30"#));
    assert_eq!(place.names(), ["config.bak", "config.json"]);
}

#[test]
fn a_disk_that_hangs_holds_up_only_who_wants_to_save() {
    let place = Place::new();
    set(&load(&place), 44).unwrap();
    let gate = Arc::new(Gate::default());
    let rules = Arc::new(Rules { gate: Some(gate.clone()) });
    let start = Instant::now();
    let settings = FileSettings::with(Some(place.folder()), rules, no_log(), ms(100));
    let now = settings.current();
    assert!(!now.usable && now.problem.is_none() && *now.config == NoCueConfig::default());
    assert!(!settings.wait_ready(ms(50)));
    // This must not overwrite settings that have not been read yet.
    assert!(set(&settings, 1).unwrap_err().contains("still busy"));
    assert!(start.elapsed() < Duration::from_secs(5));
    gate.open();
    assert!(settings.wait_ready(super::LONG));
    let now = settings.current();
    assert!(now.usable && brightness(&now) == 44);
}

#[test]
fn no_change_is_lost_among_many_threads() {
    let place = Place::new();
    let settings = load(&place);
    thread::scope(|scope| {
        for thread in 0..6 {
            let settings = &settings;
            scope.spawn(move || {
                for n in 0..5 {
                    let profile = CoolingProfile { id: format!("{thread}-{n}"), ..Default::default() };
                    settings.update(&|config| config.cooling.profiles.push(profile.clone())).unwrap();
                }
            });
        }
    });
    let now = settings.current().config;
    assert_eq!(now.cooling.profiles.len(), 30);
    assert_eq!(load(&place).current().config, now);
    until("the end of all saves", || place.names() == ["config.bak", "config.json"]);
}

#[test]
fn a_late_data_folder_recovers_the_saved_settings_log_library_and_pause() {
    use super::media::Loader;
    use crate::{FileFirmware, FileLog, FileMedia, FolderSource};
    use nocue_core::{
        firmware::{FirmwareStore, FirmwareTarget},
        limit::Stop,
        store::{Log, MediaLibrary},
    };
    let place = Place::new();
    set(&load(&place), 37).unwrap();
    let target = FirmwareTarget { id: "mouse:AB12345".into(), pid: 0x1BAC, version: "1.6.26".into() };
    FileFirmware::open(Some(place.folder())).save(&target).unwrap();
    let picture =
        FileMedia::open(Some(place.folder()), Arc::new(Loader::default()), no_log()).add("picture.png", vec![1, 7], &Stop::new()).unwrap();

    let path = place.0.clone();
    let source = FolderSource::retrying(move || DataFolder::at(&path));
    let log = Arc::new(FileLog::open(source.clone()));
    log.event("Before folder recovery.");
    let media = FileMedia::open(source.clone(), Arc::new(Loader::default()), log.clone());
    let pause = FileFirmware::open(source.clone());
    let settings = FileSettings::open(source, Arc::new(Rules::default()), log.clone());
    assert!(settings.wait_ready(super::LONG));
    assert_eq!(code(&settings).as_deref(), Some("config-unavailable"));
    assert!(set(&settings, 80).is_err());
    assert!(media.list().is_err());
    assert!(pause.load().is_err());

    until("data folder reopens", || settings.current().usable);
    assert_eq!(brightness(&settings.current()), 37);
    assert_eq!(code(&settings), None);
    assert_eq!(pause.load(), Ok(Some(target)));
    until("media library reopens", || media.list().is_ok());
    assert_eq!(media.list().unwrap(), [picture]);
    log.finish(super::LONG);
    assert!(place.read("service.log").contains("Before folder recovery."));
    set(&settings, 90).unwrap();
    assert_eq!(brightness(&load(&place).current()), 90);
}
