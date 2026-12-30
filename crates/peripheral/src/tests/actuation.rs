// SPDX-License-Identifier: GPL-3.0-or-later
//! Magnetic keyboards must confirm each table before a single primary assignment can change.
use super::bench::*;
use crate::model::by_product;
use nocue_core::{color::Rgb, device::Fault, option::OptionValue};
use nocue_fakes::{Bragi, Firmware, World};
use std::time::Duration;

struct Magnetic {
    base: Bragi,
    at: usize,
    on_primary: bool,
    data: Vec<u8>,
    size: usize,
    writes: usize,
    ignore: bool,
}

impl Firmware for Magnetic {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        let at = self.at;
        let q = &bytes[at..];
        if q[..3] == [0x0D, 2, 0x32] {
            self.on_primary = true;
        }
        if q[..3] == [5, 1, 2] {
            self.on_primary = false;
        }
        if self.on_primary && matches!(q[0], 6 | 7) {
            assert_eq!(q[1], 2);
            assert_eq!(self.base.main().mode, 2);
            let part = if q[0] == 6 {
                self.data.clear();
                self.size = u32::from_le_bytes(q[2..6].try_into().unwrap()) as usize;
                assert_eq!(self.size, self.base.main().files[&0x32].len());
                &q[6..]
            } else {
                &q[2..]
            };
            let count = part.len().min(self.size - self.data.len());
            self.data.extend_from_slice(&part[..count]);
            assert!(part[count..].iter().all(|&byte| byte == 0));
            if self.size == self.data.len() {
                assert_eq!(&self.data[..2], &[0x30, 0]);
                self.writes += 1;
                if !self.ignore {
                    self.base.main().files.insert(0x32, self.data.clone());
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
        let plug = world.plug(main, Magnetic { base, at, on_primary: false, data: vec![], size: 0, writes: 0, ignore: false });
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
        plug.firmware.lock().unwrap().ignore = true;
        assert_eq!(change(21).unwrap_err().fault, Fault::BadReply);
        assert_eq!(options().unwrap().value, OptionValue::Number(19));
        plug.firmware.lock().unwrap().base.main().files.get_mut(&0x33).unwrap()[3] = 0xFF;
        assert_eq!(change(22).unwrap_err().fault, Fault::BadReply);
        assert_eq!(plug.firmware.lock().unwrap().writes, 2);
        lights.release(&soon()).unwrap();
        drop(hands);
        assert!(options().is_none());
        assert_eq!(plug.firmware.lock().unwrap().base.main().mode, 1);
    }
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
