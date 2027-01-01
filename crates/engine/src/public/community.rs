// SPDX-License-Identifier: GPL-3.0-or-later
//! A small, opt-in observation format. The only strings taken from the
//! service are canonical firmware versions. Never serialize SystemState.
use nocue_core::{
    device::{ChannelKind, LedShape, LedZone},
    firmware::version,
    sensor::{SensorInfo, SensorKind, ids},
    state::{ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_REPORT: usize = 64 * 1024;
const BAD: &str = "Use a single unmodified noCUE community report from the offline reviewer.";

// A DOS device name can still select the device with a normal extension such as .json.
// Classify the path before even asking Windows for metadata.
#[cfg(windows)]
pub fn file_path(path: &std::path::Path) -> bool {
    use std::path::{Component, Prefix};
    path.components().all(|part| match part {
        Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
        Component::Normal(name) => {
            let text = name.to_string_lossy();
            let stem = text.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
            let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
            !text.contains(':')
                && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
                && !port.is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        }
        _ => true,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Device {
    kind: DeviceKind,
    firmware: Option<String>,
    observed_pid: Option<String>,
    child: bool,
    problem: bool,
    cooling: Option<CoolingStatus>,
    coolant_c: Option<f64>,
    max_psu_c: Option<f64>,
    keys: usize,
    options: usize,
    channels: Vec<Channel>,
    zones: Vec<Zone>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Channel {
    index: u8,
    kind: ChannelKind,
    rpm: Option<u16>,
    duty: Option<u8>,
    target: Option<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Zone {
    shape: LedShape,
    count: usize,
}

fn temp(v: &f64) -> bool {
    (-50.0..=150.0).contains(v)
}

// Legacy keyboards report two byte-sized components. Preserve the exact
// notation, including a two-digit minor in a saved slot. A USB revision
// label is not a firmware version. This never affects updater eligibility.
fn reported_version(value: &str) -> bool {
    if version(value).is_some() {
        return true;
    }
    let Some((major, minor)) = value.split_once('.') else { return false };
    let (Ok(a), Ok(b)) = (major.parse::<u8>(), minor.parse::<u8>()) else { return false };
    (a != 0 || b != 0) && (value == format!("{a}.{b}") || value == format!("{a}.{b:02}"))
}

impl Device {
    fn from_state(s: &SystemState, d: &DeviceState) -> Self {
        let mut matches = s.firmware.targets.iter().filter(|t| t.id == d.id);
        let observed_pid = matches
            .next()
            .filter(|t| {
                matches.next().is_none()
                    && t.valid()
                    && d.parent.is_none()
                    && d.firmware.as_ref() == Some(&t.version)
                    && nocue_core::firmware::kind(t.pid) == Some(d.kind)
                    && nocue_core::firmware::model(t.pid) == Some(d.name.as_str())
            })
            .map(|t| format!("{:04X}", t.pid));
        // Never fall back to the system-wide coolant, which may belong to a different controller.
        let reading = |part: &str| s.values.get(&format!("{}/{part}", d.id)).copied().filter(temp);
        Self {
            kind: d.kind,
            firmware: d.firmware.clone().filter(|f| reported_version(f)),
            observed_pid,
            child: d.parent.is_some(),
            problem: d.problem.is_some(),
            cooling: d.cooling,
            coolant_c: reading("coolant"),
            max_psu_c: reading("temperature.max"),
            keys: d.keys.len(),
            options: d.options.len(),
            channels: s
                .channels
                .iter()
                .filter(|c| c.device_id == d.id)
                .take(257)
                .map(|c| Channel { index: c.index, kind: c.kind, rpm: c.rpm, duty: c.duty, target: c.target })
                .collect(),
            zones: d.zones.iter().take(513).map(|z| Zone { shape: z.shape, count: z.count }).collect(),
        }
    }

    fn valid(&self) -> bool {
        let mut indices = BTreeSet::new();
        self.keys <= 4096
            && self.options <= 4096
            && self.firmware.as_deref().is_none_or(reported_version)
            && self.coolant_c.as_ref().is_none_or(temp)
            && self.max_psu_c.as_ref().is_none_or(temp)
            && self.zones.len() <= 512
            && self.zones.iter().all(|z| z.count <= 65535)
            && self.channels.len() <= 256
            && self.channels.iter().all(|c| indices.insert(c.index) && c.duty.is_none_or(|d| d <= 100) && c.target.is_none_or(|d| d <= 100))
    }
}

/// A local selection list. Only the single reviewed device is shared.
pub fn capture(state: &SystemState, demo: bool) -> Result<String, &'static str> {
    let devices: Vec<_> = state.devices.iter().filter(|d| d.connected).take(129).map(|d| Device::from_state(state, d)).collect();
    if devices.is_empty() || devices.len() > 128 || !devices.iter().all(Device::valid) {
        return Err("No supported set of device readings.");
    }
    let text = serde_json::to_string(&serde_json::json!({
        "format": "noCUE observations 1",
        "source": if demo { "simulation" } else { "service" },
        "appVersion": env!("CARGO_PKG_VERSION"),
        "devices": devices,
    }))
    .map_err(|_| BAD)?;
    if text.len() > 1024 * 1024 {
        return Err("Too many devices to copy.");
    }
    Ok(text)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Report {
    format: String,
    app_version: String,
    source: String,
    pid: String,
    connection: String,
    device: Device,
    checks: Vec<Check>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    test: String,
    result: String,
}

/// Turn reported readings into the same state consumed by read-only CLI views.
/// No service client, device handles, control requests or driver packets are involved.
pub fn replay(bytes: &[u8]) -> Result<(SystemState, serde_json::Value), &'static str> {
    if bytes.len() > MAX_REPORT {
        return Err(BAD);
    }
    let r: Report = serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).map_err(|_| BAD)?;
    let d = r.device;
    let mut seen = BTreeSet::new();
    if r.format != "noCUE report 1"
        || version(&r.app_version).is_none()
        || !matches!(r.source.as_str(), "simulation" | "service")
        || !matches!(r.connection.as_str(), "usb" | "receiver" | "bluetooth" | "hub" | "internal")
        || r.pid.len() != 4
        || !r.pid.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        || matches!(r.pid.as_str(), "0000" | "FFFF")
        || d.observed_pid.as_ref().is_some_and(|p| p != &r.pid || r.connection != "usb" || d.child)
        || !d.valid()
        || r.checks.is_empty()
        || r.checks.iter().any(|c| {
            !seen.insert(&c.test)
                || !matches!(c.test.as_str(), "detection" | "telemetry" | "lighting" | "keys" | "display" | "reconnect" | "audio")
                || !matches!(c.result.as_str(), "pass" | "fail" | "partial")
        })
    {
        return Err(BAD);
    }
    let context = serde_json::json!({
        "offline":true, "source":r.source, "pid":r.pid, "connection":r.connection,
        "appVersion":r.app_version, "checks":r.checks, "keys":d.keys, "options":d.options,
        "problem":d.problem, "child":d.child, "verified":false,
    });
    let id = "replay";
    let mut s = SystemState { cooling: d.cooling.unwrap_or_default(), ..Default::default() };
    if let Some(coolant) = d.coolant_c {
        // Preserve the qualified reading if a debug client captures this replay again.
        s.values.insert(format!("{id}/coolant"), coolant);
    }
    for (sensor, name, value) in [(ids::COOLANT, "Coolant", d.coolant_c), ("replay/temperature.max", "PSU maximum", d.max_psu_c)] {
        if let Some(v) = value {
            s.sensors.push(SensorInfo::new(sensor, name, SensorKind::Temperature));
            s.values.insert(sensor.into(), v);
        }
    }
    s.channels = d
        .channels
        .into_iter()
        .map(|c| ChannelState {
            device_id: id.into(),
            index: c.index,
            key: c.index.to_string(),
            kind: c.kind,
            name: format!("{:?} {}", c.kind, c.index),
            rpm: c.rpm,
            duty: c.duty,
            target: c.target,
            follows: None,
        })
        .collect();
    let mut offset = 0;
    let mut zones = Vec::new();
    for (i, z) in d.zones.into_iter().enumerate() {
        zones.push(LedZone {
            id: format!("zone{i}"),
            name: format!("{:?} {i}", z.shape),
            shape: z.shape,
            offset,
            count: z.count,
            places: vec![],
        });
        offset = offset.checked_add(z.count).ok_or(BAD)?;
    }
    s.devices.push(DeviceState {
        kind: d.kind,
        id: id.into(),
        parent: d.child.then(|| "replay-parent".into()),
        name: format!("Replay {}", r.pid),
        firmware: d.firmware,
        is_tested: false,
        connected: true,
        problem: d.problem.then(|| "Reported problem".into()),
        needs_consent: false,
        cooling: d.cooling,
        zones,
        options: vec![],
        keys: vec![],
    });
    Ok((s, context))
}

#[test]
fn community_versions_include_legacy_keyboards_but_never_relax_firmware_checks() {
    for v in ["3.8", "3.08", "3.29", "2.0", "255.255"] {
        assert!(reported_version(v));
        assert!(version(v).is_none());
    }
    for v in ["USB 3.08", "3.08 PRIVATE", "0.0", "0.00", "00.2", "1.000", "256.1", "3.+2", "3.2\n"] {
        assert!(!reported_version(v));
    }
}
