// SPDX-License-Identifier: GPL-3.0-or-later
//! Appearance belongs to the desktop user. The service, scenes and demo never write these preferences.

use crate::app::App;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const SAVE_ERROR: &str = "Couldn’t save your appearance settings. Check your local noCUE folder. Your choices still apply in this session.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Preferences {
    classic: bool,
    /// None follows the desktop, including later changes to its colour scheme.
    dark: Option<bool>,
}

impl Preferences {
    fn parse(theme: &str, mode: &str) -> Option<Self> {
        let classic = match theme {
            "classic" => true,
            "glass" => false,
            _ => return None,
        };
        let dark = match mode {
            "system" => None,
            "dark" => Some(true),
            "light" => Some(false),
            _ => return None,
        };
        Some(Self { classic, dark })
    }

    fn theme(self) -> &'static str {
        if self.classic { "classic" } else { "glass" }
    }

    fn mode(self) -> &'static str {
        match self.dark {
            None => "system",
            Some(true) => "dark",
            Some(false) => "light",
        }
    }

    fn read(path: &Path) -> Option<Self> {
        if !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(path).ok()?.take(1025).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 1024 {
            return None;
        }
        let data: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        Self::parse(data.get("theme")?.as_str()?, data.get("colorMode")?.as_str()?)
    }

    fn write(self, path: &Path) -> io::Result<()> {
        let data = serde_json::json!({"theme": self.theme(), "colorMode": self.mode()});
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let tmp = path.with_extension(format!("{}-{stamp}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(data.to_string().as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

#[derive(Default)]
enum Store {
    #[default]
    Session,
    File(PathBuf),
    Unavailable,
}

#[derive(Default)]
pub struct Appearance {
    selected: Preferences,
    store: Store,
    saving: bool,
}

fn path() -> Option<PathBuf> {
    let base = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    #[cfg(windows)]
    let folder = base("LOCALAPPDATA")?;
    #[cfg(target_os = "linux")]
    let folder = base("XDG_CONFIG_HOME").or_else(|| base("HOME").map(|p| p.join(".config")))?;
    Some(folder.join("noCUE").join("appearance.json"))
}

impl Appearance {
    /// Resolve the initial colours before creating a window. Tests and demos use Default instead.
    pub fn load() -> Self {
        Self::at(path())
    }

    fn at(path: Option<PathBuf>) -> Self {
        let Some(path) = path else { return Self { store: Store::Unavailable, ..Self::default() } };
        Self { selected: Preferences::read(&path).unwrap_or_default(), store: Store::File(path), saving: false }
    }

    pub fn glass(&self) -> bool {
        !self.selected.classic
    }

    pub fn dark(&self, desktop_dark: bool) -> bool {
        self.selected.dark.unwrap_or(desktop_dark)
    }

    pub fn theme(&self) -> &'static str {
        self.selected.theme()
    }

    pub fn mode(&self) -> &'static str {
        self.selected.mode()
    }

    pub fn saving(&self) -> bool {
        self.saving
    }
}

impl App {
    pub fn choose_appearance(&mut self, theme: Option<&str>, mode: Option<&str>) {
        let appearance = &mut self.core.appearance;
        let Some(next) = Preferences::parse(theme.unwrap_or(appearance.theme()), mode.unwrap_or(appearance.mode())) else { return };
        if next == appearance.selected {
            return;
        }
        appearance.selected = next;
        self.show_looks();
        self.save_appearance();
    }

    /// Only one writer. Rapid changes are applied immediately and the last pair is saved together.
    fn save_appearance(&mut self) {
        let appearance = &mut self.core.appearance;
        if appearance.saving {
            return;
        }
        let path = match &appearance.store {
            Store::Session => return,
            Store::Unavailable => return self.complain(SAVE_ERROR),
            Store::File(path) => path.clone(),
        };
        let selected = appearance.selected;
        appearance.saving = true;
        self.core.mail.run(
            move || selected.write(&path).map_err(|_| SAVE_ERROR.to_owned()),
            move |app, result| {
                app.core.appearance.saving = false;
                if selected != app.core.appearance.selected {
                    app.save_appearance();
                } else if let Err(message) = result {
                    app.complain(message);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        demo::service::Case,
        desktop::{Contrast, Looks},
        tests::{Folder, scene},
    };
    use nocue_core::color::Rgb;
    use nocue_window::{Page, SettingsData, System};

    #[test]
    fn settings_change_immediately_without_the_service_and_survive_reopening_the_window() {
        let s = scene(Case::NoService);
        s.act(|app| app.go_to(Page::Settings));
        let system = s.window.global::<System>();
        let settings = s.window.global::<SettingsData>();
        assert!(system.get_glass() && system.get_dark());
        assert_eq!((settings.get_themes().current, settings.get_color_modes().current), (0, 0));
        // Click the actual GPUI tabs. The demo must not need a writable connection or a settings folder.
        let choose = |name: &str| {
            // Match exactly, since “Light” also starts the name of the Lighting page.
            let tree = s.screen.tree().unwrap();
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == gpui::Role::Tab && node.label() == Some(name))
                .expect("appearance control");
            let at = s.screen.middle(node).unwrap();
            s.screen.click(at, gpui::MouseButton::Left);
            s.catch_up();
        };
        choose("Classic");
        choose("Light");
        assert!(!system.get_glass() && !system.get_dark());
        assert_eq!((settings.get_themes().current, settings.get_color_modes().current), (1, 1));
        choose("Dark");
        s.look(Looks { dark: false, ..Looks::default() });
        assert!(system.get_dark());
        choose("System");
        assert!(!system.get_dark());
        choose("Liquid Glass");
        assert!(system.get_glass());
        assert!(s.service.take_asked().is_empty());
        settings.invoke_choose_color_mode("dark".into());
        s.ui.close_window();
        let reopened = s.ui.make_window().expect("reopen from tray");
        assert!(reopened.global::<System>().get_dark());
        assert!(s.ui.with(|app| matches!(app.core.appearance.store, Store::Session)));
    }

    #[test]
    fn contrast_temporarily_overrides_the_selection_and_the_tray_follows_the_os() {
        let s = scene(Case::Normal);
        let system = s.window.global::<System>();
        let settings = s.window.global::<SettingsData>();
        settings.invoke_choose_color_mode("light".into());
        let palette = Contrast {
            window: Rgb::BLACK,
            window_text: Rgb::WHITE,
            button: Rgb::BLACK,
            button_text: Rgb::WHITE,
            highlight: Rgb::WHITE,
            highlight_text: Rgb::BLACK,
            gray_text: Rgb::WHITE,
        };
        s.look(Looks { contrast: Some(palette), ..Looks::default() });
        assert!(system.get_contrast() && !system.get_glass() && system.get_dark());
        s.look(Looks::default());
        assert!(!system.get_contrast() && system.get_glass() && !system.get_dark());
        assert!(s.ui.with(|app| app.core.looks.dark_taskbar));
    }

    #[test]
    fn only_the_last_combination_is_restored_after_rapid_changes() {
        let folder = Folder::new("appearance-write");
        let file = folder.write("appearance.json", b"{}");
        let s = scene(Case::Normal);
        let at = file.clone();
        s.act(move |app| {
            app.core.appearance = Appearance::at(Some(at));
            app.choose_appearance(Some("classic"), None);
            assert!(app.is_saving());
            app.choose_appearance(None, Some("dark"));
            app.choose_appearance(None, Some("light"));
            app.choose_appearance(Some("unknown"), None);
        });
        let restored = Appearance::at(Some(file));
        assert_eq!((restored.theme(), restored.mode()), ("classic", "light"));
        assert!(!s.ui.with(|app| app.core.appearance.saving()));
    }

    #[test]
    fn damaged_preferences_default_to_glass_and_system_without_rewriting_the_file() {
        let folder = Folder::new("appearance-load");
        for bytes in [b"".as_slice(), b"{", br#"{"theme":"classic","colorMode":"invalid"}"#, &[b' '; 1025]] {
            let path = folder.write("appearance.json", bytes);
            let loaded = Appearance::at(Some(path.clone()));
            assert_eq!((loaded.theme(), loaded.mode()), ("glass", "system"));
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }
}
