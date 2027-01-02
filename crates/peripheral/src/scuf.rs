// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/devices.go registry, scufdongle and scufdongleV2 matching .go files
// (addDevices, getDevices, transferToDevice), scufenvisionpro{W,WU,V2W,V2WU} matching .go files
// (transfer, updateStats, getDeviceFirmware, cmdBatteryLevel), src/stats/stats.go
// (UpdateBatteryChargeStatus), Nikola Jurkovic, GPL-3.0-or-later.
//! Battery and charging only. OpenLinkHub enters software mode and supplies a virtual gamepad.
//! There is no verified way to edit settings while preserving ordinary controller input.
//! Keep the hypothetical onboard editor and button routing in the simulator tests.
#[cfg(test)]
mod buttons;
mod protocol;
#[cfg(test)]
mod prototype;
#[cfg(test)]
mod settings;

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::Options,
    sensor::SensorKind,
    state::DeviceKind,
};

use crate::{
    BRAGI, Places, QUESTIONS, REAL, sensible,
    unit::{charging, lock_within},
};
use protocol::{Link, optional};

pub const SCUF_VENDOR: u16 = 0x2E95;
const PRO: u16 = 0x434D;
const PRO_RX: u16 = 0x434E;
const V2: u16 = 0x3A05;
const V2_RX: u16 = 0x3A08;
/// Separate from Family::products, which the service uses for Corsair vendor 1B1C only.
pub const SCUF_PRODUCTS: [u16; 4] = [PRO, PRO_RX, V2, V2_RX];

pub struct ScufFamily {
    hid: Arc<dyn HidSystem>,
    meters: Places<Meter>,
}

struct Meter {
    identity: DeviceIdentity,
    wire: Link,
    sample: Mutex<(Instant, Vec<Measured>)>,
    #[cfg(test)]
    state: Mutex<prototype::State>,
}

impl ScufFamily {
    /// Prefer a separate WindowsHid instance so looking for SCUF does not invalidate the Corsair cache.
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, meters: Places(Mutex::default()) }
    }

    fn scan(&self) -> DeviceResult<Vec<(Found, HidInfo)>> {
        let mut ports = self.hid.enumerate(SCUF_VENDOR)?;
        ports.retain(|info| {
            info.vendor_id == SCUF_VENDOR
                && SCUF_PRODUCTS.contains(&info.product_id)
                && info.interface == Some(4)
                && info.usage_page == BRAGI
                && info.usage == QUESTIONS
                && info.input_len == 64
                && info.output_len == 64
        });
        let mut found = Vec::new();
        for info in &ports {
            let (name, receiver) = match info.product_id {
                PRO | PRO_RX => ("SCUF ENVISION PRO", info.product_id == PRO_RX),
                V2 | V2_RX => ("SCUF ENVISION PRO V2", info.product_id == V2_RX),
                _ => continue,
            };
            let key = sensible(info.serial.as_deref())
                .filter(|s| {
                    !ports.iter().any(|p| {
                        p.path != info.path && p.product_id == info.product_id && sensible(p.serial.as_deref()).as_ref() == Some(s)
                    })
                })
                .map_or_else(|| info.place(), |s| format!("{:04X}-{s}", info.product_id));
            let id = format!("scuf:{key}");
            let name = if receiver { format!("{name} receiver") } else { name.into() };
            found.push((Found { id, name, parent: None, is_tested: false }, info.clone()));
        }
        found.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        Ok(found)
    }
}

impl Family<dyn MeterDevice> for ScufFamily {
    fn name(&self) -> &str {
        "SCUF controller or receiver"
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        let found = self.scan()?;
        for meter in self.meters.all() {
            if !found.iter().any(|(f, info)| f.id == meter.identity.id && info == meter.wire.info()) {
                // Discovery sends no commands, even when an earlier connection has vanished.
                meter.wire.close();
            }
        }
        Ok(found.into_iter().map(|(f, _)| f).collect())
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.connect(id, limit)?.map(|meter| meter as Arc<dyn MeterDevice>))
    }
}

impl ScufFamily {
    fn connect(&self, id: &str, limit: &Limit) -> DeviceResult<Option<Arc<Meter>>> {
        let Some((found, info)) = self.scan()?.into_iter().find(|(f, _)| f.id == id) else { return Ok(None) };
        let place = self.meters.of(id);
        let mut held = lock_within(&place, limit)?;
        if let Some(old) = held.upgrade() {
            if old.wire.info() == &info && old.wire.check(limit).is_ok() {
                return Ok(Some(old));
            }
            limit.check()?;
            old.wire.close();
        }
        let child = match info.product_id {
            PRO_RX => Some(PRO),
            V2_RX => Some(V2),
            _ => None,
        };
        limit.check()?;
        let port = self.hid.open(&info)?;
        if port.info() != &info {
            port.close();
            return Err(DeviceError::lost("The SCUF controller changed during discovery."));
        }
        let wire = Link::new(port, child);
        // The dongle driver's firmware offset overlaps the Bragi status byte. Omit this field there.
        let firmware = if child.is_none() {
            optional(wire.get(0x13, limit), limit)?.and_then(|[major, minor, patch, _]| {
                (!matches!(major, 0 | 255) && minor != 255 && patch != 255).then(|| format!("{major}.{minor}.{patch}"))
            })
        } else {
            None
        };
        let identity = DeviceIdentity { id: found.id, name: found.name, firmware, is_tested: false };
        let meter = Arc::new(Meter {
            identity,
            wire,
            sample: Mutex::new((Instant::now(), vec![])),
            #[cfg(test)]
            state: Mutex::default(),
        });
        *held = Arc::downgrade(&meter);
        Ok(Some(meter))
    }
}

impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }

    fn close(&self) {
        self.wire.close();
    }
}

impl Meter {
    fn query(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        if !self.wire.paired(limit)? {
            return Ok(vec![]);
        }
        let level = optional(self.wire.get(0x0F, limit), limit)?.map(u16::from_le_bytes);
        let Some(level @ 1..=1000) = level else { return Ok(vec![]) };
        let mut out =
            vec![Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value: f64::from(level) / 10.0 }];
        if let Some(active) = optional(self.wire.get(0x10, limit), limit)?.and_then(|[b]| charging(b)) {
            out.push(Measured {
                id: "charging".into(),
                name: "Charging".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(active)),
            });
        }
        Ok(out)
    }
}

impl MeterDevice for Meter {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut sample = lock_within(&self.sample, limit)?;
        self.wire.check(limit)?;
        if Instant::now() >= sample.0 {
            let values = self.query(limit)?;
            let interval = if values.is_empty() { REAL.radio } else { REAL.battery };
            *sample = (Instant::now() + interval, values);
        }
        Ok(sample.1.clone())
    }
}
