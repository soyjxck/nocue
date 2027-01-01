// SPDX-License-Identifier: GPL-3.0-or-later
// The order of the colours is ported from OpenLinkHub, src/devices/{mm700,m65rgbultra,ironclawWU,k70core,k95platinumXT}/*.go (setDeviceColor,
// writeColorBuffer), by Nikola Jurkovic, GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! What noCUE sees of a device: its zones of lights and its keys.
use nocue_bragi::File;
use nocue_core::{
    color::Rgb,
    device::{LedShape, LedZone, Place},
    key::KeyInfo,
};

use crate::{
    board::{self, Layout},
    keys::{Slot, slots},
    model::{Body, Key, Model, Paint, StepLight, Zone},
};

pub(crate) struct Face {
    pub zones: Vec<LedZone>,
    /// The number in the device of each light of a frame.
    pub lights: Vec<u8>,
    pub keys: Vec<KeyInfo>,
    /// One for each of `keys`.
    pub slots: Vec<Slot>,
}

impl Face {
    pub fn new(model: &Model, layout: Layout) -> Self {
        let mut face = Self { zones: Vec::new(), lights: Vec::new(), keys: Vec::new(), slots: Vec::new() };
        let mut places = Vec::new();
        match &model.body {
            Body::Mat(zones) => face.add_all(zones),
            Body::Mouse(mouse) => {
                face.add_all(mouse.zones);
                // As long as they show the step, whatever an effect has for them is not seen.
                match mouse.step_light {
                    StepLight::Color(light) => face.add("dpi", "DPI light", LedShape::Dot, &[light], Vec::new()),
                    StepLight::Row(lights) => face.add("dpi", "DPI lights", LedShape::Strip, &lights, Vec::new()),
                    StepLight::Flash => {}
                }
            }
            Body::Keyboard(keyboard) => {
                places = board::places(keyboard.keys, layout);
                if !places.is_empty() {
                    let (lights, where_they_are): (Vec<u8>, Vec<Place>) = places.iter().copied().unzip();
                    face.add("keys", "Keys", LedShape::Field, &lights, where_they_are);
                }
                face.add_all(keyboard.zones);
            }
        }
        (face.keys, face.slots) = slots(model, &places);
        face
    }

    /// The receiver reports the dial in software mode. Retain its usual actions, but no typing or profile keys.
    pub fn wireless_keys(&mut self, allowed: nocue_bragi::WirelessKeys) {
        (self.keys, self.slots) = std::mem::take(&mut self.keys)
            .into_iter()
            .zip(std::mem::take(&mut self.slots))
            .filter(|(key, slot)| key.is_dial || key.id == "dial.press" || matches!(slot.key, Key::Alone(n) if allowed.contains(n)))
            .unzip();
    }

    fn add_all(&mut self, zones: &[Zone]) {
        for zone in zones {
            self.add(zone.id, zone.name, zone.shape, zone.lights, Vec::new());
        }
    }

    fn add(&mut self, id: &str, name: &str, shape: LedShape, lights: &[u8], places: Vec<Place>) {
        self.zones.push(LedZone { id: id.into(), name: name.into(), shape, offset: self.lights.len(), count: lights.len(), places });
        self.lights.extend(lights);
    }
}

/// Which of the three DPI lights are on, for a step counted from 0.
pub(crate) fn row(step: usize, count: usize) -> [bool; 3] {
    if count <= 3 {
        return [true, step > 0, step > 1];
    }
    match step {
        0 => [true, false, false],
        1 => [true, true, false],
        2 => [false, true, false],
        3 => [false, true, true],
        _ => [false, false, true],
    }
}

/// One colour for each light of the device, in its own order, as it wants to have them.
pub(crate) fn encode(paint: Paint, colors: &[Rgb]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(3 * colors.len() + usize::from(paint.spare));
    if paint.file == File::PLANES {
        bytes.extend(colors.iter().map(|color| color.r));
        bytes.extend(colors.iter().map(|color| color.g));
        bytes.extend(colors.iter().map(|color| color.b));
    } else {
        bytes.extend(colors.iter().flat_map(|color| [color.r, color.g, color.b]));
    }
    bytes.resize(bytes.len() + usize::from(paint.spare), 0);
    bytes
}
