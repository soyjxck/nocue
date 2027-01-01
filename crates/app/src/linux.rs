// SPDX-License-Identifier: GPL-3.0-or-later
use crate::logic::units::Separators;
use nocue_core::color::Rgb;
pub use nocue_user::clock as local_time;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId(pub isize);
impl WindowId {
    pub fn reveal_if_hidden(self) {}
}
/// The colours of a contrast theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrast {
    pub window: Rgb,
    pub window_text: Rgb,
    pub button: Rgb,
    pub button_text: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
    pub gray_text: Rgb,
}

/// Desktop appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looks {
    pub dark: bool,
    pub dark_taskbar: bool,
    pub contrast: Option<Contrast>,
}

impl Default for Looks {
    fn default() -> Self {
        Self { dark: true, dark_taskbar: true, contrast: None }
    }
}
pub fn looks() -> Looks {
    Looks::default()
}
pub fn separators() -> Separators {
    Separators::default()
}
pub fn is_on_a_screen(_: i32, _: i32) -> bool {
    false
}
pub fn paint_title_bar(_: WindowId, _: Option<(u8, u8, u8)>, _: Option<(u8, u8, u8)>) {}
pub fn give_back_memory() {}
pub fn idle_time() -> Duration {
    Duration::ZERO
}
pub fn ordinary_user() -> bool {
    false
}
pub fn windows_build() -> u32 {
    0
}
pub fn is_switched_off(_: &str) -> bool {
    false
}
pub fn update_error(s: &str) {
    eprintln!("{s}")
}
pub fn open(p: &Path) -> bool {
    Command::new("xdg-open").arg(p).spawn().is_ok()
}
pub fn open_firmware() -> bool {
    false
}
pub fn copy(text: &str) -> bool {
    crate::runner::post(crate::runner::Event::Copy(text.to_owned()));
    true
}
fn pick(save: bool) -> Result<Option<PathBuf>, String> {
    let result = Command::new("kdialog")
        .arg(if save { "--getsavefilename" } else { "--getopenfilename" })
        .output()
        .map_err(|e| format!("Cannot open KDE file picker: {e}"))?;
    Ok(result.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&result.stdout).trim_end())))
}
pub fn choose_pictures(_: Option<WindowId>) -> Vec<PathBuf> {
    pick(false).ok().flatten().into_iter().collect()
}
pub fn choose_backup(_: Option<WindowId>, save: bool) -> Result<Option<PathBuf>, String> {
    pick(save)
}
pub fn choose_application(_: Option<WindowId>) -> Result<Option<PathBuf>, String> {
    Err("Application actions are unavailable on Linux.".into())
}
pub struct Startup;
impl Startup {
    pub fn for_this_user(_: &Path) -> Self {
        Self
    }
    pub fn is_on(&self) -> bool {
        false
    }
    pub fn set(&self, _: bool) -> bool {
        false
    }
}
pub mod bluetooth {
    #[derive(Clone, Debug)]
    pub struct Candidate(String);
    impl Candidate {
        pub fn name(&self) -> &str {
            &self.0
        }
        pub fn transport(&self) -> &'static str {
            "Bluetooth"
        }
    }
    #[cfg(test)]
    pub fn fake(name: &str) -> Candidate {
        Candidate(name.into())
    }
    pub fn scan(_: u16) -> Result<Vec<Candidate>, String> {
        Err("Use Linux Bluetooth settings to pair devices.".into())
    }
    pub fn pair(_: u16, _: Candidate) -> Result<String, String> {
        Err("Use Linux Bluetooth settings to pair devices.".into())
    }
}
