// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::{Arc, atomic::Ordering};

use super::fake::*;
use nocue_core::device::{ChannelKind, DeviceIdentity, DeviceMode, Duties, Fault};

#[test]
fn captured_controller_firmware_ports_led_status_and_temperatures() {
    let rig = Rig::new();
    let info = rig.controller.info.clone();
    let mut extras = rig.hid.extras.lock().unwrap();
    extras.extend([
        nocue_core::hid::HidInfo { interface: Some(1), ..info.clone() },
        nocue_core::hid::HidInfo { usage: 2, ..info.clone() },
        nocue_core::hid::HidInfo { usage_page: 0xff43, ..info.clone() },
        nocue_core::hid::HidInfo { product_id: 0x0c39, ..info },
    ]);
    drop(extras);
    let dev = rig.connect();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    assert_eq!(
        dev.identity(),
        &DeviceIdentity {
            id: "commander-core:ABC123".into(),
            name: "H150i ELITE LCD XT".into(),
            firmware: Some("2.0.19".into()),
            is_tested: true
        }
    );
    assert_eq!(dev.channels().len(), 7);
    assert_eq!(dev.channels()[0].kind, ChannelKind::Pump);
    assert!(dev.channels()[1..].iter().all(|c| c.kind == ChannelKind::Fan));
    let lights = dev.clone().lights().unwrap();
    assert_eq!(lights.led_count(), 72);
    assert!(lights.zones().iter().map(|z| z.id.as_str()).eq(["pump", "fan1", "fan2", "fan3", "fan4", "fan5", "fan6"]));
    assert!(lights.zones().iter().map(|z| z.offset).eq([0, 24, 32, 40, 48, 56, 64]));
    assert!(lights.zones().iter().map(|z| z.count).eq([24, 8, 8, 8, 8, 8, 8]));
    assert_eq!(rig.hid.opened().len(), 1);
    assert_eq!(lights.identity(), dev.identity());
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(sample.coolant, Some(49.3));
    assert_eq!(sample.probe, Some(33.9));
    assert!(sample.channels.iter().map(|c| c.rpm).eq([2610, 1992, 2003, 1997, 2003, 1961, 1989].map(Some)));
    assert!(sample.channels.iter().map(|c| c.duty).eq([100, 93, 93, 93, 93, 93, 93].map(Some)));
}

fn model(version: u8, length: u16, screen: u16, expected: &str) {
    let rig = Rig::new();
    if screen != 0 {
        let mut lcd = rig.controller.info.clone();
        lcd.product_id = screen;
        rig.hid.extras.lock().unwrap().push(lcd);
    }
    rig.controller.edit("prop_57", |p| p[3] = version);
    rig.controller.edit("prop_58", |p| p[3..5].copy_from_slice(&length.to_le_bytes()));
    assert_eq!(rig.connect().identity().name, expected);
}
cases!(model;
    screen_0c33(6,360,0x0c33,"H150i ELITE LCD XT"),
    no_screen(6,360,0,"H150i ELITE CAPELLIX XT"),
    pump_one(1,280,0,"H115i ELITE CAPELLIX"),
    pump_two(2,240,0,"H100i ELITE CAPELLIX"),
    pump_three(3,420,0x0c39,"H170i ELITE LCD"),
    pump_five(5,280,0x0c39,"H115i ELITE LCD XT"),
    unknown_model(9,360,0x0c39,"Unknown AIO"),
);

#[test]
fn skips_input_only_unknown_products_and_other_vendors() {
    let rig = Rig::new();
    rig.hid.controllers.lock().unwrap().clear();
    let mut extra = rig.hid.extras.lock().unwrap();
    let info = rig.controller.info.clone();
    for (interface, vendor_id, product_id) in
        [(Some(1), 0x1b1c, 0x0c32), (Some(0), 0x1b1c, 0x0c2a), (Some(0), 0x1234, 0x0c32), (None, 0x1b1c, 0x0c32)]
    {
        extra.push(nocue_core::hid::HidInfo { interface, vendor_id, product_id, ..info.clone() });
    }
    drop(extra);
    assert!(rig.open(&limit()).unwrap().is_none());
    assert!(rig.hid.opened().is_empty());
}

#[test]
fn inaccessible_collection_does_not_hide_an_examined_cooler() {
    let rig = Rig::new();
    rig.hid.extras.lock().unwrap().push(nocue_core::hid::HidInfo {
        path: "inaccessible".into(),
        input_len: 0,
        output_len: 0,
        usage_page: 0,
        usage: 0,
        serial: None,
        ..rig.controller.info.clone()
    });
    let dev = rig.connect();
    assert_eq!(dev.identity().id, "commander-core:ABC123");
    assert_eq!(rig.hid.opened().len(), 1);
}

#[test]
fn first_duty_is_full_before_identification_or_lighting() {
    let rig = Rig::new();
    rig.controller.edit("duty.read", |p| {
        for i in 0..7 {
            p[8 + 4 * i] = 0;
        }
    });
    let dev = rig.connect();
    let sent = rig.hid.first().sent();
    // Nobody takes a cooler that does not answer.
    assert!(sent[..11].iter().map(|p| p[2]).eq([2, 1, 2, 2, 5, 13, 8, 5, 5, 13, 6]));
    for question in [0, 2, 3] {
        assert_eq!(&sent[question][..4], [0, 8, 2, 3]);
    }
    assert_eq!(sent[5][4], 0x1a);
    assert_eq!(sent[9][4], 0x18);
    assert_eq!(sent[10][10], 7);
    assert_eq!(&sent[12][..4], [0, 8, 2, 0x13]);
    assert!(sent[12..].iter().any(|p| p[2] == 13 && p[4] == 0x20));
    assert!(dev.read(&limit()).unwrap().channels.iter().all(|c| c.duty == Some(100)));
}

#[test]
fn sorted_write_matches_capture_and_duties_survive_mode_changes() {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    let sent = wire.sent();
    assert_eq!(sent.len(), 4);
    assert_eq!(&sent[0][..6], [0, 8, 5, 1, 1, 0x18]);
    assert_eq!(&sent[1][..5], [0, 8, 0x0d, 1, 0x18]);
    let mut expected = hex("000806011F0000000700070000640001005D0002005D0003005D0004005D0005005D0006005D00");
    expected.resize(65, 0);
    assert_eq!(sent[2], expected);
    assert_eq!(sent[0], sent[3]);
    dev.set_duties(&duties(50, 0), &limit()).unwrap();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    assert!(dev.read(&limit()).unwrap_err().message.contains("03"));
    assert!(dev.set_duties(&duties(100, 60), &limit()).is_err());
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    let readings = dev.read(&limit()).unwrap();
    assert_eq!(readings.channels[0].duty, Some(50));
    assert!(readings.channels[1..].iter().all(|c| c.duty == Some(0)));
    dev.close();
    assert_eq!(rig.controller.mode(), 2);
    assert!(wire.closed.load(Ordering::SeqCst));
}

fn forbidden(index: u8, value: u8) {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    let mut values = duties(100, 93);
    values.insert(index, value);
    assert_eq!(dev.set_duties(&values, &limit()).unwrap_err().fault, Fault::NotAllowed);
    values.remove(&index);
    assert_eq!(dev.set_duties(&values, &limit()).unwrap_err().fault, Fault::NotAllowed);
    values.insert(7, 55);
    assert_eq!(dev.set_duties(&values, &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert!(wire.sent().is_empty());
}
cases!(forbidden;
    pump_below_floor(0,49), pump_off(0,0), pump_above_100(0,101), fan_above_100(6,101), wrapped_negative_fan(1,255),
);

#[test]
fn sparse_ports_and_tach_changes_keep_physical_indices() {
    let rig = Rig::new();
    rig.controller.edit("connected.read", |p| p[6..13].copy_from_slice(&[7, 0, 2, 0, 0, 0, 7]));
    rig.controller.edit("leds.read", |p| p[10] = 0);
    let dev = rig.connect();
    assert!(dev.channels().iter().map(|c| c.index).eq([0, 2, 6]));
    let lights = dev.clone().lights().unwrap();
    assert_eq!(lights.zones()[1].id, "fan2");
    assert_eq!(lights.zones()[1].offset, 24);
    let wire = rig.hid.first();
    let first = &wire.sent()[10];
    assert_eq!(&first[10..23], hex("03000064000200640006006400"));
    wire.clear();
    dev.set_duties(&Duties::from([(6, 15), (0, 95), (2, 0)]), &limit()).unwrap();
    assert_eq!(&wire.sent()[2][10..23], hex("0300005F000200000006000F00"));
    let readings = dev.read(&limit()).unwrap();
    assert!(readings.channels.iter().map(|c| c.duty).eq([95, 0, 15].map(Some)));
    assert_eq!(readings.channels[1].rpm, None);
    rig.controller.edit("connected.read", |p| p[8] = 7);
    assert_eq!(dev.read(&limit()).unwrap().channels[1].rpm, Some(2003));
    rig.controller.edit("connected.read", |p| p[8] = 2);
    assert_eq!(dev.read(&limit()).unwrap().channels[1].rpm, None);
}

#[test]
fn stopped_pump_is_zero_missing_signal_is_none() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.edit("speeds.read", |p| p[6..8].fill(0));
    assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, Some(0));
    rig.controller.edit("connected.read", |p| p[6] = 2);
    assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, None);
}

fn coolant(tenths: i16, expected: Option<f64>) {
    let rig = Rig::new();
    rig.controller.temp(tenths);
    assert_eq!(rig.connect().read(&limit()).unwrap().coolant, expected);
}
cases!(coolant;
    negative(-100,None), zero(0,None), below_min(9,None), min(10,Some(1.0)), max(990,Some(99.0)), above_max(991,None),
    extreme(i16::MAX,None),
);

#[test]
fn independent_implausible_values_are_missing() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.edit("temps.read", |p| {
        p[6] = 1;
        p[11] = 0x7f;
    });
    rig.controller.edit("speeds.read", |p| p[7] = 0xff);
    rig.controller.edit("duty.read", |p| p[12] = 101);
    let v = dev.read(&limit()).unwrap();
    assert_eq!((v.coolant, v.probe, v.channels[0].rpm, v.channels[1].duty), (None, None, None, None));
    assert_eq!(v.channels[2].duty, Some(100));
}

fn corrupt(packet: &str, offset: usize, value: u8) {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.edit(packet, |p| p[offset] = value);
    let read = dev.read(&limit()).unwrap();
    let good_temps = packet != "temps.read";
    let good_speed = !matches!(packet, "speeds.read" | "connected.read");
    let good_duty = packet != "duty.read";
    assert_eq!(read.coolant, good_temps.then_some(49.3));
    assert_eq!(read.probe, good_temps.then_some(33.9));
    assert_eq!(read.channels[0].rpm, good_speed.then_some(2610));
    assert!(read.channels.iter().all(|c| c.duty == good_duty.then_some(100)));
}
cases!(corrupt;
    wrong_speed_type("speeds.read",3,7), short_map("connected.read",5,6), short_speed_count("speeds.read",5,6),
    wrong_duty_type("duty.read",4,1), too_many_duties("duty.read",5,8), bad_duty_index("duty.read",6,7),
    duplicate_duty("duty.read",10,0), wrong_duty_mode("duty.read",11,2), wrong_duty_padding("duty.read",13,1),
    missing_temperatures("temps.read",5,0), extra_temperatures("temps.read",5,3),
);

#[test]
fn controller_without_leds_has_no_light_device() {
    let rig = Rig::new();
    rig.controller.edit("leds.read", |p| p[6..].fill(0));
    let dev = rig.connect();
    assert!(Arc::clone(&dev).lights().is_none());
    assert!(dev.read(&limit()).is_ok());
}
