// SPDX-License-Identifier: GPL-3.0-or-later
// Battery and link queries from OpenLinkHub (GPL-3.0-or-later), src/devices/
// darkcorergbseWU/darkcorergbseWU.go, darkcorergbseW/darkcorergbseW.go
// and darkcorergbsesongle/darkcorergbsesongle.go, by Nikola Jurkovic.
// Numeric protocol facts only from ckb-next src/daemon/{usb.h,nxp_proto.h,device.c,structures.h}
// (GPL-2.0): NXP product IDs, FIELD_BATTERY, level estimates and charging status. No code copied.
//! No software mode, profile, lighting, pairing or button commands.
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
    option::Options,
    sensor::SensorKind,
    state::DeviceKind,
};

use crate::{CORSAIR, LegacyFamily, bounded, key};

const USB: u16 = 0x1b4b;
const RECEIVER: u16 = 0x1b51;
const PRODUCTS: &[u16] = &[USB, RECEIVER, 0x1b35, 0x1b64, 0x1b45, 0x1b50, 0x1b8c, 0x1b8f];

fn identity(pid: u16) -> Option<(&'static str, &'static str, DeviceKind)> {
    use DeviceKind::{Accessory, Keyboard, Mouse};
    Some(match pid {
        USB => ("dark-core-se", "DARK CORE RGB SE", Mouse),
        RECEIVER => ("dark-core-se", "DARK CORE RGB SE receiver", Accessory),
        0x1b35 => ("dark-core", "DARK CORE RGB", Mouse),
        0x1b64 => ("dark-core", "DARK CORE RGB receiver", Accessory),
        0x1b45 | 0x1b8c => ("k63", "K63 WIRELESS", Keyboard),
        0x1b50 | 0x1b8f => ("k63", "K63 WIRELESS receiver", Accessory),
        _ => return None,
    })
}

fn meters(family: &LegacyFamily) -> DeviceResult<Vec<(Found, HidInfo)>> {
    let mut ports: Vec<_> = family
        .hid
        .enumerate(CORSAIR)?
        .into_iter()
        .filter(|d| {
            d.vendor_id == CORSAIR
                && PRODUCTS.contains(&d.product_id)
                && d.interface == Some(1)
                && d.usage_page == 0xffc2
                && if matches!(d.product_id, USB | RECEIVER) { d.feature_len == 65 } else { d.input_len == 65 && d.output_len == 65 }
        })
        .collect();
    ports.sort_by(|a, b| a.path.cmp(&b.path));
    ports.dedup_by(|a, b| a.path == b.path);
    Ok(ports
        .iter()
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
        .collect())
}

impl Family<dyn MeterDevice> for LegacyFamily {
    fn products(&self) -> Vec<u16> {
        PRODUCTS.to_vec()
    }
    fn name(&self) -> &str {
        "DARK CORE or K63 battery"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(meters(self)?.into_iter().map(|(device, _)| device).collect())
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        limit.check()?;
        let Some((found, info)) = meters(self)?.into_iter().find(|(d, _)| d.id == id) else { return Ok(None) };
        limit.check()?;
        let hid = self.hid.open(&info)?;
        if hid.info() != &info {
            hid.close();
            return Err(DeviceError::lost("The battery connection changed."));
        }
        Ok(Some(Arc::new(Battery {
            identity: DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false },
            hid,
            closed: AtomicBool::new(false),
            level: Mutex::default(),
        })))
    }
}

struct Battery {
    identity: DeviceIdentity,
    hid: Box<dyn HidConnection>,
    closed: AtomicBool,
    level: Mutex<Option<(Instant, [u8; 2])>>,
}

impl Battery {
    // Passing. Only the SE has a documented link query and feature-report transport.
    fn query(&self, property: u8, limit: &Limit) -> DeviceResult<[u8; 2]> {
        let mut packet = [0; 65];
        packet[..3].copy_from_slice(&[0, 0x0e, property]);
        limit.check()?;
        if matches!(self.hid.info().product_id, USB | RECEIVER) {
            self.hid.set_feature(&packet, limit)?;
            packet.fill(0);
            limit.check()?;
            self.hid.get_feature(&mut packet, limit)?;
        } else {
            self.hid.discard_input()?;
            limit.check()?;
            self.hid.write(&packet, limit)?;
            packet.fill(0);
            limit.check()?;
            if self.hid.read(&mut packet, limit)? != packet.len() {
                return Err(DeviceError::bad_reply("The battery report was incomplete."));
            }
        }
        if packet[..3] != [0, 0x0e, property] {
            return Err(DeviceError::bad_reply("Unexpected battery report."));
        }
        Ok([packet[5], packet[6]])
    }
}

impl Device for Battery {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        identity(self.hid.info().product_id).map(|(_, _, kind)| kind)
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }
}

impl Drop for Battery {
    fn drop(&mut self) {
        self.close();
    }
}

impl MeterDevice for Battery {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut cache = bounded(&self.level, limit)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The battery connection is closed."));
        }
        let mut readings = Vec::new();
        let pid = self.hid.info().product_id;
        if pid == RECEIVER {
            let linked = self.query(0x51, limit)?[0] == 2;
            readings.push(Measured {
                id: "linked".into(),
                name: "Mouse connected".into(),
                kind: SensorKind::Switch,
                value: f64::from(u8::from(linked)),
            });
            if !linked {
                *cache = None;
                return Ok(readings);
            }
        }
        let [level, status] = match *cache {
            Some((when, sample)) if when.elapsed() < Duration::from_secs(10) => sample,
            _ => {
                let sample = self.query(0x50, limit)?;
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
