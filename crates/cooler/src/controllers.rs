// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    CommanderCores,
    model::{self, BOARDS},
};
use nocue_core::{
    color::Rgb,
    device::{ChannelKind, CoolerRescue, DeviceMode, Duties, Family, Fault, Which},
    limit::Limit,
    option::{OptionValue, Options},
};
use nocue_fakes::{Bragi, Fault as Trouble, Format, Plug, World, info};
use std::{sync::Arc, time::Duration};

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}
fn rig(pid: u16) -> (CommanderCores, Plug<Bragi>, String) {
    let board = BOARDS.iter().find(|b| b.pid == pid).unwrap();
    let world = Arc::new(World::new());
    let mut sim = Bragi::new(Format::V1, board.size);
    let t = sim.main();
    t.allow_external_ports = !board.has_coolant();
    let n = board.ports as u8;
    let led_ports = if pid == 0x0c56 { 2 } else { 7 };
    t.properties.insert(0x57, vec![6]);
    t.properties.insert(0x58, 360u16.to_le_bytes().to_vec());
    t.files.insert(0x1a, [vec![9, 0, n], vec![board.spinning; board.ports]].concat());
    t.files.insert(0x17, [vec![6, 0, n], [0x34, 0x08].repeat(board.ports)].concat());
    t.files.insert(0x21, vec![16, 0, 2, 0, 250, 0, 0, 45, 1]);
    t.files.insert(0x20, [vec![15, 0, led_ports], [2, 0, 8, 0].repeat(usize::from(led_ports))].concat());
    t.files.insert(0x1d, [vec![12, 0, led_ports], [8, 0].repeat(usize::from(led_ports))].concat());
    t.files.insert(0x1e, [vec![13, 0, led_ports], [1, 5].repeat(usize::from(led_ports))].concat());
    let dev = world.plug(info(pid, "fake", board.size), sim);
    let family = model::with_mutex(world, &crate::fake::unique_name());
    let found = family.find().unwrap().remove(0);
    assert_eq!(found.is_tested, pid == 0x0c32);
    if !found.is_tested {
        assert_eq!(family.open(&found.id, &Options::new(), &limit()).err().unwrap().fault, Fault::NotAllowed);
        family.hand_back(Which::All, &limit());
        assert!(dev.reports().is_empty());
        family.permit(Some(&[(found.id.clone(), true)].into()));
    }
    (family, dev, found.id)
}

#[test]
fn all_models_open_at_full_speed_and_handoff_with_no_unsolicited_writes() {
    for b in BOARDS {
        let (f, plug, id) = rig(b.pid);
        let dev = f.open(&id, &Options::new(), &limit()).unwrap().unwrap();
        assert_eq!(dev.channels().len(), b.ports);
        assert_eq!(dev.has_coolant(), b.has_coolant());
        assert!(dev.channels().iter().all(|c| dev.is_unidentified_port(c.index) != b.has_coolant()));
        assert!(!dev.is_unidentified_port(u8::MAX));
        let read = dev.read(&limit()).unwrap();
        assert!(read.channels.iter().all(|c| c.rpm == Some(2100)));
        if !b.has_coolant() {
            assert_eq!((read.coolant, read.probe), (None, Some(25.0)));
            assert!(read.others.iter().map(|v| (v.id.as_str(), v.value)).eq([("probe1", 25.0), ("probe2", 30.1)]));
            assert!(dev.channels().iter().all(|c| c.kind == ChannelKind::Pump && !c.tells_duty));
            let low = dev.channels().iter().map(|c| (c.index, 49)).collect();
            assert_eq!(dev.set_duties(&low, &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        let light = dev.clone().lights().unwrap();
        light.show(&vec![Rgb::WHITE; light.led_count()], &limit()).unwrap();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let mut fw = plug.firmware.lock().unwrap();
        let t = fw.main();
        assert_eq!(t.mode, 1);
        assert_eq!(t.kept_writes, 0);
        let mut expected = vec![7, 0, b.ports as u8];
        for i in 0..b.ports as u8 {
            expected.extend([i, 0, 100, 0]);
        }
        assert_eq!(t.writes[0], (0x18, expected));
        assert_eq!(t.writes[1].0, 0x22);
    }
}

#[test]
fn every_fan_population_keeps_its_physical_ports_from_takeover_through_handback() {
    // The two AIOs have a dedicated pump at zero. XT and DUO start counting fans there instead.
    for (pid, first, count, status) in [(0x0c32, 1, 6, 7), (0x0c1c, 1, 6, 7), (0x0c2a, 0, 6, 7), (0x0c56, 0, 2, 3)] {
        for mask in 0u8..(1 << count) {
            let (family, plug, id) = rig(pid);
            let mut opts = Options::new();
            let mut requested = Duties::new();
            let mut ports = vec![9, 0, first + count];
            if first == 1 {
                ports.push(status);
                requested.insert(0, 91);
            }
            for fan in 0..count {
                let present = mask & (1 << fan) != 0;
                ports.push(if present { status } else { 0 });
                if present {
                    requested.insert(first + fan, 20 + 9 * fan);
                }
                if first == 0 {
                    opts.insert(format!("port{}.kind", fan + 1), OptionValue::Choice("fan".into()));
                }
            }
            {
                let mut fw = plug.firmware.lock().unwrap();
                let target = fw.main();
                target.files.insert(0x1a, ports);
                let speeds = target.files.get_mut(&0x17).unwrap();
                for (i, slot) in speeds[3..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    *slot = (900 + i as u16).to_le_bytes();
                }
            }
            let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
            assert!(dev.channels().iter().map(|c| c.index).eq(requested.keys().copied()), "{pid:04x}, mask {mask:06b}");
            assert_eq!(dev.set_duties(&requested, &limit()).unwrap(), requested);
            let sample = dev.read(&limit()).unwrap();
            assert!(sample.broken.is_none());
            assert_eq!(sample.channels.len(), requested.len());
            for (channel, (&index, &duty)) in sample.channels.iter().zip(&requested) {
                assert_eq!(channel.index, index);
                assert_eq!(channel.rpm, Some(900 + u16::from(index)));
                assert_eq!(channel.duty, (first == 1).then_some(duty));
            }
            dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
            dev.close();
            let mut fw = plug.firmware.lock().unwrap();
            let target = fw.main();
            assert_eq!(target.mode, 1);
            assert_eq!(target.kept_writes, 0);
            if requested.is_empty() {
                assert!(target.writes.is_empty());
            } else {
                let mut full = vec![7, 0, requested.len() as u8];
                let mut chosen = full.clone();
                for (index, duty) in requested {
                    full.extend([index, 0, 100, 0]);
                    chosen.extend([index, 0, duty, 0]);
                }
                assert_eq!(target.writes, [(0x18, full), (0x18, chosen)], "{pid:04x}, mask {mask:06b}");
            }
        }
    }
}

#[test]
fn explicit_fans_can_stop_and_pumps_cannot() {
    for pid in [0x0c2a, 0x0c56] {
        let (family, dev, id) = rig(pid);
        let values =
            [("port1.kind".into(), OptionValue::Choice("fan".into())), ("port2.kind".into(), OptionValue::Choice("pump".into()))].into();
        let c = family.open(&id, &values, &limit()).unwrap().unwrap();
        assert!(!c.is_unidentified_port(0) && !c.is_unidentified_port(1));
        let mut duties = c.channels().iter().map(|c| (c.index, 50)).collect::<nocue_core::device::Duties>();
        duties.insert(0, 0);
        dev.clear();
        assert_eq!(c.set_duties(&duties, &limit()).unwrap(), duties);
        assert_eq!(&dev.reports()[2][11..19], [0, 0, 0, 0, 1, 0, 50, 0]);
        duties.insert(1, 49);
        assert!(c.set_duties(&duties, &limit()).is_err());
        assert_eq!(dev.reports().len(), 4);
        assert!(c.options().iter().all(|o| o.kind.fits(&o.value) && o.reopens));
        c.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    }
}

#[test]
fn detected_5000t_follows_fans_without_changing_the_port_tables() {
    let (family, plug, id) = rig(0x0c2a);
    plug.firmware.lock().unwrap().main().files.get_mut(&0x20).unwrap()[3..7].copy_from_slice(&[2, 0, 160, 0]);
    for choice in [None, Some("auto"), Some("5000t.1")] {
        let mut opts = Options::new();
        if let Some(value) = choice {
            opts.insert("external.device".into(), OptionValue::Choice(value.into()));
        }
        let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
        let split = dev.options().into_iter().find(|o| o.id == "case.strips").unwrap();
        assert_eq!(split.value, OptionValue::Switch(false));
        assert!(split.reopens && !split.is_kept);
        let lights = dev.clone().lights().unwrap();
        let case = lights.zones().last().unwrap();
        assert_eq!((case.id.as_str(), case.name.as_str(), case.offset, case.count), ("external1", "5000T RGB case", 48, 160));
        let mut frame = [Rgb::BLACK; 208];
        frame[48..].fill(Rgb::new(1, 2, 3));
        lights.show(&frame, &limit()).unwrap();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let mut fw = plug.firmware.lock().unwrap();
        let t = fw.main();
        assert_eq!(t.files[&0x22], [vec![0x12, 0], vec![0; 48 * 3], [1, 2, 3].repeat(160)].concat());
        assert_eq!((t.kept_writes, t.commits), (0, 0));
    }
}

#[test]
fn splitting_the_5000t_preserves_all_six_strip_boundaries_and_never_writes_the_layout_twice() {
    let (family, plug, id) = rig(0x0c2a);
    let mut opts: Options = [("external.device".into(), OptionValue::Choice("5000t.1".into()))].into();
    for split in [false, true, false] {
        opts.insert("case.strips".into(), OptionValue::Switch(split));
        let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
        let lights = dev.clone().lights().unwrap();
        assert_eq!(lights.led_count(), 208);
        if split {
            assert!(lights.zones().iter().skip(6).map(|z| (z.id.as_str(), z.offset, z.count)).eq([
                ("case.top1", 48, 25),
                ("case.side1", 73, 30),
                ("case.bottom1", 103, 25),
                ("case.top2", 128, 25),
                ("case.side2", 153, 30),
                ("case.bottom2", 183, 25),
            ]));
        } else {
            assert_eq!(lights.zones()[6].id, "external1");
        }
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let mut fw = plug.firmware.lock().unwrap();
        let t = fw.main();
        assert_eq!((t.kept_writes, t.commits), (2, 1));
    }
}

#[test]
fn the_xt_only_detects_a_connected_case_and_respects_other_external_selections() {
    for (record, choice, external_leds) in [
        ([0, 0, 160, 0], "auto", 0),
        ([2, 1, 160, 0], "auto", 0),
        ([2, 0, 160, 1], "auto", 0),
        ([2, 0, 159, 0], "auto", 0),
        ([2, 0, 160, 0], "none", 0),
        ([2, 0, 160, 0], "ll.2", 32),
    ] {
        let (family, plug, id) = rig(0x0c2a);
        plug.firmware.lock().unwrap().main().files.get_mut(&0x20).unwrap()[3..7].copy_from_slice(&record);
        let opts =
            [("external.device".into(), OptionValue::Choice(choice.into())), ("case.strips".into(), OptionValue::Switch(true))].into();
        let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
        assert!(!dev.options().iter().any(|o| o.id == "case.strips"));
        assert_eq!(dev.clone().lights().unwrap().led_count(), 48 + external_leds);
        if choice == "auto" {
            assert_eq!(plug.firmware.lock().unwrap().main().kept_writes, 0);
        }
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    }
}

#[test]
fn external_kit_changes_only_its_own_ports_and_once() {
    let (family, plug, id) = rig(0x0c2a);
    let opts = [("external.device".into(), OptionValue::Choice("5000t.1".into()))].into();
    for _ in 0..2 {
        let c = family.open(&id, &opts, &limit()).unwrap().unwrap();
        assert_eq!(c.clone().lights().unwrap().led_count(), 6 * 8 + 160);
        c.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        c.close();
    }
    let mut fw = plug.firmware.lock().unwrap();
    let t = fw.main();
    assert_eq!(t.kept_writes, 2);
    assert_eq!(t.commits, 1);
    assert_eq!(t.files[&0x1e], [vec![13, 0, 7, 1, 1], [1, 5].repeat(6)].concat());
    assert_eq!(t.files[&0x1d], [vec![12, 0, 7, 160, 0], [8, 0].repeat(6)].concat());
}

#[test]
fn duo_overrides_are_bounded_and_unknown_settings_are_ignored() {
    let (family, plug, id) = rig(0x0c56);
    let opts = [
        ("rgb1.leds".into(), OptionValue::Number(50)),
        ("rgb2.leds".into(), OptionValue::Number(51)),
        ("port2.kind".into(), OptionValue::Choice("invalid".into())),
    ]
    .into();
    let c = family.open(&id, &opts, &limit()).unwrap().unwrap();
    assert_eq!(c.clone().lights().unwrap().led_count(), 58);
    assert_eq!(c.channels()[1].kind, ChannelKind::Pump);
    assert!(c.is_unidentified_port(1));
    let mut fw = plug.firmware.lock().unwrap();
    assert_eq!(fw.main().files[&0x1d], [12, 0, 2, 50, 0, 8, 0]);
    assert_eq!(fw.main().files[&0x1e], [13, 0, 2, 1, 1, 1, 5]);
    drop(fw);
    c.set_mode(DeviceMode::Onboard, &limit()).unwrap();
}

#[test]
fn bad_port_image_disables_lighting_before_a_persistent_write() {
    let (f, dev, id) = rig(0x0c56);
    dev.firmware.lock().unwrap().main().files.insert(0x1d, vec![12, 0, 255]);
    let opts = [("rgb1.leds".into(), OptionValue::Number(10))].into();
    let cooler = f.open(&id, &opts, &limit()).unwrap().unwrap();
    assert!(cooler.clone().lights().is_none());
    assert_eq!(cooler.read(&limit()).unwrap().channels.len(), 2);
    let mut fw = dev.firmware.lock().unwrap();
    assert_eq!(fw.main().kept_writes, 0);
    assert_eq!(fw.main().mode, 2);
}

#[test]
fn probe_alias_does_not_move_on_disconnect_or_when_an_earlier_port_appears() {
    for pid in [0x0c2a, 0x0c56] {
        for first in [0, 1] {
            let (family, plug, id) = rig(pid);
            let dev = family.open(&id, &Options::new(), &limit()).unwrap().unwrap();
            let sample = |one, two| {
                plug.firmware.lock().unwrap().main().files.insert(0x21, vec![16, 0, 2, one, 164, 1, two, 240, 0]);
                dev.read(&limit()).unwrap()
            };
            let expected = if first == 0 { 42.0 } else { 24.0 };
            assert_eq!(sample(first, 0).probe, Some(expected));
            assert_eq!(sample(0, 0).probe, Some(expected));
            let loss = sample(1 - first, first);
            assert_eq!(loss.probe, None);
            assert_eq!(loss.others.len(), 1);
            assert_eq!(loss.others[0].id, if first == 0 { "probe2" } else { "probe1" });
            assert_eq!(sample(0, 0).probe, Some(expected));
        }
    }
}

#[test]
fn duo_caps_detected_leds_and_explicit_zero_restores_automatic_without_touching_neighbours() {
    let (family, plug, id) = rig(0x0c56);
    plug.firmware.lock().unwrap().main().files.get_mut(&0x20).unwrap()[5] = 60;
    for (saved, count) in [(None, 50), (Some(30), 30), (Some(0), 50), (Some(0), 50)] {
        let opts = saved.map(|n| ("rgb1.leds".into(), OptionValue::Number(n))).into_iter().collect();
        let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
        assert_eq!(dev.clone().lights().unwrap().led_count(), count + 8);
        assert_eq!(dev.read(&limit()).unwrap().channels.len(), 2);
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let mut fw = plug.firmware.lock().unwrap();
        let target = fw.main();
        if let Some(n) = saved {
            assert_eq!(target.files[&0x1e], [13, 0, 2, 1, u8::from(n > 0), 1, 5]);
            assert_eq!(target.files[&0x1d], [12, 0, 2, n as u8, 0, 8, 0]);
            assert_eq!(target.commits, if n == 0 { 2 } else { 1 });
        } else {
            assert_eq!(target.kept_writes, 0);
        }
    }
}

#[test]
fn invalid_xt_lighting_does_not_reject_the_cooling_ports() {
    for corrupt in [2, 10] {
        let (family, plug, id) = rig(0x0c2a);
        plug.firmware.lock().unwrap().main().files.get_mut(&0x20).unwrap()[corrupt] = 255;
        let dev = family.open(&id, &Options::new(), &limit()).unwrap().unwrap();
        assert!(dev.clone().lights().is_none());
        assert_eq!(dev.read(&limit()).unwrap().channels.len(), 6);
        assert!(dev.is_unidentified_port(0));
        assert_eq!(plug.firmware.lock().unwrap().main().kept_writes, 0);
    }
}

#[test]
fn a_new_fan_on_the_zero_based_first_port_requires_rediscovery() {
    let (f, dev, id) = rig(0x0c56);
    dev.firmware.lock().unwrap().main().files.insert(0x1a, vec![9, 0, 2, 1, 3]);
    let c = f.open(&id, &Options::new(), &limit()).unwrap().unwrap();
    assert_eq!(c.channels()[0].index, 1);
    dev.firmware.lock().unwrap().main().files.insert(0x1a, vec![9, 0, 2, 3, 3]);
    assert!(c.read(&limit()).unwrap().broken.is_none());
    assert!(c.read(&limit()).unwrap().broken.unwrap().is_lost());
    dev.fault(Trouble::Unplug);
    assert!(c.mode(&limit()).unwrap_err().is_lost());
}

#[test]
fn only_the_new_controllers_repeat_the_file_number_on_reads() {
    for b in BOARDS {
        let (f, plug, id) = rig(b.pid);
        let dev = f.open(&id, &Options::new(), &limit()).unwrap().unwrap();
        let requests = plug.reports();
        let first = requests.iter().find(|q| q[2] == 8).unwrap();
        let mut expected = vec![0, 8, 8, 1, if b.has_coolant() { 0 } else { 0x1a }];
        expected.resize(b.size, 0);
        assert_eq!(first, &expected);
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    }
}

#[test]
fn unknown_port_status_is_never_silently_omitted_from_the_safety_write() {
    for pid in [0x0c2a, 0x0c56] {
        let (f, plug, id) = rig(pid);
        plug.firmware.lock().unwrap().main().files.get_mut(&0x1a).unwrap()[3] = 0xff;
        assert!(f.open(&id, &Options::new(), &limit()).is_err());
        let mut fw = plug.firmware.lock().unwrap();
        assert!(fw.main().writes.is_empty());
        assert_eq!(fw.main().mode, 1);
    }
}

#[test]
fn empty_rgb_ports_and_external_devices_preserve_their_neighbours() {
    use nocue_core::option::OptionKind;
    let (family, plug, id) = rig(0x0c2a);
    plug.firmware.lock().unwrap().main().files.get_mut(&0x20).unwrap()[7..11].fill(0);
    let opts =
        [("rgb1.device".into(), OptionValue::Choice("ll".into())), ("external.device".into(), OptionValue::Choice("ql.6".into()))].into();
    let c = family.open(&id, &opts, &limit()).unwrap().unwrap();
    let count = c.clone().lights().unwrap().led_count();
    assert_eq!(count, 16 + 5 * 8 + 6 * 34);
    assert_eq!(plug.firmware.lock().unwrap().main().files[&0x1e], [vec![13, 0, 7, 6], vec![6; 6], vec![1, 2], [1, 5].repeat(5)].concat());
    let external = c.options().into_iter().find(|o| o.id == "external.device").unwrap();
    c.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    c.close();
    let OptionKind::Choice(choices) = external.kind else { panic!("Expected a choice") };
    for choice in choices {
        let value = OptionValue::Choice(choice.id);
        let opts = [(external.id.clone(), value.clone())].into();
        let dev = family.open(&id, &opts, &limit()).unwrap().unwrap();
        assert!(dev.options().iter().any(|o| o.id == external.id && o.value == value));
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
    }
}
