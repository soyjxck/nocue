// SPDX-License-Identifier: GPL-3.0-or-later
use std::{sync::Arc, time::Duration};

use nocue_core::{
    device::{Family, Fault, MeterDevice},
    hid::HidInfo,
    option::{OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};
use nocue_fakes::{Fault as Trouble, Firmware, World, info};

use super::bench::soon;
use crate::{SCUF_PRODUCTS, SCUF_VENDOR, ScufFamily};

fn port(pid: u16) -> HidInfo {
    HidInfo { vendor_id: 0x2E95, interface: Some(4), ..info(pid, "Controller", 64) }
}

struct Pad {
    paired: Option<u16>,
    level: u16,
    charge: u8,
}

impl Pad {
    fn new(paired: Option<u16>) -> Self {
        Self { paired, level: 782, charge: 1 }
    }
}

impl Firmware for Pad {
    fn report(&mut self, bytes: &[u8], _: Duration) -> Vec<Vec<u8>> {
        let target = u8::from(self.paired.is_some());
        assert_eq!(bytes.len(), 64);
        assert_eq!(bytes[..3], [2, 8 | target, 2]);
        assert!(bytes[4..].iter().all(|b| *b == 0));
        let mut data = vec![0; 64];
        data[..4].copy_from_slice(&[1, target, 2, 0]);
        match bytes[3] {
            0x13 if target == 0 => data[4..7].copy_from_slice(&[3, 7, 48]),
            0x12 if target == 1 => data[4..6].copy_from_slice(&self.paired.unwrap().to_le_bytes()),
            0x0F => data[4..6].copy_from_slice(&self.level.to_le_bytes()),
            0x10 => data[4] = self.charge,
            _ => panic!("unexpected SCUF request"),
        }
        vec![data]
    }
}

fn open(family: &ScufFamily) -> Arc<dyn MeterDevice> {
    let found = family.find().unwrap();
    assert_eq!(found.len(), 1);
    assert!(!found[0].is_tested);
    family.open(&found[0].id, &Options::new(), &soon()).unwrap().unwrap()
}

#[test]
fn both_generations_by_cable_and_radio_only_answer_read_only_queries() {
    assert_eq!(SCUF_VENDOR, 0x2E95);
    assert_eq!(SCUF_PRODUCTS, [0x434D, 0x434E, 0x3A05, 0x3A08]);
    for (pid, child) in [(0x434D, None), (0x434E, Some(0x434D)), (0x3A05, None), (0x3A08, Some(0x3A05))] {
        let world = Arc::new(World::new());
        let plug = world.plug(port(pid), Pad::new(child));
        let family = ScufFamily::new(world);
        assert!(family.products().is_empty());
        assert_eq!(family.find().unwrap().len(), 1);
        assert_eq!(plug.open_count(), 0);
        assert!(plug.reports().is_empty());
        let meter = open(&family);
        assert!(Arc::ptr_eq(&meter, &open(&family)));
        assert_eq!(plug.open_count(), 1);
        assert_eq!(meter.identity().firmware.as_deref(), child.is_none().then_some("3.7.48"));
        assert_eq!(meter.kind(), Some(DeviceKind::Accessory));
        assert!(meter.options().is_empty());
        assert!(meter.set_option("trigger", &OptionValue::Switch(true), &soon()).is_err());
        let values = meter.read(&soon()).unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!((values[0].kind, values[0].value), (SensorKind::Battery, 78.2));
        assert_eq!((values[1].kind, values[1].value), (SensorKind::Switch, 1.0));
        assert_eq!(meter.read(&soon()).unwrap(), values);
        let first = if child.is_some() { 0x12 } else { 0x13 };
        assert_eq!(plug.reports().iter().map(|r| r[3]).collect::<Vec<_>>(), [first, first, 0x0f, 0x0f, 0x10, 0x10]);
        plug.unplug();
        assert!(family.find().unwrap().is_empty());
        assert_eq!(meter.read(&soon()).unwrap_err().fault, Fault::ConnectionLost);
        assert_eq!(plug.open_count(), 0);
    }
}

#[test]
fn no_gamepad_interface_event_port_wrong_vendor_or_bad_descriptor() {
    let world = Arc::new(World::new());
    let base = port(0x434D);
    for (i, mut info) in [
        HidInfo { vendor_id: 0x1B1C, ..base.clone() },
        HidInfo { product_id: 0x434F, ..base.clone() },
        HidInfo { interface: Some(3), ..base.clone() },
        HidInfo { usage_page: 1, ..base.clone() },
        HidInfo { usage: 2, ..base.clone() },
        HidInfo { input_len: 65, ..base.clone() },
        HidInfo { output_len: 63, ..base },
    ]
    .into_iter()
    .enumerate()
    {
        info.path.push_str(&i.to_string());
        world.plug(info, Pad::new(None));
    }
    assert!(ScufFamily::new(world).find().unwrap().is_empty());
}

#[test]
fn an_unknown_sleeping_or_conflicting_receiver_child_gets_no_battery_request() {
    for (pid, child, faults) in [
        (0x434E, 0x3A05, vec![]),
        (0x3A08, 0x434D, vec![]),
        (0x434E, 0, vec![]),
        (0x434E, 0x434D, vec![Trouble::Silent, Trouble::Silent]),
        (0x434E, 0x434D, vec![Trouble::Pass, Trouble::Wrong { at: 4, byte: 0 }]),
        (0x434E, 0x434D, vec![Trouble::Short(6)]),
        (0x434E, 0x434D, vec![Trouble::Wrong { at: 3, byte: 1 }]),
        (0x434E, 0x434D, vec![Trouble::Wrong { at: 1, byte: 0 }, Trouble::Silent]),
    ] {
        let world = Arc::new(World::new());
        let plug = world.plug(port(pid), Pad::new(Some(child)));
        for fault in faults {
            plug.fault(fault);
        }
        let meter = open(&ScufFamily::new(world));
        assert!(meter.read(&soon()).unwrap().is_empty());
        assert!(plug.reports().iter().all(|r| r[3] == 0x12));
    }
}

#[test]
fn invalid_measurements_are_omitted_and_a_lost_connection_propagates() {
    for (level, charge, count) in [(1001, 1, 0), (0, 0, 0), (500, 4, 1), (1000, 3, 2)] {
        let world = Arc::new(World::new());
        world.plug(port(0x3A05), Pad { paired: None, level, charge });
        let values = open(&ScufFamily::new(world)).read(&soon()).unwrap();
        assert_eq!(values.len(), count);
        if count == 2 {
            assert_eq!(values[1].value, 0.0);
        }
    }
    let world = Arc::new(World::new());
    let plug = world.plug(port(0x3A05), Pad::new(None));
    let meter = open(&ScufFamily::new(world));
    plug.fault(Trouble::Unplug);
    assert_eq!(meter.read(&soon()).unwrap_err().fault, Fault::ConnectionLost);
}

#[test]
fn same_serial_controllers_get_distinct_ids_and_own_connections() {
    let world = Arc::new(World::new());
    world.plug(HidInfo { path: "first".into(), ..port(0x434D) }, Pad::new(None));
    world.plug(HidInfo { path: "second".into(), ..port(0x434D) }, Pad::new(None));
    let family = ScufFamily::new(world);
    let found = family.find().unwrap();
    assert_eq!(found.len(), 2);
    assert_ne!(found[0].id, found[1].id);
    assert_eq!(family.find().unwrap(), found);
    let meters = found.iter().map(|f| family.open(&f.id, &Options::new(), &soon()).unwrap().unwrap()).collect::<Vec<_>>();
    meters[0].close();
    assert_eq!(meters[1].read(&soon()).unwrap().len(), 2);
}
