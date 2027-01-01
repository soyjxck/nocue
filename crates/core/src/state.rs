// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};

use crate::{
    device::{ChannelKind, LedZone},
    key::KeyInfo,
    option::DeviceOption,
    sensor::{SensorInfo, Values},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertLevel {
    Info,
    Warning,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    /// Stable, for example "icue-running" or "coolant-critical".
    pub code: String,
    pub level: AlertLevel,
    pub message: String,
    /// The device it is about, if it is about one. The message does not name it: that only matters if there are several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}

impl Alert {
    pub fn new(code: impl Into<String>, level: AlertLevel, message: impl Into<String>) -> Self {
        Self { code: code.into(), level, message: message.into(), device_id: None }
    }
}

/// What the cooling loop did on its last pass, and why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoolingStatus {
    /// No cooler connected yet.
    #[default]
    Disconnected,
    /// Following the active profile.
    Normal,
    /// A sensor or the settings were unusable, so everything runs at full speed.
    Failsafe,
    /// The coolant reached its critical temperature, or the pump stopped: full speed.
    Critical,
    /// Another program owns the cooler, so noCUE stays out of the way.
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelState {
    /// The controller it belongs to.
    pub device_id: String,
    pub index: u8,
    /// `CoolingChannel::key`, for the settings.
    pub key: String,
    pub kind: ChannelKind,
    pub name: String,
    pub rpm: Option<u16>,
    pub duty: Option<u8>,
    pub target: Option<u8>,
    /// The sensor that decided the target. `None` for a fixed speed, and at full speed for safety.
    pub follows: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    /// Anything that turns fans or pumps, with the lights on the same controller.
    Cooler,
    /// Lights and nothing else, such as memory.
    Lights,
    Screen,
    PowerSupply,
    Keyboard,
    Mouse,
    Headset,
    /// A mousemat, a stand, a dock.
    Accessory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceState {
    pub kind: DeviceKind,
    pub id: String,
    /// The hub or the receiver that it hangs on.
    pub parent: Option<String>,
    pub name: String,
    pub firmware: Option<String>,
    /// Somebody has seen noCUE work with this very model.
    pub is_tested: bool,
    pub connected: bool,
    pub problem: Option<String>,
    /// noCUE does not touch this cooler until the user has said yes or no: `DeviceConfig::control`.
    pub needs_consent: bool,
    /// Only for a device that cools. `SystemState::cooling` is the worst of them.
    pub cooling: Option<CoolingStatus>,
    pub zones: Vec<LedZone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<DeviceOption>,
    /// The keys that can be given a job.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<KeyInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemState {
    #[serde(skip_serializing_if = "crate::firmware::FirmwareState::is_empty")]
    pub firmware: crate::firmware::FirmwareState,
    pub cooling: CoolingStatus,
    pub active_profile_id: String,
    /// "deviceId/channelKey" while the service is measuring this fan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibrating_fan: Option<String>,
    /// The scenes that are on, the one on top last.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<String>,
    pub channels: Vec<ChannelState>,
    pub sensors: Vec<SensorInfo>,
    pub values: Values,
    pub devices: Vec<DeviceState>,
    pub alerts: Vec<Alert>,
    /// Corsair devices that are plugged in, and that noCUE cannot control yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub strangers: Vec<Stranger>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stranger {
    /// `None` for one that nobody has written anything down about.
    pub kind: Option<DeviceKind>,
    pub name: String,
}
