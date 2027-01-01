// SPDX-License-Identifier: GPL-3.0-or-later
//! No shell, user arguments, saved commands or indirect launchers. The file chosen in this session
//! must still be identical when the warning expires. Windows handles any unsaved work normally.
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    time::Duration,
};

use windows::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
    System::Threading::CREATE_NO_WINDOW,
};

use crate::desktop;

const INVALID: &str = "Choose a local .exe file up to 64 MB on a fixed drive, without links or shortcuts.";
const CHANGED: &str = "The selected app changed. Choose it again before arming.";
const SHUTDOWN_FAILED: &str = "Windows could not start shutdown. The action has been disarmed.";

pub(super) enum Action {
    Shutdown,
    Application { path: PathBuf, digest: [u8; 32] },
}

fn volume(path: &Path) -> Option<u8> {
    let Component::Prefix(prefix) = path.components().next()? else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    let name = path.to_str()?;
    if !path.is_absolute()
        || name.len() > 240
        || name.get(2..)?.contains(':')
        || name.chars().any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || !path.extension()?.eq_ignore_ascii_case("exe")
    {
        return None;
    }
    Some(letter)
}

fn check(path: &Path) -> Option<(File, [u8; 32])> {
    if !desktop::fixed_drive(volume(path)?) {
        return None;
    }
    let mut part = PathBuf::new();
    for component in path.components() {
        part.push(component);
        match component {
            Component::Prefix(_) | Component::RootDir => continue,
            Component::Normal(_) => {}
            _ => return None,
        }
        if std::fs::symlink_metadata(&part).ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
    }
    let file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 64 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&file).take(metadata.len()).read_to_end(&mut bytes).ok()?;
    if !bytes.starts_with(b"MZ") || bytes.len() as u64 != metadata.len() {
        return None;
    }
    Some((file, desktop::sha256(&bytes).ok()?))
}

impl Action {
    pub(super) fn choose(owner: Option<desktop::WindowId>) -> Result<Option<Self>, String> {
        if cfg!(any(debug_assertions, test)) {
            return Ok(None);
        }
        let Some(path) = desktop::choose_application(owner)? else { return Ok(None) };
        let (_, digest) = check(&path).ok_or(INVALID)?;
        Ok(Some(Self::Application { path, digest }))
    }

    pub(super) fn label(&self) -> String {
        match self {
            Self::Shutdown => "Shut down Windows".to_string(),
            Self::Application { path, .. } => format!("Open {}", path.file_name().unwrap_or_default().to_string_lossy()),
        }
    }

    pub(super) fn explanation(&self) -> String {
        match self {
            Self::Shutdown => "Windows will be asked to shut down. Save your work first. Apps can still block shutdown.".to_string(),
            Self::Application { path, .. } => format!("This will run {} without arguments. Only choose an app you trust.", path.display()),
        }
    }

    pub(super) fn run(self, expires: Duration) -> Result<String, String> {
        let fresh = || {
            if cfg!(any(debug_assertions, test)) || crate::now() >= expires {
                Err("The temperature reading expired. No action was taken.")
            } else {
                Ok(())
            }
        };
        fresh()?;
        match self {
            Self::Application { path, digest } => {
                // Keep the read-only share until CreateProcess has opened the image.
                let (_lock, current) = check(&path).ok_or(CHANGED)?;
                if current != digest {
                    return Err(CHANGED.into());
                }
                fresh()?;
                Command::new(&path)
                    .current_dir(path.parent().ok_or(CHANGED)?)
                    .spawn()
                    .map(drop)
                    .map_err(|_| "Windows could not open the selected app.")?;
                Ok("Opened the app once. The action is now off.".into())
            }
            Self::Shutdown => {
                let directory = desktop::system_directory().ok_or(SHUTDOWN_FAILED)?;
                fresh()?;
                // A positive timeout implies forced close. The whole countdown happens in noCUE instead.
                let result = Command::new(directory.join("shutdown.exe"))
                    .current_dir(&directory)
                    .creation_flags(CREATE_NO_WINDOW.0)
                    .args(["/s", "/t", "0"])
                    .status();
                if result.is_ok_and(|status| status.success()) {
                    Ok("Asked Windows to shut down. The action is now off.".into())
                } else {
                    Err(SHUTDOWN_FAILED.into())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_shell_text_shortcuts_network_paths_or_device_names() {
        assert_eq!(volume(Path::new(r"D:\Program Files\Example\Test.EXE")), Some(b'D'));
        for name in [
            r"app.exe",
            r"C:app.exe",
            r"\\server\app.exe",
            r"\\?\C:\a.exe",
            r"\\.\pipe\input.exe",
            r"C:\a.exe --argument",
            r"C:\app.lnk",
            r"C:\file.cmd",
            r"C:\file:stream.exe",
            "D:\\app\u{202e}.exe",
        ] {
            assert_eq!(volume(Path::new(name)), None);
        }
    }
}
