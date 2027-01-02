// SPDX-License-Identifier: GPL-3.0-or-later
//! Only the signed-in desktop app checks GitHub. Setup owns the service lifecycle.
mod installer;
mod release;

use crate::{
    app::{App, Core},
    desktop,
};
use installer::Installer;
use release::Release;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const API: &str = "https://api.github.com/repos/soyjxck/nocue/releases?per_page=50";
const DAY: u64 = 86400;
const SAVE_ERROR: &str = "Couldn’t save your update preferences. Check your local noCUE folder.";
const LOAD_ERROR: &str = "Can’t read updates.json in your local noCUE folder. Check the file. noCUE will retry in 30 seconds.";
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn folder() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|base| base.is_absolute()).ok_or(SAVE_ERROR)?;
    Ok(base.join("noCUE"))
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Manual,
    Notify,
    Automatic,
}

impl Mode {
    fn from_id(value: &str) -> Self {
        match value {
            "notify" => Self::Notify,
            "auto" => Self::Automatic,
            _ => Self::Manual,
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Notify => "notify",
            Self::Automatic => "auto",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Preferences {
    mode: Mode,
    previews: bool,
    last: u64,
}

impl Default for Preferences {
    fn default() -> Self {
        // The 0.x channel is currently distributed as GitHub prereleases.
        Self { mode: Mode::Manual, previews: VERSION.starts_with("0."), last: 0 }
    }
}

impl Preferences {
    fn decode(data: &[u8]) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_slice(data).ok()?;
        let id = value.get("mode")?.as_str()?;
        let mode = Mode::from_id(id);
        if mode.id() != id {
            return None;
        }
        Some(Self { mode, previews: value.get("previews")?.as_bool()?, last: value.get("last")?.as_u64()? })
    }

    fn load(path: &Path) -> Result<Self, String> {
        let read = || -> io::Result<Self> {
            let mut data = Vec::new();
            fs::File::open(path)?.take(1025).read_to_end(&mut data)?;
            if data.len() > 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Self::decode(&data).ok_or_else(|| io::ErrorKind::InvalidData.into())
        };
        // Backups can briefly lock the file at sign-in. Only absence means first run.
        let start = Instant::now();
        loop {
            match read() {
                Ok(prefs) => return Ok(prefs),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
                Err(e) if e.kind() == io::ErrorKind::InvalidData || start.elapsed() >= Duration::from_millis(500) => {
                    return Err(LOAD_ERROR.into());
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    fn save(self) -> Result<(), String> {
        let folder = folder()?;
        fs::create_dir_all(&folder).map_err(|_| SAVE_ERROR)?;
        let path = folder.join("updates.json");
        Self::load(&path).map_err(|_| SAVE_ERROR)?;
        let data = serde_json::json!({"mode":self.mode.id(),"previews":self.previews,"last":self.last});
        let tmp = folder.join(format!("updates-{}-{}.tmp", std::process::id(), seconds()));
        let mut f = fs::File::create_new(&tmp).map_err(|_| SAVE_ERROR)?;
        let result = (|| -> std::io::Result<()> {
            f.write_all(data.to_string().as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result.map_err(|_| SAVE_ERROR.into())
    }

    fn delay(self, now: u64) -> Option<Duration> {
        if self.mode == Mode::Manual {
            return None;
        }
        let elapsed = now.checked_sub(self.last).unwrap_or(DAY);
        Some(Duration::from_secs(if self.last == 0 { 0 } else { DAY.saturating_sub(elapsed) }))
    }
}

#[derive(Default)]
pub struct Updates {
    real: bool,
    prefs: Preferences,
    busy: bool,
    pub due: Option<Duration>,
    pub message: String,
    latest: Option<Release>,
    ready: Option<Installer>,
    explicit_quit: bool,
    /// Don't lend a device to a browser while we're about to replace the service.
    pub starting_setup: bool,
}

impl Updates {
    pub fn start(core: &mut Core) {
        core.updates.due = None;
        core.updates.busy = true;
        core.mail.run(
            || {
                let prefs = Preferences::load(&folder().map_err(|_| LOAD_ERROR)?.join("updates.json"))?;
                installer::prune_installed();
                Ok(prefs)
            },
            |app, result| {
                let now = app.core.now();
                app.core.updates.loaded(now, result);
            },
        );
    }

    fn loaded(&mut self, now: Duration, result: Result<Preferences, String>) {
        self.busy = false;
        self.real = result.is_ok();
        match result {
            Err(message) => {
                self.message = message;
                self.due = Some(now.saturating_add(Duration::from_secs(30)));
            }
            Ok(prefs) => {
                self.prefs = prefs;
                self.due = prefs.delay(seconds()).map(|d| now.saturating_add(d.max(Duration::from_secs(10))));
                self.message = if prefs.mode == Mode::Manual {
                    "Check GitHub for a newer Windows installer."
                } else {
                    "noCUE checks GitHub once a day."
                }
                .into();
            }
        }
    }

    pub fn enabled(&self) -> bool {
        self.real && !self.busy
    }
    pub fn mode(&self) -> &'static str {
        self.prefs.mode.id()
    }
    pub fn previews(&self) -> bool {
        self.prefs.previews
    }
    pub fn available(&self) -> bool {
        self.latest.is_some()
    }
    pub fn action(&self) -> String {
        self.latest.as_ref().map_or_else(String::new, |r| format!("Install {}", r.version))
    }

    pub fn change(core: &mut Core, mode: Option<&str>, previews: Option<bool>) {
        if !core.updates.enabled() {
            return;
        }
        let us = &mut core.updates;
        let next = Preferences {
            mode: mode.map(Mode::from_id).unwrap_or(us.prefs.mode),
            previews: previews.unwrap_or(us.prefs.previews),
            last: 0,
        };
        if next.mode == us.prefs.mode && next.previews == us.prefs.previews {
            return;
        }
        us.busy = true;
        core.mail.run(
            move || next.save(),
            move |app, result| {
                let now = app.core.now();
                let us = &mut app.core.updates;
                us.busy = false;
                if let Err(e) = result {
                    us.message = e;
                    return;
                }
                us.prefs = next;
                us.latest = None;
                us.ready = None;
                us.message = "Check GitHub for a newer Windows installer.".into();
                us.due = next.delay(seconds()).map(|_| now);
            },
        );
    }

    pub fn poll(core: &mut Core) {
        if core.updates.due.is_some_and(|when| when <= core.now()) && !core.updates.busy {
            if core.updates.real {
                Self::check(core, false);
            } else {
                Self::start(core);
            }
        }
    }

    pub fn check(core: &mut Core, manual: bool) {
        let us = &mut core.updates;
        if !us.enabled() {
            return;
        }
        us.busy = true;
        us.due = None;
        us.message = "Checking GitHub…".into();
        let mut prefs = us.prefs;
        core.mail.run(
            move || {
                let data = desktop::update_http::get(API, 4 * 1024 * 1024)?;
                let latest = release::select(&data, VERSION, prefs.previews)?;
                installer::prune_except(latest.as_ref());
                if prefs.mode != Mode::Manual {
                    // Pending releases are revalidated on a new app session. A cached
                    // file alone must never be enough to start a setup program.
                    prefs.last = if latest.is_none() { seconds() } else { 0 };
                    let _ = prefs.save();
                }
                Ok(latest)
            },
            move |app, result| Self::checked(&mut app.core, manual, result),
        );
    }

    fn checked(core: &mut Core, manual: bool, result: Result<Option<Release>, String>) {
        let now = core.now();
        let us = &mut core.updates;
        us.busy = false;
        us.due = (us.prefs.mode != Mode::Manual).then(|| now.saturating_add(Duration::from_secs(if result.is_ok() { DAY } else { 3600 })));
        let latest = match result {
            Err(e) => {
                // A failed check says nothing about the last verified download.
                us.message = e;
                return;
            }
            Ok(latest) => latest,
        };
        let before = std::mem::replace(&mut us.latest, latest);
        if us.latest != before {
            us.ready = None;
        }
        let Some(info) = &us.latest else {
            us.message = if us.prefs.previews { "You’re up to date." } else { "No newer stable release was found." }.into();
            return;
        };
        if us.ready.is_some() {
            us.message = ready_message(&info.version);
            return;
        }
        let automatic = us.prefs.mode == Mode::Automatic;
        us.message = format!(
            "{} {} is available ({:.1} MB).",
            if info.preview { "Preview" } else { "Version" },
            info.version,
            info.size as f64 / 1_000_000.
        );
        if !manual && before.is_none_or(|r| r.version != info.version) {
            let version = info.version.clone();
            core.announce_update(&version, automatic);
        }
        if automatic {
            Self::prepare(core, false);
        }
    }

    pub fn install(app: &mut App) {
        if let Some(reason) = crate::firmware::install_block(&app.core) {
            app.core.updates.message = reason.into();
            return;
        }
        if app.is_saving() {
            app.core.updates.message = "Wait for your changes to save, then try again.".into();
            return;
        }
        Self::prepare(&mut app.core, true);
    }

    fn prepare(core: &mut Core, launch: bool) {
        let us = &mut core.updates;
        if !us.enabled() {
            return;
        }
        let Some(info) = us.latest.clone() else { return };
        if launch && let Some(installer) = us.ready.take() {
            Self::run_setup(core, move || installer.launch(true));
            return;
        }
        us.busy = true;
        if launch {
            us.starting_setup = true;
        }
        us.message = format!("Downloading noCUE {} and checking its signature…", info.version);
        us.ready = None;
        core.mail.run(
            move || Installer::download(info),
            move |app, result| {
                let blocked = crate::firmware::install_block(&app.core);
                let us = &mut app.core.updates;
                us.busy = false;
                match result {
                    Err(e) => {
                        if launch {
                            us.starting_setup = false;
                        }
                        us.message = e;
                    }
                    Ok(installer) if launch => {
                        // A firmware handoff from another session may have started during the download.
                        if let Some(reason) = blocked {
                            us.starting_setup = false;
                            us.message = reason.into();
                            return;
                        }
                        Self::run_setup(&mut app.core, move || installer.launch(true));
                    }
                    Ok(installer) => {
                        us.message = ready_message(&installer.info.version);
                        us.ready = Some(installer);
                    }
                }
            },
        );
    }

    fn run_setup(core: &mut Core, run: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let us = &mut core.updates;
        us.busy = true;
        us.starting_setup = true;
        let due = us.due.take();
        us.message = "Starting Setup. Follow the Windows prompts.".into();
        core.mail.run(run, move |app, result| {
            let us = &mut app.core.updates;
            us.busy = false;
            us.starting_setup = false;
            us.due = due;
            us.message = result.err().unwrap_or_else(|| "Setup closed. Check for updates or choose Install to try again.".into());
        });
    }

    pub fn explicit_quit(&mut self) {
        self.explicit_quit = true;
    }
    fn ready_on_exit(&self) -> Option<&Installer> {
        if self.explicit_quit && self.real && !self.busy && self.prefs.mode == Mode::Automatic { self.ready.as_ref() } else { None }
    }
    pub fn on_exit(&self) -> Result<(), String> {
        if let Some(setup) = self.ready_on_exit() {
            setup.launch(false)?;
        }
        Ok(())
    }
}

fn ready_message(version: &str) -> String {
    format!("Signature verified for noCUE {version}. Install now or choose Quit to start Setup.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::service::Case, tests::scene};

    #[test]
    fn preference_loading_waits_for_a_short_sharing_violation() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = crate::tests::Folder::new("updates-locked");
        let path = folder.write("updates.json", br#"{"mode":"auto","previews":false,"last":7}"#);
        let locked = fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(locked);
        });
        assert_eq!(Preferences::load(&path).unwrap(), Preferences { mode: Mode::Automatic, previews: false, last: 7 });
        holder.join().unwrap();
    }

    #[test]
    fn only_missing_preferences_default_and_unreadable_ones_disable_edits_until_retry() {
        let folder = crate::tests::Folder::new("updates-invalid");
        let path = folder.write("updates.json", b"broken");
        let mut updates = Updates::default();
        updates.loaded(Duration::ZERO, Preferences::load(&path));
        assert!(!updates.enabled());
        assert_eq!(updates.due, Some(Duration::from_secs(30)));
        assert_eq!(updates.message, LOAD_ERROR);
        fs::write(&path, br#"{"mode":"notify","previews":true,"last":0}"#).unwrap();
        updates.loaded(Duration::from_secs(30), Preferences::load(&path));
        assert!(updates.enabled());
        assert_eq!(updates.mode(), "notify");
        assert_eq!(updates.due, Some(Duration::from_secs(40)));
        fs::remove_file(&path).unwrap();
        assert_eq!(Preferences::load(&path).unwrap(), Preferences::default());
    }

    #[test]
    fn an_offline_check_preserves_the_offer_and_verified_installer_until_the_feed_changes() {
        let s = scene(Case::Normal);
        s.act(|app| {
            let core = &mut app.core;
            let setup = Installer::fixture();
            let release = setup.info.clone();
            core.updates = Updates {
                prefs: Preferences { mode: Mode::Automatic, ..Default::default() },
                latest: Some(release.clone()),
                ready: Some(setup),
                real: true,
                explicit_quit: true,
                ..Default::default()
            };
            Updates::checked(core, false, Err("Offline".into()));
            assert_eq!(core.updates.message, "Offline");
            assert_eq!(core.updates.action(), "Install 0.2.2");
            assert!(core.updates.ready_on_exit().is_some());
            assert_eq!(core.updates.due, Some(core.now() + Duration::from_secs(3600)));
            Updates::checked(core, false, Ok(Some(release)));
            assert!(core.updates.ready_on_exit().is_some());
            assert_eq!(core.updates.message, ready_message("0.2.2"));
            Updates::checked(core, false, Ok(None));
            assert!(!core.updates.available() && core.updates.ready_on_exit().is_none());
        });
    }

    #[test]
    fn a_retry_after_a_network_error_does_not_announce_the_same_version_twice() {
        use crate::{
            demo::{
                DemoDesk,
                render::{NORMAL, Scene},
                service::Pc,
            },
            logic::alarms::Order,
        };
        crate::headless::install().unwrap();
        let desk = std::sync::Arc::new(DemoDesk::default());
        let s = Scene::with_desk(Pc::Small, Case::Normal, NORMAL, 1.0, desk.clone()).unwrap();
        s.act(|app| {
            app.core.updates.prefs.mode = Mode::Notify;
            let release = Installer::fixture().info;
            Updates::checked(&mut app.core, false, Ok(Some(release.clone())));
            Updates::checked(&mut app.core, false, Err("Offline".into()));
            Updates::checked(&mut app.core, false, Ok(Some(release)));
        });
        let told = desk.told.lock().unwrap();
        assert_eq!(told.iter().filter(|order| matches!(order, Order::Show(message) if message.code == "update")).count(), 1);
    }

    #[test]
    fn cancelling_setup_releases_pairing_and_high_temperature_actions() {
        use nocue_core::ipc::ServiceEvent;
        use nocue_window::{Page, SettingsData};
        let s = scene(Case::Normal);
        let reading = ServiceEvent::State(s.service.state());
        s.act(move |app| {
            app.go_to(Page::Settings);
            app.core.firmware.enabled = true;
            app.core.updates.real = true;
            app.core.thermal.enabled = true;
            crate::thermal_actions::receive(app, &reading, app.core.now());
            app.on_event(reading);
        });
        let data = s.window.global::<SettingsData>();
        assert!(data.get_thermal_ready());
        for result in [Ok(()), Err("Setup didn’t start.".to_owned())] {
            s.act(move |app| {
                Updates::run_setup(&mut app.core, move || result);
                assert!(app.core.updates.starting_setup && !app.core.updates.enabled());
                assert!(!crate::firmware::bluetooth_ready(&app.core));
            });
            assert!(s.ui.with(|app| app.core.updates.enabled() && crate::firmware::bluetooth_ready(&app.core)));
            assert!(data.get_thermal_ready());
        }
    }

    #[test]
    fn automatic_checks_are_opt_in_and_clock_changes_do_not_disable_them() {
        assert_eq!(Preferences::default().delay(100_000), None);
        let p = Preferences::decode(br#"{"mode":"notify","previews":false,"last":100000}"#).unwrap();
        assert_eq!(p.delay(100_020), Some(Duration::from_secs(DAY - 20)));
        assert_eq!(p.delay(99_990), Some(Duration::ZERO));
        assert_eq!(p.delay(100_000 + DAY), Some(Duration::ZERO));
        assert!(!p.previews);
        assert_eq!(Mode::from_id("invalid"), Mode::Manual);
        assert!(Preferences::decode(br#"{"mode":"auto"}"#).is_none());
    }
    #[test]
    fn only_explicit_quit_in_automatic_mode_can_offer_a_ready_installer() {
        let mut updates = Updates {
            real: true,
            prefs: Preferences { mode: Mode::Automatic, ..Default::default() },
            ready: Some(Installer::fixture()),
            ..Default::default()
        };
        assert!(updates.ready_on_exit().is_none(), "an ordinary session end");
        updates.explicit_quit();
        assert!(updates.ready_on_exit().is_some());
        for mode in [Mode::Manual, Mode::Notify] {
            updates.prefs.mode = mode;
            assert!(updates.ready_on_exit().is_none());
        }
        updates.prefs.mode = Mode::Automatic;
        updates.busy = true;
        assert!(updates.ready_on_exit().is_none());
        updates.busy = false;
        updates.real = false;
        assert!(updates.ready_on_exit().is_none());
        updates.real = true;
        updates.ready = None;
        assert!(updates.ready_on_exit().is_none());
    }
}
