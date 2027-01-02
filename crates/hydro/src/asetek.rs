// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{hydro,platinum}/<model>.go, getDeviceDataObject,
// getFirmware, transfer and speed/temperature getters (GPL-3.0-or-later).
// liquidctl liquidctl/driver/{asetek,asetek_pro}.py, Hydro690Lc and HydroPro
// model tables, get_status and _get_fan_speeds (GPL-3.0-or-later).
// OpenCorsairLink device.c and protocol/{asetek,asetekpro}/{core,fan,pump,temperature}.c,
// status requests, response sizes and echo bytes (GPL-2.0-or-later).
//! Asetek over an existing bulk USB driver. Register the cooler family alone
//! for control. The separate read-only family is for monitor-only clients.

mod control;
mod profile;
pub use control::AsetekCoolers;

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use nocue_core::{
    device::{ChannelReading, CoolingReading, Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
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
const COOLING_PREFIX: &str = "asetek-cooling:";
const PRO_HEADER: [u8; 2] = [0x12, 0x34];
const H115I_1040: [u8; 2] = [0, 2];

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

    fn candidates(&self, cooling: bool) -> DeviceResult<Vec<Candidate>> {
        let mut entries = BTreeMap::new();
        for info in self.usb.enumerate()? {
            let Some(&(_, name, protocol)) = MODELS.iter().find(|m| m.0 == info.product_id) else { continue };
            if info.path.is_empty() || info.place.is_empty() || info.place.contains(['/', '\\']) || info.place.chars().any(char::is_control)
            {
                continue;
            }
            // A previous choice about a meter can never authorize a write.
            let (prefix, suffix) = if cooling { (COOLING_PREFIX, "") } else { ("asetek:", " (monitor only)") };
            let id = format!("{prefix}{}", info.place);
            let found = Found { id: id.clone(), name: format!("Hydro {name}{suffix}"), parent: None, is_tested: false };
            entries.entry(id).and_modify(|item| *item = None).or_insert(Some(Candidate { info, found, protocol }));
        }
        Ok(entries.into_values().flatten().collect())
    }

    fn connect(&self, c: Candidate, consent: Option<Arc<AtomicBool>>, limit: &Limit) -> DeviceResult<Connection> {
        limit.check()?;
        let mut wire = Connection {
            identity: DeviceIdentity { id: c.found.id, name: c.found.name, firmware: None, is_tested: false },
            protocol: c.protocol,
            pro_header: PRO_HEADER,
            port: self.usb.open(&c.info, limit)?,
            closed: AtomicBool::new(false),
            consent,
        };
        // A cancelled request may leave an entire reply queued across exclusive opens.
        // Drain before the first request. A 690LC status has no echo to distinguish it.
        wire.check(limit)?;
        wire.port.discard_input(limit)?;
        let version = match wire.protocol {
            Pro(_) => {
                let msg = wire.exchange(&[0xaa], 7, limit)?;
                // liquidctl issue 536: this H115i PRO firmware uses 00 02
                // throughout. Pin the observed header to this connection.
                if c.info.product_id == 0x0c13 && msg[..7] == [0xaa, 0, 2, 1, 0, 4, 0] {
                    wire.pro_header = H115I_1040;
                } else if msg[0] != 0xaa || msg[1..3] != PRO_HEADER {
                    return Err(unexpected());
                }
                [msg[3], msg[4], msg[5], msg[6]]
            }
            _ => {
                let msg = wire.status(limit)?;
                if wire.consent.is_some() {
                    coolant(msg[10], msg[14])?;
                }
                version690(&msg)
            }
        };
        wire.identity.firmware = Some(firmware(version)?);
        Ok(wire)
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
        Ok(self.candidates(false)?.into_iter().map(|c| c.found).collect())
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some(c) = self.candidates(false)?.into_iter().find(|c| c.found.id == id) else { return Ok(None) };
        Ok(Some(Arc::new(self.connect(c, None, limit)?)))
    }
}

struct Connection {
    identity: DeviceIdentity,
    protocol: Protocol,
    pro_header: [u8; 2],
    port: Box<dyn UsbConnection>,
    closed: AtomicBool,
    consent: Option<Arc<AtomicBool>>,
}

fn unexpected() -> DeviceError {
    DeviceError::bad_reply("Unexpected Hydro reply. Close other monitoring software and try again.")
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

fn coolant(whole: u8, tenths: u8) -> DeviceResult<f64> {
    if !(1..=99).contains(&whole) || tenths > 9 {
        return Err(unexpected());
    }
    Ok(f64::from(whole) + f64::from(tenths) / 10.0)
}

fn speed(index: u8, bytes: [u8; 2]) -> ChannelReading {
    let value = u16::from_be_bytes(bytes);
    ChannelReading { index, rpm: (value <= 10_000).then_some(value), duty: None }
}

impl Connection {
    fn live(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The Hydro cooler is disconnected."));
        }
        limit.check()
    }

    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        self.live(limit)?;
        if self.consent.as_ref().is_some_and(|allowed| !allowed.load(Ordering::Acquire)) {
            return Err(DeviceError::lost("Permission to control this Hydro cooler ended."));
        }
        Ok(())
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
        if Some(&msg[0]) != request.first() || msg[1..3] != self.pro_header || matches!(request, [0x41, fan] if *fan != msg[3]) {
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

impl Device for Connection {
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

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl Connection {
    // 690LC has no echo. Require a matching firmware and credible coolant
    // in the 32-byte status returned after a command as well as on a read.
    fn check690(&self, msg: &[u8; 64]) -> DeviceResult<f64> {
        if self.identity.firmware.as_ref() != Some(&firmware(version690(msg))?) {
            return Err(unexpected());
        }
        coolant(msg[10], msg[14])
    }

    fn sample(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let mut reading = CoolingReading::default();
        if let Pro(fans) = self.protocol {
            let len = if self.pro_header == H115I_1040 { 5 } else { 6 };
            let msg = self.pro(&[0xa9], len, limit)?;
            reading.coolant = Some(coolant(msg[3], msg[4])?);
            for i in 0..fans {
                match self.pro(&[0x41, i], 6, limit) {
                    Ok(msg) => reading.channels.push(speed(i + 1, [msg[4], msg[5]])),
                    Err(e) => return Ok(CoolingReading { broken: Some(e), ..reading }),
                }
            }
            match self.pro(&[0x31], 5, limit) {
                Ok(msg) => reading.channels.push(speed(0, [msg[3], msg[4]])),
                Err(e) => reading.broken = Some(e),
            }
        } else {
            let msg = self.status(limit)?;
            reading.coolant = Some(self.check690(&msg)?);
            reading.channels.push(speed(1, [msg[0], msg[1]]));
            reading.channels.push(speed(0, [msg[8], msg[9]]));
        }
        Ok(reading)
    }
}

impl MeterDevice for Connection {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let reading = self.sample(limit)?;
        if let Some(e) = reading.broken {
            return Err(e);
        }
        let value = reading.coolant.ok_or_else(unexpected)?;
        let mut list = vec![Measured { id: "coolant".into(), name: "Coolant".into(), kind: SensorKind::Temperature, value }];
        for channel in reading.channels {
            let Some(rpm) = channel.rpm else { continue };
            let (id, name) = match channel.index {
                0 => ("pump.rpm".into(), "Pump speed".into()),
                n => (format!("fan{n}.rpm"), format!("Fan {n} speed")),
            };
            list.push(Measured { id, name, kind: SensorKind::Speed, value: f64::from(rpm) });
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests;
