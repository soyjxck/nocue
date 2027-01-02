// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use crate::{config::NoCueConfig, ipc::MediaItem, limit::Stop, state::Alert};

/// Kept independently of settings so a helper can finish handing a cooler back after a crash.
/// An outstanding handback never grants permission to take control.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoolerMemory {
    pub allowed: BTreeMap<String, bool>,
    pub pending: BTreeSet<String>,
}

/// The settings in use.
#[derive(Clone, Debug)]
pub struct Settings {
    pub config: Arc<NoCueConfig>,
    /// False when nothing trustworthy could be read. Cooling then runs at full speed until the user saves a profile.
    pub usable: bool,
    pub problem: Option<Alert>,
}

impl Settings {
    /// Defaults that may still be replaced by a pending first load are never safe to edit or apply.
    pub fn loading(&self) -> bool {
        !self.usable && self.problem.as_ref().is_none_or(|alert| matches!(alert.code.as_str(), "config-unavailable" | "config-busy"))
    }
}

pub trait SettingsStore: Send + Sync {
    /// Never blocks on the disk. Until the first load has finished, the defaults with `usable` false.
    fn current(&self) -> Settings;

    /// Waits for the first load, at most this long. False when it has not finished: cooling must not wait for a slow disk.
    fn wait_ready(&self, _time: Duration) -> bool {
        true
    }

    /// Changes, normalises and saves. An error, written for the user, leaves the old settings in use. `change` may be called more than
    /// once, so it should only assign. While the settings are not `usable`, only a change of the cooling is accepted.
    fn update(&self, change: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String>;

    /// As above, but compare the current settings to the reviewed JSON before writing, in the same transaction.
    /// Apply recovered consent exactly as it was presented for review before comparing. A conflict discards that copy.
    /// Stores without this operation must refuse it.
    fn update_if_unchanged(
        &self,
        _expected: &[u8],
        _prepare: &dyn Fn(&mut NoCueConfig),
        _change: &dyn Fn(&mut NoCueConfig),
    ) -> Result<Settings, String> {
        Err("Update the noCUE service to restore a backup.".into())
    }
}

/// Ids of pictures are 32 hexadecimal digits in lower case. They become file names, so nothing else ever counts as one.
pub fn is_media_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The user's pictures, under random ids. Errors are written for the user.
pub trait MediaLibrary: Send + Sync {
    fn list(&self) -> Result<Vec<MediaItem>, String>;
    fn add(&self, name: &str, content: Vec<u8>, stop: &Stop) -> Result<MediaItem, String>;
    fn get(&self, id: &str) -> Result<Vec<u8>, String>;
    fn remove(&self, id: &str) -> Result<(), String>;
}

/// The service's log. Every method returns at once and never fails: a log must not hold up a hardware loop.
pub trait Log: Send + Sync {
    /// Something that happened once, such as a change of state.
    fn event(&self, line: &str);

    /// Something that may repeat, such as a failed read. The same line is written at most once a minute.
    fn problem(&self, line: &str);

    /// Never let this text into the log: a serial number, a device id, a user name.
    fn keep_out(&self, private: &str);

    /// The last 60 lines, for a bug report.
    fn recent(&self) -> String;

    /// Writes what is waiting, for at most this long. Only after the cooler has been handed back.
    fn finish(&self, time: Duration);
}

/// For tests and tools.
pub struct NoLog;

impl Log for NoLog {
    fn event(&self, _: &str) {}
    fn problem(&self, _: &str) {}
    fn keep_out(&self, _: &str) {}
    fn recent(&self) -> String {
        String::new()
    }
    fn finish(&self, _: Duration) {}
}
