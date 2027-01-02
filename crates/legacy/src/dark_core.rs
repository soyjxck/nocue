// SPDX-License-Identifier: GPL-3.0-or-later
// Battery and link queries from OpenLinkHub (GPL-3.0-or-later), src/devices/
// darkcorergbseWU/darkcorergbseWU.go, darkcorergbseW/darkcorergbseW.go
// and darkcorergbsesongle/darkcorergbsesongle.go, by Nikola Jurkovic.
// Numeric protocol facts only from ckb-next src/daemon/{usb.h,nxp_proto.h,device.c,structures.h}
// (GPL-2.0): NXP product IDs, FIELD_BATTERY, level estimates and charging status. No code copied.
//! A read-only battery port suffices unless a second, matched SE input collection is present.
//! K66 has no lights, so the meter job owns its polling option.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, Measured, MeterDevice},
    hid::{HidConnection, HidInfo},
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};

use crate::{CORSAIR, Entry, Handle, LegacyFamily, SETTINGS, bounded, companion, key, lock, options, wire};

const USB: u16 = 0x1b4b;
const RECEIVER: u16 = 0x1b51;
const K66: u16 = 0x1b41;
const PRODUCTS: &[u16] = &[USB, RECEIVER, 0x1b35, 0x1b64, 0x1b45, 0x1b50, 0x1b8c, 0x1b8f, K66];

fn identity(pid: u16) -> Option<(&'static str, &'static str, DeviceKind)> {
    use DeviceKind::{Accessory, Keyboard, Mouse};
    Some(match pid {
        USB => ("dark-core-se", "DARK CORE RGB SE", Mouse),
        RECEIVER => ("dark-core-se", "DARK CORE RGB SE receiver", Accessory),
        0x1b35 => ("dark-core", "DARK CORE RGB", Mouse),
        0x1b64 => ("dark-core", "DARK CORE RGB receiver", Accessory),
        0x1b45 | 0x1b8c => ("k63", "K63 WIRELESS", Keyboard),
        0x1b50 | 0x1b8f => ("k63", "K63 WIRELESS receiver", Accessory),
        K66 => ("legacy", "K66", Keyboard),
        _ => return None,
    })
}

pub(super) fn meters(all: &[HidInfo]) -> Vec<(Found, HidInfo)> {
    let mut ports: Vec<_> = all
        .iter()
        .filter(|d| {
            d.vendor_id == CORSAIR
                && PRODUCTS.contains(&d.product_id)
                && d.interface == Some(1)
                && d.usage_page == 0xffc2
                && match d.product_id {
                    USB | RECEIVER => d.feature_len == 65,
                    K66 => wire::control_reports(d),
                    _ => d.input_len == 65 && d.output_len == 65,
                }
        })
        .collect();
    ports.sort_by(|a, b| a.path.cmp(&b.path));
    ports.dedup_by(|a, b| a.path == b.path);
    ports
        .iter()
        .copied()
        .filter_map(|info| {
            let (prefix, model, _) = identity(info.product_id)?;
            let mut serial = key(info);
            if serial == format!("{:04X}", info.product_id)
                || ports.iter().any(|p| p.path != info.path && p.product_id == info.product_id && key(p) == serial)
            {
                serial = info.place();
            }
            let id = format!("{prefix}:{:04X}:{serial}", info.product_id);
            Some((Found { id, name: model.into(), parent: None, is_tested: false }, info.clone()))
        })
        .collect()
}

pub(super) fn managed(all: &[HidInfo], found: &Found, info: &HidInfo) -> Option<Entry> {
    let model = *SETTINGS.iter().find(|m| m.pid == info.product_id)?;
    let input = if model.dark_core() {
        if !wire::control_reports(info) {
            return None;
        }
        // Keep a single battery connection while waiting for the button
        // interface. The key job can attach it after the next scan.
        companion(all, info, model)
    } else {
        None
    };
    Some(Entry { found: found.clone(), info: info.clone(), model, input })
}

impl Family<dyn MeterDevice> for LegacyFamily {
    fn products(&self) -> Vec<u16> {
        PRODUCTS.to_vec()
    }
    fn name(&self) -> &str {
        "Corsair NXP batteries and settings"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(meters(&self.hid.enumerate(CORSAIR)?).into_iter().map(|(device, _)| device).collect())
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let all = self.hid.enumerate(CORSAIR)?;
        let Some((found, info)) = meters(&all).into_iter().find(|(d, _)| d.id == id) else { return Ok(None) };
        limit.check()?;
        if let Some(entry) = managed(&all, &found, &info) {
            match self.acquire(entry, options, limit, false) {
                Ok(Some(handle)) => {
                    return Ok(Some(Arc::new(Meter {
                        port: Port::Managed(handle),
                        closed: AtomicBool::new(false),
                        level: Mutex::default(),
                    })));
                }
                Ok(None) => return Ok(None),
                // The battery interface also works on firmware without a matching ID reply.
                Err(e) if info.product_id != K66 && e.fault == nocue_core::device::Fault::BadReply => limit.check()?,
                Err(e) => return Err(e),
            }
        }
        let hid = self.hid.open(&info)?;
        if hid.info() != &info {
            hid.close();
            return Err(DeviceError::lost("The battery connection changed."));
        }
        Ok(Some(Arc::new(Meter {
            port: Port::Battery { identity: DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false }, hid },
            closed: AtomicBool::new(false),
            level: Mutex::default(),
        })))
    }
}

enum Port {
    Battery { identity: DeviceIdentity, hid: Box<dyn HidConnection> },
    Managed(Arc<Handle>),
}

struct Meter {
    port: Port,
    closed: AtomicBool,
    level: Mutex<Option<(Instant, [u8; 2])>>,
}

// Passing. Only the SE has a documented link query and feature-report transport.
pub(crate) fn query(hid: &dyn HidConnection, property: u8, limit: &Limit) -> DeviceResult<[u8; 2]> {
    let mut packet = [0; 65];
    packet[..3].copy_from_slice(&[0, 0x0e, property]);
    limit.check()?;
    if matches!(hid.info().product_id, USB | RECEIVER) {
        hid.set_feature(&packet, limit)?;
        packet.fill(0);
        limit.check()?;
        hid.get_feature(&mut packet, limit)?;
    } else {
        hid.discard_input()?;
        limit.check()?;
        hid.write(&packet, limit)?;
        packet.fill(0);
        limit.check()?;
        if hid.read(&mut packet, limit)? != packet.len() {
            return Err(DeviceError::bad_reply("The battery report was incomplete."));
        }
    }
    if packet[..3] != [0, 0x0e, property] {
        return Err(DeviceError::bad_reply("Unexpected battery report."));
    }
    Ok([packet[5], packet[6]])
}

impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        match &self.port {
            Port::Battery { identity, .. } => identity,
            Port::Managed(handle) => handle.identity(),
        }
    }
    fn kind(&self) -> Option<DeviceKind> {
        let pid = match &self.port {
            Port::Battery { hid, .. } => hid.info().product_id,
            Port::Managed(handle) => handle.link.model.pid,
        };
        identity(pid).map(|(_, _, kind)| kind)
    }
    fn options(&self) -> Vec<DeviceOption> {
        match &self.port {
            Port::Managed(handle) => handle.options(),
            Port::Battery { .. } => vec![],
        }
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        match &self.port {
            Port::Managed(handle) => handle.set_option(id, value, limit),
            Port::Battery { .. } => Err(options::invalid()),
        }
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            match &self.port {
                Port::Battery { hid, .. } => hid.close(),
                Port::Managed(handle) => handle.close(),
            }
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
        let mut cache = bounded(&self.level, limit)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The battery connection is closed."));
        }
        let mut managed = None;
        let hid = match &self.port {
            Port::Battery { hid, .. } => &**hid,
            Port::Managed(handle) => {
                let mut session = handle.session(limit)?;
                if handle.link.model.pid == K66 {
                    let status = session.info(limit)?;
                    let current =
                        options::polling_value(status.period).ok_or_else(|| DeviceError::bad_reply("Unknown keyboard polling rate."))?;
                    if let Some(option) = lock(&handle.settings).iter_mut().find(|item| item.id == "polling") {
                        option.value = current;
                    }
                    return Ok(vec![]);
                }
                managed.insert((handle, session)).1.connection()
            }
        };
        let mut readings = Vec::new();
        let pid = hid.info().product_id;
        if pid == RECEIVER {
            let linked = query(hid, 0x51, limit)?[0] == 2;
            readings.push(Measured {
                id: "linked".into(),
                name: "Mouse connected".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(linked)),
            });
            if !linked {
                *cache = None;
                if let Some((handle, session)) = &mut managed {
                    handle.give_back(session, limit)?;
                }
                return Ok(readings);
            }
        }
        let [level, status] = match *cache {
            Some((when, sample)) if when.elapsed() < Duration::from_secs(10) => sample,
            _ => {
                let sample = query(hid, 0x50, limit)?;
                if sample[0] > 4 {
                    return Err(DeviceError::bad_reply("Unknown battery level."));
                }
                if pid != RECEIVER && self.kind() == Some(DeviceKind::Accessory) && !matches!(sample[1], 1..=3) {
                    // These receivers have no separate presence check. An empty answer is not a flat battery.
                    *cache = None;
                    return Ok(readings);
                }
                *cache = Some((Instant::now(), sample));
                sample
            }
        };
        if let Some((handle, session)) = &mut managed {
            handle.resume_mouse(session, limit)?;
        }
        // The SE reference uses quarters. The other NXP devices use uneven level estimates.
        let value = if matches!(pid, USB | RECEIVER) {
            f64::from(level) * 25.0
        } else {
            match level {
                0 => 0.0,
                1 => 15.0,
                2 => 30.0,
                3 => 50.0,
                _ => 100.0,
            }
        };
        readings.push(Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value });
        if matches!(status, 1..=3) {
            readings.push(Measured {
                id: "charging".into(),
                name: "Charging".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(status == 2)),
            });
        }
        Ok(readings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::device::LightingDevice;
    use nocue_fakes::{Firmware, World, info};

    struct Mouse {
        query: Option<u8>,
        online: bool,
        level: u8,
        status: u8,
        bad_echo: bool,
    }
    impl Firmware for Mouse {
        fn report(&mut self, _: &[u8], _: Duration) -> Vec<Vec<u8>> {
            panic!("no mode or lighting writes")
        }
        fn set_feature(&mut self, b: &[u8], _: Duration) -> DeviceResult<()> {
            assert!(matches!(b, [0, 0x0e, 0x50 | 0x51, ..]) && b[3..].iter().all(|x| *x == 0));
            assert!(self.query.replace(b[2]).is_none());
            Ok(())
        }
        fn get_feature(&mut self, b: &mut [u8], _: Duration) -> DeviceResult<()> {
            let query = self.query.take().expect("a matching query");
            b[1] = 0x0e;
            b[2] = if self.bad_echo { 0 } else { query };
            b[5] = if query == 0x51 {
                if self.online { 2 } else { 0 }
            } else {
                assert!(self.online);
                b[6] = self.status;
                self.level
            };
            Ok(())
        }
    }
    fn limit() -> Limit {
        Limit::time_only(Duration::from_secs(1))
    }

    #[test]
    fn going_offline_discards_the_receivers_last_battery_reading() {
        let world = Arc::new(World::new());
        let info = HidInfo { feature_len: 65, usage_page: 0xffc2, interface: Some(1), ..info(RECEIVER, "test", 65) };
        let plug = world.plug(info, Mouse { query: None, online: true, level: 3, status: 2, bad_echo: false });
        let family = LegacyFamily::new(world);
        let devices = Family::<dyn MeterDevice>::find(&family).unwrap();
        let dev = Family::<dyn MeterDevice>::open(&family, &devices[0].id, &Options::new(), &limit()).unwrap().unwrap();
        let level = || dev.read(&limit()).unwrap().into_iter().find(|m| m.id == "battery").map(|m| m.value);
        assert_eq!(level(), Some(75.0));
        assert_eq!(dev.read(&limit()).unwrap().iter().find(|m| m.id == "charging").unwrap().value, 1.0);
        plug.firmware.lock().unwrap().online = false;
        assert_eq!(level(), None);
        {
            let mut mouse = plug.firmware.lock().unwrap();
            mouse.online = true;
            mouse.level = 1;
        }
        assert_eq!(level(), Some(25.0));
        plug.unplug();
        assert!(dev.read(&limit()).is_err());
    }

    #[test]
    fn battery_only_on_verified_ports_and_linked_receivers() {
        for (pid, online, level, bad_echo) in [
            (USB, true, 0, false),
            (USB, true, 3, false),
            (RECEIVER, true, 4, false),
            (RECEIVER, false, 3, false),
            (USB, true, 5, false),
            (USB, true, 1, true),
        ] {
            let w = Arc::new(World::new());
            let d = HidInfo { feature_len: 65, usage_page: 0xffc2, interface: Some(1), ..info(pid, "test", 65) };
            let firmware = || Mouse { query: None, online, level, status: 0, bad_echo };
            w.plug(HidInfo { feature_len: 64, path: "other".into(), ..d.clone() }, firmware());
            let f = LegacyFamily::new(w.clone());
            assert!(Family::<dyn MeterDevice>::find(&f).unwrap().is_empty());
            w.plug(d, firmware());
            let found = Family::<dyn MeterDevice>::find(&f).unwrap();
            assert_eq!(found.len(), 1);
            assert!(Family::<dyn LightingDevice>::find(&f).unwrap().is_empty());
            let dev = Family::<dyn MeterDevice>::open(&f, &found[0].id, &Options::new(), &limit()).unwrap().unwrap();
            let readings = dev.read(&limit());
            if bad_echo || level > 4 {
                assert!(readings.is_err());
            } else {
                let readings = readings.unwrap();
                assert_eq!(readings.iter().find(|r| r.id == "battery").map(|r| r.value), online.then_some(f64::from(level) * 25.0));
                assert_eq!(readings.len(), usize::from(online) + usize::from(pid == RECEIVER));
            }
            dev.close();
            assert!(dev.read(&limit()).is_err());
        }
    }

    struct Nxp([u8; 2]);
    impl Firmware for Nxp {
        fn report(&mut self, bytes: &[u8], _: Duration) -> Vec<Vec<u8>> {
            assert_eq!(bytes.len(), 65);
            assert_eq!(&bytes[..3], &[0, 0x0e, 0x50]);
            assert!(bytes[3..].iter().all(|&b| b == 0));
            let mut answer = bytes.to_vec();
            answer[5..7].copy_from_slice(&self.0);
            vec![answer]
        }
    }

    #[test]
    fn other_nxp_batteries_use_only_the_read_only_level_query() {
        use DeviceKind::{Accessory, Keyboard, Mouse};
        for (pid, kind, sample, percent) in [
            (0x1b35, Mouse, [1, 1], 15.0),
            (0x1b64, Accessory, [2, 2], 30.0),
            (0x1b45, Keyboard, [3, 1], 50.0),
            (0x1b50, Accessory, [4, 3], 100.0),
            (0x1b8c, Keyboard, [0, 2], 0.0),
            (0x1b8f, Accessory, [2, 1], 30.0),
        ] {
            let world = Arc::new(World::new());
            let d = HidInfo { usage_page: 0xffc2, interface: Some(1), ..info(pid, "test", 65) };
            let family = LegacyFamily::new(world.clone());
            world.plug(HidInfo { input_len: 64, path: "other".into(), ..d.clone() }, Nxp(sample));
            let plug = world.plug(d, Nxp(sample));
            let found = Family::<dyn MeterDevice>::find(&family).unwrap();
            assert_eq!(found.len(), 1);
            assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
            let dev = Family::<dyn MeterDevice>::open(&family, &found[0].id, &Options::new(), &limit()).unwrap().unwrap();
            assert_eq!(dev.kind(), Some(kind));
            assert!(plug.reports().is_empty());
            for _ in 0..2 {
                let readings = dev.read(&limit()).unwrap();
                assert_eq!(readings[0].value, percent);
                assert_eq!(readings[1].value, f64::from(u8::from(sample[1] == 2)));
            }
            assert_eq!(plug.reports().len(), 1);
            dev.close();
            assert!(dev.read(&limit()).is_err());
        }
    }

    #[test]
    fn no_stale_zero_or_malformed_level_from_an_nxp_receiver() {
        use nocue_fakes::Fault;
        let world = Arc::new(World::new());
        let d = HidInfo { usage_page: 0xffc2, interface: Some(1), ..info(0x1b50, "test", 65) };
        let plug = world.plug(d, Nxp([0; 2]));
        let family = LegacyFamily::new(world);
        let found = Family::<dyn MeterDevice>::find(&family).unwrap();
        let dev = Family::<dyn MeterDevice>::open(&family, &found[0].id, &Options::new(), &limit()).unwrap().unwrap();
        assert!(dev.read(&limit()).unwrap().is_empty());
        plug.firmware.lock().unwrap().0 = [3, 2];
        for fault in [Fault::Short(7), Fault::Wrong { at: 2, byte: 0x51 }, Fault::Wrong { at: 5, byte: 5 }] {
            plug.fault(fault);
            assert!(dev.read(&limit()).is_err());
        }
        assert_eq!(dev.read(&limit()).unwrap()[0].value, 50.0);
    }
}
