// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    CommanderCores,
    model::{self, BOARDS},
};
use nocue_core::{
    color::Rgb,
    device::{ChannelKind, CoolerRescue, DeviceMode, Family, Fault, Which},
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
            assert_eq!((read.coolant, read.probe, read.others[0].value), (None, Some(25.0), 30.1));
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
fn bad_port_image_rolls_back_before_a_persistent_write() {
    let (f, dev, id) = rig(0x0c56);
    dev.firmware.lock().unwrap().main().files.insert(0x1d, vec![12, 0, 255]);
    let opts = [("rgb1.leds".into(), OptionValue::Number(10))].into();
    assert!(f.open(&id, &opts, &limit()).is_err());
    let mut fw = dev.firmware.lock().unwrap();
    assert_eq!(fw.main().kept_writes, 0);
    assert_eq!(fw.main().mode, 1);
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
