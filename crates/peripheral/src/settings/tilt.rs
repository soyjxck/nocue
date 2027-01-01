// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{m65rgbultra,m65rgbultraWU,m65rgbultraW,darkstarWU,darkstarW}/*.go,
// setGestures, setupKeyAssignment, default key assignments and SaveMouseGestures, plus
// web/{m65rgbultra,m65rgbultraW,darkstarW}.html (Nikola Jurkovic, GPL-3.0-or-later).
//! Gesture switches are explicit user settings. Assigning a shortcut alone never writes them.
use super::*;
use crate::{
    face::Face,
    keys::Slot,
    model::{Key, Tilt},
};
use nocue_core::key::KeyInfo;

impl Tilt {
    /// Each key has a corresponding switch with the same ID.
    pub(crate) fn key(self) -> (&'static str, &'static str) {
        match self {
            Self::Forward => ("tilt.forward", "Tilt forward"),
            Self::Back => ("tilt.back", "Tilt back"),
            Self::Left => ("tilt.left", "Tilt left"),
            Self::Right => ("tilt.right", "Tilt right"),
        }
    }

    /// Angle, then event enable. OpenLinkHub's front action has TiltIndex 3 and its back action 2.
    /// Follow the actual assignments through setupKeyAssignment, independently of the angle order.
    fn properties(self) -> (u16, u16) {
        match self {
            Self::Forward => (0xb7, 0xbc),
            Self::Back => (0xb8, 0xbb),
            Self::Left => (0xb9, 0xbd),
            Self::Right => (0xba, 0xbe),
        }
    }
}

impl Settings {
    /// Only advertise the gestures after a complete, valid set of nine replies.
    pub fn tilts(&mut self, face: &mut Face, wire: &Wire, limit: &Limit) -> DeviceResult<()> {
        let directions = [Tilt::Forward, Tilt::Back, Tilt::Left, Tilt::Right];
        let mut items = Vec::new();
        let mut add = |address, id: &str, name: &str, kind| -> DeviceResult<bool> {
            let register = Register::Tilt(address);
            let Some(value) = read(register, wire, limit)? else { return Ok(false) };
            let option = DeviceOption {
                id: id.into(),
                name: name.into(),
                group: "Tilt gestures".into(),
                kind,
                usual: value.clone(),
                value,
                is_kept: true,
                reopens: false,
            };
            items.push(Item { option, register: Some(register) });
            Ok(true)
        };
        if !add(0xbf, "tilt.multi", "Allow multiple gestures", OptionKind::Switch)? {
            return Ok(());
        }
        for direction in directions {
            let (id, name) = direction.key();
            let (angle, enabled) = direction.properties();
            let degrees = OptionKind::Number { min: 10, max: 80, step: 10, unit: "°".into() };
            if !add(enabled, id, name, OptionKind::Switch)? || !add(angle, &format!("{id}.angle"), &format!("{name} angle"), degrees)? {
                return Ok(());
            }
        }
        self.items.extend(items);
        for direction in directions {
            let (id, name) = direction.key();
            face.keys.push(KeyInfo { id: id.into(), name: name.into(), usual: None, is_dial: false, place: None });
            face.slots.push(Slot { key: Key::Tilt(direction), job: None });
        }
        Ok(())
    }
}

pub(crate) fn tilt_byte(value: &OptionValue) -> DeviceResult<u8> {
    match value {
        OptionValue::Switch(enabled) => Ok(u8::from(*enabled)),
        OptionValue::Number(n) if let Ok(angle) = u8::try_from(*n) => Ok(angle),
        _ => Err(DeviceError::not_allowed("Choose a supported tilt angle or switch.")),
    }
}
