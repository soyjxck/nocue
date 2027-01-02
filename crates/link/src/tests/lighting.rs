// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go setTimeWarp, setupOpenRGBController and
// database/external/linkadapter.json (GPL-3.0-or-later).
use super::*;
use nocue_core::device::LedShape;

fn give_back(hub: &Arc<dyn CoolingDevice>) {
    hub.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    hub.close();
}

fn setting(key: &str, suffix: &str) -> String {
    format!("{key}.timewarp{suffix}")
}

fn passes(rig: &Rig, count: usize) {
    for _ in 0..count {
        rig.plug.fault(Trouble::Pass);
    }
}

#[test]
fn native_fan_rings_are_opt_in_and_time_warp_only_addresses_native_qx() {
    let rig = Rig::new(&[(2, 0, "lx"), (1, 0, "first"), (0, 0, ""), (15, 0, "rx"), (1, 0, "second"), (1, 0, "third")]);
    let hub = rig.connect();
    let lights = hub.clone().lights().unwrap();
    let original = lights.zones().to_vec();
    assert_eq!(original.iter().map(|z| z.count).collect::<Vec<_>>(), [18, 34, 8, 34, 34]);
    let keys: Vec<_> = hub.channels().iter().map(|c| c.key.clone()).collect();
    let options = hub.options();
    assert_eq!(options.iter().filter(|o| o.id.ends_with(".zones")).count(), 4);
    assert_eq!(options.iter().filter(|o| o.id.contains(".timewarp")).count(), 12);
    assert!(options.iter().all(|o| o.kind.fits(&o.value) && o.value == o.usual && !o.is_kept && o.reopens == o.id.ends_with(".zones")));
    lights.show(&[Rgb::WHITE; 128], &limit()).unwrap();
    assert_eq!(rig.plug.firmware.lock().unwrap().main().commits, 0);
    give_back(&hub);

    let mut saved = Options::new();
    for key in &keys {
        saved.insert(format!("{key}.zones"), OptionValue::Switch(true));
    }
    saved.insert(setting(&keys[1], ""), OptionValue::Switch(true));
    saved.insert(setting(&keys[1], ".direction"), OptionValue::Choice("clockwise".into()));
    saved.insert(setting(&keys[1], ".speed"), OptionValue::Number(0));
    saved.insert(setting(&keys[1], ".color"), OptionValue::Color(Rgb::new(18, 42, 76)));
    saved.insert(setting(&keys[4], ""), OptionValue::Switch(true));
    saved.insert(setting(&keys[4], ".direction"), OptionValue::Choice("counterclockwise".into()));
    saved.insert(setting(&keys[4], ".speed"), OptionValue::Number(2));
    let hub = rig.open(&saved).unwrap();
    let lights = hub.clone().lights().unwrap();
    let zones = lights.zones();
    assert_eq!(zones.len(), 15);
    for (zone, (index, suffix, offset, count)) in zones.iter().zip([
        (0, "outer", 0, 12),
        (0, "inner", 12, 6),
        (1, "front-outer", 18, 12),
        (1, "back-outer", 30, 12),
        (1, "front-inner", 42, 6),
        (1, "back-inner", 48, 4),
    ]) {
        assert_eq!(zone.id, format!("{}-{suffix}", keys[index]));
        assert_eq!((zone.offset, zone.count, zone.shape), (offset, count, LedShape::Ring));
    }
    assert_eq!(zones[6], original[2]);
    assert_eq!(lights.led_count(), 128);
    rig.plug.clear();
    lights.show(&[Rgb::WHITE; 128], &limit()).unwrap();
    let reports = rig.plug.reports();
    assert_eq!(
        &reports[5..10],
        &[
            report(&[0, 0, 1, 5, 1, 1, 0x37]),
            report(&[0, 0, 1, 13, 1, 0x37]),
            report(&[0, 0, 1, 6, 1, 15, 0, 0, 0, 0x35, 0, 3, 2, 2, 0, 0, 5, 0, 0, 0, 6, 3, 2, 0]),
            report(&[0, 0, 1, 5, 1, 1, 0x37]),
            report(&[0, 0, 1, 0x15, 1]),
        ]
    );
    let mut expected = vec![0x12, 0];
    expected.extend([255; 18 * 3]);
    expected.extend([18, 42, 76].repeat(34));
    expected.extend([255; 42 * 3]);
    expected.extend([0, 255, 255].repeat(34));
    assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x22], expected);
    give_back(&hub);
    assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
}

#[test]
fn invalid_settings_and_incomplete_frames_never_activate_a_strobe() {
    let rig = Rig::new(&[(1, 0, "fan"), (2, 0, "other")]);
    let hub = rig.connect();
    let key = &hub.channels()[0].key;
    let invalid = Options::from([
        (setting(key, ""), OptionValue::Number(1)),
        (setting(key, ".direction"), OptionValue::Choice("backwards".into())),
        (setting(key, ".speed"), OptionValue::Number(-1)),
        (setting(key, ".color"), OptionValue::Choice("#00ffff".into())),
        (setting(&hub.channels()[1].key, ""), OptionValue::Switch(true)),
        (format!("{key}.zones"), OptionValue::Number(1)),
    ]);
    give_back(&hub);
    let hub = rig.open(&invalid).unwrap();
    assert!(hub.options().iter().all(|o| o.value == o.usual));
    rig.plug.clear();
    for (id, value) in invalid {
        assert_eq!(hub.set_option(&id, &value, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(hub.set_option(&setting(key, ".speed"), &OptionValue::Number(3), &limit()).is_err());
    let lights = hub.clone().lights().unwrap();
    hub.set_option(&setting(key, ""), &OptionValue::Switch(true), &limit()).unwrap();
    assert_eq!(lights.show(&[Rgb::WHITE; 51], &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert!(rig.plug.reports().is_empty());
    hub.set_option(&setting(key, ""), &OptionValue::Switch(false), &limit()).unwrap();
    hub.set_option(&setting(key, ".speed"), &OptionValue::Number(2), &limit()).unwrap();
    lights.show(&[Rgb::WHITE; 52], &limit()).unwrap();
    assert!(rig.plug.reports().iter().all(|q| q[4] == 0 || q[3] == 5));
    give_back(&hub);
    assert!(hub.set_option(&setting(key, ""), &OptionValue::Switch(true), &limit()).unwrap_err().is_lost());
}

#[test]
fn a_generic_fan_with_the_same_name_and_led_count_is_not_a_qx() {
    let rig = Rig::new(&[(26, 0, "generic")]);
    let name = b"QX RGB";
    let descriptor = [vec![0, 0, 0, 0, 44, 0, 3, 6], name.to_vec(), vec![12, 34], vec![3; 34]].concat();
    rig.plug.firmware.lock().unwrap().target(1).files.insert(0x40, descriptor);
    let hub = rig.connect();
    assert_eq!(hub.channels()[0].name, "QX RGB");
    assert_eq!(hub.clone().lights().unwrap().led_count(), 34);
    assert!(hub.options().is_empty());
    assert!(hub.set_option(&setting(&hub.channels()[0].key, ""), &OptionValue::Switch(true), &limit()).is_err());
    give_back(&hub);
}

#[test]
fn colour_edits_are_frame_only_and_off_restores_the_scene() {
    let rig = Rig::new(&[(1, 0, "fan")]);
    let hub = rig.connect();
    let key = &hub.channels()[0].key;
    let lights = hub.clone().lights().unwrap();
    hub.set_option(&setting(key, ""), &OptionValue::Switch(true), &limit()).unwrap();
    assert!(hub.options().iter().any(|o| o.id == setting(key, "") && o.value == OptionValue::Switch(true)));
    lights.show(&[Rgb::WHITE; 34], &limit()).unwrap();
    assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x37], [0x35, 0, 1, 1, 1, 1, 0]);

    hub.set_option(&setting(key, ".color"), &OptionValue::Color(Rgb::new(255, 0, 0)), &limit()).unwrap();
    for (input, output) in [(Rgb::new(0, 90, 20), [90, 0, 0]), (Rgb::BLACK, [0; 3])] {
        thread::sleep(Duration::from_millis(35));
        lights.show(&[input; 34], &limit()).unwrap();
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().files[&0x22][2..], output.repeat(34));
        assert_eq!(fw.main().commits, 1);
    }
    hub.set_option(&setting(key, ""), &OptionValue::Switch(false), &limit()).unwrap();
    thread::sleep(Duration::from_millis(35));
    lights.show(&[Rgb::new(7, 8, 9); 34], &limit()).unwrap();
    give_back(&hub);
    let mut fw = rig.plug.firmware.lock().unwrap();
    assert_eq!(fw.main().files[&0x37], [0x35, 0, 1, 1, 0, 0, 0]);
    assert_eq!(fw.main().files[&0x22][2..], [7, 8, 9].repeat(34));
    assert_eq!((fw.main().commits, fw.main().kept_writes), (2, 0));
    assert!(!fw.main().files.contains_key(&0x6d64));
}

#[test]
fn interrupted_time_warp_never_sends_the_frame_or_prevents_handback() {
    for (skip, trouble) in [(2, Trouble::Short(4)), (7, Trouble::Silent), (8, Trouble::Short(30)), (9, Trouble::Silent)] {
        let rig = Rig::new(&[(1, 0, "fan"), (17, 2, "pump")]);
        let hub = rig.connect();
        let lights = hub.clone().lights().unwrap();
        let id = setting(&hub.channels()[0].key, "");
        hub.set_option(&id, &OptionValue::Switch(true), &limit()).unwrap();
        rig.plug.clear();
        passes(&rig, skip);
        rig.plug.fault(trouble);
        assert!(lights.show(&[Rgb::WHITE; 54], &limit()).is_err());
        assert!(!rig.plug.reports().iter().any(|q| q[3..6] == [13, 0, 0x22]));
        assert_eq!(rig.plug.reports().iter().filter(|q| q[3] == 6).count(), usize::from(skip >= 7));
        // A refused or unacknowledged effect must not interfere with the next urgent duty.
        let full = [(1, 100), (2, 100)].into();
        assert_eq!(hub.set_duties(&full, &limit()).unwrap(), full);
        assert_eq!(hub.read(&limit()).unwrap().coolant, Some(30.0));
        hub.set_option(&id, &OptionValue::Switch(false), &limit()).unwrap();
        lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
        if skip >= 7 {
            assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x37], [0x35, 0, 1, 1, 0, 0, 0]);
        } else {
            assert!(!rig.plug.firmware.lock().unwrap().main().files.contains_key(&0x37));
        }
        give_back(&hub);
        assert_eq!(rig.plug.firmware.lock().unwrap().main().mode, 1);
        assert_eq!(rig.plug.open_count(), 0);
    }
}

#[test]
fn resume_requires_fresh_duties_before_restoring_the_effect_and_rescue_is_independent() {
    let rig = Rig::new(&[(1, 0, "fan"), (17, 2, "pump")]);
    let hub = rig.connect();
    let lights = hub.clone().lights().unwrap();
    hub.set_option(&setting(&hub.channels()[0].key, ""), &OptionValue::Switch(true), &limit()).unwrap();
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    rig.plug.clear();
    hub.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(rig.plug.reports(), [report(&[0, 0, 1, 1, 3, 0, 1]), report(&[0, 0, 1, 2, 3]), report(&[0, 0, 1, 2, 3]),]);
    thread::sleep(Duration::from_millis(35));
    rig.plug.clear();
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    assert!(rig.plug.reports().is_empty());
    hub.set_mode(DeviceMode::Software, &limit()).unwrap();
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    assert_eq!(rig.plug.reports().len(), 3);
    let full = [(1, 100), (2, 100)].into();
    assert_eq!(hub.set_duties(&full, &limit()).unwrap(), full);
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    {
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().writes.iter().map(|w| w.0).collect::<Vec<_>>(), [0x18, 0x37, 0x22, 0x18, 0x37, 0x22]);
        assert_eq!(fw.main().kept_writes, 0);
    }
    rig.plug.clear();
    assert_eq!(rig.hubs.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(hub.mode(&limit()).unwrap(), DeviceMode::Onboard);
    assert!(rig.plug.reports().iter().all(|q| matches!(q[3], 1 | 2)));
    // Turning the effect off during a handback cannot issue any commands until
    // cooling is under control again. A lost first duty must keep the gate closed.
    rig.plug.clear();
    hub.set_option(&setting(&hub.channels()[0].key, ""), &OptionValue::Switch(false), &limit()).unwrap();
    assert!(rig.plug.reports().is_empty());
    hub.set_mode(DeviceMode::Software, &limit()).unwrap();
    {
        let mut fw = rig.plug.firmware.lock().unwrap();
        fw.reject = Some(fw.commands + 8);
    }
    assert!(hub.set_duties(&full, &limit()).is_err());
    rig.plug.clear();
    thread::sleep(Duration::from_millis(35));
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    assert!(rig.plug.reports().is_empty());
    hub.set_duties(&full, &limit()).unwrap();
    lights.show(&[Rgb::WHITE; 54], &limit()).unwrap();
    assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x37], [0x35, 0, 1, 1, 0, 0, 0]);
    give_back(&hub);
}

#[test]
fn cancelled_or_unplugged_effects_stop_without_touching_memory() {
    use nocue_core::limit::Stop;
    let rig = Rig::new(&[(1, 0, "fan")]);
    let hub = rig.connect();
    let lights = hub.clone().lights().unwrap();
    let id = setting(&hub.channels()[0].key, "");
    let stop = Stop::new();
    let stopped = Limit::new(Duration::from_secs(1), &stop);
    stop.request();
    rig.plug.clear();
    assert_eq!(hub.set_option(&id, &OptionValue::Switch(true), &stopped).unwrap_err().fault, Fault::Stopped);
    assert!(hub.options().iter().all(|o| o.value == o.usual));
    hub.set_option(&id, &OptionValue::Switch(true), &limit()).unwrap();
    assert_eq!(lights.show(&[Rgb::WHITE; 34], &stopped).unwrap_err().fault, Fault::Stopped);
    assert!(rig.plug.reports().is_empty());
    passes(&rig, 7);
    rig.plug.fault(Trouble::Unplug);
    assert!(lights.show(&[Rgb::WHITE; 34], &limit()).unwrap_err().is_lost());
    assert_eq!(rig.plug.reports().len(), 8);
    assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
    hub.close();
    assert_eq!(rig.hubs.hand_back(Which::All, &limit()), Handback::Failed);
}

#[test]
fn the_effect_follows_the_fan_after_reconnect_but_never_targets_a_replacement() {
    let rig = Rig::new(&[(1, 0, "fan"), (7, 2, "pump")]);
    let hub = rig.connect();
    let key = hub.channels()[0].key.clone();
    let id = setting(&key, "");
    hub.set_option(&id, &OptionValue::Switch(true), &limit()).unwrap();
    rig.file(0x36, inventory(&[(7, 2, "pump"), (1, 0, "fan")]));
    rig.plug.clear();
    assert!(hub.clone().lights().unwrap().show(&[Rgb::WHITE; 54], &limit()).unwrap_err().is_lost());
    assert!(rig.plug.reports().iter().all(|q| !matches!(q[3], 6 | 0x15)));
    give_back(&hub);
    let hub = rig.open(&[(id, OptionValue::Switch(true))].into()).unwrap();
    assert_eq!(hub.channels()[1].key, key);
    hub.clone().lights().unwrap().show(&[Rgb::WHITE; 54], &limit()).unwrap();
    assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x37], [0x35, 0, 1, 2, 1, 1, 0]);
    give_back(&hub);
}

#[test]
fn adapter_subdevices_keep_the_same_power_budget_and_do_not_gain_motors_or_time_warp() {
    for (choice, pieces, leds, shape) in [
        ("qx.6", 6, 34, LedShape::Ring),
        ("ll.4", 4, 16, LedShape::Ring),
        ("eight.3", 3, 8, LedShape::Ring),
        ("strip.2", 2, 10, LedShape::Strip),
        ("ls350.5", 5, 40, LedShape::Strip),
        ("ls430.4", 4, 49, LedShape::Strip),
        ("lc100.1", 9, 9, LedShape::Ring),
    ] {
        let rig = Rig::new(&[(1, 0, "native"), (5, 0, "adapter"), (15, 0, "after")]);
        let hub = rig.connect();
        let fan = setting(&hub.channels()[0].key, "");
        let port = hub.options().remove(0).id;
        let key = port.strip_suffix(".lights").unwrap().to_owned();
        assert!(hub.clone().lights().is_none());
        assert!(hub.set_option(&fan, &OptionValue::Switch(true), &limit()).is_err());
        give_back(&hub);
        let mut saved = Options::from([(port, OptionValue::Choice(choice.into())), (fan, OptionValue::Switch(true))]);
        let whole = rig.open(&saved).unwrap();
        let count = pieces * leds;
        let lights = whole.clone().lights().unwrap();
        assert_eq!(lights.zones()[1].id, key);
        assert_eq!(lights.zones()[1].count, count);
        assert_eq!(lights.led_count(), 42 + count);
        give_back(&whole);
        let split = format!("{key}.zones");
        saved.insert(split.clone(), OptionValue::Switch(true));
        let hub = rig.open(&saved).unwrap();
        assert!(hub.options().iter().any(|o| o.id == split && o.reopens && !o.is_kept));
        assert_eq!(hub.channels().len(), 2);
        assert_eq!(hub.options().iter().filter(|o| o.id.contains(".timewarp")).count(), 4);
        assert!(hub.set_option(&setting(&key, ""), &OptionValue::Switch(true), &limit()).is_err());
        let light = hub.clone().lights().unwrap();
        assert_eq!(light.led_count(), lights.led_count());
        assert_eq!(light.zones().len(), pieces + 2);
        for (n, zone) in light.zones()[1..=pieces].iter().enumerate() {
            assert_eq!((zone.offset, zone.count, zone.shape), (34 + n * leds, leds, shape));
            assert!(zone.id.starts_with(&key) && zone.id.ends_with(&(n + 1).to_string()));
        }
        assert_eq!(light.zones().last(), lights.zones().last());
        light.show(&vec![Rgb::WHITE; light.led_count()], &limit()).unwrap();
        give_back(&hub);
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().kept_writes, 2);
        assert_eq!(fw.main().files[&0x37], [0x35, 0, 1, 1, 1, 1, 0]);
        let level = if count + 42 > 238 { 168 } else { 255 };
        let bytes = &fw.main().files[&0x22][2..];
        assert_eq!(bytes[..102], [0, level, level].repeat(34));
        assert_eq!(bytes[102..], vec![level; (count + 8) * 3]);
    }
}

#[test]
fn a_bad_adapter_table_prevents_writes_and_failed_readback_never_repeats_one() {
    for after_write in [false, true] {
        let rig = Rig::new(&[(5, 2, "case"), (7, 0, "pump")]);
        let initial = rig.connect();
        let id = initial.options().remove(0).id;
        give_back(&initial);
        if after_write {
            // Open at full speed, recheck chain, read two tables, update both, reset LEDs.
            // Corrupt the first port code reported during verification.
            passes(&rig, 18 + 5 + 6 + 8 + 1 + 1);
            rig.plug.fault(Trouble::Wrong { at: 10, byte: 1 });
        } else {
            rig.file(0x1d, vec![12, 0, 2, 8, 0, 8, 0]);
        }
        let saved = [(id.clone(), OptionValue::Choice("5000t.1".into()))].into();
        for _ in 0..5 {
            let hub = rig.open(&saved).unwrap();
            assert!(hub.clone().lights().is_none());
            assert!(hub.options().iter().any(|o| o.id == id));
            assert_eq!(hub.read(&limit()).unwrap().coolant, Some(30.0));
            hub.set_duties(&[(2, 70)].into(), &limit()).unwrap();
            give_back(&hub);
            if after_write {
                // Simulate a hub which stored fewer LEDs than requested.
                rig.file(0x1d, vec![12, 0, 3, 8, 0, 200, 0, 8, 0]);
            }
        }
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().mode, 1);
        assert_eq!(fw.main().kept_writes, if after_write { 2 } else { 0 });
        assert_eq!(fw.main().commits, usize::from(after_write));
        assert!(!fw.main().files.contains_key(&0x22));
        drop(fw);
        if after_write {
            let key = id.strip_suffix(".lights").unwrap();
            rig.file(0x1d, vec![12, 0, 3, 8, 0, 204, 0, 8, 0]);
            let check = rig.open(&[(format!("{key}.case"), OptionValue::Switch(true))].into()).unwrap();
            assert!(check.clone().lights().is_some());
            give_back(&check);
            rig.file(0x1d, vec![12, 0, 3, 8, 0, 200, 0, 8, 0]);
            let same = rig.open(&saved).unwrap();
            assert!(same.clone().lights().is_none());
            give_back(&same);
            assert_eq!(rig.plug.firmware.lock().unwrap().main().commits, 1);

            let corrected = rig.open(&[(id, OptionValue::Choice("ls430.4".into()))].into()).unwrap();
            assert_eq!(corrected.clone().lights().unwrap().led_count(), 196 + 20);
            give_back(&corrected);
            assert_eq!(rig.plug.firmware.lock().unwrap().main().commits, 2);
        }
    }
}

#[test]
fn existing_case_is_read_only_and_requires_the_owner_the_model_and_both_tables_to_agree() {
    for (variant, command, count, parts) in [(1, 1, 22, vec![4, 18]), (2, 28, 204, vec![32, 38, 32, 32, 38, 32])] {
        let rig = Rig::new(&[(5, variant, "case"), (15, 0, "rx")]);
        let setup = |code, leds| {
            rig.file(0x1e, vec![13, 0, 3, 0, 1, code, 1, 7]);
            rig.file(0x1d, vec![12, 0, 3, 0, 0, leds, 0, 8, 0]);
        };
        setup(command, count);
        let first = rig.connect();
        let check = first.options().into_iter().find(|o| o.id.ends_with(".case")).unwrap();
        assert!(check.reopens && !check.is_kept);
        assert_eq!(check.value, OptionValue::Switch(false));
        assert!(first.clone().lights().is_none());
        give_back(&first);
        let key = check.id.strip_suffix(".case").unwrap();
        let saved = Options::from([(check.id.clone(), OptionValue::Switch(true)), (format!("{key}.zones"), OptionValue::Switch(true))]);
        for (code, leds) in [(command, 160), (7, count), (command, count)] {
            setup(code, leds);
            let hub = rig.open(&saved).unwrap();
            let light = hub.clone().lights();
            if (code, leds) == (command, count) {
                let light = light.unwrap();
                assert_eq!(light.zones().iter().take(parts.len()).map(|z| z.count).collect::<Vec<_>>(), parts);
                assert_eq!(light.zones().last().unwrap().offset, usize::from(count));
                assert_eq!(light.led_count(), usize::from(count) + 8);
            } else {
                assert!(light.is_none());
            }
            assert_eq!(hub.read(&limit()).unwrap().channels.len(), 1);
            give_back(&hub);
        }
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!((fw.main().kept_writes, fw.main().commits), (0, 0));
        assert!(fw.main().writes.iter().all(|(file, _)| *file == 0x18));
    }
}
