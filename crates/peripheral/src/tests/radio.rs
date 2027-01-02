// SPDX-License-Identifier: GPL-3.0-or-later
//! Receivers, and who is behind them.
use std::{
    sync::{Arc, MutexGuard},
    thread,
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    device::{Family, Fault, Found, LightingDevice, MeterDevice},
    key::{KeyChange, KeyDevice, Press},
    limit::Limit,
    option::{OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};
use nocue_fakes::{Bragi, Fault as Trouble, Format, Plug, World};

use super::bench::*;
use crate::{
    Pace, PeripheralFamily,
    mice::KATAR_PRO_WIRELESS,
    model::{Model, Speech, all},
    receiver::{DONGLES, Dongle},
};

const RED: Rgb = Rgb::new(255, 0, 0);

fn model(name: &str) -> &'static Model {
    if name == KATAR_PRO_WIRELESS.name { &KATAR_PRO_WIRELESS } else { all().find(|model| model.name == name).unwrap() }
}

/// One receiver with everybody who is behind it.
pub struct Radio {
    dongle: &'static Dongle,
    format: Format,
    main: Plug<Bragi>,
    events: Plug<Bragi>,
    children: Vec<(u8, &'static Model)>,
}

/// What iCUE does. `online`: those that are awake, one bit for each number.
fn pair(firmware: &mut Bragi, product: u16, children: &[(u8, &str, &str)], online: u8) {
    let mut list = vec![1, 0, children.len() as u8];
    for (number, name, id) in children {
        let model = model(name);
        let [low, high] = model.products.first().copied().unwrap_or(product).to_le_bytes();
        if product == 0x2B07 {
            list.extend([0x1C, 0x1B, low, high, id.len() as u8]);
        } else {
            list.extend([0x1C, 0x1B, 0, 0, low, high, *number, id.len() as u8]);
        }
        list.extend(id.as_bytes());
        let target = firmware.target(*number);
        fill(target, model);
        if product == 0x1B62 {
            target.properties.insert(0x11, vec![0x1C, 0x1B]);
            target.properties.insert(0x12, vec![low, high]);
        }
        target.properties.insert(0x40, vec![0, 0]);
        target.properties.insert(0xE1, vec![0]);
        target.silent = online >> number & 1 == 0;
    }
    // The file comes in one report for each of them.
    list.resize(60 * children.len().max(1), 0);
    firmware.main().files.insert(0x24, list);
    firmware.main().properties.insert(0x36, vec![online]);
}

impl Radio {
    /// `children`: number, name and id. `online`: those that are awake, one bit for each number.
    pub fn plug(world: &World, product: u16, children: &[(u8, &str, &str)], online: u8) -> Self {
        let dongle = DONGLES.iter().find(|dongle| dongle.products.contains(&product)).unwrap();
        let format = if dongle.speech == Speech::First { Format::V1 } else { Format::Session };
        let mut firmware = Bragi::new(format, 65);
        pair(&mut firmware, product, children, online);
        firmware.main().properties.insert(0xE1, vec![0]);
        if !dongle.rates.is_empty() {
            firmware.main().properties.insert(1, vec![4]);
        }
        let [main, events] = infos(product, "D0NGLE");
        let children = children.iter().map(|(number, name, _)| (*number, model(name))).collect();
        Self { dongle, format, main: world.plug(main, firmware), events: world.plug(events, Bragi::new(format, 65)), children }
    }

    fn firmware(&self) -> MutexGuard<'_, Bragi> {
        self.main.firmware.lock().unwrap()
    }

    pub fn mode(&self, number: u8) -> u8 {
        self.firmware().target(number).mode
    }

    pub fn colors(&self, number: u8) -> Vec<Rgb> {
        let model = self.children.iter().find(|(of, _)| *of == number).unwrap().1;
        let writes = self.firmware().target(number).writes.clone();
        colors(model, &writes)
    }

    /// They fall asleep or wake up, and forget everything meanwhile. `tells`: the receiver says so by itself.
    pub fn online(&self, bits: u8, tells: bool) {
        {
            let mut firmware = self.firmware();
            firmware.main().properties.insert(0x36, vec![bits]);
            for (number, _) in &self.children {
                let target = firmware.target(*number);
                target.silent = bits >> number & 1 == 0;
                if target.silent {
                    target.mode = 1;
                }
            }
        }
        if tells {
            self.events.inject(event(self.format, 0, 1, &[0x36, 0, bits, 0]));
        }
    }

    pub fn unplug(&self) {
        self.main.unplug();
        self.events.unplug();
    }

    fn open(&self, family: &Arc<PeripheralFamily>) -> Arc<dyn MeterDevice> {
        let found = family.found_meters();
        family.meter(&found.iter().find(|found| found.name == self.dongle.name).unwrap().id)
    }

    pub fn is_let_go(&self) -> bool {
        self.main.open_count() + self.events.open_count() == 0
    }
}

fn brief(found: &[Found]) -> Vec<(&str, &str, Option<&str>)> {
    found.iter().map(|one| (&*one.id, &*one.name, one.parent.as_deref())).collect()
}

fn next(keys: &Arc<dyn KeyDevice>) -> Option<(String, KeyChange, Option<Press>)> {
    let event = keys.next_key(&Limit::time_only(Duration::from_millis(60))).unwrap();
    event.map(|event| (keys.keys()[event.key].id.clone(), event.change, keys.keys()[event.key].usual))
}

#[test]
fn nobody_finds_anything_behind_a_closed_receiver() {
    let world = World::new();
    let children = [(1, "M75 WIRELESS", "MOUSE1"), (2, "K100 AIR WIRELESS", "BOARD2"), (3, "SCIMITAR RGB ELITE WIRELESS", "MOUSE3")];
    let radio = Radio::plug(&world, 0x1BDC, &children, 0b110);
    let family = family(&world, QUICK);
    let receiver = [("receiver:D0NGLE", "SLIPSTREAM receiver", None)];
    assert_eq!(brief(&family.found_meters()), receiver);
    assert!(family.found_lights().is_empty() && family.found_keys().is_empty());
    assert!(radio.main.reports().is_empty() && radio.is_let_go());

    let hub = radio.open(&family);
    assert_eq!((hub.kind(), &*hub.identity().name), (Some(DeviceKind::Accessory), "SLIPSTREAM receiver"));
    let readings = hub.read(&soon()).unwrap();
    assert!(readings.iter().all(|r| r.kind == SensorKind::Switch));
    assert_eq!(
        readings.iter().map(|r| (r.name.as_str(), r.value)).collect::<Vec<_>>(),
        [
            ("Devices paired", 1.0),
            ("1 · M75 WIRELESS connected", 1.0),
            ("2 · K100 AIR WIRELESS connected", 1.0),
            ("3 · SCIMITAR RGB ELITE WIRELESS connected", 0.0),
        ]
    );
    // It only had to be asked, so it stays in its own mode, and so does everybody behind it.
    assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
    let parent = Some("receiver:D0NGLE");
    let board = ("keyboard:BOARD2", "K100 AIR WIRELESS", parent);
    let mouse = ("mouse:MOUSE1", "M75 WIRELESS", parent);
    // The third is not there now. The keyboard has extra keys but no streaming lighting.
    assert_eq!(brief(&family.found_meters()), [board, mouse, receiver[0]]);
    assert_eq!(brief(&family.found_lights()), [mouse]);
    assert_eq!(brief(&family.found_keys()), [board, mouse]);
    assert!(Family::<dyn LightingDevice>::open(&*family, board.0, &Options::new(), &soon()).unwrap().is_none());
    assert!(Family::<dyn LightingDevice>::open(&*family, "mouse:MOUSE3", &Options::new(), &soon()).unwrap().is_none());

    hub.close();
    assert!(radio.is_let_go());
    assert_eq!(brief(&family.found_meters()), receiver);
    assert!(hub.read(&soon()).unwrap_err().is_lost());
}

#[test]
fn k57_uses_only_read_queries_and_checks_the_awake_target() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1B62, &[(2, "K57 RGB WIRELESS", "ABC123")], 4);
    let family = family(&world, QUICK);
    radio.firmware().main().files.remove(&0x24);
    radio.firmware().target(2).properties.insert(0x11, vec![0, 0]);
    let hub = radio.open(&family);
    assert_eq!(family.found_meters().len(), 1);
    radio.firmware().target(2).properties.insert(0x11, vec![0x1C, 0x1B]);
    radio.firmware().target(2).properties.insert(0x12, vec![0xBC, 0x1B]);
    thread::sleep(QUICK.radio);
    hub.read(&soon()).unwrap();
    assert_eq!(family.found_meters().len(), 1);
    radio.firmware().target(2).properties.insert(0x12, vec![0x6E, 0x1B]);
    eventually("the K57", || {
        hub.read(&soon()).unwrap();
        family.found_meters().len() == 2
    });
    let meter = family.meter("keyboard:1B6E");
    assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.0);
    assert!(meter.options().is_empty() && family.found_lights().is_empty() && family.found_keys().is_empty());
    assert_eq!(radio.events.open_count(), 0);
    radio.online(6, false);
    eventually("ambiguous targets removed", || {
        hub.read(&soon()).unwrap();
        family.found_meters().len() == 1
    });
    assert!(meter.read(&soon()).unwrap_err().is_lost());
    meter.close();
    hub.close();
    assert!(radio.main.reports().iter().all(|report| report[2] == 0x02));
    assert!(radio.is_let_go());
}

#[test]
fn wireless_extra_keys_need_a_listener_and_only_touch_their_own_map_bits() {
    for (dongle, name, key, size, default) in [
        (0x1BDC, "K57 RGB WIRELESS", "g1", 137, 1),
        (0x2B00, "K100 AIR WIRELESS", "g1", 135, 0x39),
        (0x2B1B, "VANGUARD 96 WIRELESS", "g1", 139, 0x39),
        (0x2B1B, "VANGUARD 99 AIR", "s1", 141, 0x39),
    ] {
        let world = World::new();
        let radio = Radio::plug(&world, dongle, &[(2, name, "BOARD2"), (1, "M75 WIRELESS", "OTHER1")], 6);
        let mut map = vec![default; size];
        map[0] = 0;
        if default == 0x39 {
            map[105] = 0x3f;
        }
        radio.firmware().target(2).files.insert(2, map.clone());
        let family = family(&world, CALM);
        let hub = radio.open(&family);
        let id = family.found_keys().into_iter().find(|f| f.name == name).unwrap().id;
        let keys = family.keys(&id);
        assert!(!family.found_lights().iter().any(|f| f.id == id));
        assert!(!keys.keys().iter().any(|k| matches!(k.id.as_str(), "lock" | "brightness" | "stream.deck" | "a")));
        let take = |key: &str| keys.take_keys(&[key.into()].into(), &soon());
        assert_eq!(take("a").unwrap_err().fault, Fault::NotAllowed);
        take(key).unwrap();
        assert_eq!(radio.mode(2), 1);
        assert_eq!(next(&keys), None);
        assert_eq!(radio.mode(2), 6);
        assert_eq!(radio.mode(1), 1);
        map[131] -= 1;
        assert_eq!(radio.firmware().target(2).writes, [(2, map.clone())]);
        take(key).unwrap();
        let press = |from, nums: &[u8]| radio.events.inject(event(radio.format, from, 2, &bitmap(nums)));
        press(1, &[131]);
        press(2, &[4]);
        press(2, &[4, 131]);
        assert_eq!(next(&keys), Some((key.into(), KeyChange::Down, None)));
        press(2, &[4]);
        assert_eq!(next(&keys), Some((key.into(), KeyChange::Up, None)));
        assert_eq!(next(&keys), None);
        press(2, &[131]);
        assert_eq!(next(&keys), Some((key.into(), KeyChange::Down, None)));
        take(if key == "g1" { "g2" } else { "s2" }).unwrap();
        assert_eq!(next(&keys), Some((key.into(), KeyChange::Up, None)));
        press(2, &[]);
        assert_eq!(next(&keys), None);
        map[131] += 1;
        map[132] -= 1;
        assert_eq!(radio.firmware().target(2).files[&2], map);
        assert_eq!(radio.firmware().target(2).writes.len(), 2);
        keys.take_keys(&Default::default(), &soon()).unwrap();
        assert_eq!(radio.mode(2), 1);
        map[132] += 1;
        assert_eq!(radio.firmware().target(2).files[&2], map);
        assert_eq!(radio.firmware().target(2).kept_writes, 0);
        hub.close();
        assert_eq!(radio.mode(0), 1);
    }
}

#[test]
fn wireless_media_and_ai_buttons_use_their_own_bits_and_leave_profile_keys_alone() {
    for (dongle, name, size, default, buttons) in [
        (
            0x1BDC,
            "K57 RGB WIRELESS",
            137,
            1,
            &[(102, "mute"), (103, "volume.up"), (104, "volume.down"), (123, "stop"), (124, "play"), (125, "next"), (126, "previous")][..],
        ),
        (
            0x2B00,
            "K100 AIR WIRELESS",
            135,
            0x39,
            &[(102, "mute"), (103, "volume.up"), (104, "volume.down"), (124, "play"), (125, "next"), (126, "previous")],
        ),
        (0x2B1B, "VANGUARD 99 AIR", 141, 0x39, &[(137, "ai")]),
    ] {
        let world = World::new();
        let radio = Radio::plug(&world, dongle, &[(1, name, "BOARD1")], 2);
        let mut map = vec![default; size];
        map[128] = 0;
        radio.firmware().target(1).files.insert(2, map.clone());
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let keys = family.keys(&family.found_keys()[0].id);
        for id in ["profile", "record", "stream.deck", "a"] {
            assert_eq!(keys.take_keys(&[id.into()].into(), &soon()).unwrap_err().fault, Fault::NotAllowed);
        }
        keys.take_keys(&buttons.iter().map(|(_, id)| id.to_string()).collect(), &soon()).unwrap();
        assert_eq!(next(&keys), None);
        let mut wanted = map.clone();
        for &(number, id) in buttons {
            wanted[usize::from(number)] -= 1;
            radio.events.inject(event(radio.format, 1, 2, &bitmap(&[4, 128, number])));
            radio.events.inject(event(radio.format, 1, 2, &bitmap(&[4])));
            for change in [KeyChange::Down, KeyChange::Up] {
                assert_eq!(next(&keys), Some((id.into(), change, None)));
            }
        }
        keys.close();
        assert_eq!(radio.firmware().target(1).writes, [(2, wanted), (2, map)]);
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
        assert_eq!(radio.mode(1), 1);
    }
}

#[test]
fn wireless_dial_turns_need_no_map_write_and_only_makr_offers_a_checked_status_led() {
    for (dongle, name, status) in [(0x1BDC, "K70 CORE TKL WIRELESS", false), (0x2B00, "MAKR 75", true)] {
        let world = World::new();
        let radio = Radio::plug(&world, dongle, &[(1, name, "BOARD1")], 2);
        radio.firmware().target(1).files.insert(2, vec![0x39; 123]);
        radio.firmware().target(1).files.insert(0x2e, vec![0x2b, 0, 0, 255, 255, 255, 255]);
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let keys = family.keys("keyboard:BOARD1");
        let meter = family.meter("keyboard:BOARD1");
        let set = || meter.set_option("wireless.lock.color", &OptionValue::Color(RED), &soon());
        assert!(set().is_err());
        assert_eq!(keys.keys().iter().map(|key| key.id.as_str()).collect::<Vec<_>>(), ["dial.left", "dial.right"]);
        keys.take_keys(&["dial.left".into()].into(), &soon()).unwrap();
        assert_eq!(next(&keys), None);
        assert_eq!(radio.mode(1), 6);
        radio.events.inject(event(radio.format, 1, 2, &bitmap(&[4, 131])));
        radio.events.inject(event(radio.format, 1, 5, &[0, 0, 255]));
        radio.events.inject(event(radio.format, 1, 5, &[0, 0, 1]));
        assert_eq!(next(&keys), Some(("dial.left".into(), KeyChange::Clicked, Some(Press::VolumeDown))));
        assert_eq!(next(&keys), Some(("dial.right".into(), KeyChange::Clicked, Some(Press::VolumeUp))));
        assert_eq!(set().is_ok(), status);
        if status {
            set().unwrap();
            radio.firmware().target(1).files.get_mut(&0x2e).unwrap()[6] = 0;
            assert_eq!(set().unwrap_err().fault, Fault::BadReply);
        }
        keys.close();
        assert!(set().is_err());
        assert_eq!(radio.mode(1), 1);
        let expected = if status { vec![(0x2e, vec![0x2b, 0, 0, 255, 0, 0, 255])] } else { vec![] };
        assert_eq!(radio.firmware().target(1).writes, expected);
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
    }
}

#[test]
fn k65_plus_dial_and_press_use_the_single_receiver_in_mode_two() {
    for product in [0x2B10u16, 0x2B11, 0x2B23] {
        let world = World::new();
        let radio = Radio::plug(&world, 0x2B07, &[(1, "K65 PLUS WIRELESS", "BOARD1")], 2);
        radio.firmware().main().files.get_mut(&0x24).unwrap()[5..7].copy_from_slice(&product.to_le_bytes());
        radio.firmware().target(1).files.insert(2, vec![0x39; 123]);
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let keys = family.keys("keyboard:BOARD1");
        assert_eq!(keys.keys().iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["dial.press", "dial.left", "dial.right"]);
        keys.take_keys(&["dial.press".into()].into(), &soon()).unwrap();
        assert_eq!(next(&keys), None);
        assert_eq!((radio.mode(0), radio.mode(1)), (2, 2));
        radio.events.inject(event(radio.format, 1, 5, &[0, 0, 1]));
        radio.events.inject(event(radio.format, 1, 2, &bitmap(&[137, 4])));
        radio.events.inject(event(radio.format, 1, 2, &bitmap(&[4])));
        assert_eq!(next(&keys), Some(("dial.right".into(), KeyChange::Clicked, Some(Press::VolumeUp))));
        assert_eq!(next(&keys), Some(("dial.press".into(), KeyChange::Down, Some(Press::Mute))));
        assert_eq!(next(&keys), Some(("dial.press".into(), KeyChange::Up, Some(Press::Mute))));
        keys.close();
        assert_eq!(radio.mode(1), 1);
        assert!(radio.firmware().target(1).writes.is_empty());
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
    }
}

#[test]
fn k100_air_changes_only_the_checked_passing_lock_button_colour_during_control() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1bdc, &[(1, "K100 AIR WIRELESS", "BOARD1")], 2);
    let mut bar = vec![0x2b, 0];
    bar.extend([
        0, 0, 0, 0, 0, 2, 255, 255, 255, 255, 1, 0, 0, 0, 0, 3, 0, 0, 0, 255, 0x72, 255, 0, 0, 255, 0x71, 0, 0, 0, 0, 0x80, 0, 0, 0, 0,
        0x6c, 0, 0, 0, 0,
    ]);
    radio.firmware().target(1).files.insert(0x2e, bar.clone());
    radio.firmware().target(1).files.insert(2, vec![0x39; 135]);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let meter = family.meter("keyboard:BOARD1");
    let keys = family.keys("keyboard:BOARD1");
    let color = || meter.options().into_iter().find(|o| o.id == "wireless.lock.color");
    let set = |rgb| meter.set_option("wireless.lock.color", &OptionValue::Color(rgb), &soon());
    assert!(color().is_none() && set(RED).is_err());
    keys.take_keys(&["g2".into()].into(), &soon()).unwrap();
    assert_eq!(next(&keys), None);
    assert_eq!(color().unwrap().value, OptionValue::Color(RED));
    assert!(!color().unwrap().is_kept);
    for _ in 0..2 {
        set(Rgb::new(1, 2, 3)).unwrap();
    }
    bar[23..26].copy_from_slice(&[1, 2, 3]);
    assert_eq!(radio.firmware().target(1).files[&0x2e], bar);
    radio.firmware().target(1).files.get_mut(&0x2e).unwrap()[22] = 0x71;
    assert_eq!(set(RED).unwrap_err().fault, Fault::BadReply);
    assert_eq!(color().unwrap().value, OptionValue::Color(Rgb::new(1, 2, 3)));
    keys.close();
    assert!(color().is_none() && set(RED).is_err());
    assert_eq!(radio.mode(1), 1);
    assert_eq!(radio.firmware().target(1).writes.iter().map(|w| w.0).collect::<Vec<_>>(), [2, 0x2e, 2]);
    bar[23..26].copy_from_slice(&[255, 0, 0]);
    radio.firmware().target(1).files.insert(0x2e, bar);
    let again = family.keys("keyboard:BOARD1");
    again.take_keys(&["g2".into()].into(), &soon()).unwrap();
    assert_eq!(next(&again), None);
    assert_eq!(color().unwrap().value, OptionValue::Color(Rgb::new(1, 2, 3)));
    assert_eq!(radio.firmware().target(1).files[&0x2e][23..26], [1, 2, 3]);
    assert_eq!(radio.firmware().target(1).kept_writes, 0);
}

#[test]
fn wireless_key_control_rechecks_the_pairing_before_taking_or_changing_the_map() {
    for active in [false, true] {
        let world = World::new();
        let radio = Radio::plug(&world, 0x1BDC, &[(1, "K57 RGB WIRELESS", "BOARD1")], 2);
        radio.firmware().target(1).files.insert(2, vec![1; 137]);
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let keys = family.keys("keyboard:BOARD1");
        keys.take_keys(&["g1".into()].into(), &soon()).unwrap();
        if active {
            assert_eq!(next(&keys), None);
            assert_eq!(radio.mode(1), 6);
        }
        pair(&mut radio.firmware(), 0x1BDC, &[(1, "K57 RGB WIRELESS", "BOARD2")], 2);
        radio.main.clear();
        if active {
            assert!(keys.take_keys(&["g2".into()].into(), &soon()).unwrap_err().is_lost());
        } else {
            assert!(keys.next_key(&soon()).unwrap_err().is_lost());
            assert_eq!(radio.mode(0), 1);
        }
        keys.close();
        let reports = radio.main.reports();
        assert!(!reports.is_empty() && reports.iter().all(|report| report[1] == 8));
    }
}

#[test]
fn wireless_key_map_fails_closed_on_a_bad_layout_missing_file_or_changed_ownership() {
    for (layout, map) in [(3, Some(vec![1; 137])), (1, None), (1, Some(vec![1; 136])), (2, Some(vec![0; 137]))] {
        let world = World::new();
        let radio = Radio::plug(&world, 0x1BDC, &[(1, "K57 RGB WIRELESS", "BOARD1")], 2);
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        radio.firmware().target(1).properties.insert(0x41, vec![layout]);
        if let Some(map) = map {
            radio.firmware().target(1).files.insert(2, map);
        }
        let keys = family.keys("keyboard:BOARD1");
        keys.take_keys(&["g1".into()].into(), &soon()).unwrap();
        assert!(keys.next_key(&soon()).is_err());
        assert_eq!(radio.mode(1), 1);
        assert!(radio.firmware().target(1).writes.is_empty());
        if layout == 3 {
            assert_eq!(radio.mode(0), 1);
        }
    }
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "K57 RGB WIRELESS", "BOARD1")], 2);
    radio.events.unplug();
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    assert!(family.found_keys().is_empty());
    assert_eq!(radio.mode(0), 1);
}

#[test]
fn wireless_keyboard_settings_leave_profiles_keys_and_the_receiver_alone() {
    let mut tested = 0;
    for model in all().filter(|model| model.has_battery && model.keyboard().is_some()) {
        let world = World::new();
        let product = match model.speech {
            Speech::First if model.products.contains(&0x2B10) => 0x2B07,
            Speech::First => 0x1BDC,
            _ => 0x2B1B,
        };
        let radio = Radio::plug(&world, product, &[(1, model.name, "ABC123")], 2);
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let id = family.found_meters().into_iter().find(|item| item.parent.is_some()).unwrap().id;
        let cable: Options = [("brightness".into(), OptionValue::Number(25)), ("sleep.time".into(), choice("30"))].into();
        let meter = Family::<dyn MeterDevice>::open(&*family, &id, &cable, &soon()).unwrap().unwrap();
        let options = meter.options();
        assert_eq!(
            options.len(),
            if model.products.contains(&0x2B02) {
                2
            } else if model.products.contains(&0x1BAB) {
                7
            } else {
                6
            },
            "{}",
            model.name
        );
        assert_eq!((&*options[0].id, &*options[1].id), ("wireless.brightness", "wireless.sleep.time"));
        assert_eq!(options[1].value, choice("15"));
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
        assert_eq!(options[1].kind.fits(&choice("never")), model.products.contains(&0x1BAB));
        assert_eq!(options[1].kind.fits(&choice("1")), product != 0x2B07);
        radio.main.clear();
        let (register, value, bytes) = if model.products.contains(&0x1B6E) {
            (0x44, choice("2"), vec![2])
        } else {
            (0x02, OptionValue::Number(70), 700u16.to_le_bytes().to_vec())
        };
        for _ in 0..2 {
            meter.set_option("wireless.brightness", &value, &soon()).unwrap();
            meter.set_option("wireless.sleep.time", &choice("5"), &soon()).unwrap();
        }
        assert_eq!(radio.firmware().target(1).properties[&register], bytes);
        assert_eq!(radio.firmware().target(1).properties[&0x0E], 300_000u32.to_le_bytes());
        assert_eq!(radio.firmware().target(1).kept_writes, 2);
        assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
        assert_eq!(meter.options()[0].value, value);
        assert_eq!(meter.options()[1].value, choice("5"));
        if !model.products.contains(&0x2B02) {
            meter.set_option("wireless.lock.alttab", &switch(true), &soon()).unwrap();
            assert_eq!(radio.firmware().target(1).properties[&0x4a], [3]);
        }
        if model.products.contains(&0x1BAB) {
            meter.set_option("wireless.brightness.auto", &switch(true), &soon()).unwrap();
            assert_eq!(radio.firmware().target(1).properties[&0xc4], [1]);
        }
        let at = if model.speech == Speech::First { 2 } else { 4 };
        for report in radio.main.reports() {
            assert!(report[at] == 2 || (report[at] == 1 && matches!(report[at + 1], 0x02 | 0x44 | 0x0E | 0x4A | 0xC4)));
        }
        tested += 1;
    }
    assert_eq!(tested, 8);
}

#[test]
fn k100_air_sleep_off_and_back_only_change_confirmed_properties() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "K100 AIR WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let meter = family.meter("keyboard:ABC123");
    radio.main.clear();
    for _ in 0..2 {
        meter.set_option("wireless.sleep.time", &choice("never"), &soon()).unwrap();
    }
    assert_eq!(radio.firmware().target(1).properties[&0x0d], [0]);
    assert_eq!(radio.firmware().target(1).kept_writes, 1);
    meter.close();
    let meter = family.meter("keyboard:ABC123");
    assert_eq!(meter.options()[1].value, choice("never"));
    meter.set_option("wireless.sleep.time", &choice("10"), &soon()).unwrap();
    let writes = radio.main.reports().into_iter().filter(|bytes| bytes[2] == 1).collect::<Vec<_>>();
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0][..6], [0, 9, 1, 0x0D, 0, 0]);
    assert_eq!(writes[1][..9], [0, 9, 1, 0x0E, 0, 0xC0, 0x27, 0x09, 0]);
    assert_eq!(writes[2][..6], [0, 9, 1, 0x0D, 0, 1]);
    assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
}

#[test]
fn wireless_vanguard_can_pick_the_two_flash_tap_keys() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2B1B, &[(1, "VANGUARD 96 WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    radio.firmware().target(1).properties.insert(0xFE, vec![4]);
    radio.firmware().target(1).properties.insert(0xFF, vec![7]);
    let id = family.found_meters().into_iter().find(|device| device.parent.is_some()).unwrap().id;
    let meter = family.meter(&id);
    meter.set_option("wireless.flash.key1", &choice("26"), &soon()).unwrap();
    meter.set_option("wireless.flash.key2", &choice("22"), &soon()).unwrap();
    meter.set_option("wireless.flash.tap", &choice("last"), &soon()).unwrap();
    assert_eq!(radio.firmware().target(1).properties[&0xFE], [26]);
    assert_eq!(radio.firmware().target(1).properties[&0xFF], [22]);
    meter.set_option("wireless.flash.key1", &choice("80"), &soon()).unwrap();
    meter.set_option("wireless.flash.key2", &choice("79"), &soon()).unwrap();
    assert_eq!(radio.firmware().target(1).properties[&0xFE], [80]);
    assert_eq!(radio.firmware().target(1).properties[&0xFF], [79]);
    assert_eq!(meter.set_option("wireless.flash.key2", &choice("73"), &soon()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
    assert!(radio.firmware().target(1).writes.is_empty());
}

#[test]
fn wireless_tilts_only_work_for_the_mouse_that_owns_the_slot() {
    for name in ["DARKSTAR RGB WIRELESS", "M65 RGB ULTRA WIRELESS"] {
        let world = World::new();
        let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "OTHER1"), (2, name, "OWNER2")], 6);
        support_tilts(radio.firmware().target(2));
        let family = family(&world, CALM);
        let _hub = radio.open(&family);
        let lights = family.lights("mouse:OWNER2");
        let keys = family.keys("mouse:OWNER2");
        let enable = |on| lights.set_option("tilt.left", &switch(on), &soon());
        enable(true).unwrap();
        assert_eq!(radio.firmware().target(2).properties[&0xbd], [1]);
        keys.take_keys(&["tilt.left".into()].into(), &soon()).unwrap();
        assert_eq!(next(&keys), None);
        for from in [1, 2] {
            radio.events.inject(event(radio.format, from, 9, &[0, 1, 2, 0, 0]));
        }
        assert_eq!(next(&keys), Some(("tilt.left".into(), KeyChange::Clicked, None)));
        assert_eq!(next(&keys), None);
        pair(&mut radio.firmware(), 0x1BDC, &[(1, "M75 WIRELESS", "OTHER1"), (2, name, "REPLACEMENT2")], 6);
        radio.main.clear();
        assert!(enable(false).unwrap_err().is_lost());
        assert!(radio.main.reports().iter().all(|report| report[1] == 8));
        assert_eq!(radio.firmware().target(2).kept_writes, 1);
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
    }
}

#[test]
fn scimitar_power_options_are_confirmed_on_the_radio() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "SCIMITAR RGB ELITE WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    radio.firmware().target(1).properties.insert(0x0B, vec![0]);
    radio.firmware().target(1).properties.insert(0xD7, vec![0]);
    radio.firmware().target(1).properties.insert(0x02, 700u16.to_le_bytes().to_vec());
    let lights = family.lights("mouse:ABC123");
    let level = || lights.options().into_iter().find(|o| o.id == "mouse.brightness").unwrap().value;
    assert_eq!(level(), OptionValue::Number(70));
    lights.set_option("brightness", &OptionValue::Number(50), &soon()).unwrap();
    assert_eq!(radio.firmware().target(1).kept_writes, 0);
    for _ in 0..2 {
        lights.set_option("power.saving", &switch(true), &soon()).unwrap();
        lights.set_option("motion.saving", &switch(true), &soon()).unwrap();
        lights.set_option("mouse.brightness", &OptionValue::Number(45), &soon()).unwrap();
    }
    assert_eq!(level(), OptionValue::Number(45));
    assert_eq!(radio.firmware().target(1).properties[&0x02], 450u16.to_le_bytes());
    assert_eq!(radio.firmware().target(1).kept_writes, 3);
    let at = radio.firmware().commands;
    radio.firmware().reject = Some(at + 3);
    assert_eq!(lights.set_option("mouse.brightness", &OptionValue::Number(60), &soon()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(radio.firmware().target(1).kept_writes, 4);
    assert_eq!(level(), OptionValue::Number(45));
    assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
    radio.online(0, false);
    assert_eq!(lights.set_option("mouse.brightness", &OptionValue::Number(30), &soon()).unwrap_err().fault, Fault::Timeout);
    radio.online(0, true);
    eventually("asleep", || !family.receivers.all()[0].is_awake(1));
    assert_eq!(lights.set_option("motion.saving", &switch(false), &soon()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(level(), OptionValue::Number(45));
    radio.online(2, true);
    eventually("awake", || {
        hub.read(&soon()).unwrap();
        family.receivers.all()[0].is_awake(1)
    });
    let _hands = Hands::on(&family.keys("mouse:ABC123"));
    eventually("scimitar over radio", || {
        lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
        radio.mode(1) == 2
    });
    assert!(!lights.options().iter().any(|o| o.id == crate::unit::CALIBRATION));
    assert!(lights.set_option(crate::unit::CALIBRATION, &choice("start"), &soon()).is_err());
    assert_eq!(radio.firmware().target(1).kept_writes, 4);
}

#[test]
fn sleeping_or_refusing_keyboard_does_not_queue_changes_or_enter_software_mode() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "K100 AIR WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let meter = family.meter("keyboard:ABC123");
    let change = || meter.set_option("wireless.brightness", &OptionValue::Number(50), &soon());
    radio.main.clear();
    let at = radio.firmware().commands;
    radio.firmware().reject = Some(at + 2);
    assert_eq!(change().unwrap_err().fault, Fault::BadReply);
    assert_eq!(radio.main.reports().len(), 2);
    assert_eq!(meter.options()[0].value, OptionValue::Number(100));
    // A missing read-back is not confirmation either.
    radio.firmware().reject = Some(at + 5);
    assert_eq!(change().unwrap_err().fault, Fault::BadReply);
    assert_eq!(meter.options()[0].value, OptionValue::Number(100));
    assert_eq!(radio.firmware().target(1).kept_writes, 1);
    radio.online(0, true);
    eventually("asleep", || !family.receivers.all()[0].is_awake(1));
    radio.main.clear();
    assert_eq!(change().unwrap_err().fault, Fault::NotAllowed);
    assert!(radio.main.reports().is_empty());
    assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
}

#[test]
fn unknown_or_disabled_wireless_settings_leave_the_battery_available() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2B07, &[(1, "K65 PLUS WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    radio.firmware().target(1).properties.remove(&0x02);
    radio.firmware().target(1).properties.remove(&0x4A);
    radio.firmware().target(1).properties.insert(0x0D, vec![0]);
    let meter = family.meter("keyboard:ABC123");
    assert!(meter.options().is_empty());
    assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.0);
}

/// Every receiver with everything that can be behind it: all wireless mice and keyboards of its generation.
#[test]
fn every_wireless_model_behind_its_receiver() {
    for dongle in DONGLES {
        let is_new = dongle.speech != Speech::First;
        let models: Vec<&str> = match dongle.products[0] {
            0x1B62 => vec!["K57 RGB WIRELESS"],
            0x1B94 => vec![KATAR_PRO_WIRELESS.name],
            0x2B07 => vec!["K65 PLUS WIRELESS"],
            _ => {
                let fits = |model: &&Model| model.has_battery && (model.speech != Speech::First) == is_new;
                all().filter(fits).map(|model| model.name).collect()
            }
        };
        for (n, name) in models.iter().enumerate() {
            let world = World::new();
            let product = dongle.products[n % dongle.products.len()];
            let radio = Radio::plug(&world, product, &[(1, name, "ABC123")], 2);
            let family = family(&world, QUICK);
            let hub = radio.open(&family);
            let model = model(name);
            let found = family.found_meters();
            let found = found.iter().find(|found| found.name == *name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(
                found.id.ends_with(":ABC123"),
                !model.is_nameless && *name != KATAR_PRO_WIRELESS.name && product != 0x1B62,
                "{}",
                found.id
            );

            let meter = family.meter(&found.id);
            let values: Vec<_> = meter.read(&soon()).unwrap().into_iter().map(|one| (one.id, one.kind, one.value)).collect();
            assert_eq!(values, [("battery".into(), SensorKind::Battery, 75.0), ("charging".into(), SensorKind::Switch, 0.0)], "{name}");
            assert_eq!(meter.options().is_empty(), model.shines(false) || product == 0x1B62, "{name}");

            let is_lit = model.shines(false);
            assert_eq!(family.found_lights().len(), usize::from(is_lit), "{name}");
            if is_lit {
                let (lights, keys) = (family.lights(&found.id), family.keys(&found.id));
                let hands = keys.needs_hands().then(|| Hands::on(&keys));
                assert!(!lights.options().iter().any(|option| option.id == "polling.rate"), "{name}");
                lights.set_option("dpi.light", &switch(false), &soon()).unwrap();
                eventually("lit", || {
                    lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
                    radio.mode(1) == 2 && radio.firmware().target(1).writes.len() > 1 && radio.colors(1).contains(&RED)
                });
                assert_eq!(radio.mode(0), 2, "{name}");
                drop(hands);
                lights.close();
                keys.close();
            }
            assert_eq!(radio.mode(1), 1, "{name}");
            assert_eq!(radio.firmware().target(1).kept_writes, 0, "{name}");
            hub.close();
            assert!(radio.is_let_go() && radio.mode(0) == 1, "{name}");
        }
    }
}

/// The mice first, then the receiver, also if nobody has said goodbye to the mice yet.
#[test]
fn a_receiver_takes_its_children_along() {
    let world = World::new();
    let children = [(1, "M75 WIRELESS", "MOUSE1"), (2, "IRONCLAW RGB WIRELESS", "MOUSE2")];
    let radio = Radio::plug(&world, 0x1B81, &children, 0b110);
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    let (one, two) = (family.lights("mouse:MOUSE1"), family.lights("mouse:MOUSE2"));
    for lights in [&one, &two] {
        lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
    }
    assert_eq!([0, 1, 2].map(|number| radio.mode(number)), [2; 3]);
    radio.main.clear();
    hub.close();
    assert_eq!([0, 1, 2].map(|number| radio.mode(number)), [1; 3]);
    let goodbyes: Vec<_> = radio.main.reports().iter().filter(|report| report[2..6] == [1, 3, 0, 1]).map(|report| report[1]).collect();
    assert_eq!(goodbyes, [9, 10, 8]);
    assert!(one.show(&vec![RED; one.led_count()], &soon()).unwrap_err().is_lost());
}

#[test]
fn buttons_find_their_mouse() {
    let world = World::new();
    let children = [(1, "M75 WIRELESS", "MOUSE1"), (2, "SCIMITAR RGB ELITE WIRELESS", "MOUSE2")];
    let radio = Radio::plug(&world, 0x2B00, &children, 0b110);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let (keys, other) = (family.keys("mouse:MOUSE2"), family.keys("mouse:MOUSE1"));
    let lights = family.lights("mouse:MOUSE2");
    assert_eq!((next(&keys), next(&other)), (None, None));
    lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
    let press = |from, numbers: &[u8]| radio.events.inject(event(Format::V1, from, 2, &bitmap(numbers)));
    press(1, &[5]);
    press(2, &[5]);
    press(3, &[5]);
    assert_eq!(next(&keys), Some(("side1".into(), KeyChange::Down, Some(Press::Key(30)))));
    assert_eq!((next(&keys), next(&other)), (None, None));
    // The battery tells its own news.
    let meter = family.meter("mouse:MOUSE2");
    let level = || meter.read(&soon()).unwrap()[0].value;
    assert_eq!(level(), 75.0);
    radio.events.inject(event(Format::V1, 2, 1, &[0x0F, 0, 0x2C, 1]));
    eventually("30 %", || level() == 30.0);
}

#[test]
fn asleep_and_awake_again() {
    for (product, name) in [(0x1BDC, "M75 WIRELESS"), (0x2B1B, "NIGHTSWORD V2 WIRELESS")] {
        for tells in [true, false] {
            let world = World::new();
            let radio = Radio::plug(&world, product, &[(1, name, "MOUSE1")], 2);
            let family = family(&world, QUICK);
            let hub = radio.open(&family);
            let (lights, meter) = (family.lights("mouse:MOUSE1"), family.meter("mouse:MOUSE1"));
            // Another colour each time, so that there is always something to send.
            let count = std::cell::Cell::new(0u8);
            let show = || {
                count.set(count.get().wrapping_add(1));
                lights.show(&vec![Rgb::new(255, count.get(), 0); lights.led_count()], &soon())
            };
            show().unwrap();
            assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.0);

            radio.online(0, tells);
            let read = || hub.read(&soon()).unwrap();
            eventually("nobody talks to it any more", || {
                read();
                show().unwrap();
                let before = radio.main.reports().len();
                (0..3).for_each(|_| show().unwrap());
                before == radio.main.reports().len()
            });
            // It is still there, with the battery that it had, and it can be set.
            assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.0);
            assert_eq!(family.found_lights().len(), 1);
            lights.set_option("angle.snapping", &switch(true), &soon()).unwrap();
            assert_eq!(radio.firmware().target(1).properties[&7], [0]);

            radio.online(2, tells);
            eventually("lit again", || {
                read();
                show().unwrap();
                radio.mode(1) == 2
            });
            eventually("what was set meanwhile", || radio.firmware().target(1).properties[&7] == [1]);
            assert_eq!(radio.firmware().target(1).kept_writes, 1, "{name}");
        }
    }
}

#[test]
fn somebody_who_stays_away_is_gone() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    let family = family(&world, Pace { patience: Duration::from_millis(100), ..QUICK });
    let hub = radio.open(&family);
    let lights = family.lights("mouse:MOUSE1");
    radio.online(0, true);
    eventually("gone", || lights.show(&vec![RED; lights.led_count()], &soon()).is_err_and(|e| e.is_lost()));
    assert!(family.found_lights().is_empty());
    lights.close();
    radio.online(2, true);
    eventually("back", || {
        hub.read(&soon()).unwrap();
        family.found_lights().len() == 1
    });
    let lights = family.lights("mouse:MOUSE1");
    lights.show(&[RED; 2], &soon()).unwrap();
    assert_eq!(radio.mode(1), 2);
}

/// In software mode a mouse does not sleep by itself, so noCUE lets go of it when nobody uses it.
#[test]
fn a_mouse_that_nobody_uses_may_sleep() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    let family = family(&world, QUICK);
    let _hub = radio.open(&family);
    let lights = family.lights("mouse:MOUSE1");
    let show = || lights.show(&[RED; 2], &soon()).unwrap();
    let idle = |seconds: u16| _ = radio.firmware().target(1).properties.insert(0x40, seconds.to_le_bytes().to_vec());
    let stays = |mode: u8| {
        for _ in 0..30 {
            show();
            thread::sleep(Duration::from_millis(5));
            assert_eq!(radio.mode(1), mode);
        }
    };
    // A number that has always been high says nothing.
    idle(60_000);
    show();
    stays(2);
    // A quarter of an hour is what the mouse says.
    idle(3);
    stays(2);
    idle(899);
    stays(2);
    idle(900);
    eventually("let go", || {
        show();
        radio.mode(1) == 1
    });
    stays(1);
    idle(0);
    eventually("in use again", || {
        show();
        radio.mode(1) == 2
    });
    // Unless the user does not want that.
    lights.set_option("sleep.time", &choice("never"), &soon()).unwrap();
    idle(60_000);
    stays(2);
}

#[test]
fn the_cable_comes_first() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "ABC123")], 2);
    let family = family(&world, QUICK);
    let hub = radio.open(&family);
    let by_radio = family.lights("mouse:ABC123");
    by_radio.show(&[RED; 2], &soon()).unwrap();
    assert!(by_radio.max_fps() < 30);

    // Somebody plugs it in, and it leaves its receiver.
    let toy = Toy::plug(&world, model("M75 WIRELESS"));
    radio.online(0, true);
    assert_eq!(brief(&family.found_lights()), [("mouse:ABC123", "M75 WIRELESS", None)]);
    assert!(by_radio.show(&[RED; 2], &soon()).unwrap_err().is_lost());
    by_radio.close();
    let by_cable = family.lights("mouse:ABC123");
    by_cable.show(&[RED; 2], &soon()).unwrap();
    assert_eq!((toy.mode(), by_cable.max_fps()), (2, 30));
    assert!(by_cable.options().iter().any(|option| option.id == "polling.rate"));

    toy.unplug();
    radio.online(2, true);
    assert!(by_cable.show(&[Rgb::WHITE; 2], &soon()).unwrap_err().is_lost());
    eventually("behind its receiver again", || {
        hub.read(&soon()).unwrap();
        family.found_lights().first().is_some_and(|found| found.parent.as_deref() == Some("receiver:D0NGLE"))
    });
}

#[test]
fn a_polling_rate_for_everybody() {
    for (product, highest) in [(0x1BDC, "1000"), (0x2B1B, "8000")] {
        let world = World::new();
        let radio = Radio::plug(&world, product, &[], 0);
        let family = family(&world, CALM);
        let hub = radio.open(&family);
        let options = hub.options();
        assert_eq!((options.len(), &*options[0].id, &options[0].value), (1, "polling.rate", &choice("1000")));
        hub.set_option("polling.rate", &choice(highest), &soon()).unwrap();
        hub.set_option("polling.rate", &choice("500"), &soon()).unwrap();
        hub.set_option("polling.rate", &choice("500"), &soon()).unwrap();
        assert_eq!(radio.firmware().main().properties[&1], [3]);
        assert_eq!(radio.firmware().main().kept_writes, if highest == "1000" { 1 } else { 2 });
        for value in [choice("9000"), choice(""), switch(true)] {
            assert_eq!(hub.set_option("polling.rate", &value, &soon()).unwrap_err().fault, Fault::NotAllowed);
        }
        hub.close();
        // What the user has chosen comes back, without writing it once more.
        let options: Options = [("polling.rate".into(), choice("500"))].into();
        let writes = radio.firmware().main().kept_writes;
        let hub = Family::<dyn MeterDevice>::open(&*family, "receiver:D0NGLE", &options, &soon()).unwrap().unwrap();
        assert_eq!((hub.options()[0].value.clone(), radio.firmware().main().kept_writes), (choice("500"), writes));
    }
}

#[test]
fn receiver_rates_are_confirmed_without_repeating_a_write_after_a_lost_acknowledgement() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[], 0);
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    let rate = || hub.options()[0].value.clone();
    radio.main.fault(Trouble::Pass);
    radio.main.fault(Trouble::Wrong { at: 3, byte: 3 });
    hub.set_option("polling.rate", &choice("500"), &soon()).unwrap();
    assert_eq!(rate(), choice("500"));
    assert_eq!(radio.mode(0), 1);
    assert_eq!(radio.firmware().main().kept_writes, 1);
    let at = radio.firmware().commands;
    radio.firmware().reject = Some(at + 3);
    assert_eq!(hub.set_option("polling.rate", &choice("1000"), &soon()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(rate(), choice("500"));
    assert_eq!(radio.firmware().main().kept_writes, 2);
    hub.set_option("polling.rate", &choice("1000"), &soon()).unwrap();
    assert_eq!(rate(), choice("1000"));
    assert_eq!(radio.firmware().main().kept_writes, 2);
    assert_eq!(radio.mode(0), 1);
}

/// A new receiver wants to know who talks to it, and so does everybody behind it, each time it wakes up.
#[test]
fn everybody_logs_in() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2B1B, &[(1, "SABRE V3 PRO", "x"), (2, "VANGUARD 96 WIRELESS", "y")], 0b110);
    let family = family(&world, QUICK);
    let hub = radio.open(&family);
    let logins = || {
        let is_login = |report: &&Vec<u8>| report[4..6] == [0x1B, 1];
        radio.main.reports().iter().filter(is_login).map(|report| (report[1], report[3])).collect::<Vec<_>>()
    };
    assert_eq!(logins(), [(0, 1)]);
    // Everything else goes to the second session.
    assert!(radio.main.reports().iter().skip(1).filter(|report| report[1] == 0).all(|report| report[2..4] == [1, 2]));
    // Neither has an id that counts, so they go by their products.
    let lights = family.lights("mouse:2B43");
    assert_eq!(logins(), [(0, 1), (1, 1)]);
    family.meter("keyboard:2B0F").read(&soon()).unwrap();
    assert_eq!(logins(), [(0, 1), (1, 1), (2, 1)]);
    lights.show(&[RED], &soon()).unwrap();
    radio.online(0b100, true);
    radio.online(0b110, true);
    eventually("lit again", || {
        hub.read(&soon()).unwrap();
        lights.show(&[RED], &soon()).unwrap();
        logins().len() == 4 && radio.mode(1) == 2
    });
    assert_eq!(logins()[3], (1, 1));
}

/// The receiver is pulled out after each single answer, or something is wrong with that answer.
#[test]
fn a_receiver_in_any_trouble() {
    let troubles = [
        Trouble::Unplug,
        Trouble::Silent,
        Trouble::Short(5),
        Trouble::Double,
        Trouble::Wrong { at: 3, byte: 7 },
        Trouble::Wrong { at: 5, byte: 0xFF },
    ];
    let run = |product: u16, trouble: Trouble, after: usize| {
        let world = World::new();
        let is_new = product == 0x2B1B;
        let names = if is_new { ["NIGHTSWORD V2 WIRELESS", "VANGUARD 99 AIR"] } else { ["DARKSTAR RGB WIRELESS", "K57 RGB WIRELESS"] };
        let radio = Radio::plug(&world, product, &[(1, names[0], "MOUSE1"), (2, names[1], "BOARD2")], 0b110);
        let family = family(&world, CALM);
        (0..after).for_each(|_| radio.main.fault(Trouble::Pass));
        radio.main.fault(trouble);
        let result = (|| {
            let hub = Family::<dyn MeterDevice>::open(&*family, "receiver:D0NGLE", &Options::new(), &soon())?
                .ok_or_else(nocue_core::device::DeviceError::stopped)?;
            let mut result = Ok(());
            for found in family.found_meters().iter().filter(|found| found.parent.is_some()) {
                let meter = Family::<dyn MeterDevice>::open(&*family, &found.id, &Options::new(), &soon());
                result = result.and(meter.and_then(|meter| meter.map_or(Ok(vec![]), |meter| meter.read(&soon()))).map(|_| ()));
            }
            for found in family.found_lights() {
                let lights = Family::<dyn LightingDevice>::open(&*family, &found.id, &Options::new(), &soon());
                let lit = lights.and_then(|lights| lights.map_or(Ok(()), |lights| lights.show(&vec![RED; lights.led_count()], &soon())));
                result = result.and(lit);
            }
            let read = hub.read(&soon()).map(|_| ());
            hub.close();
            result.and(read)
        })();
        eventually("closed", || radio.is_let_go());
        if !matches!(trouble, Trouble::Unplug) {
            assert_eq!([0, 1, 2].map(|number| radio.mode(number)), [1; 3], "{product:04X} {trouble:?} {after}: {result:?}");
        }
        result
    };
    thread::scope(|scope| {
        for product in [0x1BDC, 0x2B1B] {
            for trouble in troubles {
                scope.spawn(move || (0..70).step_by(2).for_each(|after| _ = run(product, trouble, after)));
            }
        }
    });
}

/// Without its second collection, everybody behind it still tells the battery, but nobody gets lights.
#[test]
fn a_deaf_receiver() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    radio.events.unplug();
    let family = family(&world, QUICK);
    let _hub = radio.open(&family);
    assert_eq!(family.meter("mouse:MOUSE1").read(&soon()).unwrap().len(), 2);
    let error = family.lights("mouse:MOUSE1").show(&[RED; 2], &soon()).unwrap_err();
    assert!(error.message.contains("cannot hear"), "{error}");
    assert_eq!([radio.mode(0), radio.mode(1)], [1, 1]);
    let events = world.plug(radio.events.info().clone(), Bragi::new(Format::V1, 65));
    let lights = family.lights("mouse:MOUSE1");
    lights.show(&[RED; 2], &soon()).unwrap();
    assert_eq!(events.open_count(), 1);
    assert_eq!(radio.mode(1), 2);
}

/// Some may not say at once who is awake. Then everybody is asked.
#[test]
fn a_receiver_that_does_not_know_who_is_there() {
    let world = World::new();
    let children = [(1, "M75 WIRELESS", "MOUSE1"), (2, "HARPOON RGB WIRELESS", "MOUSE2")];
    let radio = Radio::plug(&world, 0x1BA6, &children, 0b100);
    radio.firmware().main().properties.remove(&0x36);
    let family = family(&world, QUICK);
    let hub = radio.open(&family);
    assert_eq!(brief(&family.found_lights()), [("mouse:MOUSE2", "HARPOON RGB WIRELESS", Some("receiver:D0NGLE"))]);
    radio.firmware().target(1).silent = false;
    eventually("both", || {
        hub.read(&soon()).unwrap();
        family.found_lights().len() == 2
    });
}

#[test]
fn numbers_for_the_app() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    radio.firmware().target(1).properties.insert(0x0F, vec![0, 0]);
    radio.firmware().target(1).properties.insert(0x10, vec![1]);
    let family = family(&world, QUICK);
    let _hub = radio.open(&family);
    let meter = family.meter("mouse:MOUSE1");
    let read = || meter.read(&soon()).unwrap().into_iter().map(|one| (one.name, one.value)).collect::<Vec<_>>();
    // 0 means that it does not know.
    assert_eq!(read(), [("Charging".to_owned(), 1.0)]);
    radio.firmware().target(1).properties.insert(0x0F, 1001u16.to_le_bytes().to_vec());
    radio.firmware().target(1).properties.insert(0x10, vec![9]);
    eventually("nonsense is nothing", || read().is_empty());
}

/// The receiver does not know yet that the mouse sleeps, and the user sets something.
#[test]
fn a_setting_for_one_that_has_just_fallen_asleep() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    let family = family(&world, QUICK);
    let hub = radio.open(&family);
    let lights = family.lights("mouse:MOUSE1");
    lights.show(&[RED; 2], &soon()).unwrap();
    radio.firmware().target(1).silent = true;
    lights.set_option("lift.height", &choice("high"), &soon()).unwrap();
    lights.set_option("lift.height", &choice("medium"), &soon()).unwrap();
    let height = || radio.firmware().target(1).properties[&6].clone();
    assert_eq!(height(), [2]);
    // It was only out of reach for a moment.
    radio.firmware().target(1).silent = false;
    eventually("set", || {
        hub.read(&soon()).unwrap();
        height() == [3]
    });
    assert_eq!(radio.firmware().target(1).kept_writes, 1);
}

fn check_new_pairings(hub: &Arc<dyn MeterDevice>, expected: &[(&str, f64)]) {
    let readings = hub.read(&soon()).unwrap();
    assert!(readings.iter().all(|r| !r.id.contains("PRIVATE") && !r.name.contains("PRIVATE")));
    let mut flags = Vec::new();
    for r in &readings {
        if let Some(peer) = r.id.strip_prefix("radio.new.") {
            assert_eq!(r.kind, SensorKind::Switch);
            assert!(readings.iter().any(|other| other.id == format!("radio.{peer}")));
            flags.push((r.id.as_str(), r.value));
        }
    }
    assert_eq!(flags, expected);
}

#[test]
fn new_pairings_need_the_same_peer_on_a_fresh_list_and_an_online_poll() {
    for (product, name, flag) in [
        (0x1BDC, "M75 WIRELESS", "radio.new.1.1BF1"),
        (0x2B1B, "VANGUARD 96 WIRELESS", "radio.new.1.2B0F"),
        (0x2B42, "SABRE V3 PRO", "radio.new.1.2B43"),
        (0x2B07, "K65 PLUS WIRELESS", "radio.new.1.2B10"),
    ] {
        let world = World::new();
        let radio = Radio::plug(&world, product, &[(1, name, "PRIVATE1")], 0);
        let family = family(&world, Pace { radio: Duration::ZERO, roster: Duration::ZERO, ..CALM });
        let hub = radio.open(&family);
        radio.online(2, false);
        check_new_pairings(&hub, &[]); // A wake alone is never new.
        radio.main.clear();
        let replace = |id, online| pair(&mut radio.firmware(), product, &[(1, name, id)], online);
        replace("PRIVATE2", 2);
        check_new_pairings(&hub, &[(flag, 0.0)]);
        replace("PRIVATE3", 0);
        check_new_pairings(&hub, &[(flag, 0.0)]);
        check_new_pairings(&hub, &[(flag, 0.0)]);
        radio.online(2, false);
        check_new_pairings(&hub, &[(flag, 1.0)]);
        radio.online(0, false);
        check_new_pairings(&hub, &[(flag, 1.0)]); // Confirmed earlier, still paired, now asleep.
        replace("PRIVATE4", 2);
        check_new_pairings(&hub, &[(flag, 0.0)]);
        check_new_pairings(&hub, &[(flag, 1.0)]);
        // Only receiver status and roster operations. No mode changes or commands to the new peer.
        for report in radio.main.reports() {
            let command = if radio.format == Format::V1 {
                assert_eq!(report[1], 8);
                &report[2..]
            } else {
                assert_eq!(report[1..4], [0, 1, 2]);
                &report[4..]
            };
            assert!(matches!(command, [2, 0x36, 0, ..] | [5, 1, 0, ..] | [8 | 9 | 0x0D, 0, 0x24, ..]));
        }
        hub.close();
        let reopened = radio.open(&family);
        check_new_pairings(&reopened, &[]);
        assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
    }
}

#[test]
fn cached_meter_reads_do_not_verify_a_pairing_or_act_on_a_wake_notification_alone() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[], 0);
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    pair(&mut radio.firmware(), 0x1BDC, &[(1, "M75 WIRELESS", "PRIVATE1")], 2);
    radio.online(2, true);
    eventually("new mouse seen once", || hub.read(&soon()).unwrap().iter().any(|r| r.id == "radio.new.1.1BF1" && r.value == 0.0));
    radio.main.clear();
    for _ in 0..3 {
        check_new_pairings(&hub, &[("radio.new.1.1BF1", 0.0)]);
    }
    assert!(radio.main.reports().is_empty());
    // The receiver signals wake again, but the next poll still sees the mouse asleep.
    radio.online(0, true);
    eventually("mouse asleep", || hub.read(&soon()).unwrap().iter().any(|r| r.id == "radio.1.1BF1" && r.value == 0.0));
    radio.events.inject(event(radio.format, 0, 1, &[0x36, 0, 2, 0]));
    eventually("wake checked", || {
        check_new_pairings(&hub, &[("radio.new.1.1BF1", 0.0)]);
        !radio.main.reports().is_empty()
    });
    radio.online(2, true);
    eventually("mouse confirmed", || hub.read(&soon()).unwrap().iter().any(|r| r.id == "radio.new.1.1BF1" && r.value == 1.0));
}

#[test]
fn a_new_slot_gets_one_follow_up_poll_without_treating_a_renumbered_mouse_as_new() {
    let world = World::new();
    let mouse = "M75 WIRELESS";
    let radio = Radio::plug(&world, 0x1BDC, &[(1, mouse, "PRIVATE1")], 2);
    let family = family(&world, Pace { radio: Duration::ZERO, ..CALM });
    let hub = radio.open(&family);
    radio.main.clear();
    let peers = [(2, mouse, "PRIVATE1"), (7, "K100 AIR WIRELESS", "PRIVATE2")];
    pair(&mut radio.firmware(), 0x1BDC, &peers, 4);
    let looks = || radio.main.reports().iter().filter(|r| r[..5] == [0, 8, 0x0D, 0, 0x24]).count();
    check_new_pairings(&hub, &[("radio.new.7.1BAB", 0.0)]);
    check_new_pairings(&hub, &[("radio.new.7.1BAB", 0.0)]);
    assert_eq!(looks(), 1); // No repeated reads while the keyboard sleeps.
    pair(&mut radio.firmware(), 0x1BDC, &peers, 0x84);
    check_new_pairings(&hub, &[("radio.new.7.1BAB", 1.0)]);
    check_new_pairings(&hub, &[("radio.new.7.1BAB", 1.0)]);
    assert_eq!(looks(), 2);
    let peers = [(7, "K100 AIR WIRELESS", "PRIVATE2"), (3, "SCIMITAR RGB ELITE WIRELESS", "PRIVATE3")];
    pair(&mut radio.firmware(), 0x1BDC, &peers, 0x88);
    check_new_pairings(&hub, &[("radio.new.3.1BDB", 0.0), ("radio.new.7.1BAB", 1.0)]);
    check_new_pairings(&hub, &[("radio.new.3.1BDB", 1.0), ("radio.new.7.1BAB", 1.0)]);
    check_new_pairings(&hub, &[("radio.new.3.1BDB", 1.0), ("radio.new.7.1BAB", 1.0)]);
    assert_eq!(looks(), 4);
}

#[test]
fn ambiguous_identities_unreadable_lists_and_incompatible_models_cannot_confirm_pairings() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[], 0);
    let family = family(&world, Pace { radio: Duration::ZERO, roster: Duration::ZERO, ..CALM });
    let hub = radio.open(&family);
    let update = |peers: &[(u8, &str, &str)]| pair(&mut radio.firmware(), 0x1BDC, peers, 6);
    let mouse = "M75 WIRELESS";
    update(&[(1, mouse, "0000")]);
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE1")]);
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE2"), (2, mouse, "PRIVATE2")]);
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE2")]);
    check_new_pairings(&hub, &[]);
    update(&[(1, "VANGUARD 96 WIRELESS", "PRIVATE3"), (2, "K65 PLUS WIRELESS", "PRIVATE4")]);
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE5")]);
    check_new_pairings(&hub, &[("radio.new.1.1BF1", 0.0)]);
    radio.firmware().main().files.get_mut(&0x24).unwrap()[10] = 255;
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE5")]);
    check_new_pairings(&hub, &[]);
    check_new_pairings(&hub, &[]);
    update(&[(1, mouse, "PRIVATE6")]);
    check_new_pairings(&hub, &[("radio.new.1.1BF1", 0.0)]);
    check_new_pairings(&hub, &[("radio.new.1.1BF1", 1.0)]);
    update(&[]);
    check_new_pairings(&hub, &[]);
}

#[test]
fn a_refused_v2_heartbeat_cannot_verify_a_new_pairing_when_the_receiver_lacks_link_bits() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2B1B, &[], 0);
    let family = family(&world, Pace { radio: Duration::ZERO, roster: Duration::ZERO, ..CALM });
    let hub = radio.open(&family);
    pair(&mut radio.firmware(), 0x2B1B, &[(1, "VANGUARD 96 WIRELESS", "PRIVATE1")], 2);
    radio.firmware().main().properties.remove(&0x36);
    radio.firmware().target(1).properties.remove(&0xE1);
    check_new_pairings(&hub, &[("radio.new.1.2B0F", 0.0)]);
    check_new_pairings(&hub, &[("radio.new.1.2B0F", 0.0)]);
    radio.firmware().target(1).properties.insert(0xE1, vec![0]);
    check_new_pairings(&hub, &[("radio.new.1.2B0F", 1.0)]);
}

#[test]
fn changing_the_owner_of_a_live_slot_and_then_clearing_it() {
    // No change to the online bits and no event. The periodic list check must still notice.
    for (product, name) in [(0x1BDC, "M75 WIRELESS"), (0x2B1B, "SABRE V3 PRO"), (0x2B07, "K65 PLUS WIRELESS")] {
        let world = World::new();
        let radio = Radio::plug(&world, product, &[(1, name, "FIRST123")], 2);
        let family = family(&world, Pace { roster: Duration::ZERO, ..QUICK });
        let hub = radio.open(&family);
        let child = || family.found_meters().into_iter().find(|f| f.parent.is_some());
        let first = family.meter(&child().unwrap().id);
        pair(&mut radio.firmware(), product, &[(1, name, "SECOND123")], 2);
        eventually("same slot, different occupant", || {
            hub.read(&soon()).unwrap();
            // The SABRE keeps its public device ID even when its private ID changes.
            first.read(&soon()).is_err_and(|e| e.is_lost()) && child().is_some()
        });
        if !model(name).is_nameless {
            assert!(child().unwrap().id.ends_with(":SECOND123"));
        }
        let second = family.meter(&child().unwrap().id);
        pair(&mut radio.firmware(), product, &[], 0);
        eventually("no pairings", || {
            let readings = hub.read(&soon()).unwrap();
            readings.len() == 1 && readings[0].id == "radio.paired" && readings[0].value == 0.0
        });
        assert!(child().is_none());
        assert!(second.read(&soon()).unwrap_err().is_lost());
        assert_eq!((radio.mode(0), radio.mode(1)), (1, 1));
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
        assert_eq!(radio.firmware().main().kept_writes, 0);
    }
}

#[test]
fn a_wake_event_cannot_apply_a_sleeping_mouses_settings_to_its_replacement() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "OLD123")], 2);
    // Ordinary polling would take ten minutes. The wake event must request immediate verification.
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    let lights = family.lights("mouse:OLD123");
    lights.show(&[RED; 2], &soon()).unwrap();
    radio.online(0, true);
    eventually("mouse asleep", || hub.read(&soon()).unwrap()[1].value == 0.0);
    lights.set_option("angle.snapping", &switch(true), &soon()).unwrap();
    pair(&mut radio.firmware(), 0x1BDC, &[(1, "M75 WIRELESS", "NEW123")], 2);
    radio.online(2, true);
    eventually("new mouse", || {
        hub.read(&soon()).unwrap();
        family.found_lights().iter().any(|f| f.id == "mouse:NEW123")
    });
    assert!(lights.show(&[RED; 2], &soon()).unwrap_err().is_lost());
    lights.close();
    assert_eq!(radio.mode(1), 1);
    assert_eq!(radio.firmware().target(1).kept_writes, 0);
}

#[test]
fn unknown_damaged_and_empty_lists_are_distinct_and_never_create_targets() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "PRIVATE123")], 0b110);
    let family = family(&world, Pace { roster: Duration::ZERO, ..QUICK });
    radio.firmware().main().files.get_mut(&0x24).unwrap()[7..9].copy_from_slice(&0xFFFFu16.to_le_bytes());
    let hub = radio.open(&family);
    let readings = hub.read(&soon()).unwrap();
    assert_eq!(
        readings.iter().map(|r| (r.name.as_str(), r.value)).collect::<Vec<_>>(),
        [("Devices paired", 1.0), ("1 · Unsupported 1B1C:FFFF paired", 1.0), ("2 · Unidentified device connected", 1.0)]
    );
    assert!(readings.iter().all(|r| !r.id.contains("PRIVATE")));
    assert_eq!(family.found_meters().len(), 1);
    // Truncated identity. Never display this as an empty receiver.
    radio.firmware().main().files.get_mut(&0x24).unwrap()[10] = 255;
    eventually("unreadable", || {
        let readings = hub.read(&soon()).unwrap();
        readings.len() == 1 && readings[0].id == "radio.readable" && readings[0].value == 0.0
    });
    assert_eq!(family.found_meters().len(), 1);
    pair(&mut radio.firmware(), 0x1BDC, &[], 0);
    eventually("an empty but valid list", || {
        let readings = hub.read(&soon()).unwrap();
        readings.len() == 1 && readings[0].id == "radio.paired" && readings[0].value == 0.0
    });
    assert!(radio.main.reports().iter().all(|report| report[1] == 8));
    assert_eq!(radio.mode(0), 1);
}

#[test]
fn a_rejected_roster_never_takes_over_and_disables_stale_handles_until_recovery() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "OWNER")], 2);
    let family = family(&world, Pace { roster: Duration::ZERO, ..QUICK });
    let hub = radio.open(&family);
    let mouse = family.meter("mouse:OWNER");
    radio.firmware().main().files.get_mut(&0x24).unwrap()[2] = 8;
    eventually("impossible device count", || hub.read(&soon()).unwrap().iter().any(|r| r.id == "radio.readable" && r.value == 0.0));
    assert!(mouse.read(&soon()).unwrap_err().is_lost());
    assert_eq!(family.found_meters().len(), 1);
    assert_eq!(radio.mode(0), 1);
    pair(&mut radio.firmware(), 0x1BDC, &[(1, "M75 WIRELESS", "OWNER")], 2);
    eventually("valid list restored", || {
        hub.read(&soon()).unwrap();
        family.found_meters().len() == 2
    });
    assert!(mouse.read(&soon()).unwrap_err().is_lost());
    assert_eq!(radio.mode(0), 1);
}

/// iCUE pairs another mouse while noCUE is running.
#[test]
fn somebody_new() {
    let world = World::new();
    // Alone it has number 1, whatever the list says.
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "M75 WIRELESS", "MOUSE1")], 2);
    let family = family(&world, QUICK);
    let hub = radio.open(&family);
    let lights = family.lights("mouse:MOUSE1");
    lights.show(&[RED; 2], &soon()).unwrap();
    let both = [(1, "M75 WIRELESS", "MOUSE1"), (2, "HARPOON RGB WIRELESS", "MOUSE2")];
    pair(&mut radio.firmware(), 0x1BDC, &both, 0b110);
    eventually("both", || {
        hub.read(&soon()).unwrap();
        family.found_lights().len() == 2
    });
    // The first one has not noticed anything.
    lights.show(&[Rgb::WHITE; 2], &soon()).unwrap();
    assert_eq!(radio.mode(1), 2);

    // A number that nobody knows, such as that of a headset, is looked up once and not again and again.
    radio.firmware().main().properties.insert(0x36, vec![0b1110]);
    let looks = || radio.main.reports().iter().filter(|report| report[..5] == [0, 8, 0x0D, 0, 0x24]).count();
    let before = looks();
    for _ in 0..20 {
        hub.read(&soon()).unwrap();
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(looks(), before + 1);

    // Now another mouse has number 1.
    let other = [(1, "IRONCLAW RGB WIRELESS", "MOUSE3"), (2, "HARPOON RGB WIRELESS", "MOUSE2"), (4, "K57 RGB WIRELESS", "BOARD4")];
    pair(&mut radio.firmware(), 0x1BDC, &other, 0b10110);
    eventually("the new ones", || {
        hub.read(&soon()).unwrap();
        family.found_meters().len() == 4
    });
    assert!(lights.show(&[RED; 2], &soon()).unwrap_err().is_lost());
    assert_eq!(brief(&family.found_lights()).iter().map(|one| one.0).collect::<Vec<_>>(), ["mouse:MOUSE2", "mouse:MOUSE3"]);
}

#[test]
fn empty_slipstream_list_requires_both_identity_properties_and_a_supported_peer() {
    for (vendor, product, found) in [(0x1b1cu16, 0x2b22u16, true), (0, 0x2b22, false), (0x1b1c, 0xffff, false), (0x1b1c, 0x2b0f, false)] {
        let world = World::new();
        let radio = Radio::plug(&world, 0x2B00, &[(1, "SCIMITAR ELITE WIRELESS SE", "PRIVATE")], 2);
        {
            let mut fw = radio.firmware();
            pair(&mut fw, 0x2B00, &[], 2);
            fw.target(1).properties.insert(0x11, vendor.to_le_bytes().into());
            fw.target(1).properties.insert(0x12, product.to_le_bytes().into());
        }
        let family = family(&world, Pace { radio: Duration::ZERO, roster: Duration::ZERO, ..CALM });
        let hub = radio.open(&family);
        assert_eq!(family.found_lights().len(), usize::from(found));
        assert_eq!(family.found_meters().len(), 1 + usize::from(found));
        check_new_pairings(&hub, &[]);
        assert_eq!(radio.mode(1), 1);
        if found {
            let meter = family.meter("mouse:2B22");
            assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.);
            radio.firmware().target(1).properties.remove(&0x11);
            hub.read(&soon()).unwrap();
            assert!(family.found_lights().is_empty());
            assert!(meter.read(&soon()).unwrap_err().is_lost());
        }
        assert_eq!(radio.firmware().target(1).kept_writes, 0);
    }
}

#[test]
fn a_radio_dropout_can_leave_software_mode_active_during_settling() {
    for (product, name) in [(0x1BDC, "M75 WIRELESS"), (0x2B1B, "NIGHTSWORD V2 WIRELESS")] {
        for stop in [true, false] {
            let world = World::new();
            let radio = Radio::plug(&world, product, &[(1, name, "MOUSE1")], 2);
            let family = family(&world, Pace { radio: Duration::ZERO, settle: Duration::from_secs(10), ..CALM });
            let hub = radio.open(&family);
            let lights = family.lights("mouse:MOUSE1");
            lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
            assert_eq!(radio.mode(1), 2);
            radio.firmware().main().properties.insert(0x36, vec![0]);
            hub.read(&soon()).unwrap();
            if !stop {
                lights.release(&soon()).unwrap();
            }
            assert_eq!(radio.mode(1), 2);
            radio.firmware().main().properties.insert(0x36, vec![2]);
            hub.read(&soon()).unwrap();
            if stop {
                hub.close();
            }
            eventually("handed back", || radio.mode(1) == 1);
        }
    }
}

#[test]
fn a_missed_pairing_read_during_receiver_shutdown_does_not_strand_the_keyboard() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x1BDC, &[(1, "K57 RGB WIRELESS", "BOARD1")], 2);
    radio.firmware().target(1).files.insert(2, vec![1; 137]);
    let family = family(&world, CALM);
    let hub = radio.open(&family);
    let keys = family.keys("keyboard:BOARD1");
    keys.take_keys(&["g1".into()].into(), &soon()).unwrap();
    assert_eq!(next(&keys), None);
    assert_eq!(radio.mode(1), 6);
    let at = radio.firmware().commands;
    radio.firmware().reject = Some(at + 2);
    hub.close();
    assert_eq!(radio.mode(1), 1);
    assert_eq!(radio.firmware().target(1).files[&2], vec![1; 137]);
}

#[test]
fn a_partial_keyboard_query_recovers_and_follows_changes_made_on_the_keyboard() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2b07, &[(1, "K65 PLUS WIRELESS", "ABC123")], 2);
    let family = family(&world, Pace { battery: Duration::ZERO, ..CALM });
    let _hub = radio.open(&family);
    // Firmware and brightness answer. Both attempts at the sleep-time register time out.
    for trouble in [Trouble::Pass, Trouble::Pass, Trouble::Silent, Trouble::Silent] {
        radio.main.fault(trouble);
    }
    let saved = Options::from([("wireless.brightness".into(), OptionValue::Number(50)), ("wireless.sleep.time".into(), choice("5"))]);
    let meter = Family::<dyn MeterDevice>::open(&*family, "keyboard:ABC123", &saved, &soon()).unwrap().unwrap();
    let value = |id| meter.options().into_iter().find(|o| o.id == id).map(|o| o.value);
    assert_eq!(value("wireless.brightness"), Some(OptionValue::Number(50)));
    assert_eq!(value("wireless.sleep.time"), None);
    radio.firmware().target(1).properties.insert(2, 200u16.to_le_bytes().into());
    assert_eq!(meter.read(&soon()).unwrap()[0].value, 75.);
    assert_eq!(value("wireless.brightness"), Some(OptionValue::Number(20)));
    assert_eq!(value("wireless.sleep.time"), Some(choice("5")));
    assert_eq!(radio.firmware().target(1).kept_writes, 2);
    meter.read(&soon()).unwrap();
    let observed = Options::from([
        ("wireless.brightness".into(), value("wireless.brightness").unwrap()),
        ("wireless.sleep.time".into(), value("wireless.sleep.time").unwrap()),
    ]);
    meter.close();
    let reopened = Family::<dyn MeterDevice>::open(&*family, "keyboard:ABC123", &observed, &soon()).unwrap().unwrap();
    assert_eq!(reopened.options()[0].value, OptionValue::Number(20));
    assert_eq!(radio.firmware().target(1).kept_writes, 2);
    assert_eq!(radio.mode(1), 1);
}

#[test]
fn a_saved_passing_lock_colour_is_applied_on_each_verified_key_session() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2B00, &[(1, "MAKR 75", "BOARD1")], 2);
    radio.firmware().target(1).files.insert(2, vec![0x39; 123]);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let id = "keyboard:BOARD1";
    let saved = Options::from([("wireless.lock.color".into(), OptionValue::Color(RED))]);
    let meter = Family::<dyn MeterDevice>::open(&*family, id, &saved, &soon()).unwrap().unwrap();
    for wanted in [RED, Rgb::new(1, 2, 3)] {
        radio.firmware().target(1).files.insert(0x2e, vec![0x2b, 0, 0, 255, 255, 255, 255]);
        let keys = family.keys(id);
        keys.take_keys(&["dial.left".into()].into(), &soon()).unwrap();
        assert_eq!(next(&keys), None);
        assert_eq!(meter.options().into_iter().find(|o| o.id == "wireless.lock.color").unwrap().value, OptionValue::Color(wanted));
        assert_eq!(radio.firmware().target(1).files[&0x2e], [0x2b, 0, 0, wanted.r, wanted.g, wanted.b, 255]);
        meter.set_option("wireless.lock.color", &OptionValue::Color(Rgb::new(1, 2, 3)), &soon()).unwrap();
        keys.close();
    }
    assert_eq!(radio.firmware().target(1).kept_writes, 0);
}

#[test]
fn another_nameless_receiver_cannot_duplicate_an_existing_child() {
    let world = World::new();
    let plug = |place: &str, children: &[(u8, &str, &str)]| {
        let mut fw = Bragi::new(Format::V1, 65);
        pair(&mut fw, 0x1bdc, children, if children.is_empty() { 0 } else { 2 });
        let [mut port, _] = infos(0x1bdc, "");
        port.path = format!("hid#mi01#{place}#test");
        port.serial = None;
        world.plug(port, fw)
    };
    let original = plug("bb", &[(1, "M75 WIRELESS", "MOUSE1")]);
    let family = family(&world, CALM);
    let parent = family.meter("receiver:1BDC");
    let newcomer = plug("aa", &[]);
    assert_eq!(family.found_meters().len(), 3);
    let _other = family.meter("receiver:1BDC@aa");
    let same = family.meter("receiver:1BDC");
    assert!(Arc::ptr_eq(&parent, &same));
    assert_eq!(original.open_count(), 1);
    assert_eq!(brief(&family.found_lights()), [("mouse:MOUSE1", "M75 WIRELESS", Some("receiver:1BDC"))]);
    newcomer.unplug();
    assert_eq!(family.found_meters().len(), 2);
    assert!(parent.read(&soon()).is_ok());
}

#[test]
fn a_wireless_brightness_event_prompts_a_read_without_trusting_the_event_value() {
    let world = World::new();
    let radio = Radio::plug(&world, 0x2b07, &[(1, "K65 PLUS WIRELESS", "ABC123")], 2);
    let family = family(&world, CALM);
    let _hub = radio.open(&family);
    let meter = family.meter("keyboard:ABC123");
    meter.read(&soon()).unwrap();
    radio.firmware().target(1).properties.insert(2, 200u16.to_le_bytes().into());
    radio.events.inject(event(radio.format, 1, 1, &[2, 0, 0, 0]));
    eventually("verified brightness", || {
        meter.read(&soon()).unwrap();
        meter.options()[0].value == OptionValue::Number(20)
    });
    assert_eq!(radio.firmware().target(1).kept_writes, 0);
}
