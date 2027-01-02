// SPDX-License-Identifier: GPL-3.0-or-later
//! USB HID inventory and the read-only Linux kernel transport. Only walk
//! monitor directories beneath a Corsair USB HID function. No EC, generic
//! hwmon scan, driver unbind, or fallback to direct USB if a read fails.
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    limit::Limit,
    option::Options,
    sensor::SensorKind,
    state::{DeviceKind, Stranger},
};
use nocue_known::product;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub struct LinuxDevices(Option<PathBuf>);
struct Endpoint {
    pid: u16,
    path: PathBuf,
    found: Found,
}

pub(super) fn usb_product(name: &str) -> Option<u16> {
    let (model, instance) = name.strip_prefix("0003:1B1C:")?.split_once('.')?;
    if model.len() != 4 || instance.len() < 4 || !instance.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(model, 16).ok()
}
fn chip(hid: &Path, pid: u16) -> Option<PathBuf> {
    for dir in fs::read_dir(hid.join("hwmon")).ok()?.flatten() {
        let path = dir.path();
        let Ok(name) = fs::read_to_string(path.join("name")) else { continue };
        if (name.trim() == "corsaircpro" && pid == 0x0c10)
            || (name.trim() == "corsairpsu" && matches!(product(pid), Some((DeviceKind::PowerSupply, _))))
        {
            return Some(path);
        }
    }
    None
}
impl LinuxDevices {
    pub fn system() -> Self {
        Self(Some("/sys/bus/hid/devices".into()))
    }
    pub fn disabled() -> Self {
        Self(None)
    }
    fn scan(&self) -> DeviceResult<(Vec<Endpoint>, Vec<Stranger>)> {
        let Some(root) = &self.0 else { return Ok(Default::default()) };
        let mut endpoints = vec![];
        let mut other = BTreeMap::new();
        for entry in fs::read_dir(root).map_err(|_| DeviceError::lost("Cannot read Linux HID inventory."))?.flatten() {
            let Some(pid) = usb_product(&entry.file_name().to_string_lossy()) else { continue };
            let (kind, name) = product(pid).map_or_else(|| (None, format!("Corsair device {pid:04X}")), |(k, n)| (Some(k), n.into()));
            let Some(path) = chip(&entry.path(), pid) else {
                other.insert(pid, Stranger { kind, name });
                continue;
            };
            // USB topology identifies a port without retaining a raw serial or the transient HID suffix.
            let Ok(real) = entry.path().canonicalize() else { continue };
            let Some(port) = real.parent() else { continue };
            let hash = port
                .as_os_str()
                .as_encoded_bytes()
                .iter()
                .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3));
            let found =
                Found { id: format!("hwmon:{pid:04x}@{hash:016x}"), name: format!("{name} (read-only)"), parent: None, is_tested: false };
            endpoints.push(Endpoint { pid, path, found });
        }
        endpoints.sort_by(|a, b| a.found.id.cmp(&b.found.id));
        Ok((endpoints, other.into_values().collect()))
    }
    pub fn unmanaged(&self) -> DeviceResult<Vec<Stranger>> {
        Ok(self.scan()?.1)
    }
}
impl Family<dyn MeterDevice> for LinuxDevices {
    fn is_read_only(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        "Corsair Linux hwmon"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.scan()?.0.into_iter().map(|e| e.found).collect())
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let mut matches = self.scan()?.0.into_iter().filter(|e| e.found.id == id);
        let Some(e) = matches.next() else { return Ok(None) };
        if matches.next().is_some() {
            return Err(DeviceError::not_allowed("Ambiguous kernel device."));
        }
        let identity = DeviceIdentity { id: e.found.id, name: e.found.name, firmware: None, is_tested: false };
        Ok(Some(Arc::new(Meter {
            identity,
            path: e.path,
            closed: AtomicBool::new(false),
            kind: if e.pid == 0x0c10 { DeviceKind::Accessory } else { DeviceKind::PowerSupply },
        })))
    }
}
struct Meter {
    identity: DeviceIdentity,
    path: PathBuf,
    closed: AtomicBool,
    kind: DeviceKind,
}
impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(self.kind)
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release)
    }
}
fn unit(id: &str) -> Option<(SensorKind, f64)> {
    let n = id.find(|c: char| c.is_ascii_digit())?;
    id[n..].parse::<u8>().ok()?;
    match &id[..n] {
        "temp" => Some((SensorKind::Temperature, 1000.)),
        "fan" => Some((SensorKind::Speed, 1.)),
        "power" => Some((SensorKind::Power, 1_000_000.)),
        "curr" => Some((SensorKind::Current, 1000.)),
        "in" => Some((SensorKind::Voltage, 1000.)),
        _ => None,
    }
}
impl MeterDevice for Meter {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let check = || if self.closed.load(Ordering::Acquire) { Err(DeviceError::lost("Kernel monitor closed.")) } else { limit.check() };
        check()?;
        let mut values = vec![];
        for entry in fs::read_dir(&self.path).map_err(|_| DeviceError::lost("Kernel monitor disconnected."))?.flatten() {
            check()?;
            let file = entry.file_name();
            let Some(id) = file.to_str().and_then(|s| s.strip_suffix("_input")) else { continue };
            let Some((kind, scale)) = unit(id) else { continue };
            let Some(v) = fs::read_to_string(entry.path()).ok().and_then(|s| s.trim().parse::<i64>().ok()) else { continue };
            let name = fs::read_to_string(self.path.join(format!("{id}_label"))).map_or_else(|_| id.to_owned(), |s| s.trim().to_owned());
            values.push(Measured { id: id.to_owned(), name, kind, value: v as f64 / scale });
        }
        check()?;
        if values.is_empty() {
            return Err(DeviceError::lost("No readable Corsair kernel measurements."));
        }
        values.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn only_corsair_usb_and_kernel_telemetry() {
        let dir = std::env::temp_dir().join(format!("nocue-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dev = LinuxDevices(Some(dir.clone()));
        let make = |name: &str| {
            let p = dir.join(name).join("hwmon/hwmon4");
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("name"), "corsaircpro\n").unwrap();
            p
        };
        make("0003:28DE:0C10.0012");
        make("0005:1B1C:0C10.0002");
        make("0003:1B1C:0C1C.0003");
        let path = make("0003:1B1C:0C10.0004");
        for (key, value) in [
            ("fan1_input", "900"),
            ("temp1_input", "39100"),
            ("temp2_input", "bad"),
            ("power1_input", "72000000"),
            ("in0_input", "12050"),
            ("pwm1", "40"),
        ] {
            fs::write(path.join(key), value).unwrap()
        }
        let l = Limit::time_only(Duration::from_secs(2));
        assert_eq!(dev.unmanaged().unwrap().len(), 1);
        let all = dev.find().unwrap();
        assert_eq!(all.len(), 1);
        let open = || dev.open(&all[0].id, &Options::default(), &l).unwrap().unwrap();
        let m = open();
        assert_eq!(m.read(&l).unwrap().iter().map(|x| x.value).collect::<Vec<_>>(), [900., 12.05, 72., 39.1]);
        m.close();
        assert!(m.read(&l).is_err());
        let m = open();
        assert!(m.read(&Limit::time_only(Duration::ZERO)).is_err());
        assert_eq!(fs::read_to_string(path.join("pwm1")).unwrap(), "40");
        fs::remove_dir_all(&dir).unwrap();
        assert!(m.read(&l).is_err());
    }
}
