// SPDX-License-Identifier: GPL-3.0-or-later
// The commands are the constants at the top of each driver in OpenLinkHub, src/devices/<name>/<name>.go, by Nikola Jurkovic, GPL-3.0-or-later:
// https://github.com/jurkovic-nikola/OpenLinkHub
//! What goes over the wire, byte for byte. Without the report id and without the empty rest of a report.
use nocue_core::{color::Rgb, option::OptionValue};
use nocue_fakes::World;

use super::bench::*;
use crate::model::all;

fn hex(report: &[u8]) -> String {
    let end = report.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
    report[1..end.max(1)].iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}

/// The conversation with this model from the first picture to the goodbye, after it has been opened.
fn conversation(name: &str) -> Vec<String> {
    let world = World::new();
    let toy = Toy::plug(&world, all().find(|model| model.name == name).unwrap());
    let family = family(&world, CALM);
    let id = family.found_lights()[0].id.clone();
    let (lights, keys) = (family.lights(&id), toy.model.has_keys().then(|| family.keys(&id)));
    toy.main.clear();
    let hands = keys.as_ref().filter(|keys| keys.needs_hands()).map(Hands::on);
    eventually("lit", || {
        lights.show(&vec![Rgb::new(1, 2, 3); lights.led_count()], &soon()).unwrap();
        toy.file(1).or(toy.file(0x22)).is_some()
    });
    lights.release(&soon()).unwrap();
    drop(hands);
    toy.main.reports().iter().map(|report| hex(report)).collect()
}

/// `n` times the same byte.
fn times(n: usize, byte: &str) -> String {
    vec![byte; n].join(" ")
}

#[test]
fn a_mat() {
    // mm700.go: cmdSoftwareMode 01 03 00 02, cmdOpenEndpoint 0D 00 01, cmdWriteColor 06 00, cmdHardwareMode 01 03 00 01.
    // noCUE asks twice whether the mode is right (02 03).
    let expected = [
        "08 01 03 00 02",
        "08 02 03",
        "08 02 03",
        "08 05 01",
        "08 0D 00 01",
        "08 06 00 09 00 00 00 01 01 01 02 02 02 03 03 03",
        "08 01 03 00 01",
        "08 02 03",
        "08 02 03",
    ];
    assert_eq!(conversation("MM700 RGB"), expected);
}

#[test]
fn a_mouse() {
    // m65rgbultra.go: cmdOpenWriteEndpoint 0D 01 02, cmdWrite 06 01, cmdCloseEndpoint 05 01 01, cmdSetDpi 01 21 00 and 01 22 00.
    // Its sensitivity is read (02 21) and stays as it is, because nobody has changed it.
    let expected = [
        "08 01 03 00 02",
        "08 02 03",
        "08 02 03",
        "08 0D 01 02",
        "08 06 01 08 00 00 00 01 01 01 01 01 01 01",
        "08 05 01 01",
        "08 02 21",
        "08 02 22",
        "08 05 01",
        "08 0D 00 01",
        "08 06 00 09 00 00 00 01 01 FF 02 02 FF 03 03 FF",
        "08 01 03 00 01",
        "08 02 03",
        "08 02 03",
    ];
    assert_eq!(conversation("M65 RGB ULTRA"), expected);
}

#[test]
fn a_keyboard_with_a_layered_map() {
    let sent = conversation("K70 CORE RGB");
    // k70core.go: brightness 02 00, lock 45, cmdOpenWriteEndpoint 0D 02 02, cmdWriteKeyAssignment 06 02, cmdWriteNext 07 02, cmdCloseEndpoint 05 01 02
    let expected = ["08 02 02", "08 02 45", "08 01 03 00 02", "08 02 03", "08 02 03", "08 0D 02 02"];
    assert_eq!(sent[..6], expected);
    let normal = |n| times(n, "39");
    // A report has room for 61 bytes, and the first four of them say how many there are. Fn is 3F. Key 124 mutes the sound, and somebody has to press
    // that, so it is 38.
    assert_eq!(sent[6], format!("08 06 02 7D 00 00 00 01 01 01 01 {}", normal(53)));
    assert_eq!(sent[7], format!("08 07 02 {} 01 01 01 3F 3F 3F 39 3F 3F 3F 01 01 01 01 01 01", normal(45)));
    assert_eq!(sent[8..12], ["08 07 02 01 01 01 01 3F 01 38", "08 05 01 02", "08 02 02", "08 02 45"]);
    // cmdOpenColorEndpoint 0D 01 22, dataTypeSetColor 12 00, 3 * 123 + 2 bytes. The first four numbers have no light.
    assert_eq!(sent[12..14], ["08 05 01 01", "08 0D 01 22"]);
    assert!(sent[14].starts_with(&format!("08 06 01 73 01 00 00 12 00 {} 01 02 03 01 02 03", times(12, "00"))), "{}", sent[14]);
    assert!(sent[15..21].iter().all(|report| report.starts_with("08 07 01 ")), "{sent:#?}");
    assert_eq!(sent[21..], ["08 01 03 00 01", "08 02 03", "08 02 03"]);
}

#[test]
fn one_of_the_newer_ones() {
    // nightswordv2WU.go: bufferW[2] = 1 and bufferW[3] = 1 before each command.
    let expected = [
        "00 01 01 01 03 00 02",
        "00 01 01 02 03",
        "00 01 01 02 03",
        "00 01 01 0D 01 02",
        "00 01 01 06 01 0B 00 00 00 01 01 01 01 01 01 01 01 01 01 01",
        "00 01 01 05 01 01",
        "00 01 01 02 20",
        "00 01 01 05 01",
        "00 01 01 0D 00 01",
        "00 01 01 06 00 09 00 00 00 01 01 01 02 02 02 03 03 03",
        "00 01 01 01 03 00 01",
        "00 01 01 02 03",
        "00 01 01 02 03",
    ];
    assert_eq!(conversation("NIGHTSWORD V2 WIRELESS"), expected);
}

#[test]
fn opening_only_asks() {
    let world = World::new();
    let toy = Toy::plug(&world, all().find(|model| model.name == "SABRE V3 PRO").unwrap());
    let family = family(&world, CALM);
    let lights = family.lights(&family.found_lights()[0].id);
    let sent: Vec<_> = toy.main.reports().iter().map(|report| hex(report)).collect();
    // sabrev3proWU.go setDeviceLogin: 1B 01 and four random bytes.
    assert!(sent[0].starts_with("00 01 01 1B 01 "), "{}", sent[0]);
    // Firmware, sensitivity, the first of its own steps (which it does not know), and everything that can be set.
    let asked: Vec<_> = sent[1..].iter().map(|report| report.strip_prefix("00 01 01 02 ").unwrap()).collect();
    assert_eq!(asked, ["13", "20", "18", "01", "06", "07", "0E", "0D", "3C", "13 01", "14 01"]);

    // What the user sets is read first, and written once.
    toy.main.clear();
    lights.set_option("sleep.time", &choice("10"), &soon()).unwrap();
    lights.set_option("surface", &choice("glass"), &soon()).unwrap();
    lights.set_option("motion.sync", &switch(true), &soon()).unwrap();
    let sent: Vec<_> = toy.main.reports().iter().map(|report| hex(&report[3..])).collect();
    assert_eq!(sent, ["02 0E", "01 0E 00 C0 27 09", "02 0D", "02 3C", "01 3C 00 01", "02 13 01", "01 13 01 01"]);
}

#[test]
fn settings_of_every_kind() {
    let check = |name: &str, changes: &[(&str, OptionValue, &[&str])]| {
        let world = World::new();
        let toy = Toy::plug(&world, all().find(|model| model.name == name).unwrap());
        let family = family(&world, CALM);
        let lights = family.lights(&family.found_lights()[0].id);
        for (id, value, expected) in changes {
            toy.main.clear();
            lights.set_option(id, value, &soon()).unwrap();
            let is_write = |report: &&Vec<u8>| report[2] == 1;
            let sent: Vec<_> = toy.main.reports().iter().filter(is_write).map(|report| hex(&report[1..])).collect();
            assert_eq!(sent, *expected, "{name} {id}");
        }
    };
    // m75WU.go: cmdSetPollingRate, cmdLiftHeight, cmdAngleSnapping, cmdButtonOptimization, cmdLeftHandMode, cmdSleep
    let mouse: &[(&str, OptionValue, &[&str])] = &[
        ("polling.rate", choice("1000"), &["01 01 00 04"]),
        ("lift.height", choice("high"), &["01 06 00 04"]),
        ("angle.snapping", switch(true), &["01 07 00 01"]),
        ("button.response", switch(true), &["01 B0 00 01"]),
        ("left.hand", switch(true), &["01 52 00 01"]),
        ("sleep.time", choice("never"), &["01 0D"]),
        ("sleep.time", choice("60"), &["01 0E 00 80 EE 36", "01 0D 00 01"]),
        ("dpi.step", choice("2"), &[]),
        ("dpi.2", OptionValue::Number(1000), &[]),
    ];
    check("M75 WIRELESS", mouse);
    // k70max.go: cmdBrightness 01 02 00 with a thousandth as its unit, cmdPerformance 01 4A 00, setupFlashTap 01 FB 00 and 01 FC 00
    let keyboard: &[(&str, OptionValue, &[&str])] = &[
        ("brightness", OptionValue::Number(50), &["01 02 00 F4 01"]),
        ("lock.altf4", switch(true), &["01 4A 00 05"]),
        ("flash.tap", choice("first"), &["01 FC 00 02", "01 FB 00 01"]),
        ("flash.tap", choice("both"), &["01 FB"]),
        ("polling.rate", choice("8000"), &["01 01 00 07"]),
    ];
    check("K70 MAX", keyboard);
    // k95platinumXT.go: brightness 01 44 00 in steps. k100airWU.go: 01 C4 00 and 01 C5 00 for the light in the room.
    check("K95 RGB PLATINUM XT", &[("brightness", choice("1"), &["01 44 00 01"])]);
    let air: &[(&str, OptionValue, &[&str])] =
        &[("brightness.auto", switch(true), &["01 C4 00 01"]), ("brightness.auto", switch(false), &["01 C4"])];
    check("K100 AIR WIRELESS", air);
}
