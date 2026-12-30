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
    io::{Read, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const API: &str = "https://api.github.com/repos/soyjxck/nocue/releases?per_page=50";
const DAY: u64 = 86400;
const SAVE_ERROR: &str = "Couldn’t save your update preferences. Check your local noCUE folder.";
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
        Some(Self {
            mode: Mode::from_id(value.get("mode")?.as_str()?),
            previews: value.get("previews")?.as_bool()?,
            last: value.get("last")?.as_u64()?,
        })
    }

    fn load() -> Self {
        let read = || {
            let mut data = Vec::new();
            fs::File::open(folder().ok()?.join("updates.json")).ok()?.take(1025).read_to_end(&mut data).ok()?;
            if data.len() > 1024 {
                return None;
            }
            Self::decode(&data)
        };
        read().unwrap_or_default()
    }

    fn save(self) -> Result<(), String> {
        let folder = folder()?;
        fs::create_dir_all(&folder).map_err(|_| SAVE_ERROR)?;
        let data = serde_json::json!({"mode":self.mode.id(),"previews":self.previews,"last":self.last});
        let tmp = folder.join(format!("updates-{}-{}.tmp", std::process::id(), seconds()));
        let mut f = fs::File::create_new(&tmp).map_err(|_| SAVE_ERROR)?;
        let result = (|| -> std::io::Result<()> {
            f.write_all(data.to_string().as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, folder.join("updates.json"))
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
        core.updates.real = true;
        core.updates.busy = true;
        core.mail.run(
            || Ok(Preferences::load()),
            |app, result| {
                let now = app.core.now();
                let us = &mut app.core.updates;
                us.prefs = result.unwrap_or_default();
                us.busy = false;
                us.due = us.prefs.delay(seconds()).map(|d| now.saturating_add(d.max(Duration::from_secs(10))));
                us.message = if us.prefs.mode == Mode::Manual {
                    "Check GitHub for a newer Windows installer."
                } else {
                    "noCUE checks GitHub once a day."
                }
                .into();
            },
        );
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
        if core.updates.due.is_some_and(|when| when <= core.now()) && core.updates.enabled() {
            Self::check(core, false);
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
                if prefs.mode != Mode::Manual {
                    // Pending releases are revalidated on a new app session. A cached
                    // file alone must never be enough to start a setup program.
                    prefs.last = if latest.is_none() { seconds() } else { 0 };
                    let _ = prefs.save();
                }
                Ok(latest)
            },
            move |app, result| {
                let now = app.core.now();
                let us = &mut app.core.updates;
                us.busy = false;
                us.due = (us.prefs.mode != Mode::Manual)
                    .then(|| now.saturating_add(Duration::from_secs(if result.is_ok() { DAY } else { 3600 })));
                let before = us.latest.take();
                us.ready = None;
                match result {
                    Err(e) => us.message = e,
                    Ok(None) => {
                        us.message = if us.prefs.previews { "You’re up to date." } else { "No newer stable release was found." }.into()
                    }
                    Ok(Some(info)) => {
                        let notify = !manual && before.as_ref() != Some(&info);
                        let automatic = us.prefs.mode == Mode::Automatic;
                        us.message = format!(
                            "{} {} is available ({:.1} MB).",
                            if info.preview { "Preview" } else { "Version" },
                            info.version,
                            info.size as f64 / 1_000_000.
                        );
                        us.latest = Some(info.clone());
                        if notify {
                            app.core.announce_update(&info.version, automatic);
                        }
                        if automatic {
                            Self::prepare(&mut app.core, false);
                        }
                    }
                }
            },
        );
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
                        us.busy = true;
                        app.core.mail.run(
                            move || installer.launch(),
                            |app, result| {
                                let us = &mut app.core.updates;
                                us.busy = false;
                                us.starting_setup = result.is_ok();
                                us.message = result.err().unwrap_or_else(|| "Setup is open. Follow the Windows prompts.".into());
                            },
                        );
                    }
                    Ok(installer) => {
                        us.message =
                            format!("Signature verified for noCUE {}. Install now or choose Quit to start Setup.", installer.info.version);
                        us.ready = Some(installer);
                    }
                }
            },
        );
    }

    pub fn explicit_quit(&mut self) {
        self.explicit_quit = true;
    }
    fn ready_on_exit(&self) -> Option<&Installer> {
        if self.explicit_quit && self.real && !self.busy && self.prefs.mode == Mode::Automatic { self.ready.as_ref() } else { None }
    }
    pub fn on_exit(&self) -> Result<(), String> {
        if let Some(setup) = self.ready_on_exit() {
            setup.launch()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
