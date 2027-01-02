// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::Duration,
};

use nocue_core::{
    config::{ConfigRules, CoolingConfig, NoCueConfig},
    ipc::MAX_MESSAGE_BYTES,
    state::{Alert, AlertLevel},
    store::{Log, Settings, SettingsStore, is_media_id},
};

use crate::{DataFolder, files, lock};

const CURRENT: &str = "config.json";
const BACKUP: &str = "config.bak";
/// Written first and then renamed. One left behind by a crash is overwritten by the next save.
const NEXT: &str = "config.new";
/// The file that is being replaced, until it becomes the backup.
const LAST: &str = "config.last";
/// A file that could not be used and had to make way, in case there is something to save in it. noCUE never reads it.
const DAMAGED: &str = "config.damaged";
pub const FILES: [&str; 5] = [CURRENT, BACKUP, NEXT, LAST, DAMAGED];

/// With room to spare, settings of this size still fit in one message to the app.
const MAX_BYTES: usize = MAX_MESSAGE_BYTES - 1024;

const UNAVAILABLE: &str = "Settings cannot be saved, because noCUE's data folder is not available. Install noCUE again.";
const BUSY: &str = "noCUE is still busy with the settings. Try again in a moment.";
const COOLING_FIRST: &str = "The settings were damaged. Choose a cooling profile first.";
const TOO_LARGE: &str = "These settings are too large to be saved. Delete a scene, some slides or a cooling profile first.";
#[cfg(windows)]
const NOT_SAVED: &str = "The change could not be saved. Check that there is free space on the Windows drive, then try again.";
#[cfg(target_os = "linux")]
const NOT_SAVED: &str = "The change could not be saved. Check that there is free space for your home folder, then try again.";
const NO_SUCH_PICTURE: &str = "This picture is not in the library. Choose another one.";

/// The settings in `config.json`, with the ones before the last change in `config.bak`.
pub struct FileSettings {
    shared: Arc<Shared>,
}

struct Shared {
    folder: crate::FolderSource,
    rules: Arc<dyn ConfigRules>,
    log: Arc<dyn Log>,
    /// Held only to copy or to replace what is in it. The cooling loop reads it.
    current: Mutex<Settings>,
    files: Mutex<Files>,
    changed: Condvar,
    /// How long a change waits for the first load, or for another change.
    patience: Duration,
    /// For another program that has a file open when noCUE starts. Taking the backup too early would bring old settings back.
    read_time: Duration,
}

#[derive(Default)]
struct Files {
    loaded: bool,
    busy: bool,
    /// `config.json` can be read, so it may become the backup.
    good: bool,
}

impl FileSettings {
    /// Returns at once and reads the files on a thread of its own. Without a folder nothing can be read or saved.
    pub fn open(folder: impl Into<crate::FolderSource>, rules: Arc<dyn ConfigRules>, log: Arc<dyn Log>) -> Self {
        Self::with(folder, rules, log, Duration::from_secs(10))
    }

    pub(crate) fn with(folder: impl Into<crate::FolderSource>, rules: Arc<dyn ConfigRules>, log: Arc<dyn Log>, patience: Duration) -> Self {
        let current = Settings { config: Arc::default(), usable: false, problem: None };
        let shared = Arc::new(Shared {
            folder: folder.into(),
            rules,
            log,
            current: Mutex::new(current),
            files: Mutex::default(),
            changed: Condvar::new(),
            patience,
            read_time: patience / 4,
        });
        let loading = shared.clone();
        if thread::Builder::new().name("noCUE settings".into()).spawn(move || Shared::load_and_retry(loading)).is_err() {
            shared.load();
        }
        Self { shared }
    }
}

impl SettingsStore for FileSettings {
    fn current(&self) -> Settings {
        lock(&self.shared.current).clone()
    }

    fn wait_ready(&self, time: Duration) -> bool {
        let files = lock(&self.shared.files);
        self.shared.changed.wait_timeout_while(files, time, |files| !files.loaded).unwrap_or_else(PoisonError::into_inner).0.loaded
    }

    /// One change at a time, so that none gets lost. `change` may be called more than once.
    fn update(&self, change: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String> {
        self.apply(None, &|_| {}, change)
    }

    fn update_if_unchanged(
        &self,
        expected: &[u8],
        prepare: &dyn Fn(&mut NoCueConfig),
        change: &dyn Fn(&mut NoCueConfig),
    ) -> Result<Settings, String> {
        self.apply(Some(expected), prepare, change)
    }
}

impl FileSettings {
    fn apply(
        &self,
        expected: Option<&[u8]>,
        prepare: &dyn Fn(&mut NoCueConfig),
        change: &dyn Fn(&mut NoCueConfig),
    ) -> Result<Settings, String> {
        let shared = &*self.shared;
        let folder = shared.folder.get().ok_or(UNAVAILABLE)?;
        let turn = shared.turn()?;
        let before = self.current();
        let mut config = NoCueConfig::clone(&before.config);
        prepare(&mut config);
        if expected.is_some_and(|json| json.is_empty() || json != shared.rules.to_json(&config).as_bytes()) {
            return Err(nocue_core::ipc::RESTORE_CONFLICT.into());
        }
        change(&mut config);
        let config = shared.rules.normalize(config);
        if config.screen.media_id.as_deref().is_some_and(|id| !is_media_id(id)) {
            return Err(NO_SUCH_PICTURE.into());
        }
        // Choosing a colour does not mean that the cooling is as the user wants it. If it could be saved now, the next start would find
        // good settings and no reason left to ask.
        if !before.usable && !sets_cooling(change) {
            return Err(COOLING_FIRST.into());
        }
        let good = lock(&shared.files).good;
        if good && before.usable && before.problem.is_none() && config == *before.config {
            return Ok(before);
        }
        let json = shared.rules.to_json(&config);
        if json.len() > MAX_BYTES {
            return Err(TOO_LARGE.into());
        }
        shared.save(folder, json.as_bytes(), good).map_err(|error| {
            shared.log.problem(&format!("The settings could not be saved: {error}"));
            NOT_SAVED
        })?;
        lock(&shared.files).good = true;
        let after = Settings { config: Arc::new(config), usable: true, problem: None };
        *lock(&shared.current) = after.clone();
        drop(turn);
        Ok(after)
    }
}

/// The right to use the files, until dropped.
struct Turn<'a>(&'a Shared);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lock(&self.0.files).busy = false;
        self.0.changed.notify_all();
    }
}

enum Found {
    Busy,
    Settings(Box<NoCueConfig>),
    Nothing,
    Damage,
}

impl Shared {
    fn load_and_retry(shared: Arc<Self>) {
        shared.load();
        let reader = Arc::downgrade(&shared);
        drop(shared);
        loop {
            let Some(shared) = reader.upgrade() else { return };
            let busy = lock(&shared.current).problem.as_ref().is_some_and(|alert| alert.code == "config-busy");
            if !busy && !shared.folder.pending() {
                return;
            }
            drop(shared);
            thread::sleep(Duration::from_secs(if busy { 1 } else { 3 }));
            let Some(shared) = reader.upgrade() else { return };
            // Recheck after taking our turn. A successful save while we slept
            // wins over any pending attempt to recover the old settings.
            let Ok(_turn) = shared.turn() else { continue };
            if lock(&shared.files).good {
                return;
            }
            if let Err(problem) = shared.folder.retry() {
                shared.log.problem(&problem);
                continue;
            }
            shared.load();
        }
    }

    fn load(&self) {
        let (settings, good) = catch_unwind(AssertUnwindSafe(|| self.read_files())).unwrap_or_else(|_| (invalid(Arc::default()), false));
        *lock(&self.current) = settings;
        let mut files = lock(&self.files);
        (files.loaded, files.good) = (true, good);
        drop(files);
        self.changed.notify_all();
    }

    /// What to use, and whether `config.json` is fit to become the backup.
    fn read_files(&self) -> (Settings, bool) {
        let settings = |config, problem| Settings { config: Arc::new(config), usable: true, problem };
        let defaults = || self.rules.normalize(NoCueConfig::default());
        let Some(folder) = self.folder.get() else {
            let text = if self.folder.pending() {
                "The noCUE data folder is unavailable. Fans will run at full speed while noCUE retries."
            } else {
                "Settings are unavailable. Check the noCUE installation."
            };
            let problem = Alert::new("config-unavailable", AlertLevel::Critical, text);
            return (Settings { config: Arc::new(defaults()), usable: false, problem: Some(problem) }, false);
        };
        let current = match self.read(folder, CURRENT) {
            Found::Settings(config) => return (settings(*config, None), true),
            other => other,
        };
        let text = "Settings were damaged. The backup is in use. Save your settings again.";
        match (current, self.read(folder, BACKUP)) {
            (Found::Busy, Found::Settings(config)) => {
                let text = "The settings file is in use. noCUE is using the backup and will try again.";
                (settings(*config, Some(Alert::new("config-busy", AlertLevel::Warning, text))), false)
            }
            (Found::Busy, _) | (_, Found::Busy) => {
                let text = "The settings file is in use. Fans will run at full speed while noCUE retries.";
                let problem = Alert::new("config-busy", AlertLevel::Critical, text);
                (Settings { config: Arc::new(defaults()), usable: false, problem: Some(problem) }, false)
            }
            (_, Found::Settings(config)) => (settings(*config, Some(Alert::new("config-backup", AlertLevel::Warning, text))), false),
            // The first start.
            (Found::Nothing, Found::Nothing) => (settings(defaults(), None), false),
            _ => (invalid(Arc::new(defaults())), false),
        }
    }

    fn read(&self, folder: &DataFolder, name: &str) -> Found {
        let bytes = files::read(&folder.file(name), MAX_BYTES + 1024, self.read_time);
        // Without this check, one broken letter in a name would only look like a setting that is not there.
        let text = bytes.and_then(|bytes| String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not a text")));
        let problem = match text {
            // Even a mistake in the rules that only this file brings out must not cost the user the backup.
            Ok(text) => match catch_unwind(AssertUnwindSafe(|| self.rules.parse(&text))) {
                Ok(Ok(config)) => return Found::Settings(config.into()),
                Ok(Err(problem)) => problem,
                Err(_) => "internal error".into(),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Found::Nothing,
            Err(error) if files::is_busy(&error) => return Found::Busy,
            Err(error) => error.to_string(),
        };
        self.log.problem(&format!("{name} cannot be used: {problem}"));
        Found::Damage
    }

    fn turn(&self) -> Result<Turn<'_>, String> {
        let files = lock(&self.files);
        let wait = self.changed.wait_timeout_while(files, self.patience, |files| !files.loaded || files.busy);
        let (mut files, wait) = wait.unwrap_or_else(PoisonError::into_inner);
        if wait.timed_out() {
            return Err(BUSY.into());
        }
        files.busy = true;
        Ok(Turn(self))
    }

    /// Whenever this is cut short, by a full disk or a power failure, one complete file is there under a name that `read_files` knows.
    /// The backup is replaced last, so a save that fails leaves it as it was.
    fn save(&self, folder: &DataFolder, json: &[u8], good: bool) -> io::Result<()> {
        let [current, backup, next, last, damaged] = FILES.map(|name| folder.file(name));
        let done = files::write(&next, &[json]).and_then(|()| {
            let kept = keep(&current, &last);
            files::rename(&next, &current).map(|()| kept)
        });
        match done {
            Ok(kept) => {
                // Damaged settings must never take the place of the good ones in the backup.
                match kept.and_then(|()| files::rename(&last, if good { &backup } else { &damaged })) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        self.log.problem(&format!("There is no new backup of the settings: {error}"));
                    }
                    // Done, or there was nothing to keep.
                    _ => {}
                }
                Ok(())
            }
            Err(error) => {
                for unused in [&next, &last] {
                    let _ = files::remove(unused);
                }
                Err(error)
            }
        }
    }
}

/// Gives the current file a second name, which it keeps when the new one takes the first. Unlike moving it, this leaves no moment
/// without a current file.
fn keep(current: &std::path::Path, last: &std::path::Path) -> io::Result<()> {
    files::remove(last)?;
    // Not every file system can do that, and console mode may use any.
    fs::hard_link(current, last).or_else(|_| fs::copy(current, last).map(drop))
}

fn invalid(config: Arc<NoCueConfig>) -> Settings {
    let text = "Settings could not be read. Defaults are in use. Check and save your cooling profile.";
    Settings { config, usable: false, problem: Some(Alert::new("config-invalid", AlertLevel::Critical, text)) }
}

/// Whether a change is about cooling, even if it only confirms what is there. Nobody says so, but it shows on settings that no user
/// can have.
fn sets_cooling(change: &dyn Fn(&mut NoCueConfig)) -> bool {
    let nobodys = CoolingConfig { active_profile_id: "\0".into(), profiles: Vec::new(), critical_coolant: -1.0 };
    let mut probe = NoCueConfig { cooling: nobodys.clone(), ..Default::default() };
    change(&mut probe);
    probe.cooling != nobodys
}
