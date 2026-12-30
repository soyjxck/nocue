// SPDX-License-Identifier: GPL-3.0-or-later
// Battery and link queries from OpenLinkHub (GPL-3.0-or-later), src/devices/
// darkcorergbseWU/darkcorergbseWU.go, darkcorergbseW/darkcorergbseW.go
// and darkcorergbsesongle/darkcorergbsesongle.go, by Nikola Jurkovic.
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

fn meters(family: &LegacyFamily) -> DeviceResult<Vec<(Found, HidInfo)>> {
    let mut ports: Vec<_> = family
        .hid
        .enumerate(CORSAIR)?
        .into_iter()
        .filter(|d| {
            d.vendor_id == CORSAIR
                && matches!(d.product_id, USB | RECEIVER)
                && d.interface == Some(1)
                && d.usage_page == 0xffc2
                && d.feature_len == 65
        })
        .collect();
    ports.sort_by(|a, b| a.path.cmp(&b.path));
    ports.dedup_by(|a, b| a.path == b.path);
    Ok(ports
        .iter()
        .map(|info| {
            let model = if info.product_id == RECEIVER { "DARK CORE RGB SE receiver" } else { "DARK CORE RGB SE" };
            let mut serial = key(info);
            if serial == format!("{:04X}", info.product_id)
                || ports.iter().any(|p| p.path != info.path && p.product_id == info.product_id && key(p) == serial)
            {
                serial = info.place();
            }
            let id = format!("dark-core-se:{:04X}:{serial}", info.product_id);
            (Found { id, name: model.into(), parent: None, is_tested: false }, info.clone())
        })
        .collect())
}

impl Family<dyn MeterDevice> for LegacyFamily {
    fn products(&self) -> Vec<u16> {
        vec![USB, RECEIVER]
    }
    fn name(&self) -> &str {
        "DARK CORE RGB SE battery"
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
            return Err(DeviceError::lost("The DARK CORE connection changed."));
        }
        Ok(Some(Arc::new(Battery {
            identity: DeviceIdentity { id: found.id, name: found.name, firmware: None, is_tested: false },
            receiver: info.product_id == RECEIVER,
            hid,
            closed: AtomicBool::new(false),
            level: Mutex::default(),
        })))
    }
}

struct Battery {
    identity: DeviceIdentity,
    receiver: bool,
    hid: Box<dyn HidConnection>,
    closed: AtomicBool,
    level: Mutex<Option<(Instant, u8)>>,
}

impl Battery {
    fn query(&self, property: u8, limit: &Limit) -> DeviceResult<u8> {
        let mut packet = [0; 65];
        packet[..3].copy_from_slice(&[0, 0x0e, property]);
        limit.check()?;
        self.hid.set_feature(&packet, limit)?;
        packet.fill(0);
        limit.check()?;
        self.hid.get_feature(&mut packet, limit)?;
        if packet[..3] != [0, 0x0e, property] {
            return Err(DeviceError::bad_reply("Unexpected DARK CORE feature report."));
        }
        Ok(packet[5])
    }
}

impl Device for Battery {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(if self.receiver { DeviceKind::Accessory } else { DeviceKind::Mouse })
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
            return Err(DeviceError::lost("The DARK CORE connection is closed."));
        }
        let mut readings = Vec::new();
        if self.receiver {
            let linked = self.query(0x51, limit)? == 2;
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
        let level = match *cache {
            Some((when, level)) if when.elapsed() < Duration::from_secs(10) => level,
            _ => {
                let level = self.query(0x50, limit)?;
                if level > 4 {
                    return Err(DeviceError::bad_reply("Unknown DARK CORE battery level."));
                }
                *cache = Some((Instant::now(), level));
                level
            }
        };
        readings.push(Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value: f64::from(level) * 25.0 });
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
        let plug = world.plug(info, Mouse { query: None, online: true, level: 3, bad_echo: false });
        let family = LegacyFamily::new(world);
        let devices = Family::<dyn MeterDevice>::find(&family).unwrap();
        let dev = Family::<dyn MeterDevice>::open(&family, &devices[0].id, &Options::new(), &limit()).unwrap().unwrap();
        let level = || dev.read(&limit()).unwrap().into_iter().find(|m| m.id == "battery").map(|m| m.value);
        assert_eq!(level(), Some(75.0));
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
            let firmware = || Mouse { query: None, online, level, bad_echo };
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
}
