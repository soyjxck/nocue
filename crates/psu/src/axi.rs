// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/psudongle/psudongle.go, setupDevice, Read, encode, decode,
// getProduct, getInputVoltage and getDeviceData (GPL-3.0-or-later).
// AX1600i protocol, registers and timing from charlescao460/psu-usb-to-pmbus
// src/psu/corsair_ax1600i/{backend,protocol}.cpp and doc/psu/Corsair_AX1600i.md,
// copyright (c) 2026 Shirui Cao, MIT. Only wire format facts used here.
// AX1500i 1C02 CP2103 serial interface (115200 8N1) verified upstream:
// https://lkml.iu.edu/hypermail/linux/kernel/2609.1/08311.html
//! Read-only AXi monitoring over a serial bridge or the AX1600i bulk USB
//! bridge. Only global PSU registers are read. No fan or rail changes.

use crate::{
    curve::{CURVE, Curve},
    data::{add_load, add_max_temperature, linear11, reading},
};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    sensor::SensorKind::{Current, Power, Speed, Temperature, Voltage},
    state::DeviceKind,
    usb::{UsbConnection, UsbInfo, UsbSystem},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const DONGLE: u16 = 0x1c00;
const AX1500: u16 = 0x1c02;
const AX1600: u16 = 0x1c11;
// Bridge initialization only, separate from PMBus. AX1500i trace and ACK:
// https://github.com/liquidctl/liquidctl/issues/332 (2026-09-10).
const SETUP: [u8; 7] = [0x11, 0x02, 0x64, 0, 0, 0, 0];
const SYMBOLS: [u8; 16] = [0x55, 0x56, 0x59, 0x5a, 0x65, 0x66, 0x69, 0x6a, 0x95, 0x96, 0x99, 0x9a, 0xa5, 0xa6, 0xa9, 0xaa];

pub struct AxiFamily {
    usb: Arc<dyn UsbSystem>,
}

impl AxiFamily {
    pub fn new(usb: Arc<dyn UsbSystem>) -> Self {
        Self { usb }
    }
    fn ports(&self) -> DeviceResult<BTreeMap<String, UsbInfo>> {
        let mut ports = BTreeMap::new();
        for info in self.usb.enumerate()? {
            if !matches!(info.product_id, DONGLE | AX1500 | AX1600)
                || info.path.is_empty()
                || info.place.is_empty()
                || info.place.contains(['/', '\\'])
                || info.place.chars().any(char::is_control)
            {
                continue;
            }
            ports.entry(format!("psu-axi:{}", info.place)).and_modify(|item| *item = None).or_insert(Some(info));
        }
        Ok(ports.into_iter().filter_map(|(id, info)| Some((id, info?))).collect())
    }
}

impl Family<dyn MeterDevice> for AxiFamily {
    fn name(&self) -> &str {
        "Corsair AXi"
    }
    fn products(&self) -> Vec<u16> {
        vec![DONGLE, AX1500, AX1600]
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self
            .ports()?
            .into_iter()
            .map(|(id, info)| {
                let name = match info.product_id {
                    AX1500 => "AX1500i",
                    AX1600 => "AX1600i",
                    _ => "Corsair LINK USB dongle",
                };
                Found { id, name: name.into(), parent: None, is_tested: false }
            })
            .collect())
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some(info) = self.ports()?.remove(id) else { return Ok(None) };
        limit.check()?;
        let bulk = info.product_id == AX1600;
        let bridge = Bridge { port: self.usb.open(&info, limit)?, closed: AtomicBool::new(false), turn: Mutex::new(None), bulk };
        bridge.transfer(&SETUP, &mut [], limit)?;
        let product = bridge.query::<7>(0x9a, limit)?;
        let text = std::str::from_utf8(&product).map_err(|_| invalid())?.trim_end_matches(['\0', ' ']).to_ascii_uppercase();
        // The product field is seven bytes and can omit the final i.
        let watts = match (info.product_id, text.strip_suffix('I').unwrap_or(&text)) {
            (DONGLE, "AX760") => 760,
            (DONGLE, "AX860") => 860,
            (DONGLE, "AX1200") => 1200,
            (DONGLE | AX1500, "AX1500") => 1500,
            (AX1600, "AX1600") => 1600,
            _ => return Err(DeviceError::not_allowed("No supported AXi power supply answered the Corsair LINK bridge.")),
        };
        let identity = DeviceIdentity { id: id.into(), name: format!("AX{watts}i"), firmware: None, is_tested: false };
        Ok(Some(Arc::new(Supply { identity, bridge, watts: f64::from(watts), curve: Mutex::new(Curve::saved(options)) })))
    }
}

fn invalid() -> DeviceError {
    DeviceError::bad_reply("Unexpected Corsair LINK power supply reply.")
}

fn encode(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x54];
    for &value in data {
        out.push(SYMBOLS[usize::from(value & 15)]);
        out.push(SYMBOLS[usize::from(value >> 4)]);
    }
    out.push(0);
    out
}

fn nibble(symbol: u8) -> DeviceResult<u8> {
    SYMBOLS.iter().position(|&s| s == symbol).map(|n| n as u8).ok_or_else(invalid)
}

struct Bridge {
    port: Box<dyn UsbConnection>,
    closed: AtomicBool,
    turn: Mutex<Option<Instant>>,
    bulk: bool,
}

impl Bridge {
    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The Corsair LINK power supply is disconnected."));
        }
        limit.check()
    }

    fn wait(&self, until: Instant, limit: &Limit) -> DeviceResult<()> {
        while let Some(remaining) = until.checked_duration_since(Instant::now()) {
            self.check(limit)?;
            std::thread::sleep(remaining.min(limit.remaining()).min(Duration::from_millis(10)));
        }
        self.check(limit)
    }

    // Accept bare records for legacy serial queries. The bridge setup ACK
    // and all USB bulk replies must include the trailing zero.
    fn transfer(&self, data: &[u8], out: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        let mut reply = [0; 256];
        let request = encode(data);
        let mut retries = 3;
        let n = loop {
            if self.bulk {
                self.wait(Instant::now() + Duration::from_millis(5), limit)?;
            }
            let n = self.port.exchange(&request, &mut reply, limit)?;
            self.check(limit)?;
            // Only a complete, empty AX1600i record is safe to repeat.
            if self.bulk && n == 1 && reply[0] == 0 && retries > 0 {
                retries -= 1;
                continue;
            }
            break n;
        };
        let end = 1 + 2 * out.len();
        let terminated = n == end + 1 && reply.get(end) == Some(&0);
        if n > reply.len() || reply[0] != 0xa8 || !terminated && (self.bulk || data == SETUP || n != end) {
            return Err(invalid());
        }
        for (byte, pair) in out.iter_mut().zip(reply[1..end].as_chunks::<2>().0) {
            *byte = nibble(pair[0])? | (nibble(pair[1])? << 4);
        }
        Ok(())
    }

    fn query<const N: usize>(&self, register: u8, limit: &Limit) -> DeviceResult<[u8; N]> {
        // Two or three passing exchanges for one read. Only the first contains the
        // register, so a second caller must wait through the data response.
        let mut next = loop {
            self.check(limit)?;
            match self.turn.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) => std::thread::sleep(limit.remaining().min(Duration::from_millis(1))),
                Err(TryLockError::Poisoned(_)) => return Err(DeviceError::lost("The AXi query was interrupted.")),
            }
        };
        if let Some(until) = *next {
            self.wait(until, limit)?;
        }
        let mut bytes = [0; N];
        let result = (|| {
            self.transfer(&[0x13, 3, 6, 1, 7, N as u8, register], &mut [], limit)?;
            if self.bulk {
                let mut status = [0];
                self.transfer(&[0x12], &mut status, limit)?;
                if status != [0] {
                    return Err(invalid());
                }
            }
            self.transfer(&[8, 7, N as u8], &mut bytes, limit)
        })();
        if let Err(error) = result {
            // No register echo. A late reply must never become the next value.
            self.close();
            return Err(error);
        }
        if self.bulk {
            *next = Some(Instant::now() + Duration::from_millis(100));
        }
        Ok(bytes)
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.port.close();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}

struct Supply {
    identity: DeviceIdentity,
    bridge: Bridge,
    watts: f64,
    curve: Mutex<Curve>,
}

impl Device for Supply {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::PowerSupply)
    }
    fn options(&self) -> Vec<DeviceOption> {
        self.curve.lock().map(|curve| vec![curve.option(false)]).unwrap_or_default()
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.bridge.check(limit)?;
        if id != CURVE {
            return Err(DeviceError::not_allowed("Only fan curve previews are available on this power supply."));
        }
        self.curve.lock().map_err(|_| invalid())?.replace(value)
    }
    fn close(&self) {
        self.bridge.close();
    }
}

impl MeterDevice for Supply {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut out = Vec::new();
        let mut sample = |register, id: &str, name: &str, kind, min, max| -> DeviceResult<()> {
            let value = linear11(self.bridge.query::<2>(register, limit)?);
            if (min..=max).contains(&value) {
                out.push(reading(id, name, kind, value));
            }
            Ok(())
        };
        for (register, id, name, kind, min, max) in [
            (0x88, "voltage.in", "Input voltage", Voltage, 70.0, 300.0),
            (0x8d, "temperature.vrm", "VRM temperature", Temperature, 1.0, 150.0),
            (0x8e, "temperature.case", "PSU case temperature", Temperature, 1.0, 125.0),
            (0x90, "fan.rpm", "Fan speed", Speed, 0.0, 10000.0),
        ] {
            sample(register, id, name, kind, min, max)?;
        }
        if self.bridge.bulk {
            sample(0x89, "current.in", "Input current", Current, 0.0, 30.0)?;
            sample(0x97, "power.in", "Input power", Power, 0.0, 3000.0)?;
            // The AX1600i's native total can disagree with the sum of the
            // rails. Keep it out of power.out and never derive efficiency.
            if limit.remaining() > Duration::from_millis(210) {
                sample(0xee, "power.native", "Reported output power", Power, 0.0, self.watts * 1.5)?;
            }
        } else if self.watts == 1500.0 {
            // The AX1500i rail sum can even exceed input power. Do not derive load from it.
            sample(0xee, "power.native", "Reported rail sum", Power, 0.0, self.watts * 1.5)?;
        } else {
            sample(0xee, "power.out", "Total output power", Power, 0.0, self.watts * 1.5)?;
        }
        add_max_temperature(&mut out);
        add_load(&mut out, self.watts);
        if let Ok(curve) = self.curve.lock() {
            curve.preview(&mut out);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
