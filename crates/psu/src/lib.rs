// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only HXi, RMi and AXi monitoring. Case fans can follow `temperature.max`
//! on a separate controller. noCUE leaves PSU fan control and protection unchanged.
//! The AXi dongle (1C00) exposes a serial port, outside the HID transport.
#![forbid(unsafe_code)]

mod axi;
mod data;
mod protocol;
#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use axi::AxiFamily;

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{data::Model, protocol::Wire};

const CORSAIR: u16 = 0x1b1c;

pub struct PsuFamily {
    hid: Arc<dyn HidSystem>,
    mutex: Arc<SharedMutex>,
}

impl PsuFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, mutex: Arc::new(SharedMutex::new(CORSAIR_MUTEX)) }
    }

    fn supplies(&self) -> DeviceResult<Vec<(Found, HidInfo, &'static Model)>> {
        let mut supplies = Vec::new();
        for info in self.hid.enumerate(CORSAIR)? {
            // Single-interface HID devices can have no &mi_ in the Windows path.
            if info.vendor_id != CORSAIR || !matches!(info.interface, None | Some(0)) {
                continue;
            }
            let Some(model) = data::MODELS.iter().find(|m| m.pid == info.product_id) else { continue };
            let key = info
                .serial
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
                .map_or_else(|| format!("{:04X}", info.product_id), str::to_owned);
            let found = Found { id: format!("psu-hid:{key}"), name: model.name.into(), parent: None, is_tested: false };
            supplies.push((found, info, model));
        }
        supplies.sort_by(|(a, x, _), (b, y, _)| {
            a.id.cmp(&b.id).then_with(|| protocol::usable(y).cmp(&protocol::usable(x))).then(x.path.cmp(&y.path))
        });
        supplies.dedup_by(|a, b| a.0.id == b.0.id);
        Ok(supplies)
    }
}

impl Family<dyn MeterDevice> for PsuFamily {
    fn name(&self) -> &str {
        "Corsair HXi and RMi"
    }

    fn products(&self) -> Vec<u16> {
        data::MODELS.iter().map(|model| model.pid).collect()
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.supplies()?.into_iter().map(|(found, _, _)| found).collect())
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let supplies = self.supplies()?;
        limit.check()?;
        let Some((found, info, model)) = supplies.into_iter().find(|(f, _, _)| f.id == id) else { return Ok(None) };
        if !protocol::usable(&info) {
            return Err(DeviceError::bad_reply("Cannot access the power supply. Close other monitoring programs and try again."));
        }
        let wire = Wire::new(self.hid.open(&info)?, self.mutex.clone());
        wire.init(limit)?;
        let identity = DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false };
        Ok(Some(Arc::new(Supply { wire, identity, model })))
    }
}

struct Supply {
    wire: Wire,
    identity: DeviceIdentity,
    model: &'static Model,
}

impl Device for Supply {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn close(&self) {
        self.wire.close();
    }
}

impl MeterDevice for Supply {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        self.wire.read(self.model, limit)
    }
}
