// SPDX-License-Identifier: GPL-3.0-or-later
//! The fixture is made up: the structure is iCUE 5's, and every name, number and id in it is invented.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use nocue_core::{
    config::{ChannelRule, ConfigRules, CoolingConfig, CoolingProfile, CurvePoint, NoCueConfig, RuleKind},
    cooling::ProfileCatalog,
    import::{IcueImport, IcueImporter},
    ipc::MAX_MEDIA_BYTES,
    sensor::ids,
};

use super::{Any, curve, fixed, rules::assert_safe, telling_temperatures};
use crate::{Catalog, Importer, Rules, curves};

const CURVES: &str = include_str!("../../fixtures/icue/cooling/configurations");
const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/icue");

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0";
const GIF: &[u8] = b"GIF89a";
const WEBP: &[u8] = b"RIFF1234WEBP";
const MP4: &[u8] = b"1234ftypisom";

/// A folder laid out like iCUE's, removed at the end of the test.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let name = format!("{test}-{}", std::process::id());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/engine/tests").join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn read(&self) -> IcueImport {
        Importer.read(&self.0)
    }

    fn curves(&self, text: impl AsRef<[u8]>) {
        fs::create_dir_all(self.0.join("cooling")).unwrap();
        fs::write(self.configurations(), text).unwrap();
    }

    fn configurations(&self) -> PathBuf {
        self.0.join("cooling").join("configurations")
    }

    fn picture(&self, name: &str, start: &[u8], content: u8) -> PathBuf {
        let path = self.0.join("assets").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, [start, &[content; 100]].concat()).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> IcueImport {
    Importer.read(Path::new(FIXTURE))
}

fn names(import: &IcueImport) -> Vec<&str> {
    import.profiles.iter().map(|p| p.name.as_str()).collect()
}

fn files(import: &IcueImport) -> Vec<String> {
    import.images.iter().map(|image| image.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

// Curves

#[test]
fn custom_curves_come_over_and_presets_do_not() {
    let import = fixture();
    let expected = ["Evening", "Rendering & export", "Steady", "Old fans", "Games", "Case", "Rendering & export (device memory)", "Probe"];
    assert_eq!(names(&import), expected);
    let named = |name: &str| import.profiles.iter().find(|p| p.name == name).unwrap();

    let evening = named("Evening");
    assert_eq!(evening.fans, curve(ids::COOLANT, &[(28.0, 18), (33.0, 18), (39.0, 47), (46.0, 88), (49.0, 100)]));
    assert_eq!((evening.id.as_str(), evening.built_in), ("icue-00000000111142228333000000000001", false));

    assert_eq!(named("Rendering & export").fans.sensor_id, ids::CPU_TEMPERATURE);
    assert_eq!(named("Steady").fans, fixed(55));
    assert_eq!(named("Old fans").fans.target_rpm, Some(900));
    assert_eq!(named("Probe").fans.sensor_id, ids::COOLER_PROBE);
    // The point in the middle was switched off in iCUE.
    assert_eq!(named("Games").fans, curve(ids::GPU_TEMPERATURE, &[(40.0, 30), (80.0, 95)]));
    let ids: std::collections::HashSet<_> = import.profiles.iter().map(|p| &p.id).collect();
    assert_eq!(ids.len(), expected.len());
}

#[test]
fn the_pump_runs_at_full_speed_unless_it_has_a_curve_of_its_own() {
    for profile in fixture().profiles {
        if profile.name == "Games" {
            assert_eq!(profile.pump, curve(ids::GPU_TEMPERATURE, &[(30.0, 50), (45.0, 100)]));
        } else {
            assert_eq!(profile.pump, ChannelRule::default(), "{}", profile.name);
        }
    }
}

#[test]
fn what_cannot_come_over_is_explained() {
    assert_eq!(
        fixture().notes,
        [
            "“Drives” was left out because it follows a sensor that noCUE cannot read. Set it up again with another sensor.",
            "“Case” followed a sensor on another device. It now follows the coolant, so check its temperatures before you use it.",
        ]
    );
}

#[test]
fn imported_profiles_already_follow_the_rules() {
    let profiles = fixture().profiles;
    let cooling = CoolingConfig { active_profile_id: profiles[0].id.clone(), profiles, ..Default::default() };
    let config = NoCueConfig { cooling, ..Default::default() };
    assert_safe(&config);
    assert_eq!(Rules.normalize(config.clone()), config);
}

#[test]
fn nothing_is_changed() {
    fn state(folder: &Path) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
        let mut all = Vec::new();
        for path in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
            all.push((path.clone(), fs::metadata(&path).unwrap().modified().unwrap(), fs::read(&path).unwrap_or_default()));
            if path.is_dir() {
                all.extend(state(&path));
            }
        }
        all
    }
    let folder = Folder::new("nothing_is_changed");
    folder.curves(CURVES);
    folder.picture("background_media/one", PNG, 0);
    let before = state(&folder.0);
    let import = folder.read();
    assert_eq!((import.profiles.len(), import.images.len()), (8, 1));
    assert_eq!(state(&folder.0), before);
}

#[test]
fn a_missing_folder_or_file_gives_a_note() {
    let folder = Folder::new("a_missing_folder");
    for path in [Path::new(""), Path::new("  "), &folder.0.join("gone"), Path::new("?:\\<bad>\0"), Path::new(file!())] {
        let import = Importer.read(path);
        assert_eq!(
            import.notes,
            ["iCUE's settings were not found on this account. Sign in to Windows as the person who used iCUE and try again."]
        );
        assert!(import.profiles.is_empty() && import.images.is_empty());
    }
    let expected = ["iCUE has no cooling settings on this account, so there were no fan curves to bring over."];
    assert_eq!(folder.read().notes, expected);
    fs::create_dir_all(folder.configurations()).unwrap();
    assert_eq!(folder.read().notes, expected);
}

#[test]
fn damaged_text_gives_a_note() {
    let folder = Folder::new("damaged_text");
    let half = &CURVES[..CURVES.len() / 2];
    let wrong_end = CURVES.replace("</name>", "</nam>");
    for text in ["", " ", "nonsense", "\0\0\0\0\0\0", "<cereal>", half, &wrong_end, "<cereal/><cereal/>", "<a b='1' b='2'/>", "&x;"] {
        folder.curves(text);
        let import = folder.read();
        assert!(import.profiles.is_empty());
        assert_eq!(import.notes.len(), 1, "{:?}", import.notes);
        assert!(import.notes[0].starts_with("iCUE's cooling settings are damaged"), "{:?}", import.notes);
    }
    // Not UTF-8, though it is all well formed.
    folder.curves([b"<cereal>\xFF</cereal>".as_slice(), b""].concat());
    assert!(folder.read().notes[0].starts_with("iCUE's cooling settings are damaged"));
}

#[test]
fn endless_nesting_and_endless_lists_are_dealt_with_at_once() {
    let folder = Folder::new("endless_nesting");
    let nested = "<a>".repeat(500_000) + &"</a>".repeat(500_000);
    let many = format!("<cereal>{}</cereal>", "<a/>".repeat(1_100_000));
    let long = " ".repeat(16_000_001);
    for text in [nested, many, long] {
        folder.curves(text);
        let start = Instant::now();
        let import = folder.read();
        assert!(start.elapsed() < Duration::from_secs(20), "took {:?}", start.elapsed());
        assert_eq!((import.profiles.len(), import.notes.len()), (0, 1));
    }
}

#[test]
fn another_format_gives_a_note() {
    let folder = Folder::new("another_format");
    for text in
        ["<settings><configurations/></settings>", "<cereal><value0/></cereal>", "<?xml version=\"1.0\" encoding=\"klingon\"?><cereal/>"]
    {
        folder.curves(text);
        let notes = folder.read().notes;
        assert!(notes.len() == 1 && notes[0].starts_with("iCUE's cooling settings are in a format noCUE does not know"), "{notes:?}");
    }
    folder.curves("<cereal><value0><configurations/></value0></cereal>");
    assert_eq!(
        folder.read().notes,
        ["iCUE has no fan curves of your own. Its presets are not copied, because noCUE has built-in profiles."]
    );
}

#[test]
fn document_types_and_outside_files_are_refused() {
    let folder = Folder::new("document_types");
    let secret = folder.0.join("secret.txt");
    fs::write(&secret, "TOPSECRET").unwrap();
    let mut laughs = String::from("<!DOCTYPE cereal [<!ENTITY a \"ha\">");
    for (this, last) in ('b'..='z').zip('a'..='y') {
        laughs += &format!("<!ENTITY {this} \"{}\">", format!("&{last};").repeat(10));
    }
    let outside = format!("<!DOCTYPE cereal [<!ENTITY x SYSTEM \"file:///{}\">]>", secret.display());
    let remote = "<!DOCTYPE cereal SYSTEM \"http://127.0.0.1:9/x.dtd\">";
    for (head, name) in [(outside.as_str(), "&x;"), (remote, "Evening"), (&(laughs + "]>"), "&z;"), ("<!DOCTYPE cereal>", "Evening")] {
        let text = CURVES.replacen("<cereal>", &format!("{head}<cereal>"), 1);
        folder.curves(text.replace("<name>Evening</name>", &format!("<name>{name}</name>")));
        let import = folder.read();
        assert_eq!((import.profiles.len(), import.notes.len()), (0, 1));
        assert!(!import.notes[0].contains("TOPSECRET"));
    }
}

#[test]
fn another_version_of_the_format_is_read_but_mentioned() {
    let folder = Folder::new("another_version");
    let file = |version: u16| format!("<cereal_class_version>{version}</cereal_class_version>\n\t\t<storages");
    for (known, other) in [(">503<", ">504<"), (">301<", ">302<"), (">303<", ">299<"), (&file(500), &file(600))] {
        assert!(CURVES.contains(known), "{known}");
        folder.curves(CURVES.replace(known, other));
        let import = folder.read();
        assert_eq!(import.profiles.len(), 8);
        assert_eq!(
            import.notes.last().unwrap(),
            "These curves come from a version of iCUE that noCUE was not tested with. Check their temperatures and speeds before you use them."
        );
    }
}

#[test]
fn names_that_clash_or_are_missing_are_sorted_out() {
    let folder = Folder::new("names_that_clash");
    folder.curves(
        CURVES
            .replace("<name>Games</name>", "<name>Evening</name>")
            .replace("<name>Case</name>", "<name></name>")
            .replace("<name>Probe</name>", &format!("<name>{}</name>", "p".repeat(300)))
            .replace("{00000000-1111-4222-8333-000000000002}", "?")
            .replace("{00000000-1111-4222-8333-000000000010}", "{00000000-1111-4222-8333-000000000001}"),
    );
    let import = folder.read();
    let long = "p".repeat(60);
    let expected =
        ["Evening", "Rendering & export", "Steady", "Old fans", "Evening 2", "iCUE curve", "Rendering & export (device memory)", &long];
    assert_eq!(names(&import), expected);
    let ids: Vec<_> = import.profiles.iter().map(|p| p.id.as_str()).collect();
    assert_eq!((ids[0], ids[1], ids[6]), ("icue-00000000111142228333000000000001", "icue-2", "icue-00000000111142228333000000000001-2"));
}

#[test]
fn no_more_curves_come_over_than_there_is_room_for() {
    let (start, rest) = CURVES.split_once("<value0>\n\t\t\t\t\t\t\t\t\t\t\t<polymorphic_id>").unwrap();
    let one = |n: u32| {
        format!(
            "<v><ptr_wrapper><data><base><name>Curve {n}</name><predefined>false</predefined></base><fanMode>Custom</fanMode><customModePoints><p><sensorValue>40</sensorValue><rpmPercents>{n}</rpmPercents></p></customModePoints></data></ptr_wrapper></v>"
        )
    };
    let many: String = (0..90).map(one).collect();
    let folder = Folder::new("no_more_curves");
    folder.curves(format!("{start}{many}<value0><polymorphic_id>{rest}"));
    let import = folder.read();
    assert_eq!((import.profiles.len(), import.profiles[49].name.as_str()), (50, "Curve 49"));
    // Without a sensor it is the coolant, and that is worth a word.
    assert_eq!(import.profiles[0].fans.sensor_id, ids::COOLANT);
    assert!(import.notes[0].contains("“Curve 0” followed a sensor on another device."));
    // One word for each that is here, and one for all that are not.
    assert_eq!(import.notes.len(), 51);
    let limit = "Only the first 50 of your curves were brought over, because noCUE has no room for more profiles.";
    assert_eq!(import.notes[50], limit);

    // iCUE keeps a second copy of its curves for device memory mode. Nothing is missing when that one has no room.
    let fifty: String = (0..50).map(one).collect();
    folder.curves(format!("<cereal><configurations>{fifty}</configurations><configurations>{fifty}</configurations></cereal>"));
    let import = folder.read();
    assert!(import.profiles.len() == 50 && !import.notes.iter().any(|note| note == limit), "{:?}", import.notes);
}

#[test]
fn sensors_are_known_by_their_ids() {
    let commander = "vid<6940>pid<3122>serial<MADEUP>senstype<temperature>";
    for (id, expected) in [
        (format!("{commander}sensindex<0>").as_str(), (Some(ids::COOLANT), true)),
        (commander, (Some(ids::COOLANT), true)),
        (&format!("{commander}sensindex<1>"), (Some(ids::COOLER_PROBE), true)),
        // There is no third sensor on that device.
        (&format!("{commander}sensindex<2>"), (Some(ids::COOLANT), false)),
        ("vid<6940>pid<3100>serial<>senstype<temperature>sensindex<0>", (Some(ids::COOLANT), true)),
        ("vid<6940>pid<3088>serial<x>senstype<temperature>sensindex<0>", (Some(ids::COOLANT), false)),
        ("vid<1b1c>pid<000002>serial<0>index<0>senstype<TemperatureCore>sensindex<7>", (Some(ids::CPU_TEMPERATURE), true)),
        ("vid<1b1c>pid<000007>serial<0>index<1>senstype<Temperature>sensindex<0>", (Some(ids::GPU_TEMPERATURE), true)),
        ("vid<1b1c>pid<000007>serial<0>index<1>senstype<Load>sensindex<0>", (None, false)),
        ("vid<1b1c>pid<000001>serial<0>index<0>senstype<Temperature>sensindex<0>", (None, false)),
        ("", (Some(ids::COOLANT), false)),
        ("something else", (None, false)),
        ("vid<6940>pid<3122>senstype<temperature>sensindex<0>and more", (None, false)),
        ("vid<69<40>pid<3122>senstype<temperature>", (None, false)),
        ("vid<é>pid<ü>senstype<", (None, false)),
    ] {
        assert_eq!(curves::sensor(id), expected, "{id}");
    }
}

/// One curve of the user's called "X", with these fields.
fn one_curve(fields: &str) -> String {
    format!(
        "<cereal><configurations><v><ptr_wrapper><data><base><name>X</name><predefined>false</predefined></base>{fields}</data></ptr_wrapper></v></configurations></cereal>"
    )
}

fn read_curve(fields: &str) -> (Option<CoolingProfile>, Vec<String>) {
    let mut notes = Vec::new();
    let mut profiles = curves::parse(one_curve(fields).as_bytes(), &mut notes);
    assert!(profiles.len() <= 1);
    (profiles.pop(), notes)
}

const LIQUID: &str = "<sensorId>vid&lt;6940&gt;pid&lt;3122&gt;serial&lt;MADEUP&gt;senstype&lt;temperature&gt;sensindex&lt;0&gt;</sensorId>";
const GRAPHICS: &str =
    "<sensorId>vid&lt;1b1c&gt;pid&lt;000007&gt;serial&lt;0&gt;index&lt;0&gt;senstype&lt;Temperature&gt;sensindex&lt;0&gt;</sensorId>";
const DISK: &str =
    "<sensorId>vid&lt;1b1c&gt;pid&lt;000001&gt;serial&lt;0&gt;index&lt;0&gt;senstype&lt;Temperature&gt;sensindex&lt;0&gt;</sensorId>";
const OTHER_DEVICE: &str =
    "<sensorId>vid&lt;6940&gt;pid&lt;3088&gt;serial&lt;MADEUP&gt;senstype&lt;temperature&gt;sensindex&lt;0&gt;</sensorId>";
const SLOW: &str =
    "<p><sensorValue>30</sensorValue><rpmPercents>0</rpmPercents></p><p><sensorValue>50</sensorValue><rpmPercents>100</rpmPercents></p>";

/// From the review: iCUE keeps the points of a curve even when it does not use them. A damaged speed or an unknown mode let them run, with
/// the fans at 0%, and nobody was told.
#[test]
fn only_a_mode_that_is_known_comes_over() {
    let with = |mode: &str| read_curve(&format!("{mode}{LIQUID}<customModePoints>{SLOW}</customModePoints>"));
    for speed in ["?", "", "-5", "-0.5", "100.5", "101", "NaN", "inf", "1e999", "50%"] {
        assert_eq!(
            with(&format!("<fanMode>FixedPercentage</fanMode><fixedPercents>{speed}</fixedPercents>")),
            (None, vec!["“X” was left out because its fan speed could not be read. Set it up again in noCUE.".into()]),
            "{speed}"
        );
    }
    assert!(with("<fanMode>FixedPercentage</fanMode>").0.is_none());
    for mode in ["", "<fanMode/>", "<fanMode>Other</fanMode>", "<fanMode>custom</fanMode>", "<fanMode>VariableSpeed</fanMode>"] {
        assert_eq!(
            with(&format!("{mode}<fixedPercents>100</fixedPercents>")),
            (None, vec!["“X” was left out because noCUE does not know its fan mode. Set it up again in noCUE.".into()]),
            "{mode}"
        );
    }
    for (speed, expected) in [("0", 0), ("70", 70), ("45.5", 46), ("100", 100)] {
        let (profile, notes) = with(&format!("<fanMode>FixedPercentage</fanMode><fixedPercents>{speed}</fixedPercents>"));
        assert_eq!((profile.unwrap().fans, notes.len()), (fixed(expected), 0));
    }
    let (profile, notes) = with("<fanMode>Custom</fanMode><fixedPercents>?</fixedPercents>");
    assert_eq!((profile.unwrap().fans, notes.len()), (curve(ids::COOLANT, &[(30.0, 0), (50.0, 100)]), 0));
}

/// From the review: with fans at a fixed speed, the pump's curve followed the coolant, whatever sensor the file named.
#[test]
fn the_pump_follows_its_own_sensor_or_runs_at_full_speed() {
    let with = |mode: &str, sensor: &str| {
        let (profile, notes) = read_curve(&format!(
            "{mode}<fixedPercents>70</fixedPercents>{sensor}<customModePoints>{SLOW}</customModePoints><pumpCurve/><pumpCurve>{SLOW}</pumpCurve>"
        ));
        let profile = profile.unwrap();
        (profile.fans, profile.pump, notes)
    };
    let (steady, custom) = ("<fanMode>FixedPercentage</fanMode>", "<fanMode>Custom</fanMode>");
    let follows = |sensor| curve(sensor, &[(30.0, 50), (50.0, 100)]);
    let full = "“X” has a pump curve that could not be brought over, so its pump runs at full speed. Set the pump up again in noCUE.";
    for (sensor, id) in [(LIQUID, ids::COOLANT), (GRAPHICS, ids::GPU_TEMPERATURE)] {
        assert_eq!(with(steady, sensor), (fixed(70), follows(id), vec![]));
        assert_eq!(with(custom, sensor), (curve(id, &[(30.0, 0), (50.0, 100)]), follows(id), vec![]));
    }
    for sensor in [DISK, OTHER_DEVICE, "", "<sensorId>?</sensorId>"] {
        assert_eq!(with(steady, sensor), (fixed(70), ChannelRule::default(), vec![full.to_owned()]), "{sensor}");
    }
    let (fans, pump, notes) = with(custom, OTHER_DEVICE);
    assert_eq!((fans.sensor_id.as_str(), pump, notes.len(), notes[1].as_str()), (ids::COOLANT, ChannelRule::default(), 2, full));

    // Its points are damaged beyond use.
    let (profile, notes) =
        read_curve(&format!("{steady}<fixedPercents>70</fixedPercents>{LIQUID}<pumpCurve><p><sensorValue>?</sensorValue></p></pumpCurve>"));
    assert_eq!((profile.unwrap().pump, notes), (ChannelRule::default(), vec![full.to_owned()]));
}

/// iCUE keeps most curves twice, once for normal use and once for device memory mode.
#[test]
fn what_is_there_twice_is_said_once() {
    let one = one_curve(&format!("<fanMode>FixedRpm</fanMode>{LIQUID}"));
    let text = one.replace("<cereal>", "").replace("</cereal>", "");
    let mut notes = Vec::new();
    assert!(curves::parse(format!("<cereal>{text}{text}</cereal>").as_bytes(), &mut notes).is_empty());
    assert_eq!(notes.len(), 1, "{notes:?}");
}

/// Changes one field of the fixture at a time and says for each what may come of it. Nothing else may be different, and whatever is has a
/// note or is faster than before.
#[test]
fn one_damaged_field_never_goes_unnoticed() {
    const JUNK: [&str; 7] = ["", "-1", "1e999", "NaN", "abc", "99999999999999999999", "&lt;"];
    // The second copies of the curves, for device memory mode, would only stand in for the damaged ones.
    let (start, rest) = CURVES.split_once("<hardware>").unwrap();
    let lines: Vec<_> = format!("{start}<hardware>{}", rest.split_once("</hardware>").map(|(_, end)| format!("</hardware>{end}")).unwrap())
        .lines()
        .map(str::to_owned)
        .collect();
    let read = |lines: &[String]| {
        let mut notes = Vec::new();
        (curves::parse(lines.join("\n").as_bytes(), &mut notes), notes)
    };
    let (good, good_notes) = read(&lines);
    assert_eq!((good.len(), good_notes.len()), (6, 2));
    let as_drawn = |rule: &ChannelRule| rule.points.iter().map(|p| (p.temperature, p.percent)).collect::<Vec<_>>();
    let never_slower = |new: &ChannelRule, old: &ChannelRule| {
        let points = as_drawn(old);
        (&new.sensor_id, new.kind) == (&old.sensor_id, old.kind)
            && telling_temperatures(&points).iter().all(|t| Catalog.evaluate(&new.points, *t) >= Catalog.evaluate(&old.points, *t))
    };

    let (mut owner, mut preset, mut changed) = (String::new(), false, BTreeMap::<String, usize>::new());
    for at in 0..lines.len() {
        if lines[at].trim() == "<data>" {
            // iCUE's defaults are in here too. They have points but no name, and nothing in them matters.
            let value = |tag: &str| {
                let line = lines[at..].iter().take_while(|line| line.trim() != "</data>").find(|line| line.contains(tag));
                line.map(|line| line[line.find('>').unwrap() + 1..line.rfind('<').unwrap()].replace("&amp;", "&")).unwrap_or_default()
            };
            (owner, preset) = (value("<name>"), value("<predefined>") == "true");
        }
        let line = lines[at].clone();
        let (Some(open), Some(close)) = (line.find('>'), line.rfind('<')) else { continue };
        if open >= close {
            continue;
        }
        let tag = line[line.find('<').unwrap() + 1..open].to_owned();
        for junk in JUNK {
            let mut damaged = lines.clone();
            damaged[at] = format!("{}{junk}{}", &line[..=open], &line[close..]);
            let (new, notes) = read(&damaged);
            let context = format!("{owner}, line {}: {tag} is {junk:?} now\n{notes:?}", at + 1);
            let more: Vec<_> = notes.iter().filter(|note| !good_notes.contains(note)).collect();
            let left_out = || {
                let others: Vec<_> = good.iter().filter(|p| p.name != owner).cloned().collect();
                assert_eq!(new, others, "{context}");
                assert!(more.len() == 1 && more[0].starts_with(&format!("“{owner}” was left out because ")), "{context}");
            };
            let same = new == good && notes == good_notes;
            if same {
                continue;
            }
            *changed.entry(tag.clone()).or_default() += 1;
            let matters = match tag.as_str() {
                "cereal_class_version" => true,
                "predefined" => preset,
                _ => !preset && !owner.is_empty(),
            };
            assert!(matters, "this field should not matter: {context}");
            let (now, before) = (new.iter().find(|p| p.name == owner), good.iter().find(|p| p.name == owner));
            match tag.as_str() {
                "name" | "id" => {
                    let rules = |all: &[CoolingProfile]| all.iter().map(|p| (p.fans.clone(), p.pump.clone())).collect::<Vec<_>>();
                    assert_eq!(rules(&new), rules(&good), "{context}");
                }
                "cereal_class_version" => assert!(new == good && more.len() == 1 && more[0].contains("not tested with"), "{context}"),
                // What is not plainly a preset is looked at like a curve of the user's, and then its mode is one that noCUE does not know.
                "predefined" | "fanMode" | "fixedPercents" | "fixedRpm" => left_out(),
                "sensorId" if junk.is_empty() => {
                    let (now, before) = (now.unwrap(), before.map_or_else(|| now.unwrap().clone(), Clone::clone));
                    assert_eq!((now.fans.sensor_id.as_str(), &now.fans.points), (ids::COOLANT, &before.fans.points), "{context}");
                    assert_eq!(now.pump, ChannelRule::default(), "{context}");
                    assert!(
                        notes.iter().any(|note| note.starts_with(&format!("“{owner}” followed a sensor on another device."))),
                        "{context}"
                    );
                }
                "sensorId" => left_out(),
                "sensorValue" | "rpmPercents" | "enabled" => {
                    let (now, before) = (now.unwrap(), before.unwrap());
                    assert!(never_slower(&now.fans, &before.fans) && notes == good_notes, "{context}\n{now:?}\n{before:?}");
                    assert!(now.pump == before.pump || never_slower(&now.pump, &before.pump), "{context}\n{now:?}\n{before:?}");
                }
                _ => panic!("this field should not matter: {context}"),
            }
        }
    }
    // Every field that means something was noticed at least once, or this test shows nothing.
    let fields: Vec<_> = changed.keys().map(String::as_str).collect();
    let expected = [
        "cereal_class_version",
        "enabled",
        "fanMode",
        "fixedPercents",
        "fixedRpm",
        "id",
        "name",
        "predefined",
        "rpmPercents",
        "sensorId",
        "sensorValue",
    ];
    assert_eq!(fields, expected, "{changed:?}");
}

#[test]
fn random_damage_never_gives_an_unsafe_profile() {
    const JUNK: [&str; 9] = ["", "-1", "1e999", "NaN", "abc", "99999999999999999999", "true", "&lt;", "senstype&lt;temperature&gt;"];
    let mut any = Any(5);
    let mut found = 0;
    for _ in 0..300 {
        let mut lines: Vec<_> = CURVES.lines().map(str::to_owned).collect();
        for _ in 0..=any.below(11) {
            let at = any.below(lines.len());
            let line = &lines[at];
            match (line.find('>'), line.rfind('<')) {
                (Some(open), Some(close)) if open < close => lines[at] = format!("{}{}{}", &line[..=open], any.one(&JUNK), &line[close..]),
                _ if any.chance(0.1) => drop(lines.remove(at)),
                _ => {}
            }
        }
        let profiles = curves::parse(lines.join("\n").as_bytes(), &mut Vec::new());
        found += profiles.len();
        for profile in &profiles {
            assert!(profile.pump.kind == RuleKind::Fixed || Catalog.evaluate(&profile.pump.points, 20.0) >= 50);
        }
        let config = NoCueConfig { cooling: CoolingConfig { profiles, ..Default::default() }, ..Default::default() };
        assert_safe(&Rules.normalize(config));
    }
    assert!(found > 400, "only {found} profiles in 300 tries");
}

#[test]
fn a_damaged_point_means_full_speed() {
    let folder = Folder::new("a_damaged_point");
    folder.curves(CURVES.replacen("<rpmPercents>47</rpmPercents>", "<rpmPercents>?</rpmPercents>", 1).replacen(
        "<sensorValue>49</sensorValue>",
        "<sensorValue/>",
        1,
    ));
    let evening = folder.read().profiles.remove(0);
    let point = CurvePoint::new;
    assert_eq!(evening.fans.points, [point(28.0, 18), point(33.0, 18), point(39.0, 100), point(46.0, 100)]);

    // The last point has lost its temperature. It was somewhere above the one before it, and its speed counts from there.
    for lost in ["<sensorValue>?</sensorValue>", "<sensorValue>-49</sensorValue>", "<sensorValue>4900</sensorValue>"] {
        folder.curves(CURVES.replacen("<sensorValue>49</sensorValue>", lost, 1));
        let evening = folder.read().profiles.remove(0);
        assert_eq!(evening.fans.points, [point(28.0, 18), point(33.0, 18), point(39.0, 47), point(46.0, 100)], "{lost}");
    }
}

#[test]
#[cfg(windows)]
fn files_that_icue_has_open_can_be_read_and_locked_ones_give_a_note() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    let folder = Folder::new("files_that_icue_has_open");
    folder.curves(CURVES);
    let one = folder.picture("a/one", PNG, 0);
    let paths = [folder.configurations(), one];
    let open = paths.each_ref().map(|path| OpenOptions::new().read(true).write(true).open(path).unwrap());
    let import = folder.read();
    assert_eq!((import.profiles.len(), import.images.len()), (8, 1));
    drop(open);

    let locked = paths.map(|path| OpenOptions::new().read(true).share_mode(0).open(path).unwrap());
    let import = folder.read();
    assert!(import.profiles.is_empty() && import.images.is_empty());
    let expected = [
        "iCUE's cooling settings could not be opened. Close iCUE and try again.",
        "1 picture could not be opened. Close iCUE and try again.",
    ];
    assert_eq!(import.notes, expected);
    drop(locked);
}

// Pictures

#[test]
fn pictures_are_known_by_their_first_bytes_and_copies_are_left_out() {
    let folder = Folder::new("pictures_are_known");
    folder.curves(CURVES);
    folder.picture("background_media/{b}", GIF, 1);
    folder.picture("background_media/{b}_preview", PNG, 2);
    folder.picture("canvas/deep/er/{c}", JPEG, 3);
    folder.picture("canvas/{d}", WEBP, 4);
    folder.picture("icons/{copy of b}", GIF, 1);
    folder.picture("icons/{copy of the preview}", PNG, 2);
    folder.picture("icons/{same size as b}", GIF, 9);
    folder.picture("icons/named.png", PNG, 5);
    folder.picture("icons/index.json", b"{}", 5);
    folder.picture("icons/{text}", b"{ \"not\": 1 }", 6);
    folder.picture("icons/{video}", MP4, 7);
    folder.picture("1/2/3/4/5/{deepest}", PNG, 8);
    folder.picture("1/2/3/4/5/6/{too deep}", PNG, 9);
    fs::write(folder.0.join("assets/icons/{empty}"), "").unwrap();
    let import = folder.read();
    assert_eq!(files(&import), ["{deepest}", "{b}", "{c}", "{d}", "{same size as b}"]);
    let names: Vec<_> = import.images.iter().map(|image| image.name.as_str()).collect();
    assert_eq!(names, ["iCUE picture 1", "iCUE animation 1", "iCUE picture 2", "iCUE picture 3", "iCUE animation 2"]);
    assert!(import.images.iter().all(|image| fs::metadata(&image.path).unwrap().len() == image.bytes));
    assert_eq!(import.notes.last().unwrap(), "1 video was left out, because the pump screen only shows pictures and animated GIFs.");
}

#[test]
fn only_exact_copies_count_as_copies() {
    let folder = Folder::new("only_exact_copies");
    folder.curves(CURVES);
    let mut content = [PNG, &[7; 100_000]].concat();
    for name in ["a", "copy of a", "other"] {
        if name == "other" {
            *content.last_mut().unwrap() = 8;
        }
        fs::write(folder.picture(&format!("x/{name}"), PNG, 0), &content).unwrap();
    }
    assert_eq!(files(&folder.read()), ["a", "other"]);
}

#[test]
fn pictures_over_the_limit_are_left_out_with_a_note() {
    let folder = Folder::new("pictures_over_the_limit");
    folder.curves(CURVES);
    for (name, extra) in [("fits", 0), ("large", 1), ("larger", 2)] {
        let path = folder.picture(&format!("a/{name}"), PNG, 0);
        File::options().write(true).open(path).unwrap().set_len(MAX_MEDIA_BYTES as u64 + extra).unwrap();
    }
    let import = folder.read();
    assert_eq!(files(&import), ["fits"]);
    assert_eq!(import.notes.last().unwrap(), "2 pictures were left out for being over 32 MB. Add a smaller copy in noCUE instead.");
}
