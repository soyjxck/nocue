// SPDX-License-Identifier: GPL-3.0-or-later
// SCUF wire examples adapted from OpenLinkHub src/devices/scufenvisionpro{W,WU,V2W,V2WU}/*.go
// and src/devices/scufdongle{,V2}/*.go, Nikola Jurkovic, GPL-3.0-or-later.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    device::{Family, Fault, MeterDevice},
    hid::HidInfo,
    key::{KeyChange, KeyEvent},
    limit::{Limit, Stop},
    option::{OptionKind, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};
use nocue_fakes::{Fault as Trouble, Firmware, Plug, World, info};

use super::bench::{eventually, soon};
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
            0x10 => data[4..6].copy_from_slice(&[self.charge, 0x80]),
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
        assert_eq!(meter.set_option("trigger", &OptionValue::Switch(true), &soon()).unwrap_err().fault, Fault::NotAllowed);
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
fn old_settings_cannot_enable_control_even_if_the_fake_would_accept_writes() {
    let saved = Options::from([
        ("scuf.control".into(), OptionValue::Choice("allow.0123456789abcdef".into())),
        ("stick.left.deadzone.inner".into(), OptionValue::Number(5)),
        ("trigger.right.response.20".into(), OptionValue::Number(21)),
        ("vibration.left".into(), OptionValue::Number(50)),
        ("light.color".into(), OptionValue::Color(Rgb::WHITE)),
    ]);
    for (pid, child) in [(0x434D, None), (0x434E, Some(0x434D)), (0x3A05, None), (0x3A08, Some(0x3A05))] {
        let world = Arc::new(World::new());
        let plug = world.plug(port(pid), Configurable::new(child));
        let family = Arc::new(ScufFamily::new(world));
        let id = family.find().unwrap().remove(0).id;
        let meter = family.open(&id, &saved, &soon()).unwrap().unwrap();
        assert!(meter.options().is_empty());
        for (setting, value) in &saved {
            assert_eq!(meter.set_option(setting, value, &soon()).unwrap_err().fault, Fault::NotAllowed);
        }
        assert!(family.keys().find().unwrap().is_empty());
        assert!(family.keys().open(&id, &saved, &soon()).unwrap().is_none());
        assert_eq!(meter.read(&soon()).unwrap().len(), 2);
        meter.close();
        assert_eq!(plug.open_count(), 0);
        assert!(plug.reports().iter().all(|r| r[2] == 2 && matches!(r[3], 0x0f | 0x10 | 0x12 | 0x13)));
    }
}

#[test]
fn charge_requires_two_matching_values_even_if_the_padding_changes() {
    for (at, count) in [(5, 2), (4, 1)] {
        let world = Arc::new(World::new());
        let plug = world.plug(port(0x434D), Pad::new(None));
        let meter = open(&ScufFamily::new(world));
        // Two level GETs and the first charge GET succeed. Only the second charge reply changes.
        for _ in 0..3 {
            plug.fault(Trouble::Pass);
        }
        plug.fault(Trouble::Wrong { at, byte: 0 });
        let readings = meter.read(&soon()).unwrap();
        assert_eq!(readings.len(), count);
        if count == 2 {
            assert_eq!(readings[1].value, 1.0);
        }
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

#[test]
fn an_offline_event_retires_the_receiver_consent_without_sending_to_an_empty_slot() {
    let (family, plug, meter) = fixture(0x434E);
    allow(&meter);
    let keys = family.keys().open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
    keys.take_keys(&BTreeSet::from(["p2".into()]), &soon()).unwrap();
    plug.clear();
    let mut offline = vec![0; 64];
    offline[..6].copy_from_slice(&[3, 0, 1, 0x36, 0, 0]);
    plug.inject(offline);
    eventually("controller returned to monitoring", || meter.options().len() == 1);
    assert!(keys.next_key(&soon()).unwrap_err().is_lost());
    assert!(plug.reports().is_empty());
    assert_eq!(plug.open_count(), 1);
}

#[test]
fn incomplete_open_and_lost_button_write_ack_do_not_leave_a_handle_or_keys_taken() {
    for (before, fault, expected_writes) in
        [(2, Trouble::Short(3), 0), (2, Trouble::Silent, 0), (11, Trouble::Silent, 2), (11, Trouble::Short(5), 2)]
    {
        let (family, plug, meter) = fixture(0x3A05);
        allow(&meter);
        let keys = family.keys().open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
        assert_eq!(plug.open_count(), 1);
        plug.clear();
        // Two mode GETs, two complete four-report reads, then OPEN and SET.
        for _ in 0..before {
            plug.fault(Trouble::Pass);
        }
        plug.fault(fault);
        assert!(keys.take_keys(&BTreeSet::from(["g3".into()]), &soon()).is_err());
        keys.close();
        let firmware = plug.firmware.lock().unwrap();
        assert!(firmware.file.is_none());
        assert_eq!(firmware.buttons, [1; 32]);
        assert_eq!(writes(&plug).len(), expected_writes);
        assert_eq!(plug.open_count(), 1);
    }
}

#[test]
fn return_only_our_own_routes_even_when_the_meter_closes_first() {
    for other_owner in [false, true] {
        let (family, plug, meter) = fixture(0x3A08);
        allow(&meter);
        let keys = family.keys().open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
        keys.take_keys(&BTreeSet::from(["s1".into()]), &soon()).unwrap();
        assert_eq!(plug.open_count(), 2);
        plug.clear();
        if other_owner {
            plug.firmware.lock().unwrap().buttons[25] = 0;
        }
        meter.close();
        assert_eq!(plug.open_count(), 0);
        assert!(keys.next_key(&soon()).unwrap_err().is_lost());
        let firmware = plug.firmware.lock().unwrap();
        if other_owner {
            assert!(writes(&plug).is_empty());
            assert_eq!(firmware.buttons[25], 0);
        } else {
            assert_eq!(writes(&plug).len(), 1);
            assert_eq!(firmware.buttons, [1; 32]);
        }
    }
}

#[test]
fn controller_rechecks_the_receiver_after_reading_a_setting_and_ignores_padding() {
    for (before, at) in [(6, 4), (4, 5)] {
        let (_, plug, meter) = fixture(0x434E);
        allow(&meter);
        plug.clear();
        // Product, mode and motor are all paired reads. The next pair is the product again.
        for _ in 0..before {
            plug.fault(Trouble::Pass);
        }
        for _ in 0..2 {
            plug.fault(Trouble::Wrong { at, byte: 0x50 });
        }
        let result = meter.set_option("vibration.left", &OptionValue::Number(90), &soon());
        if at == 5 {
            result.unwrap();
            assert_eq!(writes(&plug).len(), 1);
            assert_eq!(plug.firmware.lock().unwrap().properties[0x84], 90);
        } else {
            assert!(result.is_err());
            assert!(writes(&plug).is_empty());
            assert_eq!(meter.options().len(), 1);
        }
    }
}

#[test]
fn response_curve_preserves_the_other_23_points_and_static_colour_uses_three_planes() {
    for pid in SCUF_PRODUCTS {
        let (_, plug, meter) = fixture(pid);
        allow(&meter);
        let mut expected = plug.firmware.lock().unwrap().curves.clone();
        for (n, axis) in ["stick.left", "stick.right", "trigger.left", "trigger.right"].iter().enumerate() {
            let id = format!("{axis}.response.60");
            plug.clear();
            for invalid in [0, 40, 80, 101] {
                assert!(meter.set_option(&id, &OptionValue::Number(invalid), &soon()).is_err());
            }
            assert!(plug.reports().is_empty());
            for _ in 0..2 {
                meter.set_option(&id, &OptionValue::Number(51), &soon()).unwrap();
            }
            let data = writes(&plug);
            assert_eq!(data.len(), 2);
            assert_eq!(data[0][2..11], [6, 1, 59, 0, 0, 0, 0x26, 0, 4]);
            assert_eq!(data[1][2..4], [7, 1]);
            expected[12 + 14 * n] = 51;
            assert_eq!(plug.firmware.lock().unwrap().curves, expected);
            assert_eq!(meter.options().iter().find(|o| o.id == id).unwrap().value, OptionValue::Number(51));
            assert!(meter.set_option(&format!("{axis}.response.40"), &OptionValue::Number(51), &soon()).is_err());
        }
        plug.clear();
        let selected = OptionValue::Color(Rgb::new(255, 0, 11));
        meter.set_option("light.color", &selected, &soon()).unwrap();
        meter.set_option("light.color", &selected, &soon()).unwrap();
        assert_eq!(writes(&plug).len(), 1);
        assert_eq!(writes(&plug)[0][2..8], [6, 0, 27, 0, 0, 0]);
        assert_eq!(plug.firmware.lock().unwrap().lights, [[255; 9], [1; 9], [11; 9]].concat());
    }
}

#[test]
fn omit_bad_tables_unrecognised_presets_and_out_of_range_values_independently() {
    for fault in 0..6 {
        let (family, plug, meter) = fixture(0x3A05);
        {
            let mut fw = plug.firmware.lock().unwrap();
            match fault {
                0 => fw.curves[0] = 0x25,
                1 => fw.curves[17] = 0,
                2 => fw.curves[4] = 7,
                3 => fw.curves[10] = 60,
                4 => fw.curves[58] = 99,
                _ => fw.curves.truncate(58),
            }
            fw.properties[0x7b] = 16;
            fw.properties[0x84] = 101;
            fw.properties[0x80] = 1;
            fw.lights[0] = 1;
            fw.buttons[8] = 0;
        }
        allow(&meter);
        let options = meter.options();
        assert!(options.iter().any(|o| o.id == "vibration.right"));
        assert!(options.iter().all(|o| !o.id.contains("response")
            && !o.id.starts_with("stick.left")
            && !o.id.starts_with("trigger.right")
            && !matches!(o.id.as_str(), "light.color" | "vibration.left")));
        assert!(family.keys().find().unwrap().is_empty());
        assert!(writes(&plug).is_empty());
        assert!(plug.firmware.lock().unwrap().file.is_none());
    }
}

#[test]
fn no_writes_to_a_changed_target_or_an_unreadable_setting() {
    for fault in 0..7 {
        let (_, plug, meter) = fixture(0x3A08);
        allow(&meter);
        plug.clear();
        match fault {
            0 => plug.firmware.lock().unwrap().paired = Some(0x434D),
            1 => plug.firmware.lock().unwrap().properties[3] = 2,
            2 => plug.firmware.lock().unwrap().properties[0x85] = 255,
            _ => {
                for _ in 0..5 {
                    plug.fault(Trouble::Pass);
                }
                plug.fault(match fault {
                    3 => Trouble::Wrong { at: 4, byte: 42 },
                    4 => Trouble::Wrong { at: 3, byte: 2 },
                    5 => Trouble::Short(63),
                    _ => Trouble::Silent,
                });
            }
        }
        assert!(meter.set_option("vibration.right", &OptionValue::Number(90), &soon()).is_err());
        assert_eq!(meter.options().len(), 1);
        assert!(writes(&plug).is_empty());
    }
}

#[test]
fn failed_ack_or_ignored_change_relocks_without_replaying_the_write() {
    for (id, value, count) in [
        ("vibration.right", OptionValue::Number(83), 1),
        ("stick.right.deadzone.inner", OptionValue::Number(1), 2),
        ("trigger.left.response.20", OptionValue::Number(13), 2),
        ("light.color", OptionValue::Color(Rgb::WHITE), 1),
    ] {
        let (_, plug, meter) = fixture(0x434D);
        allow(&meter);
        plug.firmware.lock().unwrap().ignore = true;
        assert_eq!(meter.set_option(id, &value, &soon()).unwrap_err().fault, Fault::BadReply);
        assert_eq!(writes(&plug).len(), count);
        assert_eq!(meter.options().len(), 1);
        assert!(plug.firmware.lock().unwrap().file.is_none());
    }
    let (_, plug, meter) = fixture(0x3A05);
    allow(&meter);
    plug.firmware.lock().unwrap().fail_set = true;
    assert_eq!(meter.set_option("vibration.left", &OptionValue::Number(3), &soon()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(writes(&plug).len(), 1);
    assert_eq!(meter.options().len(), 1);
}

#[test]
fn cancelled_curve_transfer_stops_before_the_continuation_and_closes_the_file() {
    let (_, plug, meter) = fixture(0x3A08);
    allow(&meter);
    let stop = Stop::new();
    plug.firmware.lock().unwrap().stop_at_chunk = Some(stop.clone());
    let limit = Limit::new(Duration::from_secs(2), &stop);
    let result = meter.set_option("trigger.right.response.80", &OptionValue::Number(84), &limit);
    assert_eq!(result.unwrap_err().fault, Fault::Stopped);
    assert_eq!(writes(&plug).len(), 1);
    assert_eq!(plug.reports().last().unwrap()[2..5], [5, 1, 1]);
    assert_eq!(plug.firmware.lock().unwrap().file, None);
}

fn event(target: u8, bits: u32) -> Vec<u8> {
    let mut packet = vec![0; 64];
    packet[..3].copy_from_slice(&[3, target, 2]);
    packet[3..7].copy_from_slice(&bits.to_le_bytes());
    packet
}

#[test]
fn only_requested_extras_reach_the_listener_and_revocation_restores_firmware_routing() {
    for pid in SCUF_PRODUCTS {
        let (family, plug, meter) = fixture(pid);
        let keys = family.keys();
        assert!(keys.open(&meter.identity().id, &Options::new(), &soon()).unwrap().is_none());
        allow(&meter);
        let id = keys.find().unwrap().remove(0).id;
        assert_eq!(id, meter.identity().id);
        let device = keys.open(&id, &Options::new(), &soon()).unwrap().unwrap();
        assert_eq!(device.keys().len(), 11);
        assert!(device.needs_hands());
        assert!(keys.open(&id, &Options::new(), &soon()).unwrap().is_none());
        for unsafe_key in ["a", "menu", "power", "profile", "trigger.left", "left", "g6"] {
            assert_eq!(device.take_keys(&BTreeSet::from([unsafe_key.into()]), &soon()).unwrap_err().fault, Fault::NotAllowed);
        }
        assert!(writes(&plug).is_empty());
        let jobs = BTreeSet::from(["p1".into(), "s2".into(), "g5".into()]);
        device.take_keys(&jobs, &soon()).unwrap();
        let mut expected = [1; 32];
        for bit in [18, 23, 30] {
            expected[bit] = 0;
        }
        assert_eq!(plug.firmware.lock().unwrap().buttons, expected);
        let route = u8::from(matches!(pid, 0x434E | 0x3A08));
        plug.inject(event(route ^ 1, 1 << 23));
        plug.inject(event(route, 1 << 23)[..7].to_vec());
        plug.inject(event(route, (1 << 18) | (1 << 30) | (1 << 7) | (1 << 26)));
        plug.inject(event(route, 1 << 30));
        plug.inject(event(route, 0));
        for (key, change) in [(0, KeyChange::Down), (10, KeyChange::Down), (0, KeyChange::Up), (10, KeyChange::Up)] {
            assert_eq!(device.next_key(&soon()).unwrap(), Some(KeyEvent { key, change }));
        }
        device.take_keys(&BTreeSet::new(), &soon()).unwrap();
        assert_eq!(plug.firmware.lock().unwrap().buttons, [1; 32]);
        device.take_keys(&jobs, &soon()).unwrap();
        meter.set_option("scuf.control", &OptionValue::Choice("monitor".into()), &soon()).unwrap();
        assert_eq!(plug.firmware.lock().unwrap().buttons, [1; 32]);
        assert!(keys.find().unwrap().is_empty());
        assert!(device.next_key(&soon()).unwrap_err().is_lost());
        device.close();
        assert_eq!(plug.open_count(), 1);
        assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    }
}

#[test]
fn missing_listener_or_external_changes_do_not_leave_input_in_the_apps_hands() {
    let (family, plug, meter) = fixture(0x434D);
    allow(&meter);
    let keys = family.keys();
    let device = keys.open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
    let jobs = BTreeSet::from(["g1".into()]);
    device.take_keys(&jobs, &soon()).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().buttons[26], 0);
    eventually("controller routing returned to firmware", || plug.firmware.lock().unwrap().buttons == [1; 32]);
    assert!(device.next_key(&soon()).unwrap_err().is_lost());
    device.close();
    let device = keys.open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
    plug.firmware.lock().unwrap().buttons[1] = 0;
    plug.clear();
    assert!(device.take_keys(&jobs, &soon()).is_err());
    device.close();
    assert!(writes(&plug).is_empty());
}

#[test]
fn simultaneous_curve_edits_are_serialised_across_the_entire_read_modify_write() {
    let (_, plug, meter) = fixture(0x3A05);
    allow(&meter);
    std::thread::scope(|scope| {
        for name in ["stick.left", "trigger.right"] {
            let meter = meter.clone();
            scope.spawn(move || meter.set_option(&format!("{name}.response.20"), &OptionValue::Number(23), &soon()).unwrap());
        }
    });
    assert_eq!(writes(&plug).len(), 4);
    let fw = plug.firmware.lock().unwrap();
    assert_eq!([fw.curves[8], fw.curves[50]], [23, 23]);
}

// The SCUF reference only shows writes. This fake accepts the corresponding Bragi reads,
// validates the complete Windows reports and refuses any change to ordinary input.
struct Configurable {
    paired: Option<u16>,
    properties: [u8; 256],
    curves: Vec<u8>,
    lights: Vec<u8>,
    buttons: Vec<u8>,
    file: Option<u8>,
    chunk: Vec<u8>,
    ignore: bool,
    fail_set: bool,
    strict_onboard: bool,
    metadata: bool,
    silent: bool,
    stop_at_chunk: Option<Stop>,
}

impl Configurable {
    fn new(paired: Option<u16>) -> Self {
        let mut curves = vec![0x26, 0, 4];
        for i in 0..4 {
            curves.extend([i, 6, 0, 0, 20, 20, 40, 40, 60, 60, 80, 80, 100, 100]);
        }
        let mut properties = [0; 256];
        properties[3] = 1;
        for (id, value) in [(0x7a, 2), (0x7b, 3), (0x7c, 4), (0x7d, 5), (0xdb, 6), (0xdc, 7), (0xdd, 8), (0xde, 9), (0x84, 80), (0x85, 60)]
        {
            properties[id] = value;
        }
        Self {
            paired,
            properties,
            curves,
            lights: [[10; 9], [20; 9], [30; 9]].concat(),
            buttons: vec![1; 32],
            file: None,
            chunk: vec![],
            ignore: false,
            fail_set: false,
            strict_onboard: false,
            metadata: false,
            silent: false,
            stop_at_chunk: None,
        }
    }

    fn data(&mut self, handle: u8) -> &mut Vec<u8> {
        match (handle, self.file) {
            (0, Some(1)) => &mut self.lights,
            (1, Some(2)) => &mut self.buttons,
            (1, Some(0x2b)) => &mut self.curves,
            _ => panic!("wrong SCUF file or handle"),
        }
    }
}

impl Firmware for Configurable {
    fn report(&mut self, request: &[u8], _: Duration) -> Vec<Vec<u8>> {
        let target = u8::from(self.paired.is_some());
        assert_eq!(request.len(), 64);
        assert_eq!(request[..2], [2, 8 | target]);
        let q = &request[2..];
        let mut reply = vec![0; 64];
        reply[..4].copy_from_slice(&[1, target, q[0], 0]);
        if self.silent {
            return Vec::new();
        }
        if self.strict_onboard && matches!(q[0], 1 | 0x0d) {
            reply[3] = 3;
            return vec![reply];
        }
        if self.metadata && q[..2] == [2, 3] {
            reply[5] = 0x80;
        }
        let empty = |bytes: &[u8]| assert!(bytes.iter().all(|&b| b == 0));
        match q[0] {
            2 => {
                empty(&q[2..]);
                assert_eq!(self.file, None);
                match q[1] {
                    0x13 => reply[4..7].copy_from_slice(&[3, 7, 48]),
                    0x12 => reply[4..6].copy_from_slice(&self.paired.unwrap().to_le_bytes()),
                    0x0f => reply[4..6].copy_from_slice(&782u16.to_le_bytes()),
                    0x10 => reply[4] = 1,
                    3 | 0x7a..=0x81 | 0x84 | 0x85 | 0xdb..=0xde => reply[4] = self.properties[usize::from(q[1])],
                    _ => panic!("unexpected controller property"),
                }
            }
            1 => {
                assert_eq!(self.properties[3], 1);
                assert_eq!(q[2], 0);
                empty(&q[4..]);
                match q[1] {
                    0x7e..=0x81 => assert_eq!(q[3], 0),
                    0x7a..=0x7d | 0xdb..=0xde => assert!(q[3] <= 15),
                    0x84 | 0x85 => assert!(q[3] <= 100),
                    _ => panic!("unsafe SET command"),
                }
                if !self.ignore {
                    self.properties[usize::from(q[1])] = q[3];
                }
                if self.fail_set {
                    return vec![];
                }
            }
            0x0d => {
                empty(&q[3..]);
                assert!(matches!((q[1], q[2]), (0, 1) | (1, 2 | 0x2b)));
                assert!(self.file.replace(q[2]).is_none());
            }
            9 => {
                empty(&q[2..]);
                let at = if self.metadata {
                    reply[4..6].copy_from_slice(&[8, 14]);
                    6
                } else {
                    4
                };
                reply[at..at + 4].copy_from_slice(&(self.data(q[1]).len() as u32).to_le_bytes());
            }
            8 => {
                empty(&q[2..]);
                let bytes = self.data(q[1]);
                reply[4..4 + bytes.len()].copy_from_slice(bytes);
            }
            6 | 7 => {
                assert_eq!(self.properties[3], 1);
                let n = self.data(q[1]).len();
                if q[0] == 6 {
                    assert_eq!(q[2..6], (n as u32).to_le_bytes());
                    self.chunk = q[6..].to_vec();
                } else {
                    assert_eq!(self.file, Some(0x2b));
                    assert_eq!(self.chunk.len(), 56);
                    self.chunk.extend(&q[2..]);
                }
                if self.chunk.len() >= n {
                    empty(&self.chunk[n..]);
                    self.chunk.truncate(n);
                    let data = std::mem::take(&mut self.chunk);
                    if self.file == Some(2) {
                        for (bit, &b) in data.iter().enumerate() {
                            assert!(b == 1 || b == 0 && matches!(bit, 18..=23 | 26..=30));
                        }
                    }
                    if !self.ignore {
                        *self.data(q[1]) = data;
                    }
                } else if let Some(stop) = &self.stop_at_chunk {
                    stop.request();
                }
            }
            5 => {
                assert_eq!(q[1], 1);
                empty(&q[3..]);
                self.data(q[2]);
                self.chunk.clear();
                self.file = None;
            }
            _ => panic!("unverified controller command"),
        }
        vec![reply]
    }
}

fn fixture(product: u16) -> (Arc<ScufFamily>, Plug<Configurable>, Arc<dyn MeterDevice>) {
    let world = Arc::new(World::new());
    let paired = match product {
        0x434E => Some(0x434D),
        0x3A08 => Some(0x3A05),
        _ => None,
    };
    let plug = world.plug(port(product), Configurable::new(paired));
    let family = Arc::new(ScufFamily::new(world));
    let id = family.find().unwrap().remove(0).id;
    let meter = family.open_prototype(&id, &Options::new(), &soon()).unwrap().unwrap();
    plug.clear();
    (family, plug, meter)
}

fn consent(meter: &Arc<dyn MeterDevice>) -> OptionValue {
    let option = meter.options().remove(0);
    assert_eq!(option.id, "scuf.control");
    let OptionKind::Choice(list) = option.kind else { panic!() };
    OptionValue::Choice(list[1].id.clone())
}

fn allow(meter: &Arc<dyn MeterDevice>) {
    meter.set_option("scuf.control", &consent(meter), &soon()).unwrap();
}

fn writes(plug: &Plug<Configurable>) -> Vec<Vec<u8>> {
    plug.reports().into_iter().filter(|r| matches!(r[2], 1 | 6 | 7)).collect()
}

#[test]
fn controller_consent_is_live_not_a_saved_choice_and_cannot_follow_a_replug() {
    let (family, plug, meter) = fixture(0x434D);
    let yes = consent(&meter);
    let saved = Options::from([("scuf.control".into(), yes.clone()), ("vibration.left".into(), OptionValue::Number(12))]);
    assert!(family.keys().find().unwrap().is_empty());
    assert!(meter.set_option("vibration.left", &OptionValue::Number(12), &soon()).is_err());
    let old = family.open_prototype(&meter.identity().id, &saved, &soon()).unwrap().unwrap();
    assert_eq!(old.options().len(), 1);
    assert!(plug.reports().is_empty());
    meter.close();
    let fresh = family.open_prototype(&meter.identity().id, &saved, &soon()).unwrap().unwrap();
    assert_eq!(fresh.options().len(), 1);
    assert!(fresh.set_option("scuf.control", &yes, &soon()).is_err());
    assert_eq!(plug.reports().len(), 2);
    allow(&fresh);
    assert!(writes(&plug).is_empty());
    let accepted = consent(&fresh);
    fresh.set_option("scuf.control", &OptionValue::Choice("monitor".into()), &soon()).unwrap();
    assert_eq!(fresh.options().len(), 1);
    assert!(fresh.set_option("scuf.control", &accepted, &soon()).is_err());
    assert!(writes(&plug).is_empty());
}

#[test]
fn both_generations_and_receivers_adjust_only_the_chosen_axis_or_motor() {
    for pid in SCUF_PRODUCTS {
        let (_, plug, meter) = fixture(pid);
        allow(&meter);
        let options = meter.options();
        assert_eq!(options.len(), 28);
        assert!(writes(&plug).is_empty());
        let mut ids = BTreeSet::new();
        for option in &options {
            assert!(ids.insert(option.id.clone()));
            assert!(option.kind.fits(&option.value));
            assert!(option.kind.fits(&option.usual));
            assert!(!option.reopens);
            assert!(option.is_kept || matches!(option.id.as_str(), "scuf.control" | "light.color"));
            assert_eq!(meter.set_option(&option.id, &OptionValue::Switch(false), &soon()).unwrap_err().fault, Fault::NotAllowed);
        }
        plug.clear();
        for (axis, init, inner, outer) in [
            ("stick.left", 0x80, 0x7c, 0xdd),
            ("stick.right", 0x81, 0x7d, 0xde),
            ("trigger.left", 0x7e, 0x7a, 0xdb),
            ("trigger.right", 0x7f, 0x7b, 0xdc),
        ] {
            for (field, address, value) in [("inner", inner, 0), ("outer", outer, 15)] {
                let id = format!("{axis}.deadzone.{field}");
                for bad in [-1, 16, i32::MAX] {
                    assert_eq!(meter.set_option(&id, &OptionValue::Number(bad), &soon()).unwrap_err().fault, Fault::NotAllowed);
                }
                for _ in 0..2 {
                    meter.set_option(&id, &OptionValue::Number(value), &soon()).unwrap();
                }
                let data = writes(&plug);
                assert_eq!(data.len(), 2);
                assert_eq!(data[0][2..6], [1, init, 0, 0]);
                assert_eq!(data[1][2..6], [1, address, 0, value as u8]);
                plug.clear();
            }
        }
        for (side, reg, value) in [("left", 0x84, 100), ("right", 0x85, 0)] {
            let id = format!("vibration.{side}");
            meter.set_option(&id, &OptionValue::Number(value), &soon()).unwrap();
            assert_eq!(writes(&plug).len(), 1);
            assert_eq!(writes(&plug)[0][2..6], [1, reg, 0, value as u8]);
            assert!(meter.set_option(&id, &OptionValue::Number(101), &soon()).is_err());
            plug.clear();
        }
        assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    }
}

#[test]
fn mode_padding_and_file_metadata_do_not_change_onboard_interlocks() {
    let (family, plug, meter) = fixture(0x434D);
    plug.firmware.lock().unwrap().metadata = true;
    allow(&meter);
    assert_eq!(meter.options().len(), 28);
    meter.set_option("stick.left.response.20", &OptionValue::Number(21), &soon()).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().curves[8], 21);
    assert_eq!(family.keys().find().unwrap().len(), 1);
    let (family, plug, meter) = fixture(0x434D);
    plug.firmware.lock().unwrap().strict_onboard = true;
    assert!(meter.set_option("scuf.control", &consent(&meter), &soon()).is_err());
    assert!(meter.options().is_empty());
    assert!(family.keys().find().unwrap().is_empty());
    assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    assert!(writes(&plug).is_empty());
}

#[test]
fn a_failed_paddle_handback_is_retried_by_the_meter_or_next_listener() {
    for by_meter in [false, true] {
        let (family, plug, meter) = fixture(0x434E);
        allow(&meter);
        let keys = family.keys();
        let open = || keys.open(&meter.identity().id, &Options::new(), &soon()).unwrap().unwrap();
        let device = open();
        device.take_keys(&BTreeSet::from(["p1".into(), "g2".into()]), &soon()).unwrap();
        plug.firmware.lock().unwrap().silent = true;
        assert!(device.take_keys(&BTreeSet::new(), &soon()).is_err());
        device.close();
        assert_eq!(plug.firmware.lock().unwrap().buttons[18], 0);
        plug.firmware.lock().unwrap().silent = false;
        if by_meter {
            meter.read(&soon()).unwrap();
        } else {
            open().close();
        }
        assert_eq!(plug.firmware.lock().unwrap().buttons, [1; 32]);
    }
}
