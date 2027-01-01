// SPDX-License-Identifier: GPL-3.0-or-later
// Protocol ported from OpenLinkHub by Nikola Jurkovic, GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! Drivers for Corsair's round 480 x 480 screens and the iCUE NEXUS status strip.
//!
//! A picture is one JPEG cut into 1024-byte output reports: `02 05`, a byte that hardly matters, last-packet flag, u16 packet number, u16
//! length, then up to 1016 bytes of the JPEG. Settings are feature reports: `03`, command, value, `01`.
//!
//! **When noCUE dies**, the last picture stays for a while. Then the screen shows a page of its own, which `release` brings back at once.
//!
//! **What it keeps** (the classes of docs/DRIVERS.md):
//! - *Passing*: pictures `02 05`, the lights of an XC7 `02 07`, and `03 1E` and `03 1D`, which bring back its own page.
//! - *Kept*, perhaps: the brightness `03 0B` and the rotation `03 0C`. Nobody knows, and nobody knows how to read them. The reference sends both
//!   whenever it starts. This sends the rotation once for each connection, and the brightness only when it is asked to, so whoever asks must
//!   not do so with every movement of a slider.
//! - *Stored*, and never sent: `02 06` and `03 1C`, a picture for when no program runs, and `03 1B`, whether that one is shown.
//!
//! The NEXUS (1B8E) takes raw RGBA in the same packets with `40` as the third byte. Its separate, opt-in family sends only a status page
//! and the two handback commands. Brightness changes the pixels of the status page. A separate opt-in listener handles touch reports.
//! The XENEON EDGE (1D0D) is a monitor. Its preferences apply only to the browser dashboard. No settings are sent to the monitor.
#![forbid(unsafe_code)]

mod block;
mod edge;
mod model;
mod nexus;
mod screen;
mod wire;

pub use edge::EdgeFamily;
pub use nexus::NexusFamily;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Family, Found, LightingDevice, MeterDevice, ScreenDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};

use crate::{
    block::{Lights, Thermometer},
    model::{MODELS, Model},
    screen::Lcd,
    wire::{COMMAND, PACKET, Wire},
};

const CORSAIR: u16 = 0x1B1C;

/// Round screens. The XC7 is a whole water block, so it is also there for `Family<dyn LightingDevice>` and `Family<dyn MeterDevice>`, with the
/// same id. All three can be open at once.
pub struct LcdFamily {
    hid: Arc<dyn HidSystem>,
    /// By path: whoever holds it talks to that device.
    turns: Mutex<HashMap<String, Weak<Mutex<()>>>>,
}

struct Seen {
    id: String,
    model: &'static Model,
    info: HidInfo,
}

/// The name of a model in one of its roles, if it has that role.
type Role = fn(&Model) -> Option<&'static str>;

const SCREEN: Role = |model| Some(model.name);
const BLOCK: Role = |model| model.block;

impl LcdFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, turns: Mutex::default() }
    }

    fn look(&self) -> DeviceResult<Vec<Seen>> {
        let there = self.hid.enumerate(CORSAIR)?;
        let mut found = Vec::new();
        for model in &MODELS {
            let is_model = |d: &&HidInfo| d.vendor_id == CORSAIR && d.product_id == model.product && d.interface.unwrap_or(0) == 0;
            let mut infos: Vec<_> = there.iter().filter(is_model).collect();
            infos.sort_by(|a, b| a.path.cmp(&b.path));
            // A device can have more than one entry, of which only one takes pictures. One that Windows would not even let us look at counts
            // as well, and one that is not as expected if there is nothing better: `connect` says what is wrong.
            let counts = |d: &&HidInfo| takes_pictures(d) || is_blocked(d);
            if infos.iter().any(counts) {
                infos.retain(counts);
            } else {
                infos.truncate(1);
            }
            found.extend(infos.into_iter().map(|info| (model, info.clone())));
        }
        let keys: Vec<String> = found.iter().map(|(_, info)| key(info)).collect();
        let id = |info: &HidInfo, key: &String| {
            let is_only = keys.iter().filter(|other| *other == key).count() == 1;
            if is_only { format!("lcd:{key}") } else { format!("lcd:{key}@{}", place(info)) }
        };
        Ok(found.into_iter().zip(&keys).map(|((model, info), key)| Seen { id: id(&info, key), model, info }).collect())
    }

    fn found(&self, role: Role) -> DeviceResult<Vec<Found>> {
        // Each has a USB connection of its own. Nothing in there tells which cooler or hub it belongs to.
        let named = |Seen { id, model, .. }: Seen| Some(Found { id, name: role(model)?.into(), parent: None, is_tested: model.is_tested });
        Ok(self.look()?.into_iter().filter_map(named).collect())
    }

    /// `None` when there is no such device, or it does not have that role.
    fn connect(&self, id: &str, role: Role, limit: &Limit) -> DeviceResult<Option<(Wire, &'static Model)>> {
        limit.check()?;
        let Some(Seen { model, info, .. }) = self.look()?.into_iter().find(|seen| seen.id == id) else { return Ok(None) };
        let Some(name) = role(model) else { return Ok(None) };
        if is_blocked(&info) {
            let message = format!("The {name} is connected but cannot be used. Close other programs that use it, then try again.");
            return Err(DeviceError::bad_reply(message));
        }
        if !takes_pictures(&info) {
            let (output, feature) = (info.output_len, info.feature_len);
            let message = format!("The {name} is not as noCUE knows it (reports of {output} and {feature} bytes). Please report this.");
            return Err(DeviceError::bad_reply(message));
        }
        limit.check()?;
        Ok(Some((Wire::new(self.hid.open(&info)?, name, self.turn_for(&info.path)), model)))
    }

    fn turn_for(&self, path: &str) -> Arc<Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.retain(|_, turn| turn.strong_count() > 0);
        if let Some(turn) = turns.get(path).and_then(Weak::upgrade) {
            return turn;
        }
        let turn = Arc::default();
        turns.insert(path.into(), Arc::downgrade(&turn));
        turn
    }
}

fn takes_pictures(info: &HidInfo) -> bool {
    info.output_len >= PACKET && info.feature_len >= COMMAND
}

/// All lengths are 0 for a device that could not be examined.
fn is_blocked(info: &HidInfo) -> bool {
    info.input_len == 0 && info.output_len == 0 && info.feature_len == 0
}

/// What tells it from the others: its serial number, or that of its model.
fn key(info: &HidInfo) -> String {
    let is_sensible =
        |serial: &&str| (1..=64).contains(&serial.len()) && serial.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '/' | '\\'));
    match info.serial.as_deref().map(str::trim).filter(is_sensible) {
        Some(serial) => serial.into(),
        None => format!("{:04X}", info.product_id),
    }
}

/// Where it is plugged in: the third part of a path such as `\\?\hid#vid_1b1c&pid_0c39#7&2d8f1e6&0&0000#{...}`.
fn place(info: &HidInfo) -> String {
    info.path
        .split('#')
        .nth(2)
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
        .map_or_else(|| info.place(), str::to_ascii_lowercase)
}

impl Family<dyn ScreenDevice> for LcdFamily {
    fn name(&self) -> &str {
        "LCD screen"
    }

    fn products(&self) -> Vec<u16> {
        model::MODELS.iter().map(|model| model.product).collect()
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.found(SCREEN)
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn ScreenDevice>>> {
        let Some((wire, model)) = self.connect(id, SCREEN, limit)? else { return Ok(None) };
        Ok(Some(Arc::new(Lcd::new(wire, model, id.into(), limit)?)))
    }
}

impl Family<dyn LightingDevice> for LcdFamily {
    fn name(&self) -> &str {
        "XC7 water block"
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.found(BLOCK)
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        let Some((wire, model)) = self.connect(id, BLOCK, limit)? else { return Ok(None) };
        Ok(Some(Arc::new(Lights::new(wire, model, id.into(), limit)?)))
    }
}

impl Family<dyn MeterDevice> for LcdFamily {
    fn name(&self) -> &str {
        "XC7 water block"
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.found(BLOCK)
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        let Some((wire, model)) = self.connect(id, BLOCK, limit)? else { return Ok(None) };
        Ok(Some(Arc::new(Thermometer::new(wire, model, id.into(), limit)?)))
    }
}
