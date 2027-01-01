// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::option::OptionValue::{Choice, Number};

const RED: &[u16] = &[0x1b15, 0x1b22, 0x1b36, 0x1b3a, 0x1b3f, 0x1b40, 0x1b44, 0x1ba5];

// Only the first LED is lit. Check both the effective level and the wire format,
// including unused channels and the commit byte for each keyboard variant.
fn check_frame(pid: u16, packets: &[Vec<u8>], level: u8) {
    let mut expected = Vec::new();
    match pid {
        0x1b22 => {
            let mut packet = vec![7, 0x22, 6, 1, 1, level, 0, 0];
            for address in 2..=6 {
                packet.extend([address, 0, 0, 0]);
            }
            expected.push(padded(&packet));
        }
        0x1b15 => {
            let mut data = [0; 216];
            for slot in Map::new(model(pid), false).slots {
                let off = if slot == 0 { 7 - (level >> 5) } else { 7 };
                data[usize::from(slot / 2)] |= off << (4 * (slot % 2));
            }
            data[72..].fill(0x77);
            for (i, chunk) in data.chunks(60).enumerate() {
                let mut packet = vec![0x7f, i as u8 + 1, chunk.len() as u8, 0];
                packet.extend(chunk);
                expected.push(padded(&packet));
            }
            expected.push(padded(&[7, 0x27, 0, 0, 216]));
        }
        _ => {
            let planes = if matches!(pid, 0x1b36 | 0x1b40) { 1 } else { 3 };
            let last = if matches!(pid, 0x1b36 | 0x1b3a | 0x1b40) { 48 } else { 24 };
            for plane in 1..=planes {
                expected.extend([
                    padded(&[0x7f, 1, 60, 0, if plane == 1 { level } else { 0 }]),
                    padded(&[0x7f, 2, 60]),
                    padded(&[0x7f, 3, last]),
                    padded(&[7, 0x28, plane, 3, if plane == planes && pid != 0x1b40 { 2 } else { 1 }]),
                ]);
            }
        }
    }
    assert_eq!(packets, expected, "{pid:04x}");
}

#[test]
fn only_single_colour_models_offer_conversion_and_restore_it_without_writes() {
    for m in MODELS.iter().chain(SETTINGS) {
        assert_eq!(options::available(*m, 1).iter().any(|o| o.id == "mono"), RED.contains(&m.pid));
    }
    for &pid in RED {
        let (mut family, plug) = setup(pid);
        family.simulate_blocked = false;
        let restored = Options::from([("mono".into(), Choice("max".into())), ("brightness".into(), Number(50))]);
        let dev = Family::<dyn LightingDevice>::open(&family, "legacy:mock", &restored, &limit()).unwrap().unwrap();
        let settings = dev.options();
        for (id, value) in restored {
            let option = settings.iter().find(|o| o.id == id).unwrap();
            assert!(!option.is_kept && !option.reopens);
            assert_eq!(option.value, value);
        }
        assert_eq!(plug.reports(), [padded(&[0xe, 1])]);
        let slots = Map::new(model(pid), false).slots;
        let mut frame = vec![Rgb::BLACK; slots.len()];
        let index = slots.iter().position(|&slot| slot == 0).unwrap_or(0);
        frame[index] = Rgb::new(19, 68, 201);
        dev.show(&frame, &limit()).unwrap();
        assert_eq!(plug.reports()[1], padded(&[7, 5, 2, 0, if pid == 0x1b22 { 1 } else { 3 }]));
        check_frame(pid, &plug.reports()[2..], 101);
        // Each repaint must use the original RGB, even after switching off.
        for (id, setting, level) in [
            ("brightness", Number(0), 0),
            ("brightness", Number(100), 201),
            ("mono", Choice("average".into()), 96),
            ("mono", Choice("red".into()), 19),
        ] {
            plug.clear();
            dev.set_option(id, &setting, &limit()).unwrap();
            dev.set_option(id, &setting, &limit()).unwrap();
            check_frame(pid, &plug.reports(), level);
        }
        plug.clear();
        dev.release(&limit()).unwrap();
        dev.set_option("brightness", &Number(60), &limit()).unwrap();
        dev.set_option("mono", &Choice("max".into()), &limit()).unwrap();
        assert_eq!(plug.reports(), [padded(&[7, 4, 1])]);
        assert_eq!(lock(&plug.firmware).kept, 0);
    }
}

#[test]
fn invalid_settings_and_an_interrupted_repaint_cannot_revive_a_frame() {
    let (family, plug) = setup(0x1b40);
    let saved = Options::from([("mono".into(), Choice("invalid".into())), ("brightness".into(), Number(101))]);
    let dev = Family::<dyn LightingDevice>::open(&family, "legacy:mock", &saved, &limit()).unwrap().unwrap();
    assert!(dev.options().iter().all(|o| o.value == o.usual));
    let mut frame = vec![Rgb::BLACK; dev.led_count()];
    let first = Map::new(model(0x1b40), false).slots.iter().position(|&slot| slot == 0).unwrap();
    frame[first] = Rgb::new(0, 255, 0);
    dev.show(&frame, &limit()).unwrap();
    check_frame(0x1b40, &plug.reports()[2..], 0);
    plug.clear();
    let stop = Stop::new();
    let short = Limit::new(Duration::from_secs(1), &stop);
    lock(&plug.firmware).stop = Some((0x7f, stop));
    assert_eq!(dev.set_option("mono", &Choice("max".into()), &short).unwrap_err().fault, Fault::Stopped);
    assert_eq!(plug.reports(), [padded(&[0x7f, 1, 60, 0, 255]), padded(&[7, 4, 1])]);
    assert!(dev.options().iter().all(|o| o.value == o.usual));
    plug.clear();
    dev.set_option("brightness", &Number(50), &limit()).unwrap();
    assert!(plug.reports().is_empty());
}
