// SPDX-License-Identifier: GPL-3.0-or-later
//! What a device stops doing in software mode, and who does it then.
use std::{collections::BTreeSet, sync::Arc, thread, time::Duration};

use nocue_core::{
    color::Rgb,
    device::{Fault, LightingDevice},
    key::{KeyChange, KeyDevice, KeyEvent, Press},
    limit::Limit,
    option::OptionValue,
};
use nocue_fakes::World;

use super::bench::*;
use crate::{
    Pace, PeripheralFamily,
    model::{Dial, Model, all},
    settings::SNIPER_COLOR,
};

const RED: Rgb = Rgb::new(255, 0, 0);
const GREEN: Rgb = Rgb::new(0, 255, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

fn model(name: &str) -> &'static Model {
    all().find(|model| model.name == name).unwrap()
}

/// A device in use: its lights are on, and somebody waits for its keys.
struct Scene {
    toy: Toy,
    lights: Arc<dyn LightingDevice>,
    keys: Arc<dyn KeyDevice>,
    _family: Arc<PeripheralFamily>,
}

impl Scene {
    fn new(name: &str, pace: Pace) -> Self {
        let world = World::new();
        Self::on(Toy::plug(&world, model(name)), family(&world, pace))
    }

    fn on(toy: Toy, family: Arc<PeripheralFamily>) -> Self {
        let id = family.found_lights()[0].id.clone();
        let (lights, keys) = (family.lights(&id), family.keys(&id));
        let scene = Self { toy, lights, keys, _family: family };
        assert_eq!(scene.next(), None);
        scene.show(BLUE);
        assert_eq!(scene.toy.mode(), 2);
        scene
    }

    fn show(&self, color: Rgb) {
        self.lights.show(&vec![color; self.lights.led_count()], &soon()).unwrap();
    }

    /// The next key within a moment, by its id.
    fn next(&self) -> Option<(String, KeyChange, Option<Press>)> {
        let event = self.keys.next_key(&Limit::time_only(Duration::from_millis(60))).unwrap();
        event.map(|KeyEvent { key, change }| (self.keys.keys()[key].id.clone(), change, self.keys.keys()[key].usual))
    }

    fn all(&self) -> Vec<(String, KeyChange)> {
        std::iter::from_fn(|| self.next()).map(|(id, change, _)| (id, change)).collect()
    }

    fn take(&self, ids: &[&str]) {
        self.keys.take_keys(&ids.iter().map(|id| id.to_string()).collect(), &soon()).unwrap();
    }

    fn option(&self, id: &str) -> OptionValue {
        self.lights.options().into_iter().find(|option| option.id == id).unwrap().value
    }

    fn set(&self, id: &str, value: OptionValue) {
        self.lights.set_option(id, &value, &soon()).unwrap();
    }

    fn dpi(&self) -> u16 {
        let register = self.toy.model.mouse().unwrap().dpi.registers[0];
        u16::from_le_bytes(self.toy.property(register.into()).try_into().unwrap())
    }

    /// Somebody keeps on waiting, so that the device stays under control.
    fn wait_for(&self, what: &str, is_so: impl Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !is_so() {
            assert!(std::time::Instant::now() < end, "never: {what}");
            assert_eq!(self.keys.next_key(&Limit::time_only(Duration::from_millis(5))).unwrap(), None);
        }
    }
}

/// **Without hands there is no software mode**, for every model with keys that need them.
#[test]
fn no_lights_without_hands() {
    let needy: Vec<_> = all().filter(|model| model.needs_hands()).collect();
    let keyboards = needy.iter().filter(|model| model.keyboard().is_some()).count();
    assert_eq!((keyboards, needy.len() - keyboards), (15, 4));
    for model in needy {
        let world = World::new();
        let toy = Toy::plug(&world, model);
        let family = family(&world, CALM);
        let id = family.found_lights()[0].id.clone();
        let (lights, keys) = (family.lights(&id), family.keys(&id));
        assert!(keys.needs_hands());
        let frame = vec![RED; lights.led_count()];
        let sent = toy.main.reports().len();
        for _ in 0..5 {
            lights.show(&frame, &soon()).unwrap();
        }
        keys.take_keys(&keys.keys().iter().map(|key| key.id.clone()).collect(), &soon()).unwrap();
        assert_eq!((toy.mode(), toy.main.reports().len()), (1, sent), "{}", model.name);

        // As soon as somebody waits it shows them, and when nobody does any more it goes back by itself.
        keys.next_key(&Limit::time_only(Duration::from_millis(1))).unwrap();
        lights.show(&frame, &soon()).unwrap();
        assert_eq!(toy.mode(), 2, "{}", model.name);
        assert!(toy.colors().contains(&RED), "{}", model.name);
        eventually("back by itself", || toy.mode() == 1);
        lights.show(&frame, &soon()).unwrap();
        assert_eq!(toy.mode(), 1, "{}", model.name);
        assert_eq!(toy.kept_writes(), 0, "{}", model.name);
    }
}

/// The picture was there before the hands. It shows as soon as somebody waits, without being asked for once more.
#[test]
fn the_last_picture_shows_at_once() {
    let world = World::new();
    let toy = Toy::plug(&world, model("K70 CORE RGB"));
    let family = family(&world, CALM);
    let id = family.found_lights()[0].id.clone();
    let (lights, keys) = (family.lights(&id), family.keys(&id));
    lights.show(&vec![GREEN; lights.led_count()], &soon()).unwrap();
    assert_eq!(toy.mode(), 1);
    let _hands = Hands::on(&keys);
    eventually("green", || toy.file(0x22).is_some() && toy.colors()[4] == GREEN);
}

/// Nobody ever learns what the user types, whatever the keyboard tells.
#[test]
fn typing_is_never_reported() {
    for model in all().filter(|model| model.keyboard().is_some()) {
        let scene = Scene::new(model.name, CALM);
        let ids: Vec<_> = scene.keys.keys().iter().map(|key| key.id.clone()).collect();
        scene.take(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        // Every letter, digit, arrow and modifier, one by one and all of them together. Not Fn, because that is a different thing.
        let typed: Vec<u8> = (4..=101).chain(105..=112).collect();
        for number in &typed {
            scene.toy.press(&[*number]);
        }
        scene.toy.press(&typed);
        scene.toy.press(&[]);
        assert_eq!(scene.next(), None, "{}", model.name);
        assert_eq!(scene.toy.kept_writes(), 0, "{}", model.name);
    }
}

#[test]
fn tilt_gestures_are_separate_from_the_mouse_button_map() {
    for name in ["M65 RGB ULTRA", "M65 RGB ULTRA WIRELESS", "DARKSTAR RGB WIRELESS"] {
        for &pid in model(name).products {
            let world = World::new();
            let toy = Toy::plug_sized(&world, model(name), infos(pid, "ABC123"), support_tilts);
            let scene = Scene::on(toy, family(&world, CALM));
            let map = scene.toy.file(2).unwrap();
            let tilts = [
                ("tilt.forward", 0xb7, 0xbc, 0),
                ("tilt.back", 0xb8, 0xbb, 1),
                ("tilt.left", 0xb9, 0xbd, 2),
                ("tilt.right", 0xba, 0xbe, 3),
            ];
            let send = |direction| scene.toy.say(9, &[0, 1, direction, 0, 0]);
            scene.take(&tilts.map(|(key, ..)| key));
            send(0);
            assert_eq!(scene.next(), None);
            assert_eq!(scene.toy.kept_writes(), 0);
            scene.set("tilt.multi", switch(true));
            assert_eq!(scene.toy.property(0xbf), [1]);
            for (key, angle, enabled, direction) in tilts {
                for _ in 0..2 {
                    scene.set(key, switch(true));
                    scene.set(&format!("{key}.angle"), OptionValue::Number(10));
                }
                assert_eq!(scene.toy.property(enabled), [1]);
                assert_eq!(scene.toy.property(angle), [10]);
                send(direction);
                assert_eq!(scene.next(), Some((key.into(), KeyChange::Clicked, None)));
            }
            assert_eq!(scene.toy.kept_writes(), 9);
            assert_eq!(scene.toy.file(2), Some(map));
            send(4);
            scene.toy.say(9, &[0, 0, 2, 0, 0]);
            scene.toy.say(9, &[0, 1, 2, 1, 0]);
            scene.toy.events.inject(event(format(scene.toy.model), 2, 9, &[0, 1, 2, 0, 0]));
            assert_eq!(scene.next(), None);
            scene.take(&[]);
            send(2);
            assert_eq!(scene.next(), None);
            assert_eq!(scene.toy.kept_writes(), 9);
        }
    }
}

#[test]
fn invalid_or_incomplete_tilt_settings_leave_the_mouse_buttons_working() {
    for (name, address, bad) in [
        ("M65 RGB ULTRA", 0xb8, Some(90)),
        ("M65 RGB ULTRA", 0xbf, Some(2)),
        ("M65 RGB ULTRA", 0xbd, Some(2)),
        ("DARKSTAR RGB WIRELESS", 0xba, None),
        ("M75 WIRELESS", 0xba, Some(40)),
    ] {
        let world = World::new();
        let toy = Toy::plug_with(&world, model(name), "ABC123", |target| {
            support_tilts(target);
            target.properties.remove(&address);
            if let Some(value) = bad {
                target.properties.insert(address, vec![value]);
            }
        });
        let scene = Scene::on(toy, family(&world, CALM));
        assert!(!scene.lights.options().iter().any(|item| item.id.starts_with("tilt.")));
        assert!(!scene.keys.keys().iter().any(|key| key.id.starts_with("tilt.")));
        assert_eq!(scene.lights.set_option("tilt.multi", &switch(true), &soon()).unwrap_err().fault, Fault::NotAllowed);
        scene.take(&["right"]);
        scene.toy.say(9, &[0, 1, 1, 0, 0]);
        scene.toy.press(&[1]);
        assert_eq!(scene.next(), Some(("right".into(), KeyChange::Down, None)));
        assert_eq!(scene.toy.kept_writes(), 0);
    }
}

#[test]
fn a_tilt_change_requires_a_matching_old_value_and_fresh_confirmation() {
    let world = World::new();
    let toy = Toy::plug_with(&world, model("M65 RGB ULTRA"), "ABC123", support_tilts);
    let family = family(&world, CALM);
    let lights = family.lights("mouse:ABC123");
    let set = |angle| lights.set_option("tilt.right.angle", &OptionValue::Number(angle), &soon());
    for angle in [-1, 0, 5, 11, 81, i32::MAX] {
        assert_eq!(set(angle).unwrap_err().fault, Fault::NotAllowed);
    }
    toy.firmware().main().properties.insert(0xba, vec![50]);
    assert_eq!(set(80).unwrap_err().fault, Fault::BadReply);
    assert_eq!(toy.kept_writes(), 0);
    toy.firmware().main().properties.insert(0xba, vec![40]);
    let at = toy.firmware().commands;
    toy.firmware().reject = Some(at + 3);
    assert_eq!(set(80).unwrap_err().fault, Fault::BadReply);
    assert_eq!(lights.options().iter().find(|o| o.id == "tilt.right.angle").unwrap().value, OptionValue::Number(40));
    assert_eq!(toy.kept_writes(), 1);
    assert_eq!(toy.mode(), 1);
    set(80).unwrap();
    assert_eq!(toy.kept_writes(), 1);
    assert_eq!(toy.property(0xba), [80]);
}

#[test]
fn a_dial_turns_the_volume_only_through_somebody() {
    for model in all() {
        let Some(keyboard) = model.keyboard().filter(|keyboard| keyboard.dial != Dial::None) else { continue };
        let scene = Scene::new(model.name, CALM);
        scene.toy.turn(1);
        scene.toy.turn(-2);
        let clicked = |id: &str, press| Some((id.to_owned(), KeyChange::Clicked, Some(press)));
        assert_eq!(scene.next(), clicked("dial.right", Press::VolumeUp), "{}", model.name);
        assert_eq!(scene.next(), clicked("dial.left", Press::VolumeDown), "{}", model.name);
        assert_eq!(scene.next(), clicked("dial.left", Press::VolumeDown), "{}", model.name);
        assert_eq!(scene.next(), None);
        // A number that makes no sense does not become a storm.
        scene.toy.turn(-128);
        assert_eq!(scene.all().len(), 8);
        if let Dial::TurnsAndClicks(number) = keyboard.dial {
            scene.toy.press(&[number]);
            scene.toy.press(&[]);
            let pressed = |change| Some(("dial.press".to_owned(), change, Some(Press::Mute)));
            assert_eq!((scene.next(), scene.next()), (pressed(KeyChange::Down), pressed(KeyChange::Up)), "{}", model.name);
        }
        let dials = scene.keys.keys().iter().filter(|key| key.is_dial).count();
        assert_eq!(dials, 2, "{}", model.name);
    }
}

#[test]
fn keys_with_another_job_and_back() {
    let scene = Scene::new("K95 RGB PLATINUM XT", CALM);
    let usual = scene.toy.file(2).unwrap();
    // G1 still does what it does by itself.
    scene.toy.press(&[131]);
    scene.toy.press(&[]);
    assert_eq!(scene.next(), None);

    scene.take(&["g1", "mute"]);
    let mut expected = usual.clone();
    (expected[131], expected[102]) = (0, 0);
    assert_eq!(scene.toy.file(2).unwrap(), expected);
    scene.toy.press(&[131, 132]);
    scene.toy.press(&[132]);
    assert_eq!(scene.all(), [("g1".into(), KeyChange::Down), ("g1".into(), KeyChange::Up)]);

    let place = scene.keys.keys().iter().find(|key| key.id == "g1").unwrap().place.unwrap();
    assert_eq!((place.x, place.width, place.height), (0, 100, 100));

    scene.take(&[]);
    assert_eq!(scene.toy.file(2).unwrap(), usual);
    scene.toy.press(&[]);
    scene.toy.press(&[131]);
    assert_eq!(scene.next(), None);

    for id in ["a", "left", "key4", "", "fn+f5"] {
        let error = scene.keys.take_keys(&BTreeSet::from([id.to_owned()]), &soon()).unwrap_err();
        assert_eq!(error.fault, Fault::NotAllowed, "{id}");
    }
}

/// A keyboard whose keys need nobody goes on when nobody waits any more, but takes back the keys that had another job.
#[test]
fn keys_go_back_when_nobody_waits() {
    let scene = Scene::new("K95 RGB PLATINUM XT", CALM);
    let usual = scene.toy.file(2).unwrap();
    scene.take(&["g1"]);
    assert_ne!(scene.toy.file(2).unwrap(), usual);
    eventually("the map is as usual again", || scene.toy.file(2).unwrap() == usual);
    scene.show(GREEN);
    assert_eq!(scene.toy.mode(), 2);
    // They are back as soon as somebody waits again.
    assert_eq!(scene.next(), None);
    assert_ne!(scene.toy.file(2).unwrap(), usual);
}

#[test]
fn media_functions_of_a_keyboard_with_a_plain_map() {
    let scene = Scene::new("K60 RGB PRO", CALM);
    let f8 = 65;
    scene.toy.press(&[f8]);
    scene.toy.press(&[]);
    assert_eq!(scene.next(), None);
    scene.toy.press(&[122]);
    scene.toy.press(&[122, f8]);
    assert_eq!(scene.next(), Some(("fn+f8".into(), KeyChange::Down, Some(Press::VolumeUp))));
    // Fn first or last, the key comes up all the same.
    scene.toy.press(&[f8]);
    scene.toy.press(&[]);
    assert_eq!(scene.next(), Some(("fn+f8".into(), KeyChange::Up, Some(Press::VolumeUp))));
    assert_eq!(scene.next(), None);
}

/// A key that somebody holds must come up again, whatever happens to the device.
#[test]
fn a_held_key_comes_up_when_the_device_goes() {
    let scene = Scene::new("SCIMITAR RGB ELITE", CALM);
    let side3 = 7;
    scene.toy.press(&[side3]);
    assert_eq!(scene.next(), Some(("side3".into(), KeyChange::Down, Some(Press::Key(0x20)))));
    scene.toy.unplug();
    let next = || scene.keys.next_key(&soon());
    let event = next().unwrap().unwrap();
    assert_eq!((&*scene.keys.keys()[event.key].id, event.change), ("side3", KeyChange::Up));
    assert!(next().unwrap_err().is_lost());
    assert!(scene.lights.show(&[RED; 5], &soon()).unwrap_err().is_lost());
}

#[test]
fn side_buttons_type_what_they_typed() {
    let scene = Scene::new("SCIMITAR RGB ELITE WIRELESS", CALM);
    let usual: Vec<_> = scene.keys.keys().iter().filter_map(|key| key.usual).collect();
    // 1 to 9 and 0, then minus and equals.
    assert_eq!(usual, [0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E].map(Press::Key));
    // What stands behind the last button is something else.
    scene.toy.press(&(17..100).collect::<Vec<_>>());
    assert_eq!(scene.next(), None);
}

#[test]
fn the_dpi_button_steps_and_shows_it() {
    let scene = Scene::new("M65 RGB ULTRA", CALM);
    let (up, down, dpi_light) = (5, 6, 2);
    // Nothing has changed so far: 900 is what it had, and none of its steps.
    assert_eq!((scene.dpi(), scene.option("dpi.step"), scene.toy.kept_writes()), (900, choice("own"), 0));
    scene.toy.press(&[up]);
    scene.wait_for("1200", || scene.dpi() == 1200);
    scene.wait_for("the colour of step 3", || scene.toy.colors() == [BLUE, BLUE, GREEN]);
    assert_eq!(scene.option("dpi.step"), choice("3"));
    // X and Y.
    assert_eq!((scene.toy.property(0x21), scene.toy.property(0x22), scene.toy.kept_writes()), (vec![0xB0, 4], vec![0xB0, 4], 2));
    scene.toy.press(&[]);
    scene.toy.press(&[down]);
    scene.wait_for("800", || scene.dpi() == 800);
    // At the end of the row it stays there.
    for _ in 0..3 {
        scene.toy.press(&[]);
        scene.toy.press(&[down]);
    }
    scene.wait_for("400", || scene.dpi() == 400);
    scene.wait_for("red", || scene.toy.colors()[dpi_light] == RED);

    scene.set("dpi.1", OptionValue::Number(600));
    assert_eq!(scene.dpi(), 600);
    scene.set("dpi.1.color", OptionValue::Color(BLUE));
    assert_eq!(scene.toy.colors()[dpi_light], BLUE);
    scene.set("dpi.light", switch(false));
    scene.show(RED);
    assert_eq!(scene.toy.colors(), [RED, RED, RED]);
    // And back to what the mouse had.
    scene.set("dpi.step", choice("own"));
    assert_eq!(scene.dpi(), 900);
}

#[test]
fn vertical_dpi_needs_two_verified_registers_and_preserves_the_original_pair() {
    let world = World::new();
    let toy = Toy::plug_with(&world, model("M65 RGB ULTRA"), "ABC123", |target| {
        target.properties.insert(0x22, 1100u16.to_le_bytes().to_vec());
    });
    let scene = Scene::on(toy, family(&world, CALM));
    let axes = || [0x21, 0x22].map(|id| u16::from_le_bytes(scene.toy.property(id).try_into().unwrap()));
    scene.set("dpi.y.1", OptionValue::Number(700));
    assert_eq!(axes(), [900, 1100]);
    scene.set("dpi.step", choice("1"));
    assert_eq!(axes(), [400, 400]);
    scene.set("dpi.separate", switch(true));
    assert_eq!(axes(), [400, 700]);
    scene.set("dpi.1", OptionValue::Number(500));
    assert_eq!(axes(), [500, 700]);
    scene.toy.press(&[7]);
    scene.wait_for("sniper on both axes", || axes() == [200, 200]);
    scene.toy.press(&[]);
    scene.wait_for("separate again", || axes() == [500, 700]);
    scene.set("dpi.separate", switch(false));
    assert_eq!(axes(), [500, 500]);
    scene.set("dpi.step", choice("own"));
    assert_eq!(axes(), [900, 1100]);

    let single = Scene::new("KATAR PRO", CALM);
    assert!(single.lights.set_option("dpi.separate", &switch(true), &soon()).is_err());
    assert!(single.lights.set_option("dpi.y.1", &OptionValue::Number(700), &soon()).is_err());
    assert_eq!(single.toy.kept_writes(), 0);
}

#[test]
fn one_button_goes_round() {
    let scene = Scene::new("M75 WIRELESS", QUICK);
    let mut seen = Vec::new();
    for _ in 0..6 {
        let before = scene.option("dpi.step");
        scene.toy.press(&[7]);
        scene.toy.press(&[]);
        scene.wait_for("a step", || scene.option("dpi.step") != before);
        seen.push(scene.option("dpi.step"));
    }
    assert_eq!(seen, ["3", "4", "5", "1", "2", "3"].map(choice));
    // It has no light for that, so all of them show it for a moment.
    scene.wait_for("blue again", || scene.toy.colors() == [BLUE, BLUE]);
    scene.toy.press(&[7]);
    scene.wait_for("violet for a moment", || scene.toy.colors() == [Rgb::new(255, 0, 255); 2]);
    scene.wait_for("blue again", || scene.toy.colors() == [BLUE, BLUE]);
}

#[test]
fn the_sniper_button_works_as_long_as_it_is_down() {
    let scene = Scene::new("M65 RGB ULTRA WIRELESS", CALM);
    scene.toy.press(&[7]);
    scene.wait_for("slow", || scene.dpi() == 200);
    scene.wait_for("yellow", || scene.toy.colors()[1] == SNIPER_COLOR);
    let count = scene.toy.kept_writes();
    scene.toy.main.clear();
    scene.set("dpi.sniper.color", OptionValue::Color(GREEN));
    assert_eq!(scene.toy.colors()[1], GREEN);
    assert_eq!(scene.toy.kept_writes(), count);
    assert!(scene.toy.main.reports().iter().all(|report| report[2] == 6));
    scene.toy.press(&[]);
    scene.wait_for("as before", || scene.dpi() == 900);
    // If noCUE goes meanwhile, the mouse gets its own sensitivity back with its own mode.
    scene.toy.press(&[7]);
    scene.wait_for("slow", || scene.dpi() == 200);
    scene.toy.press(&[]);
    scene.wait_for("as before", || scene.dpi() == 900);
    scene.lights.release(&soon()).unwrap();
    assert_eq!(scene.toy.mode(), 1);
}

#[test]
fn a_row_of_dpi_lights_counts() {
    let scene = Scene::new("NIGHTSABRE WIRELESS", CALM);
    let color = OptionValue::Color(GREEN);
    scene.set("dpi.color", color);
    let row = |step: &str| {
        scene.set("dpi.step", choice(step));
        let colors = scene.toy.colors();
        [12, 13, 14].map(|light: usize| colors[light] == GREEN)
    };
    let seen = ["1", "2", "3", "4", "5"].map(row);
    let (on, off) = (true, false);
    assert_eq!(seen, [[on, off, off], [on, on, off], [off, on, off], [off, on, on], [off, off, on]]);
}

/// The steps that the mouse has in its own mode, if it tells them.
#[test]
fn the_steps_of_the_mouse_come_first() {
    let world = World::new();
    let toy = Toy::plug_with(&world, model("M75 WIRELESS"), "ABC123", |target| {
        for (register, step) in (0x18..).zip([500u16, 1000, 1500, 2030, 26_000]) {
            target.properties.insert(register, step.to_le_bytes().to_vec());
        }
    });
    let scene = Scene::on(toy, family(&world, CALM));
    let steps: Vec<_> = (1..=5).map(|n| scene.option(&format!("dpi.{n}"))).collect();
    assert_eq!(steps, [500, 1000, 1500, 2000, 26_000].map(OptionValue::Number));
}

/// A mouse that does not tell its sensitivity keeps its own mode.
#[test]
fn no_sensitivity_no_lights() {
    let world = World::new();
    let toy = Toy::plug_with(&world, model("M75 WIRELESS"), "ABC123", |target| {
        target.properties.remove(&0x21);
        target.properties.remove(&0x22);
    });
    let family = family(&world, CALM);
    let open = nocue_core::device::Family::<dyn LightingDevice>::open(&*family, "mouse:ABC123", &Default::default(), &soon());
    let error = open.err().unwrap();
    assert!(error.fault == Fault::BadReply && error.message.contains("sensitivity"), "{error}");
    assert!(toy.is_let_go() && toy.mode() == 1);
    // Its battery is still there, and what it keeps itself.
    let meter = family.meter("mouse:ABC123");
    assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    let options: Vec<_> = meter.options().into_iter().map(|option| option.id).collect();
    assert!(
        options.contains(&"lift.height".into()) && !options.iter().any(|id| id.starts_with("dpi.") || id == "brightness"),
        "{options:?}"
    );
    assert!(nocue_core::device::Family::<dyn LightingDevice>::open(&*family, "mouse:ABC123", &Default::default(), &soon()).is_err());
    assert_eq!(meter.read(&soon()).unwrap().len(), 2);
    for address in [0x21, 0x22] {
        toy.firmware().main().properties.insert(address, 900u16.to_le_bytes().into());
    }
    let lights = family.lights("mouse:ABC123");
    lights.show(&[BLUE; 2], &soon()).unwrap();
    assert_eq!(toy.mode(), 2);
    assert_eq!(toy.main.open_count(), 1);
    assert!(meter.read(&soon()).unwrap_err().is_lost());
}

/// Nobody knows the numbers of the extra keys of these two layouts.
#[test]
fn an_unknown_layout() {
    for (layout, is_known) in [(1, true), (2, true), (3, false), (4, false), (0, true), (9, true)] {
        let world = World::new();
        let toy = Toy::plug_with(&world, model("K100 AIR WIRELESS"), "ABC123", |target| {
            target.properties.insert(0x41, vec![layout]);
        });
        let family = family(&world, CALM);
        let open = nocue_core::device::Family::<dyn LightingDevice>::open(&*family, "keyboard:ABC123", &Default::default(), &soon());
        assert_eq!(open.is_ok(), is_known, "{layout}");
        if let Ok(lights) = open {
            // A European one has two keys that an American one has not, and lacks one.
            let american = crate::face::Face::new(toy.model, Default::default()).lights.len();
            assert_eq!(lights.unwrap().led_count(), american + usize::from(layout == 2), "{layout}");
        } else {
            assert!(family.meter("keyboard:ABC123").options().iter().any(|option| option.id == "polling.rate"));
            assert_eq!(toy.mode(), 1);
        }
    }
}

/// Some have it in another register than the reference says.
#[test]
fn the_mouse_decides_which_register_it_has() {
    let world = World::new();
    let toy = Toy::plug_with(&world, model("KATAR PRO"), "ABC123", |target| {
        target.properties.remove(&0x20);
        target.properties.insert(0x21, vec![0xDC, 5]);
        target.properties.insert(0x22, vec![0xDC, 5]);
    });
    let scene = Scene::on(toy, family(&world, CALM));
    scene.set("dpi.step", choice("1"));
    assert_eq!((scene.toy.property(0x21), scene.toy.property(0x22)), (vec![0x20, 3], vec![0x20, 3]));
}

#[test]
fn brightness_keys_of_every_kind() {
    // In percent, with a key that begins again at dark.
    let scene = Scene::new("K70 RGB PRO", CALM);
    let mut seen = Vec::new();
    for _ in 0..7 {
        let before = scene.option("brightness");
        scene.toy.press(&[113]);
        scene.toy.press(&[]);
        scene.wait_for("another brightness", || scene.option("brightness") != before);
        seen.push(scene.option("brightness"));
    }
    assert_eq!(seen, [0, 20, 40, 60, 80, 100, 0].map(OptionValue::Number));
    assert_eq!((scene.toy.property(2), scene.toy.kept_writes()), (vec![0, 0], 7));

    // In steps of its own.
    let scene = Scene::new("K95 RGB PLATINUM XT", CALM);
    scene.toy.press(&[113]);
    scene.wait_for("dark", || scene.toy.property(0x44) == [0]);
    scene.toy.press(&[]);
    scene.toy.press(&[113]);
    scene.wait_for("one step", || scene.toy.property(0x44) == [1]);

    // With two keys and Fn.
    let scene = Scene::new("K70 CORE RGB", CALM);
    scene.toy.press(&[122, 60]);
    scene.wait_for("darker", || scene.toy.property(2) == 800u16.to_le_bytes());
    scene.toy.press(&[122]);
    scene.toy.press(&[122, 61]);
    scene.wait_for("brighter", || scene.toy.property(2) == 1000u16.to_le_bytes());
    scene.toy.press(&[122]);
    scene.toy.press(&[122, 61]);
    scene.toy.press(&[]);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(scene.toy.kept_writes(), 2);

    // A mouse has none, so its colours get darker.
    let scene = Scene::new("M75 WIRELESS", CALM);
    scene.set("brightness", OptionValue::Number(20));
    assert_eq!((scene.toy.colors(), scene.toy.kept_writes()), (vec![Rgb::new(0, 0, 51); 2], 0));
}

#[test]
fn the_lock_key_locks_and_shows_it() {
    let scene = Scene::new("K100 AIR WIRELESS", CALM);
    scene.toy.press(&[114]);
    scene.wait_for("locked", || scene.toy.property(0x45) == [1]);
    scene.wait_for("red", || scene.toy.colors()[114] == RED && scene.toy.colors()[2] == Rgb::WHITE);
    scene.set("lock.indicator.color", OptionValue::Color(RED));
    scene.set("lock.button.color", OptionValue::Color(GREEN));
    assert_eq!(scene.toy.colors()[114], GREEN);
    assert_eq!(scene.toy.colors()[2], RED);
    assert_eq!(scene.toy.kept_writes(), 1);
    // That is no setting, so noCUE neither shows nor remembers it.
    assert!(!scene.lights.options().iter().any(|option| option.id == "lock.on"));
    assert_eq!(scene.lights.set_option("lock.on", &switch(false), &soon()).unwrap_err().fault, Fault::NotAllowed);
    scene.toy.press(&[]);
    scene.toy.press(&[114]);
    scene.wait_for("free", || scene.toy.property(0x45) == [0]);
    scene.wait_for("blue", || scene.toy.colors()[114] == BLUE);

    // If it would lock nothing at all, it locks the Windows key.
    scene.set("lock.windows", switch(false));
    scene.set("lock.altf4", switch(false));
    assert_eq!(scene.toy.property(0x4A), [0]);
    scene.toy.press(&[]);
    scene.toy.press(&[114]);
    scene.wait_for("locked", || scene.toy.property(0x45) == [1]);
    assert_eq!((scene.toy.property(0x4A), scene.option("lock.windows")), (vec![1], switch(true)));
    // Several of them share one byte.
    scene.set("lock.alttab", switch(true));
    assert_eq!(scene.toy.property(0x4A), [3]);
}

/// What the user has changed with its keys while noCUE was not there counts, and the other mode does not change it.
#[test]
fn brightness_goes_along_into_software_mode() {
    let world = World::new();
    let toy = Toy::plug(&world, model("K70 RGB PRO"));
    let family = family(&world, CALM);
    let id = family.found_lights()[0].id.clone();
    let lights = family.lights(&id);
    toy.firmware().main().properties.insert(2, 340u16.to_le_bytes().to_vec());
    lights.show(&vec![RED; lights.led_count()], &soon()).unwrap();
    let brightness = lights.options().into_iter().find(|option| option.id == "brightness").unwrap();
    assert_eq!((brightness.value, toy.property(2), toy.kept_writes()), (OptionValue::Number(34), vec![0x54, 1], 0));
}

/// The device has gone back to its own mode without a word.
#[test]
fn control_is_taken_again() {
    let scene = Scene::new("K70 RGB PRO", QUICK);
    scene.toy.firmware().main().mode = 1;
    eventually("in control again", || {
        scene.show(GREEN);
        thread::sleep(Duration::from_millis(5));
        scene.toy.mode() == 2 && scene.toy.colors()[4] == GREEN
    });
}

/// Without a word from the PC, some of them go back to their own lights.
#[test]
fn it_hears_that_somebody_is_there() {
    let scene = Scene::new("K55 RGB PRO XT", QUICK);
    let pings = || scene.toy.main.reports().iter().filter(|report| report[..4] == [0, 8, 0x12, 0]).count();
    scene.wait_for("a few pings", || pings() >= 3);
    // A mat has nobody who listens to it, so its lights see to that.
    let world = World::new();
    let toy = Toy::plug(&world, model("MM700 RGB"));
    let family = family(&world, QUICK);
    let lights = family.lights(&family.found_lights()[0].id);
    eventually("a ping", || {
        lights.show(&[RED; 3], &soon()).unwrap();
        toy.main.reports().iter().any(|report| report[..4] == [0, 8, 0x12, 0])
    });
}

/// Somebody else listens to the keys and lets nobody else do that.
#[test]
fn deaf_means_dark() {
    let world = World::new();
    let model = model("M65 RGB ULTRA");
    let [main, _] = infos(model.products[0], "ABC123");
    let mut firmware = nocue_fakes::Bragi::new(format(model), 65);
    fill(firmware.main(), model);
    let plug = world.plug(main, firmware);
    let family = family(&world, CALM);
    let lights = family.lights("mouse:ABC123");
    let error = lights.show(&[RED; 3], &soon()).unwrap_err();
    assert!(error.fault == Fault::BadReply && error.message.contains("cannot hear the buttons"), "{error}");
    assert_eq!(plug.firmware.lock().unwrap().main().mode, 1);
    // What the user sets still works.
    lights.set_option("angle.snapping", &switch(true), &soon()).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().main().properties[&7], [1]);
}

#[test]
fn a_held_sniper_keeps_its_original_job_until_release() {
    let scene = Scene::new("M65 RGB ULTRA WIRELESS", CALM);
    scene.toy.press(&[7]);
    scene.wait_for("slow", || scene.dpi() == 200);
    scene.take(&["sniper"]);
    scene.toy.press(&[]);
    scene.wait_for("normal", || scene.dpi() == 900);
    assert_eq!(scene.next(), None);
    scene.toy.press(&[7]);
    assert_eq!(scene.next().map(|e| e.1), Some(KeyChange::Down));
    scene.take(&[]);
    scene.toy.press(&[]);
    assert_eq!(scene.next().map(|e| e.1), Some(KeyChange::Up));
    assert_eq!(scene.dpi(), 900);
}

#[test]
fn a_late_event_collection_recovers_an_idle_key_session() {
    let world = World::new();
    let model = model("M65 RGB ULTRA");
    let [main, events] = infos(model.products[0], "ABC123");
    let mut fw = nocue_fakes::Bragi::new(format(model), 65);
    fill(fw.main(), model);
    let plug = world.plug(main, fw);
    let family = family(&world, CALM);
    let keys = family.keys("mouse:ABC123");
    keys.take_keys(&BTreeSet::new(), &soon()).unwrap();
    world.plug(events, nocue_fakes::Bragi::new(format(model), 65));
    let lights = family.lights("mouse:ABC123");
    lights.show(&[RED; 3], &soon()).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().main().mode, 2);
    assert_eq!(plug.open_count(), 1);
    assert!(keys.take_keys(&BTreeSet::new(), &soon()).unwrap_err().is_lost());
}
