// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    config::{CoolingConfig, DeviceConfig, FanGroup, GeneralConfig, LightingConfig, NoCueConfig, ScreenConfig},
    key::{Hands, KeyJobs, KeyNews},
    scene::Scene,
    state::SystemState,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub version: String,
    pub memory_driver_installed: bool,
    /// The service can report hardware readings but cannot control devices.
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub bytes: u64,
}

/// At most this many bytes in one picture.
pub const MAX_MEDIA_BYTES: usize = 32 * 1024 * 1024;

/// At most this many bytes of JSON in one message, in either direction. The settings with all their profiles are the largest there is,
/// and far smaller. Settings that would not fit cannot be saved.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// A definite refusal. The client must never retry with an unconditional restore.
pub const RESTORE_CONFLICT: &str = "Settings changed while you reviewed this backup. Open it again to review the latest settings.";

/// Change one part of the base configuration. A dashboard never replaces
/// a cooling curve, device permissions or unrelated zone settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Adjustment {
    Profile(String),
    Lights(bool),
    Brightness(u8),
    Effect(crate::config::EffectKind),
    Speed(u8),
    Reverse(bool),
    Color(crate::color::Rgb),
    Fahrenheit(bool),
    Lcd(bool),
    LcdBrightness(u8),
    LcdRotation(u16),
    LcdFace(crate::config::ScreenFace),
    LcdClock24(bool),
    /// Resolved by the client from a live zone. None restores inheritance.
    ZoneEffect {
        zone: String,
        effect: Option<crate::config::EffectKind>,
    },
}

impl Adjustment {
    pub fn valid(&self, config: &NoCueConfig) -> bool {
        match self {
            Self::Profile(id) => {
                matches!(id.as_str(), "quiet" | "balanced" | "performance" | "max")
                    || config.cooling.profiles.iter().any(|profile| &profile.id == id)
            }
            Self::Brightness(value) | Self::LcdBrightness(value) => *value <= 100,
            Self::Speed(value) => *value <= 100 && config.lighting.effect.kind.has_speed(),
            Self::Reverse(_) => config.lighting.effect.kind.has_direction(),
            Self::LcdRotation(degrees) => matches!(degrees, 0 | 90 | 180 | 270),
            Self::LcdFace(face) => {
                use crate::config::ScreenFace;
                matches!(face, ScreenFace::Clock | ScreenFace::Dual | ScreenFace::Gauge)
            }
            Self::ZoneEffect { zone, effect } => {
                let overrides = &config.lighting.zone_overrides;
                // Never let normalisation evict a different override at the 500-zone limit.
                zone.len() <= 256
                    && zone.split_once('/').is_some_and(|(d, z)| !d.is_empty() && !z.is_empty())
                    && (effect.is_none() || overrides.contains_key(zone) || overrides.len() < 500)
            }
            _ => true,
        }
    }
    pub fn apply(&self, config: &mut NoCueConfig) {
        if !self.valid(config) {
            return;
        }
        match self {
            Self::Profile(id) => config.cooling.active_profile_id.clone_from(id),
            Self::Lights(on) => config.lighting.enabled = *on,
            Self::Brightness(value) => config.lighting.brightness = *value,
            Self::Effect(kind) if *kind != config.lighting.effect.kind => {
                config.lighting.effect = crate::config::EffectSettings::usual(*kind)
            }
            Self::Effect(_) => (),
            Self::Speed(value) => config.lighting.effect.speed = *value,
            Self::Reverse(on) => config.lighting.effect.reverse = *on,
            Self::Color(rgb) => {
                config.lighting.effect = crate::config::EffectSettings { colors: vec![*rgb], ..Default::default() };
            }
            Self::Fahrenheit(on) => config.general.fahrenheit = *on,
            Self::Lcd(on) => config.screen.enabled = *on,
            Self::LcdBrightness(value) => config.screen.brightness = *value,
            Self::LcdRotation(value) => config.screen.rotation = *value,
            Self::LcdFace(face) => config.screen.face = *face,
            Self::LcdClock24(on) => config.screen.clock_24_hour = *on,
            Self::ZoneEffect { zone, effect } => {
                let overrides = &mut config.lighting.zone_overrides;
                if let Some(kind) = effect {
                    if overrides.get(zone).is_none_or(|old| old.kind != *kind) {
                        overrides.insert(zone.clone(), crate::config::EffectSettings::usual(*kind));
                    }
                } else {
                    overrides.remove(zone);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Request {
    Info,
    Config,
    SetCooling(CoolingConfig),
    SetLighting(LightingConfig),
    Adjust(Adjustment),
    /// For every screen that has no settings of its own.
    SetScreen(ScreenConfig),
    /// For one screen. `None` takes its own settings away again.
    SetScreenOf {
        device_id: String,
        config: Option<ScreenConfig>,
    },
    /// The name and the options of one device. `None` forgets them.
    SetDevice {
        device_id: String,
        config: Option<DeviceConfig>,
    },
    SetGeneral(GeneralConfig),
    /// All of them.
    SetGroups(Vec<FanGroup>),
    /// All of them.
    SetScenes(Vec<Scene>),
    /// By its id. `None`: everything as usual. Either way, whatever is up by itself at this moment is over until it comes again.
    ChooseScene(Option<String>),
    /// The scenes whose program is in front or running, and so on, for whoever is in front of the PC now. Holds until there is another list, or
    /// until the connection ends.
    Cued(Vec<String>),
    /// Active program cues with their original start times, including after a reconnect.
    CuedSince(Vec<crate::scene::Cued>),
    /// Everything as it was in a backup. Whether noCUE may control a cooler never comes out of a file.
    Restore(NoCueConfig),
    /// The settings the user saw travel separately as the exact JSON from ConfigRules::to_json.
    /// Both parts have the usual message limit. Compare under the settings write lock.
    RestoreIfUnchanged(NoCueConfig),
    ListMedia,
    /// The picture itself travels beside the message, not inside it.
    AddMedia {
        name: String,
    },
    GetMedia {
        id: String,
    },
    DeleteMedia {
        id: String,
    },
    /// Roll back an upload without ever editing settings or removing a picture another screen now uses.
    DiscardMedia {
        id: String,
    },
    /// Flashes one zone white for a few seconds so the user can see which it is. "deviceId/zoneId".
    Identify {
        zone: String,
    },
    /// Temporarily measure a single fan above its normal curve. None cancels the current sweep.
    CalibrateFan {
        fan: Option<String>,
    },
    /// Temporary colours for one connected lighting zone. Expire if the client goes away.
    StreamZone {
        device_id: String,
        zone: String,
        pixels: Vec<crate::color::Rgb>,
    },
    /// Legacy clients get instructions to quit iCUE from its tray menu.
    CloseIcue,
    /// Stop retrying handback for a permanently removed cooler. Preserve saved settings and refusals.
    ForgetAbsent(String),
    /// Release a supported wired device for the owner's browser. Success is Done.
    PauseFirmware(crate::firmware::FirmwareTarget),
    /// The owner has closed the updater. Success is Text with the new runtime version.
    ResumeFirmware(crate::firmware::FirmwareTarget),
    /// Only for a permanently removed device after a separate confirmation.
    ClearFirmwarePause(crate::firmware::FirmwareTarget),
    /// Plain text for a bug report, without serial numbers or user names.
    Diagnostics,
    /// From now on this app presses keys, until its connection ends: it gets `ServiceEvent::Key`. These keys are to report. May be sent again with
    /// others, also with none, because some devices need somebody who presses their usual keys.
    Hands(KeyJobs),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::large_enum_variant, reason = "there is only ever one at a time")]
pub enum Response {
    Done,
    Info(ServiceInfo),
    /// The settings as the service stored them, after normalising. The answer to `Config` and to every `Set...`.
    Config(NoCueConfig),
    Media(Vec<MediaItem>),
    Added(MediaItem),
    /// The answer to `GetMedia`. The picture travels beside the message.
    File,
    Text(String),
    /// Refused. Written for the user.
    Error(String),
}

/// A response, and the picture that goes with it if there is one.
pub type Reply = (Response, Option<Vec<u8>>);

/// The service's side of the pipe. Called from several threads at once.
pub trait Handler: Send + Sync {
    /// `file` belongs to `AddMedia`. Must not panic, and must not contain paths or technical details in an error.
    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply;

    /// The pipe obtains the caller's Windows session independently of the request body.
    fn handle_from(&self, _session: Option<u32>, request: Request, file: Option<Vec<u8>>) -> Reply {
        self.handle(request, file)
    }

    /// Sent to every client once a second.
    fn state(&self) -> Arc<SystemState>;

    /// Sent to every client when it is another `Arc` than before.
    fn config(&self) -> Arc<NoCueConfig>;
    /// During the first load a client must never receive the temporary defaults as saved settings.
    fn ready_config(&self) -> Option<Arc<NoCueConfig>> {
        Some(self.config())
    }

    /// For `Request::Hands`, which only the pipe can answer. Whatever the same connection has lent before is over.
    fn lend(&self, hands: Arc<dyn Hands>, jobs: KeyJobs);

    /// The same for `Request::Cued`. `app` presses no keys because of this.
    fn cued(&self, app: Arc<dyn Hands>, scenes: Vec<String>);

    fn cued_since(&self, app: Arc<dyn Hands>, scenes: Vec<crate::scene::Cued>) {
        self.cued(app, scenes.into_iter().map(|cue| cue.id).collect());
    }
}

#[derive(Clone, Debug)]
pub enum ServiceEvent {
    Connected,
    /// Also when there is no service. The client keeps trying by itself.
    Disconnected,
    /// The service speaks another version of the protocol: one of the two needs an update.
    VersionMismatch,
    State(Arc<SystemState>),
    Config(Arc<NoCueConfig>),
    /// None of them is ever left out, and they come in order.
    Key(KeyNews),
}

/// The app's side of the pipe. Implemented by the pipe client, and by a fake for designing the app.
pub trait ServiceClient: Send + Sync {
    /// Called on a thread of the client. Nothing arrives after `close`.
    fn listen(&self, listener: Box<dyn Fn(ServiceEvent) + Send + Sync>);

    /// Waits for the answer, so never call it on the UI thread. Errors are written for the user. `Response::Error` is one of them: a
    /// refusal by the service is always an `Err`.
    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String>;
    fn close(&self);
}
