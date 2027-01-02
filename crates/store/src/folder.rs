// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};

use crate::{files, firmware, log, media, settings, win};

/// Administrators own it. They and SYSTEM may do everything in it and in all it will ever hold. Nobody else may even look: whoever can open
/// a file can keep others from opening it, or have Windows make them wait for ever. The app shows the user all of it anyway. Nothing is
/// inherited from the folder above.
pub const PERMISSIONS: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
/// Whoever owns a folder can change its permissions at any time.
const OWNERS: [&str; 2] = ["O:BA", "O:SY"];

const LOCK: &str = "running.lock";

/// What Windows gets to open the folder or the lock. Whoever has a file open can ask to be asked before others open it, and then say nothing.
const PATIENCE: Duration = Duration::from_secs(3);

/// The folder with everything noCUE keeps: `%ProgramData%\noCUE`, or any other for tests and console mode.
///
/// It is held open for as long as this exists. Until then nobody can rename, delete or replace it or a folder above it, so its path
/// keeps leading to the folder that was checked.
#[derive(Debug)]
pub struct DataFolder {
    path: PathBuf,
    held: File,
}

impl DataFolder {
    /// The protected folder. Needs administrator rights. Creates it if necessary. Never takes longer than a few seconds.
    ///
    /// Every user may make folders in `%ProgramData%`, so one that is there already may be a trap. It is used only if it belongs to SYSTEM or
    /// administrators.
    pub fn open() -> Result<Self, String> {
        let path = Self::protected_path()?;
        files::in_time(PATIENCE, move || Self::open_protected(&path, PERMISSIONS, &OWNERS))
            .unwrap_or_else(|| Err("Another program keeps Windows from opening the noCUE folder in ProgramData.".into()))
    }

    /// The retry already runs on a dedicated reader. A stalled disk consumes
    /// that one thread, never another abandoned thread per attempt.
    pub(crate) fn reopen() -> Result<Self, String> {
        Self::open_protected(&Self::protected_path()?, PERMISSIONS, &OWNERS)
    }

    /// Any folder, for tests and console mode. Nothing is checked. Creates it if necessary.
    pub fn at(path: &Path) -> Result<Self, String> {
        let open = || {
            let path = std::path::absolute(path)?;
            fs::create_dir_all(&path)?;
            Ok(Self { held: hold(&path, 0, 0)?, path })
        };
        open().map_err(|error: io::Error| format!("The folder {} cannot be used: {error}", path.display()))
    }

    /// Deletes the protected folder with everything that noCUE put there. Refuses while the service runs.
    pub fn purge() -> Result<(), String> {
        let path = Self::protected_path()?;
        files::in_time(PATIENCE * 5, move || match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Self::open_protected(&path, PERMISSIONS, &OWNERS)?.remove(),
        })
        .unwrap_or_else(|| Err("Another program keeps Windows from deleting the noCUE folder. Restart the PC and try again.".into()))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Only one noCUE may control the cooler. It has the lock for as long as it keeps this file open, and a crash gives it back at once.
    /// No other user can take it, as they could with a named mutex, because nobody else gets at the file.
    ///
    /// `None` when the disk does not allow a lock, or not in time. That is no reason to leave the cooler alone.
    pub fn lock(&self) -> Result<Option<File>, String> {
        let path = self.file(LOCK);
        let open = move || files::options().write(true).create(true).truncate(false).share_mode(0).open(&path);
        // A virus scanner that takes a look is not another noCUE, but it is done soon.
        match files::in_time(PATIENCE, move || files::patiently(Duration::from_millis(500), open)) {
            Some(Ok(file)) => Ok(Some(file)),
            Some(Err(error)) if files::is_in_use(&error) => Err("Another noCUE is running already.".into()),
            Some(Err(_)) | None => Ok(None),
        }
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn protected_path() -> Result<PathBuf, String> {
        let above = win::program_data().map_err(|error| format!("Windows does not say where programs keep their data: {error}"))?;
        Ok(above.join("noCUE"))
    }

    pub(crate) fn open_protected(path: &Path, permissions: &str, owners: &[&str]) -> Result<Self, String> {
        match win::create_folder(path, permissions) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(format!("The folder {} cannot be created: {error}", path.display()));
            }
            _ => {}
        }
        // From here on only this handle counts. By path, another folder could take the place of the one that was checked.
        let cannot = |error: io::Error| format!("The folder {} cannot be checked: {error}", path.display());
        let held = hold(path, WRITE_DAC.0, FILE_FLAG_OPEN_REPARSE_POINT.0).map_err(cannot)?;
        let about = held.metadata().map_err(cannot)?;
        let is_as_wanted = || {
            let is = win::permissions(&held).map_err(cannot)?;
            Ok::<_, String>((owners.contains(&is.owner.as_str()), is.rules == win::rules(permissions).map_err(cannot)?))
        };
        let refused = Err(format!("The folder {} was not made by noCUE. Delete it, then try again.", path.display()));
        if !about.is_dir() || files::is_link(&about) {
            return refused;
        }
        match is_as_wanted()? {
            (true, true) => {}
            // Where Explorer is refused, it offers to give the user every right for good. That is no reason to do without the settings.
            (true, false) => {
                win::protect(&held, permissions).map_err(cannot)?;
                if is_as_wanted()? != (true, true) {
                    return refused;
                }
            }
            _ => return refused,
        }
        Ok(Self { path: path.into(), held })
    }

    pub(crate) fn remove(self) -> Result<(), String> {
        // Here a lock that does not work is a reason to stop: somebody could be using all of this.
        let running =
            self.lock()?.ok_or("Nobody can tell whether noCUE is running, so nothing was deleted. Restart the PC and try again.")?;
        let cannot = |error: io::Error| format!("Not everything in {} could be deleted: {error}", self.path.display());
        for entry in fs::read_dir(&self.path).map_err(cannot)? {
            let name = entry.map_err(cannot)?.file_name();
            if let Some(name) = name.to_str().filter(|name| *name != LOCK && is_ours(name)) {
                files::remove(&self.file(name)).map_err(cannot)?;
            }
        }
        drop(running);
        files::remove(&self.file(LOCK)).map_err(cannot)?;
        let Self { path, held, .. } = self;
        drop(held);
        // Not with its content: whatever is left is not ours.
        fs::remove_dir(&path).map_err(|error| format!("The folder {} could not be deleted: {error}", path.display()))
    }
}

/// Opens a folder so that others can use what is in it, but not rename or delete the folder itself.
fn hold(path: &Path, more: u32, flags: u32) -> io::Result<File> {
    fs::OpenOptions::new()
        .access_mode((FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE).0 | more)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | flags)
        .open(path)
}

fn is_ours(name: &str) -> bool {
    settings::FILES.contains(&name) || firmware::FILES.contains(&name) || log::FILES.contains(&name) || name == LOCK || media::is_file(name)
}
