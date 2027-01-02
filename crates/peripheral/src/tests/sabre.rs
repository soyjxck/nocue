// SPDX-License-Identifier: GPL-3.0-or-later
//! The SABRE V2 PRO does not speak Bragi.
use std::{sync::Arc, thread, time::Duration};

use nocue_core::{
    device::{Family, Fault, MeterDevice},
    hid::HidInfo,
    limit::Limit,
    option::{OptionKind, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};
use nocue_fakes::{Fault as Trouble, Firmware, World};

use super::bench::{CALM, Jobs, choice, family, infos_of, soon, switch};

fn infos(pid: u16, serial: &str) -> [HidInfo; 2] {
    let [mut info, events] = infos_of(pid, serial, 17);
    info.usage_page = 0xFF02;
    info.usage = 2;
    [info, events]
}

struct Mouse {
    online: u8,
    level: u8,
    data: [u8; 256],
    ignored: bool,
    miss_once: Option<u8>,
}

impl Mouse {
    fn new(online: u8, level: u8) -> Self {
        let mut data = [0; 256];
        for (i, value) in [(0, 1u8), (2, 5), (4, 0), (10, 3), (0xab, 0), (0xad, 30), (0xaf, 0), (0xb1, 0)] {
            data[i] = value;
            data[i + 1] = 0x55u8.wrapping_sub(value);
        }
        for i in (12..32).step_by(4) {
            data[i..i + 4].copy_from_slice(&[15, 15, 0, 55]);
        }
        Self { online, level, data, ignored: false, miss_once: None }
    }
}

impl Firmware for Mouse {
    fn report(&mut self, bytes: &[u8], _: Duration) -> Vec<Vec<u8>> {
        let sum = |slice: &[u8]| slice.iter().copied().fold(0u8, u8::wrapping_add);
        assert_eq!(bytes.len(), 17);
        assert_eq!(sum(bytes), 0x55);
        assert_eq!((bytes[0], bytes[2], bytes[3]), (8, 0, 0));
        let mut reply = bytes.to_vec();
        match bytes[1] {
            3 => {
                assert_eq!(bytes[16], 0x4a);
                reply[5] = 4;
                reply[6] = self.online;
            }
            4 => {
                assert_eq!(bytes[16], 0x49);
                reply[5] = 4;
                reply[6..10].copy_from_slice(&[self.level, 1, 0x0f, 0xa0]);
            }
            7 | 8 => {
                let address = usize::from(bytes[4]);
                let len = match address {
                    0 | 2 | 4 | 10 | 0xa9 | 0xab | 0xad | 0xaf | 0xb1 => 2,
                    12 | 16 | 20 | 24 | 28 | 0x64 | 0x68 | 0x6c | 0x70 => 4,
                    _ => panic!("unexpected register"),
                };
                assert_eq!(usize::from(bytes[5]), len);
                if bytes[1] == 8 {
                    if self.miss_once == Some(bytes[4]) {
                        self.miss_once = None;
                        return Vec::new();
                    }
                    assert!(bytes[6..16].iter().all(|&b| b == 0));
                    reply[6..6 + len].copy_from_slice(&self.data[address..address + len]);
                } else {
                    assert_ne!(address, 2);
                    assert_eq!(sum(&bytes[6..6 + len]), 0x55);
                    assert!(bytes[6 + len..16].iter().all(|&b| b == 0));
                    if !self.ignored {
                        self.data[address..address + len].copy_from_slice(&bytes[6..6 + len]);
                    }
                }
            }
            _ => panic!("unexpected command"),
        }
        reply[16] = 0x55u8.wrapping_sub(sum(&reply[..16]));
        vec![reply]
    }
}

#[test]
fn all_three_mice_and_their_receivers() {
    for (pid, version, wireless) in [
        (0x2B28, "", false),
        (0x2B29, " MG", false),
        (0x2B25, " CF", false),
        (0x2B2A, "", true),
        (0x2B34, " MG", true),
        (0x2B35, " CF", true),
    ] {
        let world = World::new();
        let [info, _] = infos(pid, "ABC123");
        let plug = world.plug(info, Mouse::new(1, 87));
        let family = family(&world, CALM);
        let found = family.found_meters();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, format!("SABRE V2 PRO{version}{}", if wireless { " receiver" } else { "" }));
        assert!(!found[0].is_tested);
        assert!(family.found_keys().is_empty() && family.found_lights().is_empty());
        let meter = family.meter(&found[0].id);
        assert_eq!(meter.kind(), Some(if wireless { DeviceKind::Accessory } else { DeviceKind::Mouse }));
        assert!(Arc::ptr_eq(&meter, &family.meter(&found[0].id)));
        assert_eq!(plug.open_count(), 1);
        assert!(meter.options().is_empty());
        assert_eq!(meter.set_option("angle.snapping", &switch(true), &soon()).unwrap_err().fault, Fault::NotAllowed);
        assert!(plug.reports().is_empty());
        if wireless {
            let first = meter.read(&soon()).unwrap();
            assert_eq!((first.len(), first[0].kind, first[0].value), (1, SensorKind::Switch, 1.0));
            assert_eq!(plug.reports()[0][1], 3);
            thread::sleep(Duration::from_millis(210));
        }
        let readings = meter.read(&soon()).unwrap();
        let battery = readings.last().unwrap();
        assert_eq!((&*battery.id, battery.kind, battery.value), ("battery", SensorKind::Battery, 87.0));
        assert_eq!(meter.read(&soon()).unwrap(), readings);
        assert!(readings.iter().any(|m| m.kind == SensorKind::Voltage && m.value == 4.0));
        assert!(readings.iter().any(|m| m.id == "charging" && m.value == 1.0));
        assert_eq!(meter.options().len(), if wireless { 11 } else { 12 });
        assert!(plug.reports().iter().all(|r| matches!(r[1], 3 | 4 | 8)));
        assert_eq!(meter.options().iter().any(|option| option.id == "polling.rate"), !wireless);
        plug.unplug();
        assert!(family.found_meters().is_empty());
        assert!(meter.read(&soon()).unwrap_err().is_lost());
        assert_eq!(plug.open_count(), 0);
    }
}

#[test]
fn receiver_does_not_ask_an_absent_mouse() {
    let world = World::new();
    let [info, _] = infos(0x2B35, "ABC123");
    let plug = world.plug(info, Mouse::new(0, 100));
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    for _ in 0..2 {
        let values = meter.read(&soon()).unwrap();
        assert_eq!((values.len(), values[0].kind, values[0].value), (1, SensorKind::Switch, 0.0));
    }
    assert_eq!(plug.reports().len(), 1);
    assert_eq!(plug.reports()[0][1], 3);
}

#[test]
fn no_wrong_interface_size_or_ambiguous_collection() {
    let world = World::new();
    let [base, _] = infos(0x2B28, "ABC123");
    for (n, info) in [
        HidInfo { usage_page: 1, ..base.clone() },
        HidInfo { input_len: 64, ..base.clone() },
        HidInfo { output_len: 0, ..base.clone() },
        HidInfo { interface: Some(2), ..base.clone() },
        HidInfo { interface: None, ..base.clone() },
        HidInfo { vendor_id: 0, ..base.clone() },
        HidInfo { product_id: 0x2B26, ..base.clone() },
    ]
    .into_iter()
    .enumerate()
    {
        world.plug(HidInfo { path: format!("path-{n}"), ..info }, Mouse::new(1, 100));
    }
    let family = family(&world, CALM);
    assert!(family.found_meters().is_empty());
    world.plug(base.clone(), Mouse::new(1, 100));
    let id = family.found_meters()[0].id.clone();
    world.plug(HidInfo { path: "duplicate".into(), ..base }, Mouse::new(1, 100));
    assert!(family.found_meters().is_empty());
    assert!(Family::<dyn MeterDevice>::open(&*family, &id, &Options::new(), &soon()).unwrap().is_none());
}

#[test]
fn corrupted_or_unrelated_replies_are_never_percentages() {
    for (pid, fault) in [
        (0x2B28, Trouble::Short(8)),
        (0x2B28, Trouble::Wrong { at: 0, byte: 1 }),
        (0x2B28, Trouble::Wrong { at: 2, byte: 3 }),
        (0x2B28, Trouble::Wrong { at: 7, byte: 101 }),
        (0x2B2A, Trouble::Wrong { at: 7, byte: 2 }),
    ] {
        let world = World::new();
        let [info, _] = infos(pid, "ABC123");
        let plug = world.plug(info, Mouse::new(1, 0));
        let family = family(&world, CALM);
        let meter = family.meter(&family.found_meters()[0].id);
        assert_eq!(meter.read(&Limit::time_only(Duration::ZERO)).unwrap_err().fault, Fault::Timeout);
        assert!(plug.reports().is_empty());
        plug.fault(fault);
        assert_eq!(meter.read(&soon()).unwrap_err().fault, Fault::BadReply);
        assert!(meter.read(&soon()).is_ok());
        meter.close();
        assert!(meter.read(&soon()).unwrap_err().is_lost());
    }
}

#[test]
fn measured_settings_are_written_once_and_verified() {
    let world = World::new();
    let [info, _] = infos(0x2B28, "ABC123");
    let plug = world.plug(info, Mouse::new(1, 80));
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    meter.read(&soon()).unwrap();
    for (id, value, address, expected) in [
        ("dpi.step", choice("4"), 4, vec![3, 82]),
        ("dpi.1", OptionValue::Number(33000), 12, vec![147, 147, 136, 167]),
        ("dpi.5", OptionValue::Number(100), 28, vec![1, 1, 0, 83]),
        ("sleep.time", choice("40"), 0xad, vec![240, 101]),
        ("angle.snapping", switch(true), 0xaf, vec![1, 84]),
        ("motion.sync", switch(true), 0xab, vec![1, 84]),
        ("ripple.control", switch(true), 0xb1, vec![1, 84]),
        ("polling.rate", choice("8000"), 0, vec![64, 21]),
        ("lift.height", choice("high"), 10, vec![4, 81]),
    ] {
        plug.clear();
        for _ in 0..2 {
            meter.set_option(id, &value, &soon()).unwrap();
        }
        let reports = plug.reports();
        let writes: Vec<_> = reports.iter().filter(|q| q[1] == 7).collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0][4], address);
        assert_eq!(&writes[0][6..6 + expected.len()], expected);
        assert_eq!(reports.first().unwrap()[1], 8);
        assert_eq!(reports.last().unwrap()[1], 8);
        assert_eq!(meter.options().into_iter().find(|o| o.id == id).unwrap().value, value);
    }
    plug.clear();
    assert_eq!(meter.set_option("dpi.1", &OptionValue::Number(201), &soon()).unwrap_err().fault, Fault::NotAllowed);
    assert!(plug.reports().is_empty());
    plug.firmware.lock().unwrap().ignored = true;
    assert_eq!(meter.set_option("motion.sync", &switch(false), &soon()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(plug.reports().iter().filter(|q| q[1] == 7).count(), 1);
    assert_eq!(meter.options().into_iter().find(|o| o.id == "motion.sync").unwrap().value, switch(true));
}

#[test]
fn bad_field_checks_and_asymmetric_dpi_are_never_overwritten() {
    let world = World::new();
    let [info, _] = infos(0x2B28, "ABC123");
    let mut mouse = Mouse::new(1, 70);
    mouse.data[0xac] = 0;
    mouse.data[12..16].copy_from_slice(&[14, 16, 0, 55]);
    let plug = world.plug(info, mouse);
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    meter.read(&soon()).unwrap();
    assert!(!meter.options().iter().any(|o| matches!(o.id.as_str(), "motion.sync" | "dpi.1" | "dpi.step")));
    plug.firmware.lock().unwrap().data[0xb0] = 0;
    assert!(meter.set_option("angle.snapping", &switch(true), &soon()).is_err());
    assert!(!plug.reports().iter().any(|q| q[1] == 7));
}

#[test]
fn onboard_buttons_only_accept_reversible_mouse_actions_and_checked_debounce() {
    for pid in [0x2B28, 0x2B2A, 0x2B29, 0x2B25, 0x2B34, 0x2B35] {
        let world = World::new();
        let [info, _] = infos(pid, "ABC123");
        let mut mouse = Mouse::new(1, 88);
        for (address, mask) in [(0x64, 2), (0x68, 4), (0x6c, 8), (0x70, 16)] {
            mouse.data[address..address + 4].copy_from_slice(&[1, mask, 0, 84 - mask]);
        }
        mouse.data[0xa9..=0xaa].copy_from_slice(&[8, 77]);
        let initial = mouse.data;
        let plug = world.plug(info, mouse);
        let family = family(&world, CALM);
        let meter = family.meter(&family.found_meters()[0].id);
        meter.read(&soon()).unwrap();
        if matches!(pid, 0x2B2A | 0x2B34 | 0x2B35) {
            thread::sleep(Duration::from_millis(210));
            meter.read(&soon()).unwrap();
        }
        let change = |id, value| meter.set_option(id, &value, &soon());
        let debounce = matches!(pid, 0x2B28 | 0x2B2A);
        assert_eq!(plug.reports().iter().any(|r| r[4] == 0xa9), debounce);
        assert!(!plug.reports().iter().any(|r| r[4] == 0x60));
        assert_eq!(meter.options().iter().filter(|o| o.id.starts_with("button.")).count(), 4 + usize::from(debounce));
        plug.clear();
        assert!(change("button.left", choice("back")).is_err());
        assert!(change("button.back", choice("left")).is_err());
        assert!(change("button.middle", choice("disable")).is_err());
        assert!(change("button.debounce", OptionValue::Number(21)).is_err());
        assert!(plug.reports().is_empty());
        for _ in 0..2 {
            change("button.back", choice("forward")).unwrap();
        }
        assert_eq!(plug.reports().iter().filter(|r| r[1] == 7).count(), 1);
        assert_eq!(&plug.firmware.lock().unwrap().data[0x6c..0x70], &[1, 16, 0, 68]);
        change("button.back", choice("back")).unwrap();
        if debounce {
            change("button.debounce", OptionValue::Number(4)).unwrap();
            assert_eq!(&plug.firmware.lock().unwrap().data[0xa9..=0xaa], &[4, 81]);
            change("button.debounce", OptionValue::Number(8)).unwrap();
        }
        assert_eq!(plug.firmware.lock().unwrap().data, initial);
        plug.clear();
        for value in [[1, 2, 0, 82], [1, 8, 0, 0], [6, 8, 0, 71], [1, 1, 0, 83]] {
            plug.firmware.lock().unwrap().data[0x6c..0x70].copy_from_slice(&value);
            assert_eq!(change("button.back", choice("middle")).unwrap_err().fault, Fault::BadReply);
        }
        assert!(!plug.reports().iter().any(|r| r[1] == 7));
        plug.firmware.lock().unwrap().ignored = true;
        assert_eq!(change("button.middle", choice("back")).unwrap_err().fault, Fault::BadReply);
        assert_eq!(meter.options().iter().find(|o| o.id == "button.middle").unwrap().value, choice("middle"));
    }
}

#[test]
fn an_interrupted_button_scan_can_finish_without_repeating_a_write_or_losing_the_original_value() {
    let world = World::new();
    let [info, _] = infos(0x2B2A, "ABC123");
    let mut mouse = Mouse::new(1, 90);
    mouse.data[0x64..0x6c].copy_from_slice(&[1, 2, 0, 82, 1, 4, 0, 80]);
    mouse.miss_once = Some(0x68);
    let plug = world.plug(info, mouse);
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    let read = || {
        meter.read(&soon()).unwrap();
        thread::sleep(Duration::from_millis(210));
        meter.read(&soon()).unwrap();
    };
    read();
    assert!(!meter.options().iter().any(|o| o.id == "button.middle"));
    meter.set_option("button.right", &choice("back"), &soon()).unwrap();
    plug.clear();
    thread::sleep(Duration::from_millis(1010));
    read();
    let options = meter.options();
    assert_eq!(options.iter().filter(|o| o.id == "button.right").count(), 1);
    let right = options.iter().find(|o| o.id == "button.right").unwrap();
    assert_eq!((right.usual.clone(), right.value.clone()), (choice("right"), choice("back")));
    assert!(options.iter().any(|o| o.id == "button.middle"));
    assert!(!plug.reports().iter().any(|q| q[1] == 7 || q[4] == 0x64));
}

#[test]
fn receiver_refreshes_hardware_dpi_changes_without_writes() {
    let world = World::new();
    let [info, _] = infos(0x2B2A, "ABC123");
    let plug = world.plug(info, Mouse::new(1, 90));
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    meter.read(&soon()).unwrap();
    thread::sleep(Duration::from_millis(210));
    meter.read(&soon()).unwrap();
    {
        let mut mouse = plug.firmware.lock().unwrap();
        mouse.data[4..6].copy_from_slice(&[2, 83]);
        mouse.data[20..24].copy_from_slice(&[31, 31, 0, 23]);
    }
    thread::sleep(Duration::from_millis(1010));
    meter.read(&soon()).unwrap();
    thread::sleep(Duration::from_millis(210));
    meter.read(&soon()).unwrap();
    let options = meter.options();
    let stage = options.iter().find(|o| o.id == "dpi.step").unwrap();
    assert_eq!(stage.value, choice("3"));
    assert_eq!(stage.usual, choice("1"));
    assert_eq!(options.iter().find(|o| o.id == "dpi.3").unwrap().value, OptionValue::Number(1600));
    assert!(matches!(&stage.kind, OptionKind::Choice(c) if c[2].name == "3 (1600 DPI)"));
    assert!(!plug.reports().iter().any(|q| q[1] == 7));
}

#[test]
fn receiver_rechecks_presence_and_the_chosen_stage_before_a_write() {
    let world = World::new();
    let [info, _] = infos(0x2B2A, "ABC123");
    let plug = world.plug(info, Mouse::new(1, 76));
    let family = family(&world, CALM);
    let meter = family.meter(&family.found_meters()[0].id);
    meter.read(&soon()).unwrap();
    thread::sleep(Duration::from_millis(210));
    meter.read(&soon()).unwrap();
    plug.clear();
    plug.firmware.lock().unwrap().online = 0;
    assert_eq!(meter.set_option("angle.snapping", &switch(true), &soon()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(plug.reports().len(), 1);
    plug.firmware.lock().unwrap().online = 1;
    plug.firmware.lock().unwrap().data[16] = 0;
    assert_eq!(meter.set_option("dpi.step", &choice("2"), &soon()).unwrap_err().fault, Fault::BadReply);
    assert!(!plug.reports().iter().any(|q| q[1] == 7));
    meter.set_option("dpi.step", &choice("3"), &soon()).unwrap();
    assert_eq!(plug.reports().iter().filter(|q| q[1] == 7).count(), 1);
}

#[test]
fn delayed_discovery_restores_valid_saved_fields_once_and_rechecks_a_failed_request() {
    for pid in [0x2B28, 0x2B2A] {
        let world = World::new();
        let [info, _] = infos(pid, "ABC123");
        let plug = world.plug(info, Mouse::new(1, 90));
        let family = family(&world, CALM);
        let id = family.found_meters()[0].id.clone();
        let saved = Options::from([
            ("angle.snapping".into(), switch(true)),
            ("dpi.2".into(), OptionValue::Number(1600)),
            ("dpi.3".into(), OptionValue::Number(201)),
            ("button.middle".into(), choice("forward")),
        ]);
        let meter = Family::<dyn MeterDevice>::open(&*family, &id, &saved, &soon()).unwrap().unwrap();
        let poll = || {
            meter.read(&soon()).unwrap();
            if pid == 0x2B2A {
                thread::sleep(Duration::from_millis(210));
                meter.read(&soon()).unwrap();
            }
        };
        poll();
        let writes = || plug.reports().into_iter().filter(|q| q[1] == 7).map(|q| q[4]).collect::<Vec<_>>();
        assert_eq!(writes(), [0xaf, 16]);
        let value = |id| meter.options().into_iter().find(|o| o.id == id).unwrap().value;
        assert_eq!(value("angle.snapping"), switch(true));
        assert_eq!(value("dpi.2"), OptionValue::Number(1600));
        if pid == 0x2B2A {
            plug.firmware.lock().unwrap().online = 0;
            assert!(meter.set_option("dpi.2", &OptionValue::Number(2200), &soon()).is_err());
            plug.firmware.lock().unwrap().online = 1;
            thread::sleep(Duration::from_millis(1010));
            poll();
            assert_eq!(writes(), [0xaf, 16, 16]);
            assert_eq!(value("dpi.2"), OptionValue::Number(2200));
        }
    }
}
