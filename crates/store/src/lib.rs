// SPDX-License-Identifier: GPL-3.0-or-later
//! Data folder, settings, media library and log, and what has to be known without them.
//!
//! The service runs as SYSTEM and what it reads here decides how the cooler runs, so only administrators may write in the folder. The
//! disk is not trusted either: files are replaced in one step, damage is survived, and nothing that a hardware loop calls waits
//! for it.
#![deny(unsafe_code)]

pub mod allowed;
mod files;
mod firmware;
mod folder;
mod log;
mod media;
mod private;
mod settings;
#[allow(unsafe_code)]
mod win;

#[cfg(test)]
mod tests;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub use firmware::FileFirmware;
pub use folder::DataFolder;
pub use log::FileLog;
pub use media::FileMedia;
pub use settings::FileSettings;

/// What the locks here protect stays whole even if a thread panics while it holds one.
fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}
