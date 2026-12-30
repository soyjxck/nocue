// SPDX-License-Identifier: GPL-3.0-or-later
//! The tables against the numbers that `facts/make.py` has read from the reference, and against common sense. Whatever is different on purpose
//! has its name here.
use std::collections::{BTreeMap, BTreeSet};

use nocue_bragi::{File, Handle};
use nocue_core::device::Place;

use crate::{
    board::{ISO_KEYS, Layout, places},
    face::Face,
    keys,
    mice::KATAR_PRO_WIRELESS,
    model::{Body, Dial, Job, Key, Level, MapKind, Model, Setting, Speech, all, by_product},
    receiver::DONGLES,
};

struct Facts {
    name: &'static str,
    values: BTreeMap<&'static str, &'static str>,
}

impl Facts {
    fn all(text: &'static str) -> Vec<Self> {
        let line = |line: &'static str| {
            let mut words = line.split(' ');
            let name = words.next().unwrap();
            Self { name, values: words.map(|word| word.split_once('=').unwrap()).collect() }
        };
        text.lines().filter(|line| !line.starts_with('#')).map(line).collect()
    }

    fn bytes(&self, key: &str) -> Vec<u8> {
        let text = self.values[key];
        (0..text.len() / 2).map(|n| u8::from_str_radix(&text[2 * n..2 * n + 2], 16).unwrap()).collect()
    }

    fn number(&self, key: &str) -> usize {
        self.values[key].parse().unwrap()
    }

    fn is(&self, key: &str) -> bool {
        self.values[key] == "1"
    }

    fn models(&self) -> BTreeSet<&'static str> {
        let id = |id: &str| u16::from_str_radix(id, 16).unwrap();
        self.values["ids"].split(',').map(|text| by_product(id(text)).unwrap_or_else(|| panic!("{} {text}", self.name)).name).collect()
    }
}

fn mice() -> Vec<Facts> {
    Facts::all(include_str!("../../facts/mice.txt"))
}

fn keyboards() -> Vec<Facts> {
    Facts::all(include_str!("../../facts/keyboards.txt"))
}

fn named(name: &str) -> &'static Model {
    all().find(|model| model.name == name).unwrap()
}

/// Codes of a setting, without the lift height that the user has to measure first: noCUE does not do that.
fn codes(model: &Model, of: impl Fn(&Setting) -> Option<&'static [u8]>) -> BTreeSet<u8> {
    model.settings.iter().find_map(of).unwrap_or_default().iter().copied().collect()
}

fn rates(model: &Model) -> BTreeSet<u8> {
    codes(model, |setting| if let Setting::PollingRate(codes) = setting { Some(*codes) } else { None })
}

#[test]
fn mice_are_as_in_the_reference() {
    for facts in mice() {
        if facts.name == "katarproW" {
            check_mouse(&facts, &KATAR_PRO_WIRELESS);
            continue;
        }
        for name in facts.models() {
            check_mouse(&facts, named(name));
        }
    }
}

fn check_mouse(facts: &Facts, model: &Model) {
    let name = model.name;
    let mouse = model.mouse().unwrap();
    let lights = usize::from(model.paint.lights) + usize::from(model.paint.spare) / 3;
    assert_eq!(lights, facts.number("lights"), "{name}");
    assert_eq!(mouse.dpi.registers, facts.bytes("dpi"), "{name}");
    assert_eq!(format!("{}-{}", mouse.dpi.lowest, mouse.dpi.highest), facts.values["range"], "{name}");
    assert_eq!(model.has_battery, facts.is("battery"), "{name}");
    assert_eq!(matches!(model.speech, Speech::Session { has_login: true, .. }), facts.is("login"), "{name}");
    let has = |setting: Setting| model.settings.contains(&setting);
    assert_eq!(has(Setting::AngleSnapping), facts.is("angle"), "{name}");
    assert_eq!(has(Setting::ButtonResponse), facts.is("response"), "{name}");
    assert_eq!(has(Setting::LeftHand), facts.is("left"), "{name}");
    assert_eq!(has(Setting::Surface), facts.is("surface"), "{name}");
    assert_eq!((has(Setting::MotionSync), has(Setting::RippleControl)), (facts.is("sync"), facts.is("sync")), "{name}");
    // Its driver for the receiver can set it, but the one for the cable cannot. It is the same mouse.
    let only_by_radio = ["DARK CORE RGB PRO", "DARK CORE RGB PRO SE", "M65 RGB ULTRA WIRELESS"];
    assert_eq!(has(Setting::SleepTime), facts.is("sleep") || only_by_radio.contains(&name), "{name}");
    let expected: BTreeSet<_> = match name {
        // Corsair says that it can do 1000 Hz.
        "M75 WIRELESS" => [1, 2, 3, 4].into(),
        // See the table for why these two do not have it.
        "M75 AIR WIRELESS" | "KATAR PRO WIRELESS" => BTreeSet::new(),
        _ => facts.bytes("rates").into_iter().collect(),
    };
    assert_eq!(rates(model), expected, "{name}");
    let heights = codes(model, |setting| if let Setting::LiftHeight(codes) = setting { Some(*codes) } else { None });
    assert_eq!(heights, facts.bytes("lift").into_iter().filter(|code| *code != 6).collect(), "{name}");
    // The reference leaves the DPI buttons to the mouse in its map as well, and still steps the DPI itself.
    assert_eq!(keys::map(model, &BTreeSet::new()).unwrap(), facts.bytes("map"), "{name}");
}

#[test]
fn keyboards_are_as_in_the_reference() {
    let mut problems = Vec::new();
    for facts in keyboards() {
        for name in facts.models() {
            compare_keyboard(&facts, named(name), &mut problems);
        }
    }
    let expected: Vec<_> = ON_PURPOSE.iter().flat_map(|(name, lines)| lines.iter().map(move |line| format!("{name}: {line}"))).collect();
    let only = |a: &[String], b: &[String]| a.iter().filter(|line| !b.contains(line)).cloned().collect::<Vec<_>>().join("\n");
    assert_eq!((only(&problems, &expected), only(&expected, &problems)), Default::default());
}

/// What noCUE does in another way than the reference, and why.
const ON_PURPOSE: &[(&str, &[&str])] = &[
    // It has 61 keys and no dial. The reference has copied that part from another keyboard.
    ("CLIPPER PRO MINI 60", &["dial false, there true"]),
    // Nobody can explain the second register. The lights: a status light, and the ring around the wheel, which its map there forgets.
    ("K100 RGB", &["level 010200, there 010200,016d00", "only here or only there [0, 182, 183, 184, 185, 186, 187, 188], there []"]),
    // Lights that show whether the Windows key is locked. The code there knows them, the maps do not.
    ("K100 AIR WIRELESS", &["only here or only there [2], there []"]),
    ("K55 RGB PRO XT", &["only here or only there [0], there []"]),
    ("K57 RGB WIRELESS", &["only here or only there [1], there []"]),
    ("K70 MAX", &["only here or only there [2], there []"]),
    ("K70 RGB PRO", &["only here or only there [2], there []"]),
    // The menu key would do nothing.
    ("K55 RGB PRO", &["key 101 01, there 00"]),
    // The code there keeps them dark, although the map gives them to the space bar.
    ("K65 PLUS WIRELESS", &["only here or only there [], there [0, 1]"]),
    // The right Ctrl key is 109. There it is 80, which is an arrow, and the light is right.
    ("K65 RGB MINI", &["key 80 39, there 3F", "key 109 3F, there 01"]),
    // B is the only letter there that gets something else.
    ("K70 CORE TKL WIRELESS", &["key 5 39, there 19"]),
    // The edge has 28 lights, the map there 27. The menu key is no modifier.
    ("K70 PRO MINI WIRELESS", &["only here or only there [58], there []", "key 101 39, there 3F"]),
    // It hangs with more than 125 lights.
    ("K70 PRO TKL", &["bytes 377, there 395", "only here or only there [], there [130]"]),
    // The ring around the dial, which only the code there knows.
    ("MAKR 75", &["only here or only there [0, 140, 141, 142, 143, 144, 145], there []"]),
    ("VANGUARD 99 AIR", &["only here or only there [139, 140, 141, 142], there []", "key 76 39, there 38", "key 138 39, there 38"]),
    // The Stream Deck key does nothing there unless the user gives it a job. In its own mode it opens the Stream Deck.
    ("VANGUARD 96", &["key 136 39, there 38"]),
    ("VANGUARD 96 PRO", &["key 136 39, there 38"]),
    ("VANGUARD 96 WIRELESS", &["key 136 39, there 38"]),
];

fn compare_keyboard(facts: &Facts, model: &Model, problems: &mut Vec<String>) {
    let name = model.name;
    let keyboard = model.keyboard().unwrap();
    let mut check = |what: &str, ours: String, theirs: String| {
        if ours != theirs {
            problems.push(format!("{name}: {what} {ours}, there {theirs}"));
        }
    };
    check("battery", model.has_battery.to_string(), facts.is("battery").to_string());
    check("dial", (keyboard.dial != Dial::None).to_string(), facts.is("dial").to_string());
    check("rates", format!("{:?}", rates(model)), format!("{:?}", facts.bytes("rates").into_iter().collect::<BTreeSet<_>>()));
    let level = match model.level() {
        None => "",
        Some(Level::Thousandths) => "010200",
        Some(Level::Steps(_)) => "014400",
    };
    check("level", level.into(), facts.values["level"].into());

    // Colours. Where one kind is told about more lights or fewer than there, its row says why.
    let is_planes = model.paint.file == File::PLANES;
    check("file", if is_planes { "01" } else { "22" }.into(), facts.values["file"].into());
    let colors = u8::from(model.paint.file == File::RGB.on(Handle::One));
    let map = if keyboard.map.handle == Handle::Two { 2 } else { 1 };
    check("handles", format!("{colors}{map}"), facts.values["handles"].into());
    let sent = 3 * usize::from(model.paint.lights) + if is_planes { 0 } else { 2 };
    check("bytes", sent.to_string(), facts.values["bytes"].into());

    // Lights of keys and beside them.
    let face = Face::new(model, Layout::Ansi);
    let ours: BTreeSet<u8> = face.lights.iter().chain(keyboard.locked.iter().map(|(light, _)| light)).copied().collect();
    let theirs: BTreeSet<u8> = facts.bytes("lights").into_iter().collect();
    if !theirs.is_empty() {
        let only = |a: &BTreeSet<u8>, b: &BTreeSet<u8>| a.difference(b).copied().collect::<Vec<_>>();
        check("only here or only there", format!("{:?}", only(&ours, &theirs)), format!("{:?}", only(&theirs, &ours)));
    }

    // Who handles which key. noCUE leaves every number that could type to the keyboard, also if this one has no such key, so that a mistake in the
    // table cannot cost anybody a key. The reference only does that for keys that it knows.
    let edge = face.zones.iter().filter(|zone| zone.id != "keys").flat_map(|zone| &face.lights[zone.offset..zone.offset + zone.count]);
    let edge: BTreeSet<u8> = edge.copied().collect();
    let (ours, map) = (keys::map(model, &BTreeSet::new()).unwrap(), facts.bytes("map"));
    check("length of the map", ours.len().to_string(), map.len().to_string());
    for (number, (ours, there)) in (0u8..).zip(ours.iter().zip(&map)) {
        let is_unknown_there = ISO_KEYS.contains(&number) || edge.contains(&number) || !theirs.is_empty() && !theirs.contains(&number);
        let could_type = matches!(number, 4..=101 | 105..=111) && matches!(ours, 0x39 | 0x3F) && *there <= 1;
        if !(is_unknown_there && could_type) {
            check(&format!("key {number}"), format!("{ours:02X}"), format!("{there:02X}"));
        }
    }
}

/// So that no row goes without a comparison.
#[test]
fn every_row_has_been_compared() {
    let seen: BTreeSet<_> = mice().iter().chain(&keyboards()).filter(|facts| facts.name != "katarproW").flat_map(Facts::models).collect();
    let rest: Vec<_> = all().map(|model| model.name).filter(|name| !seen.contains(name)).collect();
    // The mats have three lights and nothing else (mm700.go). The reference does not know the keyboard, so see its row.
    assert_eq!(rest, ["MM700 RGB", "MM700 3XL RGB", "K60 RGB PRO SE"]);
}

#[test]
fn every_product_and_name_is_there_once() {
    let mut products = BTreeSet::new();
    let mut names = BTreeSet::new();
    for model in all() {
        assert!(names.insert(model.name), "{}", model.name);
        assert!(!model.products.is_empty(), "{}", model.name);
        assert!(!model.is_tested, "{}", model.name);
        for product in model.products {
            assert!(products.insert(*product), "{} {product:04X}", model.name);
        }
    }
    for product in DONGLES.iter().flat_map(|dongle| dongle.products) {
        assert!(products.insert(*product), "receiver {product:04X}");
    }
}

#[test]
fn lights_and_keys_fit_together() {
    for model in all().chain([&KATAR_PRO_WIRELESS]) {
        let name = model.name;
        for layout in [Layout::Ansi, Layout::Iso] {
            let face = Face::new(model, layout);
            // Every light has one place in a frame, and the device has all of them.
            let lights: BTreeSet<_> = face.lights.iter().collect();
            assert_eq!(lights.len(), face.lights.len(), "{name}");
            assert!(!face.lights.is_empty() && face.lights.iter().all(|light| *light < model.paint.lights), "{name}");
            // The zones follow each other without a gap.
            let mut next = 0;
            let mut ids = BTreeSet::new();
            for zone in &face.zones {
                assert_eq!(zone.offset, next, "{name}");
                assert!(zone.count > 0 && ids.insert(&zone.id), "{name}");
                assert!(zone.places.is_empty() || zone.places.len() == zone.count, "{name}");
                next += zone.count;
            }
            assert_eq!(next, face.lights.len(), "{name}");
            // Keys that report: each once, with a name of its own, and none that types.
            assert_eq!(face.keys.len(), face.slots.len(), "{name}");
            let ids: BTreeSet<_> = face.keys.iter().map(|key| &key.id).collect();
            let names: BTreeSet<_> = face.keys.iter().map(|key| &key.name).collect();
            assert_eq!((ids.len(), names.len()), (face.keys.len(), face.keys.len()), "{name}");
            if model.keyboard().is_some() {
                let types = |key: &Key| matches!(key, Key::Alone(4..=101 | 105..=112 | 122));
                assert!(!face.slots.iter().any(|slot| types(&slot.key)), "{name}");
            }
            let by_hand = face.slots.iter().any(|slot| matches!(slot.job, Some(Job::Press(_))));
            assert_eq!(by_hand, model.needs_hands(), "{name}");
            assert!(
                face.keys.iter().zip(&face.slots).all(|(key, slot)| key.usual.is_some() == matches!(slot.job, Some(Job::Press(_)))),
                "{name}"
            );
        }
    }
}

/// Without noCUE pressing anything, every key that types goes on typing, alone and together with Shift, Ctrl and Alt.
#[test]
fn nobody_loses_a_key() {
    for model in all() {
        let Body::Keyboard(keyboard) = &model.body else { continue };
        // Whatever the user gives another job, no key that types can be among it.
        let every = Face::new(model, Layout::Ansi).slots.iter().map(|slot| slot.key).collect();
        for taken in [BTreeSet::new(), every] {
            let map = keys::map(model, &taken).unwrap();
            for number in (4..=101).chain(105..=111).filter(|number| *number < map.len()) {
                let byte = map[number];
                let is_whole = match keyboard.map.kind {
                    MapKind::Plain => byte == 1,
                    MapKind::Layers { .. } => byte & 0x39 == 0x39,
                };
                assert!(is_whole, "{} key {number}: {byte:02X}", model.name);
            }
        }
    }
}

#[test]
fn keys_do_not_overlap() {
    for model in all() {
        let Body::Keyboard(keyboard) = &model.body else { continue };
        for layout in [Layout::Ansi, Layout::Iso] {
            let places = places(keyboard.keys, layout);
            let touches = |a: &Place, b: &Place| a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
            for (n, (key, place)) in places.iter().enumerate() {
                for (other, there) in &places[n + 1..] {
                    // The tall Enter key of a European keyboard is not a rectangle. In its upper half it is wider.
                    let is_enter = layout == Layout::Iso && [40, 50].contains(key) && [40, 50].contains(other);
                    assert!(is_enter || !touches(place, there), "{} {layout:?}: {key} and {other}", model.name);
                }
            }
            assert!(places.iter().all(|(_, place)| place.x < 2600 && place.y < 800), "{}", model.name);
        }
    }
}

/// Whatever a keyboard has a key for has a light there, and the other way round.
#[test]
fn both_layouts_have_the_right_keys() {
    for model in all() {
        let Body::Keyboard(keyboard) = &model.body else { continue };
        if keyboard.keys.is_empty() {
            continue;
        }
        let keys = |layout| places(keyboard.keys, layout).into_iter().map(|(key, _)| key).collect::<BTreeSet<_>>();
        let (ansi, iso) = (keys(Layout::Ansi), keys(Layout::Iso));
        assert_eq!(ansi.difference(&iso).copied().collect::<Vec<_>>(), [49], "{}", model.name);
        assert_eq!(iso.difference(&ansi).copied().collect::<Vec<_>>(), ISO_KEYS, "{}", model.name);
        // Letters, digits, Enter, Shift and the space bar.
        assert!((4..=48).chain([106, 110]).all(|key| ansi.contains(&key)), "{}", model.name);
    }
}
