// SPDX-License-Identifier: GPL-3.0-or-later
//! Keys, buttons and dials of a device that can report to noCUE. The service hears them, and the app presses whatever has to be pressed: only a
//! program in the session of the user can do that.
//!
//! What a key does instead of the usual is up to the app, and it keeps that for each user of the PC. The service knows only which keys are to
//! report. Otherwise one user could have keys pressed in the session of another.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    device::{Device, DeviceResult, Place},
    limit::Limit,
};

/// What Windows is to believe was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Press {
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    NextTrack,
    PreviousTrack,
    StopMedia,
    /// A key on a normal keyboard by its USB HID code, so that it does not depend on the layout.
    Key(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    /// Stable for the model, for the settings: "g1", "side12", "fn+f5", "dial.right".
    pub id: String,
    /// As the user reads it, for example "G1" or "Dial to the right".
    pub name: String,
    /// What the device did itself until noCUE took over its lights, and what has to be pressed for it now, unless the user has given the key
    /// another job. `None` for a key that still does its work, or that has none.
    pub usual: Option<Press>,
    /// A dial: only ever `Clicked`.
    pub is_dial: bool,
    /// Where it is, for a picture of the keyboard. The same places as in the zone of the lights.
    pub place: Option<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyChange {
    Down,
    Up,
    /// Both at once.
    Clicked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// Its place in `keys()`.
    pub key: usize,
    pub change: KeyChange,
}

/// The same id as the lights of the device. **Nobody ever learns what the user types**: a key that types by itself is not in `keys()`, is never
/// reported, and appears in no message.
pub trait KeyDevice: Device {
    fn keys(&self) -> &[KeyInfo];

    /// Some of its keys stop working while noCUE shows its lights, and `usual` says what has to be pressed instead. Such a device stays in its
    /// own mode, with its own lights, for as long as nobody waits in `next_key`. `show` succeeds then and does nothing.
    fn needs_hands(&self) -> bool;

    /// These report from now on, by their ids, instead of doing what they do otherwise. Keys with a `usual` always report. All others go back to
    /// what they do by themselves. `NotAllowed` for the left mouse button.
    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()>;

    /// The next one, or `None` when the time is up. Only call it while there is somebody who can press keys, and then again and again, on a
    /// thread of its own. Two seconds after the last call the device gets everything back.
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>>;
}

/// Which keys of which devices are to report, by the ids of both.
pub type KeyJobs = BTreeMap<String, BTreeSet<String>>;

/// What the app gets to hear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyNews {
    pub device_id: String,
    pub key: String,
    pub change: KeyChange,
    /// `KeyInfo::usual`: what to press if this user has given the key no job of its own.
    pub usual: Option<Press>,
}

/// An app that can press keys. One for each user who is signed in.
pub trait Hands: Send + Sync {
    /// Its session in Windows. Only the one that the user sees has any use for a key.
    fn session(&self) -> u32;

    /// False when the app is no longer there.
    fn tell(&self, news: &KeyNews) -> bool;

    fn is_there(&self) -> bool;
}
