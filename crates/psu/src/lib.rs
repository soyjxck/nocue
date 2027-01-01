// SPDX-License-Identifier: GPL-3.0-or-later
//! HXi, RMi and AXi monitoring. On verified HID models an existing manual
//! request can be raised by a live curve, raised to full duty or handed back to the PSU. We never
//! switch to manual mode or change protection settings.
//! The AXi dongle (1C00) exposes a serial port, outside the HID transport.
#![forbid(unsafe_code)]

mod axi;
mod curve;
mod data;
mod protocol;
#[cfg(test)]
mod tests;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub use axi::AxiFamily;

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::{HidInfo, HidSystem},
    limit::Limit,
    option::{DeviceOption, OptionKind, OptionValue, Options},
    state::DeviceKind,
};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{data::Model, protocol::Wire};

const CORSAIR: u16 = 0x1b1c;
const RAILS: &str = "psu.readRails";
const LIMITS: &str = "psu.readLimits";
const CHECK_FAN: &str = "psu.checkFan";

fn serial(info: &HidInfo) -> Option<&str> {
    info.serial.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
}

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
            let key = serial(&info).map_or_else(|| format!("{:04X}", info.product_id), str::to_owned);
            let found = Found { id: format!("psu-hid:{key}"), name: model.name.into(), parent: None, is_tested: false };
            supplies.push((found, info, model));
        }
        supplies.sort_by(|(a, x, _), (b, y, _)| {
            a.id.cmp(&b.id).then_with(|| protocol::usable(y).cmp(&protocol::usable(x))).then(x.path.cmp(&y.path))
        });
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
        let mut found: Vec<_> = self.supplies()?.into_iter().map(|(found, _, _)| found).collect();
        found.dedup_by(|a, b| a.id == b.id);
        Ok(found)
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let supplies = self.supplies()?;
        limit.check()?;
        let mut matching = supplies.into_iter().filter(|(f, _, _)| f.id == id);
        let Some((found, info, model)) = matching.next() else { return Ok(None) };
        if !protocol::usable(&info) {
            return Err(DeviceError::bad_reply("Cannot access the power supply. Close other monitoring programs and try again."));
        }
        // Duplicate serials and multiple supplies sharing a PID fallback can
        // still be monitored, but we can't tell which one the user meant.
        let unique = matching.next().is_none() && (info.serial.is_none() || serial(&info).is_some());
        let hid = if unique && info.serial.is_some() { self.hid.open_verified(&info)? } else { self.hid.open(&info)? };
        if hid.info() != &info {
            hid.close();
            return Err(DeviceError::lost("The power supply changed. Check the connection and try again."));
        }
        let mut wire = Wire::new(hid, self.mutex.clone());
        wire.init(model, unique, options, limit)?;
        let identity = DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false };
        // Fan actions are never restored from configuration.
        let enabled = |id, default| {
            AtomicBool::new(match options.get(id) {
                Some(OptionValue::Switch(value)) => *value,
                _ => default,
            })
        };
        Ok(Some(Arc::new(Supply {
            wire,
            identity,
            model,
            rails: enabled(RAILS, true),
            limits: enabled(LIMITS, false),
            check_fan: enabled(CHECK_FAN, false),
        })))
    }
}

struct Supply {
    wire: Wire,
    identity: DeviceIdentity,
    model: &'static Model,
    rails: AtomicBool,
    limits: AtomicBool,
    check_fan: AtomicBool,
}

impl Device for Supply {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::PowerSupply)
    }

    fn options(&self) -> Vec<DeviceOption> {
        let monitor = |id: &str, name: &str, flag: &AtomicBool, default| DeviceOption {
            id: id.into(),
            name: name.into(),
            group: "Power supply monitoring".into(),
            kind: OptionKind::Switch,
            value: OptionValue::Switch(flag.load(Ordering::Relaxed)),
            usual: OptionValue::Switch(default),
            is_kept: false,
            reopens: false,
        };
        let mut options = vec![
            monitor(RAILS, "Read individual rails", &self.rails, true),
            monitor(LIMITS, "Read limits for individual rails", &self.limits, false),
            monitor(CHECK_FAN, "Check RPM at fixed duty", &self.check_fan, false),
        ];
        self.wire.fan_options(&mut options);
        options
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        match (id, value) {
            (RAILS, OptionValue::Switch(on)) => self.rails.store(*on, Ordering::Relaxed),
            (LIMITS, OptionValue::Switch(on)) => self.limits.store(*on, Ordering::Relaxed),
            (CHECK_FAN, OptionValue::Switch(on)) => self.check_fan.store(*on, Ordering::Relaxed),
            (curve::CURVE, value) => return self.wire.set_curve(value, limit),
            (protocol::FAN_ACTION, OptionValue::Choice(action)) => return self.wire.change_fan(action, limit),
            _ => return Err(DeviceError::not_allowed("Choose one of the available power supply settings.")),
        }
        Ok(())
    }

    fn close(&self) {
        self.wire.close();
    }
}

impl MeterDevice for Supply {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let poll = protocol::Poll {
            rails: self.rails.load(Ordering::Relaxed),
            limits: self.limits.load(Ordering::Relaxed),
            check_fan: self.check_fan.load(Ordering::Relaxed),
        };
        self.wire.read(self.model, poll, limit)
    }
}
