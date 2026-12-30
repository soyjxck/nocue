// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices/xc7/xc7.go (transfer, getTemperatureProbeData, getDeviceFirmware), by Nikola Jurkovic,
// GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! The rest of the XC7 water block: the lights around its screen, and the thermometer in its coolant.
use std::time::Duration;

use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, LedShape, LedZone, LightingDevice, Measured, MeterDevice},
    limit::Limit,
    sensor::SensorKind,
};

use crate::{
    model::Model,
    screen::{FIRMWARE, unless_over, version},
    wire::Wire,
};

const LIGHTS: usize = 31;
const TEMPERATURE: u8 = 0x18;

/// How long a frame of the lights waits for a picture to pass. The next frame is never far.
const PATIENCE: Duration = Duration::from_millis(100);

pub struct Lights {
    wire: Wire,
    identity: DeviceIdentity,
    zones: [LedZone; 1],
}

pub struct Thermometer {
    wire: Wire,
    identity: DeviceIdentity,
}

fn identify(wire: &Wire, model: &Model, id: String, limit: &Limit) -> DeviceResult<DeviceIdentity> {
    let turn = wire.turn(limit)?;
    let firmware = unless_over(wire.ask(&turn, FIRMWARE, limit))?.and_then(|answer| version(&answer));
    Ok(DeviceIdentity { id, name: model.block.unwrap_or(model.name).into(), firmware, is_tested: model.is_tested })
}

impl Lights {
    pub fn new(wire: Wire, model: &Model, id: String, limit: &Limit) -> DeviceResult<Self> {
        let identity = identify(&wire, model, id, limit)?;
        let zone =
            LedZone { id: "block".into(), name: "Water block".into(), shape: LedShape::Ring, offset: 0, count: LIGHTS, places: Vec::new() };
        Ok(Self { wire, identity, zones: [zone] })
    }
}

impl Thermometer {
    pub fn new(wire: Wire, model: &Model, id: String, limit: &Limit) -> DeviceResult<Self> {
        let identity = identify(&wire, model, id, limit)?;
        Ok(Self { wire, identity })
    }
}

impl Device for Lights {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {
        self.wire.close();
    }
}

impl LightingDevice for Lights {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        LIGHTS
    }
    fn max_fps(&self) -> u32 {
        30
    }

    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        if frame.len() != LIGHTS {
            return Err(DeviceError::not_allowed(format!("The water block has {LIGHTS} lights, not {}.", frame.len())));
        }
        let turn = match self.wire.turn(&limit.at_most(PATIENCE)) {
            Err(e) if e.fault == Fault::Timeout => return Ok(()),
            turn => turn?,
        };
        let mut packet = vec![0x02, 0x07, LIGHTS as u8];
        packet.extend(frame.iter().flat_map(|color| [color.r, color.g, color.b]));
        self.wire.write(&turn, &packet, limit)
    }
}

impl Device for Thermometer {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {
        self.wire.close();
    }
}

impl MeterDevice for Thermometer {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let turn = self.wire.turn(limit)?;
        let answer = self.wire.ask(&turn, TEMPERATURE, limit)?;
        // In tenths of a degree. Coolant is neither frozen nor boiling.
        let tenths = i16::from_le_bytes([answer[2], answer[3]]);
        let value = (10..=990).contains(&tenths).then(|| f64::from(tenths) / 10.0);
        let coolant = |value| Measured { id: "coolant".into(), name: "Coolant".into(), kind: SensorKind::Temperature, value };
        Ok(value.map(coolant).into_iter().collect())
    }
}
