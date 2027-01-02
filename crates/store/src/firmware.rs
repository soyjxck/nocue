// SPDX-License-Identifier: GPL-3.0-or-later
//! A device handed to a firmware updater must stay paused across restarts. The
//! reservation lives outside settings so restoring a backup cannot undo it.
use std::{
    io::{self, Write},
    sync::Mutex,
    time::Duration,
};

use nocue_core::firmware::{FirmwareStore, FirmwareTarget};

use crate::{DataFolder, files, lock, win};

const CURRENT: &str = "firmware.pause";
const NEXT: &str = "firmware.new";
#[cfg(windows)]
pub const FILES: [&str; 2] = [CURRENT, NEXT];
const MAX_BYTES: usize = 4096;
const FORMAT: u8 = 1;
const UNAVAILABLE: &str = "noCUE cannot read the firmware pause. Wait for any update to finish before restarting noCUE.";
const NOT_SAVED: &str = "noCUE could not save the firmware pause. Check free space and try again.";

pub struct FileFirmware {
    folder: crate::FolderSource,
}

// The service owns the data directory. Serialize even separate handles opened in the same process.
static WRITER: Mutex<()> = Mutex::new(());

impl FileFirmware {
    pub fn open(folder: impl Into<crate::FolderSource>) -> Self {
        Self { folder: folder.into() }
    }
}

impl FirmwareStore for FileFirmware {
    fn load(&self) -> Result<Option<FirmwareTarget>, String> {
        let folder = self.folder.get().cloned().ok_or(UNAVAILABLE)?;
        // A disk stall during startup must not hold up the rest of the service.
        files::in_time(Duration::from_secs(2), move || read(&folder)).ok_or(UNAVAILABLE)?
    }

    fn save(&self, paused: &FirmwareTarget) -> Result<(), String> {
        self.change(paused, Some(paused))
    }

    fn clear_if(&self, expected: &FirmwareTarget) -> Result<(), String> {
        self.change(expected, None)
    }
}

impl FileFirmware {
    fn change(&self, target: &FirmwareTarget, paused: Option<&FirmwareTarget>) -> Result<(), String> {
        let folder = self.folder.get().ok_or(UNAVAILABLE)?;
        if !target.valid() {
            return Err("Choose a supported wired device first.".into());
        }
        let _turn = lock(&WRITER);
        let current = read(folder)?;
        if paused.is_none() && current.as_ref() != Some(target) {
            return Err("The saved firmware pause changed. Check the device before resuming.".into());
        }
        if paused.is_some() && current.is_some() && current.as_ref() != paused {
            return Err("Another device is already paused for a firmware update.".into());
        }
        // Also commit a clear as a new record. A crash before the rename leaves
        // the previous pause in force. Never leave a timed-out writer running.
        let payload = serde_json::to_vec(&(FORMAT, paused)).map_err(|_| NOT_SAVED)?;
        if payload.len() > MAX_BYTES - 8 {
            return Err(NOT_SAVED.into());
        }
        publish(folder, &payload).map_err(|_| NOT_SAVED.into())
    }
}

fn read(folder: &DataFolder) -> Result<Option<FirmwareTarget>, String> {
    let bytes = match files::read(&folder.file(CURRENT), MAX_BYTES, files::MOMENT) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    let (payload, sum) = bytes.split_last_chunk::<8>().ok_or(UNAVAILABLE)?;
    if checksum(payload) != *sum {
        return Err(UNAVAILABLE.into());
    }
    let (format, paused): (u8, Option<FirmwareTarget>) = serde_json::from_slice(payload).map_err(|_| UNAVAILABLE)?;
    if format != FORMAT || paused.as_ref().is_some_and(|target| !target.valid()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(paused)
}

// FNV-1a catches accidental changes even to valid serial numbers. The folder
// permissions provide access control.
fn checksum(bytes: &[u8]) -> [u8; 8] {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)).to_le_bytes()
}

fn publish(folder: &DataFolder, payload: &[u8]) -> io::Result<()> {
    publish_with(folder, payload, win::replace_durably)
}

pub(super) fn publish_with(
    folder: &DataFolder,
    payload: &[u8],
    replace: impl Fn(&std::path::Path, &std::path::Path) -> io::Result<()>,
) -> io::Result<()> {
    let (next, current) = (folder.file(NEXT), folder.file(CURRENT));
    // A previous crash might have left a temporary file. Never truncate it in place.
    files::remove(&next)?;
    let mut file = files::patiently(files::MOMENT, || files::options().write(true).create_new(true).open(&next))?;
    let write = || {
        file.write_all(payload)?;
        file.write_all(&checksum(payload))?;
        file.sync_all()?;
        drop(file);
        files::patiently(files::MOMENT, || replace(&next, &current))
    };
    let result = write();
    if result.is_err() {
        let _ = files::remove(&next);
    }
    result
}
