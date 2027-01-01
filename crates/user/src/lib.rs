// SPDX-License-Identifier: GPL-3.0-or-later
//! What the app does in the session of the user that has no window.
#![deny(unsafe_code)]

mod backup;
mod cues;
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod look;
#[allow(unsafe_code)]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod native;
mod programs;
mod record;
mod stage;
#[cfg(test)]
mod tests;
mod user;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub use backup::{BACKUP_EXTENSION, BACKUP_NOTICE, Backup, Contents, Parts, Restored, Saved, is_backup};
pub use cues::cue_for;
pub use programs::{Icon, Program, programs};
pub use record::{Column, EVERY, MAX_COLUMNS, Recording, RecordingState, recordings_folder};
pub use user::User;

/// What the locks here protect stays whole even if a thread panics while it holds one.
fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(target_os = "linux")]
pub use native::clock;
