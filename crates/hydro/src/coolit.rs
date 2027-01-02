// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl liquidctl/driver/coolit.py (initialize, get_status, _sequence, _send_commands,
// _send_buffer), Roberto Marques, Serphentas and contributors, GPL-3.0-or-later.
// OpenCorsairLink device.c, include/protocol/coolit.h, protocol/coolit/temperature.c
// and lowlevel/coolit.c, Sean Nelson and contributors, GPL-2.0-or-later.
//! Older CoolIT bridges share one USB product number. Read only the single
//! internal sensor on identified AIOs. The RPM queries in liquidctl require
//! a fan selector write, so this meter deliberately omits them. It never
//! takes over the controller and needs no handback, even after a failure.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::Options,
    sensor::SensorKind,
    state::DeviceKind,
};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

const CORSAIR: u16 = 0x1b1c;
const BRIDGE: u16 = 0x0c04;
const REPORT: usize = 65; // Windows includes report ID 0.

pub struct CoolitFamily {
    hid: Arc<dyn HidSystem>,
    mutex: Arc<SharedMutex>,
}

impl CoolitFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self { hid, mutex: Arc::new(SharedMutex::new(CORSAIR_MUTEX)) }
    }

    fn bridges(&self) -> DeviceResult<BTreeMap<String, HidInfo>> {
        let mut bridges = BTreeMap::new();
        for info in self.hid.enumerate(CORSAIR)? {
            // Windows Integrated USB Bridge descriptor, reported in
            // https://forums.aida64.com/topic/4295-corsair-h110i/
            if info.vendor_id != CORSAIR
                || info.product_id != BRIDGE
                || !matches!(info.interface, None | Some(0))
                || (info.usage_page, info.usage) != (0xff00, 1)
                || info.input_len != REPORT
                || info.output_len != REPORT
                || info.feature_len != 0
                || info.path.is_empty()
            {
                continue;
            }
            let key = info
                .serial
                .as_deref()
                .map(str::trim)
                .filter(|s| (1..=64).contains(&s.len()) && !s.contains(['/', '\\', '@']) && !s.chars().any(char::is_control))
                .map_or_else(|| info.place(), str::to_owned);
            // A duplicate serial or ambiguous collection cannot identify one bridge.
            bridges.entry(format!("coolit:{key}")).and_modify(|entry| *entry = None).or_insert(Some(info));
        }
        Ok(bridges.into_iter().filter_map(|(id, info)| Some((id, info?))).collect())
    }
}

impl Family<dyn MeterDevice> for CoolitFamily {
    fn name(&self) -> &str {
        "Hydro CoolIT"
    }

    fn products(&self) -> Vec<u16> {
        vec![BRIDGE]
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self
            .bridges()?
            .into_keys()
            .map(|id| Found { id, name: "Corsair LINK USB bridge".into(), parent: None, is_tested: false })
            .collect())
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some(info) = self.bridges()?.remove(id) else { return Ok(None) };
        limit.check()?;
        let bridge =
            Bridge { hid: self.hid.open(&info)?, mutex: self.mutex.clone(), closed: AtomicBool::new(false), sequence: AtomicU8::new(2) };
        if bridge.hid.info() != &info {
            return Err(DeviceError::lost("The Corsair LINK bridge changed while opening."));
        }
        // OpenCorsairLink device.c. The same PID also occurs on nodes and the
        // Commander Mini. Never call an arbitrary probe on those devices coolant.
        let name = match bridge.query(Query::Model, limit)?[0] {
            0x3b => "H80i",
            0x3c => "H100i",
            0x40 => "H100i GT",
            0x41 => "H110i GT",
            0x42 => "H110i",
            _ => return Err(DeviceError::not_allowed("This Corsair LINK model has no verified coolant sensor.")),
        };
        if bridge.query(Query::SensorCount, limit)?[0] != 1 {
            return Err(DeviceError::bad_reply("Cannot identify the coolant sensor on this Corsair LINK bridge."));
        }
        let [patch, version] = bridge.query(Query::Firmware, limit)?;
        let firmware = (version != 0 && version != 0xff && patch != 0xff).then(|| format!("{}.{}.{patch}", version >> 4, version & 15));
        let identity = DeviceIdentity { id: id.into(), name: format!("Hydro {name} (monitor only)"), firmware, is_tested: false };
        Ok(Some(Arc::new(Meter { identity, bridge })))
    }
}

// All requests are passing reads. No write opcode or caller-supplied payload.
enum Query {
    Model,
    SensorCount,
    Firmware,
    Coolant,
}

struct Bridge {
    hid: Box<dyn HidConnection>,
    mutex: Arc<SharedMutex>,
    closed: AtomicBool,
    sequence: AtomicU8,
}

impl Bridge {
    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The Corsair LINK bridge is closed."));
        }
        limit.check()
    }

    fn query(&self, query: Query, limit: &Limit) -> DeviceResult<[u8; 2]> {
        let (op, register) = match query {
            Query::Model => (0x07, 0x00),
            Query::SensorCount => (0x07, 0x0d),
            Query::Firmware => (0x09, 0x01),
            Query::Coolant => (0x09, 0x0e),
        };
        self.check(limit)?;
        let _guard = self
            .mutex
            .acquire(Duration::from_millis(100), limit, &self.closed)?
            .ok_or_else(|| DeviceError::timeout("The Corsair LINK bridge is busy."))?;
        // Opening a meter can have a two-second budget. The cooling loops share this guard.
        let limit = &limit.at_most(Duration::from_millis(150));
        self.check(limit)?;
        self.hid.discard_input()?;
        self.check(limit)?;
        let seq = self.sequence.load(Ordering::Relaxed);
        self.sequence.store(if seq == 31 { 1 } else { seq + 1 }, Ordering::Relaxed);
        let mut request = [0; REPORT];
        request[..5].copy_from_slice(&[0, 3, seq, op, register]);
        self.hid.write(&request, limit)?;
        self.check(limit)?;
        let mut response = [0; REPORT];
        let length = self.hid.read(&mut response, limit)?;
        self.check(limit)?;
        // The bridge echoes only the sequence and read width, with no length
        // or register field. See the 0C04 captures documented at
        // https://gist.github.com/sanmai/cf2580224297962d5a9ec08cd4d808e4.
        if length != REPORT || !response.starts_with(&[0, seq, op]) {
            return Err(DeviceError::bad_reply("Unexpected Corsair LINK sensor reply."));
        }
        Ok([response[3], response[4]])
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}

struct Meter {
    identity: DeviceIdentity,
    bridge: Bridge,
}

impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        // The app offers a transfer of cooling control for DeviceKind::Cooler.
        Some(DeviceKind::Accessory)
    }
    fn close(&self) {
        self.bridge.close();
    }
}

impl MeterDevice for Meter {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let [fraction, whole] = self.bridge.query(Query::Coolant, limit)?;
        // liquidctl get_status divides by 255. OpenCorsairLink uses 256.
        // Use the slightly higher reading and omit disconnected or invalid data.
        let value = f64::from(whole) + f64::from(fraction) / 255.0;
        if !(1.0..=100.0).contains(&value) {
            return Ok(Vec::new());
        }
        Ok(vec![Measured { id: "coolant".into(), name: "Coolant".into(), kind: SensorKind::Temperature, value }])
    }
}

#[cfg(test)]
mod tests;
