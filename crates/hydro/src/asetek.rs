// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{hydro,platinum}/<model>.go, getDeviceDataObject,
// getFirmware, transfer and speed/temperature getters (GPL-3.0-or-later).
// liquidctl liquidctl/driver/{asetek,asetek_pro}.py, Hydro690Lc and HydroPro
// model tables, get_status and _get_fan_speeds (GPL-3.0-or-later).
// OpenCorsairLink device.c and protocol/{asetek,asetekpro}/{core,fan,pump,temperature}.c,
// status requests, response sizes and echo bytes (GPL-2.0-or-later).
//! Monitoring over an existing bulk USB driver. Every command is a passing
//! query. No initialization of cooling, alarms or lighting, and no handback.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    limit::Limit,
    option::Options,
    sensor::SensorKind,
    state::DeviceKind,
    usb::{UsbConnection, UsbInfo, UsbSystem},
};

#[derive(Clone, Copy)]
enum Protocol {
    Padded690,
    Hydro690,
    Pro(u8),
}

use Protocol::*;
const MODELS: &[(u16, &str, Protocol)] = &[
    (0x0c02, "H80i GT", Padded690),
    (0x0c03, "H100i GTX", Padded690),
    (0x0c07, "H110i GTX", Padded690),
    (0x0c08, "H80i v2", Hydro690),
    (0x0c09, "H100i v2", Hydro690),
    (0x0c0a, "H115i", Hydro690),
    (0x0c12, "H150i PRO", Pro(3)),
    (0x0c13, "H115i PRO", Pro(2)),
    (0x0c15, "H100i PRO", Pro(2)),
];

pub struct AsetekFamily {
    usb: Arc<dyn UsbSystem>,
}

struct Candidate {
    info: UsbInfo,
    found: Found,
    protocol: Protocol,
}

impl AsetekFamily {
    pub fn new(usb: Arc<dyn UsbSystem>) -> Self {
        Self { usb }
    }

    fn candidates(&self) -> DeviceResult<Vec<Candidate>> {
        let mut entries = BTreeMap::new();
        for info in self.usb.enumerate()? {
            let Some(&(_, name, protocol)) = MODELS.iter().find(|m| m.0 == info.product_id) else { continue };
            if info.path.is_empty() || info.place.is_empty() || info.place.contains(['/', '\\']) || info.place.chars().any(char::is_control)
            {
                continue;
            }
            let id = format!("asetek:{}", info.place);
            let found = Found { id: id.clone(), name: format!("Hydro {name} (monitor only)"), parent: None, is_tested: false };
            entries.entry(id).and_modify(|item| *item = None).or_insert(Some(Candidate { info, found, protocol }));
        }
        Ok(entries.into_values().flatten().collect())
    }
}

impl Family<dyn MeterDevice> for AsetekFamily {
    fn name(&self) -> &str {
        "Hydro Asetek"
    }
    fn products(&self) -> Vec<u16> {
        MODELS.iter().map(|m| m.0).collect()
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.candidates()?.into_iter().map(|c| c.found).collect())
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some(c) = self.candidates()?.into_iter().find(|c| c.found.id == id) else { return Ok(None) };
        limit.check()?;
        let mut meter = Meter {
            identity: DeviceIdentity { id: c.found.id, name: c.found.name, firmware: None, is_tested: false },
            protocol: c.protocol,
            port: self.usb.open(&c.info, limit)?,
            closed: AtomicBool::new(false),
        };
        let version = match meter.protocol {
            Pro(_) => {
                let msg = meter.pro(&[0xaa], 7, limit)?;
                [msg[3], msg[4], msg[5], msg[6]]
            }
            _ => version690(&meter.status(limit)?),
        };
        meter.identity.firmware = Some(firmware(version)?);
        Ok(Some(Arc::new(meter)))
    }
}

struct Meter {
    identity: DeviceIdentity,
    protocol: Protocol,
    port: Box<dyn UsbConnection>,
    closed: AtomicBool,
}

fn unexpected() -> DeviceError {
    DeviceError::bad_reply("Unexpected Hydro monitor reply. Close other monitoring software and try again.")
}

fn firmware([a, b, c, d]: [u8; 4]) -> DeviceResult<String> {
    if [a, b, c, d] == [0; 4] || [a, b, c, d] == [255; 4] {
        return Err(unexpected());
    }
    Ok(format!("{a}.{b}.{c}.{d}"))
}

fn version690(msg: &[u8; 64]) -> [u8; 4] {
    // OpenLinkHub uses bytes 4..6. Both liquidctl and OpenCorsairLink
    // identify bytes 23..26 as the firmware in this status format.
    [msg[23], msg[24], msg[25], msg[26]]
}

fn coolant(whole: u8, tenths: u8) -> DeviceResult<Measured> {
    if !(1..=99).contains(&whole) || tenths > 9 {
        return Err(unexpected());
    }
    let value = f64::from(whole) + f64::from(tenths) / 10.0;
    Ok(Measured { id: "coolant".into(), name: "Coolant".into(), kind: SensorKind::Temperature, value })
}

fn speed(list: &mut Vec<Measured>, fan: Option<u8>, bytes: [u8; 2]) {
    let value = u16::from_be_bytes(bytes);
    if value <= 10_000 {
        let (id, name) = match fan {
            Some(n) => (format!("fan{n}.rpm"), format!("Fan {n} speed")),
            None => ("pump.rpm".into(), "Pump speed".into()),
        };
        list.push(Measured { id, name, kind: SensorKind::Speed, value: f64::from(value) });
    }
}

impl Meter {
    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The Hydro monitor is disconnected."));
        }
        limit.check()
    }

    // The transport serializes each entire request and reply. Every read
    // identifies its own sensor, so there is no shared channel selector.
    fn exchange(&self, request: &[u8], len: usize, limit: &Limit) -> DeviceResult<[u8; 64]> {
        self.check(limit)?;
        let mut msg = [0; 64];
        let n = self.port.exchange(request, &mut msg, limit)?;
        self.check(limit)?;
        if n != len {
            return Err(unexpected());
        }
        Ok(msg)
    }

    fn pro(&self, request: &[u8], len: usize, limit: &Limit) -> DeviceResult<[u8; 64]> {
        let msg = self.exchange(request, len, limit)?;
        if Some(&msg[0]) != request.first() || msg[1..3] != [0x12, 0x34] || request.get(1).is_some_and(|fan| *fan != msg[3]) {
            return Err(unexpected());
        }
        Ok(msg)
    }

    fn status(&self, limit: &Limit) -> DeviceResult<[u8; 64]> {
        // OpenCorsairLink sends the 32-byte form. OpenLinkHub uses the
        // one-byte form on the v2 and H115i. Avoid liquidctl's 14 LUID
        // request and use only the explicit read-only runtime command.
        let mut request = [0; 32];
        request[0] = 0x20;
        let n = if matches!(self.protocol, Padded690) { 32 } else { 1 };
        self.exchange(&request[..n], 32, limit)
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
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.port.close();
        }
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.close();
    }
}

impl MeterDevice for Meter {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut list = Vec::new();
        if let Pro(fans) = self.protocol {
            let msg = self.pro(&[0xa9], 6, limit)?;
            list.push(coolant(msg[3], msg[4])?);
            for i in 0..fans {
                let msg = self.pro(&[0x41, i], 6, limit)?;
                speed(&mut list, Some(i + 1), [msg[4], msg[5]]);
            }
            let msg = self.pro(&[0x31], 5, limit)?;
            speed(&mut list, None, [msg[3], msg[4]]);
        } else {
            let msg = self.status(limit)?;
            // The 690LC frame has no echo. Require the same firmware on
            // every sample as well as an exact length and credible coolant.
            if self.identity.firmware.as_ref() != Some(&firmware(version690(&msg))?) {
                return Err(unexpected());
            }
            list.push(coolant(msg[10], msg[14])?);
            speed(&mut list, Some(1), [msg[0], msg[1]]);
            speed(&mut list, None, [msg[8], msg[9]]);
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests;
