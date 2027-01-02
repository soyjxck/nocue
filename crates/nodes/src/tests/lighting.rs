// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_hid::SharedMutex;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{Family, Fault, LedShape},
    limit::{Limit, Stop},
    option::{OptionKind, OptionValue, Options},
};

#[test]
fn all_standalone_models_are_silent_until_configured() {
    for (pid, ports) in [(0x0c0b, 2), (0x0c1a, 1), (0x0c1e, 1), (0x0c23, 2), (0x1d04, 2)] {
        let rig = Rig::new(pid);
        let found = rig.nodes.find().unwrap();
        assert_eq!(found.len(), 1);
        assert!(!found[0].is_tested);
        assert!(rig.commanders.find().unwrap().is_empty());
        assert!(rig.hid.handles.lock().unwrap().is_empty());
        let lamp = rig.lamp(&Options::new());
        assert_eq!(lamp.identity().id, found[0].id);
        assert!(!lamp.identity().is_tested);
        assert!(lamp.zones().is_empty());
        assert_eq!(lamp.led_count(), 0);
        assert_eq!(lamp.options().len(), ports * 2);
        for o in lamp.options() {
            assert!(o.reopens && !o.is_kept && o.kind.fits(&o.value) && o.value == o.usual);
            assert_eq!(lamp.set_option(&o.id, &o.value, &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        lamp.show(&[], &limit()).unwrap();
        assert_eq!(lamp.show(&[Rgb::BLACK], &limit()).unwrap_err().fault, Fault::NotAllowed);
        lamp.release(&limit()).unwrap();
        drop(lamp);
        assert!(rig.first().sent().is_empty());
        assert!(rig.first().closed.load(Ordering::Acquire));
    }
}

#[test]
fn stock_spec_omega_sends_the_front_strip_and_two_hd_fans_to_separate_ports() {
    let rig = Rig::new(0x1d04);
    let mut cfg = options(1, "spec-omega", 1);
    cfg.extend(options(2, "hd", 2));
    let lamp = rig.lamp(&cfg);
    assert_eq!(lamp.led_count(), 54);
    assert!(lamp.zones().iter().map(|z| (z.id.as_str(), z.offset, z.count, z.shape)).eq([
        ("port1.1", 0, 30, LedShape::Strip),
        ("port2.1", 30, 12, LedShape::Ring),
        ("port2.2", 42, 12, LedShape::Ring),
    ]));
    let front = lamp.options().into_iter().find(|o| o.id == "port1.kind").unwrap();
    let OptionKind::Choice(choices) = front.kind else { panic!() };
    assert_eq!(choices[1].id, "spec-omega");
    let mut frame = [Rgb::BLACK; 54];
    frame[..30].fill(Rgb::WHITE);
    lamp.show(&frame, &limit()).unwrap();
    let packets = rig.first().sent();
    assert_eq!(packets[1], [vec![0x32, 0, 0, 30, 0], vec![255; 30]].concat());
    assert_eq!(packets[6], [vec![0x32, 1, 0, 24, 0], vec![0; 24]].concat());
    lamp.release(&limit()).unwrap();
    assert_eq!(*rig.hid.controller.software.lock().unwrap(), [false; 2]);
    assert_eq!(Rig::new(0x0c0b).lamp(&cfg).led_count(), 24);
}

#[test]
fn obsidian_logo_and_panel_precede_the_accessory_chain_on_either_port() {
    for port in [1, 2] {
        let rig = Rig::new(0x1d00);
        let mut cfg = options(port, "strip", 1);
        cfg.extend(options(3 - port, "hd", 1));
        let value = OptionValue::Choice(format!("port{port}"));
        cfg.insert("case.port".into(), value.clone());
        let dev = rig.cooler(&cfg);
        let case = dev.options().into_iter().find(|o| o.id == "case.port").unwrap();
        assert!(case.kind.fits(&case.usual) && case.reopens && !case.is_kept);
        assert_eq!(case.value, value);
        let lamp = dev.clone().lights().unwrap();
        assert_eq!(lamp.led_count(), 44);
        let start = if port == 1 { 0 } else { 12 };
        let id = format!("port{port}.1");
        assert!(lamp.zones().iter().skip(usize::from(port - 1)).take(3).map(|z| (z.id.as_str(), z.offset, z.count, z.shape)).eq([
            ("case.logo", start, 4, LedShape::Dot),
            ("case.panel", start + 4, 18, LedShape::Strip),
            (id.as_str(), start + 22, 10, LedShape::Strip),
        ]));
        rig.first().clear();
        let mut frame = [Rgb::BLACK; 44];
        frame[start..start + 4].fill(Rgb::new(1, 0, 0));
        frame[start + 4..start + 22].fill(Rgb::new(2, 0, 0));
        frame[start + 22..start + 32].fill(Rgb::new(3, 0, 0));
        lamp.show(&frame, &limit()).unwrap();
        let red = [vec![0x32, port - 1, 0, 32, 0], vec![1; 4], vec![2; 18], vec![3; 10]].concat();
        assert!(rig.first().sent().contains(&red));
        assert!(dev.read(&limit()).unwrap().probe.is_some());
        dev.set_mode(nocue_core::device::DeviceMode::Onboard, &limit()).unwrap();
        assert_eq!(*rig.hid.controller.software.lock().unwrap(), [false; 2]);
    }
}

#[test]
fn obsidian_panel_reserves_its_own_port_budget_and_never_affects_other_models() {
    let mut cfg = options(1, "ql", 6);
    cfg.extend(options(2, "ql", 6));
    cfg.insert("case.port".into(), OptionValue::Choice("port1".into()));
    let dev = Rig::new(0x1d00).cooler(&cfg);
    let count = dev.options().into_iter().find(|o| o.id == "port1.count").unwrap();
    assert!(matches!(count.kind, OptionKind::Number { max: 5, .. }));
    assert_eq!(count.value, OptionValue::Number(0));
    assert_eq!(dev.lights().unwrap().led_count(), 22 + 204);
    let plain = Rig::new(0x0c10).cooler(&cfg);
    assert!(!plain.options().iter().any(|o| o.id == "case.port"));
    assert_eq!(plain.lights().unwrap().led_count(), 408);
    for invalid in [OptionValue::Choice("none".into()), OptionValue::Choice("port3".into()), OptionValue::Number(1)] {
        cfg.insert("case.port".into(), invalid);
        assert_eq!(Rig::new(0x1d00).cooler(&cfg).lights().unwrap().led_count(), 408);
    }
}

#[test]
fn one_zone_per_piece_and_every_piece_has_the_right_size() {
    for (kind, leds) in [
        ("hd", 12),
        ("ll", 16),
        ("ml", 4),
        ("ql", 34),
        ("8led", 8),
        ("sp", 1),
        ("strip", 10),
        ("ls350", 40),
        ("ls430", 49),
        ("ls100-250", 15),
        ("ls100-350", 21),
        ("ls100-450", 27),
        ("ls100-1400", 84),
        ("lt100", 27),
        ("lc100", 9),
        ("xd3", 16),
        ("xd5", 10),
        ("xd7", 36),
        ("xc7", 16),
        ("xc5", 8),
        ("gpu", 16),
        ("spec-omega", 30),
    ] {
        let rig = Rig::new(0x1d04);
        let lamp = rig.lamp(&options(2, kind, 1));
        assert_eq!(lamp.led_count(), leds, "{kind}");
        assert_eq!(lamp.zones().len(), 1);
        assert_eq!(lamp.zones()[0].id, "port2.1");
        assert_eq!(lamp.zones()[0].offset, 0);
    }
}

#[test]
fn kinds_and_numbers_are_checked_at_every_open() {
    for pid in [0x0c0b, 0x0c1a, 0x0c1e, 0x0c23, 0x1d04] {
        let rig = Rig::new(pid);
        let base = rig.lamp(&Options::new());
        for o in base.options().into_iter().step_by(2) {
            let OptionKind::Choice(choices) = o.kind else { panic!() };
            let port = if o.id == "port1.kind" { 1 } else { 2 };
            for choice in choices.into_iter().skip(1) {
                let mut cfg = options(port, &choice.id, 1);
                let lamp = rig.lamp(&cfg);
                let count = lamp.options().into_iter().find(|o| o.id == format!("port{port}.count")).unwrap();
                let OptionKind::Number { min: 0, max, step: 1, .. } = count.kind else { panic!() };
                assert_eq!(lamp.zones().len(), 1);
                for number in [0, -1, max + 1, i32::MIN, i32::MAX] {
                    cfg.insert(count.id.clone(), OptionValue::Number(number));
                    assert_eq!(rig.lamp(&cfg).led_count(), 0);
                }
                cfg.insert(count.id.clone(), OptionValue::Number(max));
                assert_eq!(rig.lamp(&cfg).zones().len(), max as usize);
                cfg.insert(o.id.clone(), OptionValue::Choice("unknown".into()));
                assert_eq!(rig.lamp(&cfg).led_count(), 0);
                cfg.insert(o.id.clone(), OptionValue::Number(123));
                assert_eq!(rig.lamp(&cfg).led_count(), 0);
            }
        }
        assert!(rig.hid.handles.lock().unwrap().iter().all(|h| h.sent().is_empty()));
    }
}

#[test]
fn physical_constraints_and_the_smaller_node_pro_budget() {
    for (pid, port, kind, num) in
        [(0x0c1a, 2, "hd", 1), (0x0c1a, 1, "strip", 1), (0x0c23, 1, "ql", 1), (0x0c1e, 1, "ll", 1), (0x0c23, 1, "lt100", 5)]
    {
        assert_eq!(Rig::new(pid).lamp(&options(port, kind, num)).led_count(), 0);
    }
    let mut cfg = options(1, "ql", 6);
    cfg.extend(options(2, "ql", 6));
    let lamp = Rig::new(0x0c0b).lamp(&cfg);
    assert_eq!(lamp.led_count(), 204);
    assert_eq!(lamp.zones().len(), 6);
    let hub = Rig::new(0x0c10).cooler(&cfg).lights().unwrap();
    assert_eq!(hub.led_count(), 408);
    assert_eq!(hub.zones().len(), 12);
    assert_eq!(hub.zones()[6].offset, 204);
}

#[test]
fn bootloader_other_interfaces_and_incorrect_report_sizes_never_receive_output() {
    let rig = Rig::new(0x0c0c);
    let mut infos = rig.hid.infos.lock().unwrap();
    let mut bad = infos[0].clone();
    bad.product_id = 0x0c0b;
    bad.usage_page = 1;
    infos.push(bad.clone());
    bad.usage_page = 0xffc0;
    bad.interface = Some(1);
    infos.push(bad.clone());
    bad.interface = Some(0);
    bad.vendor_id = 1;
    infos.push(bad);
    drop(infos);
    assert!(rig.nodes.find().unwrap().is_empty());
    assert!(rig.commanders.find().unwrap().is_empty());
    for (input, output) in [(0, 0), (16, 65), (17, 64), (18, 65), (17, usize::MAX)] {
        let rig = Rig::new(0x0c1a);
        let mut infos = rig.hid.infos.lock().unwrap();
        infos[0].input_len = input;
        infos[0].output_len = output;
        drop(infos);
        assert!(rig.nodes.open("lighting-node:abc", &options(1, "ll", 1), &limit()).is_err());
        assert!(rig.hid.handles.lock().unwrap().is_empty());
    }
}

#[test]
fn serialless_nodes_keep_their_configuration_when_enumeration_reverses() {
    let rig = Rig::new(0x0c0b);
    let mut infos = rig.hid.infos.lock().unwrap();
    infos[0].serial = None;
    let mut second = infos[0].clone();
    second.path = r"another\private/path".into();
    infos.push(second);
    drop(infos);
    let found = rig.nodes.find().unwrap();
    assert_eq!(found.len(), 2);
    rig.hid.infos.lock().unwrap().reverse();
    assert_eq!(rig.nodes.find().unwrap(), found);
    for item in found {
        assert!(!item.id.contains(['/', '\\']) && !item.id.contains("private"));
        let lamp = rig.nodes.open(&item.id, &Options::new(), &limit()).unwrap().unwrap();
        assert_eq!(lamp.identity().id, item.id);
    }
}

#[test]
fn exact_rgb_planes_across_fifty_pixels_and_two_ports() {
    let rig = Rig::new(0x0c0b);
    let mut cfg = options(1, "ql", 2);
    cfg.extend(options(2, "strip", 1));
    let lamp = rig.lamp(&cfg);
    assert!(lamp.zones().iter().map(|z| (z.offset, z.count, z.shape)).eq([
        (0, 34, LedShape::Ring),
        (34, 34, LedShape::Ring),
        (68, 10, LedShape::Strip)
    ]));
    assert!(rig.first().sent().is_empty());
    let frame: Vec<_> = (0..78).map(|i| Rgb::new(i, 100 + i, 255 - i)).collect();
    lamp.show(&frame, &limit()).unwrap();
    let mut expected = Vec::new();
    for (port, start, n) in [(0, 0, 68), (1, 68, 10)] {
        expected.push(vec![0x38, port, 2]);
        for offset in (0..n).step_by(50) {
            let size = (n - offset).min(50);
            for plane in 0..3 {
                let mut packet = vec![0x32, port, offset, size, plane];
                packet.extend((start + offset..start + offset + size).map(|i| [i, 100 + i, 255 - i][plane as usize]));
                expected.push(packet);
            }
        }
        expected.push(vec![0x33, 0xff]);
    }
    assert_eq!(rig.first().sent(), expected);
    lamp.release(&limit()).unwrap();
    lamp.release(&limit()).unwrap();
    expected.extend([vec![0x38, 0, 1], vec![0x38, 1, 1]]);
    assert_eq!(rig.first().sent(), expected);
    assert_eq!(*rig.hid.controller.software.lock().unwrap(), [false, false]);
}

#[test]
fn full_sized_last_chunk_and_port_two_alone() {
    let rig = Rig::new(0x0c0b);
    let lamp = rig.lamp(&options(2, "strip", 5));
    lamp.show(&[Rgb::WHITE; 50], &limit()).unwrap();
    assert_eq!(rig.first().commands(), [0x38, 0x32, 0x32, 0x32, 0x33]);
    assert_eq!(&rig.first().sent()[2][..5], &[0x32, 1, 0, 50, 1]);
    lamp.release(&limit()).unwrap();
    assert_eq!(rig.first().sent().last().unwrap(), &[0x38, 1, 1]);
}

#[test]
fn stop_in_every_packet_then_hand_back_and_restart_at_zero() {
    for at in 1..=8 {
        let rig = Rig::new(0x0c1a);
        let lamp = rig.lamp(&options(1, "ql", 2));
        let wire = rig.first();
        let stop = Stop::new();
        let bounded = Limit::new(std::time::Duration::from_secs(1), &stop);
        wire.intercept(move |h, _, _| {
            if h.sent().len() == at {
                stop.request();
            }
        });
        let frame = [Rgb::WHITE; 68];
        assert_eq!(lamp.show(&frame, &bounded).unwrap_err().fault, Fault::Stopped);
        assert_eq!(wire.sent().len(), at);
        lamp.release(&limit()).unwrap();
        assert_eq!(wire.sent().last().unwrap(), &[0x38, 0, 1]);
        wire.clear();
        lamp.show(&frame, &limit()).unwrap();
        assert_eq!(&wire.sent()[1][..5], &[0x32, 0, 0, 50, 0]);
    }
}

#[test]
fn failed_or_unacknowledged_mode_and_partial_frames_are_released() {
    for at in 1..=5 {
        for fault in 0..5 {
            let rig = Rig::new(0x0c23);
            let lamp = rig.lamp(&options(1, "lt100", 1));
            let wire = rig.first();
            wire.intercept(move |h, _, r| {
                if h.sent().len() == at {
                    match fault {
                        0 => r.clear(),
                        1 => r.truncate(16),
                        2 => r[0] = 2,
                        3 => r[1] = 0x10,
                        _ => r[2] = 17,
                    }
                }
            });
            assert!(lamp.show(&[Rgb::WHITE; 27], &limit()).is_err());
            assert_eq!(wire.sent().len(), at);
            lamp.release(&limit()).unwrap();
            assert_eq!(wire.sent().last().unwrap(), &[0x38, 0, 1]);
        }
    }
}

#[test]
fn a_frame_can_use_the_gap_between_sampling_questions_but_release_waits() {
    use crate::{layout::Layout, lights::Node, models::product, protocol::Wire};
    use nocue_core::{
        device::{DeviceIdentity, LightingDevice},
        hid::HidSystem,
    };
    use std::sync::Arc;

    let rig = Rig::new(0x0c10);
    let info = rig.hid.infos.lock().unwrap()[0].clone();
    let wire = Wire::new(rig.hid.open(&info).unwrap(), Arc::new(SharedMutex::new(&rig.name))).unwrap();
    let layout = Layout::new(product(&info).unwrap(), &options(1, "ll", 1));
    let identity = DeviceIdentity { id: "test".into(), name: "Commander PRO".into(), firmware: None, is_tested: false };
    let node = Node::new(wire, identity, layout, None);
    let sample = node.sampling(&limit()).unwrap();
    node.show(&[Rgb::WHITE; 16], &limit()).unwrap();
    assert_eq!(rig.first().commands(), [0x38, 0x32, 0x32, 0x32, 0x33]);
    assert_eq!(node.release(&Limit::time_only(Duration::from_millis(10))).unwrap_err().fault, Fault::Timeout);
    drop(sample);
    node.release(&limit()).unwrap();
    assert_eq!(rig.first().sent().last().unwrap(), &[0x38, 0, 1]);
}

#[test]
fn a_frame_dropped_before_the_first_packet_leaves_other_programs_alone() {
    let rig = Rig::new(0x0c0b);
    let lamp = rig.lamp(&options(1, "ll", 1));
    let mutex = SharedMutex::new(&rig.name);
    let held = mutex.acquire(Duration::from_secs(1), &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    let writer = lamp.clone();
    thread::spawn(move || writer.show(&[Rgb::WHITE; 16], &limit())).join().unwrap().unwrap();
    drop(held);
    lamp.release(&limit()).unwrap();
    assert!(rig.first().sent().is_empty());
}

#[test]
fn a_duplicate_release_reply_is_not_a_confirmation_and_can_be_retried() {
    let rig = Rig::new(0x0c0b);
    let lamp = rig.lamp(&options(2, "strip", 1));
    lamp.show(&[Rgb::WHITE; 10], &limit()).unwrap();
    let wire = rig.first();
    wire.clear();
    wire.intercept(|h, _, r| {
        if h.sent().len() == 1 {
            h.queue(r.clone())
        }
    });
    assert_eq!(lamp.release(&limit()).unwrap_err().fault, Fault::BadReply);
    lamp.release(&limit()).unwrap();
    lamp.release(&limit()).unwrap();
    assert_eq!(wire.sent(), [vec![0x38, 1, 1], vec![0x38, 1, 1]]);
}

#[test]
fn unplug_during_any_part_of_a_frame_is_final() {
    for at in 1..=5 {
        let rig = Rig::new(0x0c1e);
        let lamp = rig.lamp(&options(1, "ls100-250", 1));
        let wire = rig.first();
        wire.intercept(move |h, _, _| {
            if h.sent().len() == at {
                h.unplugged.store(true, Ordering::Release);
            }
        });
        assert!(lamp.show(&[Rgb::BLACK; 15], &limit()).unwrap_err().is_lost());
        wire.unplugged.store(false, Ordering::Release);
        assert!(lamp.release(&limit()).unwrap_err().is_lost());
        assert_eq!(wire.sent().len(), at);
    }
}

#[test]
fn invalid_serial_uses_the_port() {
    let rig = Rig::new(0x0c0b);
    let id = |serial| {
        rig.hid.infos.lock().unwrap()[0].serial = serial;
        rig.nodes.find().unwrap().remove(0).id
    };
    assert_eq!(id(Some("A\u{85}B".into())), id(None));
}
