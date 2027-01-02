// SPDX-License-Identifier: GPL-3.0-or-later
//! Who is who when several devices are there, and what the user has set before.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    device::{Family, Fault, LightingDevice, MeterDevice},
    hid::{HidInfo, HidSystem},
    key::KeyDevice,
    option::{OptionValue, Options},
};
use nocue_fakes::{Bragi, Fault as Trouble, World};

use super::bench::*;
use crate::{
    PeripheralFamily,
    model::{Model, all},
    place, sensible,
};

fn model(name: &str) -> &'static Model {
    all().find(|model| model.name == name).unwrap()
}

fn ids(family: &PeripheralFamily) -> Vec<String> {
    family.found_lights().into_iter().map(|found| found.id).collect()
}

#[test]
fn ids_that_can_be_trusted() {
    for (id, expected) in [
        ("ABC123", Some("ABC123")),
        (" 0D00_12-34.5 ", Some("0D00_12-34.5")),
        ("ABC\0\0", Some("ABC")),
        ("", None),
        ("0000000000", None),
        ("A/B", None),
        ("A\\B", None),
        ("A@B", None),
        ("A B", None),
        ("ABÄ", None),
        ("\u{1}\u{2}", None),
    ] {
        assert_eq!(sensible(Some(id)).as_deref(), expected, "{id:?}");
    }
    assert_eq!(sensible(None), None);
    assert_eq!(sensible(Some(&"AB".repeat(33))), None);
    let [mut info, _] = infos(0x1b9b, "ABC");
    info.path = r"\\?\hid#vid_1b1c&pid_1b9b&mi_01&col01#8&2D8f1e6&0&0000#{4d1e55b2}".into();
    assert_eq!(place(&info), "8&2d8f1e6&0&0000");
    info.path = "malformed#path#X\nY".into();
    assert_eq!(place(&info), info.place());
}

#[test]
fn several_at_once() {
    let world = World::new();
    let one = Toy::plug_with(&world, model("M75"), "FIRST1", |_| {});
    let two = Toy::plug_with(&world, model("M75"), "SECOND", |_| {});
    let three = Toy::plug_with(&world, model("K70 CORE RGB"), "THIRD3", |_| {});
    let family = family(&world, CALM);
    assert_eq!(ids(&family), ["keyboard:THIRD3", "mouse:FIRST1", "mouse:SECOND"]);
    let lights = family.lights("mouse:SECOND");
    lights.show(&[Rgb::WHITE; 2], &soon()).unwrap();
    assert_eq!([one.mode(), two.mode(), three.mode()], [1, 2, 1]);
    // Its buttons are its own.
    let keys = family.keys("mouse:SECOND");
    keys.take_keys(&["middle".into()].into(), &soon()).unwrap();
    assert_eq!(keys.next_key(&soon_enough()).unwrap(), None);
    one.press(&[2]);
    assert_eq!(keys.next_key(&soon_enough()).unwrap(), None);
    two.press(&[2]);
    assert!(keys.next_key(&soon()).unwrap().is_some());
}

fn soon_enough() -> nocue_core::limit::Limit {
    nocue_core::limit::Limit::time_only(Duration::from_millis(30))
}

/// Two of the same kind without a serial number go by their places. Nobody can say which of them reports a key, so neither gets lights.
#[test]
fn twins_without_a_name() {
    let world = World::new();
    let model = model("M75");
    let toys: Vec<_> = ["7&aa&0&0000", "7&bb&0&0000"]
        .into_iter()
        .map(|place| {
            let [main, events] = infos(model.products[0], "").map(|info| {
                let path = format!(r"\\?\hid#vid_1b1c&pid_1bf0&mi_0{}#{place}#{{4d1e55b2}}", info.interface.unwrap());
                HidInfo { path, serial: None, ..info }
            });
            let mut firmware = Bragi::new(format(model), 65);
            fill(firmware.main(), model);
            (world.plug(main, firmware), world.plug(events, Bragi::new(format(model), 65)))
        })
        .collect();
    let family = family(&world, CALM);
    assert_eq!(ids(&family), ["mouse:1BF0@7&aa&0&0000", "mouse:1BF0@7&bb&0&0000"]);
    let lights = family.lights("mouse:1BF0@7&bb&0&0000");
    assert!(lights.show(&[Rgb::WHITE; 2], &soon()).unwrap_err().message.contains("cannot hear"));
    drop(lights);
    // The remaining mouse can use its event port again without losing the settings under its ID.
    toys[0].0.unplug();
    toys[0].1.unplug();
    assert_eq!(ids(&family), ["mouse:1BF0@7&bb&0&0000"]);
    family.lights("mouse:1BF0@7&bb&0&0000").show(&[Rgb::WHITE; 2], &soon()).unwrap();
}

/// Other collections of the same device, and other devices of the same maker.
#[test]
fn nothing_else_is_touched() {
    let world = World::new();
    let info = |product, usage_page, usage, interface| HidInfo {
        usage_page,
        usage,
        interface: Some(interface),
        path: format!("{product:x}{usage_page:x}{usage}"),
        ..nocue_fakes::info(product, "X", 65)
    };
    for other in
        [info(0x1BF0, 1, 6, 0), info(0x1BF0, 0xFF42, 3, 1), info(0x0C32, 0xFF42, 1, 1), info(0x1B2D, 0xFFC2, 4, 1), info(0x1BF0, 0, 0, 1)]
    {
        world.plug(other, Bragi::new(nocue_fakes::Format::V1, 65));
    }
    let family = family(&world, CALM);
    assert!(ids(&family).is_empty() && family.found_keys().is_empty() && family.found_meters().is_empty());
    for id in ["mouse:X", "", "receiver:", "receiver:X", "mouse:1BF0", "nonsense"] {
        assert!(Family::<dyn LightingDevice>::open(&*family, id, &Options::new(), &soon()).unwrap().is_none());
        assert!(Family::<dyn MeterDevice>::open(&*family, id, &Options::new(), &soon()).unwrap().is_none());
        assert!(Family::<dyn KeyDevice>::open(&*family, id, &Options::new(), &soon()).unwrap().is_none());
    }
    assert!(world.enumerate(0x1B1C).unwrap().len() == 5);
}

#[test]
fn the_app_knows_what_is_supported() {
    let family = Arc::new(PeripheralFamily::new(Arc::new(World::new())));
    // As the service registers it: one object for all three jobs.
    let _lights: Arc<dyn Family<dyn LightingDevice>> = family.clone();
    let _keys: Arc<dyn Family<dyn KeyDevice>> = family.clone();
    let _meters: Arc<dyn Family<dyn MeterDevice>> = family.clone();
    let lights: BTreeSet<_> = Family::<dyn LightingDevice>::products(&*family).into_iter().collect();
    let meters: BTreeSet<_> = Family::<dyn MeterDevice>::products(&*family).into_iter().collect();
    let keys: BTreeSet<_> = Family::<dyn KeyDevice>::products(&*family).into_iter().collect();
    // A mat, a mouse at the cable, a wireless one and a receiver.
    assert!([0x1B9B, 0x1BF0, 0x1BF1].iter().all(|product| lights.contains(product)));
    assert!(meters.contains(&0x1BDC) && meters.contains(&0x1BF1) && !meters.contains(&0x1BF0));
    assert!(keys.is_subset(&lights) && !keys.contains(&0x1B9B));
    // The HARPOON V2 can answer questions, but its DPI button map is unconfirmed.
    assert!(meters.contains(&0x2B2E) && !lights.contains(&0x2B2E) && !keys.contains(&0x2B2E));
    let all: BTreeSet<_> = [lights, meters, keys].into_iter().flatten().collect();
    let models = crate::model::all().flat_map(|model| model.products).count();
    let receivers = crate::receiver::DONGLES.iter().flat_map(|dongle| dongle.products).count();
    assert_eq!((all.len(), models, receivers, crate::sabre::MODELS.len()), (91, 73, 12, 6));
}

/// Its battery and its own settings, but neither lights nor what noCUE would do meanwhile.
#[test]
fn one_that_waits() {
    let world = World::new();
    let toy = Toy::plug(&world, model("HARPOON V2 WIRELESS"));
    let family = family(&world, CALM);
    assert!(ids(&family).is_empty() && family.found_keys().is_empty());
    let meter = family.meter("mouse:2B2E");
    assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    let options: Vec<_> = meter.options().into_iter().map(|option| option.id).collect();
    assert_eq!(options, ["polling.rate", "lift.height", "angle.snapping", "button.response", "sleep.time"]);
    meter.set_option("sleep.time", &choice("5"), &soon()).unwrap();
    assert_eq!(toy.property(0x0E), 300_000u32.to_le_bytes());
    assert_eq!(toy.mode(), 1);
    toy.main.clear();
    let count = toy.firmware().commands;
    toy.firmware().reject = Some(count + 2);
    assert_eq!(meter.set_option("angle.snapping", &switch(true), &soon()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(toy.main.reports().len(), 2);
    assert_eq!(toy.mode(), 1);
}

#[test]
fn settings_from_before() {
    let world = World::new();
    let toy = Toy::plug(&world, model("M75 WIRELESS"));
    let family = family(&world, CALM);
    let options: Options = [
        ("dpi.step".into(), choice("4")),
        ("dpi.4".into(), OptionValue::Number(1800)),
        ("lift.height".into(), choice("high")),
        ("angle.snapping".into(), switch(false)),
        // These do not fit, or do not exist.
        ("button.response".into(), choice("yes")),
        ("polling.rate".into(), choice("8000")),
        ("dpi.1".into(), OptionValue::Number(1801)),
        ("nothing".into(), switch(true)),
    ]
    .into();
    let open = || Family::<dyn LightingDevice>::open(&*family, "mouse:ABC123", &options, &soon()).unwrap().unwrap();
    let lights = open();
    assert_eq!((toy.property(6), toy.property(0xB0), toy.property(1), toy.kept_writes()), (vec![4], vec![0], vec![1], 1));
    lights.show(&[Rgb::WHITE; 2], &soon()).unwrap();
    assert_eq!(toy.property(0x21), 1800u16.to_le_bytes());
    lights.close();
    assert_eq!(toy.mode(), 1);
    let before = toy.kept_writes();
    open().close();
    assert_eq!(toy.kept_writes(), before);

    // A mouse that forgets its settings gets them again, but not for ever.
    let mut writes = 0;
    for _ in 0..10 {
        toy.firmware().main().properties.insert(6, vec![2]);
        let before = toy.kept_writes();
        open().close();
        writes += toy.kept_writes() - before;
    }
    assert_eq!(writes, 3);
    // What the user changes now is always written.
    let lights = open();
    lights.set_option("lift.height", &choice("medium"), &soon()).unwrap();
    assert_eq!(toy.property(6), [3]);
}

/// One option that the device refuses is no reason to do without everything else.
#[test]
fn a_refused_setting() {
    let world = World::new();
    let toy = Toy::plug(&world, model("K70 RGB PRO"));
    let family = family(&world, CALM);
    let options: Options = [("brightness".into(), OptionValue::Number(50))].into();
    let open = || Family::<dyn LightingDevice>::open(&*family, "keyboard:ABC123", &options, &soon());
    // How many commands it takes until the first setting is written.
    open().unwrap().unwrap().close();
    let is_write = |report: &Vec<u8>| report[2..5] == [1, 2, 0];
    let writes_at = toy.main.reports().iter().position(is_write).unwrap() + 1;
    toy.firmware().main().properties.insert(2, 1000u16.to_le_bytes().to_vec());
    // It refuses, noCUE tries it in software mode, and there it works.
    let commands = toy.firmware().commands;
    toy.firmware().reject = Some(commands + writes_at);
    let lights = open().unwrap().unwrap();
    assert_eq!((toy.property(2), toy.mode()), (500u16.to_le_bytes().to_vec(), 1));
    let brightness = lights.options().into_iter().find(|option| option.id == "brightness").unwrap();
    assert_eq!(brightness.value, OptionValue::Number(50));
}

/// If the answer to a mode gets lost, nobody knows which mode it is in. So it gets its goodbye.
#[test]
fn a_lost_answer_to_the_mode() {
    for trouble in [Trouble::Silent, Trouble::Short(3), Trouble::Wrong { at: 3, byte: 3 }] {
        let world = World::new();
        let toy = Toy::plug(&world, model("K70 RGB PRO"));
        let family = family(&world, CALM);
        let lights = family.lights("keyboard:ABC123");
        let frame = vec![Rgb::WHITE; lights.led_count()];
        // Two settings that its own keys could have changed, then the mode.
        (0..2).for_each(|_| toy.main.fault(Trouble::Pass));
        (0..2).for_each(|_| toy.main.fault(trouble));
        toy.main.clear();
        assert_ne!(lights.show(&frame, &soon()).unwrap_err().fault, Fault::ConnectionLost);
        let modes: Vec<_> = toy.main.reports().iter().filter(|report| report[2..5] == [1, 3, 0]).map(|report| report[5]).collect();
        assert_eq!((modes.first(), modes.last(), toy.mode()), (Some(&2), Some(&1), 1), "{trouble:?}");
        // The next time it works.
        lights.show(&frame, &soon()).unwrap();
        assert_eq!(toy.mode(), 2);
    }
}

/// Unplugged and plugged in again, at the same place, while everybody still holds on to the old one.
#[test]
fn replugged() {
    let world = World::new();
    let toy = Toy::plug(&world, model("M65 RGB ULTRA WIRELESS"));
    let family = family(&world, CALM);
    let (lights, meter) = (family.lights("mouse:ABC123"), family.meter("mouse:ABC123"));
    lights.show(&[Rgb::WHITE; 2], &soon()).unwrap();
    toy.unplug();
    let again = Toy::plug(&world, model("M65 RGB ULTRA WIRELESS"));
    eventually("lost", || lights.show(&[Rgb::BLACK; 2], &soon()).is_err());
    let lights = family.lights("mouse:ABC123");
    lights.show(&[Rgb::WHITE; 2], &soon()).unwrap();
    assert_eq!(again.mode(), 2);
    assert!(meter.read(&soon()).unwrap_err().is_lost());
    assert_eq!(family.meter("mouse:ABC123").read(&soon()).unwrap().len(), 2);
}

/// Whoever looks around notices as well that something is gone, before anybody sends it anything.
#[test]
fn finding_notices_what_is_gone() {
    let world = World::new();
    let toy = Toy::plug(&world, model("K55 RGB PRO"));
    let family = family(&world, CALM);
    let lights = family.lights("keyboard:ABC123");
    toy.unplug();
    assert!(ids(&family).is_empty());
    assert!(toy.is_let_go());
    assert!(lights.options().len() > 1);
    assert!(lights.set_option("brightness", &OptionValue::Number(5), &soon()).unwrap_err().is_lost());
}

#[test]
fn changing_identities_do_not_leave_empty_connection_slots() {
    let places = crate::Places::<()>(Default::default());
    let opening = places.of("opening");
    let live = Arc::new(());
    *places.of("live").lock().unwrap() = Arc::downgrade(&live);
    for i in 0..1000 {
        drop(places.of(&i.to_string()));
    }
    assert!(places.0.lock().unwrap().len() <= 3);
    assert!(Arc::ptr_eq(&opening, &places.of("opening")));
    assert!(Arc::ptr_eq(&live, &places.of("live").lock().unwrap().upgrade().unwrap()));
}

#[test]
fn a_full_restore_history_cannot_reset_the_wear_limit() {
    let family = family(&World::new(), CALM);
    for _ in 0..crate::RESTORES {
        assert!(family.may_restore("first", "option"));
    }
    for i in 1..crate::MAX_SETTINGS {
        assert!(family.may_restore(&i.to_string(), "option"));
    }
    assert!(!family.may_restore("extra", "option"));
    assert!(!family.may_restore("first", "option"));
    assert_eq!(family.restored.entries.lock().unwrap().len(), crate::MAX_SETTINGS);
    family.restored.entries.lock().unwrap().get_mut(&("1".into(), "option".into())).unwrap().clear();
    assert!(family.may_restore("extra", "option"));
}

#[test]
fn a_second_nameless_mat_does_not_rename_or_reopen_the_first() {
    let world = World::new();
    let model = crate::by_product(0x1b9b).unwrap();
    let plug = |place: &str| {
        let ports =
            infos(0x1b9b, "").map(|info| HidInfo { path: format!("hid#mi{}#{place}#test", info.interface.unwrap()), serial: None, ..info });
        Toy::plug_sized(&world, model, ports, |_| {})
    };
    let first = plug("bb");
    let family = family(&world, CALM);
    let id = ids(&family).remove(0);
    assert_eq!(id, "mat:1B9B");
    let lights = family.lights(&id);
    let second = plug("aa");
    assert_eq!(ids(&family), ["mat:1B9B", "mat:1B9B@aa"]);
    let same = family.lights(&id);
    assert_eq!(first.main.open_count(), 1);
    second.unplug();
    assert_eq!(ids(&family), [id]);
    for client in [lights, same] {
        client.show(&vec![Rgb::WHITE; client.led_count()], &soon()).unwrap();
    }
}
