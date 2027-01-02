// SPDX-License-Identifier: GPL-3.0-or-later
//! Magnetic keyboards must confirm each table before a single assignment can change.
use super::bench::*;
use crate::model::by_product;
use nocue_core::{color::Rgb, device::Fault, option::OptionValue};
use nocue_fakes::{Bragi, Firmware, World};
use std::time::Duration;

struct Magnetic {
    base: Bragi,
    at: usize,
    file: Option<u16>,
    data: Vec<u8>,
    size: usize,
    writes: usize,
    ignore: bool,
}

impl Firmware for Magnetic {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        let at = self.at;
        let q = &bytes[at..];
        if bytes.len() == 1025 && q[0] == 0x1b {
            assert_eq!(&bytes[..6], &[0, 0, 1, 0, 0x1b, 1]);
            assert_eq!(self.base.main().mode, 2);
            let mut reply = vec![0; bytes.len()];
            reply[4] = 0x1b;
            if self.base.main().files.contains_key(&0x48) {
                reply[6..10].copy_from_slice(&bytes[6..10]);
                reply[10] = 2;
            } else {
                reply[5] = 0x0f;
            }
            return vec![reply];
        }
        if q[..2] == [0x0D, 2] && matches!(q[2], 0x32 | 0x38 | 0x33 | 0x39 | 0x48) {
            self.file = Some(q[2].into());
            if q[2] == 0x48 {
                assert_eq!(&bytes[..at], &[0, 0, 1, 2]);
            }
        }
        if q[..3] == [5, 1, 2] {
            self.file = None;
        }
        if let Some(id) = self.file
            && matches!(q[0], 6 | 7)
        {
            assert_eq!(q[1], 2);
            assert_eq!(self.base.main().mode, 2);
            let part = if q[0] == 6 {
                self.data.clear();
                self.size = u32::from_le_bytes(q[2..6].try_into().unwrap()) as usize;
                assert_eq!(self.size, self.base.main().files[&id].len());
                &q[6..]
            } else {
                &q[2..]
            };
            let count = part.len().min(self.size - self.data.len());
            self.data.extend_from_slice(&part[..count]);
            assert!(part[count..].iter().all(|&byte| byte == 0));
            if self.size == self.data.len() {
                assert_eq!(&self.data[..2], &[if id == 0x48 { 0x63 } else { 0x30 }, 0]);
                self.writes += 1;
                if !self.ignore {
                    self.base.main().files.insert(id, self.data.clone());
                }
            }
            let mut reply = vec![0; bytes.len()];
            reply[..at].copy_from_slice(&bytes[..at]);
            reply[1] = 0;
            reply[at] = q[0];
            vec![reply]
        } else {
            self.base.report(bytes, now)
        }
    }
}

fn table(product: u16, point: u8) -> Vec<u8> {
    let keys: Vec<u8> = (4..=136)
        .filter(|&key| match product {
            0x1BC0 => matches!(key,4..=101|105..=111|115..=119|122),
            0x2B14 => matches!(key,4..=40|42..=57|100..=101|105..=111|115..=119|122),
            _ => matches!(key,4..=49|51..=70|76|79..=99|105..=108|110|111|122|136),
        })
        .collect();
    let mut file = vec![0x30, 0, keys.len() as u8];
    for key in keys {
        file.extend([key, 1, point]);
    }
    file
}

#[test]
fn all_supported_keyboards_preserve_other_keys_and_confirm_the_change() {
    for (product, width, at) in [(0x1BC0, 129, 2), (0x2B14, 257, 2), (0x2B31, 65, 4), (0x2B0E, 1025, 4)] {
        let model = by_product(product).unwrap();
        let world = World::new();
        let mut base = Bragi::new(format(model), width);
        fill(base.main(), model);
        for (id, mm) in [(0x32, 20), (0x38, 12), (0x33, 35), (0x39, 34)] {
            base.main().files.insert(id, table(product, mm));
        }
        let [main, events] = infos_of(product, "ABC123", width);
        let plug = world.plug(main, Magnetic { base, at, file: None, data: vec![], size: 0, writes: 0, ignore: false });
        world.plug(events, Bragi::new(format(model), width));
        let family = family(&world, CALM);
        let id = family.found_lights()[0].id.clone();
        let lights = family.lights(&id);
        let keys = family.keys(&id);
        let hands = keys.needs_hands().then(|| Hands::on(&keys));
        let options = || lights.options().into_iter().find(|option| option.id == "actuation.4");
        assert!(options().is_none());
        eventually("software control", || {
            lights.show(&vec![Rgb::WHITE; lights.led_count()], &soon()).unwrap();
            plug.firmware.lock().unwrap().base.main().mode == 2
        });
        let option = options().unwrap_or_else(|| panic!("{}", model.name));
        if product == 0x2B0E {
            // A refused Game Mode session must leave ordinary actuation and software control available.
            let reports = plug.reports();
            assert_eq!(reports.iter().filter(|r| r[4] == 0x1b).count(), 1);
            assert!(reports.iter().all(|r| r[3] == 0));
            assert!(!lights.options().iter().any(|o| o.id.starts_with("rapid.")));
        }
        assert_eq!(option.name, "A");
        assert_eq!(option.value, OptionValue::Number(20));
        let change = |point| lights.set_option("actuation.4", &OptionValue::Number(point), &soon());
        for bad in [12, 32] {
            assert_eq!(change(bad).unwrap_err().fault, Fault::NotAllowed);
        }
        change(19).unwrap();
        change(19).unwrap();
        let mut expected = table(product, 20);
        expected[5] = 19;
        assert_eq!(plug.firmware.lock().unwrap().base.main().files[&0x32], expected);
        assert_eq!(plug.firmware.lock().unwrap().writes, 1);
        let set = |id, n| lights.set_option(id, &OptionValue::Number(n), &soon());
        assert_eq!(set("actuation.reset.4", 19).unwrap_err().fault, Fault::NotAllowed);
        assert_eq!(set("actuation.secondary.4", 34).unwrap_err().fault, Fault::NotAllowed);
        for (id, file, original, changed) in
            [("actuation.reset.4", 0x38, 12, 18), ("actuation.secondary.reset.4", 0x39, 34, 15), ("actuation.secondary.4", 0x33, 35, 23)]
        {
            set(id, changed).unwrap();
            set(id, changed).unwrap();
            let mut expected = table(product, original);
            expected[5] = changed as u8;
            assert_eq!(plug.firmware.lock().unwrap().base.main().files[&file], expected);
        }
        assert_eq!(plug.firmware.lock().unwrap().writes, 4);
        assert!(options().is_none()); // The two constraints leave just one choice.
        let dual = |on| lights.set_option("actuation.dual.4", &switch(on), &soon());
        dual(false).unwrap();
        assert!(set("actuation.secondary.4", 35).is_err());
        assert!(set("actuation.secondary.reset.4", 16).is_err());
        change(20).unwrap();
        assert!(dual(true).is_err());
        change(19).unwrap();
        dual(true).unwrap();
        set("actuation.secondary.4", 35).unwrap();
        set("actuation.reset.4", 12).unwrap();
        let writes = plug.firmware.lock().unwrap().writes;
        plug.firmware.lock().unwrap().ignore = true;
        assert_eq!(change(21).unwrap_err().fault, Fault::BadReply);
        assert_eq!(options().unwrap().value, OptionValue::Number(19));
        plug.firmware.lock().unwrap().base.main().files.get_mut(&0x39).unwrap()[4] = 0;
        assert_eq!(change(22).unwrap_err().fault, Fault::BadReply);
        plug.firmware.lock().unwrap().base.main().files.get_mut(&0x39).unwrap()[4] = 1;
        plug.firmware.lock().unwrap().base.main().files.get_mut(&0x33).unwrap()[3] = 0xFF;
        assert_eq!(change(22).unwrap_err().fault, Fault::BadReply);
        assert_eq!(plug.firmware.lock().unwrap().writes, writes + 1);
        lights.release(&soon()).unwrap();
        drop(hands);
        assert!(options().is_none());
        assert_eq!(plug.firmware.lock().unwrap().base.main().mode, 1);
    }
}

#[test]
fn game_mode_rapid_trigger_is_scoped_to_the_checked_vanguard_pro_record() {
    let world = World::new();
    let model = by_product(0x2B0E).unwrap();
    let mut base = Bragi::new(format(model), 1025);
    fill(base.main(), model);
    for (id, mm) in [(0x32, 20), (0x38, 12), (0x33, 35), (0x39, 34)] {
        base.main().files.insert(id, table(0x2B0E, mm));
    }
    let initial = vec![0x63, 0, 1, 10, 0, 19, 0, 37, 0, 34, 0, 10, 5, 5];
    base.main().files.insert(0x48, initial.clone());
    base.main().properties.insert(0xe1, vec![1]);
    let [mut main, events] = infos_of(0x2B0E, "ABC123", 1025);
    main.interface = Some(2);
    let plug = world.plug(main, Magnetic { base, at: 4, file: None, data: vec![], size: 0, writes: 0, ignore: false });
    let events = world.plug(events, Bragi::new(format(model), 1025));
    let family = family(&world, CALM);
    let id = family.found_lights()[0].id.clone();
    let lights = family.lights(&id);
    let keys = family.keys(&id);
    let _hands = Hands::on(&keys);
    let change = |id, value| lights.set_option(id, &value, &soon());
    let toggle = |enabled| change("rapid.enabled", switch(enabled));
    let number = |n| OptionValue::Number(n);
    assert!(toggle(true).is_err());
    eventually("rapid trigger", || {
        lights.show(&vec![Rgb::WHITE; lights.led_count()], &soon()).unwrap();
        lights.options().iter().any(|o| o.id == "rapid.enabled")
    });
    let reports = plug.reports();
    let setup = reports.iter().position(|r| r[4] == 0x1b).unwrap();
    assert!(reports[..setup].iter().all(|r| r[3] == 0));
    assert!(reports[setup + 1].starts_with(&[0, 0, 1, 2, 2, 0xe1, 0]));
    assert!(change("rapid.press", number(1)).is_err());
    toggle(true).unwrap();
    toggle(true).unwrap();
    assert!(change("rapid.press", number(0)).is_err());
    assert!(change("rapid.release", number(11)).is_err());
    change("rapid.press", number(1)).unwrap();
    change("rapid.release", number(10)).unwrap();
    let mut expected = initial.clone();
    expected[5] = 9;
    expected[10] = 1;
    expected[12..].copy_from_slice(&[1, 10]);
    assert_eq!(plug.firmware.lock().unwrap().base.main().files[&0x48], expected);
    change("rapid.press", number(5)).unwrap();
    change("rapid.release", number(5)).unwrap();
    toggle(false).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().base.main().files[&0x48], initial);
    plug.firmware.lock().unwrap().ignore = true;
    assert_eq!(toggle(true).unwrap_err().fault, Fault::BadReply);
    assert!(!lights.options().iter().any(|o| o.id == "rapid.press"));
    for index in [0, 2, 4, 5, 6, 8, 10, 11, 12, 13] {
        let mut bad = initial.clone();
        bad[index] = 0xff;
        plug.firmware.lock().unwrap().base.main().files.insert(0x48, bad);
        assert_eq!(toggle(true).unwrap_err().fault, Fault::BadReply);
    }
    plug.firmware.lock().unwrap().base.main().properties.insert(0xe1, vec![0]);
    assert_eq!(toggle(true).unwrap_err().fault, Fault::NotAllowed);
    let notify = || events.inject(event(format(model), 0, 1, &[0xe1, 0, 1, 0]));
    notify(); // The notification alone must not turn a feature on.
    eventually("hide Rapid Trigger outside Game Mode", || !lights.options().iter().any(|o| o.id.starts_with("rapid.")));
    let mut active = initial;
    active[3] = 20;
    active[10] = 1;
    active[11] = 20;
    plug.firmware.lock().unwrap().base.main().files.insert(0x48, active);
    plug.firmware.lock().unwrap().base.main().properties.insert(0xe1, vec![1]);
    notify();
    eventually("sensitivity only", || lights.options().iter().any(|o| o.id == "rapid.press"));
    assert_eq!(toggle(false).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(plug.firmware.lock().unwrap().writes, 7);
    lights.release(&soon()).unwrap();
    assert_eq!(plug.reports().iter().filter(|r| r[4] == 0x1b).count(), 1);
    assert!(!lights.options().iter().any(|o| o.id.starts_with("rapid.")));
}

#[test]
fn flash_tap_checks_both_keys_and_never_assigns_the_same_key_twice() {
    let world = World::new();
    let toy = Toy::plug_with(&world, by_product(0x1BC0).unwrap(), "ABC123", |target| {
        target.properties.insert(0xFE, vec![4]);
        target.properties.insert(0xFF, vec![7]);
    });
    let family = family(&world, CALM);
    let lights = family.lights("keyboard:ABC123");
    assert_eq!(lights.set_option("flash.key1", &choice("7"), &soon()).unwrap_err().fault, Fault::NotAllowed);
    for _ in 0..2 {
        lights.set_option("flash.key1", &choice("26"), &soon()).unwrap();
        lights.set_option("flash.key2", &choice("22"), &soon()).unwrap();
    }
    assert_eq!(toy.property(0xFE), [26]);
    assert_eq!(toy.property(0xFF), [22]);
    assert_eq!(toy.firmware().main().kept_writes, 2);
    assert_eq!(toy.mode(), 1);
}

#[test]
fn flash_tap_uses_physical_keys_in_each_model_and_preserves_layout_specific_positions() {
    for product in [0x1BC0, 0x2B14, 0x2B31, 0x2B0C, 0x2B0D, 0x2B0E, 0x2B0F, 0x2B21] {
        let world = World::new();
        let compact = product == 0x2B31;
        let toy = Toy::plug_with(&world, by_product(product).unwrap(), "ABC123", |target| {
            target.properties.insert(0xfe, vec![if compact { 44 } else { 80 }]);
            target.properties.insert(0xff, vec![if compact { 40 } else { 79 }]);
        });
        let family = family(&world, CALM);
        let lights = family.lights(&family.found_lights()[0].id);
        let select = |key| lights.set_option("flash.key1", &choice(key), &soon());
        let first = lights.options().into_iter().find(|o| o.id == "flash.key1").unwrap();
        assert_eq!(first.kind.fits(&choice("82")), !compact);
        assert_eq!(first.kind.fits(&choice("58")), !compact);
        assert_eq!(first.kind.fits(&choice("89")), !matches!(product, 0x2B14 | 0x2B31 | 0x2B0C));
        assert_eq!(first.kind.fits(&choice("73")), matches!(product, 0x1BC0 | 0x2B14 | 0x2B0C));
        for key in ["49", "50", "57", "71", "83", "100", "108", "122", "130", "255"] {
            assert_eq!(select(key).unwrap_err().fault, Fault::NotAllowed);
        }
        assert_eq!(select(if compact { "40" } else { "79" }).unwrap_err().fault, Fault::NotAllowed);
        assert_eq!(toy.kept_writes(), 0);
        select(if compact { "43" } else { "82" }).unwrap();
        assert_eq!(toy.property(0xfe), [if compact { 43 } else { 82 }]);
        toy.firmware().main().properties.insert(0xff, vec![255]);
        assert_eq!(select("4").unwrap_err().fault, Fault::BadReply);
        assert_eq!(toy.kept_writes(), 1);
        assert_eq!(toy.mode(), 1);
    }
}

#[test]
fn flash_tap_finishes_an_overlapping_pair_when_the_other_key_is_free() {
    let world = World::new();
    let toy = Toy::plug_with(&world, by_product(0x1BC0).unwrap(), "ABC123", |target| {
        target.properties.insert(0xFE, vec![26]);
        target.properties.insert(0xFF, vec![8]);
    });
    let family = family(&world, CALM);
    let lights = family.lights("keyboard:ABC123");
    let set = |key, value| lights.set_option(key, &choice(value), &soon());
    assert_eq!(set("flash.key1", "8").unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(toy.kept_writes(), 0);
    set("flash.key2", "21").unwrap();
    assert_eq!((toy.property(0xfe), toy.property(0xff)), (vec![8], vec![21]));
    assert_eq!(set("flash.key2", "8").unwrap_err().fault, Fault::NotAllowed);
    set("flash.key1", "26").unwrap();
    assert_eq!((toy.property(0xfe), toy.property(0xff)), (vec![26], vec![8]));
    assert_eq!(toy.kept_writes(), 4);
}
