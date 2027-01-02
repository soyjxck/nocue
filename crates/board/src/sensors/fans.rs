// SPDX-License-Identifier: GPL-3.0-or-later
// Sensor paths and missing-value conventions from LibreHardwareMonitor 0.9.4 (MPL-2.0),
// LibreHardwareMonitor/WMI/Sensor.cs and LibreHardwareMonitorLib/Hardware/{Sensor,Motherboard/SuperIOHardware}.cs,
// and Open Hardware Monitor (MPL-2.0), WMI/Sensor.cs and Hardware/{Sensor,Mainboard/SuperIOHardware}.cs.
//! Read-only board tachometers. A requested fan speed or a nominal firmware speed is never a measurement.
use super::{native, record};
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values};
use std::{
    fmt::Write,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(3);
const MAX_RESCAN: Duration = Duration::from_secs(30 * 60);
pub(super) const MAX_ROWS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Hp,
    Dell,
    Lenovo,
    Libre,
    Open,
}

pub(super) trait Fields {
    fn text(&self, name: &str) -> Option<String>;
    fn integer(&self, name: &str) -> Option<i32>;
    fn real(&self, name: &str) -> Option<f64>;
}

#[derive(Clone, Debug)]
pub(super) struct Header {
    info: SensorInfo,
    rpm: Option<f64>,
}

fn label(value: &str) -> Option<&str> {
    let name = value.trim_matches(' ');
    (!name.is_empty() && name.len() <= 96 && name.chars().all(|c| c.is_alphanumeric() || " ._-+/#():[]".contains(c))).then_some(name)
}

// Keep provider keys distinct even when punctuation differs. A slash in a sensor ID denotes a USB device.
fn key(value: &str) -> Option<String> {
    let mut id = String::new();
    for byte in label(value)?.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            id.push(char::from(byte.to_ascii_lowercase()));
        } else {
            write!(id, "-{byte:02x}").ok()?;
        }
    }
    Some(id)
}

fn index(text: &str) -> Option<u8> {
    let n = text.parse::<u8>().ok()?;
    (n.to_string() == text).then_some(n)
}

fn lpc_key(parent: &str, identifier: &str) -> Option<String> {
    let path = parent.strip_prefix("/lpc/")?;
    let (chip, instance) = match path.split_once('/') {
        Some((chip, number)) => (chip, format!(".{}", index(number)?)),
        None => (path, String::new()),
    };
    if chip.is_empty() || chip.len() > 32 || !chip.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return None;
    }
    let fan = index(identifier.strip_prefix(parent)?.strip_prefix("/fan/")?)?;
    Some(format!("{chip}{instance}.fan{fan}"))
}

fn scaled_rpm(fields: &impl Fields) -> Option<f64> {
    if let Some(state) = fields.text("CurrentState")
        && ["Not Present", "No Contact", "Disconnected", "Unavailable", "Unknown"].iter().any(|s| state.trim().eq_ignore_ascii_case(s))
    {
        return None;
    }
    let modifier = fields.integer("UnitModifier")?;
    let reading = fields.integer("CurrentReading")?;
    if !(-6..=4).contains(&modifier) || reading < 0 || matches!(reading, 65535 | i32::MAX) {
        return None;
    }
    Some(f64::from(reading) * 10_f64.powi(modifier))
}

// Only these two current-speed features are verified. A capability ID supplied by firmware is never passed through to a method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LenovoFan {
    One = 0x0403_0001,
    Two = 0x0403_0002,
}

impl LenovoFan {
    pub(super) fn readable(capabilities: &[(i32, i32)]) -> impl Iterator<Item = Self> {
        [Self::One, Self::Two].into_iter().filter(move |&fan| {
            let mut matches = capabilities.iter().filter(|(id, _)| *id == fan as i32);
            // Valid + get, with or without set. Reject unknown flags and conflicting or duplicated capabilities.
            matches!(matches.next(), Some((_, 3 | 7))) && matches.next().is_none()
        })
    }

    pub(super) fn header(self, reading: i32) -> Option<Header> {
        // Some firmware reports zero for an unimplemented channel as well as a stopped fan.
        if !(0..=25_500).contains(&reading) {
            return None;
        }
        let index = match self {
            Self::One => 1,
            Self::Two => 2,
        };
        let info = SensorInfo::new(format!("board.lenovo.fan{index}.rpm"), format!("Motherboard Fan {index}"), SensorKind::Speed);
        Some(Header { info, rpm: (reading > 0).then_some(f64::from(reading)) })
    }
}

impl Provider {
    pub(super) fn header(self, fields: &impl Fields) -> Option<Header> {
        let (source, id, name, rpm) = match self {
            Self::Lenovo => return None, // The capability rows carry no measurements.
            Self::Hp | Self::Dell => {
                // HP CMI and Dell Command | Monitor define 5 as tachometer and 19 as revolutions per minute.
                if fields.integer("SensorType")? != 5 || fields.integer("BaseUnits")? != 19 {
                    return None;
                }
                if self == Self::Hp {
                    let name = fields.text("Name")?;
                    let rpm = match fields.integer("OperationalStatus") {
                        Some(2..=5) => scaled_rpm(fields),
                        _ => None,
                    };
                    ("hp", key(&name)?, name, rpm)
                } else {
                    if fields.integer("RateUnits")? != 0 {
                        return None;
                    }
                    ("dell", key(&fields.text("DeviceID")?)?, fields.text("ElementName")?, scaled_rpm(fields))
                }
            }
            Self::Libre | Self::Open => {
                if fields.text("SensorType")? != "Fan" {
                    return None;
                }
                let id = lpc_key(&fields.text("Parent")?, &fields.text("Identifier")?)?;
                let source = if self == Self::Libre { "lhm" } else { "ohm" };
                // Both WMI publishers substitute zero when the underlying optional value is absent.
                (source, id, fields.text("Name")?, fields.real("Value").filter(|rpm| *rpm > 0.0))
            }
        };
        let name = label(&name)?;
        let info = SensorInfo::new(format!("board.{source}.{id}.rpm"), format!("Motherboard {name}"), SensorKind::Speed);
        Some(Header { info, rpm: rpm.filter(|rpm| (0.0..=30_000.0).contains(rpm)) })
    }
}

#[derive(Default)]
struct Discovery {
    active: Option<Provider>,
    misses: u8,
    firmware: Option<Provider>,
}

impl Discovery {
    fn poll(&mut self, query: impl FnMut(Provider) -> Option<Vec<Header>>) -> (Vec<Header>, Duration) {
        let headers = self.headers(query);
        if headers.is_empty() {
            let wait = Duration::from_secs(60 << self.misses.min(5)).min(MAX_RESCAN);
            self.misses = self.misses.saturating_add(1);
            (headers, wait)
        } else {
            self.misses = 0;
            if matches!(self.active, Some(Provider::Hp | Provider::Lenovo)) {
                self.firmware = self.active;
            }
            (headers, INTERVAL)
        }
    }

    fn headers(&mut self, mut query: impl FnMut(Provider) -> Option<Vec<Header>>) -> Vec<Header> {
        // Different providers can refer to the same physical header without sharing any identity.
        // Keep one publisher until it goes away. Never reuse its IDs for a replacement.
        let previous = self.active.take();
        let all = [Provider::Hp, Provider::Dell, Provider::Lenovo, Provider::Libre, Provider::Open];
        for provider in previous.into_iter().chain(all.into_iter().filter(|p| Some(*p) != previous)) {
            // Firmware classes do not appear with a newly installed monitoring app.
            if self.misses >= 3 && matches!(provider, Provider::Hp | Provider::Lenovo) && self.firmware != Some(provider) {
                continue;
            }
            let Some(mut rows) = query(provider) else { continue };
            if rows.is_empty() || rows.len() > MAX_ROWS {
                continue;
            }
            rows.sort_unstable_by(|a, b| a.info.id.cmp(&b.info.id));
            let headers: Vec<_> = rows
                .chunk_by(|a, b| a.info.id == b.info.id)
                .filter_map(|group| match group {
                    [one] => Some(one.clone()),
                    _ => None,
                })
                .collect();
            if !headers.is_empty() {
                self.active = Some(provider);
                return headers;
            }
        }
        Vec::new()
    }
}

type Report = (Instant, Vec<Header>);

pub(super) struct Headers {
    _lifetime: Sender<()>,
    reports: Receiver<Report>,
    latest: Option<Report>,
}

impl Headers {
    pub(super) fn start() -> Option<Self> {
        Self::with_query(native::fan_headers)
    }

    fn with_query(mut query: impl FnMut(Provider) -> Option<Vec<Header>> + Send + 'static) -> Option<Self> {
        // A WMI provider can hang even with a query timeout. Never wait for it in the host sensor loop or during shutdown.
        let (lifetime, stop) = mpsc::channel();
        let (send, reports) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("Motherboard fans".into())
            .spawn(move || {
                let mut discovery = Discovery::default();
                loop {
                    let at = Instant::now();
                    let (headers, wait) = discovery.poll(&mut query);
                    if send.send((at, headers)).is_err() || stop.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { _lifetime: lifetime, reports, latest: None })
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if let Some((_, headers)) = &self.latest {
            for header in headers {
                values.remove(&header.info.id);
            }
        }
        match self.reports.try_recv() {
            Ok(report) => self.latest = Some(report),
            Err(TryRecvError::Disconnected) => self.latest = None,
            Err(TryRecvError::Empty) => {}
        }
        if let Some((at, headers)) = &self.latest {
            if now.saturating_duration_since(*at) >= INTERVAL + Duration::from_secs(2) {
                self.latest = None;
                return;
            }
            for header in headers {
                record(values, &header.info.id, header.rpm);
            }
        }
    }
}

impl SensorSource for Headers {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.latest.iter().flat_map(|(_, headers)| headers.iter().map(|h| h.info.clone())).collect()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests;
