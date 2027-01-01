// SPDX-License-Identifier: GPL-3.0-or-later
use std::{path::PathBuf, sync::Arc};

use nocue_core::{
    cooling::ProfileCatalog,
    import::IcueImporter,
    ipc::ServiceClient,
    lighting::LightingEngine,
    screen::{MediaLoader, ScreenRenderer},
};

use crate::{
    desktop::WindowId,
    logic::{advice::Notifications, alarms::Order},
};

/// Everything the app needs from the other crates. Put together in `composition.rs`.
#[derive(Clone)]
pub struct AppParts {
    pub service: Arc<dyn ServiceClient>,
    pub profiles: Arc<dyn ProfileCatalog>,
    pub lighting: Arc<dyn LightingEngine>,
    pub media: Arc<dyn MediaLoader>,
    pub new_screen_renderer: fn() -> Box<dyn ScreenRenderer>,
    pub importer: Arc<dyn IcueImporter>,
}

/// Only the shipped tools can be opened from Settings. No paths or arguments
/// come from device data, settings or the service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Companion {
    Guide,
    Audio,
    Presets,
    Onboard,
    Community,
}

impl Companion {
    pub fn file(self) -> &'static str {
        match self {
            Self::Guide => r"integrations\index.html",
            Self::Audio => "nocue-audio.exe",
            Self::Presets => r"integrations\audio\index.html",
            Self::Onboard => r"integrations\keyboard\onboard.html",
            Self::Community => r"integrations\community\index.html",
        }
    }
}

/// What the app asks of the user's desktop. Tests and the demo have one of their own, which leaves the real one alone.
/// Apart from the first two, everything here can take a while, so it is never called on the thread of the window.
pub trait Desk: Send + Sync {
    fn starts_with_windows(&self) -> bool;
    /// False when Windows refuses.
    fn set_starts_with_windows(&self, on: bool) -> bool;
    /// Empty when the user changed their mind.
    fn choose_pictures(&self, owner: Option<WindowId>) -> Result<Vec<PathBuf>, String>;
    fn choose_backup(&self, _owner: Option<WindowId>, _save: bool) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn copy(&self, text: &str) -> bool;
    fn open_licence(&self) -> bool;
    fn open_companion(&self, _tool: Companion) -> bool {
        false
    }
    /// Only the real Windows desktop can open Corsair's fixed HTTPS address.
    fn open_firmware(&self) -> bool {
        false
    }
    /// Shows a notification or takes it back. False when Windows refuses. Nothing in the app depends on it.
    fn notify(&self, order: &Order) -> bool;
    /// Whether the user gets to see notifications.
    fn notifications(&self) -> Notifications;
}
